//! Native HTTP transport, checkout root proof resolution, and root-only workspace probes.
use super::{
    PrefetchedLocation, SCAN_TIMEOUT, ScanContext,
    layout::{Physical, RootCheckout, checkout, inventory_read, probe_root_checkout},
    remaining_budget,
    timing::{Phase, ScanPhases},
};
use crate::{
    App, Error, Workspace,
    worktrees::linked::{self, conflict, native_error, physical_git},
};
use axum::http::Method;
use futures_util::future::BoxFuture;
use serde_json::Value;
use std::{path::PathBuf, sync::Arc, time::Duration};

pub(super) struct Root {
    pub(super) project: String,
    pub(super) local: Physical,
    pub(super) main: Physical,
}

pub(super) fn start_prefetched_location(
    ctx: &ScanContext,
    w: &Workspace,
    endpoint: &Arc<crate::opencode_wire::Endpoint>,
    deadline: tokio::time::Instant,
    phases: &ScanPhases,
) -> Option<BoxFuture<'static, Result<(Value, Duration), Error>>> {
    let native_dir = w.location["directory"].as_str()?.to_owned();
    let ctx = ctx.clone();
    let w = w.clone();
    let endpoint = Arc::clone(endpoint);
    Some(Box::pin(ScanPhases::sibling(Some(phases), Phase::Location, async move {
        let timeout = remaining_budget(deadline)?;
        let started = std::time::Instant::now();
        let here = catalogue_native(
            &ctx,
            &w,
            Some(&endpoint),
            Method::GET,
            "/api/location",
            &[("location[directory]", native_dir.as_str())],
            None,
            128 * 1024,
            timeout,
        )
        .await?;
        Ok::<_, Error>((here, started.elapsed()))
    })))
}

pub(super) async fn catalogue_native(
    ctx: &ScanContext,
    w: &Workspace,
    endpoint: Option<&Arc<crate::opencode_wire::Endpoint>>,
    method: Method,
    path: &str,
    query: &[(&str, &str)],
    body: Option<Value>,
    max: usize,
    timeout: std::time::Duration,
) -> Result<Value, Error> {
    let Some(endpoint) = endpoint else {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        let endpoint = ctx.native.acquire(deadline).await.map_err(|_| native_error())?;
        let url = endpoint.url.join(path).map_err(|_| native_error())?;
        let request = ctx.native.client().request(method, url).basic_auth("opencode", Some(&endpoint.password));
        return Box::pin(linked::send(request, query, body, max)).await;
    };
    let current = || ctx.native.current(endpoint) && ctx.workspace_valid(w.id);
    if !current() {
        return Err(native_error());
    }
    let url = endpoint.url.join(path).map_err(|_| native_error())?;
    let request = ctx.native.client().request(method, url).basic_auth("opencode", Some(&endpoint.password));
    // Keep the HTTP transport future off the caller's stack in debug builds.
    let result = Box::pin(linked::send_with_timeout(request, query, body, max, timeout)).await?;
    current().then_some(result).ok_or_else(|| native_error())
}

