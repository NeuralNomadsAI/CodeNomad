mod assignments;
mod pending;
#[cfg(test)]
mod tests;

pub(in crate::missions) use pending::fill_unknown_actors;

use super::needs_native;
use crate::{missions::detail::CancelSignal, platform::reads::Reads};
use assignments::{assignment, short_assignment};
use codenomad_client::{
    backend::Backend,
    history::valid_id,
    missions::{ActorState, MissionQuestion, NativeChild, TaskMark},
};
use pending::pending_all;
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    future::{Future, poll_fn},
    pin::Pin,
    sync::atomic::{AtomicUsize, Ordering},
    task::Poll,
};

const CHILD_CONCURRENCY: usize = 6;
const COORDINATOR_PAGE_LIMIT: usize = 4;

async fn join_all<T, F: Future<Output = T>>(futures: Vec<F>) -> Vec<T> {
    let mut slots: Vec<(Option<Pin<Box<F>>>, Option<T>)> = futures
        .into_iter()
        .map(|fut| (Some(Pin::from(Box::new(fut))), None))
        .collect();
    poll_fn(|cx| {
        let mut pending = false;
        for (fut_slot, out_slot) in &mut slots {
            if let Some(fut) = fut_slot.as_mut() {
                match fut.as_mut().poll(cx) {
                    Poll::Ready(val) => {
                        *fut_slot = None;
                        *out_slot = Some(val);
                    }
                    Poll::Pending => pending = true,
                }
            }
        }
        if pending {
            Poll::Pending
        } else {
            Poll::Ready(
                slots
                    .iter_mut()
                    .map(|(_, out)| out.take().expect("completed future"))
                    .collect(),
            )
        }
    })
    .await
}

/// When the family projection hits its descendant limit, the native direct-child
/// query still proves the parent and project without walking the whole tree.
pub(in crate::missions) async fn children(
    backend: &Backend,
    project: &str,
    coordinator: &str,
    reads: &Reads,
    signal: &CancelSignal,
) -> Vec<NativeChild> {
    let path = format!(
        "session?parentID={}&project={}&limit=50",
        utf8_percent_encode(coordinator, NON_ALPHANUMERIC),
        utf8_percent_encode(project, NON_ALPHANUMERIC),
    );
    let Some(Ok(page)) = signal
        .with_background(reads, backend.control_get(&path))
        .await
    else {
        return Vec::new();
    };
    items(&page["data"])
        .take(50)
        .filter_map(|row| {
            let session_id = row["id"]
                .as_str()
                .filter(|id| valid_id(id) && *id != coordinator && *id != "global")?;
            (row["parentID"] == coordinator && row["projectID"] == project).then(|| NativeChild {
                session_id: session_id.to_owned(),
                request: None,
                requests_observed: false,
            })
        })
        .collect()
}

/// Attribute only verified direct children, using the same two sources as the
/// Solid picker: native tool calls and the child's own first assignment.
#[derive(Default)]
pub(in crate::missions) struct Evidence {
    pub states: HashMap<String, ActorState>,
    pub links: HashMap<String, String>,
    pub questions: Vec<MissionQuestion>,
}

