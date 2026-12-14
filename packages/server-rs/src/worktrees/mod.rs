//! The checkouts a workspace owns: its folder and linked worktrees (`inventory`,
//! `linked`), location ownership (`ownership`) and the deletion fence (`fence`).
mod exact_root_cache;
pub mod fence;
#[cfg(test)]
pub(crate) mod fence_test_trace;
mod inventory;
pub mod linked;
pub mod ownership;

pub(crate) use inventory::{Physical, ScopeRoot, config_watch, emit_git_changed, scope_root};

pub(crate) fn inventory_revision(app: &App) -> u64 {
    inventory::revision(app)
}

pub(crate) fn event_inventory_revision(app: &App, workspace_id: uuid::Uuid) -> (u64, u64) {
    inventory::event_revision(app, workspace_id)
}

pub fn routes() -> axum::Router<Shared> {
    use axum::routing::{delete, get, post};
    axum::Router::new()
        .route("/api/workspaces/{id}/worktrees", get(list).post(linked::create))
        .route("/api/workspaces/{id}/worktrees/{slug}", delete(linked::remove))
        .route("/api/workspaces/{id}/sessions/{session}/worktree", post(linked::place))
}

use axum::{
    Json,
    extract::{Path, Query, State, rejection::QueryRejection},
    http::StatusCode as Status,
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::json;
use std::io::ErrorKind;

use crate::{App, Error, Shared, Workspace, error};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    fresh: Option<String>,
}

#[track_caller]
pub(super) fn probe_error() -> Error {
    error(Status::SERVICE_UNAVAILABLE, "Git ownership could not be verified")
}

pub async fn root_only(workspace: &Workspace) -> Result<Option<bool>, Error> {
    root_only_with_slot(workspace, None).await
}

pub(crate) async fn root_only_with_slot(
    workspace: &Workspace,
    slot: Option<std::sync::Arc<tokio::sync::OwnedSemaphorePermit>>,
) -> Result<Option<bool>, Error> {
    let path = workspace.path.clone();
    let canonical_ok = tokio::task::spawn_blocking(move || {
        let _slot = slot;
        crate::fs_util::paths::canonicalize(&path).ok().as_ref() == Some(&path)
    })
    .await
    .unwrap_or(false);
    if !canonical_ok {
        crate::bench::route_trace(format_args!("root-proof canonical path changed"));
        return Err(probe_error());
    }
    match crate::git::CheckoutProbe::TopLevel.read(&workspace.path).await {
        Ok(output) if output.code == 0 => Ok(None),
        Ok(output) if output.not_a_repository() => Ok(Some(true)),
        Err(err) if crate::git::is_missing_git(&err) => Ok(Some(false)),
        Ok(output) => {
            crate::bench::route_trace(format_args!("root-proof git exited {}", output.code));
            Err(probe_error())
        }
        Err(_) => {
            crate::bench::route_trace(format_args!("root-proof git failed"));
            Err(probe_error())
        }
    }
}

/// Strict non-Git verification for `session-media` subfolder authorization (TS
/// `checkout-identity.ts:3-77`, `worktree-directory.ts:248-262`): refuses to conclude non-Git when
/// Git discovery is overridden by the environment or when any `.git`/`HEAD`/`commondir` marker
/// exists on `workspace.path` or its ancestors up to a device boundary.
pub(super) async fn strict_non_git_workspace(workspace: &Workspace) -> Result<bool, Error> {
    const DISCOVERY_ENV: &[&str] = &[
        "GIT_DIR",
        "GIT_COMMON_DIR",
        "GIT_WORK_TREE",
        "GIT_IMPLICIT_WORK_TREE",
        "GIT_CEILING_DIRECTORIES",
        "GIT_DISCOVERY_ACROSS_FILESYSTEM",
        "GIT_OBJECT_DIRECTORY",
    ];
    if DISCOVERY_ENV.iter().any(|k| std::env::var_os(k).is_some()) {
        return Err(probe_error());
    }
    let ws_path = workspace.path.clone();
    let has_residual_git = tokio::task::spawn_blocking(move || {
        #[cfg(unix)]
        let root_dev = {
            use std::os::unix::fs::MetadataExt;
            std::fs::metadata(&ws_path).ok().map(|m| m.dev())
        };
        let mut cur = ws_path.as_path();
        loop {
            if cur.file_name().is_some_and(|n| n.eq_ignore_ascii_case(".git")) {
                return true;
            }
            for marker in [".git", "HEAD", "commondir"] {
                match std::fs::symlink_metadata(cur.join(marker)) {
                    Err(e) if e.kind() == ErrorKind::NotFound => {}
                    _ => return true,
                }
            }
            let Some(parent) = cur.parent() else { return false };
            if parent == cur {
                return false;
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                if let Some(dev) = root_dev
                    && std::fs::metadata(parent).ok().map(|m| m.dev()) != Some(dev)
                {
                    return false;
                }
            }
            cur = parent;
        }
    })
    .await
    .unwrap_or(true);
    if has_residual_git { Err(probe_error()) } else { Ok(true) }
}

