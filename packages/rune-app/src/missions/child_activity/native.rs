use super::needs_native;
use crate::{missions::detail::CancelSignal, platform::reads::Reads};
use codenomad_client::{
    backend::Backend,
    history::valid_id,
    missions::{ActorState, MissionQuestion, NativeChild, RequestIdentity, TaskMark},
};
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
    let mut evidence = Evidence::default();
    for (key, (_, id)) in links {
        evidence.links.insert(key.clone(), id.to_owned());
        let child = children[id];
        let mut state = child.request;
        if state.is_none() && !child.requests_observed {
            if let Some((observed, request)) = pending(backend, id, reads, signal).await {
                state = Some(observed);
                evidence.questions.push(MissionQuestion {
                    request,
                    actor_session_id: coordinator.to_owned(),
                    coordinator_child: Some(id.to_owned()),
                    decision_tasks: Vec::new(),
                });
            }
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

pub(in crate::missions) async fn fill_unknown_actors(
    backend: &Backend,
    coordinator: &str,
    marks: &[TaskMark],
    actors: &mut HashMap<String, ActorState>,
    reads: &Reads,
    signal: &CancelSignal,
) {
    let missing: HashSet<_> = marks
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
    for id in missing {
        let state = pending(backend, id, reads, signal)
            .await
            .map(|(state, _)| state)
            .or_else(|| {
                (!active["data"][id].is_null() && active["data"][id] != false)
                    .then_some(ActorState::Running)
            });
        if let Some(state) = state {
            actors.insert(id.to_owned(), state);
        }
    }
}

async fn pending(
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
    if let Some(first) = signal
        .with_background(reads, binding.permissions_snapshot())
        .await
        .flatten()
        .and_then(|permissions| permissions.into_iter().next())
    {
        return Some((ActorState::Permission, identity(first.id, false)));
    }
    let path = format!("session/{child}/form");
    let response = signal
        .with_background(reads, backend.control_get(&path))
        .await?
        .ok()?;
    let forms = codenomad_client::agent_api::forms(&response, child).ok()?;
    let first = forms.into_iter().next()?;
    Some((ActorState::Form, identity(first.id, true)))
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

fn assignment(prompt: &str, mission: &str) -> Option<String> {
    let mut lines = prompt
        .lines()
        .skip_while(|line| *line != "# CodeNomad Mission Assignment");
    lines.next()?;
    if lines.next()? != "" {
        return None;
    }
    let actor = lines.next()?;
    if ![
        "native task actor",
        "visible independent root-session actor",
    ]
    .iter()
    .any(|kind| {
        actor
            .strip_prefix(&format!("You are a {kind} in mission "))
            .and_then(|s| s.strip_suffix('.'))
            == Some(mission)
    }) || lines.next()? != ""
        || !lines.next()?.starts_with("Playbook: ")
        || !lines.next()?.starts_with("Role: ")
    {
        return None;
    }
    let key = lines.next()?.strip_prefix("Task key: ")?;
    lines
        .next()?
        .starts_with("Blocked by: ")
        .then(|| key.to_owned())
}

fn short_assignment(prompt: &str, mission: &str, keys: &HashSet<&str>) -> Option<String> {
    let line = prompt.trim_start().lines().next()?;
    let declared = line.strip_prefix("New ").unwrap_or(line);
    let declared = declared
        .strip_prefix("Declared ")
        .or_else(|| declared.strip_prefix("declared "));
    let line = declared.unwrap_or(line);
    let relation = line
        .strip_prefix("Mission ")
        .or_else(|| line.strip_prefix("mission "));
    if let Some(task) = relation
        .and_then(|relation| relation.strip_prefix(mission))
        .and_then(|tail| tail.strip_prefix(" task "))
    {
        let token = task
            .split(|c: char| c.is_whitespace() || ",;:)".contains(c))
            .next()?
            .trim_end_matches('.');
        return keys.contains(token).then(|| token.to_owned());
    }
    let declared = declared?;
    let rest = declared
        .strip_prefix("mission ")
        .unwrap_or(declared)
        .strip_prefix("task ")?;
    declared_task(rest, mission, keys)
}

fn declared_task(rest: &str, mission: &str, keys: &HashSet<&str>) -> Option<String> {
    let (key, suffix) = rest.split_once(' ')?;
    (keys.contains(key)
        && (suffix.starts_with(&format!("({mission})"))
            || suffix.strip_prefix("mission ").is_some_and(|s| {
                s.split(|c: char| c.is_whitespace() || ".,;:)".contains(c))
                    .next()
                    == Some(mission)
            })))
    .then(|| key.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{files::test_http::Http, missions::detail::CancelToken};
    use serde_json::json;

    #[test]
    fn direct_child_discovery_can_recover_when_the_family_projection_is_unavailable() {
        crate::platform::block_on(async {
            let http = Http::new().await;
            let backend = http.backend.clone();
            let server = tokio::spawn(async move {
                let request = http.accept().await;
                assert!(
                    request
                        .header
                        .contains("parentID=ses%5Fcoord&project=project&limit=50")
                );
                request
                    .reply(
                        200,
                        json!({"data":[
                            {"id":"ses_ours","parentID":"ses_coord","projectID":"project"},
                            {"id":"ses_foreign","parentID":"ses_coord","projectID":"foreign"},
                            {"id":"ses_grandchild","parentID":"ses_ours","projectID":"project"}
                        ]}),
                    )
                    .await;
            });
            let (_cancel, signal) = CancelToken::new();
            let direct =
                children(&backend, "project", "ses_coord", &Reads::default(), &signal).await;
            assert_eq!(
                direct
                    .iter()
                    .map(|child| child.session_id.as_str())
                    .collect::<Vec<_>>(),
                ["ses_ours"]
            );
            server.await.unwrap();
        });
    }

    #[test]
    fn a_verified_native_worker_without_declared_actor_propagates_work_and_input() {
        crate::platform::block_on(async {
            let http = Http::new().await;
            let backend = http.backend.clone();
            let server = tokio::spawn(async move {
                for worker in ["ses_running", "ses_waiting"] {
                    let request = http.accept().await;
                    assert!(request.header.starts_with(&format!(
                        "GET /workspaces/owned/instance/api/session/{worker}/message?limit=1&order=asc&type=user "
                    )));
                    request.reply(200, json!({"data":[{"type":"user","text":
                        "# CodeNomad Mission Assignment\n\nYou are a native task actor in mission msn.\n\nPlaybook: Custom\nRole: Specialist\nTask key: run\nBlocked by: none"
                    }]})).await;
                    let request = http.accept().await;
                    assert!(
                        request
                            .header
                            .starts_with("GET /workspaces/owned/instance/api/session/active ")
                    );
                    request
                        .reply(
                            200,
                            json!({"data":{"ses_running":true,"ses_unrelated":true}}),
                        )
                        .await;
                }
            });
            let task = serde_json::from_value(
                json!({"id":"t","key":"run","status":"ready","updatedAt":1}),
            )
            .unwrap();
            let (_cancel, signal) = CancelToken::new();
            for (id, request, expected) in [
                ("ses_running", None, ActorState::Running),
                ("ses_waiting", Some(ActorState::Form), ActorState::Form),
            ] {
                let children = [NativeChild {
                    session_id: id.into(),
                    request,
                    requests_observed: true,
                }];
                assert_eq!(
                    observe(
                        &backend,
                        "msn",
                        "ses_coord",
                        std::slice::from_ref(&task),
                        &children,
                        &HashMap::new(),
                        &Reads::default(),
                        &signal
                    )
                    .await
                    .states,
                    HashMap::from([("run".into(), expected)]),
                );
            }
            server.await.unwrap();
        });
    }

    #[test]
    fn native_call_short_assignment_is_scoped_to_the_exact_mission_and_task() {
        let keys = HashSet::from(["run", "run.more"]);
        for prompt in [
            "Mission msn task run.",
            "New Declared mission task run (msn)",
            "Declared task run mission msn",
        ] {
            assert_eq!(
                short_assignment(prompt, "msn", &keys).as_deref(),
                Some("run")
            );
        }
        for prompt in [
            "Mission foreign task run",
            "Mission msn task run-more",
            "task run (msn)",
            "Heading\nMission msn task run",
        ] {
            assert_eq!(short_assignment(prompt, "msn", &keys), None);
        }
    }

    #[test]
    fn a_new_child_without_a_coordinator_call_cannot_displace_a_linked_task() {
        crate::platform::block_on(async {
            let http = Http::new().await;
            let backend = http.backend.clone();
            let server = tokio::spawn(async move {
                let request = http.accept().await;
                assert!(
                    request
                        .header
                        .contains("/ses_coord/message?limit=100&order=desc")
                );
                request.reply(200, json!({"data":[]})).await;
                let request = http.accept().await;
                assert!(request.header.contains("/session/active "));
                request.reply(200, json!({"data":{"ses_new":true}})).await;
            });
            let task = serde_json::from_value(
                json!({"id":"t","key":"run","status":"ready","updatedAt":1}),
            )
            .unwrap();
            let children = [
                NativeChild {
                    session_id: "ses_old".into(),
                    request: Some(ActorState::Form),
                    requests_observed: true,
                },
                NativeChild {
                    session_id: "ses_new".into(),
                    request: None,
                    requests_observed: true,
                },
            ];
            let (_cancel, signal) = CancelToken::new();
            let evidence = observe(
                &backend,
                "msn",
                "ses_coord",
                &[task],
                &children,
                &HashMap::from([("run".into(), "ses_old".into())]),
                &Reads::default(),
                &signal,
            )
            .await;
            assert_eq!(
                evidence.states,
                HashMap::from([("run".into(), ActorState::Form)])
            );
            server.await.unwrap();
        });
    }

    #[test]
    fn a_new_native_call_can_resume_either_child() {
        const ASSIGNMENT: &str = "# CodeNomad Mission Assignment\n\nYou are a native task actor in mission msn.\n\nPlaybook: Custom\nRole: Specialist\nTask key: run\nBlocked by: none";
        for (resumed, distinct) in [("ses_old", false), ("ses_new", false), ("ses_new", true)] {
            crate::platform::block_on(async {
                let http = Http::new().await;
                let backend = http.backend.clone();
                let server = tokio::spawn(async move {
                    for _ in 0..2 {
                        let request = http.accept().await;
                        if request.header.contains("/ses_old/") {
                            request.reply(200, json!({"data":[{"type":"user","createdAt":10,"text":ASSIGNMENT}]})).await;
                        } else {
                            assert!(request.header.contains("/ses_new/"));
                            let text = if distinct {
                                ASSIGNMENT.replace("Task key: run", "Task key: other")
                            } else if resumed == "ses_old" {
                                ASSIGNMENT.to_owned()
                            } else {
                                "Work on the new part.".to_owned()
                            };
                            request
                                .reply(
                                    200,
                                    json!({"data":[{"type":"user","createdAt":20,"text":text}]}),
                                )
                                .await;
                        }
                    }
                    let request = http.accept().await;
                    assert!(
                        request
                            .header
                            .contains("/ses_coord/message?limit=100&order=desc")
                    );
                    request.reply(200, json!({"data":[{"type":"assistant","createdAt":30,"content":[{
                    "type":"tool","name":"subagent","state":{"input":{"prompt":"Mission msn task run"},"metadata":{"sessionID":resumed}}
                }]}]})).await;
                    let request = http.accept().await;
                    assert!(request.header.contains("/session/active "));
                    request.reply(200, json!({"data":{(resumed):true}})).await;
                });
                let mut tasks = vec![
                    serde_json::from_value(
                        json!({"id":"t","key":"run","status":"ready","updatedAt":1}),
                    )
                    .unwrap(),
                ];
                let mut expected = HashMap::from([("run".into(), ActorState::Running)]);
                if distinct {
                    tasks.push(
                        serde_json::from_value(
                            json!({"id":"u","key":"other","status":"ready","updatedAt":1}),
                        )
                        .unwrap(),
                    );
                    expected.insert("other".into(), ActorState::Running);
                }
                let children = ["ses_old", "ses_new"].map(|id| NativeChild {
                    session_id: id.into(),
                    request: None,
                    requests_observed: true,
                });
                let (_cancel, signal) = CancelToken::new();
                assert_eq!(
                    observe(
                        &backend,
                        "msn",
                        "ses_coord",
                        &tasks,
                        &children,
                        &HashMap::new(),
                        &Reads::default(),
                        &signal
                    )
                    .await
                    .states,
                    expected,
                );
                server.await.unwrap();
            });
        }
    }

    #[test]
    fn child_reads_run_in_bounded_parallel_batches_and_coordinator_scan_caps_at_4_pages() {
        crate::platform::block_on(async {
            let http = Http::new().await;
            let backend = http.backend.clone();
            let server = tokio::spawn(async move {
                // Accept 8 child first-message requests concurrently, verifying >1 in flight and <= CHILD_CONCURRENCY.
                let mut child_reqs = Vec::new();
                let mut max_in_flight = 0usize;
                let mut accepted = 0usize;
                let reply_child = |req: crate::files::test_http::Request| async move {
                    let id = req
                        .header
                        .split("/session/")
                        .nth(1)
                        .unwrap()
                        .split('/')
                        .next()
                        .unwrap()
                        .to_owned();
                    let key = id.strip_prefix("ses_").unwrap();
                    let text = format!(
                        "# CodeNomad Mission Assignment\n\nYou are a native task actor in mission msn.\n\nPlaybook: Custom\nRole: Specialist\nTask key: {key}\nBlocked by: none"
                    );
                    req.reply(
                        200,
                        json!({"data":[{"type":"user","createdAt":10,"text":text}]}),
                    )
                    .await;
                };
                while accepted < 8 {
                    let req = http.accept().await;
                    assert!(req.header.contains("/message?limit=1&order=asc&type=user"));
                    child_reqs.push(req);
                    accepted += 1;
                    // Drain any immediately queued parallel requests before replying to the first batch.
                    while accepted < 8 && child_reqs.len() < CHILD_CONCURRENCY + 1 {
                        match tokio::time::timeout(
                            std::time::Duration::from_millis(25),
                            http.accept(),
                        )
                        .await
                        {
                            Ok(next) => {
                                assert!(
                                    next.header.contains("/message?limit=1&order=asc&type=user")
                                );
                                child_reqs.push(next);
                                accepted += 1;
                            }
                            Err(_) => break,
                        }
                    }
                    max_in_flight = max_in_flight.max(child_reqs.len());
                    if let Some(req) = child_reqs.pop() {
                        reply_child(req).await;
                    }
                }
                while let Some(req) = child_reqs.pop() {
                    reply_child(req).await;
                }
                assert!(
                    max_in_flight >= 2 && max_in_flight <= CHILD_CONCURRENCY,
                    "expected bounded parallelism (2..={CHILD_CONCURRENCY}), observed {max_in_flight}"
                );

                // Coordinator message scan: keep returning cursors and verify it stops at COORDINATOR_PAGE_LIMIT (4 pages).
                for page in 1..=COORDINATOR_PAGE_LIMIT {
                    let req = http.accept().await;
                    assert!(req.header.contains("/ses_coord/message?limit=100"));
                    req.reply(
                        200,
                        json!({"data": [], "cursor": {"next": format!("cur_{page}")}}),
                    )
                    .await;
                }
                let active_req = http.accept().await;
                assert!(
                    active_req.header.contains("/session/active "),
                    "coordinator scan must stop after {COORDINATOR_PAGE_LIMIT} pages"
                );
                active_req.reply(200, json!({"data":{"ses_t1":true}})).await;
            });

            let tasks: Vec<TaskMark> = (1..=8)
                .map(|i| {
                    serde_json::from_value(
                        json!({"id":format!("id_{i}"),"key":format!("t{i}"),"status":"ready","updatedAt":1}),
                    )
                    .unwrap()
                })
                .collect();
            let children: Vec<NativeChild> = (1..=8)
                .map(|i| NativeChild {
                    session_id: format!("ses_t{i}"),
                    request: None,
                    requests_observed: true,
                })
                .collect();
            let (_cancel, signal) = CancelToken::new();
            let evidence = observe(
                &backend,
                "msn",
                "ses_coord",
                &tasks,
                &children,
                &HashMap::new(),
                &Reads::default(),
                &signal,
            )
            .await;
            assert_eq!(evidence.links.len(), 8);
            assert_eq!(evidence.states.get("t1"), Some(&ActorState::Running));
            server.await.unwrap();
        });
    }
}
