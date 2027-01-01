use super::super::{
    Catalogue, Physical, ROOT_REGISTRATION_MISSING, ScanContext, inventory_read, timing::SLOW_SCAN_WARN,
};
use super::http_scan::{HttpScanOutcome, run_http_scan};
use super::{
    AuthorityObservation, CachedError, CachedHttp, CachedRootProof, HttpEntry, HttpFlight, HttpFlightResult, HttpKey,
    HttpLane, HttpRead, HttpScanSuccess, HttpSnapshot, ReadMode, RefreshFlight, RepoScanKind, adaptive_retry_backoff,
    reusable_root_proof_for_repo,
};
use crate::{App, Error, Shared, Workspace, error};
use axum::{Json, http::StatusCode as Status};
use futures_util::future::FutureExt;
use serde_json::json;
use std::{sync::Arc, time::Instant};
use uuid::Uuid;

const RESTART_LIMIT: usize = 3;

fn from_error(err: Error, recorded: bool) -> CachedError {
    (err.0, err.1.0, recorded)
}

#[track_caller]
fn to_error((status, value, recorded): CachedError) -> Error {
    let error = (status, Json(value));
    if !recorded && error.1.0["reason"] != ROOT_REGISTRATION_MISSING {
        crate::diagnostics::record_response_error(&error, std::panic::Location::caller());
    }
    error
}

/// Drop guard that clears an in-flight HTTP scan if its caller is cancelled before completion.
struct HttpFlightGuard<'a> {
    app: &'a App,
    key: HttpKey,
    flight_id: Uuid,
    committed: bool,
}

impl Drop for HttpFlightGuard<'_> {
    fn drop(&mut self) {
        if self.committed {
            return;
        }
        let mut cache = self.app.linked_events.lock().unwrap();
        if let Some(entry) = cache.http_entries.get_mut(&self.key)
            && entry.loading.as_ref().is_some_and(|f| f.id == self.flight_id)
        {
            entry.loading = None;
            entry.pending_refreshed_on_miss = false;
            if entry.value.is_none() {
                cache.http_entries.remove(&self.key);
            }
        }
    }
}

/// Aborts a spawned scan task if its caller is cancelled before completion.
struct AbortOnDrop<T>(tokio::task::JoinHandle<T>);

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

