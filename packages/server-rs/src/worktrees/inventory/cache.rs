//! Shared 10-second worktree inventory cache (TS `worktree-inventory.ts` & `manager.ts` parity).
//! HTTP discovery, registered-only HTTP admission and SSE/receipt reads have separate flights
//! and share one invalidation serial and lock order (`app.inner` before `app.linked_events`).
mod http;
mod http_scan;
mod last_known;
mod revisions;
mod sse;

use super::Catalogue;
use crate::App;
use axum::http::StatusCode as Status;
use futures_util::future::{BoxFuture, Shared as SharedFuture};
pub(in crate::worktrees) use http::{history_catalogue, http_list, media_http_read};
pub(crate) use http::{http_read, http_read_with_local, warm_http_snapshot};
pub(in crate::worktrees) use last_known::{LastKnownLookup, ReadProof, git_unusable, last_known_catalogue};
pub(in crate::worktrees) use revisions::{authority_revision, event_revision, workspace_revision};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
#[cfg(test)]
pub use sse::event_catalogue;
pub use sse::event_catalogue_at;
pub(in crate::worktrees) use sse::{receipt_catalogue, trigger_background_sse_refresh};
use std::{
    collections::HashMap,
    hash::{Hash, Hasher},
    sync::Arc,
    time::{Duration, Instant},
};
use uuid::Uuid;

const MAX_AGE: Duration = Duration::from_secs(10);
const MAX_ENTRIES: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReadMode {
    /// Display read (`GET /worktrees` without `fresh=true`): returns fresh (< 10 s) or
    /// expired/lazy-invalidated snapshot immediately while triggering at most one background
    /// refresh (subject to 10 s failure retry backoff). Blocks only when empty or after a
    /// blocking invalidation (`create`/`remove`/`place`/`git-init`).
    Cached,
    /// Authorization/read path: returns a non-expired, non-invalidated (< 10 s) snapshot;
    /// otherwise waits for a validated scan (coalescing concurrent callers and serializing
    /// behind any invalidated in-flight scan).
    Validated,
    /// Try the native registrations without waiting for strategy discovery.
    Registered,
    /// Explicit fresh scan (`?fresh=true`, live-check mismatch): ignores any cached value and
    /// waits for a new scan (still serializing behind an invalidated in-flight scan).
    Fresh,
    /// Atomically claim the single miss-triggered refresh for `observed_generation`: returns a
    /// newer fresh snapshot or the already-refreshed generation without rescanning, or joins /
    /// starts a fresh scan and records `refreshed_on_miss = true` on publication.
    RefreshOnMiss(u64),
}

#[derive(Clone)]
pub(crate) enum HttpSnapshot {
    Git(Arc<Catalogue>),
    NonGit,
    MissingGit,
}

impl HttpSnapshot {
    fn same_snapshot(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Git(a), Self::Git(b)) => a.same_snapshot(b),
            (Self::NonGit, Self::NonGit) | (Self::MissingGit, Self::MissingGit) => true,
            _ => false,
        }
    }

    fn same_authority(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Git(a), Self::Git(b)) => a.same_authority(b),
            _ => self.same_snapshot(other),
        }
    }

    fn authority_fingerprint(&self) -> [u8; 32] {
        let mut hash = AuthorityHasher(Sha256::new());
        match self {
            Self::Git(cat) => (0u8, &cat.project, &cat.main, &cat.trees).hash(&mut hash),
            Self::NonGit => 1u8.hash(&mut hash),
            Self::MissingGit => 2u8.hash(&mut hash),
        }
        hash.0.finalize().into()
    }

    fn project(&self) -> Option<&str> {
        match self {
            Self::Git(cat) => Some(cat.project.as_str()),
            Self::NonGit | Self::MissingGit => None,
        }
    }

    pub(crate) fn catalogue(self) -> Option<Arc<Catalogue>> {
        match self {
            Self::Git(cat) => Some(cat),
            Self::NonGit | Self::MissingGit => None,
        }
    }
}

struct AuthorityHasher(Sha256);

impl Hasher for AuthorityHasher {
    fn write(&mut self, bytes: &[u8]) {
        self.0.update((bytes.len() as u64).to_le_bytes());
        self.0.update(bytes);
    }

