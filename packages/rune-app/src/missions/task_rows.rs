use super::graph::{
    MAX_INLINE_DEPENDENCIES, RailLayout, build_rail_layout, classify_node_state, omitted_text,
    task_actor_activity,
};
#[cfg(test)]
use super::observation::Observation;
use crate::strings::{locale, t};
#[cfg(test)]
use codenomad_client::missions::MapHeader;
use codenomad_client::{
    history::valid_id,
    missions::{ActorState, ReportOutcome, Task, TaskStatus},
};
use rune::{El, Tx, text};
use rune_theme_codenomad::{
    TextRole, catalogue,
    git_panel::{self as theme, ButtonLook::Flat},
    layout::{self, Layout},
    missions::{self as mtheme, Glyph, StatusTone},
};
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    rc::Rc,
};

pub(super) type OpenTask<S> = Rc<dyn Fn(&mut S, String, &mut Tx)>;

/// Exact owned worker conversation for a task. Never falls back to the coordinator.
pub(super) fn task_conversation_with_actors(
    coordinator: &str,
    actors: &HashSet<String>,
    task: &Task,
) -> Option<String> {
    let id = task.actor_session_id()?;
    if id == coordinator || id == "global" || !valid_id(id) || !actors.contains(id) {
        return None;
    }
    Some(id.to_owned())
}

#[cfg(test)]
pub(super) fn task_conversation(
    header: &MapHeader,
    observation: &Observation,
    task: &Task,
) -> Option<String> {
    task_conversation_with_actors(
        header.root.coordinator_session_id(),
        &observation.current_actors(),
        task,
    )
}

pub(super) type TaskOpen<S> = Rc<dyn Fn(&mut S, String, String, &mut Tx)>;
pub(super) type ToggleExpand<S> = Rc<dyn Fn(&mut S, String, &mut Tx)>;

pub(super) fn task_status_meta(status: TaskStatus) -> (&'static str, &'static Glyph, StatusTone) {
    match status {
        TaskStatus::Blocked => (
            t("missions.control.task.status.blocked"),
            &mtheme::LOCK,
            StatusTone::Neutral,
        ),
        TaskStatus::Ready => (
            t("missions.control.task.status.ready"),
            &mtheme::CIRCLE_DOT,
            StatusTone::Prepared,
        ),
        TaskStatus::Dispatching => (
            t("missions.control.task.status.dispatching"),
            &mtheme::PLAY,
            StatusTone::Running,
        ),
        TaskStatus::Queued => (
            t("missions.control.task.status.queued"),
            &mtheme::PLAY,
            StatusTone::Running,
        ),
        TaskStatus::Completed => (
            t("missions.control.task.status.completed"),
            &mtheme::CHECK_CIRCLE,
            StatusTone::Completed,
        ),
        TaskStatus::NeedsInput => (
            t("missions.control.task.status.needs-input"),
            &mtheme::ALERT_CIRCLE,
            StatusTone::Blocked,
        ),
        TaskStatus::Failed => (
            t("missions.control.task.status.failed"),
            &mtheme::X_CIRCLE,
            StatusTone::Failed,
        ),
        TaskStatus::Withdrawn => (
            t("missions.control.task.status.superseded"),
            &mtheme::SLASH_CIRCLE,
            StatusTone::Stopped,
        ),
    }
}

pub(super) fn role_label(role: &str) -> Cow<'static, str> {
    if role.is_empty() {
        return Cow::Borrowed("");
    }
    let key = format!("missions.control.profiles.role.{role}");
    match catalogue::message(locale(), &key) {
        Some(label) => Cow::Borrowed(label),
        None => Cow::Owned(role.to_owned()),
    }
}

fn outcome_meta(outcome: ReportOutcome) -> (&'static str, StatusTone) {
    match outcome {
        ReportOutcome::Completed => (
            t("missions.control.task.status.completed"),
            StatusTone::Completed,
        ),
        ReportOutcome::Blocked => (
            t("missions.control.task.status.blocked"),
            StatusTone::Blocked,
        ),
        ReportOutcome::Failed => (t("missions.control.task.status.failed"), StatusTone::Failed),
    }
}

#[derive(Clone)]
pub(super) struct TaskRows {
    rows: Vec<Rc<Task>>,
    keys: HashMap<String, usize>,
    ids: HashMap<String, usize>,
    rail: Rc<RailLayout>,
}

impl TaskRows {
    pub fn len(&self) -> u64 {
        self.rows.len() as u64
    }