fn finish_http_scan(
    app: &App,
    w: &Workspace,
    key: HttpKey,
    flight_id: Uuid,
    epoch: u64,
    scan_ceiling: Option<std::ffi::OsString>,
    outcome: HttpScanOutcome,
) -> HttpFlightResult {
    let outcome = outcome.map(|success| {
        let fingerprint = success.snapshot.authority_fingerprint();
        (success, fingerprint)
    });
    // Keep `workspaces` (`app.inner`) locked through `app.emit` (after dropping `cache`), matching
    // `App::remove` so `workspace.worktreesChanged` can never be emitted after `workspace.stopped`.
    let workspaces = app.inner.lock().unwrap();
    let alive = workspaces.workspaces.iter().any(|item| item.id == w.id);
    let mut cache = app.linked_events.lock().unwrap();
    if !alive {
        cache.http_entries.remove(&key);
        cache.http_authority.remove(&w.id);
        cache.last_known.remove(&w.id);
        return Some(Err((from_error(error(Status::NOT_FOUND, "Workspace not found"), true), None, epoch)));
    }
    let owns_flight = cache.http_entries.get(&key).and_then(|e| e.loading.as_ref()).is_some_and(|f| f.id == flight_id);
    let (result, emit_changed, notify_authority) = match outcome {
        Ok((
            HttpScanSuccess { snapshot, endpoint, observation, observed_epoch, git_probed, root_proof, at, ttl },
            fingerprint,
        )) => {
            let effective_epoch = observed_epoch.max(epoch);
            let endpoint_current = endpoint.as_ref().is_none_or(|ep| app.native.current(ep));
            let latest = cache.http_authority.get(&w.id).and_then(|authority| authority.latest.as_ref());
            let overtaken_with_change =
                latest.is_some_and(|latest| latest.observation > observation && latest.fingerprint != fingerprint);
            let older_same_authority =
                latest.is_some_and(|latest| latest.observation > observation && latest.fingerprint == fingerprint);
            let current_kind =
                if key.1 == HttpLane::Discovery { RepoScanKind::Discovery } else { RepoScanKind::Registered };
            if !owns_flight
                || overtaken_with_change
                || !endpoint_current
                || !cache.valid_since(epoch, effective_epoch, snapshot.project())
            {
                if overtaken_with_change && let HttpSnapshot::Git(cat) = &snapshot {
                    for (rk, entry) in cache.repo_scans.iter_mut() {
                        if rk.kind == current_kind
                            && entry
                                .value
                                .as_ref()
                                .is_some_and(|v| v.observation == cat.observation && v.project == cat.project)
                        {
                            entry.expired = true;
                        }
                    }
                }
                if owns_flight && let Some(entry) = cache.http_entries.get_mut(&key) {
                    entry.loading = None;
                    entry.pending_refreshed_on_miss = false;
                    if entry.value.is_none() {
                        cache.http_entries.remove(&key);
                    }
                }
                (None, false, false)
            } else {
                let previous = cache.http_entries.get(&key).and_then(|e| e.value.as_ref());
                let changed = previous.is_some_and(|prev| !prev.same_snapshot(&snapshot));
                let revision = latest.map_or(0, |latest| latest.revision);
                let authority_changed = latest.is_some_and(|latest| latest.fingerprint != fingerprint);
                if key.1 == HttpLane::Discovery {
                    cache.invalidate_sse_for_http_change(w.id, endpoint.as_ref(), &snapshot);
                }
                let other_lane = if key.1 == HttpLane::Discovery { HttpLane::Registered } else { HttpLane::Discovery };
                let mut other_lane_differed = false;
                if let Some(entry) = cache.http_entries.get_mut(&(w.id, other_lane))
                    && entry.value.as_ref().is_some_and(|previous| !previous.same_authority(&snapshot))
                {
                    // Retain the last display data, but do not authorize a
                    // registration the newer native list no longer contains.
                    entry.expired = true;
                    other_lane_differed = true;
                }
                if (authority_changed || other_lane_differed)
                    && let HttpSnapshot::Git(cat) = &snapshot
                {
                    for (rk, entry) in cache.repo_scans.iter_mut() {
                        if rk.kind != current_kind
                            && entry.value.as_ref().is_some_and(|v| {
                                v.project == cat.project && v.main.root == cat.main && v.observation <= cat.observation
                            })
                        {
                            entry.expired = true;
                        }
                    }
                }
                // A non-Git answer overtaken by a project event may predate the `git init` behind it.
                let overtaken = snapshot.project().is_none() && cache.changed.values().any(|&at| at > effective_epoch);
                cache.next_generation = cache.next_generation.wrapping_add(1).max(1);
                let generation = cache.next_generation;
                let revision = if authority_changed { generation } else { revision };
                if !older_same_authority {
                    cache.http_authority.entry(w.id).or_default().latest =
                        Some(AuthorityObservation { observation, fingerprint, revision });
                }
                let mut refreshed_on_miss = false;
                if let Some(entry) = cache.http_entries.get_mut(&key) {
                    refreshed_on_miss = entry.pending_refreshed_on_miss;
                    entry.pending_refreshed_on_miss = false;
                    entry.generation = generation;
                    entry.at = at;
                    entry.ttl = ttl;
                    entry.expired = overtaken;
                    entry.retry_at = None;
                    entry.require_validation = false;
                    entry.refreshed_on_miss = refreshed_on_miss;
                    let ceiling_stable = std::env::var_os("GIT_CEILING_DIRECTORIES") == scan_ceiling;
                    entry.ceiling = ceiling_stable.then_some(scan_ceiling.clone());
                    entry.root_proof =
                        ceiling_stable.then_some(root_proof).flatten().filter(|p| p.env_matches(&scan_ceiling));
                    entry.value = Some(snapshot.clone());
                    entry.endpoint = endpoint.clone();
                    entry.loading = None;
                }
                if let HttpSnapshot::Git(cat) = &snapshot {
                    cache.record_last_known(w.id, endpoint.clone(), Arc::clone(cat));
                } else {
                    cache.last_known.remove(&w.id);
                }
                cache.evict_http_if_full(key);
                (
                    Some(Ok((snapshot, endpoint, generation, refreshed_on_miss, effective_epoch, git_probed))),
                    changed && key.1 == HttpLane::Discovery,
                    authority_changed,
                )
            }
        }
        Err((err, recorded, endpoint, observed_epoch, scan_duration)) => {
            let effective_epoch = observed_epoch.max(epoch);
            let endpoint_current = endpoint.as_ref().is_none_or(|ep| app.native.current(ep));
            let valid = endpoint_current && cache.valid_since(epoch, effective_epoch, None);
            // No backoff for a failure that raced with its own project's invalidation.
            let raced = cache
                .http_entries
                .get(&key)
                .and_then(|e| e.value.as_ref()?.project())
                .is_some_and(|project| !cache.valid(effective_epoch, Some(project)));
            let keep_cold_backoff = key.1 == HttpLane::Discovery
                && cache.http_entries.get(&(w.id, HttpLane::Registered)).is_some_and(|r| r.value.is_some());
            if owns_flight && let Some(entry) = cache.http_entries.get_mut(&key) {
                entry.loading = None;
                entry.pending_refreshed_on_miss = false;
                if valid && !raced {
                    entry.retry_at = Some(Instant::now() + adaptive_retry_backoff(scan_duration));
                }
                if entry.value.is_none() {
                    if keep_cold_backoff && entry.retry_at.is_some() {
                        entry.endpoint = endpoint.clone();
                    } else {
                        cache.http_entries.remove(&key);
                    }
                }
            }
            if !valid {
                (None, false, false)
            } else {
                (Some(Err((from_error(err, recorded), endpoint, effective_epoch))), false, false)
            }
        }
    };
    drop(cache);
    if emit_changed {
        app.emit(json!({"type":"workspace.worktreesChanged","workspaceId":w.id}));
    }
    drop(workspaces);
    if notify_authority {
        app.linked_authority_changed.notify_waiters();
    }
    result
}

