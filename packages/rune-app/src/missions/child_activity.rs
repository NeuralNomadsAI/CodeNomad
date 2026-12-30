use codenomad_client::missions::{ActorState, MissionMap, Task, TaskMark, TaskStatus};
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

#[derive(Default)]
pub(super) struct Marks {
    pub revision: u64,
    pub through: f64,
    pub tasks: Vec<TaskMark>,
}

impl Marks {
    pub(super) fn needs_actors(&self) -> bool {
        self.tasks
            .iter()
            .any(|task| task.live() || task.actor_session_id.is_some())
    }

    /// Live steps first, then the latest changed.
    pub(super) fn from_map(map: &MissionMap) -> Self {
        let mut tasks: Vec<TaskMark> = map
            .tasks
            .iter()
            .filter(|task| !task.retired())
            .map(|task| mark(task, task.actor_session_id()))
            .collect();
        tasks.sort_by(|a, b| {
            b.live()
                .cmp(&a.live())
                .then_with(|| b.updated_at.total_cmp(&a.updated_at))
        });
        Self {
            revision: map.header.root.revision,
            through: map.through,
            tasks,
        }
    }

    pub(super) fn from_detail(snap: &super::detail::Snapshot, through: f64) -> Self {
        Self {
            revision: snap.header.root.revision,
            through,
            tasks: snap
                .tasks
                .iter()
                .filter(|task| !task.retired())
                .map(|task| mark(task, worker(task)))
                .collect(),
        }
    }
}

fn mark(task: &Task, actor: Option<&str>) -> TaskMark {
    TaskMark {
        id: task.id.clone(),
        key: task.key.clone(),
        status: task.status,
        updated_at: task.updated_at() as f64,
        actor_session_id: actor.map(str::to_owned),
    }
}

fn worker(task: &Task) -> Option<&str> {
    task.actor_session_id()
        .or_else(|| task.report().map(|report| report.session_id.as_str()))
}

pub(super) struct TaskFact<'a> {
    pub id: &'a str,
    key: &'a str,
    pub status: TaskStatus,
    pub retired: bool,
    pub updated_at: f64,
    actor: Option<&'a str>,
}

impl<'a> From<&'a TaskMark> for TaskFact<'a> {
    fn from(task: &'a TaskMark) -> Self {
        Self {
            id: &task.id,
            key: &task.key,
            status: task.status,
            retired: false,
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
            retired: task.retired(),
            updated_at: task.updated_at() as f64,
            actor: worker(task),
        }
    }
}

pub(super) fn activity<'a>(
    tasks: impl Iterator<Item = TaskFact<'a>>,
    // The steps are not read yet: the row's last actors count too.
    partial: bool,
    coordinator: &str,
    actors: Option<&HashMap<String, ActorState>>,
    native: Option<&HashMap<String, ActorState>>,
    catalogue: &HashMap<String, ActorState>,
    seen: impl Fn(TaskFact<'a>) -> bool,
) -> Option<SessionBadgeKind> {
    let mut working = false;
    let mut unseen = false;
    let mut covered = HashSet::new();
    let observed = |id| actors.and_then(|states| states.get(id)).copied();
    for task in tasks {
        if task.retired {
            continue;
        }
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
            Some(ActorState::Running) => working = true,
            _ => {}
        }
        unseen |= task.status == TaskStatus::Completed && !seen(task);
    }
    if partial {
        for (actor, state) in actors.into_iter().flatten() {
            if actor == coordinator || actor == "global" || covered.contains(actor.as_str()) {
                continue;
            }
            match state {
                ActorState::Permission | ActorState::Form => {
                    return Some(SessionBadgeKind::Permission);
                }
                ActorState::Running => working = true,
                ActorState::Unknown => {}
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
