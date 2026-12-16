use super::detail::{CancelSignal, read_window};
use crate::platform::reads::Reads;
use codenomad_client::{
    backend::Backend,
    history::Result,
    missions::{Activity, ActorState, MissionQuestion, NativeChild, Task, TaskMark, TaskStatus},
};
use rune_theme_codenomad::shell::notices::sidebar::SessionBadgeKind;
use std::collections::{HashMap, HashSet};
pub(super) mod native;

pub(super) fn needs_native(task: &TaskMark, coordinator: &str) -> bool {
    task.live()
        && task
            .actor_session_id
            .as_deref()
            .is_none_or(|id| id == coordinator)
}

pub(super) struct ActorEvidence {
    pub states: HashMap<String, ActorState>,
    pub children: Vec<NativeChild>,
    pub questions: Vec<MissionQuestion>,
}

pub(super) async fn actor_evidence(
    backend: &Backend,
    project: &str,
    mission: &str,
    first: Activity,
    reads: &Reads,
    signal: &CancelSignal,
) -> ActorEvidence {
    let revision = first.revision;
    let total = first.window.total;
    let order = first.window.order.clone();
    let mut actors = HashMap::new();
    let mut children = Vec::new();
    let mut questions = Vec::new();
    let mut page = first;
    loop {
        actors.extend(
            page.actors
                .into_iter()
                .map(|actor| (actor.session_id, actor.request.unwrap_or(actor.state))),
        );
        children.extend(page.native_children);
        questions.extend(page.questions);
        let offset = page.window.end;
        if offset == total {
            break;
        }
        let Ok(read) = backend.mission_activity(project, mission, offset, Some(&order)) else {
            break;
        };
        let Some(Ok(next)) = read_window(read, reads, signal).await else {
            break;
        };
        if next.revision != revision || next.window.total != total || next.window.end <= offset {
            break;
        }
        page = next;
    }
    ActorEvidence {
        states: actors,
        children,
        questions,
    }
}

#[derive(Default)]
pub(super) struct Marks {
    pub revision: u64,
    pub through: f64,
    pub tasks: Vec<TaskMark>,
    pub unseen_tail: bool,
    pub tail_covered_at: Option<f64>,
    pub partial: bool,
}

impl Marks {
    pub(super) fn needs_actors(&self) -> bool {
        self.tasks
            .iter()
            .any(|task| task.live() || task.actor_session_id.is_some())
    }

    pub(super) fn needs_more(&self, seen: &super::TaskSeen, mission: &str) -> bool {
        self.tail_covered_at.is_some_and(|at| {
            seen.through(mission)
                .is_some_and(|through| at > through as f64)
        }) || self.unseen_tail
            && self
                .tasks
                .iter()
                .filter(|task| task.status == TaskStatus::Completed)
                .all(|task| seen.seen(mission, &task.id, task.updated_at))
    }