fn spawn_background_discovery_refresh(app: &Shared, w: &Workspace, epoch: u64, cache: &mut super::InventoryCache) {
    let key = (w.id, HttpLane::Discovery);
    let (done, receive) = tokio::sync::oneshot::channel();
    let read = async move { receive.await.ok().flatten() }.boxed().shared();
    let flight_id = Uuid::new_v4();
    let scan_ceiling = std::env::var_os("GIT_CEILING_DIRECTORIES");
    let cached_proof = cache
        .reusable_root_proof(key, &scan_ceiling)
        .or_else(|| reusable_root_proof_for_repo(cache, &w.path, &scan_ceiling));
    cache.evict_http_if_full(key);
    let e = cache.http_entries.entry(key).or_insert_with(|| HttpEntry::empty(Instant::now()));
    e.pending_refreshed_on_miss = false;
    e.loading = Some(HttpFlight { id: flight_id, epoch, read });
    let (shared, w_owned) = (app.clone(), w.clone());
    #[cfg(test)]
    let capture = crate::diagnostics::test_capture_current();
    let task = crate::diagnostics::suppress(async move {
        let mut guard = HttpFlightGuard { app: &shared, key, flight_id, committed: false };
        let ctx = ScanContext::from_app(&shared, w_owned.id)
            .with_http_start_epoch(epoch)
            .with_refresh_flight(RefreshFlight { key, id: flight_id, start_epoch: epoch });
        let outcome = run_http_scan(&ctx, &w_owned, None, key.1, None, cached_proof, false).await;
        guard.committed = true;
        let res = finish_http_scan(&shared, &w_owned, key, flight_id, epoch, scan_ceiling, outcome);
        let retry = res.is_none();
        let _ = done.send(res);
        if retry {
            // An invalidation or endpoint rotation overtook the passive refresh: follow up
            // immediately without waiting for another display request.
            let _ = Box::pin(http_read_core(&shared, &w_owned, ReadMode::Validated, None, None, usize::MAX)).await;
        }
    });
    #[cfg(test)]
    let task = crate::diagnostics::with_test_capture(capture, task);
    tokio::spawn(task);
}