    fn finish(&self) -> u64 {
        u64::from_le_bytes(self.0.clone().finalize()[..8].try_into().unwrap())
    }
}

pub(crate) struct CachedHttp {
    pub snapshot: HttpSnapshot,
    pub from_cache: bool,
    pub refreshed_on_miss: bool,
    pub generation: u64,
    pub registered_only: bool,
    /// Host Git availability proven by this exact read (`Some(true)` for fresh Git/NonGit,
    /// `Some(false)` for fresh MissingGit, `None` for cache hits or `FallbackNonGit`).
    pub git_probed: Option<bool>,
}

type CachedError = (Status, Value, bool);
type SseFlightResult = Option<Option<Arc<Catalogue>>>;
type SseRead = SharedFuture<BoxFuture<'static, SseFlightResult>>;
type HttpFlightSuccess = (HttpSnapshot, Option<Arc<crate::opencode_wire::Endpoint>>, u64, bool, u64, Option<bool>);
type HttpFlightError = (CachedError, Option<Arc<crate::opencode_wire::Endpoint>>, u64);
type HttpFlightResult = Option<Result<HttpFlightSuccess, HttpFlightError>>;
type HttpRead = SharedFuture<BoxFuture<'static, HttpFlightResult>>;

#[derive(Clone)]
pub(super) struct CachedRootProof {
    pub(super) local: Arc<super::Physical>,
    pub(super) main: Arc<super::Physical>,
    pub(super) config: Arc<super::config::EffectiveConfig>,
    ceiling: Option<std::ffi::OsString>,
    path_env: Option<std::ffi::OsString>,
    #[cfg(test)]
    dubious_root: Option<std::ffi::OsString>,
}

impl CachedRootProof {
    pub(super) fn capture(
        local: super::Physical,
        main: super::Physical,
        config: super::config::EffectiveConfig,
    ) -> Option<Self> {
        if crate::worktrees::exact_root_cache::has_override_env() || !config.root_proof_reusable(&local, &main) {
            return None;
        }
        Some(Self {
            local: Arc::new(local),
            main: Arc::new(main),
            config: Arc::new(config),
            ceiling: crate::worktrees::exact_root_cache::ceiling_env(),
            path_env: std::env::var_os("PATH"),
            #[cfg(test)]
            dubious_root: std::env::var_os("CNRS_TEST_DUBIOUS_CHECKOUT_ROOT"),
        })
    }

    pub(super) fn env_matches(&self, ceiling: &Option<std::ffi::OsString>) -> bool {
        if crate::worktrees::exact_root_cache::has_override_env()
            || &self.ceiling != ceiling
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

    pub(super) fn verify_live_sync(&self, opened: &std::path::Path) -> bool {
        self.local.live_with_main_for(opened, &self.main)
            && super::scan::default_owner(&self.local)
            && (self.local.root == self.main.root || super::scan::default_owner(&self.main))
            && self.config.is_unchanged_sync()
    }
}

pub(super) struct HttpScanSuccess {
    pub(super) snapshot: HttpSnapshot,
    pub(super) endpoint: Option<Arc<crate::opencode_wire::Endpoint>>,
    pub(super) observation: u64,
    pub(super) observed_epoch: u64,
    pub(super) git_probed: Option<bool>,
    pub(super) root_proof: Option<CachedRootProof>,
}

struct SseFlight {
    id: Uuid,
    epoch: u64,
    sse_gen: u64,
    endpoint: Arc<crate::opencode_wire::Endpoint>,
    read: SseRead,
}

struct SseEntry {
    at: Instant,
    retry_at: Option<Instant>,
    value: Option<Arc<Catalogue>>,
    endpoint: Arc<crate::opencode_wire::Endpoint>,
    loading: Option<SseFlight>,
}

struct HttpFlight {
    id: Uuid,
    epoch: u64,
    read: HttpRead,
}

struct HttpEntry {
    at: Instant,
    generation: u64,
    expired: bool,
    retry_at: Option<Instant>,
    require_validation: bool,
    refreshed_on_miss: bool,
    pending_refreshed_on_miss: bool,
    /// `Some(val)` records `GIT_CEILING_DIRECTORIES` observed consistently across the scan.
    ceiling: Option<Option<std::ffi::OsString>>,
    /// Git-proved root/main layouts and config watch reusable on subsequent fresh/expired scans
    /// after live disk + env re-verification (cleared on blocking invalidation and retirement).
    root_proof: Option<CachedRootProof>,
    value: Option<HttpSnapshot>,
    endpoint: Option<Arc<crate::opencode_wire::Endpoint>>,
    loading: Option<HttpFlight>,
}

impl HttpEntry {
    fn empty(at: Instant) -> Self {
        Self {
            at,
            generation: 0,
            expired: true,
            retry_at: None,
            require_validation: false,
            refreshed_on_miss: false,
            pending_refreshed_on_miss: false,
            ceiling: None,
            root_proof: None,
            value: None,
            endpoint: None,
            loading: None,
        }
    }