    #[cfg(test)]
    pub(super) fn rail(&self) -> &RailLayout {
        &self.rail
    }

    pub fn contains(&self, key: &str) -> bool {
        self.keys.contains_key(key)
    }

    pub fn find_by_id_or_key(&self, id: &str, key: &str) -> Option<&Task> {
        self.ids
            .get(id)
            .or_else(|| self.keys.get(key))
            .map(|&i| self.rows[i].as_ref())
    }

    pub fn find_by_key(&self, key: &str) -> Option<&Task> {
        self.keys.get(key).map(|&i| self.rows[i].as_ref())
    }

    pub fn iter(&self) -> impl Iterator<Item = &Task> {
        self.rows.iter().map(Rc::as_ref)
    }

    pub fn new(mut tasks: Vec<Task>) -> Self {
        tasks.sort_unstable_by_key(|task| task.order);
        let mut own = Self {
            rows: tasks.into_iter().map(Rc::new).collect(),
            keys: HashMap::new(),
            ids: HashMap::new(),
            rail: Rc::new(RailLayout::default()),
        };
        own.index();
        own
    }

    fn index(&mut self) {
        self.keys.clear();
        self.ids.clear();
        for (i, task) in self.rows.iter().enumerate() {
            self.keys.insert(task.key.clone(), i);
            self.ids.insert(task.id.clone(), i);
        }
        self.rail = Rc::new(build_rail_layout(&self.rows, &self.keys));
    }

    pub fn extend(&mut self, tasks: Vec<Task>, offset: u64, end: u64) -> bool {
        for task in &tasks {
            if [self.keys.get(&task.key), self.ids.get(&task.id)]
                .into_iter()
                .flatten()
                .any(|&i| self.rows[i].order != task.order)
                || self
                    .rows
                    .binary_search_by_key(&task.order, |old| old.order)
                    .ok()
                    .is_some_and(|i| self.rows[i].id != task.id || self.rows[i].key != task.key)
            {
                return false;
            }
        }
        self.rows
            .retain(|task| !(offset..end).contains(&task.order));
        self.rows.extend(tasks.into_iter().map(Rc::new));
        self.rows.sort_unstable_by_key(|task| task.order);
        self.rows.dedup_by_key(|task| task.order);
        self.index();
        true
    }

    fn title(&self, key: &str) -> &str {
        self.keys.get(key).map_or("", |&i| title(&self.rows[i]))
    }