pub async fn exact_root_supported(app: &App, workspace: &Workspace) -> Result<bool, Error> {
    if !exact_root_cache::has_discovery_env() {
        let warm_revision = inventory::revision(app);
        if let Some(snapshot) = inventory::warm_http_snapshot(app, workspace) {
            match snapshot {
                inventory::HttpSnapshot::Git(cat) => {
                    let opened = workspace.path.clone();
                    if tokio::task::spawn_blocking(move || cat.root_and_main_live_for(&opened)).await.unwrap_or(false)
                        && inventory::revision(app) == warm_revision
                    {
                        return Ok(true);
                    }
                }
                inventory::HttpSnapshot::NonGit => {
                    let opened = workspace.path.clone();
                    let canonical_ok = tokio::task::spawn_blocking(move || {
                        crate::fs_util::paths::canonicalize(&opened).ok().as_ref() == Some(&opened)
                    })
                    .await
                    .unwrap_or(false);
                    if canonical_ok
                        && strict_non_git_workspace(workspace).await.is_ok()
                        && inventory::revision(app) == warm_revision
                    {
                        return Ok(true);
                    }
                }
                inventory::HttpSnapshot::MissingGit => {}
            }
        }
    }
    if exact_root_cache::is_warm(app, workspace).await {
        return Ok(true);
    }
    let revision = inventory::revision(app);
    match inventory::probe_root_checkout(workspace).await? {
        inventory::RootCheckout::NonGit | inventory::RootCheckout::MissingGit => Ok(true),
        inventory::RootCheckout::FallbackNonGit => Err(probe_error()),
        inventory::RootCheckout::Git(Err(_)) => Ok(false),
        inventory::RootCheckout::Git(Ok(local)) => {
            if let Some((endpoint, local, main)) = inventory::root_supported_with(app, workspace, *local).await {
                exact_root_cache::store(app, workspace, &endpoint, revision, local, main);
                Ok(true)
            } else {
                Ok(false)
            }
        }
    }
}

pub(crate) enum NativeProjectStatus {
    /// Fresh inventory scan (`from_cache == false`) proved host Git is present and project matches.
    FreshMatched,
    /// Fresh inventory scan (`from_cache == false`) proved host Git is present and project does not match (or NonGit).
    FreshForeign,
    /// Fresh inventory scan (`from_cache == false`) proved host Git is missing (`RootCheckout::MissingGit`).
    FreshMissingGit,
    /// Worktree inventory was already cached (`from_cache == true`) or the scan failed; caller
    /// must verify live host Git availability separately when `HOST_GIT_CACHE` is cold.
    NeedsHostGitProbe { cached_match: Option<bool> },
}