async fn root_from_location(
    ctx: &ScanContext,
    w: &Workspace,
    scoped: bool,
    local: Physical,
    prechecked_main: Option<Physical>,
    here: Value,
) -> Result<Root, Error> {
    let project =
        here["project"]["id"].as_str().filter(|p| crate::opencode_wire::valid_id(p)).ok_or_else(|| native_error())?;
    let main_raw = here["project"]["canonical"].as_str().map(str::to_owned).ok_or_else(|| native_error())?;
    let here_dir_raw = here["directory"].as_str().map(str::to_owned);
    let project_dir_raw = here["project"]["directory"].as_str().map(str::to_owned);
    let scope = if scoped { ctx.scope.clone() } else { PathBuf::new() };
    let anchor = w.path.clone();
    let (main_path, here_dir, project_dir) = inventory_read(move || {
        (
            physical_git(&scope, &anchor, &main_raw),
            here_dir_raw.as_deref().and_then(|s| physical_git(&scope, &anchor, s)),
            project_dir_raw.as_deref().and_then(|s| physical_git(&scope, &anchor, s)),
        )
    })
    .await
    .map_err(|_| native_error())?;
    let main_path = main_path.ok_or_else(|| native_error())?;
    let main = if main_path == local.root {
        local.clone()
    } else if let Some(cached) = prechecked_main.filter(|m| m.root == main_path) {
        cached
    } else {
        checkout(&main_path).await?
    };
    if here_dir.as_ref() != Some(&w.path)
        || project_dir.as_ref() != Some(&local.root)
        || main.root != main_path
        || main.admin != main.common
        || main.common != local.common
        || main.common_id != local.common_id
        || scoped && (!main_path.starts_with(&ctx.scope) || !local.root.starts_with(&ctx.scope))
    {
        return Err(conflict("Workspace and native project do not share a checkout"));
    }
    let opened_path = w.path.clone();
    let (live_ok, local, main) = inventory_read(move || {
        let ok = local.live_with_main_for(&opened_path, &main);
        (ok, local, main)
    })
    .await
    .map_err(|_| native_error())?;
    if !live_ok {
        return Err(native_error());
    }
    Ok(Root { project: project.into(), local, main })
}

async fn root_at(
    ctx: &ScanContext,
    w: &Workspace,
    scoped: bool,
    endpoint: Option<&Arc<crate::opencode_wire::Endpoint>>,
    timeout: std::time::Duration,
    prechecked_local: Option<Physical>,
    phases: Option<&mut ScanPhases>,
) -> Result<Root, Error> {
    root_at_with_prefetched(ctx, w, scoped, endpoint, timeout, prechecked_local, None, None, phases).await
}