    pub(super) fn from_detail(snap: &super::detail::Snapshot, through: f64) -> Self {
        Self {
            revision: snap.header.root.revision,
            through,
            tasks: snap
                .tasks
                .iter()
                .map(|task| TaskMark {
                    id: task.id.clone(),
                    key: task.key.clone(),
                    status: task.status,
                    updated_at: task.updated_at() as f64,
                    actor_session_id: task
                        .actor_session_id()
                        .or_else(|| task.report().map(|report| report.session_id.as_str()))
                        .map(str::to_owned),
                    replaced_by_task_key: task.replaced_by_task_key().map(str::to_owned),
                })
                .collect(),
            unseen_tail: false,
            tail_covered_at: None,
            partial: snap.tasks.len() < snap.header.tasks.page.total,
        }
    }
}
/// Read the live tasks and enough of the finished tail to decide whether it is unseen.
pub(super) async fn read_marks(
    backend: &Backend,
    project: &str,
    mission: &str,
    revision: u64,
    seen: &super::TaskSeen,
    reads: &Reads,
    signal: &CancelSignal,
) -> Result<Marks> {
    let seen_through = seen
        .through(mission)
        .map_or(f64::INFINITY, |seen| seen as f64);
    let mut tasks = Vec::new();
    let mut offset = 0;
    let mut order = None;
    let mut identities = HashSet::new();
    let mut unseen = false;
    let mut stamp = None;
    loop {
        let read = backend.mission_task_marks(project, mission, offset, order.as_deref())?;
        let page = read_window(read, reads, signal)
            .await
            .ok_or("cancelled Mission task marks")??;
        if page.revision < revision
            || page.window.offset != offset
            || stamp.is_some_and(|stamp| stamp != (page.revision, page.through))
        {
            return Err("Mission task marks changed".into());
        }
        stamp = Some((page.revision, page.through));
        let finished_tail = page.tasks.last().filter(|task| !task.live());
        let at_end = page.window.end == page.window.total;
        let tail_covered_at = finished_tail
            .filter(|task| !at_end && task.updated_at <= seen_through)
            .map(|task| task.updated_at);
        let covered = at_end || tail_covered_at.is_some();
        let finished_tail = finished_tail.is_some();
        for task in page.tasks {
            if !identities.insert(task.id.clone()) {
                return Err("duplicate Mission task mark".into());
            }
            unseen |= task.status == TaskStatus::Completed
                && !seen.seen(mission, &task.id, task.updated_at);
            tasks.push(task);
        }
        if covered || finished_tail && unseen {
            return Ok(Marks {
                revision: page.revision,
                through: page.through,
                tasks,
                unseen_tail: !covered,
                tail_covered_at,
                partial: false,
            });
        }
        offset = page.window.end;
        order = Some(page.window.order);
    }
}

pub(super) struct TaskFact<'a> {
    pub id: &'a str,
    key: &'a str,
    pub status: TaskStatus,
    pub updated_at: f64,
    actor: Option<&'a str>,
}

impl<'a> From<&'a TaskMark> for TaskFact<'a> {
    fn from(task: &'a TaskMark) -> Self {
        Self {
            id: &task.id,
            key: &task.key,
            status: task.status,
            updated_at: task.updated_at,
            actor: task.actor_session_id.as_deref(),
        }
    }
}

impl<'a> From<&'a Task> for TaskFact<'a> {
    fn from(task: &'a Task) -> Self {
        Self {
            id: &task.id,
            key: &task.key,
            status: task.status,
            updated_at: task.updated_at() as f64,
            actor: task
                .actor_session_id()
                .or_else(|| task.report().map(|report| report.session_id.as_str())),
        }
    }
}