    fn reset_retired(&mut self) {
        self.value = None;
        self.endpoint = None;
        self.ceiling = None;
        self.root_proof = None;
        self.expired = true;
        self.retry_at = None;
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum HttpLane {
    Discovery,
    Registered,
}

pub(super) type HttpKey = (Uuid, HttpLane);

#[derive(Clone, Copy)]
pub(super) struct RefreshFlight {
    pub(super) key: HttpKey,
    pub(super) id: Uuid,
    pub(super) start_epoch: u64,
}

struct AuthorityObservation {
    observation: u64,
    fingerprint: [u8; 32],
    revision: u64,
}

#[derive(Default)]
struct HttpAuthority {
    // Serialize the GET only. Native strategy refresh and filesystem validation
    // can run concurrently in the two lanes.
    list_gate: Arc<tokio::sync::Mutex<()>>,
    latest: Option<AuthorityObservation>,
}

pub(super) fn native_list_gate(app: &App, workspace_id: Uuid) -> Arc<tokio::sync::Mutex<()>> {
    let workspaces = app.inner.lock().unwrap();
    if !workspaces.workspaces.iter().any(|item| item.id == workspace_id) {
        return Arc::new(tokio::sync::Mutex::new(()));
    }
    app.linked_events.lock().unwrap().http_authority.entry(workspace_id).or_default().list_gate.clone()
}

pub(super) fn next_observation() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static OBSERVATIONS: AtomicU64 = AtomicU64::new(1);
    OBSERVATIONS.fetch_add(1, Ordering::Relaxed)
}

/// Capture the cache epoch after `POST /api/worktree/refresh` returns and before `GET /api/worktree`
/// starts, so a `worktree.updated` event emitted by this refresh does not self-invalidate the scan.
/// Blocking invalidations (`create`/`remove`/`place`/`git-init`) still fence the flight via
/// `blocking_reset` and leave `flight.epoch` unchanged so late callers continue serializing behind it.
pub(super) fn advance_refresh_epoch(cache: &EventCache, flight: Option<RefreshFlight>) -> u64 {
    let mut cache = cache.lock().unwrap();
    let observed = cache.stamp();
    if let Some(flight) = flight
        && flight.start_epoch >= cache.blocking_reset
        && let Some(entry) = cache.http_entries.get_mut(&flight.key)
        && let Some(active) = entry.loading.as_mut()
        && active.id == flight.id
    {
        active.epoch = observed;
    }
    observed
}

#[cfg(test)]
type NativeListBarrier = (Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>);

#[cfg(test)]
tokio::task_local! {
    static AFTER_NATIVE_LIST: std::cell::RefCell<Option<NativeListBarrier>>;
}

#[cfg(test)]
pub(super) async fn after_native_list() {
    if let Ok(Some((entered, release))) = AFTER_NATIVE_LIST.try_with(|barrier| barrier.borrow_mut().take()) {
        entered.notify_one();
        release.notified().await;
    }
}

#[cfg(test)]
pub(super) fn take_after_native_list() -> Option<NativeListBarrier> {
    AFTER_NATIVE_LIST.try_with(|barrier| barrier.borrow_mut().take()).ok().flatten()
}

#[cfg(test)]
pub(super) async fn with_after_native_list<F: std::future::Future>(
    barrier: Option<NativeListBarrier>,
    f: F,
) -> F::Output {
    match barrier {
        Some(barrier) => AFTER_NATIVE_LIST.scope(std::cell::RefCell::new(Some(barrier)), f).await,
        None => f.await,
    }
}

pub type EventCache = Arc<std::sync::Mutex<InventoryCache>>;

#[derive(Default)]
pub struct InventoryCache {
    serial: u64,
    reset: u64,
    blocking_reset: u64,
    next_generation: u64,
    changed: HashMap<String, u64>,
    /// Per workspace, the last project invalidation that may concern it.
    concerned: HashMap<Uuid, u64>,
    sse_generation: HashMap<Uuid, u64>,
    http_authority: HashMap<Uuid, HttpAuthority>,
    sse_entries: HashMap<Uuid, SseEntry>,
    http_entries: HashMap<HttpKey, HttpEntry>,
    last_known: HashMap<Uuid, (Option<Arc<crate::opencode_wire::Endpoint>>, Arc<Catalogue>)>,
    /// Proofs that run after a read: `None` while one runs, else the earliest next attempt.
    read_proofs: HashMap<Uuid, Option<Instant>>,
    #[cfg(test)]
    test_joins: usize,
    #[cfg(test)]
    test_wait_previous: usize,
    #[cfg(test)]
    pub(super) test_fail_after_refresh: bool,
}

impl InventoryCache {
    fn record_last_known(
        &mut self,
        id: Uuid,
        endpoint: Option<Arc<crate::opencode_wire::Endpoint>>,
        cat: Arc<Catalogue>,
    ) {
        if let Some((prev_ep, prev)) = self.last_known.get(&id)
            && prev.observation > cat.observation
            && match (prev_ep, &endpoint) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                (None, None) => true,
                _ => false,
            }
        {
            return;
        }
        if self.last_known.len() >= MAX_ENTRIES
            && !self.last_known.contains_key(&id)
            && let Some(oldest) = self.last_known.iter().min_by_key(|(_, (_, c))| c.observation).map(|(&k, _)| k)
        {
            self.last_known.remove(&oldest);
        }
        self.last_known.insert(id, (endpoint, cat));
    }

