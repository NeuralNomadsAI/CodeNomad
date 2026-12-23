//! Last-known catalogue lookup and coalesced background HTTP discovery refreshes.
use super::super::{Catalogue, ScanContext};
use super::http::finish_http_scan_parts;
use super::http_scan::run_http_scan;
use super::{HttpEntry, HttpFlight, HttpKey, HttpLane, HttpSnapshot, MAX_AGE, RefreshFlight};
use crate::{App, Workspace};
use futures_util::future::FutureExt;
use std::{sync::Arc, time::Instant};
use uuid::Uuid;

/// Drop guard that clears an in-flight HTTP scan if its caller is cancelled before completion.
pub(super) struct HttpFlightGuard {
    pub(super) linked_events: super::EventCache,
    pub(super) key: HttpKey,
    pub(super) flight_id: Uuid,
    pub(super) committed: bool,
}

impl Drop for HttpFlightGuard {
    fn drop(&mut self) {
        if self.committed {
            return;
        }
        let mut cache = self.linked_events.lock().unwrap();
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

pub(in crate::worktrees) enum LastKnownLookup {
    Git { catalogue: Arc<Catalogue>, needs_refresh: bool },
    MissingGit,
    None,
}

/// Returns the last known Git catalogue from any lane (`Discovery`, `Registered`, or `SSE`),
/// even if expired or invalidated, so read routes can verify it via filesystem reads alone
/// and refresh in the background without waiting for Git.
pub(in crate::worktrees) fn last_known_catalogue(
    app: &App,
    w: &Workspace,
    pinned_endpoint: Option<&Arc<crate::opencode_wire::Endpoint>>,
) -> LastKnownLookup {
    let workspaces = app.inner.lock().unwrap();
    if !workspaces.workspaces.iter().any(|item| item.id == w.id) {
        return LastKnownLookup::None;
    }
    if pinned_endpoint.is_some_and(|ep| !app.native.current(ep)) {
        return LastKnownLookup::None;
    }
    let cache = app.linked_events.lock().unwrap();
    let discovery = cache.http_entries.get(&(w.id, HttpLane::Discovery));
    if let Some(entry) = discovery
        && matches!(entry.value, Some(HttpSnapshot::MissingGit))
        && !entry.expired
        && !entry.require_validation
        && entry.at.elapsed() < MAX_AGE
        && entry.endpoint.as_ref().is_none_or(|ep| app.native.current(ep))
    {
        return LastKnownLookup::MissingGit;
    }
    let Some((ep, cat)) = cache.last_known.get(&w.id) else {
        return LastKnownLookup::None;
    };
    let endpoint_ok = match (ep, pinned_endpoint) {
        (Some(cached), Some(pinned)) => Arc::ptr_eq(cached, pinned),
        (Some(cached), None) => app.native.current(cached),
        (None, _) => true,
    };
    if !endpoint_ok {
        return LastKnownLookup::None;
    }
    let discovery_fresh = discovery.is_some_and(|entry| {
        entry.value.is_some()
            && !entry.expired
            && !entry.require_validation
            && entry.at.elapsed() < MAX_AGE
            && entry.endpoint.as_ref().is_none_or(|e| app.native.current(e))
    });
    LastKnownLookup::Git { catalogue: Arc::clone(cat), needs_refresh: !discovery_fresh }
}

/// Starts at most one coalesced background `HttpLane::Discovery` refresh when the cache is
/// absent, expired, or invalidated (respecting failure retry backoff).
pub(in crate::worktrees) fn trigger_background_http_refresh(app: &App, w: &Workspace) {
    let key = (w.id, HttpLane::Discovery);
    let workspaces = app.inner.lock().unwrap();
    if !workspaces.workspaces.iter().any(|item| item.id == w.id) {
        return;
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
    let now = Instant::now();
    if let Some(entry) = cache.http_entries.get(&key) {
        let fresh =
            entry.value.is_some() && !entry.expired && !entry.require_validation && entry.at.elapsed() < MAX_AGE;
        if fresh || entry.loading.is_some() || entry.retry_at.is_some_and(|t| t > now) {
            return;
        }
    }
    let epoch = cache.stamp();
    let (done, receive) = tokio::sync::oneshot::channel();
    let read = async move { receive.await.ok().flatten() }.boxed().shared();
    let flight_id = Uuid::new_v4();
    let scan_ceiling = std::env::var_os("GIT_CEILING_DIRECTORIES");
    let cached_proof = cache.reusable_root_proof(key, &scan_ceiling);
    let entry = cache.http_entries.entry(key).or_insert_with(|| HttpEntry::empty(now));
    entry.pending_refreshed_on_miss = false;
    entry.loading = Some(HttpFlight { id: flight_id, epoch, read });
    drop(cache);
    drop(workspaces);
    let handle = app.detached();
    let w_owned = w.clone();
    let ctx =
        ScanContext::from_app(app, w.id).with_refresh_flight(RefreshFlight { key, id: flight_id, start_epoch: epoch });
    #[cfg(test)]
    let capture = crate::diagnostics::test_capture_current();
    let task = crate::diagnostics::suppress(async move {
        let mut guard =
            HttpFlightGuard { linked_events: Arc::clone(&handle.linked_events), key, flight_id, committed: false };
        let outcome = run_http_scan(&ctx, &w_owned, None, key.1, None, cached_proof).await;
        guard.committed = true;
        let res = finish_http_scan_parts(&handle, &w_owned, key, flight_id, epoch, scan_ceiling, outcome);
        let _ = done.send(res);
    });
    #[cfg(test)]
    let task = crate::diagnostics::with_test_capture(capture, task);
    tokio::spawn(task);
}