pub(in crate::missions) async fn observe(
    backend: &Backend,
    mission: &str,
    coordinator: &str,
    tasks: &[TaskMark],
    children: &[NativeChild],
    prior: &HashMap<String, String>,
    reads: &Reads,
    signal: &CancelSignal,
) -> Evidence {
    if !valid_id(coordinator) {
        return Evidence::default();
    }
    let keys: HashSet<_> = tasks
        .iter()
        .filter(|task| needs_native(task, coordinator))
        .map(|task| task.key.as_str())
        .collect();
    let owned: HashSet<_> = tasks
        .iter()
        .filter_map(|task| task.actor_session_id.as_deref())
        .collect();
    let child_order: Vec<&str> = children
        .iter()
        .filter(|child| {
            valid_id(&child.session_id)
                && child.session_id != coordinator
                && child.session_id != "global"
                && !owned.contains(child.session_id.as_str())
        })
        .map(|child| child.session_id.as_str())
        .collect();
    let children: HashMap<_, _> = children
        .iter()
        .filter(|child| {
            valid_id(&child.session_id)
                && child.session_id != coordinator
                && child.session_id != "global"
                && !owned.contains(child.session_id.as_str())
        })
        .map(|child| (child.session_id.as_str(), child))
        .collect();
    if keys.is_empty() || children.is_empty() {
        return Evidence::default();
    }

    let kept: HashMap<_, _> = prior
        .iter()
        .filter_map(|(key, id)| {
            let (&id, _) = children.get_key_value(id.as_str())?;
            keys.contains(key.as_str()).then(|| (key.clone(), id))
        })
        .collect();
    let mut links: HashMap<_, _> = kept
        .iter()
        .map(|(key, id)| (key.clone(), (0, *id)))
        .collect();
    if kept.len() < keys.len() {
        let mut seen_pending = HashSet::new();
        let pending: Vec<&str> = child_order
            .into_iter()
            .filter(|id| seen_pending.insert(*id))
            .collect();
        let workers = CHILD_CONCURRENCY.min(pending.len());
        let next = AtomicUsize::new(0);
        let batches = join_all(
            (0..workers)
                .map(|_| {
                    let pending = &pending;
                    let next = &next;
                    let keys = &keys;
                    let kept = &kept;
                    async move {
                        let mut found = Vec::new();
                        loop {
                            if signal.is_cancelled() {
                                break;
                            }
                            let idx = next.fetch_add(1, Ordering::Relaxed);
                            let Some(&id) = pending.get(idx) else {
                                break;
                            };
                            let path = format!("session/{id}/message?limit=1&order=asc&type=user");
                            let response = signal
                                .with_background(reads, backend.control_get(&path))
                                .await
                                .and_then(std::result::Result::ok)
                                .unwrap_or_default();
                            let first = &response["data"][0];
                            let at = created_at(first);
                            if first["type"] == "user"
                                && let Some(key) = first["text"]
                                    .as_str()
                                    .and_then(|text| assignment(text, mission))
                                && keys.contains(key.as_str())
                                && !kept.contains_key(&key)
                            {
                                found.push((key, at, id));
                            }
                        }
                        found
                    }
                })
                .collect(),
        )
        .await;
        for batch in batches {
            for (key, at, id) in batch {
                keep_latest(&mut links, key, at, id);
            }
        }
    }

    // Alternate structural prompts are linked by the coordinator call's native child metadata.
    let mut cursor = None::<String>;
    if children.len() > 1 || links.len() < keys.len() {
        let mut found = HashSet::new();
        let mut seen_cursors = HashSet::new();
        for _ in 0..COORDINATOR_PAGE_LIMIT {
            let path = cursor.as_deref().map_or_else(
                || format!("session/{coordinator}/message?limit=100&order=desc"),
                |cursor| {
                    format!(
                        "session/{coordinator}/message?limit=100&cursor={}",
                        utf8_percent_encode(cursor, NON_ALPHANUMERIC)
                    )
                },
            );
            let Some(Ok(page)) = signal
                .with_background(reads, backend.control_get(&path))
                .await
            else {
                break;
            };
            for message in items(&page["data"]).filter(|message| message["type"] == "assistant") {
                for part in items(&message["content"]).rev() {
                    if part["type"] != "tool" || part["name"] != "subagent" {
                        continue;
                    }
                    let state = &part["state"];
                    let Some(prompt) = state["input"]["prompt"].as_str() else {
                        continue;
                    };
                    let key = assignment(prompt, mission)
                        .or_else(|| short_assignment(prompt, mission, &keys));
                    let Some(key) = key.filter(|key| keys.contains(key.as_str())) else {
                        continue;
                    };
                    let Some((id, _)) = state["metadata"]["sessionID"]
                        .as_str()
                        .and_then(|id| children.get_key_value(id))
                    else {
                        continue;
                    };
                    if found.insert(key.clone()) {
                        let at = created_at(message);
                        let link = links.entry(key).or_insert((at, id));
                        if at >= link.0 {
                            *link = (at, id);
                        }
                    }
                }
            }
            let next = page["cursor"]["next"]
                .as_str()
                .filter(|next| !next.is_empty() && next.len() <= 8192);
            let Some(next) = next else {
                break;
            };
            if found.len() == keys.len() || !seen_cursors.insert(next.to_owned()) {
                break;
            }
            cursor = Some(next.to_owned());
        }
    }
    if links.is_empty() {
        return Evidence::default();
    }
    let active = signal
        .with_background(reads, backend.control_get("session/active"))
        .await
        .and_then(std::result::Result::ok)
        .unwrap_or_default();
    let mut linked = Vec::with_capacity(links.len());
    for task in tasks {
        if let Some((_, id)) = links.remove(&task.key) {
            linked.push((task.key.clone(), id));
        }
    }
    let mut seen_probe = HashSet::new();
    let to_probe: Vec<&str> = linked
        .iter()
        .filter_map(|(_, id)| {
            let child = children[id];
            (child.request.is_none() && !child.requests_observed && seen_probe.insert(*id))
                .then_some(*id)
        })
        .collect();
    let observed_pending = pending_all(backend, &to_probe, reads, signal).await;
    let mut evidence = Evidence::default();
    for (key, id) in linked {
        evidence.links.insert(key.clone(), id.to_owned());
        let child = children[id];
        let mut state = child.request;
        if state.is_none()
            && !child.requests_observed
            && let Some((observed, request)) = observed_pending.get(id)
        {
            state = Some(*observed);
            evidence.questions.push(MissionQuestion {
                request: request.clone(),
                actor_session_id: coordinator.to_owned(),
                coordinator_child: Some(id.to_owned()),
                decision_tasks: Vec::new(),
            });
        }
        if let Some(state) = state.or_else(|| {
            (!active["data"][id].is_null() && active["data"][id] != false)
                .then_some(ActorState::Running)
        }) {
            evidence.states.insert(key, state);
        }
    }
    evidence
}

fn created_at(message: &Value) -> u64 {
    message["createdAt"]
        .as_u64()
        .or_else(|| message["time"]["created"].as_u64())
        .unwrap_or_default()
}

fn keep_latest<'a>(links: &mut HashMap<String, (u64, &'a str)>, key: String, at: u64, id: &'a str) {
    let candidate = (at, id);
    let latest = links.entry(key).or_insert(candidate);
    *latest = (*latest).max(candidate);
}

fn items(value: &Value) -> impl DoubleEndedIterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}