    pub(in crate::worktrees) fn stamp(&self) -> u64 {
        self.serial
    }

    pub(in crate::worktrees) fn valid(&self, stamp: u64, project: Option<&str>) -> bool {
        stamp >= self.reset
            && project.is_none_or(|project| self.changed.get(project).is_none_or(|&changed| stamp >= changed))
    }

    pub(in crate::worktrees) fn valid_since(
        &self,
        start_epoch: u64,
        observed_epoch: u64,
        project: Option<&str>,
    ) -> bool {
        start_epoch >= self.blocking_reset && self.valid(observed_epoch, project)
    }

    pub(in crate::worktrees) fn cached(
        &self,
        id: Uuid,
        endpoint: &Arc<crate::opencode_wire::Endpoint>,
    ) -> Option<Arc<Catalogue>> {
        let entry = self.sse_entries.get(&id)?;
        (Arc::ptr_eq(&entry.endpoint, endpoint) && entry.at.elapsed() < MAX_AGE)
            .then_some(entry.value.as_ref()?)
            .map(Arc::clone)
    }

    fn invalidate_project(&mut self, project: &str, open: impl IntoIterator<Item = Uuid>) {
        self.serial += 1;
        self.changed.insert(project.into(), self.serial);
        // A workspace known to hold another project keeps its revision.
        for id in open {
            if self.last_known.get(&id).is_none_or(|(_, cat)| cat.project == project) {
                self.concerned.insert(id, self.serial);
            }
        }
        // Failed cold entries stay: their retry delay holds back a scan of an unknown project.
        self.sse_entries
            .retain(|_, entry| entry.value.as_ref().is_none_or(|v| v.project != project) || entry.loading.is_some());
        for entry in self.sse_entries.values_mut() {
            if entry.value.as_ref().is_some_and(|v| v.project == project) {
                entry.value = None;
                entry.retry_at = None;
            }
        }
        for entry in self.http_entries.values_mut() {
            // A non-Git answer names no project: this event may be the `git init` that ends it.
            if entry.value.as_ref().is_some_and(|v| v.project().is_none_or(|p| p == project)) {
                entry.expired = true;
                entry.retry_at = None;
            }
        }
    }