pub(in crate::worktrees) async fn http_list(
    app: &Shared,
    w: &Workspace,
    mode: ReadMode,
) -> Result<HttpSnapshot, Error> {
    if mode == ReadMode::Cached {
        let key = (w.id, HttpLane::Discovery);
        let cached = {
            let workspaces = app.inner.lock().unwrap();
            if !workspaces.workspaces.iter().any(|item| item.id == w.id) {
                return Err(error(Status::NOT_FOUND, "Workspace not found"));
            }
            let mut cache = app.linked_events.lock().unwrap();
            if let Some(entry) = cache.http_entries.get_mut(&key)
                && entry.endpoint.as_ref().is_some_and(|ep| !app.native.current(ep))
            {
                entry.reset_retired();
                if entry.loading.is_none() {
                    cache.http_entries.remove(&key);
                }
            }
            let epoch = cache.stamp();
            let now = Instant::now();
            if let Some(entry) = cache.http_entries.get(&key)
                && let Some(val) = &entry.value
                && !entry.require_validation
            {
                let fresh = !entry.expired && entry.at.elapsed() < entry.ttl;
                let display = val.clone();
                if !fresh && entry.loading.is_none() && entry.retry_at.is_none_or(|t| t <= now) {
                    spawn_background_discovery_refresh(app, w, epoch, &mut cache);
                }
                Some(display)
            } else if cache.http_entries.get(&key).is_none_or(|e| !e.require_validation)
                && let Some(reg) = cache.http_entries.get(&(w.id, HttpLane::Registered))
                && let Some(val) = &reg.value
                && !reg.require_validation
                && !reg.expired
                && reg.at.elapsed() < reg.ttl
                && reg.endpoint.as_ref().is_none_or(|ep| app.native.current(ep))
            {
                let display = val.clone();
                let can_spawn = cache
                    .http_entries
                    .get(&key)
                    .is_none_or(|e| e.loading.is_none() && e.retry_at.is_none_or(|t| t <= now));
                if can_spawn {
                    spawn_background_discovery_refresh(app, w, epoch, &mut cache);
                }
                Some(display)
            } else {
                None
            }
        };
        if let Some(display) = cached {
            return Ok(display);
        }
    }
    Box::pin(http_read_core(app, w, mode, None, None, RESTART_LIMIT)).await.map(|hit| hit.snapshot)
}

pub(crate) fn warm_http_snapshot(app: &App, w: &Workspace) -> Option<HttpSnapshot> {
    let ceiling = std::env::var_os("GIT_CEILING_DIRECTORIES");
    let cache = app.linked_events.lock().unwrap();
    for lane in [HttpLane::Discovery, HttpLane::Registered] {
        if let Some(entry) = cache.http_entries.get(&(w.id, lane))
            && let Some(val) = &entry.value
            && !entry.expired
            && !entry.require_validation
            && entry.at.elapsed() < entry.ttl
            && entry.ceiling.as_ref() == Some(&ceiling)
            && entry.endpoint.as_ref().is_none_or(|ep| app.native.current(ep))
        {
            return Some(val.clone());
        }
    }
    None
}

pub(crate) async fn http_read(app: &App, w: &Workspace, mode: ReadMode) -> Result<CachedHttp, Error> {
    http_read_pinned(app, w, mode, None, None).await
}

impl HttpSnapshot {
    /// The caller handles all misses, including a missing root, with one validated read.
    pub(in crate::worktrees) async fn registration_probe(app: &App, w: &Workspace) -> Option<Self> {
        let read = http_read_core(app, w, ReadMode::Registered, None, None, RESTART_LIMIT);
        crate::diagnostics::suppress(Box::pin(read)).await.ok().map(|hit| hit.snapshot)
    }
}

