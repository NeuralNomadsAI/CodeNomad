use super::{CHILD_CONCURRENCY, join_all};
use crate::{missions::detail::CancelSignal, platform::reads::Reads};
use codenomad_client::{
    backend::Backend,
    history::valid_id,
    missions::{ActorState, RequestIdentity, TaskMark},
};
use std::{
    collections::{HashMap, HashSet},
    future::poll_fn,
    sync::atomic::{AtomicUsize, Ordering},
    task::Poll,
};

const PENDING_CONCURRENCY: usize = CHILD_CONCURRENCY / 2;

pub(in crate::missions) async fn fill_unknown_actors(
    backend: &Backend,
    coordinator: &str,
    marks: &[TaskMark],
    actors: &mut HashMap<String, ActorState>,
    reads: &Reads,
    signal: &CancelSignal,
) {
    let mut seen = HashSet::new();
    let missing: Vec<&str> = marks
        .iter()
        .filter(|task| task.live())
        .filter_map(|task| task.actor_session_id.as_deref())
        .filter(|id| {
            valid_id(id)
                && *id != coordinator
                && *id != "global"
                && actors
                    .get(*id)
                    .is_none_or(|state| *state == ActorState::Unknown)
                && seen.insert(*id)
        })
        .collect();
    if missing.is_empty() {
        return;
    }
    let active = signal
        .with_background(reads, backend.control_get("session/active"))
        .await
        .and_then(std::result::Result::ok)
        .unwrap_or_default();
    let observed_pending = pending_all(backend, &missing, reads, signal).await;
    for id in missing {
        let state = observed_pending
            .get(id)
            .map(|(state, _)| *state)
            .or_else(|| {
                (!active["data"][id].is_null() && active["data"][id] != false)
                    .then_some(ActorState::Running)
            });
        if let Some(state) = state {
            actors.insert(id.to_owned(), state);
        }
    }
}

pub(super) async fn pending_all<'a>(
    backend: &Backend,
    children: &[&'a str],
    reads: &Reads,
    signal: &CancelSignal,
) -> HashMap<&'a str, (ActorState, RequestIdentity)> {
    if children.is_empty() || signal.is_cancelled() {
        return HashMap::new();
    }
    let workers = PENDING_CONCURRENCY.min(children.len());
    let next = AtomicUsize::new(0);
    let batches = join_all(
        (0..workers)
            .map(|_| {
                let next = &next;
                async move {
                    let mut found = Vec::new();
                    loop {
                        if signal.is_cancelled() {
                            break;
                        }
                        let idx = next.fetch_add(1, Ordering::Relaxed);
                        let Some(&id) = children.get(idx) else {
                            break;
                        };
                        if let Some(observed) = pending(backend, id, reads, signal).await {
                            found.push((id, observed));
                        }
                    }
                    found
                }
            })
            .collect(),
    )
    .await;
    batches.into_iter().flatten().collect()
}

pub(super) async fn pending(
    backend: &Backend,
    child: &str,
    reads: &Reads,
    signal: &CancelSignal,
) -> Option<(ActorState, RequestIdentity)> {
    let mut binding = backend.clone();
    binding.session = child.to_owned();
    let identity = |id, form| RequestIdentity {
        session_id: child.to_owned(),
        id,
        form,
    };
    let mut permissions = std::pin::pin!(async {
        let snapshot = signal
            .with_background(reads, binding.permissions_snapshot())
            .await?;
        Some(
            snapshot
                .and_then(|permissions| permissions.into_iter().next())
                .map(|first| (ActorState::Permission, identity(first.id, false))),
        )
    });
    let mut form = std::pin::pin!(async {
        let path = format!("session/{child}/form");
        let response = signal
            .with_background(reads, backend.control_get(&path))
            .await?
            .ok()?;
        let forms = codenomad_client::agent_api::forms(&response, child).ok()?;
        let first = forms.into_iter().next()?;
        Some((ActorState::Form, identity(first.id, true)))
    });
    let mut permissions_done = false;
    let mut form_result: Option<Option<(ActorState, RequestIdentity)>> = None;
    poll_fn(|cx| {
        if signal.is_cancelled() {
            return Poll::Ready(None);
        }
        if !permissions_done {
            if let Poll::Ready(result) = permissions.as_mut().poll(cx) {
                let Some(permission) = result else {
                    return Poll::Ready(None);
                };
                if let Some(permission) = permission {
                    return Poll::Ready(Some(permission));
                }
                permissions_done = true;
                if let Some(form) = form_result.take() {
                    return Poll::Ready(form);
                }
            }
        }
        if form_result.is_none() {
            if let Poll::Ready(result) = form.as_mut().poll(cx) {
                if signal.is_cancelled() {
                    return Poll::Ready(None);
                }
                if permissions_done {
                    return Poll::Ready(result);
                }
                form_result = Some(result);
            }
        }
        Poll::Pending
    })
    .await
}