    #[cfg(test)]
    pub(in crate::worktrees) fn advance_for_test(&mut self, by: Duration) {
        for entry in self.http_entries.values_mut() {
            if let Some(earlier) = entry.at.checked_sub(by) {
                entry.at = earlier;
            }
            if let Some(retry) = entry.retry_at {
                entry.retry_at = retry.checked_sub(by);
            }
        }
        for entry in self.sse_entries.values_mut() {
            if let Some(earlier) = entry.at.checked_sub(by) {
                entry.at = earlier;
            }
            if let Some(retry) = entry.retry_at {
                entry.retry_at = retry.checked_sub(by);
            }
        }
    }

    fn sse_gen(&self, id: Uuid) -> u64 {
        self.sse_generation.get(&id).copied().unwrap_or(0)
    }

    fn invalidate_sse_for_http_change(
        &mut self,
        id: Uuid,
        endpoint: Option<&Arc<crate::opencode_wire::Endpoint>>,
        latest: &HttpSnapshot,
    ) {
        let http_changed = self
            .http_entries
            .get(&(id, HttpLane::Discovery))
            .filter(|e| match (&e.endpoint, endpoint) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                (None, None) => true,
                _ => false,
            })
            .and_then(|e| e.value.as_ref())
            .is_some_and(|old| !old.same_authority(latest));
        let sse_differs = self.sse_entries.get(&id).is_some_and(|e| match &e.value {
            Some(old) => match (latest, endpoint) {
                (HttpSnapshot::Git(cat), Some(ep)) if Arc::ptr_eq(&e.endpoint, ep) => !old.same_authority(cat),
                _ => true,
            },
            // A cold SSE flight already in progress or backed off after failure may hold an older
            // observation than this HTTP publication; clear it so SSE picks up the healthy state.
            None => e.loading.is_some() || e.retry_at.is_some(),
        });
        if http_changed || sse_differs {
            let generation = self.sse_generation.entry(id).or_insert(0);
            *generation = generation.wrapping_add(1);
            if let Some(sse) = self.sse_entries.get_mut(&id) {
                sse.value = None;
                sse.retry_at = None;
                if sse.loading.is_none() {
                    self.sse_entries.remove(&id);
                }
            }
        } else if let Some(sse) = self.sse_entries.get_mut(&id) {
            sse.retry_at = None;
            let expired = sse.at.elapsed() >= MAX_AGE;
            if expired {
                sse.value = None;
            }
            if sse.loading.is_none() && (sse.value.is_none() || expired) {
                self.sse_entries.remove(&id);
            }
        }
    }

    fn reusable_root_proof(&self, key: HttpKey, ceiling: &Option<std::ffi::OsString>) -> Option<CachedRootProof> {
        let other = if key.1 == HttpLane::Discovery { HttpLane::Registered } else { HttpLane::Discovery };
        for lane in [key.1, other] {
            if let Some(entry) = self.http_entries.get(&(key.0, lane))
                && !entry.require_validation
                && let Some(proof) = &entry.root_proof
                && proof.env_matches(ceiling)
            {
                return Some(proof.clone());
            }
        }
        None
    }

    fn evict_http_if_full(&mut self, keep: HttpKey) {
        if self.http_entries.len() < MAX_ENTRIES {
            return;
        }
        self.http_entries.retain(|&k, e| k == keep || e.loading.is_some() || (!e.expired && e.at.elapsed() < MAX_AGE));
        let target = if self.http_entries.contains_key(&keep) { MAX_ENTRIES } else { MAX_ENTRIES - 1 };
        while self.http_entries.len() > target {
            let Some(oldest) = self
                .http_entries
                .iter()
                .filter(|&(&k, e)| k != keep && e.loading.is_none())
                .min_by_key(|(_, e)| e.at)
                .map(|(&k, _)| k)
            else {
                break;
            };
            self.http_entries.remove(&oldest);
        }
    }
}

