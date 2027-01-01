//! Adaptive TTL calculations and repository-shared scan coalescing across workspaces and lanes.
use super::super::{
    Catalogue, CatalogueRead, Physical, ROOT_REGISTRATION_MISSING, config,
    discovery::{SharedScanData, run_shared_repo_scan},
    inventory_read,
    timing::ScanPhases,
    verify,
};
use super::{CachedError, CachedRootProof, EventCache, InventoryCache};
use crate::{
    Error, Workspace,
    opencode_wire::Endpoint,
    worktrees::linked::{conflict, native_error, silent_native_error},
};
use futures_util::future::{BoxFuture, FutureExt, Shared as SharedFuture};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, atomic::Ordering},
    time::{Duration, Instant},
};
use uuid::Uuid;

pub(in crate::worktrees::inventory) const MAX_AGE: Duration = Duration::from_secs(10);
pub(in crate::worktrees::inventory) const EVENT_FRESH: Duration = Duration::from_secs(4);
const MAX_ADAPTIVE_AGE: Duration = Duration::from_secs(180);
const MAX_ADAPTIVE_BACKOFF: Duration = Duration::from_secs(60);
const ADAPTIVE_TTL_MULTIPLIER: u32 = 12;
const ADAPTIVE_BACKOFF_MULTIPLIER: u32 = 4;
const MAX_REPO_ENTRIES: usize = 64;
const MAX_PROJECTED_CATALOGUES: usize = 8;

/// Keep the 10-second floor for fast repositories and scale freshness with slow scan cost.
pub(in crate::worktrees::inventory) fn adaptive_ttl(scan_duration: Duration) -> Duration {
    scan_duration.saturating_mul(ADAPTIVE_TTL_MULTIPLIER).clamp(MAX_AGE, MAX_ADAPTIVE_AGE)
}

/// Scale failure backoff with the duration of the failed or timed-out scan.
pub(in crate::worktrees::inventory) fn adaptive_retry_backoff(scan_duration: Duration) -> Duration {
    scan_duration.saturating_mul(ADAPTIVE_BACKOFF_MULTIPLIER).clamp(MAX_AGE, MAX_ADAPTIVE_BACKOFF)
}