pub(crate) async fn http_read_with_local(
    app: &App,
    w: &Workspace,
    mode: ReadMode,
    prechecked_local: Option<Arc<Physical>>,
) -> Result<CachedHttp, Error> {
    http_read_pinned(app, w, mode, None, prechecked_local).await
}

pub(in crate::worktrees) async fn media_http_read(
    app: &App,
    w: &Workspace,
    endpoint: &Arc<crate::opencode_wire::Endpoint>,
    mode: ReadMode,
) -> Result<CachedHttp, Error> {
    http_read_pinned(app, w, mode, Some(endpoint), None).await
}

async fn http_read_pinned(
    app: &App,
    w: &Workspace,
    mode: ReadMode,
    endpoint: Option<&Arc<crate::opencode_wire::Endpoint>>,
    prechecked_local: Option<Arc<Physical>>,
) -> Result<CachedHttp, Error> {
    let result = Box::pin(http_read_core(app, w, mode, endpoint, prechecked_local.as_ref(), RESTART_LIMIT)).await;
    if mode == ReadMode::Registered
        && result.as_ref().is_err_and(|(_, body)| body["reason"] == ROOT_REGISTRATION_MISSING)
    {
        return Box::pin(http_read_core(app, w, ReadMode::Fresh, endpoint, prechecked_local.as_ref(), RESTART_LIMIT))
            .await;
    }
    result
}

