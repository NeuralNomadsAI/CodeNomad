use super::super::{Catalogue, CatalogueRead, SCAN_TIMEOUT, catalogue_in_at};
use super::{MAX_AGE, MAX_ENTRIES, SseEntry, SseFlight, SseRead};
use crate::{Shared, Workspace};
use futures_util::future::FutureExt;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use uuid::Uuid;

const EVENT_FRESH: Duration = Duration::from_secs(4);

#[cfg(test)]
pub async fn event_catalogue(app: &Shared, w: &Workspace) -> Option<Arc<Catalogue>> {
    sse_catalogue(app, w, &app.native.endpoint()?, true).await
}

pub async fn event_catalogue_at(
    app: &Shared,
    w: &Workspace,
    endpoint: &Arc<crate::opencode::Endpoint>,
) -> Option<Arc<Catalogue>> {
    sse_catalogue(app, w, endpoint, true).await
}

pub(in crate::worktrees) async fn receipt_catalogue(
    app: &Shared,
    w: &Workspace,
    endpoint: &Arc<crate::opencode::Endpoint>,
) -> Option<Arc<Catalogue>> {
    sse_catalogue(app, w, endpoint, false).await
}

async fn sse_catalogue(
    app: &Shared,
    w: &Workspace,
    endpoint: &Arc<crate::opencode::Endpoint>,
    for_event: bool,
) -> Option<Arc<Catalogue>> {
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
            let mut background = None;
            if let Some(entry) = cache.sse_entries.get_mut(&w.id)
                && Arc::ptr_eq(&entry.endpoint, endpoint)
            {
                let age = entry.at.elapsed();
                if age < if for_event { EVENT_FRESH } else { MAX_AGE }
                    && (entry.value.is_some() || entry.loading.is_none())
                {
                    return entry.value.clone();
                }
                if for_event && age < MAX_AGE {
                    background = entry.value.clone();
                }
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
                    cache.sse_entries.retain(|_, e| e.loading.is_some() || e.at.elapsed() < MAX_AGE);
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
                    at: Instant::now(),
                    value: None,
                    endpoint: endpoint.clone(),
                    loading: None,
                });
                entry.loading =
                    Some(SseFlight { id: flight, epoch, sse_gen, endpoint: endpoint.clone(), read: loading.clone() });
                let (app, w, endpoint) = (app.clone(), w.clone(), endpoint.clone());
                tokio::spawn(async move {
                    let started = Instant::now();
                    let result =
                        catalogue_in_at(&app, &w, CatalogueRead::Listed, false, Some(&endpoint), SCAN_TIMEOUT, None)
                            .await
                            .ok()
                            .map(Arc::new);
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
                        if cache.sse_entries.len() > MAX_ENTRIES {
                            cache.sse_entries.remove(&w.id);
                        } else {
                            cache.sse_entries.insert(
                                w.id,
                                SseEntry { at: Instant::now(), value: Some(res), endpoint, loading: None },
                            );
                        }
                    } else if let Some(entry) = cache.sse_entries.get_mut(&w.id) {
                        entry.loading = None;
                        if entry.value.is_none() {
                            cache.sse_entries.remove(&w.id);
                        }
                    }
                    let _ = done.send(result);
                });
                if background.is_some() { Step::Hit(background) } else { Step::Join(epoch, sse_gen, loading) }
            }
        };
        match step {
            Step::Hit(val) => return val,
            Step::WaitPrevious(prev) => {
                tokio::select! {
                    biased;
                    _ = app.native.wait_retired(endpoint) => return None,
                    _ = prev => {}
                }
                continue;
            }
            Step::Join(epoch, sse_gen, loading) => {
                let result = loading.await;
                let workspaces = app.inner.lock().unwrap();
                if !workspaces.workspaces.iter().any(|item| item.id == w.id) {
                    return None;
                }
                let cache = app.linked_events.lock().unwrap();
                if !app.native.current(endpoint) {
                    return None;
                }
                if cache.sse_gen(w.id) != sse_gen {
                    drop(cache);
                    drop(workspaces);
                    continue;
                }
                let result = result?;
                if cache.valid(epoch, Some(&result.project)) {
                    return Some(result);
                }
                return None;
            }
        }
    }
}