fn invalidate_mode(app: &App, blocking: bool) {
    let mut cache = app.linked_events.lock().unwrap();
    cache.serial += 1;
    cache.reset = cache.serial;
    if blocking {
        cache.blocking_reset = cache.serial;
    }
    cache.changed.clear();
    cache.sse_entries.retain(|_, entry| entry.loading.is_some());
    for entry in cache.sse_entries.values_mut() {
        entry.value = None;
        entry.retry_at = None;
    }
    for entry in cache.http_entries.values_mut() {
        entry.expired = true;
        entry.retry_at = None;
        if blocking {
            entry.require_validation = true;
            entry.root_proof = None;
        }
    }
    drop(cache);
    app.linked_authority_changed.notify_waiters();
}

/// Lazy invalidation (`worktree.updated` without `projectID`): retains the last HTTP display
/// snapshot while fencing running scans and forcing `Validated`/`Fresh` callers to reload.
pub fn invalidate(app: &App) {
    invalidate_mode(app, false);
}

/// Project-scoped lazy invalidation (`worktree.updated` with `data.projectID`): invalidates
/// only entries belonging to `project` while leaving unrelated open projects warm.
pub fn invalidate_project(app: &App, project: &str) {
    {
        let workspaces = app.inner.lock().unwrap();
        let open = workspaces.workspaces.iter().map(|w| w.id);
        app.linked_events.lock().unwrap().invalidate_project(project, open);
    }
    app.linked_authority_changed.notify_waiters();
}

/// Blocking invalidation (`create`/`remove`/`place`/`git-init`): forces even `Cached` display
/// reads to wait for the post-mutation scan instead of returning a pre-mutation snapshot.
pub fn invalidate_blocking(app: &App) {
    invalidate_mode(app, true);
}

pub struct BlockingInvalidation<'a>(Option<&'a App>);

impl BlockingInvalidation<'_> {
    pub fn disarm(mut self) {
        self.0 = None;
    }
}

impl Drop for BlockingInvalidation<'_> {
    fn drop(&mut self) {
        if let Some(app) = self.0 {
            invalidate_blocking(app);
        }
    }
}

pub fn blocking_invalidation(app: &App) -> BlockingInvalidation<'_> {
    BlockingInvalidation(Some(app))
}

pub(in crate::worktrees) fn revision(app: &App) -> u64 {
    app.linked_events.lock().unwrap().stamp()
}

pub(crate) fn is_http_inventory_warm(app: &App, workspace_id: Uuid) -> bool {
    let cache = app.linked_events.lock().unwrap();
    cache.http_entries.get(&(workspace_id, HttpLane::Discovery)).is_some_and(|entry| {
        entry.value.is_some()
            && entry.loading.is_none()
            && !entry.expired
            && !entry.require_validation
            && entry.at.elapsed() < MAX_AGE
            && entry.endpoint.as_ref().is_none_or(|ep| app.native.current(ep))
    })
}

/// Emit `workspace.worktreesChanged` under `app.inner` only while the workspace is still alive,
/// matching `App::remove` so it can never trail `workspace.stopped`.
pub(crate) fn emit_worktrees_changed(app: &App, workspace_id: Uuid) {
    let workspaces = app.inner.lock().unwrap();
    if workspaces.workspaces.iter().any(|item| item.id == workspace_id) {
        app.emit(json!({"type":"workspace.worktreesChanged","workspaceId":workspace_id}));
    }
}

/// Returns `true` when `candidate` is `root` itself or a descendant with no `.git` marker
/// at `candidate` or any intermediate ancestor below `root` (excluding nested independent repos).
fn belongs_to_initialized_root(root: &std::path::Path, candidate: &std::path::Path) -> bool {
    if !candidate.starts_with(root) {
        return false;
    }
    if candidate == root {
        return true;
    }
    let mut cur = candidate;
    while cur != root {
        match std::fs::symlink_metadata(cur.join(".git")) {
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            _ => return false,
        }
        let Some(parent) = cur.parent() else {
            return false;
        };
        cur = parent;
    }
    true
}

