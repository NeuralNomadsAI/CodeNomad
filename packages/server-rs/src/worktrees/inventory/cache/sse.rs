use super::super::{
    Catalogue, CatalogueRead, PrecheckedScan, SCAN_TIMEOUT, ScanContext, catalogue_in_at_shared, inventory_read,
    timing::ScanPhases,
};
use super::{
    MAX_AGE, MAX_ENTRIES, SseEntry, SseFlight, SseRead, adaptive_event_fresh, adaptive_retry_backoff, adaptive_ttl,
    reusable_root_proof_for_repo,
};
use crate::{Shared, Workspace};
use futures_util::future::FutureExt;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use uuid::Uuid;

const RESTART_LIMIT: usize = 3;
const MAX_WAIT_TURNS: usize = RESTART_LIMIT * 2 + 2;

#[cfg(test)]
pub async fn event_catalogue(app: &Shared, w: &Workspace) -> Option<Arc<Catalogue>> {
    sse_catalogue(app, w, &app.native.endpoint()?, true).await
}

pub async fn event_catalogue_at(
    app: &Shared,
    w: &Workspace,
    endpoint: &Arc<crate::opencode_wire::Endpoint>,
) -> Option<Arc<Catalogue>> {
    sse_catalogue(app, w, endpoint, true).await
}

pub(in crate::worktrees) async fn receipt_catalogue(
    app: &Shared,
    w: &Workspace,
    endpoint: &Arc<crate::opencode_wire::Endpoint>,
) -> Option<Arc<Catalogue>> {
    sse_catalogue(app, w, endpoint, false).await
}

/// Starts at most one coalesced background SSE catalogue scan when the workspace has no fresh
/// SSE entry and is neither already scanning nor backed off after failure.
pub(in crate::worktrees) fn trigger_background_sse_refresh(
    app: &Shared,
    w: &Workspace,
    endpoint: &Arc<crate::opencode_wire::Endpoint>,
) {
    let workspaces = app.inner.lock().unwrap();
    if !workspaces.workspaces.iter().any(|item| item.id == w.id) {
        return;
    }
    let mut cache = app.linked_events.lock().unwrap();
    if !app.native.current(endpoint) {
        return;
    }
    if cache.sse_entries.get(&w.id).is_some_and(|e| !Arc::ptr_eq(&e.endpoint, endpoint)) {
        cache.sse_entries.remove(&w.id);
    }
    let now = Instant::now();
    if let Some(entry) = cache.sse_entries.get(&w.id)
        && Arc::ptr_eq(&entry.endpoint, endpoint)
    {
        let fresh = entry.value.is_some() && now.saturating_duration_since(entry.at) < adaptive_event_fresh(entry.ttl);
        if fresh || entry.loading.is_some() || entry.retry_at.is_some_and(|t| t > now) {
            return;
        }
    }
    let epoch = cache.stamp();
    let sse_gen = cache.sse_gen(w.id);
    drop(spawn_sse_flight(app, w, endpoint, epoch, sse_gen, now, true, &mut cache));
}