pub(crate) async fn native_project_with_git_status(
    app: &App,
    workspace: &Workspace,
    project: &str,
) -> NativeProjectStatus {
    if !crate::opencode::valid_id(project) || project == "global" {
        return NativeProjectStatus::FreshForeign;
    }
    let hit = match crate::diagnostics::suppress(inventory::http_read(app, workspace, inventory::ReadMode::Validated))
        .await
    {
        Ok(hit) => hit,
        Err(_) => return NativeProjectStatus::NeedsHostGitProbe { cached_match: None },
    };
    let check_live = |cat: &std::sync::Arc<linked::Catalogue>, path: &std::path::Path| {
        let cat = std::sync::Arc::clone(cat);
        let path = path.to_path_buf();
        tokio::task::spawn_blocking(move || cat.root_live_for(&path))
    };
    match hit.snapshot {
        inventory::HttpSnapshot::Git(cat) => {
            let live = !hit.from_cache || check_live(&cat, &workspace.path).await.unwrap_or(false);
            if live {
                if cat.project == project {
                    return if hit.git_probed == Some(true) {
                        NativeProjectStatus::FreshMatched
                    } else {
                        NativeProjectStatus::NeedsHostGitProbe { cached_match: Some(true) }
                    };
                }
                if !hit.from_cache || hit.refreshed_on_miss {
                    return if hit.git_probed == Some(true) {
                        NativeProjectStatus::FreshForeign
                    } else {
                        NativeProjectStatus::NeedsHostGitProbe { cached_match: Some(false) }
                    };
                }
            }
            let retry_mode =
                if live { inventory::ReadMode::RefreshOnMiss(hit.generation) } else { inventory::ReadMode::Fresh };
            let refreshed = match crate::diagnostics::suppress(inventory::http_read(app, workspace, retry_mode)).await {
                Ok(res) => res,
                Err(_) => return NativeProjectStatus::NeedsHostGitProbe { cached_match: None },
            };
            match refreshed.snapshot {
                inventory::HttpSnapshot::Git(c) => {
                    let matched = c.project == project;
                    if refreshed.git_probed == Some(true) {
                        if matched { NativeProjectStatus::FreshMatched } else { NativeProjectStatus::FreshForeign }
                    } else {
                        NativeProjectStatus::NeedsHostGitProbe { cached_match: Some(matched) }
                    }
                }
                inventory::HttpSnapshot::MissingGit => {
                    if refreshed.git_probed == Some(false) {
                        NativeProjectStatus::FreshMissingGit
                    } else {
                        NativeProjectStatus::NeedsHostGitProbe { cached_match: Some(false) }
                    }
                }
                inventory::HttpSnapshot::NonGit => {
                    if refreshed.git_probed == Some(true) {
                        NativeProjectStatus::FreshForeign
                    } else {
                        NativeProjectStatus::NeedsHostGitProbe { cached_match: Some(false) }
                    }
                }
            }
        }
        inventory::HttpSnapshot::MissingGit => {
            if hit.git_probed == Some(false) {
                NativeProjectStatus::FreshMissingGit
            } else {
                NativeProjectStatus::NeedsHostGitProbe { cached_match: Some(false) }
            }
        }
        inventory::HttpSnapshot::NonGit => {
            if hit.git_probed == Some(true) {
                NativeProjectStatus::FreshForeign
            } else {
                NativeProjectStatus::NeedsHostGitProbe { cached_match: Some(false) }
            }
        }
    }
}

pub async fn native_project(app: &App, workspace: &Workspace, project: &str) -> Result<bool, Error> {
    Ok(matches!(
        native_project_with_git_status(app, workspace, project).await,
        NativeProjectStatus::FreshMatched | NativeProjectStatus::NeedsHostGitProbe { cached_match: Some(true) }
    ))
}