async fn http_read_core(
    app: &App,
    w: &Workspace,
    mode: ReadMode,
    pinned_endpoint: Option<&Arc<crate::opencode_wire::Endpoint>>,
    prechecked_local: Option<&Arc<Physical>>,
    max_restarts: usize,
) -> Result<CachedHttp, Error> {
    let key = (w.id, if mode == ReadMode::Registered { HttpLane::Registered } else { HttpLane::Discovery });
    let registered_only = key.1 == HttpLane::Registered;
    let mut restarts = 0usize;
    let mut wait_turns = 0usize;
    let max_wait_turns = max_restarts.saturating_mul(2).saturating_add(2);
    loop {
        enum Step {
            VerifyRoot(CachedHttp, HttpKey, bool),
            WaitPrevious(HttpRead),
            Join(u64, HttpRead),
            RunInline {
                flight_id: Uuid,
                epoch: u64,
                done: tokio::sync::oneshot::Sender<HttpFlightResult>,
                scan_ceiling: Option<std::ffi::OsString>,
                cached_proof: Option<CachedRootProof>,
            },
        }
        let step = {
            let workspaces = app.inner.lock().unwrap();
            if !workspaces.workspaces.iter().any(|item| item.id == w.id) {
                return Err(error(Status::NOT_FOUND, "Workspace not found"));
            }
            let mut cache = app.linked_events.lock().unwrap();
            if let Some(ep) = pinned_endpoint
                && !app.native.current(ep)
            {
                return Err(crate::opencode_wire::upstream_error());
            }
            // Drop stale snapshot tied to a retired native endpoint.
            if let Some(entry) = cache.http_entries.get_mut(&key)
                && entry.endpoint.as_ref().is_some_and(|ep| !app.native.current(ep))
            {
                entry.reset_retired();
                if entry.loading.is_none() {
                    cache.http_entries.remove(&key);
                }
            }
            let epoch = cache.stamp();
            let now = Instant::now();
            let mut verified_hit = None;
            if let Some(entry) = cache.http_entries.get(&key)
                && let Some(val) = &entry.value
                && pinned_endpoint.is_none_or(|ep| entry.endpoint.as_ref().is_none_or(|cur| Arc::ptr_eq(cur, ep)))
            {
                let fresh = !entry.expired && !entry.require_validation && entry.at.elapsed() < entry.ttl;
                let return_fresh = match mode {
                    ReadMode::Cached | ReadMode::Validated | ReadMode::Registered => fresh,
                    ReadMode::Fresh => false,
                    ReadMode::RefreshOnMiss(obs_gen) => {
                        fresh && (entry.generation != obs_gen || entry.refreshed_on_miss)
                    }
                };
                if return_fresh {
                    let hit = CachedHttp {
                        snapshot: val.clone(),
                        from_cache: true,
                        refreshed_on_miss: entry.refreshed_on_miss,
                        generation: entry.generation,
                        registered_only,
                        git_probed: None,
                    };
                    if mode == ReadMode::Cached || !matches!(hit.snapshot, HttpSnapshot::Git(_)) {
                        return Ok(hit);
                    }
                    let check_admin =
                        matches!(mode, ReadMode::RefreshOnMiss(g) if entry.generation == g && entry.refreshed_on_miss);
                    verified_hit = Some((hit, key, check_admin));
                } else if mode == ReadMode::Cached && !entry.require_validation {
                    return Ok(CachedHttp {
                        snapshot: val.clone(),
                        from_cache: true,
                        refreshed_on_miss: entry.refreshed_on_miss,
                        generation: entry.generation,
                        registered_only,
                        git_probed: None,
                    });
                }
            }
            if let Some((hit, verify_key, check_admin)) = verified_hit {
                Step::VerifyRoot(hit, verify_key, check_admin)
            } else if let Some(entry) = cache.http_entries.get_mut(&key)
                && let Some(flight) = entry.loading.as_ref()
            {
                if flight.epoch == epoch {
                    let read = flight.read.clone();
                    if matches!(mode, ReadMode::RefreshOnMiss(_)) {
                        entry.pending_refreshed_on_miss = true;
                    }
                    #[cfg(test)]
                    {
                        cache.test_joins += 1;
                    }
                    Step::Join(epoch, read)
                } else {
                    // Serialize behind the invalidated in-flight scan (TS `worktree-inventory.ts:61-93`).
                    let read = flight.read.clone();
                    #[cfg(test)]
                    {
                        cache.test_wait_previous += 1;
                    }
                    Step::WaitPrevious(read)
                }
            } else {
                cache.evict_http_if_full(key);
                let (done, receive) = tokio::sync::oneshot::channel();
                let read = async move { receive.await.ok().flatten() }.boxed().shared();
                let flight_id = Uuid::new_v4();
                let scan_ceiling = std::env::var_os("GIT_CEILING_DIRECTORIES");
                let cached_proof = prechecked_local
                    .is_none()
                    .then(|| {
                        cache
                            .reusable_root_proof(key, &scan_ceiling)
                            .or_else(|| reusable_root_proof_for_repo(&cache, &w.path, &scan_ceiling))
                    })
                    .flatten();
                let entry = cache.http_entries.entry(key).or_insert_with(|| HttpEntry::empty(now));
                entry.pending_refreshed_on_miss = matches!(mode, ReadMode::RefreshOnMiss(_));
                entry.loading = Some(HttpFlight { id: flight_id, epoch, read });
                Step::RunInline { flight_id, epoch, done, scan_ceiling, cached_proof }
            }
        };
        match step {
            Step::VerifyRoot(candidate, verify_key, check_admin) => {
                let (root_live, admin_changed) = if let HttpSnapshot::Git(cat) = &candidate.snapshot {
                    let (cat, opened) = (Arc::clone(cat), w.path.clone());
                    inventory_read(move || cat.cached_hit_valid(&opened, check_admin)).await.unwrap_or((false, false))
                } else {
                    (true, false)
                };
                // Re-acquire locks in canonical order (`app.inner` -> `app.linked_events`) after
                // the disk check so a concurrent forget, invalidation, newer publication or
                // endpoint retirement cannot be overtaken by a stale cached snapshot.
                let workspaces = app.inner.lock().unwrap();
                if !workspaces.workspaces.iter().any(|item| item.id == w.id) {
                    return Err(error(Status::NOT_FOUND, "Workspace not found"));
                }
                let mut cache = app.linked_events.lock().unwrap();
                if pinned_endpoint.is_some_and(|ep| !app.native.current(ep)) {
                    return Err(crate::opencode_wire::upstream_error());
                }
                let still_current = cache.http_entries.get(&verify_key).is_some_and(|entry| {
                    entry.generation == candidate.generation
                        && !entry.expired
                        && !entry.require_validation
                        && entry.at.elapsed() < entry.ttl
                        && entry.endpoint.as_ref().is_none_or(|ep| app.native.current(ep))
                });
                if root_live && !admin_changed && still_current {
                    return Ok(candidate);
                }
                if (!root_live || admin_changed)
                    && let Some(entry) = cache.http_entries.get_mut(&verify_key)
                    && entry.generation == candidate.generation
                {
                    entry.expired = true;
                    entry.require_validation |= !root_live;
                }
                drop(cache);
                drop(workspaces);
                restarts += 1;
                if restarts > max_restarts {
                    return Err(crate::opencode_wire::upstream_error());
                }
                continue;
            }
            Step::WaitPrevious(prev) => {
                wait_turns += 1;
                if wait_turns > max_wait_turns {
                    return Err(crate::opencode_wire::upstream_error());
                }
                let wait_started = Instant::now();
                if let Some(ep) = pinned_endpoint {
                    tokio::select! {
                        biased;
                        _ = app.native.wait_retired(ep) => return Err(crate::opencode_wire::upstream_error()),
                        _ = prev => {}
                    }
                } else {
                    let _ = prev.await;
                }
                let waited = wait_started.elapsed();
                if waited >= SLOW_SCAN_WARN {
                    crate::host::log_file::warn(
                        "worktrees",
                        &format!(
                            "worktree wait kind=wait_previous mode={mode:?} registered={registered_only} workspace={} wait_ms={}",
                            w.id,
                            waited.as_millis()
                        ),
                    );
                } else if crate::host::log_file::enabled(crate::host::log_file::Level::Debug) {
                    crate::host::log_file::debug(
                        "worktrees",
                        &format!(
                            "worktree wait kind=wait_previous mode={mode:?} registered={registered_only} workspace={} wait_ms={}",
                            w.id,
                            waited.as_millis()
                        ),
                    );
                }
                continue;
            }
            Step::Join(epoch, loading) => {
                let wait_started = Instant::now();
                let outcome = if let Some(ep) = pinned_endpoint {
                    tokio::select! {
                        biased;
                        _ = app.native.wait_retired(ep) => return Err(crate::opencode_wire::upstream_error()),
                        res = loading => res,
                    }
                } else {
                    loading.await
                };
                let waited = wait_started.elapsed();
                if waited >= SLOW_SCAN_WARN {
                    crate::host::log_file::warn(
                        "worktrees",
                        &format!(
                            "worktree wait kind=join mode={mode:?} registered={registered_only} workspace={} wait_ms={}",
                            w.id,
                            waited.as_millis()
                        ),
                    );
                } else if crate::host::log_file::enabled(crate::host::log_file::Level::Debug) {
                    crate::host::log_file::debug(
                        "worktrees",
                        &format!(
                            "worktree wait kind=join mode={mode:?} registered={registered_only} workspace={} wait_ms={}",
                            w.id,
                            waited.as_millis()
                        ),
                    );
                }
                let workspaces = app.inner.lock().unwrap();
                if !workspaces.workspaces.iter().any(|item| item.id == w.id) {
                    return Err(error(Status::NOT_FOUND, "Workspace not found"));
                }
                let cache = app.linked_events.lock().unwrap();
                if let Some(ep) = pinned_endpoint
                    && !app.native.current(ep)
                {
                    return Err(crate::opencode_wire::upstream_error());
                }
                match outcome {
                    Some(Ok((snapshot, ep, generation, refreshed_on_miss, published_epoch, git_probed)))
                        if ep.as_ref().is_none_or(|e| app.native.current(e))
                            && cache.valid_since(epoch, published_epoch, snapshot.project())
                            && cache
                                .http_entries
                                .get(&key)
                                .is_some_and(|entry| entry.generation == generation && !entry.expired) =>
                    {
                        return Ok(CachedHttp {
                            snapshot,
                            from_cache: false,
                            refreshed_on_miss,
                            generation,
                            registered_only,
                            git_probed,
                        });
                    }
                    Some(Err((err, ep, published_epoch)))
                        if ep.as_ref().is_none_or(|e| app.native.current(e))
                            && cache.valid_since(epoch, published_epoch, None) =>
                    {
                        return Err(to_error(err));
                    }
                    _ => {
                        drop(cache);
                        drop(workspaces);
                        restarts += 1;
                        if restarts > max_restarts {
                            return Err(crate::opencode_wire::upstream_error());
                        }
                        continue;
                    }
                }
            }
            Step::RunInline { flight_id, epoch, done, scan_ceiling, cached_proof } => {
                let mut guard = HttpFlightGuard { app, key, flight_id, committed: false };
                let mut ctx = ScanContext::from_app(app, w.id).with_http_start_epoch(epoch);
                if key.1 == HttpLane::Discovery {
                    ctx = ctx.with_refresh_flight(RefreshFlight { key, id: flight_id, start_epoch: epoch });
                }
                let w_owned = w.clone();
                let endpoint_owned = pinned_endpoint.cloned();
                let prechecked_owned = prechecked_local.cloned();
                let suppressed = crate::diagnostics::is_suppressed();
                #[cfg(test)]
                let capture = crate::diagnostics::test_capture_current();
                #[cfg(test)]
                let after_native_list = super::take_after_native_list();
                #[cfg(test)]
                let request_trace = crate::worktrees::fence_test_trace::REQUEST.try_with(Clone::clone).ok();
                let force_fresh = matches!(mode, ReadMode::Fresh | ReadMode::RefreshOnMiss(_));
                let scan = async move {
                    let fut = run_http_scan(
                        &ctx,
                        &w_owned,
                        endpoint_owned.as_ref(),
                        key.1,
                        prechecked_owned.as_ref(),
                        cached_proof,
                        force_fresh,
                    );
                    if suppressed { crate::diagnostics::suppress(fut).await } else { fut.await }
                };
                #[cfg(test)]
                let scan = async move {
                    let scan = crate::diagnostics::with_test_capture(capture, scan);
                    let scan = super::with_after_native_list(after_native_list, scan);
                    if let Some(trace) = request_trace {
                        crate::worktrees::fence_test_trace::REQUEST.scope(trace, scan).await
                    } else {
                        scan.await
                    }
                };
                // Run the scan on a spawned task so its async state does not sit beneath deep
                // Axum/Tower/Proxy call frames on the 1 MiB current-thread runtime stack.
                let mut task = AbortOnDrop(tokio::spawn(scan));
                let outcome = match (&mut task.0).await {
                    Ok(outcome) => outcome,
                    Err(_) => Err((
                        crate::opencode_wire::upstream_error(),
                        !crate::diagnostics::is_suppressed(),
                        pinned_endpoint.cloned(),
                        0,
                        std::time::Duration::ZERO,
                    )),
                };
                guard.committed = true;
                let res = finish_http_scan(app, w, key, flight_id, epoch, scan_ceiling, outcome);
                let _ = done.send(res.clone());
                match res {
                    Some(Ok((snapshot, _, generation, refreshed_on_miss, _, git_probed))) => {
                        return Ok(CachedHttp {
                            snapshot,
                            from_cache: false,
                            refreshed_on_miss,
                            generation,
                            registered_only,
                            git_probed,
                        });
                    }
                    Some(Err((err, _, _))) => {
                        return Err(to_error(err));
                    }
                    None => {
                        restarts += 1;
                        if restarts > max_restarts {
                            return Err(crate::opencode_wire::upstream_error());
                        }
                        continue;
                    }
                }
            }
        }
    }
}

/// Shared 10-second validated inventory for history search (`query`/`ranked`), sharing the HTTP
/// cache while staying pinned to the caller's `endpoint`.
pub(in crate::worktrees) async fn history_catalogue(
    app: &Shared,
    w: &Workspace,
    endpoint: &Arc<crate::opencode_wire::Endpoint>,
) -> Option<Arc<Catalogue>> {
    crate::diagnostics::suppress(Box::pin(http_read_core(
        app,
        w,
        ReadMode::Validated,
        Some(endpoint),
        None,
        RESTART_LIMIT,
    )))
    .await
    .ok()
    .and_then(|hit| hit.snapshot.catalogue())
}