fn spawn_sse_flight(
    app: &Shared,
    w: &Workspace,
    endpoint: &Arc<crate::opencode_wire::Endpoint>,
    epoch: u64,
    sse_gen: u64,
    now: Instant,
    for_event: bool,
    cache: &mut super::InventoryCache,
) -> SseRead {
    if cache.sse_entries.len() >= MAX_ENTRIES {
        cache
            .sse_entries
            .retain(|_, e| e.loading.is_some() || e.at.elapsed() < e.ttl || e.retry_at.is_some_and(|t| t > now));
    }
    if cache.sse_entries.len() >= MAX_ENTRIES
        && !cache.sse_entries.contains_key(&w.id)
        && let Some(oldest) =
            cache.sse_entries.iter().filter(|(_, e)| e.loading.is_none()).min_by_key(|(_, e)| e.at).map(|(&k, _)| k)
    {
        cache.sse_entries.remove(&oldest);
    }
    let scan_ceiling = std::env::var_os("GIT_CEILING_DIRECTORIES");
    let reusable_proof = reusable_root_proof_for_repo(cache, &w.path, &scan_ceiling);
    let (done, receive) = tokio::sync::oneshot::channel();
    let loading = async move { receive.await.ok().flatten() }.boxed().shared();
    let flight = Uuid::new_v4();
    let entry = cache.sse_entries.entry(w.id).or_insert_with(|| SseEntry {
        at: now,
        ttl: MAX_AGE,
        retry_at: None,
        value: None,
        endpoint: endpoint.clone(),
        root_proof: None,
        loading: None,
    });
    entry.retry_at = None;
    entry.loading = Some(SseFlight { id: flight, epoch, sse_gen, endpoint: endpoint.clone(), read: loading.clone() });
    let (app, w, endpoint) = (app.clone(), w.clone(), endpoint.clone());
    #[cfg(test)]
    let capture = crate::diagnostics::test_capture_current();
    let task = async move {
        let started = Instant::now();
        let run_attempt = |source: &'static str, budget: Duration| {
            let (app, w, endpoint, reusable_proof) = (&app, &w, &endpoint, reusable_proof.clone());
            async move {
                let ctx = ScanContext::from_app(app, w.id);
                let mut phases = ScanPhases::new(source, CatalogueRead::Listed.label(), w.id);
                let prechecked = if let Some(proof) = reusable_proof {
                    let proof_check = proof.clone();
                    let opened = w.path.clone();
                    let live = inventory_read(move || proof_check.verify_live_sync(&opened)).await.unwrap_or(false);
                    live.then(|| PrecheckedScan::from_proof(&proof))
                } else {
                    None
                };
                let res = crate::git_exec::with_timing(
                    phases.git.clone(),
                    crate::diagnostics::suppress(catalogue_in_at_shared(
                        &ctx,
                        w,
                        CatalogueRead::Listed,
                        false,
                        endpoint,
                        budget,
                        prechecked,
                        None,
                        false,
                        for_event,
                        &mut phases,
                    )),
                )
                .await;
                phases.finish(if res.is_ok() {
                    "ok"
                } else if phases.timed_out {
                    "timeout"
                } else {
                    "err"
                });
                match res {
                    Ok((cat, root_proof, at, scan_duration, _)) => Ok((cat, root_proof, at, scan_duration)),
                    Err((_, _, _, elapsed)) => Err(elapsed),
                }
            }
        };
        let mut result = run_attempt("sse", SCAN_TIMEOUT).await;
        if result.is_err() && started.elapsed() < SCAN_TIMEOUT / 2 {
            let retry_ok = {
                let cache = app.linked_events.lock().unwrap();
                cache.valid(epoch, None)
                    && cache.sse_gen(w.id) == sse_gen
                    && app.native.current(&endpoint)
                    && cache.sse_entries.get(&w.id).and_then(|e| e.loading.as_ref()).is_some_and(|f| f.id == flight)
            };
            if retry_ok {
                let remaining = SCAN_TIMEOUT.saturating_sub(started.elapsed());
                if !remaining.is_zero() {
                    result = run_attempt("sse-retry", remaining).await;
                }
            }
        }
        crate::bench::trace_elapsed("registered-catalogue", started);
        let mut cache = app.linked_events.lock().unwrap();
        let owns_flight = cache.sse_entries.get(&w.id).and_then(|e| e.loading.as_ref()).is_some_and(|f| f.id == flight);
        let project = result.as_ref().ok().map(|(c, _, _, _)| c.project.as_str());
        if !cache.valid(epoch, project)
            || cache.sse_gen(w.id) != sse_gen
            || !app.native.current(&endpoint)
            || !owns_flight
        {
            if owns_flight && let Some(entry) = cache.sse_entries.get_mut(&w.id) {
                entry.loading = None;
                if entry.value.is_none() {
                    cache.sse_entries.remove(&w.id);
                }
            }
            return;
        }
        let published = match result {
            Ok((res, root_proof, at, scan_duration)) => {
                cache.record_last_known(w.id, Some(endpoint.clone()), Arc::clone(&res));
                if cache.sse_entries.len() > MAX_ENTRIES {
                    cache.sse_entries.remove(&w.id);
                } else {
                    let ceiling_stable = std::env::var_os("GIT_CEILING_DIRECTORIES") == scan_ceiling;
                    cache.sse_entries.insert(
                        w.id,
                        SseEntry {
                            at,
                            ttl: adaptive_ttl(scan_duration),
                            retry_at: None,
                            value: Some(Arc::clone(&res)),
                            endpoint,
                            root_proof: ceiling_stable
                                .then_some(root_proof)
                                .flatten()
                                .filter(|p| p.env_matches(&scan_ceiling)),
                            loading: None,
                        },
                    );
                }
                Some(res)
            }
            Err(elapsed) => {
                // No backoff for a failure that raced with its own project's invalidation.
                let raced = cache.last_known.get(&w.id).is_some_and(|(_, c)| !cache.valid(epoch, Some(&c.project)));
                if let Some(entry) = cache.sse_entries.get_mut(&w.id) {
                    let failed_at = Instant::now();
                    entry.loading = None;
                    entry.retry_at = (!raced).then(|| failed_at + adaptive_retry_backoff(elapsed));
                    if entry.value.is_none() || failed_at.saturating_duration_since(entry.at) >= entry.ttl {
                        entry.value = None;
                        entry.at = failed_at;
                        entry.ttl = MAX_AGE;
                        entry.root_proof = None;
                    }
                }
                None
            }
        };
        let _ = done.send(Some(published));
    };
    #[cfg(test)]
    let task = crate::diagnostics::with_test_capture(capture, task);
    tokio::spawn(task);
    loading
}

