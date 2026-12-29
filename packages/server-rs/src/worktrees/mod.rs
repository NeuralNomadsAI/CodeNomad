//! The checkouts a workspace owns: its folder and linked worktrees (`inventory`,
//! `linked`), location ownership (`ownership`) and the deletion fence (`fence`).
mod exact_root_cache;
pub(crate) mod exclude;
pub mod fence;
#[cfg(test)]
pub(crate) mod fence_test_trace;
mod inventory;
pub mod linked;
pub mod ownership;
mod proof;
mod proof_batch;
mod subfolder;

pub(crate) use inventory::{Physical, ScopeRoot, emit_git_changed, scope_root};
pub use proof::owns;
pub(crate) use proof::{
    OwnedProof, confirmed_non_git_root, is_inventory_warm, owns_checked, owns_proof,
    owns_proof_registered_first_with_local,
};
pub(crate) use proof_batch::{SessionListBatchError, verify_session_list_batch};
pub(crate) use subfolder::{conversation_proof, plain_subfolder, settle_location};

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
    match crate::git_exec::CheckoutProbe::TopLevel.read(&workspace.path).await {
        Ok(output) if output.code == 0 => Ok(None),
        Ok(output) if output.not_a_repository() => Ok(Some(true)),
        Err(err) if crate::git_exec::is_missing_git(&err) => Ok(Some(false)),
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
    if !exact_root_cache::has_override_env() {
        let warm_revision = inventory::revision(app);
        let warm_ceiling = exact_root_cache::ceiling_env();
        if let Some(snapshot) = inventory::warm_http_snapshot(app, workspace) {
            match snapshot {
                inventory::HttpSnapshot::Git(cat) => {
                    let opened = workspace.path.clone();
                    if tokio::task::spawn_blocking(move || cat.root_and_main_live_for(&opened)).await.unwrap_or(false)
                        && inventory::revision(app) == warm_revision
                        && !exact_root_cache::has_override_env()
                        && exact_root_cache::ceiling_env() == warm_ceiling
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
    let ceiling = exact_root_cache::ceiling_env();
    match inventory::probe_root_checkout(workspace).await? {
        inventory::RootCheckout::NonGit | inventory::RootCheckout::MissingGit => Ok(true),
        inventory::RootCheckout::FallbackNonGit => Err(probe_error()),
        inventory::RootCheckout::Git(Err(_)) => Ok(false),
        inventory::RootCheckout::Git(Ok(local)) => {
            if let Some((endpoint, local, main)) = inventory::root_supported_with(app, workspace, *local).await {
                exact_root_cache::store(app, workspace, &endpoint, revision, ceiling, local, main);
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
    if !crate::opencode_wire::valid_id(project) || project == "global" {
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
    endpoint: &std::sync::Arc<crate::opencode_wire::Endpoint>,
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
    endpoint: &std::sync::Arc<crate::opencode_wire::Endpoint>,
    path: std::path::PathBuf,
) -> EventOwnership {
    if path == w.path {
        return EventOwnership::Owned;
    }
    let external = !path.starts_with(&w.path);
    // Streamed text never waits for Git when the last known catalogue, checked on disk, or
    // the filesystem alone can answer.
    let listed = match inventory::last_known_catalogue(app, w, Some(endpoint)) {
        inventory::LastKnownLookup::Git(catalogue) => {
            ownership::catalogue_owns_event_if_root_live(catalogue, w.path.clone(), path.clone(), external).await
        }
        _ => None,
    };
    if listed == Some(true) {
        inventory::trigger_background_sse_refresh(app, w, endpoint);
        return EventOwnership::Owned;
    }
    let (scope, opened, target) = (app.scope.clone(), w.path.clone(), path.clone());
    let proved = tokio::task::spawn_blocking(move || ownership::fs_event_owner(&scope, &opened, &target)).await;
    match proved.ok().flatten() {
        Some(true) if !inventory::git_unusable(app, w.id) => {
            inventory::trigger_background_sse_refresh(app, w, endpoint);
            return EventOwnership::Owned;
        }
        Some(false) => return EventOwnership::NotOwned,
        // A layout left to Git keeps a warm catalogue's refusal instead of probing per event.
        None if listed == Some(false) && app.linked_events.lock().unwrap().cached(w.id, endpoint).is_some() => {
            inventory::trigger_background_sse_refresh(app, w, endpoint);
            return EventOwnership::NotOwned;
        }
        _ => {}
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
    /// A read recognised the opened folder: `owns_now` accepts any spelling of it.
    any_spelling: bool,
    /// The folder inside the checkout that a read proved, below its project folder.
    folder: Option<std::path::PathBuf>,
}

impl VerifiedPlacement {
    pub(super) fn with_tree(tree: linked::Tree) -> Self {
        Self { slug: tree.slug.clone(), tree: Some(tree), any_spelling: false, folder: None }
    }

    /// Re-verifies live ownership of `directory` against the already-validated checkout
    /// (`owns()` parity without repeating `catalogue()`).
    pub fn owns_now(&self, scope: &std::path::Path, w: &Workspace, directory: &str) -> bool {
        if (self.any_spelling || w.location["directory"] == directory)
            && crate::fs_util::paths::admits_for(scope, &w.path, directory)
            && crate::bench::checked_fixture_path(std::path::Path::new(directory))
                .and_then(crate::fs_util::paths::canonicalize)
                .ok()
                .as_ref()
                == Some(&w.path)
        {
            return true;
        }
        let Some(path) = crate::fs_util::paths::canonical_for(scope, &w.path, directory) else { return false };
        // The same proved folder needs no second discovery, only its checkout still live.
        if self.folder.as_ref() == Some(&path) {
            return path.starts_with(scope) && self.tree.as_ref().is_none_or(|tree| tree.owns_path(&tree.path));
        }
        let Some(tree) = &self.tree else { return false };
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
    placement_for(app, w, location, false).await
}

/// [`owns`] for a request location; a read is answered like a session placement, without
/// awaiting Git, and admits the folders inside a checkout.
pub(crate) async fn owns_location(app: &App, w: &Workspace, directory: &str, read: bool) -> bool {
    if read {
        // Boxed: the proxy routes run on a 1 MiB stack.
        Box::pin(placement_for(app, w, &json!({"directory": directory}), true)).await.is_ok()
    } else {
        Box::pin(owns(app, w, directory)).await
    }
}

/// `read` answers a conversation read, or a write of its row alone, from the filesystem and the last
/// known catalogue without awaiting Git. Other writes and cleanup pass `false` and keep the fresh proof.
pub(crate) async fn placement_for(
    app: &App,
    w: &Workspace,
    location: &serde_json::Value,
    read: bool,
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
    // A read recognises the opened folder under any spelling.
    if (read || w.location["directory"] == directory) && path == w.path {
        return Ok(VerifiedPlacement { slug: "root".into(), tree: None, any_spelling: read, folder: None });
    }
    if read && path.starts_with(&app.scope) {
        match ownership::resolve_read_placement(app, w, &path).await {
            ownership::FastPlacement::Owned(verified) => return Ok(verified),
            ownership::FastPlacement::NotOwned { elsewhere } => return Err(elsewhere),
            ownership::FastPlacement::Indeterminate => {}
        }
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
        return Ok(VerifiedPlacement::with_tree(tree));
    }
    // A Git configuration include can leave the filesystem check undecided.
    // After a successful inventory miss, only two distinct repositories prove a nested move.
    if read && path.starts_with(&w.path) && path.starts_with(&app.scope) {
        let (source, target) = tokio::join!(ownership::common_directory(&w.path), ownership::common_directory(&path));
        return Err(matches!((source, target), (Some(a), Some(b)) if a != b));
    }
    // Reads already admitted the folders inside a checkout; writes stay closed to
    // them, and a non-Git folder fails rather than refuses.
    Err(!path.starts_with(&w.path) && crate::worktrees::linked::readable_checkout(&path).await)
}

async fn lookup_owned_tree(app: &App, w: &Workspace, directory: &str) -> Result<Option<linked::Tree>, ()> {
    if !inventory::is_http_inventory_warm(app, w.id)
        && let Ok(hit) =
            Box::pin(crate::diagnostics::suppress(inventory::http_read(app, w, inventory::ReadMode::Registered))).await
    {
        match hit.snapshot {
            inventory::HttpSnapshot::Git(cat) => {
                let dir = directory.to_owned();
                let opened = w.path.clone();
                let check_root = hit.from_cache;
                let found = tokio::task::spawn_blocking(move || {
                    let live = !check_root || cat.root_live_for(&opened);
                    if live { cat.by_directory(&dir).cloned() } else { None }
                })
                .await
                .unwrap_or(None);
                if found.is_some() {
                    return Ok(found);
                }
                if !hit.registered_only && !hit.from_cache {
                    return Ok(None);
                }
            }
            inventory::HttpSnapshot::NonGit | inventory::HttpSnapshot::MissingGit => {
                if !hit.from_cache {
                    return Err(());
                }
            }
        }
    }
    let hit = Box::pin(crate::diagnostics::suppress(inventory::http_read(app, w, inventory::ReadMode::Validated)))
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
        let fresh =
            Box::pin(crate::diagnostics::suppress(inventory::http_read(app, w, retry_mode))).await.map_err(|_| ())?;
        let Some(cat) = fresh.snapshot.catalogue() else {
            return Err(());
        };
        let dir = directory.to_owned();
        return Ok(tokio::task::spawn_blocking(move || cat.by_directory(&dir).cloned()).await.unwrap_or(None));
    }
    Ok(None)
}

#[cfg(test)]
mod proof_batch_tests;
#[cfg(test)]
mod root_probe_tests;
