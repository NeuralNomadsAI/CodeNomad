//! The checkout inventory: `git worktree list` joined to native projects, cached for event routing.
mod cache;
pub(crate) mod config;
pub(super) mod layout;
mod scan;
mod timing;
mod tree;
mod verify;

use super::linked::{conflict, native_error, physical_git, silent_native_error};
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
use futures_util::future::BoxFuture;
pub use layout::readable_checkout;
pub(super) use layout::{CONFIG_CHANGED_ERROR, inventory_read};
pub(crate) use layout::{Physical, RootCheckout, probe_root_checkout};
use layout::{checkout, precheck_root, probe_root_checkout_with_pre};
use serde_json::{Value, json};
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
pub(crate) const SCAN_TIMEOUT: Duration = REFRESH_TIMEOUT;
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
    native: Arc<dyn crate::opencode_wire::NativeConnection>,
    workspace_valid: Option<Arc<dyn Fn(uuid::Uuid) -> bool + Send + Sync>>,
    cache: cache::EventCache,
    list_gate: Arc<tokio::sync::Mutex<()>>,
    refresh_flight: Option<cache::RefreshFlight>,
    observed_epoch: Arc<AtomicU64>,
}

impl ScanContext {
    pub(super) fn from_app(app: &App, workspace_id: uuid::Uuid) -> Self {
        let workspaces = Arc::clone(&app.inner);
        let workspace_valid: Arc<dyn Fn(uuid::Uuid) -> bool + Send + Sync> =
            Arc::new(move |id: uuid::Uuid| workspaces.lock().unwrap().workspaces.iter().any(|item| item.id == id));
        Self {
            scope: app.scope.clone(),
            native: app.native_connection(),
            workspace_valid: Some(workspace_valid),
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

    pub(super) fn native(&self) -> &dyn crate::opencode_wire::NativeConnection {
        self.native.as_ref()
    }

    fn workspace_valid(&self, id: uuid::Uuid) -> bool {
        self.workspace_valid.as_ref().is_none_or(|check| check(id))
    }
}

struct Root {
    project: String,
    local: Physical,
    main: Physical,
}

pub(super) struct PrecheckedScan {
    pub(super) local: Physical,
    pub(super) main: Option<Physical>,
    pub(super) config: Option<config::EffectiveConfig>,
}

impl PrecheckedScan {
    pub(super) fn local_only(local: Physical) -> Self {
        Self { local, main: None, config: None }
    }

    pub(super) fn from_proof(proof: &cache::CachedRootProof) -> Self {
        Self { local: (*proof.local).clone(), main: Some((*proof.main).clone()), config: Some((*proof.config).clone()) }
    }
}

pub(super) enum PrefetchedLocation {
    InFlight(BoxFuture<'static, Result<(Value, Duration), Error>>),
    Done(Result<(Value, Duration), Error>),
}

fn start_prefetched_location(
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
async fn catalogue_native(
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
        return Box::pin(super::linked::send(request, query, body, max)).await;
    };
    let current = || ctx.native.current(endpoint) && ctx.workspace_valid(w.id);
    if !current() {
        return Err(native_error());
    }
    let url = endpoint.url.join(path).map_err(|_| native_error())?;
    let request = ctx.native.client().request(method, url).basic_auth("opencode", Some(&endpoint.password));
    // Keep the HTTP transport future off the caller's stack in debug builds.
    let result = Box::pin(super::linked::send_with_timeout(request, query, body, max, timeout)).await?;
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

async fn root_at_with_prefetched(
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
    Git(String, Arc<Physical>),
    NonGit,
    MissingGit,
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
    catalogue_with_endpoint(app, w, refresh).await.map(|(catalogue, _)| catalogue)
}

pub(super) async fn catalogue_with_endpoint(
    app: &App,
    w: &Workspace,
    refresh: bool,
) -> Result<(Catalogue, Arc<crate::opencode_wire::Endpoint>), Error> {
    let read = CatalogueRead::discovery(refresh);
    let ctx = ScanContext::from_app(app, w.id);
    let mut phases = ScanPhases::new("catalogue", read.label(), w.id);
    let result = crate::git_exec::with_timing(phases.git.clone(), async {
        let deadline = tokio::time::Instant::now() + SCAN_TIMEOUT;
        phases.enter(Phase::Acquire);
        let endpoint = ctx.native.acquire(deadline).await.map_err(|_| native_error())?;
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            phases.timed_out = true;
            return Err(native_error());
        }
        let cat = catalogue_in_at_timed(&ctx, w, read, true, Some(&endpoint), remaining, None, &mut phases).await?;
        Ok((cat, endpoint))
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
    endpoint: Option<&Arc<crate::opencode_wire::Endpoint>>,
    timeout: std::time::Duration,
) -> Result<Catalogue, Error> {
    scan_at(ScanContext::from_app(app, w.id), w, CatalogueRead::discovery(refresh), endpoint, timeout).await
}

/// Private readback for an already dispatched mutation. Closing the tab ends admission,
/// but settlement still needs the original endpoint, project and physical workspace.
pub(super) async fn settlement_catalogue(
    app: &App,
    w: &Workspace,
    endpoint: &Arc<crate::opencode_wire::Endpoint>,
    before: &Catalogue,
) -> Result<Catalogue, Error> {
    let mut ctx = ScanContext::from_app(app, w.id);
    ctx.workspace_valid = None;
    let current = scan_at(ctx, w, CatalogueRead::Listed, Some(endpoint), SCAN_TIMEOUT).await?;
    if !app.native.current(endpoint)
        || current.project != before.project
        || current.main != before.main
        || !current.get("root")?.same_destination(before.get("root")?)
    {
        return Err(conflict("Workspace changed"));
    }
    Ok(current)
}

async fn scan_at(
    ctx: ScanContext,
    w: &Workspace,
    read: CatalogueRead,
    endpoint: Option<&Arc<crate::opencode_wire::Endpoint>>,
    timeout: Duration,
) -> Result<Catalogue, Error> {
    let mut phases = ScanPhases::new("catalogue-at", read.label(), w.id);
    let result = crate::git_exec::with_timing(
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
    endpoint: Option<&Arc<crate::opencode_wire::Endpoint>>,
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
    endpoint: Option<&Arc<crate::opencode_wire::Endpoint>>,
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

async fn git_worktree_list(main_root: &Path) -> Result<(String, Duration), Error> {
    let started = std::time::Instant::now();
    let text =
        crate::git_exec::run_probe(main_root, &["worktree", "list", "--porcelain", "-z"], 4 << 20).await?.ok()?.text();
    Ok((text, started.elapsed()))
}

async fn resolve_root_and_config(
    ctx: &ScanContext,
    w: &Workspace,
    read: CatalogueRead,
    scoped: bool,
    endpoint: Option<&Arc<crate::opencode_wire::Endpoint>>,
    deadline: tokio::time::Instant,
    prechecked: Option<PrecheckedScan>,
    prefetched: Option<PrefetchedLocation>,
    phases: &mut ScanPhases,
) -> Result<(Root, config::EffectiveConfig, Option<(String, Duration)>), Error> {
    match prechecked {
        Some(PrecheckedScan { local, main, config: Some(cfg) }) => {
            let root = root_at_with_prefetched(
                ctx,
                w,
                scoped,
                endpoint,
                remaining_budget(deadline)?,
                Some(local),
                main,
                prefetched,
                Some(&mut *phases),
            )
            .await?;
            phases.leave();
            if read == CatalogueRead::Refresh {
                let git_list_fut =
                    ScanPhases::sibling(Some(phases), Phase::GitWorktreeList, git_worktree_list(&root.main.root));
                let refresh_fut = refresh_native_worktrees(ctx, w, endpoint, &root.project, deadline, phases);
                let (_, git_list) = tokio::try_join!(Box::pin(refresh_fut), Box::pin(git_list_fut))?;
                Ok((root, cfg, Some(git_list)))
            } else {
                Ok((root, cfg, None))
            }
        }
        Some(PrecheckedScan { local: pre_local, main: pre_main, config: None })
            if !scoped
                || (pre_local.root.starts_with(&ctx.scope)
                    && pre_local.admin.starts_with(&ctx.scope)
                    && pre_local.common.starts_with(&ctx.scope)) =>
        {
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
                pre_main,
                prefetched,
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
                    let git_list_fut =
                        ScanPhases::sibling(Some(phases), Phase::GitWorktreeList, git_worktree_list(&root.main.root));
                    if read == CatalogueRead::Refresh {
                        let refresh_fut = refresh_native_worktrees(ctx, w, endpoint, &root.project, deadline, phases);
                        let (_, (cfg, cfg_elapsed), git_list) =
                            tokio::try_join!(Box::pin(refresh_fut), &mut config_fut, Box::pin(git_list_fut))?;
                        phases.record(Phase::ConfigBefore, cfg_elapsed);
                        Ok((root, cfg, Some(git_list)))
                    } else {
                        phases.enter(Phase::ConfigBefore);
                        match tokio::try_join!(&mut config_fut, Box::pin(git_list_fut)) {
                            Ok(((cfg, cfg_elapsed), git_list)) => {
                                phases.clear_active();
                                phases.record(Phase::ConfigBefore, cfg_elapsed);
                                Ok((root, cfg, Some(git_list)))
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
                        let git_list_fut = ScanPhases::sibling(
                            Some(phases),
                            Phase::GitWorktreeList,
                            git_worktree_list(&root.main.root),
                        );
                        let refresh_fut = refresh_native_worktrees(ctx, w, endpoint, &root.project, deadline, phases);
                        let (_, git_list) = tokio::try_join!(Box::pin(refresh_fut), Box::pin(git_list_fut))?;
                        Ok((root, cfg, Some(git_list)))
                    } else {
                        Ok((root, cfg, None))
                    }
                }
            }
        }
        prechecked => {
            let (pre_local, pre_main) = match prechecked {
                Some(p) => (Some(p.local), p.main),
                None => (None, None),
            };
            let root = root_at_with_prefetched(
                ctx,
                w,
                scoped,
                endpoint,
                remaining_budget(deadline)?,
                pre_local,
                pre_main,
                prefetched,
                Some(&mut *phases),
            )
            .await?;
            phases.leave();
            let config_fut = ScanPhases::sibling(Some(phases), Phase::ConfigBefore, async {
                let started = std::time::Instant::now();
                let cfg =
                    config::EffectiveConfig::load(&root.local.root, &root.local.common, &root.local.admin).await?;
                Ok::<_, Error>((cfg, started.elapsed()))
            });
            let git_list_fut =
                ScanPhases::sibling(Some(phases), Phase::GitWorktreeList, git_worktree_list(&root.main.root));
            if read == CatalogueRead::Refresh {
                let refresh_fut = refresh_native_worktrees(ctx, w, endpoint, &root.project, deadline, phases);
                let (_, (cfg, cfg_elapsed), git_list) =
                    tokio::try_join!(Box::pin(refresh_fut), Box::pin(config_fut), Box::pin(git_list_fut))?;
                phases.record(Phase::ConfigBefore, cfg_elapsed);
                Ok((root, cfg, Some(git_list)))
            } else {
                phases.enter(Phase::ConfigBefore);
                match tokio::try_join!(Box::pin(config_fut), Box::pin(git_list_fut)) {
                    Ok(((cfg, cfg_elapsed), git_list)) => {
                        phases.clear_active();
                        phases.record(Phase::ConfigBefore, cfg_elapsed);
                        Ok((root, cfg, Some(git_list)))
                    }
                    Err(err) => {
                        phases.leave();
                        Err(err)
                    }
                }
            }
        }
    }
}

fn resolve_worktree_candidates(
    service_roots: &[String],
    annotations: &str,
    local_root: &Path,
    scope: &Path,
    scoped: bool,
) -> (Vec<(String, PathBuf, String)>, bool, bool) {
    let effective_scope = if scoped { scope } else { Path::new("") };
    let snapshot: HashMap<PathBuf, String> = annotations
        .split("\0\0")
        .filter_map(|s| {
            let entry = s.split('\0').next()?.strip_prefix("worktree ")?;
            Some((physical_git(effective_scope, local_root, entry)?, s.to_owned()))
        })
        .collect();
    let mut seen = HashSet::new();
    let mut resolved = Vec::new();
    let mut root_registered = false;
    let mut missing_snapshot = false;
    for service_root in service_roots {
        let Some(root) = physical_git(effective_scope, local_root, service_root) else { continue };
        root_registered |= root == local_root;
        if scoped && !root.starts_with(scope) || !seen.insert(root.clone()) {
            continue;
        }
        let Some(meta) = snapshot.get(&root).cloned() else {
            missing_snapshot = true;
            continue;
        };
        resolved.push((service_root.clone(), root, meta));
    }
    (resolved, root_registered, missing_snapshot)
}

#[allow(clippy::too_many_arguments)]
async fn fetch_worktree_candidates(
    ctx: &ScanContext,
    w: &Workspace,
    read: CatalogueRead,
    scoped: bool,
    endpoint: Option<&Arc<crate::opencode_wire::Endpoint>>,
    deadline: tokio::time::Instant,
    project: &str,
    local_root: &Path,
    main_root: &Path,
    prefetched_git_list: Option<(String, Duration)>,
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
    let ((entries, native_elapsed), (annotations, git_elapsed)) = match prefetched_git_list {
        Some(git_list) => (native_list_fut.await?, git_list),
        None => {
            let git_list_fut = ScanPhases::sibling(Some(phases), Phase::GitWorktreeList, git_worktree_list(main_root));
            tokio::try_join!(Box::pin(native_list_fut), Box::pin(git_list_fut))?
        }
    };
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
    let local_root_owned = local_root.to_path_buf();
    let (mut candidates, mut root_registered, missing_snapshot, service_roots) = inventory_read(move || {
        let (resolved, root_registered, missing) =
            resolve_worktree_candidates(&service_roots, &annotations, &local_root_owned, &scope_for_resolve, scoped);
        (resolved, root_registered, missing, service_roots)
    })
    .await
    .map_err(|_| native_error())?;
    if missing_snapshot {
        // If a newly registered worktree appeared in `GET /api/worktree` after the concurrent
        // `git worktree list` started, refresh `git worktree list` once to close the causal gap.
        phases.enter(Phase::GitWorktreeList);
        let retry_annotations =
            crate::git_exec::run_probe(main_root, &["worktree", "list", "--porcelain", "-z"], 4 << 20)
                .await?
                .ok()?
                .text();
        phases.enter(Phase::Resolve);
        let scope_for_resolve = ctx.scope.clone();
        let local_root_owned = local_root.to_path_buf();
        let (retried_candidates, retried_root_registered, _) = inventory_read(move || {
            resolve_worktree_candidates(
                &service_roots,
                &retry_annotations,
                &local_root_owned,
                &scope_for_resolve,
                scoped,
            )
        })
        .await
        .map_err(|_| native_error())?;
        candidates = retried_candidates;
        root_registered = retried_root_registered;
    }
    if read == CatalogueRead::Registered && !root_registered {
        let (status, mut body) = silent_native_error();
        body["reason"] = json!(ROOT_REGISTRATION_MISSING);
        return Err((status, body));
    }
    Ok((observation, candidates))
}

async fn catalogue_in_at_timed(
    ctx: &ScanContext,
    w: &Workspace,
    read: CatalogueRead,
    scoped: bool,
    endpoint: Option<&Arc<crate::opencode_wire::Endpoint>>,
    timeout: std::time::Duration,
    prechecked_local: Option<Physical>,
    phases: &mut ScanPhases,
) -> Result<Catalogue, Error> {
    catalogue_in_at_timed_with_prefetch(
        ctx,
        w,
        read,
        scoped,
        endpoint,
        timeout,
        prechecked_local.map(PrecheckedScan::local_only),
        None,
        phases,
    )
    .await
    .map(|(cat, _)| cat)
}

#[allow(clippy::too_many_arguments)]
async fn catalogue_in_at_timed_with_prefetch(
    ctx: &ScanContext,
    w: &Workspace,
    read: CatalogueRead,
    scoped: bool,
    endpoint: Option<&Arc<crate::opencode_wire::Endpoint>>,
    timeout: std::time::Duration,
    prechecked: Option<PrecheckedScan>,
    prefetched: Option<PrefetchedLocation>,
    phases: &mut ScanPhases,
) -> Result<(Catalogue, Option<cache::CachedRootProof>), Error> {
    let deadline = tokio::time::Instant::now() + timeout;
    let outcome = tokio::time::timeout_at(
        deadline,
        Box::pin(async {
            let (Root { project, local, main }, config, prefetched_git_list) = Box::pin(resolve_root_and_config(
                ctx, w, read, scoped, endpoint, deadline, prechecked, prefetched, phases,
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
                prefetched_git_list,
                phases,
            ))
            .await?;
            let verified_roots =
                Box::pin(verify::verify_sibling_checkouts(&ctx.scope, &local, &main, verifier, candidates, phases))
                    .await?;
            let mut checked =
                Box::pin(verify::project_trees(&ctx.scope, &local, native_dir, tail, verified_roots, phases)).await?;
            phases.trees = checked.len();
            if !ctx.workspace_valid(w.id) {
                return Err(crate::not_found());
            }
            if !checked.iter().any(|t| t.slug == "root" && !t.nested_missing) {
                return Err(native_error());
            }
            Box::pin(verify::verify_catalogue_stable(&local, &main, &checked, &config, phases)).await?;
            checked.sort_by_key(|t| (t.slug != "root", t.branch.clone(), t.slug.clone()));
            let main_root = main.root.clone();
            let root_proof = cache::CachedRootProof::capture(local, main, config);
            Ok((
                Catalogue::new(project, checked, main_root.join(".codenomad/worktrees"), main_root, observation),
                root_proof,
            ))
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