async fn sse_catalogue(
    app: &Shared,
    w: &Workspace,
    endpoint: &Arc<crate::opencode_wire::Endpoint>,
    for_event: bool,
) -> Option<Arc<Catalogue>> {
    let mut restarts = 0usize;
    let mut wait_turns = 0usize;
    loop {
        enum Step {
            Hit(Option<Arc<Catalogue>>),
            WaitPrevious(SseRead),
            Join(u64, u64, SseRead),
        }
        let step = {
            let workspaces = app.inner.lock().unwrap();
            if !workspaces.workspaces.iter().any(|item| item.id == w.id) {
                return None;
            }
            let mut cache = app.linked_events.lock().unwrap();
            if !app.native.current(endpoint) {
                return None;
            }
            let epoch = cache.stamp();
            let sse_gen = cache.sse_gen(w.id);
            if cache.sse_entries.get(&w.id).is_some_and(|e| !Arc::ptr_eq(&e.endpoint, endpoint)) {
                cache.sse_entries.remove(&w.id);
            }
            let now = Instant::now();
            let mut background = None;
            let mut backed_off = false;
            if let Some(entry) = cache.sse_entries.get(&w.id)
                && Arc::ptr_eq(&entry.endpoint, endpoint)
            {
                let age = now.saturating_duration_since(entry.at);
                let retry_pending = entry.retry_at.is_some_and(|t| t > now);
                if entry.value.is_some() && age < if for_event { adaptive_event_fresh(entry.ttl) } else { entry.ttl } {
                    return entry.value.clone();
                }
                if for_event && entry.value.is_some() && age < entry.ttl {
                    if retry_pending {
                        return entry.value.clone();
                    }
                    background = entry.value.clone();
                } else if retry_pending && entry.loading.is_none() {
                    backed_off = true;
                }
            }
            if backed_off {
                return None;
            }
            if let Some(flight) = cache.sse_entries.get(&w.id).and_then(|e| e.loading.as_ref())
                && Arc::ptr_eq(&flight.endpoint, endpoint)
            {
                if flight.epoch == epoch && flight.sse_gen == sse_gen {
                    if background.is_some() {
                        Step::Hit(background)
                    } else {
                        Step::Join(epoch, sse_gen, flight.read.clone())
                    }
                } else if background.is_some() {
                    Step::Hit(background)
                } else {
                    Step::WaitPrevious(flight.read.clone())
                }
            } else {
                let loading = spawn_sse_flight(app, w, endpoint, epoch, sse_gen, now, for_event, &mut cache);
                if background.is_some() { Step::Hit(background) } else { Step::Join(epoch, sse_gen, loading) }
            }
        };
        match step {
            Step::Hit(val) => return val,
            Step::WaitPrevious(prev) => {
                wait_turns += 1;
                if wait_turns > MAX_WAIT_TURNS {
                    return None;
                }
                tokio::select! {
                    biased;
                    _ = app.native.wait_retired(endpoint) => return None,
                    _ = prev => {}
                }
                continue;
            }
            Step::Join(epoch, sse_gen, loading) => {
                let outcome = tokio::select! {
                    biased;
                    _ = app.native.wait_retired(endpoint) => return None,
                    res = loading => res,
                };
                let workspaces = app.inner.lock().unwrap();
                if !workspaces.workspaces.iter().any(|item| item.id == w.id) {
                    return None;
                }
                let cache = app.linked_events.lock().unwrap();
                if !app.native.current(endpoint) {
                    return None;
                }
                match outcome {
                    Some(Some(cat)) if cache.sse_gen(w.id) == sse_gen && cache.valid(epoch, Some(&cat.project)) => {
                        return Some(cat);
                    }
                    Some(None) if cache.sse_gen(w.id) == sse_gen && cache.valid(epoch, None) => {
                        return None;
                    }
                    _ => {
                        drop(cache);
                        drop(workspaces);
                        restarts += 1;
                        if restarts > RESTART_LIMIT {
                            return None;
                        }
                        continue;
                    }
                }
            }
        }
    }
}