    #[cfg(test)]
    pub fn view<S: 'static>(self: &Rc<Self>) -> El {
        self.view_with_open::<S>(None, None, None)
    }

    #[cfg(test)]
    pub fn view_with_open<S: 'static>(
        self: &Rc<Self>,
        open_task_id: Option<String>,
        on_open: Option<TaskOpen<S>>,
        conversation: Option<(String, Rc<HashSet<String>>, OpenTask<S>)>,
    ) -> El {
        self.view_with_expandable(open_task_id, on_open, conversation, None, None, None)
    }

    pub fn view_with_expandable<S: 'static>(
        self: &Rc<Self>,
        open_task_id: Option<String>,
        on_open: Option<TaskOpen<S>>,
        conversation: Option<(String, Rc<HashSet<String>>, OpenTask<S>)>,
        expanded_tasks: Option<Rc<HashSet<String>>>,
        on_toggle_expand: Option<ToggleExpand<S>>,
        actor_states: Option<(String, Rc<HashMap<String, ActorState>>)>,
    ) -> El {
        let language = locale();
        let rtl = language == "he";
        // Keep ordinary task pages (<= 60 rows) in a direct flow column so intrinsic
        // row heights never collide with sibling mission rows inside the shared panel
        // scroller; keep virtual_rows for oversized plans (e.g. 2,400 tasks).
        if self.rows.len() <= 60 {
            let mut list = mtheme::column()
                .role("list")
                .label(t("missions.control.profiles.role.specialist"));
            for (index, task) in self.rows.iter().enumerate() {
                let action = conversation.as_ref().and_then(|(coordinator, actors, cb)| {
                    task_conversation_with_actors(coordinator, actors, task)
                        .map(|session_id| (session_id, cb.clone()))
                });
                let expanded = expanded_tasks
                    .as_ref()
                    .is_some_and(|set| set.contains(&task.id));
                let row_el = crate::strings::with_locale(language, || {
                    self.row(
                        index,
                        task,
                        open_task_id.as_deref(),
                        on_open.as_ref(),
                        action,
                        expanded,
                        on_toggle_expand.as_ref(),
                        actor_states.as_ref(),
                        rtl,
                    )
                })
                .key(format!("mission-task-{}", task.id));
                list = list.child(row_el);
            }
            return list;
        }
        let keys = self.clone();
        let rows = self.clone();
        layout::transcript_rows(
            rows.rows.len(),
            move |_: &S, i| Cow::Owned(format!("mission-task-{}", keys.rows[i].id)),
            move |_: &S, i| {
                let task = &rows.rows[i];
                let action = conversation.as_ref().and_then(|(coordinator, actors, cb)| {
                    task_conversation_with_actors(coordinator, actors, task)
                        .map(|session_id| (session_id, cb.clone()))
                });
                let expanded = expanded_tasks
                    .as_ref()
                    .is_some_and(|set| set.contains(&task.id));
                crate::strings::with_locale(language, || {
                    rows.row(
                        i,
                        task,
                        open_task_id.as_deref(),
                        on_open.as_ref(),
                        action,
                        expanded,
                        on_toggle_expand.as_ref(),
                        actor_states.as_ref(),
                        rtl,
                    )
                })
            },
        )
        .role("list")
        .label(t("missions.control.profiles.role.specialist"))
    }

    #[allow(clippy::too_many_arguments)]
    fn row<S: 'static>(
        &self,
        index: usize,
        task: &Task,
        open_task_id: Option<&str>,
        on_open: Option<&TaskOpen<S>>,
        action: Option<(String, OpenTask<S>)>,
        expanded: bool,
        on_toggle_expand: Option<&ToggleExpand<S>>,
        actor_states: Option<&(String, Rc<HashMap<String, ActorState>>)>,
        rtl: bool,
    ) -> El {
        let title = title(task);
        let observed = actor_states.and_then(|(coordinator, map)| {
            task_actor_activity(task, coordinator, Some(map.as_ref()))
        });
        let (state, glyph, tone) = classify_node_state(task, observed).meta();
        let active = on_open.is_some() && open_task_id == Some(task.id.as_str());
        let role = role_label(task.role());
        let role_opt = (!role.is_empty()).then_some(role.as_ref());
        let has_preview = task
            .report()
            .is_some_and(|report| report.excerpt().is_some_and(|e| !e.trim().is_empty()))
            || task.report_count > 0;
        let mut actions = Vec::new();
        if has_preview && let Some(toggle) = on_toggle_expand {
            let id = task.id.clone();
            let toggle = toggle.clone();
            let label = t(if expanded {
                "missionsPanel.row.collapse"
            } else {
                "missionsPanel.row.expand"
            });
            actions.push(
                theme::icon_button(
                    if expanded {
                        &mtheme::CHEVRON_DOWN
                    } else {
                        &mtheme::CHEVRON_RIGHT
                    },
                    format!("{label} · {title}"),
                    false,
                    Some(expanded),
                    move |s: &mut S, tx| {
                        toggle(s, id.clone(), tx);
                        tx.instant();
                    },
                )
                .key(format!("mission-task-expand-{}", task.id)),
            );
        }
        if let Some(open) = on_open {
            let id = task.id.clone();
            let key = task.key.clone();
            let open = open.clone();
            actions.push(
                theme::icon_button(
                    &mtheme::EYE,
                    format!("{} · {title}", t("missions.control.task.details")),
                    false,
                    Some(active),
                    move |s: &mut S, tx| open(s, id.clone(), key.clone(), tx),
                )
                .key(format!("mission-task-eye-{}", task.id)),
            );
        }
        if let Some((session_id, open)) = action {
            actions.push(
                theme::icon_button(
                    &mtheme::CONVERSATION,
                    t("missionsPanel.task.openConversation"),
                    false,
                    None,
                    move |s: &mut S, tx| {
                        open(s, session_id.clone(), tx);
                        tx.instant();
                    },
                )
                .key(format!("mission-task-open-{}", task.id)),
            );
        }
        let lang = locale();
        let blocked_by = (!task.blocked_by.is_empty()).then(|| {
            let mut shown = Vec::new();
            let mut seen = HashSet::new();
            let mut extra = 0usize;
            for key in &task.blocked_by {
                if !seen.insert(key.as_str()) {
                    continue;
                }
                if shown.len() < MAX_INLINE_DEPENDENCIES {
                    let name = self.title(key);
                    shown.push(if name.is_empty() { key.as_str() } else { name });
                } else {
                    extra += 1;
                }
            }
            let mut summary = catalogue::format(
                lang,
                "missions.control.task.blockedBy",
                &[("tasks", shown.join(", ").as_str())],
            );
            if extra > 0
                && let Some(more) = omitted_text(lang, extra, 0)
            {
                summary.push_str(" · ");
                summary.push_str(&more);
            }
            summary
        });
        let (omitted_deps, omitted_dependents) = self.rail.omitted_counts(index);
        let description = match omitted_text(lang, omitted_deps, omitted_dependents) {
            Some(note) => format!("{state} · {note}"),
            None => state.to_owned(),
        };
        let rail = self.rail.row(index).map(|row_rail| {
            mtheme::task_rail_gutter(format!("mission-task-rail-{}", task.id), row_rail, rtl)
        });
        let expanded_body = (expanded && has_preview).then(|| {
            let mut box_el = mtheme::inset_box().key(format!("mission-task-preview-{}", task.id));
            if let Some(report) = task.report() {
                let (outcome_label, outcome_tone) = outcome_meta(report.outcome);
                box_el = box_el.child(mtheme::status_badge(outcome_label, outcome_tone));
                if let Some(excerpt) = report.excerpt().filter(|s| !s.trim().is_empty()) {
                    box_el = box_el.child(text(excerpt).text_role(TextRole::Small).wrap_anywhere());
                }
            }
            if let Some(open) = on_open {
                let id = task.id.clone();
                let key = task.key.clone();
                let open = open.clone();
                box_el = box_el.child(
                    mtheme::action_bar().child(
                        theme::button(
                            t("missions.control.task.details"),
                            Flat,
                            false,
                            move |s: &mut S, tx| open(s, id.clone(), key.clone(), tx),
                        )
                        .key(format!("mission-task-preview-open-{}", task.id)),
                    ),
                );
            }
            box_el
        });
        mtheme::task_card(
            active,
            task.status == TaskStatus::Withdrawn || task.replaced_by_task_key().is_some(),
            glyph,
            tone,
            title,
            state,
            &description,
            role_opt,
            None,
            actions,
            blocked_by.as_deref(),
            expanded_body,
            rail,
        )
    }
}

