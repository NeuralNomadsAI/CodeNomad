//! The checkout inventory: `git worktree list` joined to native projects, cached for event routing.
mod cache;
mod layout;
mod scan;
mod tree;

use super::linked::{conflict, native, native_error, physical, silent_native_error};
use crate::{App, Error, Workspace};
use axum::http::Method;
pub use cache::{EventCache, blocking_invalidation, event_catalogue_at, forget, invalidate, invalidate_blocking};
pub(crate) use cache::{
    HttpSnapshot, ReadMode, emit_git_changed, emit_worktrees_changed, http_read, http_read_with_local,
    is_discovery_inventory_warm, is_http_inventory_warm, warm_http_snapshot,
};
pub(super) use cache::{
    authority_revision, event_revision, history_catalogue, http_list, media_http_read, receipt_catalogue, revision,
};
pub use layout::readable_checkout;
pub(super) use layout::{CONFIG_CHANGED_ERROR, inventory_read};
pub(crate) use layout::{Physical, RootCheckout, probe_root_checkout};
use layout::{checkout, config_changed_error, git_layout_gone};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
pub use tree::{Catalogue, Tree, scope};

const REFRESH_TIMEOUT: Duration = Duration::from_secs(30);
pub(super) const SCAN_TIMEOUT: Duration = REFRESH_TIMEOUT;
const ROOT_REGISTRATION_MISSING: &str = "worktree_root_registration_missing";

#[derive(Clone, Copy, PartialEq, Eq)]
enum CatalogueRead {
    Refresh,
    Listed,
    Registered,
}

impl CatalogueRead {
    fn discovery(refresh: bool) -> Self {
        if refresh { Self::Refresh } else { Self::Listed }
    }
}

struct Root {
    project: String,
    local: Physical,
    main: Physical,
}
async fn catalogue_native(
    app: &App,
    w: &Workspace,
    endpoint: Option<&Arc<crate::opencode::Endpoint>>,
    method: Method,
    path: &str,
    query: &[(&str, &str)],
    body: Option<Value>,
    max: usize,
    timeout: std::time::Duration,
) -> Result<Value, Error> {
    let Some(endpoint) = endpoint else { return native(app, method, path, query, body, max).await };
    let current = || app.native.current(endpoint) && app.workspace(&w.id.to_string()).is_ok();
    if !current() {
        return Err(native_error());
    }
    let url = endpoint.url.join(path).map_err(|_| native_error())?;
    let request = app.native.client.request(method, url).basic_auth("opencode", Some(&endpoint.password));
    // Keep the HTTP transport future off the caller's stack in debug builds.
    let result = Box::pin(super::linked::send_with_timeout(request, query, body, max, timeout)).await?;
    current().then_some(result).ok_or_else(|| native_error())
}

async fn root_at(
    app: &App,
    w: &Workspace,
    scoped: bool,
    endpoint: Option<&Arc<crate::opencode::Endpoint>>,
    timeout: std::time::Duration,
    prechecked_local: Option<Physical>,
) -> Result<Root, Error> {
    let native_dir = w.location["directory"].as_str().ok_or_else(|| native_error())?;
    let here = catalogue_native(
        app,
        w,
        endpoint,
        Method::GET,
        "/api/location",
        &[("location[directory]", native_dir)],
        None,
        128 * 1024,
        timeout,
    )
    .await?;
    let project =
        here["project"]["id"].as_str().filter(|p| crate::opencode::valid_id(p)).ok_or_else(|| native_error())?;
    let local = match prechecked_local {
        Some(local) => local,
        None => checkout(&w.path).await?,
    };
    let main_raw = here["project"]["canonical"].as_str().map(str::to_owned).ok_or_else(|| native_error())?;
    let here_dir_raw = here["directory"].as_str().map(str::to_owned);
    let project_dir_raw = here["project"]["directory"].as_str().map(str::to_owned);
    let (main_path, here_dir, project_dir) = inventory_read(move || {
        (physical(&main_raw), here_dir_raw.as_deref().and_then(physical), project_dir_raw.as_deref().and_then(physical))
    })
    .await
    .map_err(|_| native_error())?;
    let main_path = main_path.ok_or_else(|| native_error())?;
    let main = if main_path == local.root { local.clone() } else { checkout(&main_path).await? };
    if here_dir.as_ref() != Some(&w.path)
        || project_dir.as_ref() != Some(&local.root)
        || main.root != main_path
        || main.admin != main.common
        || main.common != local.common
        || main.common_id != local.common_id
        || scoped && (!main_path.starts_with(&app.scope) || !local.root.starts_with(&app.scope))
    {
        return Err(conflict("Workspace and native project do not share a checkout"));
    }
    let opened_path = w.path.clone();
    let (live_ok, local, main) = inventory_read(move || {
        let ok = local.live_for(&opened_path) && main.live();
        (ok, local, main)
    })
    .await
    .map_err(|_| native_error())?;
    if !live_ok {
        return Err(native_error());
    }
    Ok(Root { project: project.into(), local, main })
}
/// Root-only session mutations need the opened checkout's proof, independent of sibling inventory size.
pub(crate) async fn root_supported_with(app: &App, w: &Workspace, local: Physical) -> bool {
    crate::automation::diagnostics::suppress(root_at(app, w, true, None, SCAN_TIMEOUT, Some(local))).await.is_ok()
}
pub(crate) enum ScopeRoot {
    Git(String, Arc<Physical>),
    NonGit,
    MissingGit,
}

