//! The checkout inventory: `git worktree list` joined to native projects, cached for event routing.
mod cache;
mod config;
mod layout;
mod scan;
mod timing;
mod tree;

use super::linked::{conflict, native_error, physical, silent_native_error};
use crate::{App, Error, Workspace};
use axum::http::Method;
pub use cache::{EventCache, blocking_invalidation, event_catalogue_at, forget, invalidate, invalidate_blocking};
pub(crate) use cache::{
    HttpSnapshot, ReadMode, emit_git_changed, emit_git_init_changed, emit_worktrees_changed, http_read,
    http_read_with_local, is_http_inventory_warm, warm_http_snapshot,
};
pub(super) use cache::{
    authority_revision, event_revision, history_catalogue, http_list, media_http_read, receipt_catalogue, revision,
};
pub(crate) use config as config_watch;
use futures_util::future::BoxFuture;
pub use layout::readable_checkout;
pub(super) use layout::{CONFIG_CHANGED_ERROR, inventory_read, precheck_root, probe_root_checkout_with_pre};
pub(crate) use layout::{Physical, RootCheckout, probe_root_checkout};
use layout::{checkout, config_changed_error, git_layout_gone};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
use std::time::Duration;
use timing::{Phase, ScanPhases};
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

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Refresh => "refresh",
            Self::Listed => "listed",
            Self::Registered => "registered",
        }
    }
}

#[derive(Clone)]
pub(super) struct ScanContext {
    scope: PathBuf,
    native: crate::opencode::Native,
    workspaces: Arc<crate::shared::panic_guard::Lock<crate::app::Inventory>>,
    cache: cache::EventCache,
    list_gate: Arc<tokio::sync::Mutex<()>>,
    refresh_flight: Option<cache::RefreshFlight>,
    observed_epoch: Arc<AtomicU64>,
}

impl ScanContext {
    pub(super) fn from_app(app: &App, workspace_id: uuid::Uuid) -> Self {
        Self {
            scope: app.scope.clone(),
            native: app.native.clone(),
            workspaces: Arc::clone(&app.inner),
            cache: Arc::clone(&app.linked_events),
            list_gate: cache::native_list_gate(app, workspace_id),
            refresh_flight: None,
            observed_epoch: Arc::new(AtomicU64::new(0)),
        }
    }

    fn with_refresh_flight(mut self, flight: cache::RefreshFlight) -> Self {
        self.refresh_flight = Some(flight);
        self
    }

    fn observed_epoch(&self) -> u64 {
        self.observed_epoch.load(Ordering::Relaxed)
    }

    pub(super) fn native(&self) -> &crate::opencode::Native {
        &self.native
    }

    fn workspace_alive(&self, id: uuid::Uuid) -> bool {
        self.workspaces.lock().unwrap().workspaces.iter().any(|item| item.id == id)
    }
}

struct Root {
    project: String,
    local: Physical,
    main: Physical,
}