pub(super) async fn root_at_with_prefetched(
    ctx: &ScanContext,
    w: &Workspace,
    scoped: bool,
    endpoint: Option<&Arc<crate::opencode_wire::Endpoint>>,
    timeout: std::time::Duration,
    prechecked_local: Option<Physical>,
    prechecked_main: Option<Physical>,
    prefetched_location: Option<PrefetchedLocation>,
    mut phases: Option<&mut ScanPhases>,
) -> Result<Root, Error> {
    let native_dir = w.location["directory"].as_str().ok_or_else(|| native_error())?;
    let (here, local) = match prechecked_local {
        Some(local) => {
            let here = match prefetched_location {
                Some(PrefetchedLocation::Done(res)) => {
                    let (here, loc_elapsed) = res?;
                    if let Some(p) = phases.as_deref_mut() {
                        p.record(Phase::Location, loc_elapsed);
                    }
                    here
                }
                Some(PrefetchedLocation::InFlight(loc_fut)) => {
                    let (here, loc_elapsed) = loc_fut.await?;
                    if let Some(p) = phases.as_deref_mut() {
                        p.record(Phase::Location, loc_elapsed);
                    }
                    here
                }
                None => {
                    if let Some(p) = phases.as_deref_mut() {
                        p.enter(Phase::Location);
                    }
                    catalogue_native(
                        ctx,
                        w,
                        endpoint,
                        Method::GET,
                        "/api/location",
                        &[("location[directory]", native_dir)],
                        None,
                        128 * 1024,
                        timeout,
                    )
                    .await?
                }
            };
            if let Some(p) = phases.as_deref_mut() {
                p.enter(Phase::RootProof);
            }
            (here, local)
        }
        None => {
            if let Some(p) = phases.as_deref_mut() {
                p.enter(Phase::Location);
            }
            let location_fut = async {
                match prefetched_location {
                    Some(PrefetchedLocation::Done(res)) => res,
                    Some(PrefetchedLocation::InFlight(loc_fut)) => loc_fut.await,
                    None => {
                        let started = std::time::Instant::now();
                        let res = catalogue_native(
                            ctx,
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
                        Ok::<_, Error>((res, started.elapsed()))
                    }
                }
            };
            let checkout_fut = ScanPhases::sibling(phases.as_deref(), Phase::RootProof, async {
                let started = std::time::Instant::now();
                let res = checkout(&w.path).await?;
                Ok::<_, Error>((res, started.elapsed()))
            });
            match tokio::try_join!(Box::pin(location_fut), Box::pin(checkout_fut)) {
                Ok(((here, loc_elapsed), (local, chk_elapsed))) => {
                    if let Some(p) = phases.as_deref_mut() {
                        p.clear_active();
                        p.record(Phase::Location, loc_elapsed);
                        p.record(Phase::RootProof, chk_elapsed);
                        p.enter(Phase::RootProof);
                    }
                    (here, local)
                }
                Err(err) => return Err(err),
            }
        }
    };
    root_from_location(ctx, w, scoped, local, prechecked_main, here).await
}

/// Root-only session mutations need the opened checkout's proof, independent of sibling inventory size.
pub(crate) async fn root_supported_with(
    app: &App,
    w: &Workspace,
    local: Physical,
) -> Option<(Arc<crate::opencode_wire::Endpoint>, Physical, Physical)> {
    let deadline = tokio::time::Instant::now() + SCAN_TIMEOUT;
    let endpoint = app.native.acquire(deadline).await.ok()?;
    let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
    if remaining.is_zero() {
        return None;
    }
    let ctx = ScanContext::from_app(app, w.id);
    let root = crate::diagnostics::suppress(root_at(&ctx, w, true, Some(&endpoint), remaining, Some(local), None))
        .await
        .ok()?;
    Some((endpoint, root.local, root.main))
}

pub(crate) enum ScopeRoot {
    Git { project: String, local: Arc<Physical>, main: Arc<Physical> },
    NonGit,
    FallbackNonGit,
    MissingGit,
}

/// Reads the native registered worktree directory strings for `project` without refreshing.
pub(crate) async fn list_registered_directories(
    app: &App,
    w: &Workspace,
    endpoint: &Arc<crate::opencode_wire::Endpoint>,
    project: &str,
    deadline: tokio::time::Instant,
) -> Result<Vec<String>, Error> {
    let ctx = ScanContext::from_app(app, w.id);
    let remaining = remaining_budget(deadline)?;
    let value = catalogue_native(
        &ctx,
        w,
        Some(endpoint),
        Method::GET,
        "/api/worktree",
        &[("projectID", project)],
        None,
        4 << 20,
        remaining,
    )
    .await?;
    let entries = value.as_array().ok_or_else(|| native_error())?;
    entries.iter().map(|entry| entry["directory"].as_str().map(str::to_owned).ok_or_else(|| native_error())).collect()
}

/// Validates only the opened workspace root for scoped catalogue queries when no warm
/// inventory snapshot is available, avoiding a full sibling worktree refresh/scan.
pub(crate) async fn scope_root(
    app: &App,
    w: &Workspace,
    endpoint: &Arc<crate::opencode_wire::Endpoint>,
    deadline: tokio::time::Instant,
) -> Result<ScopeRoot, ()> {
    let probed = tokio::time::timeout_at(deadline, crate::diagnostics::suppress(probe_root_checkout(w)))
        .await
        .map_err(|_| ())?
        .map_err(|_| ())?;
    match probed {
        RootCheckout::Git(Ok(local)) => {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Err(());
            }
            let ctx = ScanContext::from_app(app, w.id);
            let root = tokio::time::timeout_at(
                deadline,
                crate::diagnostics::suppress(root_at(&ctx, w, true, Some(endpoint), remaining, Some(*local), None)),
            )
            .await
            .map_err(|_| ())?
            .map_err(|_| ())?;
            Ok(ScopeRoot::Git { project: root.project, local: Arc::new(root.local), main: Arc::new(root.main) })
        }
        RootCheckout::NonGit => Ok(ScopeRoot::NonGit),
        RootCheckout::FallbackNonGit => Ok(ScopeRoot::FallbackNonGit),
        RootCheckout::MissingGit => Ok(ScopeRoot::MissingGit),
        RootCheckout::Git(Err(_)) => Err(()),
    }
}