pub(super) fn title(task: &Task) -> &str {
    if task.title.is_empty() {
        &task.key
    } else {
        &task.title
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime, ScrollSpec, col};
    use serde_json::json;

    #[test]
    fn a_2400_task_plan_only_mounts_nearby_rows_and_indexes_offscreen_dependencies() {
        let plan = (0..2400).map(|i| serde_json::from_value(json!({
            "id":format!("tsk-{i}"),"key":format!("task-{i}"),"title":format!("Task {i}"),
            "role":"specialist","status":"blocked","blockedBy":if i==0 {vec!["task-2399"]} else {vec!["task-0"]},
            "order":i,"createdAt":1,"updatedAt":1,"dependents":0,"reportCount":0,"outstandingExecution":false,
        })).unwrap()).collect();
        let mut rt = Runtime::new(
            Rc::new(TaskRows::new(plan)),
            |rows, _| {
                crate::strings::with_locale("en", || {
                    col()
                        .full_width()
                        .full_height()
                        .scroll(ScrollSpec {
                            stick_bottom: false,
                        })
                        .child(rows.view::<Rc<TaskRows>>())
                })
            },
            (340.0, 720.0),
            Env::new(false, 1.0),
        );
        for _ in 0..8 {
            rt.frame(1.0 / 60.0);
        }
        let count = rt
            .elements()
            .iter()
            .filter(|e| {
                e.key
                    .as_deref()
                    .is_some_and(|key| key.starts_with("mission-task-tsk-"))
            })
            .count();
        assert!((1..100).contains(&count), "{count} mounted rows");
        assert!(rt.find("mission-task-tsk-0").is_some());
        assert!(rt.find("mission-task-tsk-2399").is_none());
        assert!(
            rt.accessibility_json()
                .to_string()
                .contains("Depends on Task 2399")
        );
        rt.update(|_, tx| tx.scroll_into_view("mission-task-tsk-2399"));
        for _ in 0..8 {
            rt.frame(1.0 / 60.0);
        }
        assert!(rt.find("mission-task-tsk-2399").is_some());
        assert!(rt.find("mission-task-tsk-0").is_none());
    }

    #[test]
    fn task_conversation_requires_verified_owned_non_coordinator_actor() {
        let header: MapHeader = serde_json::from_value(json!({
            "root": {
                "id": "msn-1", "title": "Mission", "excerpt": "Obj",
                "status": "active", "runState": "running", "revision": 2,
                "projectID": "proj-1", "projectCanonical": "/repo",
                "coordinatorSessionId": "ses_coord", "version": 1,
                "template": "custom", "createdAt": 1.0, "updatedAt": 2.0,
                "historyTruncated": false, "bodies": {}
            },
            "tasks": {
                "page": {"order": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "offset": 0, "end": 0, "total": 0, "counts": {}, "reports": 0},
                "pins": [], "reportPins": [], "version": "1"
            },
            "collections": {
                "actors": {"characters": 2, "digest": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "total": 0, "array": true},
                "history": {"characters": 2, "digest": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "total": 0, "array": true},
                "reports": {"characters": 2, "digest": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "total": 0, "array": true}
            }
        }))
        .unwrap();
        let make_task = |id: &str, actor: Option<&str>| -> Task {
            let mut val = json!({
                "id": id, "key": id, "title": id, "role": "specialist",
                "status": "queued", "blockedBy": [], "order": 0,
                "createdAt": 1, "updatedAt": 1, "dependents": 0,
                "reportCount": 0, "outstandingExecution": false,
            });
            if let Some(actor) = actor {
                val["actorSessionId"] = json!(actor);
            }
            serde_json::from_value(val).unwrap()
        };
        let mut obs = Observation::default();
        obs.fixture_actor("ses_worker");
        obs.fixture_actor("ses_coord");

        assert_eq!(
            task_conversation(&header, &obs, &make_task("t1", Some("ses_worker"))),
            Some("ses_worker".into())
        );
        // Never falls back to coordinator or unowned/unobserved/global actors.
        assert_eq!(
            task_conversation(&header, &obs, &make_task("t2", Some("ses_coord"))),
            None
        );
        assert_eq!(
            task_conversation(&header, &obs, &make_task("t3", Some("ses_unobserved"))),
            None
        );
        assert_eq!(
            task_conversation(&header, &obs, &make_task("t4", Some("global"))),
            None
        );
        assert_eq!(
            task_conversation(&header, &obs, &make_task("t5", None)),
            None
        );
    }

    #[test]
    fn task_row_coexists_reader_eye_and_worker_conversation_button() {
        struct Harness {
            rows: Rc<TaskRows>,
            actors: Rc<HashSet<String>>,
            opened_reader: Vec<(String, String)>,
            opened_conversation: Vec<String>,
        }
        let tasks: Vec<Task> = vec![
            serde_json::from_value(json!({
                "id": "tsk-worker", "key": "task-worker", "title": "Worker task",
                "role": "specialist", "status": "queued", "blockedBy": [], "order": 0,
                "createdAt": 1, "updatedAt": 1, "dependents": 0, "reportCount": 0,
                "outstandingExecution": false, "actorSessionId": "ses_worker"
            }))
            .unwrap(),
            serde_json::from_value(json!({
                "id": "tsk-coord", "key": "task-coord", "title": "Coord task",
                "role": "specialist", "status": "queued", "blockedBy": [], "order": 1,
                "createdAt": 1, "updatedAt": 1, "dependents": 0, "reportCount": 0,
                "outstandingExecution": false, "actorSessionId": "ses_coord"
            }))
            .unwrap(),
        ];
        let mut actors = HashSet::new();
        actors.insert("ses_worker".to_owned());
        actors.insert("ses_coord".to_owned());
        let state = Harness {
            rows: Rc::new(TaskRows::new(tasks)),
            actors: Rc::new(actors),
            opened_reader: Vec::new(),
            opened_conversation: Vec::new(),
        };
        let mut rt = Runtime::new(
            state,
            |s, _| {
                crate::strings::with_locale("en", || {
                    let on_reader: TaskOpen<Harness> = Rc::new(|h, id, key, _| {
                        h.opened_reader.push((id, key));
                    });
                    let on_conv: OpenTask<Harness> = Rc::new(|h, session_id, _| {
                        h.opened_conversation.push(session_id);
                    });
                    col()
                        .full_width()
                        .full_height()
                        .scroll(ScrollSpec {
                            stick_bottom: false,
                        })
                        .child(s.rows.view_with_open(
                            Some("tsk-worker".to_owned()),
                            Some(on_reader),
                            Some(("ses_coord".to_owned(), s.actors.clone(), on_conv)),
                        ))
                })
            },
            (360.0, 480.0),
            Env::new(false, 1.0),
        );
        for _ in 0..4 {
            rt.frame(1.0 / 60.0);
        }
        let (ex, ey) = rt.find("mission-task-eye-tsk-worker").unwrap();
        let (ox, oy) = rt.find("mission-task-open-tsk-worker").unwrap();
        assert!(rt.find("mission-task-eye-tsk-coord").is_some());
        assert!(rt.find("mission-task-open-tsk-coord").is_none());
        let elements = rt.elements();
        let eye_el = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("mission-task-eye-tsk-worker"))
            .unwrap();
        let open_el = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("mission-task-open-tsk-worker"))
            .unwrap();
        assert!(
            open_el.rect[2] <= 36.0 && open_el.rect[3] <= 36.0,
            "task open conversation action must be a compact icon button: {:?}",
            open_el.rect
        );
        assert!(
            (eye_el.rect[1] - open_el.rect[1]).abs() <= 4.0 && eye_el.rect[0] < open_el.rect[0],
            "task conversation icon must sit inline after the reader eye icon: eye={:?} open={:?}",
            eye_el.rect,
            open_el.rect
        );
        assert!(
            elements.iter().any(|el| el.role == "status"),
            "task row must render its status as a badge"
        );

        rt.pointer_down(ex, ey);
        rt.pointer_up(ex, ey);
        rt.frame(1.0 / 60.0);
        rt.pointer_down(ox, oy);
        rt.pointer_up(ox, oy);
        rt.frame(1.0 / 60.0);
        assert_eq!(
            rt.state.opened_reader,
            vec![("tsk-worker".to_owned(), "task-worker".to_owned())]
        );
        assert_eq!(rt.state.opened_conversation, vec!["ses_worker".to_owned()]);
    }

    #[test]
    fn task_row_expands_and_collapses_inline_report_excerpt_and_resolves_roles() {
        struct Harness {
            rows: Rc<TaskRows>,
            expanded: HashSet<String>,
            opened_reader: Vec<(String, String)>,
        }
        let task: Task = serde_json::from_value(json!({
            "id": "tsk-1", "key": "task-1", "title": "Implement parser",
            "role": "developer", "status": "completed", "blockedBy": [], "order": 0,
            "createdAt": 1, "updatedAt": 2, "dependents": 0,
            "reportCount": 1, "outstandingExecution": false,
            "report": {
                "id": "rep-1", "taskKey": "task-1", "sessionId": "ses_dev",
                "outcome": "completed", "createdAt": 2,
                "excerpt": "Parser handles UTF-8 boundaries cleanly."
            }
        }))
        .unwrap();
        let harness = Harness {
            rows: Rc::new(TaskRows::new(vec![task])),
            expanded: HashSet::new(),
            opened_reader: Vec::new(),
        };
        let mut rt = Runtime::new(
            harness,
            |s, _| {
                crate::strings::with_locale("en", || {
                    let on_open: TaskOpen<Harness> = Rc::new(|h, id, key, _| {
                        h.opened_reader.push((id, key));
                    });
                    let on_toggle: ToggleExpand<Harness> = Rc::new(|h, id, _| {
                        if !h.expanded.remove(&id) {
                            h.expanded.insert(id);
                        }
                    });
                    col()
                        .full_width()
                        .full_height()
                        .scroll(ScrollSpec {
                            stick_bottom: false,
                        })
                        .child(s.rows.view_with_expandable(
                            None,
                            Some(on_open),
                            None,
                            Some(Rc::new(s.expanded.clone())),
                            Some(on_toggle),
                            None,
                        ))
                })
            },
            (360.0, 480.0),
            Env::new(true, 1.0),
        );
        for _ in 0..4 {
            rt.frame(1.0 / 60.0);
        }
        assert!(rt.accessibility_json().to_string().contains("Developer"));
        assert!(rt.find("mission-task-preview-tsk-1").is_none());
        let (x, y) = rt.find("mission-task-expand-tsk-1").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);
        assert!(rt.find("mission-task-preview-tsk-1").is_some());
        assert!(
            rt.accessibility_json()
                .to_string()
                .contains("Parser handles UTF-8 boundaries cleanly.")
        );
        let (dx, dy) = rt.find("mission-task-preview-open-tsk-1").unwrap();
        rt.pointer_down(dx, dy);
        rt.pointer_up(dx, dy);
        rt.frame(0.02);
        assert_eq!(
            rt.state.opened_reader,
            vec![("tsk-1".to_owned(), "task-1".to_owned())]
        );
    }
}