/// Validates only the opened workspace root for scoped catalogue queries when no warm
/// inventory snapshot is available, avoiding a full sibling worktree refresh/scan.
pub(crate) async fn scope_root(
    app: &App,
    w: &Workspace,
    endpoint: &Arc<crate::opencode::Endpoint>,
    deadline: tokio::time::Instant,
) -> Result<ScopeRoot, ()> {
    let probed = tokio::time::timeout_at(deadline, crate::automation::diagnostics::suppress(probe_root_checkout(w)))
        .await
        .map_err(|_| ())?
        .map_err(|_| ())?;
    match probed {
        RootCheckout::Git(Ok(local)) => {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Err(());
            }
            let root = tokio::time::timeout_at(
                deadline,
                crate::automation::diagnostics::suppress(root_at(
                    app,
                    w,
                    true,
                    Some(endpoint),
                    remaining,
                    Some(*local),
                )),
            )
            .await
            .map_err(|_| ())?
            .map_err(|_| ())?;
            Ok(ScopeRoot::Git(root.project, Arc::new(root.local)))
        }
        RootCheckout::NonGit | RootCheckout::FallbackNonGit => Ok(ScopeRoot::NonGit),
        RootCheckout::MissingGit => Ok(ScopeRoot::MissingGit),
        RootCheckout::Git(Err(_)) => Err(()),
    }
}

#[cfg(test)]
pub(in crate::worktrees) fn root_verifier_uses_filesystem(config: &str) -> bool {
    matches!(scan::root_verifier(config), scan::RootVerifier::Filesystem)
}
pub async fn catalogue(app: &App, w: &Workspace, refresh: bool) -> Result<Catalogue, Error> {
    catalogue_in(app, w, refresh, true, None).await
}

async fn catalogue_in(
    app: &App,
    w: &Workspace,
    refresh: bool,
    scoped: bool,
    prechecked_local: Option<Physical>,
) -> Result<Catalogue, Error> {
    let deadline = tokio::time::Instant::now() + SCAN_TIMEOUT;
    let endpoint = app.native.acquire(deadline).await.map_err(|_| native_error())?;
    let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
    if remaining.is_zero() {
        return Err(native_error());
    }
    catalogue_in_at(app, w, CatalogueRead::discovery(refresh), scoped, Some(&endpoint), remaining, prechecked_local)
        .await
}

pub(crate) async fn catalogue_at(
    app: &App,
    w: &Workspace,
    refresh: bool,
    endpoint: Option<&Arc<crate::opencode::Endpoint>>,
    timeout: std::time::Duration,
) -> Result<Catalogue, Error> {
    catalogue_in_at(app, w, CatalogueRead::discovery(refresh), true, endpoint, timeout, None).await
}

