use super::super::{Catalogue, CatalogueRead, SCAN_TIMEOUT, ScanContext, catalogue_in_at_timed, timing::ScanPhases};
use super::{MAX_AGE, MAX_ENTRIES, SseEntry, SseFlight, SseRead};
use crate::{Shared, Workspace};
use futures_util::future::FutureExt;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use uuid::Uuid;

const EVENT_FRESH: Duration = Duration::from_secs(4);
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
                if entry.value.is_some() && age < if for_event { EVENT_FRESH } else { MAX_AGE } {
                    return entry.value.clone();
                }
                if for_event && entry.value.is_some() && age < MAX_AGE {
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
                if cache.sse_entries.len() >= MAX_ENTRIES {
                    cache.sse_entries.retain(|_, e| {
                        e.loading.is_some() || e.at.elapsed() < MAX_AGE || e.retry_at.is_some_and(|t| t > now)
                    });
                }
                if cache.sse_entries.len() >= MAX_ENTRIES
                    && !cache.sse_entries.contains_key(&w.id)
                    && let Some(oldest) = cache
                        .sse_entries
                        .iter()
                        .filter(|(_, e)| e.loading.is_none())
                        .min_by_key(|(_, e)| e.at)
                        .map(|(&k, _)| k)
                {
                    cache.sse_entries.remove(&oldest);
                }
                let (done, receive) = tokio::sync::oneshot::channel();
                let loading = async move { receive.await.ok().flatten() }.boxed().shared();
                let flight = Uuid::new_v4();
                let entry = cache.sse_entries.entry(w.id).or_insert_with(|| SseEntry {
                    at: now,
                    retry_at: None,
                    value: None,
                    endpoint: endpoint.clone(),
                    loading: None,
                });
                entry.retry_at = None;
                entry.loading =
                    Some(SseFlight { id: flight, epoch, sse_gen, endpoint: endpoint.clone(), read: loading.clone() });
                let (app, w, endpoint) = (app.clone(), w.clone(), endpoint.clone());
                #[cfg(test)]
                let capture = crate::diagnostics::test_capture_current();
                let task = async move {
                    let started = Instant::now();
                    let run_attempt = |source: &'static str, budget: Duration| {
                        let (app, w, endpoint) = (&app, &w, &endpoint);
                        async move {
                            let ctx = ScanContext::from_app(app, w.id);
                            let mut phases = ScanPhases::new(source, CatalogueRead::Listed.label(), w.id);
                            let res = crate::git_exec::with_timing(
                                phases.git.clone(),
                                crate::diagnostics::suppress(catalogue_in_at_timed(
                                    &ctx,
                                    w,
                                    CatalogueRead::Listed,
                                    false,
                                    Some(endpoint),
                                    budget,
                                    None,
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
                            res.ok().map(Arc::new)
                        }
                    };
                    let mut result = run_attempt("sse", SCAN_TIMEOUT).await;
                    if result.is_none() && started.elapsed() < SCAN_TIMEOUT / 2 {
                        let retry_ok = {
                            let cache = app.linked_events.lock().unwrap();
                            cache.valid(epoch, None)
                                && cache.sse_gen(w.id) == sse_gen
                                && app.native.current(&endpoint)
                                && cache
                                    .sse_entries
                                    .get(&w.id)
                                    .and_then(|e| e.loading.as_ref())
                                    .is_some_and(|f| f.id == flight)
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
                    let owns_flight =
                        cache.sse_entries.get(&w.id).and_then(|e| e.loading.as_ref()).is_some_and(|f| f.id == flight);
                    if !cache.valid(epoch, result.as_ref().map(|c| c.project.as_str()))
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
                    if let Some(res) = result.clone() {
                        cache.record_last_known(w.id, Some(endpoint.clone()), Arc::clone(&res));
                        if cache.sse_entries.len() > MAX_ENTRIES {
                            cache.sse_entries.remove(&w.id);
                        } else {
                            cache.sse_entries.insert(
                                w.id,
                                SseEntry {
                                    at: Instant::now(),
                                    retry_at: None,
                                    value: Some(res),
                                    endpoint,
                                    loading: None,
                                },
                            );
                        }
                    } else if let Some(entry) = cache.sse_entries.get_mut(&w.id) {
                        let failed_at = Instant::now();
                        entry.loading = None;
                        entry.retry_at = Some(failed_at + MAX_AGE);
                        if entry.value.is_none() || failed_at.saturating_duration_since(entry.at) >= MAX_AGE {
                            entry.value = None;
                            entry.at = failed_at;
                        }
                    }
                    let _ = done.send(Some(result));
                };
                #[cfg(test)]
                let task = crate::diagnostics::with_test_capture(capture, task);
                tokio::spawn(task);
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