pub(super) enum PrefetchedRefresh {
    InFlight(BoxFuture<'static, Result<Duration, Error>>),
    Done(Result<Duration, Error>),
}

pub(super) enum PrefetchedNative {
    LocationInFlight(BoxFuture<'static, Result<(Value, Duration), Error>>),
    LocationDone { here: Result<(Value, Duration), Error>, refresh: Option<PrefetchedRefresh> },
}

pub(super) fn start_prefetched_location(
    ctx: &ScanContext,
    w: &Workspace,
    endpoint: &Arc<crate::opencode::Endpoint>,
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

pub(super) async fn maybe_start_prefetched_refresh(
    ctx: &ScanContext,
    w: &Workspace,
    endpoint: &Arc<crate::opencode::Endpoint>,
    here: &Value,
    deadline: tokio::time::Instant,
    phases: &ScanPhases,
) -> Option<BoxFuture<'static, Result<Duration, Error>>> {
    if !w.path.starts_with(&ctx.scope) {
        return None;
    }
    let project = here["project"]["id"].as_str().filter(|p| crate::opencode::valid_id(p))?.to_owned();
    let main_raw = here["project"]["canonical"].as_str()?.to_owned();
    let here_dir_raw = here["directory"].as_str()?.to_owned();
    let expected_path = w.path.clone();
    let scope = ctx.scope.clone();
    let safe = inventory_read(move || {
        physical(&here_dir_raw).as_ref() == Some(&expected_path)
            && physical(&main_raw).is_some_and(|main_path| main_path.starts_with(&scope))
    })
    .await
    .unwrap_or(false);
    if !safe {
        return None;
    }
    let ctx = ctx.clone();
    let w = w.clone();
    let endpoint = Arc::clone(endpoint);
    Some(Box::pin(ScanPhases::sibling(Some(phases), Phase::NativeRefresh, async move {
        let started = std::time::Instant::now();
        let refresh_budget = remaining_budget(deadline)?.min(REFRESH_TIMEOUT);
        catalogue_native(
            &ctx,
            &w,
            Some(&endpoint),
            Method::POST,
            "/api/worktree/refresh",
            &[],
            Some(json!({"projectID": project})),
            16384,
            refresh_budget,
        )
        .await?;
        // Give the SSE bridge task a turn to process any `worktree.updated` emitted by this
        // `POST /api/worktree/refresh`, then record the post-refresh epoch immediately so an
        // error before `GET /api/worktree` cannot self-invalidate and bypass error backoff.
        tokio::task::yield_now().await;
        let observed = cache::advance_refresh_epoch(&ctx.cache, ctx.refresh_flight);
        ctx.observed_epoch.fetch_max(observed, Ordering::Relaxed);
        Ok::<_, Error>(started.elapsed())
    })))
}
async fn catalogue_native(
    ctx: &ScanContext,
    w: &Workspace,
    endpoint: Option<&Arc<crate::opencode::Endpoint>>,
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
        let request = ctx.native.client.request(method, url).basic_auth("opencode", Some(&endpoint.password));
        return Box::pin(super::linked::send(request, query, body, max)).await;
    };
    let current = || ctx.native.current(endpoint) && ctx.workspace_alive(w.id);
    if !current() {
        return Err(native_error());
    }
    let url = endpoint.url.join(path).map_err(|_| native_error())?;
    let request = ctx.native.client.request(method, url).basic_auth("opencode", Some(&endpoint.password));
    // Keep the HTTP transport future off the caller's stack in debug builds.
    let result = Box::pin(super::linked::send_with_timeout(request, query, body, max, timeout)).await?;
    current().then_some(result).ok_or_else(|| native_error())
}

async fn root_from_location(
    ctx: &ScanContext,
    w: &Workspace,
    scoped: bool,
    local: Physical,
    here: Value,
) -> Result<Root, Error> {
    let project =
        here["project"]["id"].as_str().filter(|p| crate::opencode::valid_id(p)).ok_or_else(|| native_error())?;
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
        || scoped && (!main_path.starts_with(&ctx.scope) || !local.root.starts_with(&ctx.scope))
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

async fn root_at(
    ctx: &ScanContext,
    w: &Workspace,
    scoped: bool,
    endpoint: Option<&Arc<crate::opencode::Endpoint>>,
    timeout: std::time::Duration,
    prechecked_local: Option<Physical>,
    phases: Option<&mut ScanPhases>,
) -> Result<Root, Error> {
    root_at_with_prefetched(ctx, w, scoped, endpoint, timeout, prechecked_local, None, phases).await
}

async fn root_at_with_prefetched(
    ctx: &ScanContext,
    w: &Workspace,
    scoped: bool,
    endpoint: Option<&Arc<crate::opencode::Endpoint>>,
    timeout: std::time::Duration,
    prechecked_local: Option<Physical>,
    prefetched_location: Option<BoxFuture<'static, Result<(Value, Duration), Error>>>,
    mut phases: Option<&mut ScanPhases>,
) -> Result<Root, Error> {
    let native_dir = w.location["directory"].as_str().ok_or_else(|| native_error())?;
    let (here, local) = match prechecked_local {
        Some(local) => {
            let here = if let Some(loc_fut) = prefetched_location {
                let (here, loc_elapsed) = loc_fut.await?;
                if let Some(p) = phases.as_deref_mut() {
                    p.record(Phase::Location, loc_elapsed);
                }
                here
            } else {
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
                if let Some(loc_fut) = prefetched_location {
                    loc_fut.await
                } else {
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
    root_from_location(ctx, w, scoped, local, here).await
}
/// Root-only session mutations need the opened checkout's proof, independent of sibling inventory size.
pub(crate) async fn root_supported_with(
    app: &App,
    w: &Workspace,
    local: Physical,
) -> Option<(Arc<crate::opencode::Endpoint>, Physical, Physical)> {
    let deadline = tokio::time::Instant::now() + SCAN_TIMEOUT;
    let endpoint = app.native.acquire(deadline).await.ok()?;
    let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
    if remaining.is_zero() {
        return None;
    }
    let ctx = ScanContext::from_app(app, w.id);
    let root =
        crate::automation::diagnostics::suppress(root_at(&ctx, w, true, Some(&endpoint), remaining, Some(local), None))
            .await
            .ok()?;
    Some((endpoint, root.local, root.main))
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
            let ctx = ScanContext::from_app(app, w.id);
            let root = tokio::time::timeout_at(
                deadline,
                crate::automation::diagnostics::suppress(root_at(
                    &ctx,
                    w,
                    true,
                    Some(endpoint),
                    remaining,
                    Some(*local),
                    None,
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
    matches!(config::root_verifier_from_entries(config), scan::RootVerifier::Filesystem)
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
    let read = CatalogueRead::discovery(refresh);
    let ctx = ScanContext::from_app(app, w.id);
    let mut phases = ScanPhases::new("catalogue", read.label(), w.id);
    let result = crate::git::with_timing(phases.git.clone(), async {
        let deadline = tokio::time::Instant::now() + SCAN_TIMEOUT;
        phases.enter(Phase::Acquire);
        let endpoint = ctx.native.acquire(deadline).await.map_err(|_| native_error())?;
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            phases.timed_out = true;
            return Err(native_error());
        }
        catalogue_in_at_timed(&ctx, w, read, scoped, Some(&endpoint), remaining, prechecked_local, &mut phases).await
    })
    .await;
    phases.finish(if result.is_ok() {
        "ok"
    } else if phases.timed_out {
        "timeout"
    } else {
        "err"
    });
    result
}

pub(crate) async fn catalogue_at(
    app: &App,
    w: &Workspace,
    refresh: bool,
    endpoint: Option<&Arc<crate::opencode::Endpoint>>,
    timeout: std::time::Duration,
) -> Result<Catalogue, Error> {
    let read = CatalogueRead::discovery(refresh);
    let ctx = ScanContext::from_app(app, w.id);
    let mut phases = ScanPhases::new("catalogue-at", read.label(), w.id);
    let result = crate::git::with_timing(
        phases.git.clone(),
        catalogue_in_at_timed(&ctx, w, read, true, endpoint, timeout, None, &mut phases),
    )
    .await;
    phases.finish(if result.is_ok() {
        "ok"
    } else if phases.timed_out {
        "timeout"
    } else {
        "err"
    });
    result
}

#[cfg(test)]
async fn catalogue_in_at(
    app: &App,
    w: &Workspace,
    read: CatalogueRead,
    scoped: bool,
    endpoint: Option<&Arc<crate::opencode::Endpoint>>,
    timeout: std::time::Duration,
    prechecked_local: Option<Physical>,
) -> Result<Catalogue, Error> {
    let ctx = ScanContext::from_app(app, w.id);
    let mut phases = ScanPhases::new("test", read.label(), w.id);
    catalogue_in_at_timed(&ctx, w, read, scoped, endpoint, timeout, prechecked_local, &mut phases).await
}

fn remaining_budget(deadline: tokio::time::Instant) -> Result<Duration, Error> {
    let left = deadline.saturating_duration_since(tokio::time::Instant::now());
    if left.is_zero() { Err(native_error()) } else { Ok(left) }
}

async fn refresh_native_worktrees(
    ctx: &ScanContext,
    w: &Workspace,
    endpoint: Option<&Arc<crate::opencode::Endpoint>>,
    project: &str,
    deadline: tokio::time::Instant,
    phases: &mut ScanPhases,
) -> Result<Value, Error> {
    phases.enter(Phase::NativeRefresh);
    let refresh_budget = remaining_budget(deadline)?.min(REFRESH_TIMEOUT);
    let res = catalogue_native(
        ctx,
        w,
        endpoint,
        Method::POST,
        "/api/worktree/refresh",
        &[],
        Some(json!({"projectID": project})),
        16384,
        refresh_budget,
    )
    .await;
    if res.is_ok() {
        phases.leave();
        // Give the SSE bridge task a turn to process any `worktree.updated` emitted by this
        // `POST /api/worktree/refresh`, then record the post-refresh epoch immediately so an
        // error before `GET /api/worktree` cannot self-invalidate and bypass error backoff.
        tokio::task::yield_now().await;
        let observed = cache::advance_refresh_epoch(&ctx.cache, ctx.refresh_flight);
        ctx.observed_epoch.fetch_max(observed, Ordering::Relaxed);
    }
    res
}

async fn resolve_root_and_config(
    ctx: &ScanContext,
    w: &Workspace,
    read: CatalogueRead,
    scoped: bool,
    endpoint: Option<&Arc<crate::opencode::Endpoint>>,
    deadline: tokio::time::Instant,
    prechecked_local: Option<Physical>,
    prefetched: Option<PrefetchedNative>,
    phases: &mut ScanPhases,
) -> Result<(Root, config::EffectiveConfig), Error> {
    match prechecked_local {
        Some(pre_local)
            if !scoped
                || (pre_local.root.starts_with(&ctx.scope)
                    && pre_local.admin.starts_with(&ctx.scope)
                    && pre_local.common.starts_with(&ctx.scope)) =>
        {
            let prefetched_loc = match prefetched {
                Some(PrefetchedNative::LocationDone { here, refresh }) => {
                    let (here, loc_elapsed) = here?;
                    phases.record(Phase::Location, loc_elapsed);
                    let cfg_root = pre_local.root.clone();
                    let cfg_common = pre_local.common.clone();
                    let cfg_admin = pre_local.admin.clone();
                    let config_fut = ScanPhases::sibling(Some(phases), Phase::ConfigBefore, async {
                        let started = std::time::Instant::now();
                        let cfg = config::EffectiveConfig::load(&cfg_root, &cfg_common, &cfg_admin).await?;
                        Ok::<_, Error>((cfg, started.elapsed()))
                    });
                    let root_fut = ScanPhases::sibling(Some(phases), Phase::RootProof, async {
                        let started = std::time::Instant::now();
                        let root = root_from_location(ctx, w, scoped, pre_local, here).await?;
                        Ok::<_, Error>((root, started.elapsed()))
                    });
                    return if read == CatalogueRead::Refresh {
                        match refresh {
                            Some(PrefetchedRefresh::InFlight(refresh_fut)) => {
                                let ((root, root_elapsed), (cfg, cfg_elapsed), refresh_elapsed) =
                                    tokio::try_join!(Box::pin(root_fut), Box::pin(config_fut), refresh_fut)?;
                                phases.record(Phase::RootProof, root_elapsed);
                                phases.record(Phase::ConfigBefore, cfg_elapsed);
                                phases.record(Phase::NativeRefresh, refresh_elapsed);
                                Ok((root, cfg))
                            }
                            Some(PrefetchedRefresh::Done(refresh_res)) => {
                                let ((root, root_elapsed), (cfg, cfg_elapsed)) =
                                    tokio::try_join!(Box::pin(root_fut), Box::pin(config_fut))?;
                                phases.record(Phase::RootProof, root_elapsed);
                                phases.record(Phase::ConfigBefore, cfg_elapsed);
                                let refresh_elapsed = refresh_res?;
                                phases.record(Phase::NativeRefresh, refresh_elapsed);
                                Ok((root, cfg))
                            }
                            None => {
                                let ((root, root_elapsed), (cfg, cfg_elapsed)) =
                                    tokio::try_join!(Box::pin(root_fut), Box::pin(config_fut))?;
                                phases.record(Phase::RootProof, root_elapsed);
                                phases.record(Phase::ConfigBefore, cfg_elapsed);
                                refresh_native_worktrees(ctx, w, endpoint, &root.project, deadline, phases).await?;
                                Ok((root, cfg))
                            }
                        }
                    } else {
                        let ((root, root_elapsed), (cfg, cfg_elapsed)) =
                            tokio::try_join!(Box::pin(root_fut), Box::pin(config_fut))?;
                        phases.record(Phase::RootProof, root_elapsed);
                        phases.record(Phase::ConfigBefore, cfg_elapsed);
                        Ok((root, cfg))
                    };
                }
                Some(PrefetchedNative::LocationInFlight(fut)) => Some(fut),
                None => None,
            };
            let cfg_root = pre_local.root.clone();
            let cfg_common = pre_local.common.clone();
            let cfg_admin = pre_local.admin.clone();
            let mut config_fut = Box::pin(ScanPhases::sibling(Some(phases), Phase::ConfigBefore, async {
                let started = std::time::Instant::now();
                let cfg = config::EffectiveConfig::load(&cfg_root, &cfg_common, &cfg_admin).await?;
                Ok::<_, Error>((cfg, started.elapsed()))
            }));
            let mut root_fut = Box::pin(root_at_with_prefetched(
                ctx,
                w,
                scoped,
                endpoint,
                remaining_budget(deadline)?,
                Some(pre_local),
                prefetched_loc,
                Some(&mut *phases),
            ));
            enum First {
                Root(Result<Root, Error>),
                Config(Result<(config::EffectiveConfig, Duration), Error>),
            }
            let first = tokio::select! {
                biased;
                res = &mut root_fut => First::Root(res),
                res = &mut config_fut => First::Config(res),
            };
            match first {
                First::Root(root_res) => {
                    drop(root_fut);
                    let root = root_res?;
                    phases.leave();
                    if read == CatalogueRead::Refresh {
                        let refresh_fut = refresh_native_worktrees(ctx, w, endpoint, &root.project, deadline, phases);
                        let (_, (cfg, cfg_elapsed)) = tokio::try_join!(Box::pin(refresh_fut), &mut config_fut)?;
                        phases.record(Phase::ConfigBefore, cfg_elapsed);
                        Ok((root, cfg))
                    } else {
                        phases.enter(Phase::ConfigBefore);
                        match config_fut.await {
                            Ok((cfg, cfg_elapsed)) => {
                                phases.clear_active();
                                phases.record(Phase::ConfigBefore, cfg_elapsed);
                                Ok((root, cfg))
                            }
                            Err(err) => {
                                phases.leave();
                                Err(err)
                            }
                        }
                    }
                }
                First::Config(cfg_res) => {
                    let (cfg, cfg_elapsed) = cfg_res?;
                    let root = root_fut.await?;
                    phases.leave();
                    phases.record(Phase::ConfigBefore, cfg_elapsed);
                    if read == CatalogueRead::Refresh {
                        refresh_native_worktrees(ctx, w, endpoint, &root.project, deadline, phases).await?;
                    }
                    Ok((root, cfg))
                }
            }
        }
        prechecked => {
            let (root, prefetched_refresh) = match prefetched {
                Some(PrefetchedNative::LocationDone { here, refresh }) => {
                    let (here, loc_elapsed) = here?;
                    phases.record(Phase::Location, loc_elapsed);
                    let local = match prechecked {
                        Some(local) => local,
                        None => checkout(&w.path).await?,
                    };
                    phases.enter(Phase::RootProof);
                    let root = root_from_location(ctx, w, scoped, local, here).await?;
                    phases.leave();
                    (root, refresh)
                }
                Some(PrefetchedNative::LocationInFlight(loc_fut)) => {
                    let root = root_at_with_prefetched(
                        ctx,
                        w,
                        scoped,
                        endpoint,
                        remaining_budget(deadline)?,
                        prechecked,
                        Some(loc_fut),
                        Some(&mut *phases),
                    )
                    .await?;
                    phases.leave();
                    (root, None)
                }
                None => {
                    let root =
                        root_at(ctx, w, scoped, endpoint, remaining_budget(deadline)?, prechecked, Some(&mut *phases))
                            .await?;
                    phases.leave();
                    (root, None)
                }
            };
            let config = if read == CatalogueRead::Refresh {
                let config_fut = ScanPhases::sibling(Some(phases), Phase::ConfigBefore, async {
                    let started = std::time::Instant::now();
                    let cfg =
                        config::EffectiveConfig::load(&root.local.root, &root.local.common, &root.local.admin).await?;
                    Ok::<_, Error>((cfg, started.elapsed()))
                });
                match prefetched_refresh {
                    Some(PrefetchedRefresh::InFlight(refresh_fut)) => {
                        let (refresh_elapsed, (cfg, cfg_elapsed)) =
                            tokio::try_join!(refresh_fut, Box::pin(config_fut))?;
                        phases.record(Phase::NativeRefresh, refresh_elapsed);
                        phases.record(Phase::ConfigBefore, cfg_elapsed);
                        cfg
                    }
                    Some(PrefetchedRefresh::Done(refresh_res)) => {
                        let refresh_elapsed = refresh_res?;
                        phases.record(Phase::NativeRefresh, refresh_elapsed);
                        let (cfg, cfg_elapsed) = config_fut.await?;
                        phases.record(Phase::ConfigBefore, cfg_elapsed);
                        cfg
                    }
                    None => {
                        let refresh_fut = refresh_native_worktrees(ctx, w, endpoint, &root.project, deadline, phases);
                        let (_, (cfg, cfg_elapsed)) = tokio::try_join!(Box::pin(refresh_fut), Box::pin(config_fut))?;
                        phases.record(Phase::ConfigBefore, cfg_elapsed);
                        cfg
                    }
                }
            } else {
                phases.enter(Phase::ConfigBefore);
                let cfg =
                    config::EffectiveConfig::load(&root.local.root, &root.local.common, &root.local.admin).await?;
                phases.leave();
                cfg
            };
            Ok((root, config))
        }
    }
}

async fn fetch_worktree_candidates(
    ctx: &ScanContext,
    w: &Workspace,
    read: CatalogueRead,
    scoped: bool,
    endpoint: Option<&Arc<crate::opencode::Endpoint>>,
    deadline: tokio::time::Instant,
    project: &str,
    local_root: &Path,
    main_root: &Path,
    phases: &mut ScanPhases,
) -> Result<(u64, Vec<(String, PathBuf, String)>), Error> {
    if read == CatalogueRead::Refresh {
        // Give the SSE bridge task a turn to process any `worktree.updated` emitted by our own
        // `POST /api/worktree/refresh` before we snapshot the post-refresh cache epoch.
        tokio::task::yield_now().await;
    }
    // The reference lists every registration; only the response sizes are bounded.
    let listing = if read != CatalogueRead::Listed {
        phases.enter(Phase::ListLock);
        Some(tokio::time::timeout_at(deadline, ctx.list_gate.clone().lock_owned()).await.map_err(|_| native_error())?)
    } else {
        None
    };
    if read == CatalogueRead::Refresh {
        let observed = cache::advance_refresh_epoch(&ctx.cache, ctx.refresh_flight);
        ctx.observed_epoch.fetch_max(observed, Ordering::Relaxed);
    }
    let remaining = remaining_budget(deadline)?;
    let observation = cache::next_observation();
    phases.enter(Phase::NativeList);
    let native_list_fut = async move {
        let started = std::time::Instant::now();
        let entries = catalogue_native(
            ctx,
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
        let elapsed = started.elapsed();
        let entries = entries?;
        #[cfg(test)]
        cache::after_native_list().await;
        Ok::<_, Error>((entries, elapsed))
    };
    let git_list_fut = ScanPhases::sibling(Some(phases), Phase::GitWorktreeList, async {
        let started = std::time::Instant::now();
        let text =
            crate::git::run_probe(main_root, &["worktree", "list", "--porcelain", "-z"], 4 << 20).await?.ok()?.text();
        Ok::<_, Error>((text, started.elapsed()))
    });
    let ((entries, native_elapsed), (annotations, git_elapsed)) =
        tokio::try_join!(Box::pin(native_list_fut), Box::pin(git_list_fut))?;
    phases.clear_active();
    phases.record(Phase::NativeList, native_elapsed);
    phases.record(Phase::GitWorktreeList, git_elapsed);
    let entries = entries.as_array().ok_or_else(|| native_error())?;
    phases.entries = entries.len();
    let service_roots: Vec<String> = entries
        .iter()
        .map(|entry| entry["directory"].as_str().map(str::to_owned).ok_or_else(|| native_error()))
        .collect::<Result<Vec<_>, _>>()?;
    phases.enter(Phase::Resolve);
    let scope_for_resolve = ctx.scope.clone();
    let local_root = local_root.to_path_buf();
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
    Ok((observation, candidates))
}

async fn verify_sibling_checkouts(
    scope: &Path,
    local: &Physical,
    main: &Physical,
    verifier: scan::RootVerifier,
    candidates: Vec<(String, PathBuf, String)>,
    phases: &mut ScanPhases,
) -> Result<Vec<(String, PathBuf, String, Physical)>, Error> {
    phases.enter(Phase::Siblings);
    let fallback_timing = phases.fallback.clone();
    Ok(scan::bounded(candidates, |(service_root, root, meta)| {
        let fallback_timing = fallback_timing.clone();
        async move {
            let check = if root == local.root {
                local.clone()
            } else if root == main.root {
                main.clone()
            } else {
                let Some(check) =
                    scan::sibling_checkout(&root, scope, verifier, Some(fallback_timing.as_ref())).await?
                else {
                    return Ok(None);
                };
                check
            };
            Ok((check.root == root && check.common == local.common && check.common_id == local.common_id).then_some((
                service_root,
                root,
                meta,
                check,
            )))
        }
    })
    .await?
    .into_iter()
    .flatten()
    .collect())
}

async fn project_trees(
    scope: &Path,
    local: &Physical,
    native_dir: &str,
    tail: &Path,
    verified_roots: Vec<(String, PathBuf, String, Physical)>,
    phases: &mut ScanPhases,
) -> Result<Vec<Tree>, Error> {
    phases.enter(Phase::Project);
    let local_common = local.clone();
    let common_live = inventory_read(move || local_common.live_common()).await.map_err(|_| native_error())?;
    let repo_layouts: Arc<Vec<Physical>> =
        Arc::new(verified_roots.iter().map(|(_, _, _, check)| check.clone()).collect());
    let tail_empty = tail.as_os_str().is_empty();
    Ok(scan::bounded(verified_roots, |(service_root, root, meta, check)| {
        let (repo_layouts, opened) = (repo_layouts.clone(), root == local.root);
        let shares_common = common_live
            && check.common == local.common
            && check.common_id == local.common_id
            && check.stamp[0] == local.stamp[0];
        async move {
            let service_root = service_root.as_str();
            let meta = meta.as_str();
            let projected = if tail_empty { root.clone() } else { root.join(tail) };
            let (check, tree_path, id, projected_link, nested_missing) = {
                let root = root.clone();
                let projected = projected.clone();
                let scope = scope.to_path_buf();
                match inventory_read(move || {
                    let is_live = if shares_common { check.live_with_verified_common() } else { check.live() };
                    if !is_live {
                        // A layout that vanished mid-scan is omitted; a config change rejects the
                        // whole scan rather than publishing a partial inventory (TS `git-worktrees.ts:128-135`).
                        return if git_layout_gone(&root) { Ok(None) } else { Err(config_changed_error()) };
                    }
                    let (tree_path, id, projected_link, nested_missing) = if tail_empty {
                        (projected, Some(check.root_id.clone()), None, false)
                    } else {
                        match dunce::canonicalize(&projected) {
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
                        }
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
    .collect())
}

async fn verify_catalogue_stable(
    local: &Physical,
    main: &Physical,
    checked: &[Tree],
    config: &config::EffectiveConfig,
    phases: &mut ScanPhases,
) -> Result<(), Error> {
    // The filesystem path still depends on shared, global and included Git
    // configuration. Recheck it and the individual layout stamps before publication.
    phases.enter(Phase::ConfigAfter);
    let mut seen_layouts = HashSet::new();
    let layouts: Vec<Physical> = std::iter::once(local.clone())
        .chain(std::iter::once(main.clone()))
        .chain(checked.iter().map(|t| t.layout.clone()))
        .filter(|layout| seen_layouts.insert((layout.root.clone(), layout.admin.clone())))
        .collect();
    let config_after_fut = async {
        let started = std::time::Instant::now();
        if !config.verify_unchanged(&local.root).await? {
            return Err(config_changed_error());
        }
        Ok::<_, Error>(started.elapsed())
    };
    let final_live_fut = ScanPhases::sibling(Some(phases), Phase::FinalLive, async {
        let started = std::time::Instant::now();
        let local_common = local.clone();
        if !inventory_read(move || local_common.live_common()).await.map_err(|_| native_error())? {
            return Err(config_changed_error());
        }
        let shared_common = (local.common.clone(), local.common_id.clone(), local.stamp[0].clone());
        scan::bounded(layouts, |layout| {
            let shares_common = layout.common == shared_common.0
                && layout.common_id == shared_common.1
                && layout.stamp[0] == shared_common.2;
            async move {
                let ok = inventory_read(
                    move || {
                        if shares_common { layout.live_with_verified_common() } else { layout.live() }
                    },
                )
                .await
                .map_err(|_| native_error())?;
                if ok { Ok(()) } else { Err(config_changed_error()) }
            }
        })
        .await?;
        Ok::<_, Error>(started.elapsed())
    });
    match tokio::try_join!(Box::pin(config_after_fut), Box::pin(final_live_fut)) {
        Ok((cfg_elapsed, live_elapsed)) => {
            phases.clear_active();
            phases.record(Phase::ConfigAfter, cfg_elapsed);
            phases.record(Phase::FinalLive, live_elapsed);
            Ok(())
        }
        Err(err) => Err(err),
    }
}

async fn catalogue_in_at_timed(
    ctx: &ScanContext,
    w: &Workspace,
    read: CatalogueRead,
    scoped: bool,
    endpoint: Option<&Arc<crate::opencode::Endpoint>>,
    timeout: std::time::Duration,
    prechecked_local: Option<Physical>,
    phases: &mut ScanPhases,
) -> Result<Catalogue, Error> {
    catalogue_in_at_timed_with_prefetch(ctx, w, read, scoped, endpoint, timeout, prechecked_local, None, phases).await
}

async fn catalogue_in_at_timed_with_prefetch(
    ctx: &ScanContext,
    w: &Workspace,
    read: CatalogueRead,
    scoped: bool,
    endpoint: Option<&Arc<crate::opencode::Endpoint>>,
    timeout: std::time::Duration,
    prechecked_local: Option<Physical>,
    prefetched: Option<PrefetchedNative>,
    phases: &mut ScanPhases,
) -> Result<Catalogue, Error> {
    let deadline = tokio::time::Instant::now() + timeout;
    let outcome = tokio::time::timeout_at(
        deadline,
        Box::pin(async {
            let (Root { project, local, main }, config) = Box::pin(resolve_root_and_config(
                ctx,
                w,
                read,
                scoped,
                endpoint,
                deadline,
                prechecked_local,
                prefetched,
                phases,
            ))
            .await?;
            #[cfg(test)]
            if ctx.cache.lock().unwrap().test_fail_after_refresh {
                return Err(native_error());
            }
            let verifier = config.verifier();
            phases.verifier = verifier.label();
            let native_dir = w.location["directory"].as_str().ok_or_else(|| native_error())?;
            let tail = w.path.strip_prefix(&local.root).map_err(|_| native_error())?;
            let (observation, candidates) = Box::pin(fetch_worktree_candidates(
                ctx,
                w,
                read,
                scoped,
                endpoint,
                deadline,
                &project,
                &local.root,
                &main.root,
                phases,
            ))
            .await?;
            let verified_roots =
                Box::pin(verify_sibling_checkouts(&ctx.scope, &local, &main, verifier, candidates, phases)).await?;
            let mut checked =
                Box::pin(project_trees(&ctx.scope, &local, native_dir, tail, verified_roots, phases)).await?;
            phases.trees = checked.len();
            if !ctx.workspace_alive(w.id) {
                return Err(crate::not_found());
            }
            if !checked.iter().any(|t| t.slug == "root" && !t.nested_missing) {
                return Err(native_error());
            }
            Box::pin(verify_catalogue_stable(&local, &main, &checked, &config, phases)).await?;
            checked.sort_by_key(|t| (t.slug != "root", t.branch.clone(), t.slug.clone()));
            Ok(Catalogue::new(project, checked, main.root.join(".codenomad/worktrees"), main.root, observation))
        }),
    )
    .await;
    match outcome {
        Ok(result) => result,
        Err(_) => {
            phases.timed_out = true;
            Err(native_error())
        }
    }
}