pub async fn list(
    State(app): State<Shared>,
    Path(id): Path<String>,
    query: Result<Query<Input>, QueryRejection>,
) -> Result<Response, Error> {
    let Query(input) = query.map_err(|_| error(Status::BAD_REQUEST, "Invalid worktree query"))?;
    if input.fresh.as_deref().is_some_and(|v| !matches!(v, "true" | "false")) {
        return Err(error(Status::BAD_REQUEST, "Invalid worktree query"));
    }
    let workspace = app.workspace(&id)?;
    let mode =
        if input.fresh.as_deref() == Some("true") { inventory::ReadMode::Fresh } else { inventory::ReadMode::Cached };
    let git = match inventory::http_list(&app, &workspace, mode).await? {
        inventory::HttpSnapshot::Git(catalogue) => return Ok(Json(catalogue.response()).into_response()),
        inventory::HttpSnapshot::NonGit => true,
        inventory::HttpSnapshot::MissingGit => false,
    };
    app.workspace(&id)?;
    let mut root = json!({"slug":"root","kind":"root","directory":workspace.path,"serviceDirectory":workspace.location["directory"]});
    Ok(Json(if git {
        json!({"isGitRepo":false,"worktrees":[root]})
    } else {
        root["directoryOnly"] = json!(true);
        json!({"gitAvailable":false,"worktrees":[root]})
    })
    .into_response())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventOwnership {
    Owned,
    NotOwned,
    Unavailable,
}

/// Event routing ownership check distinguishing a proven non-owner (`NotOwned`) from a
/// transiently unreadable root probe or worktree inventory (`Unavailable`), matching TS
/// `instance-events.ts:298-315`.
pub async fn event_ownership(
    app: &Shared,
    w: &Workspace,
    endpoint: &std::sync::Arc<crate::opencode::Endpoint>,
    directory: &str,
) -> EventOwnership {
    let scope = app.scope.clone();
    let anchor = w.path.clone();
    let dir = directory.to_owned();
    let path =
        match tokio::task::spawn_blocking(move || ownership::resolve_media_path_checked(&scope, Some(&anchor), &dir))
            .await
        {
            Ok(Ok(Some((path, _anchor)))) => path,
            Ok(Ok(None)) => return EventOwnership::NotOwned,
            Ok(Err(())) | Err(_) => return EventOwnership::Unavailable,
        };
    event_ownership_resolved(app, w, endpoint, path).await
}

/// Same as [`event_ownership`] when the caller already resolved `directory` once for the event.
pub async fn event_ownership_resolved(
    app: &Shared,
    w: &Workspace,
    endpoint: &std::sync::Arc<crate::opencode::Endpoint>,
    path: std::path::PathBuf,
) -> EventOwnership {
    if path == w.path {
        return EventOwnership::Owned;
    }
    let external = !path.starts_with(&w.path);
    // Warm-path: when a Git SSE catalogue is already warm for `(w.id, endpoint)`, verify the
    // workspace root's in-process layout/markers via `root_live_for` instead of spawning
    // `git rev-parse` on every event. Fall back to `root_only(w)` whenever the cache is cold,
    // non-Git/missing-Git, or the root layout changed on disk.
    if app.linked_events.lock().unwrap().cached(w.id, endpoint).is_some()
        && let Some(catalogue) = crate::worktrees::linked::event_catalogue_at(app, w, endpoint).await
        && let Some(owned) =
            ownership::catalogue_owns_event_if_root_live(catalogue, w.path.clone(), path.clone(), external).await
    {
        return if owned { EventOwnership::Owned } else { EventOwnership::NotOwned };
    }
    // An external directory can never be owned by a proven, still-canonical non-Git workspace
    // (whether Git is installed or absent). Avoid spawning `git rev-parse --show-toplevel` on
    // every streaming event of other workspaces when an unrelated non-Git tab is open, while
    // falling through to `root_only` (returning `Unavailable`) if the workspace was deleted,
    // case-renamed, or replaced by a symlink/junction.
    if external && ownership::strict_non_git_canonical(&w.path).await {
        return EventOwnership::NotOwned;
    }
    match crate::diagnostics::suppress(root_only(w)).await {
        Ok(Some(true)) => return if external { EventOwnership::NotOwned } else { EventOwnership::Owned },
        Ok(Some(false)) => return EventOwnership::NotOwned,
        Err(_) => return EventOwnership::Unavailable,
        Ok(None) => {}
    }
    let Some(catalogue) = crate::worktrees::linked::event_catalogue_at(app, w, endpoint).await else {
        return EventOwnership::Unavailable;
    };
    if ownership::catalogue_owns_event(catalogue, path, external).await {
        EventOwnership::Owned
    } else {
        EventOwnership::NotOwned
    }
}

#[derive(Clone)]
pub struct VerifiedPlacement {
    pub slug: String,
    tree: Option<linked::Tree>,
}

impl VerifiedPlacement {
    /// Re-verifies live ownership of `directory` against the already-validated checkout
    /// (`owns()` parity without repeating `catalogue()`).
    pub fn owns_now(&self, scope: &std::path::Path, w: &Workspace, directory: &str) -> bool {
        if w.location["directory"] == directory
            && crate::fs_util::paths::canonicalize(directory).ok().as_ref() == Some(&w.path)
        {
            return true;
        }
        let Some(tree) = &self.tree else { return false };
        let Some(path) = crate::fs_util::paths::canonical_for(scope, &w.path, directory) else { return false };
        path.starts_with(scope) && tree.owns_path(&path)
    }
}

/// Owned session location with its list slug (TS `resolveLocationPlacement`).
/// `Err(true)` only when a fresh read proves another owner; an unreadable
/// path or inventory is `Err(false)`, which denies without claiming departure.
pub async fn placement(app: &App, w: &Workspace, location: &serde_json::Value) -> Result<String, bool> {
    placement_verified(app, w, location).await.map(|p| p.slug)
}

pub async fn placement_verified(
    app: &App,
    w: &Workspace,
    location: &serde_json::Value,
) -> Result<VerifiedPlacement, bool> {
    let Some(directory) = location["directory"].as_str() else { return Err(false) };
    if location.get("workspaceID").is_some() {
        return Err(true);
    }
    // Outside the root stays a possible departure (reference parity); a
    // network or device path is never opened.
    if !crate::fs_util::paths::admits_for(&app.scope, &w.path, directory) {
        return Err(false);
    }
    let dir_owned = directory.to_owned();
    let Ok(path) = tokio::task::spawn_blocking(move || {
        crate::bench::checked_fixture_path(std::path::Path::new(&dir_owned))
            .and_then(crate::fs_util::paths::canonicalize)
    })
    .await
    .map_err(|_| false)?
    else {
        return Err(false);
    };
    if w.location["directory"] == directory && path == w.path {
        return Ok(VerifiedPlacement { slug: "root".into(), tree: None });
    }
    let owned = if path.starts_with(&app.scope) {
        match lookup_owned_tree(app, w, directory).await {
            Ok(tree) => tree,
            // Without a Git catalogue only the opened folder is authority, and
            // the reference's strict read reaches no verdict elsewhere.
            Err(()) => return Err(false),
        }
    } else {
        None
    };
    if let Some(tree) = owned {
        return Ok(VerifiedPlacement { slug: tree.slug.clone(), tree: Some(tree) });
    }
    // The reference owns subfolders of the opened checkout (closed here), and
    // its strict read fails rather than refuses for a non-Git folder.
    Err(!path.starts_with(&w.path) && crate::worktrees::linked::readable_checkout(&path).await)
}

async fn lookup_owned_tree(app: &App, w: &Workspace, directory: &str) -> Result<Option<linked::Tree>, ()> {
    let hit = crate::diagnostics::suppress(inventory::http_read(app, w, inventory::ReadMode::Validated))
        .await
        .map_err(|_| ())?;
    let Some(cat) = hit.snapshot.catalogue() else {
        return Err(());
    };
    let (found, root_live) = {
        let cat = std::sync::Arc::clone(&cat);
        let dir = directory.to_owned();
        let opened = w.path.clone();
        let check_root = hit.from_cache;
        tokio::task::spawn_blocking(move || {
            let live = !check_root || cat.root_live_for(&opened);
            let tree = if live { cat.by_directory(&dir).cloned() } else { None };
            (tree, live)
        })
        .await
        .unwrap_or((None, false))
    };
    if found.is_some() {
        return Ok(found);
    }
    if hit.from_cache && (!root_live || !hit.refreshed_on_miss) {
        let retry_mode =
            if root_live { inventory::ReadMode::RefreshOnMiss(hit.generation) } else { inventory::ReadMode::Fresh };
        let fresh = crate::diagnostics::suppress(inventory::http_read(app, w, retry_mode)).await.map_err(|_| ())?;
        let Some(cat) = fresh.snapshot.catalogue() else {
            return Err(());
        };
        let dir = directory.to_owned();
        return Ok(tokio::task::spawn_blocking(move || cat.by_directory(&dir).cloned()).await.unwrap_or(None));
    }
    Ok(None)
}

#[derive(Clone)]
pub(crate) enum OwnedProof {
    Root {
        directory: String,
        path: std::path::PathBuf,
        identity: String,
    },
    Linked {
        directory: String,
        root: std::path::PathBuf,
        tree: linked::Tree,
        root_tree: Option<linked::Tree>,
        stamp: u64,
        project: String,
        authority: ownership::DirectoryAuthority,
    },
}

impl OwnedProof {
    pub(crate) fn directory(&self) -> &str {
        match self {
            Self::Root { directory, .. } | Self::Linked { directory, .. } => directory.as_str(),
        }
    }

    pub(crate) fn authority(&self) -> Option<ownership::DirectoryAuthority> {
        match self {
            Self::Root { .. } => None,
            Self::Linked { authority, .. } => Some(*authority),
        }
    }

    pub(crate) fn same_authority(&self, other: &Self) -> bool {
        match (self, other) {
            (
                Self::Root { directory: d1, path: p1, identity: id1 },
                Self::Root { directory: d2, path: p2, identity: id2 },
            ) => d1 == d2 && p1 == p2 && id1 == id2,
            (
                Self::Linked {
                    directory: d1,
                    root: r1,
                    tree: t1,
                    root_tree: rt1,
                    stamp: s1,
                    project: p1,
                    authority: a1,
                },
                Self::Linked {
                    directory: d2,
                    root: r2,
                    tree: t2,
                    root_tree: rt2,
                    stamp: s2,
                    project: p2,
                    authority: a2,
                },
            ) => {
                d1 == d2
                    && r1 == r2
                    && s1 == s2
                    && p1 == p2
                    && a1 == a2
                    && t1.same_physical_checkout(t2)
                    && t1 == t2
                    && rt1 == rt2
            }
            _ => false,
        }
    }

    /// Watched checkout/admin paths paired with any directory identity already held in memory
    /// by this proof (zero extra filesystem syscalls).
    pub(crate) fn watch_targets(&self) -> Vec<(std::path::PathBuf, Option<String>)> {
        match self {
            Self::Root { path, identity, .. } => vec![(path.clone(), Some(identity.clone()))],
            Self::Linked { root, tree, root_tree, .. } => {
                let mut targets = tree.watch_targets(None);
                let root_targets = match root_tree {
                    Some(rt) => rt.watch_targets(Some(root)),
                    None => vec![(root.clone(), None)],
                };
                for (path, id) in root_targets {
                    if let Some((_, existing_id)) = targets.iter_mut().find(|(existing, _)| existing == &path) {
                        if existing_id.is_none() && id.is_some() {
                            *existing_id = id;
                        }
                    } else {
                        targets.push((path, id));
                    }
                }
                targets
            }
        }
    }

    pub(crate) fn fence_directories(&self) -> Vec<String> {
        match self {
            Self::Root { directory, path, .. } => {
                let mut dirs = vec![directory.clone()];
                let p = path.to_string_lossy().into_owned();
                if p != *directory {
                    dirs.push(p);
                }
                dirs
            }
            Self::Linked { directory, root, tree, .. } => {
                let mut dirs = vec![directory.clone()];
                for candidate in [tree.path.to_string_lossy().into_owned(), root.to_string_lossy().into_owned()] {
                    if !dirs.iter().any(|existing| existing == &candidate) {
                        dirs.push(candidate);
                    }
                }
                dirs
            }
        }
    }

    pub(crate) fn live(&self, app: &App) -> bool {
        match self {
            Self::Root { directory, path, identity } => {
                crate::fs_util::paths::canonicalize(directory).ok().as_ref() == Some(path)
                    && crate::fs_util::directory_identity(path).ok().as_deref() == Some(identity.as_str())
            }
            Self::Linked { directory, root, tree, root_tree, stamp, project, authority } => {
                authority.current(app)
                    && app.linked_events.lock().unwrap().valid(*stamp, Some(project))
                    && root_tree.as_ref().is_none_or(|rt| rt.live_for(root))
                    && crate::fs_util::paths::canonicalize(directory).ok().is_some_and(|p| tree.owns_path_live(&p))
            }
        }
    }
}

pub(crate) async fn confirmed_non_git_root(root: &std::path::Path) -> bool {
    let root_owned = root.to_path_buf();
    let live = tokio::task::spawn_blocking(move || {
        crate::fs_util::paths::canonicalize(&root_owned).ok().as_ref() == Some(&root_owned)
    })
    .await
    .unwrap_or(false);
    live && matches!(ownership::strict_common_directory(root).await, Ok(None))
}

async fn lookup_owned_tree_proof(
    app: &App,
    w: &Workspace,
    directory: &str,
    registered_first: bool,
    prechecked_local: Option<std::sync::Arc<inventory::Physical>>,
) -> Result<Option<(linked::Tree, Option<linked::Tree>, u64, String, ownership::DirectoryAuthority)>, ()> {
    if registered_first && !inventory::is_http_inventory_warm(app, w.id) {
        let authority = ownership::DirectoryAuthority::capture(app, w);
        let stamp = app.linked_events.lock().unwrap().stamp();
        if let Ok(hit) = Box::pin(crate::diagnostics::suppress(inventory::http_read_with_local(
            app,
            w,
            inventory::ReadMode::Registered,
            prechecked_local,
        )))
        .await
            && authority.current(app)
            && let inventory::HttpSnapshot::Git(cat) = hit.snapshot
        {
            let project = cat.project.clone();
            let dir = directory.to_owned();
            let opened = w.path.clone();
            let check_root = hit.from_cache;
            let found = tokio::task::spawn_blocking(move || {
                if check_root && !cat.root_live_for(&opened) {
                    return None;
                }
                cat.classify_directory(&dir).ok().flatten().cloned().map(|tree| (tree, cat.get("root").ok().cloned()))
            })
            .await
            .ok()
            .flatten();
            if let Some((tree, root_tree)) = found
                && authority.current(app)
            {
                return Ok(Some((tree, root_tree, stamp, project, authority)));
            }
        }
    }
    for _ in 0..3 {
        let authority = ownership::DirectoryAuthority::capture(app, w);
        let stamp = app.linked_events.lock().unwrap().stamp();
        let hit = Box::pin(crate::diagnostics::suppress(inventory::http_read(app, w, inventory::ReadMode::Validated)))
            .await
            .map_err(|_| ())?;
        if !authority.current(app) {
            continue;
        }
        let cat = match hit.snapshot {
            inventory::HttpSnapshot::Git(cat) => cat,
            inventory::HttpSnapshot::NonGit => {
                return if confirmed_non_git_root(&w.path).await { Ok(None) } else { Err(()) };
            }
            inventory::HttpSnapshot::MissingGit => return Err(()),
        };
        let project = cat.project.clone();
        let (found, root_live) = {
            let cat = std::sync::Arc::clone(&cat);
            let dir = directory.to_owned();
            let opened = w.path.clone();
            let check_root = hit.from_cache;
            tokio::task::spawn_blocking(move || {
                let live = !check_root || cat.root_live_for(&opened);
                if !live {
                    return (Err(()), false);
                }
                let classified = cat.classify_directory(&dir).map(|opt| {
                    opt.cloned().map(|tree| {
                        let root_tree = cat.get("root").ok().cloned();
                        (tree, root_tree)
                    })
                });
                (classified, true)
            })
            .await
            .unwrap_or((Err(()), false))
        };
        if let Ok(Some((tree, root_tree))) = found {
            if !authority.current(app) {
                continue;
            }
            return Ok(Some((tree, root_tree, stamp, project, authority)));
        }
        let needs_refresh = hit.from_cache && (!root_live || !hit.refreshed_on_miss || found.is_err());
        if needs_refresh {
            let retry_authority = ownership::DirectoryAuthority::capture(app, w);
            let retry_stamp = app.linked_events.lock().unwrap().stamp();
            let retry_mode = if root_live && found.is_ok() {
                inventory::ReadMode::RefreshOnMiss(hit.generation)
            } else {
                inventory::ReadMode::Fresh
            };
            let fresh = Box::pin(crate::diagnostics::suppress(inventory::http_read(app, w, retry_mode)))
                .await
                .map_err(|_| ())?;
            if !retry_authority.current(app) {
                continue;
            }
            let cat = match fresh.snapshot {
                inventory::HttpSnapshot::Git(cat) => cat,
                inventory::HttpSnapshot::NonGit => {
                    return if confirmed_non_git_root(&w.path).await { Ok(None) } else { Err(()) };
                }
                inventory::HttpSnapshot::MissingGit => return Err(()),
            };
            let fresh_project = cat.project.clone();
            let dir = directory.to_owned();
            let res = tokio::task::spawn_blocking(move || {
                cat.classify_directory(&dir).map(|opt| {
                    opt.cloned().map(|tree| {
                        let root_tree = cat.get("root").ok().cloned();
                        (tree, root_tree, retry_stamp, fresh_project, retry_authority)
                    })
                })
            })
            .await
            .unwrap_or(Err(()))?;
            if res.is_some() && !retry_authority.current(app) {
                continue;
            }
            return Ok(res);
        }
        return found.map(|_| None);
    }
    Err(())
}

pub(crate) fn is_inventory_warm(app: &App, w: &Workspace) -> bool {
    inventory::is_http_inventory_warm(app, w.id)
}

pub(crate) async fn owns_proof(app: &App, w: &Workspace, directory: &str) -> Result<Option<OwnedProof>, ()> {
    owns_proof_in(app, w, directory, false, None).await
}

pub(crate) async fn owns_proof_registered_first_with_local(
    app: &App,
    w: &Workspace,
    directory: &str,
    prechecked_local: Option<std::sync::Arc<inventory::Physical>>,
) -> Result<Option<OwnedProof>, ()> {
    owns_proof_in(app, w, directory, true, prechecked_local).await
}

async fn owns_proof_in(
    app: &App,
    w: &Workspace,
    directory: &str,
    registered_first: bool,
    prechecked_local: Option<std::sync::Arc<inventory::Physical>>,
) -> Result<Option<OwnedProof>, ()> {
    if !crate::fs_util::paths::admits_for(&app.scope, &w.path, directory) {
        return Ok(None);
    }
    if w.location["directory"] == directory {
        let dir_owned = directory.to_owned();
        let expected_path = w.path.clone();
        let checked = tokio::task::spawn_blocking(move || match crate::fs_util::paths::canonicalize(&dir_owned) {
            Ok(path) if path == expected_path => {
                crate::fs_util::directory_identity(&path).map(|identity| Some((path, identity))).map_err(|_| ())
            }
            Ok(_) => Ok(None),
            Err(err) if matches!(err.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) => {
                Ok(None)
            }
            Err(_) => Err(()),
        })
        .await
        .map_err(|_| ())??;
        return Ok(checked.map(|(path, identity)| OwnedProof::Root {
            directory: directory.to_owned(),
            path,
            identity,
        }));
    }
    // Enforce lexical confinement under app.scope BEFORE any filesystem access so out-of-scope
    // paths and aliases cannot be probed or admitted.
    if !crate::fs_util::paths::admits_scoped_for(&app.scope, &w.path, directory) {
        return Ok(None);
    }
    let dir_owned = directory.to_owned();
    let canon =
        tokio::task::spawn_blocking(move || crate::fs_util::paths::canonicalize(&dir_owned)).await.map_err(|_| ())?;
    let path = match canon {
        Ok(path) => path,
        Err(err) if matches!(err.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) => {
            return Ok(None);
        }
        Err(_) => return Err(()),
    };
    if !path.starts_with(&app.scope) {
        return Ok(None);
    }
    Ok(Box::pin(lookup_owned_tree_proof(app, w, directory, registered_first, prechecked_local)).await?.map(
        |(tree, root_tree, stamp, project, authority)| OwnedProof::Linked {
            directory: directory.to_owned(),
            root: w.path.clone(),
            tree,
            root_tree,
            stamp,
            project,
            authority,
        },
    ))
}

pub(crate) async fn owns_checked(app: &App, w: &Workspace, directory: &str) -> Result<bool, ()> {
    owns_proof(app, w, directory).await.map(|proof| proof.is_some())
}

pub async fn owns(app: &App, w: &Workspace, directory: &str) -> bool {
    owns_checked(app, w, directory).await.unwrap_or(false)
}

#[cfg(test)]
mod root_probe_tests;