/// Keep the 4-second floor for event-triggered background SSE refreshes and scale with TTL.
pub(in crate::worktrees::inventory) fn adaptive_event_fresh(ttl: Duration) -> Duration {
    ttl.saturating_mul(2).checked_div(5).unwrap_or(EVENT_FRESH).max(EVENT_FRESH)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(in crate::worktrees::inventory) enum RepoScanKind {
    Discovery,
    Listed,
    Registered,
}

impl RepoScanKind {
    pub(in crate::worktrees::inventory) fn from_read(read: CatalogueRead) -> Self {
        match read {
            CatalogueRead::Refresh => Self::Discovery,
            CatalogueRead::Listed => Self::Listed,
            CatalogueRead::Registered => Self::Registered,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(in crate::worktrees::inventory) struct RepoScanKey {
    pub(in crate::worktrees::inventory) common: PathBuf,
    pub(in crate::worktrees::inventory) common_id: String,
    pub(in crate::worktrees::inventory) kind: RepoScanKind,
}

impl RepoScanKey {
    pub(in crate::worktrees::inventory) fn new(local: &Physical, kind: RepoScanKind) -> Self {
        Self { common: local.common.clone(), common_id: local.common_id.clone(), kind }
    }
}

pub(in crate::worktrees::inventory) struct SharedRepoScan {
    pub(in crate::worktrees::inventory) endpoint: Arc<Endpoint>,
    pub(in crate::worktrees::inventory) project: String,
    pub(in crate::worktrees::inventory) main: Physical,
    pub(in crate::worktrees::inventory) config: config::EffectiveConfig,
    pub(in crate::worktrees::inventory) observation: u64,
    pub(in crate::worktrees::inventory) start_epoch: u64,
    pub(in crate::worktrees::inventory) observed_epoch: u64,
    pub(in crate::worktrees::inventory) at: Instant,
    pub(in crate::worktrees::inventory) scan_duration: Duration,
    pub(in crate::worktrees::inventory) ttl: Duration,
    pub(in crate::worktrees::inventory) verified_roots: Arc<Vec<(String, PathBuf, String, Physical)>>,
    pub(in crate::worktrees::inventory) registered_roots: Arc<HashSet<PathBuf>>,
    pub(in crate::worktrees::inventory) worktrees_admin: super::super::tree::WorktreesAdminSnapshot,
    override_env: bool,
    ceiling: Option<std::ffi::OsString>,
    path_env: Option<std::ffi::OsString>,
    #[cfg(test)]
    dubious_root: Option<std::ffi::OsString>,
    projected: Mutex<HashMap<(PathBuf, String, bool), Arc<Catalogue>>>,
}

impl SharedRepoScan {
    pub(in crate::worktrees::inventory) fn from_data(
        endpoint: Arc<Endpoint>,
        start_epoch: u64,
        observed_epoch: u64,
        scan_duration: Duration,
        data: SharedScanData,
    ) -> Self {
        Self {
            endpoint,
            project: data.project,
            main: data.main,
            config: data.config,
            observation: data.observation,
            start_epoch,
            observed_epoch,
            at: Instant::now(),
            scan_duration,
            ttl: adaptive_ttl(scan_duration),
            verified_roots: Arc::new(data.verified_roots),
            registered_roots: Arc::new(data.registered_roots),
            worktrees_admin: data.worktrees_admin,
            override_env: crate::worktrees::exact_root_cache::has_override_env(),
            ceiling: crate::worktrees::exact_root_cache::ceiling_env(),
            path_env: std::env::var_os("PATH"),
            #[cfg(test)]
            dubious_root: std::env::var_os("CNRS_TEST_DUBIOUS_CHECKOUT_ROOT"),
            projected: Mutex::new(HashMap::new()),
        }
    }

    pub(in crate::worktrees::inventory) fn get_projected(
        &self,
        opened: &Path,
        native_dir: &str,
        scoped: bool,
    ) -> Option<Arc<Catalogue>> {
        self.projected.lock().unwrap().get(&(opened.to_path_buf(), native_dir.to_owned(), scoped)).cloned()
    }

    pub(in crate::worktrees::inventory) fn store_projected(
        &self,
        opened: &Path,
        native_dir: &str,
        scoped: bool,
        cat: Arc<Catalogue>,
    ) {
        let mut map = self.projected.lock().unwrap();
        let key = (opened.to_path_buf(), native_dir.to_owned(), scoped);
        if map.len() >= MAX_PROJECTED_CATALOGUES
            && !map.contains_key(&key)
            && let Some(evict) = map.keys().next().cloned()
        {
            map.remove(&evict);
        }
        map.insert(key, cat);
    }

    fn env_matches(&self) -> bool {
        if self.override_env != crate::worktrees::exact_root_cache::has_override_env()
            || self.ceiling != crate::worktrees::exact_root_cache::ceiling_env()
            || self.path_env != std::env::var_os("PATH")
        {
            return false;
        }
        #[cfg(test)]
        if self.dubious_root != std::env::var_os("CNRS_TEST_DUBIOUS_CHECKOUT_ROOT") {
            return false;
        }
        true
    }

    pub(in crate::worktrees::inventory) fn is_fresh(
        &self,
        endpoint: &Arc<Endpoint>,
        cache: &InventoryCache,
        event_fresh_only: bool,
    ) -> bool {
        let max_age = if event_fresh_only { adaptive_event_fresh(self.ttl) } else { self.ttl };
        Arc::ptr_eq(&self.endpoint, endpoint)
            && self.at.elapsed() < max_age
            && self.env_matches()
            && cache.valid_since(self.start_epoch, self.observed_epoch, Some(&self.project))
    }
}

pub(in crate::worktrees::inventory) type RepoFlightError = (CachedError, Option<Arc<Endpoint>>, u64, Duration);
pub(in crate::worktrees::inventory) type RepoFlightResult = Option<Result<Arc<SharedRepoScan>, RepoFlightError>>;
type RepoFlightRead = SharedFuture<BoxFuture<'static, RepoFlightResult>>;

pub(in crate::worktrees::inventory) struct RepoScanFlight {
    pub(in crate::worktrees::inventory) id: Uuid,
    pub(in crate::worktrees::inventory) start_epoch: u64,
    pub(in crate::worktrees::inventory) observed_epoch: u64,
    pub(in crate::worktrees::inventory) before_get: bool,
    pub(in crate::worktrees::inventory) endpoint: Arc<Endpoint>,
    pub(in crate::worktrees::inventory) read: RepoFlightRead,
    waiters: usize,
    abort: tokio::task::AbortHandle,
}

#[cfg(test)]
impl RepoScanFlight {
    pub(in crate::worktrees::inventory) fn waiters(&self) -> usize {
        self.waiters
    }
}

pub(in crate::worktrees::inventory) struct RepoScanEntry {
    pub(in crate::worktrees::inventory) value: Option<Arc<SharedRepoScan>>,
    pub(in crate::worktrees::inventory) expired: bool,
    pub(in crate::worktrees::inventory) loading: Option<RepoScanFlight>,
    pub(in crate::worktrees::inventory) owners: HashSet<Uuid>,
}

impl RepoScanEntry {
    fn new(owner: Uuid) -> Self {
        let mut owners = HashSet::new();
        owners.insert(owner);
        Self { value: None, expired: true, loading: None, owners }
    }
}

#[derive(Clone)]
pub(in crate::worktrees::inventory) struct RepoFlightRef {
    pub(in crate::worktrees::inventory) key: RepoScanKey,
    pub(in crate::worktrees::inventory) id: Uuid,
    pub(in crate::worktrees::inventory) start_epoch: u64,
}

struct RepoWaiterGuard {
    cache: EventCache,
    key: RepoScanKey,
    id: Uuid,
    done: bool,
}

impl Drop for RepoWaiterGuard {
    fn drop(&mut self) {
        if self.done {
            return;
        }
        let mut cache = self.cache.lock().unwrap();
        let mut abort = None;
        let mut remove = false;
        if let Some(entry) = cache.repo_scans.get_mut(&self.key)
            && let Some(flight) = entry.loading.as_mut()
            && flight.id == self.id
        {
            flight.waiters = flight.waiters.saturating_sub(1);
            if flight.waiters == 0 {
                abort = entry.loading.take().map(|f| f.abort);
                remove = entry.value.is_none() || entry.owners.is_empty();
            }
        }
        if remove {
            cache.repo_scans.remove(&self.key);
        }
        drop(cache);
        if let Some(handle) = abort {
            handle.abort();
        }
    }
}

struct RepoTaskGuard {
    cache: EventCache,
    key: RepoScanKey,
    id: Uuid,
    committed: bool,
}

impl Drop for RepoTaskGuard {
    fn drop(&mut self) {
        if self.committed {
            return;
        }
        let mut cache = self.cache.lock().unwrap();
        let remove = if let Some(entry) = cache.repo_scans.get_mut(&self.key) {
            if entry.loading.as_ref().is_some_and(|f| f.id == self.id) {
                entry.loading = None;
            }
            entry.loading.is_none() && (entry.value.is_none() || entry.owners.is_empty())
        } else {
            false
        };
        if remove {
            cache.repo_scans.remove(&self.key);
        }
    }
}

fn evict_repo_scans_if_full(cache: &mut InventoryCache, keep: &RepoScanKey) {
    if cache.repo_scans.len() < MAX_REPO_ENTRIES {
        return;
    }
    cache.repo_scans.retain(|k, e| {
        k == keep || e.loading.is_some() || (!e.expired && e.value.as_ref().is_some_and(|v| v.at.elapsed() < v.ttl))
    });
    let target = if cache.repo_scans.contains_key(keep) { MAX_REPO_ENTRIES } else { MAX_REPO_ENTRIES - 1 };
    while cache.repo_scans.len() > target {
        let Some(oldest) = cache
            .repo_scans
            .iter()
            .filter(|(k, e)| *k != keep && e.loading.is_none())
            .min_by_key(|(_, e)| e.value.as_ref().map(|v| v.at))
            .map(|(k, _)| k.clone())
        else {
            break;
        };
        cache.repo_scans.remove(&oldest);
    }
}

pub(in crate::worktrees::inventory) fn advance_repo_refresh_epoch(
    cache: &mut InventoryCache,
    flight: Option<&RepoFlightRef>,
    observed: u64,
) {
    if let Some(rf) = flight
        && rf.start_epoch >= cache.blocking_reset
        && let Some(entry) = cache.repo_scans.get_mut(&rf.key)
        && let Some(active) = entry.loading.as_mut()
        && active.id == rf.id
    {
        active.observed_epoch = active.observed_epoch.max(observed);
        active.before_get = false;
    }
}

pub(in crate::worktrees::inventory) fn reusable_root_proof_for_repo(
    cache: &InventoryCache,
    opened: &Path,
    ceiling: &Option<std::ffi::OsString>,
) -> Option<CachedRootProof> {
    for entry in cache.http_entries.values() {
        if !entry.require_validation
            && let Some(proof) = &entry.root_proof
            && proof.local.root == opened
            && proof.env_matches(ceiling)
        {
            return Some(proof.clone());
        }
    }
    for entry in cache.sse_entries.values() {
        if let Some(proof) = &entry.root_proof
            && proof.local.root == opened
            && proof.env_matches(ceiling)
        {
            return Some(proof.clone());
        }
    }
    None
}

fn find_fresh_repo_scan(
    cache: &mut InventoryCache,
    native: &dyn crate::opencode_wire::NativeConnection,
    workspace_id: Uuid,
    local: &Physical,
    kind: RepoScanKind,
    endpoint: &Arc<Endpoint>,
    event_fresh_only: bool,
) -> Option<(RepoScanKey, Arc<SharedRepoScan>)> {
    let candidates: &[RepoScanKind] = match kind {
        RepoScanKind::Discovery => &[RepoScanKind::Discovery],
        RepoScanKind::Listed => &[RepoScanKind::Discovery, RepoScanKind::Listed],
        RepoScanKind::Registered => &[RepoScanKind::Registered],
    };
    if !native.current(endpoint) {
        return None;
    }
    for &candidate_kind in candidates {
        let key = RepoScanKey::new(local, candidate_kind);
        let cloned = cache
            .repo_scans
            .get(&key)
            .filter(|entry| !entry.expired)
            .and_then(|entry| entry.value.as_ref())
            .filter(|scan| scan.is_fresh(endpoint, cache, event_fresh_only))
            .map(Arc::clone);
        if let Some(cloned) = cloned {
            if let Some(entry) = cache.repo_scans.get_mut(&key) {
                entry.owners.insert(workspace_id);
            }
            return Some((key, cloned));
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn commit_repo_scan(
    cache_lock: &EventCache,
    native: &dyn crate::opencode_wire::NativeConnection,
    key: &RepoScanKey,
    flight_id: Uuid,
    start_epoch: u64,
    observed_epoch: u64,
    endpoint: &Arc<Endpoint>,
    scan_duration: Duration,
    recorded: bool,
    result: Result<SharedScanData, Error>,
) -> RepoFlightResult {
    let mut cache = cache_lock.lock().unwrap();
    let owns_flight = cache.repo_scans.get(key).and_then(|e| e.loading.as_ref()).is_some_and(|f| f.id == flight_id);
    if !owns_flight {
        return None;
    }
    let final_observed = cache
        .repo_scans
        .get(key)
        .and_then(|e| e.loading.as_ref())
        .map_or(observed_epoch, |f| f.observed_epoch.max(observed_epoch));
    let endpoint_current = native.current(endpoint);
    match result {
        Ok(data) => {
            let valid = endpoint_current && cache.valid_since(start_epoch, final_observed, Some(&data.project));
            if let Some(entry) = cache.repo_scans.get_mut(key) {
                entry.loading = None;
                if valid && !entry.owners.is_empty() {
                    let shared = Arc::new(SharedRepoScan::from_data(
                        endpoint.clone(),
                        start_epoch,
                        final_observed,
                        scan_duration,
                        data,
                    ));
                    entry.value = Some(Arc::clone(&shared));
                    entry.expired = false;
                    return Some(Ok(shared));
                }
                if entry.value.is_none() || entry.owners.is_empty() {
                    cache.repo_scans.remove(key);
                }
            }
            None
        }
        Err(err) => {
            let valid = endpoint_current && cache.valid_since(start_epoch, final_observed, None);
            if let Some(entry) = cache.repo_scans.get_mut(key) {
                entry.loading = None;
                if entry.value.is_none() || entry.owners.is_empty() {
                    cache.repo_scans.remove(key);
                }
            }
            if !valid {
                None
            } else {
                Some(Err(((err.0, err.1.0, recorded), Some(endpoint.clone()), final_observed, scan_duration)))
            }
        }
    }
}

enum FlightAction {
    Wait(RepoFlightRead, RepoWaiterGuard),
    WaitPrevious(RepoFlightRead),
}

#[allow(clippy::too_many_arguments)]
fn start_or_join_flight(
    ctx: &super::super::ScanContext,
    w: &Workspace,
    read: CatalogueRead,
    endpoint: &Arc<Endpoint>,
    project: &str,
    local: &Physical,
    main: &Physical,
    config: &config::EffectiveConfig,
    deadline: tokio::time::Instant,
    key: &RepoScanKey,
    epoch: u64,
    entry: &mut RepoScanEntry,
) -> FlightAction {
    if let Some(flight) = entry.loading.as_mut() {
        let compatible = Arc::ptr_eq(&flight.endpoint, endpoint)
            && flight.start_epoch >= ctx.blocking_reset_snapshot()
            && (flight.before_get || flight.observed_epoch == epoch);
        if compatible {
            flight.waiters += 1;
            let guard = RepoWaiterGuard { cache: Arc::clone(&ctx.cache), key: key.clone(), id: flight.id, done: false };
            return FlightAction::Wait(flight.read.clone(), guard);
        }
        return FlightAction::WaitPrevious(flight.read.clone());
    }
    let (done, receive) = tokio::sync::oneshot::channel();
    let shared_read = async move { receive.await.ok().flatten() }.boxed().shared();
    let flight_id = Uuid::new_v4();
    let scan_ctx = ctx.clone().with_repo_flight(RepoFlightRef { key: key.clone(), id: flight_id, start_epoch: epoch });
    let (w_owned, endpoint_owned, project_owned) = (w.clone(), Arc::clone(endpoint), project.to_owned());
    let (local_owned, main_owned, config_owned) = (local.clone(), main.clone(), config.clone());
    let (key_owned, cache_clone, native_clone) = (key.clone(), Arc::clone(&ctx.cache), Arc::clone(&ctx.native));
    let suppressed = crate::diagnostics::is_suppressed();
    #[cfg(test)]
    let capture = crate::diagnostics::test_capture_current();
    #[cfg(test)]
    let after_native_list = super::take_after_native_list();
    #[cfg(test)]
    let request_trace = crate::worktrees::fence_test_trace::REQUEST.try_with(Clone::clone).ok();
    let handle = tokio::spawn(async move {
        let mut task_guard =
            RepoTaskGuard { cache: Arc::clone(&cache_clone), key: key_owned.clone(), id: flight_id, committed: false };
        let scan_started = Instant::now();
        let fut = run_shared_repo_scan(
            &scan_ctx,
            &w_owned,
            read,
            &endpoint_owned,
            &project_owned,
            &local_owned,
            &main_owned,
            &config_owned,
            deadline,
        );
        let fut = async move { if suppressed { crate::diagnostics::suppress(fut).await } else { fut.await } };
        #[cfg(test)]
        let fut = async move {
            let fut = crate::diagnostics::with_test_capture(capture, fut);
            let fut = super::with_after_native_list(after_native_list, fut);
            if let Some(trace) = request_trace {
                crate::worktrees::fence_test_trace::REQUEST.scope(trace, fut).await
            } else {
                fut.await
            }
        };
        let result = fut.await;
        let scan_duration = scan_started.elapsed();
        let observed = scan_ctx.observed_epoch();
        task_guard.committed = true;
        let committed = commit_repo_scan(
            &cache_clone,
            native_clone.as_ref(),
            &key_owned,
            flight_id,
            epoch,
            observed,
            &endpoint_owned,
            scan_duration,
            !suppressed,
            result,
        );
        let _ = done.send(committed);
    });
    let guard = RepoWaiterGuard { cache: Arc::clone(&ctx.cache), key: key.clone(), id: flight_id, done: false };
    entry.loading = Some(RepoScanFlight {
        id: flight_id,
        start_epoch: epoch,
        observed_epoch: epoch,
        before_get: key.kind == RepoScanKind::Discovery,
        endpoint: Arc::clone(endpoint),
        read: shared_read.clone(),
        waiters: 1,
        abort: handle.abort_handle(),
    });
    FlightAction::Wait(shared_read, guard)
}

/// Acquires a cached or coalesced repository scan for `(local.common, local.common_id, kind)`.
#[allow(clippy::too_many_arguments)]
pub(in crate::worktrees::inventory) async fn acquire_repo_scan(
    ctx: &super::super::ScanContext,
    w: &Workspace,
    read: CatalogueRead,
    endpoint: &Arc<Endpoint>,
    project: &str,
    local: &Physical,
    main: &Physical,
    config: &config::EffectiveConfig,
    deadline: tokio::time::Instant,
    force_fresh: bool,
    event_fresh_only: bool,
    phases: &mut ScanPhases,
) -> Result<Arc<SharedRepoScan>, RepoFlightError> {
    let kind = RepoScanKind::from_read(read);
    let key = RepoScanKey::new(local, kind);
    let started = Instant::now();
    let mut skip_cached = force_fresh;
    for _ in 0..4 {
        let candidate = if skip_cached {
            None
        } else {
            let mut cache = ctx.cache.lock().unwrap();
            find_fresh_repo_scan(&mut cache, ctx.native(), w.id, local, kind, endpoint, event_fresh_only)
        };
        if let Some((hit_key, hit)) = candidate {
            let cfg_check = hit.config.clone();
            if inventory_read(move || cfg_check.is_unchanged_sync()).await.unwrap_or(false) {
                ctx.observed_epoch.fetch_max(hit.observed_epoch, Ordering::Relaxed);
                return Ok(hit);
            }
            let mut cache = ctx.cache.lock().unwrap();
            if let Some(entry) = cache.repo_scans.get_mut(&hit_key) {
                entry.expired = true;
            }
            skip_cached = true;
            continue;
        }
        let action = {
            let mut cache = ctx.cache.lock().unwrap();
            let epoch = cache.stamp();
            if !ctx.native().current(endpoint) {
                let err = crate::opencode_wire::upstream_error();
                let recorded = !crate::diagnostics::is_suppressed();
                return Err(((err.0, err.1.0, recorded), Some(endpoint.clone()), epoch, started.elapsed()));
            }
            let blocking_reset = cache.blocking_reset;
            let d_key = RepoScanKey::new(local, RepoScanKind::Discovery);
            let join_discovery = if kind == RepoScanKind::Listed
                && let Some(disc) = cache.repo_scans.get_mut(&d_key)
                && let Some(flight) = disc.loading.as_mut()
                && Arc::ptr_eq(&flight.endpoint, endpoint)
                && flight.start_epoch >= blocking_reset
                && (flight.before_get || flight.observed_epoch == epoch)
            {
                flight.waiters += 1;
                let guard = RepoWaiterGuard { cache: Arc::clone(&ctx.cache), key: d_key, id: flight.id, done: false };
                disc.owners.insert(w.id);
                Some(FlightAction::Wait(flight.read.clone(), guard))
            } else {
                None
            };
            match join_discovery {
                Some(act) => act,
                None => {
                    evict_repo_scans_if_full(&mut cache, &key);
                    let entry = cache.repo_scans.entry(key.clone()).or_insert_with(|| RepoScanEntry::new(w.id));
                    entry.owners.insert(w.id);
                    ctx.set_blocking_reset_snapshot(blocking_reset);
                    start_or_join_flight(
                        ctx, w, read, endpoint, project, local, main, config, deadline, &key, epoch, entry,
                    )
                }
            }
        };
        match action {
            FlightAction::WaitPrevious(prev) => {
                tokio::select! {
                    biased;
                    _ = prev => {}
                    _ = tokio::time::sleep_until(deadline) => {
                        phases.timed_out = true;
                        let err = native_error();
                        let recorded = !crate::diagnostics::is_suppressed();
                        return Err(((err.0, err.1.0, recorded), Some(endpoint.clone()), ctx.observed_epoch(), started.elapsed()));
                    }
                }
                continue;
            }
            FlightAction::Wait(read_fut, mut guard) => {
                let res = tokio::select! {
                    biased;
                    res = read_fut => res,
                    _ = tokio::time::sleep_until(deadline) => {
                        phases.timed_out = true;
                        let err = native_error();
                        let recorded = !crate::diagnostics::is_suppressed();
                        return Err(((err.0, err.1.0, recorded), Some(endpoint.clone()), ctx.observed_epoch(), started.elapsed()));
                    }
                };
                guard.done = true;
                match res {
                    Some(Ok(scan)) => {
                        ctx.observed_epoch.fetch_max(scan.observed_epoch, Ordering::Relaxed);
                        return Ok(scan);
                    }
                    Some(Err(err)) => return Err(err),
                    None => {
                        let fenced = {
                            let cache = ctx.cache.lock().unwrap();
                            ctx.is_fenced_by_blocking_reset(&cache)
                        };
                        if fenced {
                            return Err((
                                (axum::http::StatusCode::BAD_GATEWAY, serde_json::json!({}), true),
                                Some(endpoint.clone()),
                                ctx.observed_epoch(),
                                started.elapsed(),
                            ));
                        }
                        continue;
                    }
                }
            }
        }
    }
    let err = native_error();
    let recorded = !crate::diagnostics::is_suppressed();
    Err(((err.0, err.1.0, recorded), Some(endpoint.clone()), ctx.observed_epoch(), started.elapsed()))
}

/// Projects a `SharedRepoScan` into a workspace-specific `Catalogue`, reusing cached projections
/// for workspaces opened at the same `(w.path, native_dir, scoped)`.
#[allow(clippy::too_many_arguments)]
pub(in crate::worktrees::inventory) async fn project_shared_scan(
    ctx: &super::super::ScanContext,
    w: &Workspace,
    read: CatalogueRead,
    scoped: bool,
    local: &Physical,
    native_dir: &str,
    scan: &SharedRepoScan,
    phases: &mut ScanPhases,
) -> Result<(Arc<Catalogue>, Option<CachedRootProof>), Error> {
    if read == CatalogueRead::Registered && !scan.registered_roots.contains(&local.root) {
        let (status, mut body) = silent_native_error();
        body["reason"] = serde_json::json!(ROOT_REGISTRATION_MISSING);
        return Err((status, body));
    }
    if local.common != scan.main.common || local.common_id != scan.main.common_id {
        return Err(conflict("Workspace and native project do not share a checkout"));
    }
    let tail = w.path.strip_prefix(&local.root).map_err(|_| native_error())?;
    if let Some(cached) = scan.get_projected(&w.path, native_dir, scoped) {
        let (local_check, main_check, config_check) = (local.clone(), scan.main.clone(), scan.config.clone());
        let opened = w.path.clone();
        let live = inventory_read(move || {
            local_check.live_with_main_for(&opened, &main_check) && config_check.is_unchanged_sync()
        })
        .await
        .unwrap_or(false);
        if live {
            let root_proof = CachedRootProof::capture(local.clone(), scan.main.clone(), scan.config.clone());
            return Ok((cached, root_proof));
        }
    }
    let filtered: Vec<(String, PathBuf, String, Physical)> = if scoped {
        scan.verified_roots.iter().filter(|(_, root, _, _)| root.starts_with(&ctx.scope)).cloned().collect()
    } else {
        (*scan.verified_roots).clone()
    };
    let mut checked = Box::pin(verify::project_trees(&ctx.scope, local, native_dir, tail, filtered, phases)).await?;
    phases.trees = checked.len();
    if !ctx.workspace_valid(w.id) {
        return Err(crate::not_found());
    }
    if !checked.iter().any(|t| t.slug == "root" && !t.nested_missing) {
        return Err(native_error());
    }
    Box::pin(verify::verify_catalogue_stable(local, &scan.main, &checked, &scan.config, phases)).await?;
    checked.sort_by_key(|t| (t.slug != "root", t.branch.clone(), t.slug.clone()));
    let main_root = scan.main.root.clone();
    let cat = Arc::new(
        Catalogue::new(
            scan.project.clone(),
            checked,
            main_root.join(".codenomad/worktrees"),
            main_root,
            scan.observation,
        )
        .with_worktrees_admin(scan.worktrees_admin.clone()),
    );
    scan.store_projected(&w.path, native_dir, scoped, Arc::clone(&cat));
    let root_proof = CachedRootProof::capture(local.clone(), scan.main.clone(), scan.config.clone());
    Ok((cat, root_proof))
}