/// Emit `workspace.worktreesChanged` and `workspace.filesChanged` for every live workspace at
/// `root` or beneath `root` without an intervening `.git` repository boundary.
pub(crate) async fn emit_git_init_changed(app: &App, root: &std::path::Path) {
    let candidates: Vec<(Uuid, std::path::PathBuf)> = {
        let workspaces = app.inner.lock().unwrap();
        workspaces
            .workspaces
            .iter()
            .filter(|item| item.path.starts_with(root))
            .map(|item| (item.id, item.path.clone()))
            .collect()
    };
    if candidates.is_empty() {
        return;
    }
    let root = root.to_path_buf();
    let eligible: std::collections::HashSet<Uuid> = tokio::task::spawn_blocking(move || {
        candidates.into_iter().filter(|(_, path)| belongs_to_initialized_root(&root, path)).map(|(id, _)| id).collect()
    })
    .await
    .unwrap_or_default();
    if eligible.is_empty() {
        return;
    }
    let workspaces = app.inner.lock().unwrap();
    for item in &workspaces.workspaces {
        if eligible.contains(&item.id) {
            app.emit(json!({"type":"workspace.filesChanged","workspaceId":item.id,"changes":[{"directory":item.path,"path":"."}]}));
            app.emit(json!({"type":"workspace.worktreesChanged","workspaceId":item.id}));
        }
    }
}

pub(crate) fn emit_git_changed(
    app: &App,
    opened: &std::path::Path,
    directory: &std::path::Path,
    registered: &std::path::Path,
) {
    let store = app.inner.lock().unwrap();
    let cache = app.linked_events.lock().unwrap();
    for workspace in &store.workspaces {
        let target = if workspace.path == opened {
            Some(directory)
        } else {
            // A cold Git read can populate only Registered. Choose the latest published
            // inventory before looking up the checkout, since a newer list can remove it.
            [HttpLane::Discovery, HttpLane::Registered]
                .into_iter()
                .filter_map(|lane| cache.http_entries.get(&(workspace.id, lane)))
                .filter(|entry| entry.value.is_some())
                .max_by_key(|entry| entry.generation)
                .and_then(|entry| match entry.value.as_ref()? {
                    HttpSnapshot::Git(catalogue) => catalogue.registered_projection(registered),
                    _ => None,
                })
                .filter(|tree| !tree.nested_missing)
                .map(|tree| tree.path.as_path())
        };
        if let Some(target) = target {
            app.emit(json!({"type":"workspace.filesChanged","workspaceId":workspace.id,"changes":[{"directory":target,"path":"."}]}));
        }
    }
}

pub fn forget(app: &App, id: Uuid) {
    let mut cache = app.linked_events.lock().unwrap();
    cache.sse_entries.remove(&id);
    cache.http_entries.retain(|(workspace, _), _| *workspace != id);
    cache.sse_generation.remove(&id);
    cache.http_authority.remove(&id);
    cache.last_known.remove(&id);
    cache.read_proofs.remove(&id);
    cache.concerned.remove(&id);
}

#[cfg(test)]
#[path = "cache_tests.rs"]
mod cache_tests;
#[cfg(test)]
#[path = "fresh_perf_tests.rs"]
mod fresh_perf_tests;

#[cfg(test)]
mod tests {
    #[test]
    fn invalidation_retires_only_the_project_read() {
        let mut cache = super::InventoryCache::default();
        let captured = cache.stamp();
        cache.invalidate_project("project_a", []);
        assert!(!cache.valid(captured, Some("project_a")));
        assert!(cache.valid(captured, Some("project_b")));
        assert!(cache.valid(cache.stamp(), Some("project_a")));
    }

    #[test]
    fn a_project_event_expires_a_non_git_answer() {
        let mut cache = super::InventoryCache::default();
        let key = (uuid::Uuid::new_v4(), super::HttpLane::Discovery);
        let mut entry = super::HttpEntry::empty(std::time::Instant::now());
        entry.expired = false;
        entry.value = Some(super::HttpSnapshot::NonGit);
        cache.http_entries.insert(key, entry);
        cache.invalidate_project("project_a", []);
        assert!(cache.http_entries[&key].expired);
    }
}