pub(super) fn activity<'a>(
    tasks: impl Iterator<Item = TaskFact<'a>>,
    partial: bool,
    coordinator: &str,
    actors: Option<&HashMap<String, ActorState>>,
    live: Option<&HashMap<String, ActorState>>,
    native: Option<&HashMap<String, ActorState>>,
    catalogue: &HashMap<String, ActorState>,
    seen: impl Fn(TaskFact<'a>) -> bool,
) -> Option<SessionBadgeKind> {
    let mut working = false;
    let mut unseen = false;
    let mut covered = HashSet::new();
    let observed = |id| {
        live.and_then(|states| states.get(id))
            .filter(|state| **state != ActorState::Unknown)
            .or_else(|| actors.and_then(|states| states.get(id)))
            .copied()
    };
    for task in tasks {
        let actor = task
            .actor
            .filter(|id| *id != coordinator && *id != "global");
        covered.extend(actor);
        let state = if let Some(id) = actor {
            let cached = catalogue.get(id).copied();
            cached
                .filter(|state| matches!(state, ActorState::Permission | ActorState::Form))
                .or_else(|| observed(id).filter(|state| *state != ActorState::Unknown))
                .or(cached)
        } else {
            native.and_then(|native| native.get(task.key).copied())
        };
        match state {
            Some(ActorState::Permission | ActorState::Form) => {
                return Some(SessionBadgeKind::Permission);
            }
            Some(ActorState::Running | ActorState::Queued | ActorState::Background) => {
                working = true;
            }
            _ => {}
        }
        unseen |= task.status == TaskStatus::Completed && !seen(task);
    }
    if partial {
        let cached = actors
            .into_iter()
            .flatten()
            .filter(|(id, _)| live.is_none_or(|live| !live.contains_key(*id)));
        for (actor, state) in live.into_iter().flatten().chain(cached) {
            if actor == coordinator || actor == "global" || covered.contains(actor.as_str()) {
                continue;
            }
            match state {
                ActorState::Permission | ActorState::Form => {
                    return Some(SessionBadgeKind::Permission);
                }
                ActorState::Running | ActorState::Queued | ActorState::Background => working = true,
                _ => {}
            }
        }
    }
    if working {
        Some(SessionBadgeKind::Working)
    } else if unseen {
        Some(SessionBadgeKind::Idle)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{files::test_http::Http, missions::detail::CancelToken};
    use codenomad_client::missions::{Coverage, Window, content_digest};
    use serde_json::json;

    #[test]
    fn activity_beyond_the_first_actor_window_is_available_to_the_row() {
        crate::platform::block_on(async {
            let http = Http::new().await;
            let backend = http.backend.clone();
            let order = "a".repeat(43);
            let server_order = order.clone();
            let server = tokio::spawn(async move {
                let request = http.accept().await;
                assert_eq!(
                    request.body,
                    json!({"missionID":"m","source":"activity","actorOffset":160,"actorOrder":server_order})
                );
                let row = json!({
                    "context": {"id":"m","projectID":"project","revision":2,"status":"active","coordinatorSessionId":"ses_coord",
                        "actorPage":{"order":server_order,"offset":160,"end":161,"total":161},"discardedEvents":0,
                        "controlUnavailable":false,"notificationUnavailable":false,"cleanupUnavailable":false,
                        "actors":[{"sessionId":"ses_worker","title":"Worker","location":{"directory":"/fixture"},"reportOwed":true,"callOpen":false}]},
                    "coverage":"partial","requests":{"state":"partial","items":[]},"activity":{
                        "actors":[{"sessionId":"ses_worker","state":"permission"}],"family":{"state":"partial","members":[]}},
                }).to_string();
                request.reply(200, json!({
                    "available":true,"version":1,"projectID":"project","source":"activity","missionID":"m","revision":2,"phase":"observed",
                    "observedAt":2,"discardedEvents":0,"controlUnavailable":false,"notificationUnavailable":false,"cleanupUnavailable":false,
                    "page":{"total":1,"digest":content_digest(&format!("[{row}]")),"pieces":[{"index":0,"offset":0,"characters":row.encode_utf16().count(),"text":row}]},
                })).await;
            });
            let first = Activity {
                revision: 2,
                observed_at: 2.0,
                window: Window {
                    order,
                    offset: 0,
                    end: 160,
                    total: 161,
                },
                coverage: Coverage::Partial,
                requests: Coverage::Partial,
                questions: Vec::new(),
                actors: Vec::new(),
                family_sessions: None,
                native_children: Vec::new(),
            };
            let (_cancel, signal) = CancelToken::new();
            let evidence =
                actor_evidence(&backend, "project", "m", first, &Reads::default(), &signal).await;
            let task: TaskMark = serde_json::from_value(json!({"id":"t","key":"t","status":"ready","updatedAt":1,"actorSessionId":"ses_worker"})).unwrap();
            assert_eq!(
                activity(
                    std::iter::once(TaskFact::from(&task)),
                    false,
                    "ses_coord",
                    Some(&evidence.states),
                    None,
                    None,
                    &HashMap::new(),
                    |_| true
                ),
                Some(SessionBadgeKind::Permission),
            );
            server.await.unwrap();
        });
    }
}