async fn catalogue_in_at(
    app: &App,
    w: &Workspace,
    read: CatalogueRead,
    scoped: bool,
    endpoint: Option<&Arc<crate::opencode::Endpoint>>,
    timeout: std::time::Duration,
    prechecked_local: Option<Physical>,
) -> Result<Catalogue, Error> {
    let deadline = tokio::time::Instant::now() + timeout;
    tokio::time::timeout_at(deadline, async {
        let remaining_budget = || {
            let left = deadline.saturating_duration_since(tokio::time::Instant::now());
            if left.is_zero() { Err(native_error()) } else { Ok(left) }
        };
        let Root { project, local, main } =
            root_at(app, w, scoped, endpoint, remaining_budget()?, prechecked_local).await?;
        let config = scan::effective_config(&local.root).await?;
        let verifier = scan::root_verifier(&config);
        let native_dir = w.location["directory"].as_str().ok_or_else(|| native_error())?;
        let project = project.as_str();
        let tail = w.path.strip_prefix(&local.root).map_err(|_| native_error())?;
        if read == CatalogueRead::Refresh {
            let refresh_budget = remaining_budget()?.min(REFRESH_TIMEOUT);
            catalogue_native(
                app,
                w,
                endpoint,
                Method::POST,
                "/api/worktree/refresh",
                &[],
                Some(json!({"projectID":project})),
                16384,
                refresh_budget,
            )
            .await?;
        }
        // The reference lists every registration; only the response sizes are bounded.
        let listing = if read != CatalogueRead::Listed {
            Some(
                tokio::time::timeout_at(deadline, cache::native_list_gate(app, w.id).lock_owned())
                    .await
                    .map_err(|_| native_error())?,
            )
        } else {
            None
        };
        let remaining = remaining_budget()?;
        let observation = cache::next_observation();
        let entries = catalogue_native(
            app,
            w,
            endpoint,
            Method::GET,
            "/api/worktree",
            &[("projectID", project)],
            None,
            4 << 20,
            remaining,
        )
        .await;
        drop(listing);
        let entries = entries?;
        #[cfg(test)]
        cache::after_native_list().await;
        let entries = entries.as_array().ok_or_else(|| native_error())?;
        let service_roots: Vec<String> = entries
            .iter()
            .map(|entry| entry["directory"].as_str().map(str::to_owned).ok_or_else(|| native_error()))
            .collect::<Result<Vec<_>, _>>()?;
        let annotations =
            crate::git::run(&main.root, &["worktree", "list", "--porcelain", "-z"], 4 << 20).await?.ok()?.text();
        let scope_for_resolve = app.scope.clone();
        let local_root = local.root.clone();
        let (candidates, root_registered) = inventory_read(move || {
            let snapshot: HashMap<PathBuf, String> = annotations
                .split("\0\0")
                .filter_map(|s| Some((physical(s.split('\0').next()?.strip_prefix("worktree ")?)?, s.to_owned())))
                .collect();
            let mut seen = HashSet::new();
            let mut resolved = Vec::new();
            let mut root_registered = false;
            for service_root in service_roots {
                let Some(root) = physical(&service_root) else { continue };
                root_registered |= root == local_root;
                if scoped && !root.starts_with(&scope_for_resolve) || !seen.insert(root.clone()) {
                    continue;
                }
                let Some(meta) = snapshot.get(&root).cloned() else { continue };
                resolved.push((service_root, root, meta));
            }
            (resolved, root_registered)
        })
        .await
        .map_err(|_| native_error())?;
        if read == CatalogueRead::Registered && !root_registered {
            let (status, mut body) = silent_native_error();
            body["reason"] = json!(ROOT_REGISTRATION_MISSING);
            return Err((status, body));
        }
        let verified_roots: Vec<_> = scan::bounded(candidates, |(service_root, root, meta)| {
            let (local, main) = (&local, &main);
            async move {
                let check = if root == local.root {
                    local.clone()
                } else if root == main.root {
                    main.clone()
                } else {
                    let Some(check) = scan::sibling_checkout(&root, &app.scope, verifier).await? else {
                        return Ok(None);
                    };
                    check
                };
                Ok((check.root == root && check.common == local.common && check.common_id == local.common_id)
                    .then_some((service_root, root, meta, check)))
            }
        })
        .await?
        .into_iter()
        .flatten()
        .collect();
        let repo_layouts: Arc<Vec<Physical>> =
            Arc::new(verified_roots.iter().map(|(_, _, _, check)| check.clone()).collect());
        let mut checked: Vec<_> = scan::bounded(verified_roots, |(service_root, root, meta, check)| {
            let (repo_layouts, opened) = (repo_layouts.clone(), root == local.root);
            async move {
                let service_root = service_root.as_str();
                let meta = meta.as_str();
                let projected = if tail.as_os_str().is_empty() { root.clone() } else { root.join(tail) };
                let (check, tree_path, id, projected_link, nested_missing) = {
                    let root = root.clone();
                    let projected = projected.clone();
                    let scope = app.scope.clone();
                    match inventory_read(move || {
                        if !check.live() {
                            // A layout that vanished mid-scan is omitted; a config change rejects the
                            // whole scan rather than publishing a partial inventory (TS `git-worktrees.ts:128-135`).
                            return if git_layout_gone(&root) { Ok(None) } else { Err(config_changed_error()) };
                        }
                        let (tree_path, id, projected_link, nested_missing) = match dunce::canonicalize(&projected) {
                            Ok(real) if real == projected && real.is_dir() => {
                                match crate::files::directory_identity(&projected) {
                                    Ok(value) => (projected, Some(value), None, false),
                                    Err(_) if !opened && !root.starts_with(&scope) => (projected, None, None, true),
                                    Err(_) => return Err(native_error()),
                                }
                            }
                            // TS resolves a sibling worktree's symlinked projected subfolder and admits it
                            // for media/history ownership when its target stays inside a verified worktree
                            // of the same repo (`manager.ts:582-605`, `worktree-directory.ts:248-278`).
                            // When its target lies outside verified checkouts or outside `scope`, TS still
                            // keeps the sibling checkout descriptor in `/worktrees` with
                            // `nestedFolderMissing: false` (`native-worktrees.ts:159-181`) while ownership
                            // refuses the foreign target.
                            Ok(real) if !opened && real.is_dir() => {
                                if real.starts_with(&scope)
                                    && let Some(target_layout) = repo_layouts
                                        .iter()
                                        .filter(|layout| real.starts_with(&layout.root))
                                        .max_by_key(|layout| layout.root.as_os_str().len())
                                {
                                    match crate::files::directory_identity(&real) {
                                        Ok(value) => (
                                            projected.clone(),
                                            None,
                                            Some(Box::new((projected, real, target_layout.clone(), value))),
                                            false,
                                        ),
                                        Err(_) => return Ok(None),
                                    }
                                } else {
                                    (projected, None, None, false)
                                }
                            }
                            Ok(real) if !opened && (real.is_file() || !root.starts_with(&scope)) => {
                                (projected, None, None, true)
                            }
                            Ok(_) if !opened => return Ok(None),
                            Ok(_) => return Err(conflict("Projected worktree directory is not physically owned")),
                            Err(_) => (projected, None, None, true),
                        };
                        Ok(Some((check, tree_path, id, projected_link, nested_missing)))
                    })
                    .await
                    .map_err(|_| native_error())??
                    {
                        Some(tuple) => tuple,
                        None => return Ok(None),
                    }
                };
                let service = if opened {
                    native_dir.to_string()
                } else if tail.as_os_str().is_empty() {
                    service_root.to_string()
                } else {
                    Path::new(service_root).join(tail).to_str().ok_or_else(|| native_error())?.into()
                };
                let digest = format!("{:x}", Sha256::digest(super::linked::host(&root)?.as_bytes()));
                let slug = if opened { "root".into() } else { format!("worktree-{}", &digest[..20]) };
                let field = |prefix: &str| meta.split('\0').find_map(|s| s.strip_prefix(prefix)).map(str::to_owned);
                Ok(Some(Tree {
                    path: tree_path,
                    service,
                    slug,
                    identity: id.clone(),
                    nested_missing,
                    service_root: service_root.into(),
                    removable: !opened && check.admin != check.common,
                    layout: check,
                    projected_link,
                    branch: field("branch refs/heads/"),
                    head: field("HEAD ").filter(|s| s.bytes().any(|b| b != b'0')),
                    locked: meta.split('\0').any(|s| s == "locked" || s.starts_with("locked ")),
                }))
            }
        })
        .await?
        .into_iter()
        .flatten()
        .collect();
        app.workspace(&w.id.to_string())?;
        if !checked.iter().any(|t| t.slug == "root" && !t.nested_missing) {
            return Err(native_error());
        }
        // The filesystem path still depends on shared, global and included Git
        // configuration. Recheck it and the individual layout stamps before publication.
        if scan::effective_config(&local.root).await? != config {
            return Err(config_changed_error());
        }
        let layouts: Vec<Physical> = std::iter::once(local)
            .chain(std::iter::once(main.clone()))
            .chain(checked.iter().map(|t| t.layout.clone()))
            .collect();
        scan::bounded(layouts, |layout| async move {
            if inventory_read(move || layout.live()).await.map_err(|_| native_error())? {
                Ok(())
            } else {
                Err(config_changed_error())
            }
        })
        .await?;
        checked.sort_by_key(|t| (t.slug != "root", t.branch.clone(), t.slug.clone()));
        Ok(Catalogue::new(project.into(), checked, main.root.join(".codenomad/worktrees"), main.root, observation))
    })
    .await
    .map_err(|_| native_error())?
}
