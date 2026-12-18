use super::graph::{
    GraphNodeState, RailLayout, build_rail_layout, classify_row_state, omitted_text,
};
#[cfg(test)]
use super::observation::Observation;
use crate::strings::{locale, t};
#[cfg(test)]
use codenomad_client::missions::MapHeader;
use codenomad_client::{
    history::valid_id,
    missions::{ActorState, Task},
};
use rune::{El, Tx};
use rune_theme_codenomad::{catalogue, layout, missions as mtheme};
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

pub(super) type TaskSelect<S> = Rc<dyn Fn(&mut S, String, String, &mut Tx)>;

pub(super) struct TaskMarks<S> {
    pub mission: String,
    pub seen: super::TaskSeen,
    pub acknowledge: TaskSelect<S>,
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

#[derive(Clone)]
pub(super) struct TaskRows {
    rows: Vec<Rc<Task>>,
    keys: HashMap<String, usize>,
    ids: HashMap<String, usize>,
    // Only the tree and its rail see unverified rows from the previous window.
    display: Option<Vec<Rc<Task>>>,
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
        // A later run can reuse the key while the selected ID is off page or gone.
        if id.is_empty() {
            return self.find_by_key(key);
        }
        self.ids.get(id).map(|&i| self.rows[i].as_ref())
    }

    pub fn find_by_key(&self, key: &str) -> Option<&Task> {
        self.keys.get(key).map(|&i| self.rows[i].as_ref())
    }

    pub fn iter(&self) -> impl Iterator<Item = &Task> {
        self.rows.iter().map(Rc::as_ref)
    }

    pub fn displayed(&self) -> &[Rc<Task>] {
        self.display.as_deref().unwrap_or(&self.rows)
    }

    #[cfg(test)]
    pub fn new(tasks: Vec<Task>) -> Self {
        Self::refreshed(tasks, None, 0)
    }

    pub fn refreshed(mut tasks: Vec<Task>, previous: Option<&Self>, total: u64) -> Self {
        tasks.sort_unstable_by_key(|task| task.order);
        let display = previous
            .filter(|_| (tasks.len() as u64) < total)
            .map(|old| {
                old.displayed()
                    .iter()
                    .filter(|task| task.order < total)
                    .cloned()
                    .collect()
            });
        let mut own = Self {
            rows: tasks.into_iter().map(Rc::new).collect(),
            keys: HashMap::new(),
            ids: HashMap::new(),
            display,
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
        if let Some(display) = &mut self.display {
            display.retain(|task| {
                !self.keys.contains_key(&task.key)
                    && !self.ids.contains_key(&task.id)
                    && self
                        .rows
                        .binary_search_by_key(&task.order, |row| row.order)
                        .is_err()
            });
            if !display.is_empty() {
                display.extend(self.rows.iter().cloned());
                display.sort_unstable_by_key(|task| task.order);
                let keys = display
                    .iter()
                    .enumerate()
                    .map(|(i, task)| (task.key.clone(), i))
                    .collect();
                self.rail = Rc::new(build_rail_layout(display, &keys));
                return;
            }
            self.display = None;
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

    #[cfg(test)]
    pub fn view<S: 'static>(self: &Rc<Self>) -> El {
        self.view_tasks::<S>(None, None, None, None, Rc::default())
    }

    #[cfg(test)]
    pub fn view_tasks<S: 'static>(
        self: &Rc<Self>,
        selected_task_id: Option<String>,
        on_select: Option<TaskSelect<S>>,
        actor_states: Option<(String, Rc<HashMap<String, ActorState>>)>,
        marks: Option<TaskMarks<S>>,
        asked_tasks: Rc<HashSet<String>>,
    ) -> El {
        self.view_tasks_in_tree(
            selected_task_id,
            on_select,
            actor_states,
            marks,
            asked_tasks,
            &HashSet::new(),
        )
    }

    pub fn view_tasks_in_tree<S: 'static>(
        self: &Rc<Self>,
        selected_task_id: Option<String>,
        on_select: Option<TaskSelect<S>>,
        actor_states: Option<(String, Rc<HashMap<String, ActorState>>)>,
        marks: Option<TaskMarks<S>>,
        asked_tasks: Rc<HashSet<String>>,
        mounted_child_missions: &HashSet<String>,
    ) -> El {
        let language = locale();
        let rtl = catalogue::direction(language) == "rtl";
        let visible_indices: Vec<usize> = self
            .displayed()
            .iter()
            .enumerate()
            .filter_map(|(index, task)| {
                let duplicate_child = task
                    .child_mission_id()
                    .is_some_and(|cid| mounted_child_missions.contains(cid))
                    && task.blocked_by.is_empty()
                    && task.dependents() == 0;
                (!duplicate_child).then_some(index)
            })
            .collect();
        // Keep ordinary task pages (<= 60 rows) in a direct flow column so intrinsic
        // row heights never collide with sibling mission rows inside the shared panel
        // scroller; keep virtual_rows for oversized plans (e.g. 2,400 tasks).
        let total_visible = visible_indices.len();
        if total_visible <= 60 {
            let mut list = mtheme::column()
                .role("tree")
                .label(t("missionsPanel.tasks"));
            for (visible_pos, index) in visible_indices.into_iter().enumerate() {
                let task = &self.displayed()[index];
                let row_el = crate::strings::with_locale(language, || {
                    self.row(
                        index,
                        Some((visible_pos + 1, total_visible)),
                        task,
                        selected_task_id.as_deref(),
                        on_select.as_ref(),
                        actor_states.as_ref(),
                        rtl,
                        marks.as_ref(),
                        asked_tasks.contains(&task.id),
                    )
                });
                list = list.child(row_el);
            }
            return list;
        }
        let indices = Rc::new(visible_indices);
        let key_indices = indices.clone();
        let keys = self.clone();
        let rows = self.clone();
        layout::transcript_rows(
            indices.len(),
            move |_: &S, i| {
                let id = &keys.displayed()[key_indices[i]].id;
                Cow::Owned(format!("mission-task-{id}"))
            },
            move |_: &S, i| {
                let index = indices[i];
                let task = &rows.displayed()[index];
                crate::strings::with_locale(language, || {
                    rows.row(
                        index,
                        Some((i + 1, indices.len())),
                        task,
                        selected_task_id.as_deref(),
                        on_select.as_ref(),
                        actor_states.as_ref(),
                        rtl,
                        marks.as_ref(),
                        asked_tasks.contains(&task.id),
                    )
                })
            },
        )
        .role("tree")
        .label(t("missionsPanel.tasks"))
    }

    #[allow(clippy::too_many_arguments)]
    fn row<S: 'static>(
        &self,
        index: usize,
        pos_in_set: Option<(usize, usize)>,
        task: &Task,
        selected_task_id: Option<&str>,
        on_select: Option<&TaskSelect<S>>,
        actor_states: Option<&(String, Rc<HashMap<String, ActorState>>)>,
        rtl: bool,
        marks: Option<&TaskMarks<S>>,
        asked: bool,
    ) -> El {
        let current = self.contains(&task.key);
        let actor_states = actor_states.filter(|_| current);
        let title = title(task);
        let coordinator = actor_states.map_or("", |(coordinator, _)| coordinator.as_str());
        let activities = actor_states.map(|(_, map)| map.as_ref());
        let node_state = classify_row_state(task, coordinator, activities, asked);
        let meta = node_state.meta();
        let selected = selected_task_id == Some(task.id.as_str());
        let lang = locale();
        let (omitted_deps, omitted_dependents) = self.rail.omitted_counts(index);
        let mut description = match omitted_text(lang, omitted_deps, omitted_dependents) {
            Some(note) => format!("{} · {note}", meta.label),
            None => meta.label.to_owned(),
        };
        if task.is_sub_mission() {
            description.push_str(" · ");
            description.push_str(t("missions.node.subMission"));
        }
        if asked {
            description.push_str(" · ");
            description.push_str(t("missionsPanel.task.answer"));
        }
        let rail = self.rail.row(index).map(|row_rail| {
            mtheme::task_rail_gutter(format!("mission-task-rail-{}", task.id), row_rail, rtl)
        });
        let id = task.id.clone();
        let key = task.key.clone();
        let unseen_mark = marks
            .filter(|marks| {
                node_state == GraphNodeState::Done
                    && !marks
                        .seen
                        .seen(&marks.mission, &id, task.updated_at() as f64)
            })
            .map(|marks| {
                let acknowledge = marks.acknowledge.clone();
                let (task_id, task_key) = (id.clone(), key.clone());
                mtheme::unseen_task_mark(
                    format!("mission-task-seen-{id}"),
                    t("sessionList.expand.markRead"),
                    move |s, tx| acknowledge(s, task_id.clone(), task_key.clone(), tx),
                )
            });
        let on_select = on_select.cloned();
        let row = mtheme::task_row(
            format!("mission-task-{}", task.id),
            format!("mission-task-select-{}", task.id),
            pos_in_set,
            selected,
            node_state == GraphNodeState::Retired,
            meta.glyph,
            meta.mark_tone,
            title,
            &description,
            rail,
            unseen_mark,
            move |s: &mut S, tx| {
                if let Some(cb) = &on_select {
                    cb(s, id.clone(), key.clone(), tx);
                }
            },
        );
        if current { row } else { row.inert() }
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
    use rune_theme_codenomad::layout::Layout;
    use serde_json::json;

    #[test]
    fn unseen_completion_can_be_marked_without_selecting_the_task() {
        struct Harness {
            rows: Rc<TaskRows>,
            seen: super::super::TaskSeen,
            selected: bool,
        }

        let make_task = |id: &str, status: &str, at: u64| {
            serde_json::from_value(json!({
                "id":id,"key":id,"title":id,"role":"specialist","status":status,
                "blockedBy":[],"order":at,"createdAt":1,"updatedAt":at,
                "dependents":0,"reportCount":0,"outstandingExecution":false
            }))
            .unwrap()
        };
        let previous = TaskRows::new(vec![make_task("tail", "completed", 13)]);
        let rows = Rc::new(TaskRows::refreshed(
            vec![
                make_task("old", "completed", 10),
                make_task("new", "completed", 11),
                make_task("working", "queued", 12),
            ],
            Some(&previous),
            14,
        ));
        let mut seen = super::super::TaskSeen::default();
        seen.seed(10.0);
        let mut rt = Runtime::new(
            Harness {
                rows,
                seen,
                selected: false,
            },
            |state, cx| {
                layout::render(cx, |_| {
                    crate::strings::with_locale("en", || {
                        state.rows.view_tasks(
                            None,
                            Some(Rc::new(|state: &mut Harness, _, _, _| {
                                state.selected = true;
                            })),
                            None,
                            Some(TaskMarks {
                                mission: "mission".into(),
                                seen: state.seen.clone(),
                                acknowledge: Rc::new(|state, id, key, tx| {
                                    assert_eq!(id, key);
                                    state.seen.apply(
                                        &super::super::task_seen::Acknowledgement::Task {
                                            mission: "mission".into(),
                                            task: id,
                                            at: 11,
                                        },
                                    );
                                    tx.instant();
                                }),
                            }),
                            Rc::default(),
                        )
                    })
                })
            },
            (340.0, 240.0),
            Env::new(false, 1.0),
        );
        rt.frame(0.0);
        assert!(rt.find("mission-task-seen-old").is_none());
        assert!(rt.find("mission-task-seen-working").is_none());
        for key in ["mission-task-seen-tail", "mission-task-select-tail"] {
            let (x, y) = rt.find(key).expect("the unread tail remains visible");
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(0.0);
            assert!(!rt.state.seen.seen("mission", "tail", 13.0));
            assert!(!rt.state.selected);
        }
        let (x, y) = rt.find("mission-task-seen-new").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.0);
        assert!(rt.state.seen.seen("mission", "new", 11.0));
        assert!(!rt.state.selected, "the checkmark must not select the row");
        assert!(rt.find("mission-task-seen-new").is_none());
        let (x, y) = rt.find("mission-task-select-new").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.0);
        assert!(rt.state.selected);
    }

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
        assert!(rt.find("mission-task-rail-tsk-0").is_some());
        assert!(rt.find("mission-task-tsk-2399").is_none());
        fn find_a11y<'a>(
            node: &'a rune::rune_json::Value,
            key: &str,
        ) -> Option<&'a rune::rune_json::Value> {
            if node["key"] == key {
                return Some(node);
            }
            node["children"]
                .as_array()?
                .iter()
                .find_map(|child| find_a11y(child, key))
        }
        let first_a11y = rt.accessibility_json();
        let first_task =
            find_a11y(&first_a11y, "mission-task-select-tsk-0").expect("first task treeitem");
        assert_eq!(first_task["role"], "tree-item");
        assert_eq!(first_task["level"], 1);
        assert_eq!(first_task["position"], 1);
        assert_eq!(first_task["setSize"], 2400);

        rt.update(|_, tx| tx.scroll_into_view("mission-task-tsk-2399"));
        for _ in 0..8 {
            rt.frame(1.0 / 60.0);
        }
        assert!(rt.find("mission-task-tsk-2399").is_some());
        assert!(rt.find("mission-task-tsk-0").is_none());
        let last_a11y = rt.accessibility_json();
        let last_task =
            find_a11y(&last_a11y, "mission-task-select-tsk-2399").expect("last task treeitem");
        assert_eq!(last_task["level"], 1);
        assert_eq!(last_task["position"], 2400);
        assert_eq!(last_task["setSize"], 2400);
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
    fn task_rows_have_no_per_row_controls_or_role_chips_and_select_on_click() {
        struct Harness {
            rows: Rc<TaskRows>,
            selected: Option<(String, String)>,
        }
        let tasks: Vec<Task> = vec![
            serde_json::from_value(json!({
                "id": "tsk-1", "key": "spec", "title": "Analyser le besoin",
                "role": "business-analyst", "status": "completed", "blockedBy": [], "order": 0,
                "createdAt": 1, "updatedAt": 2, "dependents": 1, "reportCount": 1,
                "outstandingExecution": false, "actorSessionId": "ses_worker",
                "report": {
                    "id": "rep-1", "taskKey": "spec", "sessionId": "ses_worker",
                    "outcome": "completed", "createdAt": 2,
                    "excerpt": "Spec ready."
                }
            }))
            .unwrap(),
            serde_json::from_value(json!({
                "id": "tsk-2", "key": "impl", "title": "Implement parser",
                "role": "developer", "status": "queued", "blockedBy": ["spec"], "order": 1,
                "createdAt": 1, "updatedAt": 2, "dependents": 0, "reportCount": 0,
                "outstandingExecution": false
            }))
            .unwrap(),
        ];
        let state = Harness {
            rows: Rc::new(TaskRows::new(tasks)),
            selected: None,
        };
        let mut rt = Runtime::new(
            state,
            |s, _| {
                crate::strings::with_locale("en", || {
                    let on_select: TaskSelect<Harness> = Rc::new(|h, id, key, _| {
                        h.selected = Some((id, key));
                    });
                    col()
                        .full_width()
                        .full_height()
                        .scroll(ScrollSpec {
                            stick_bottom: false,
                        })
                        .child(s.rows.view_tasks(
                            s.selected.as_ref().map(|(id, _)| id.clone()),
                            Some(on_select),
                            None,
                            None,
                            Rc::default(),
                        ))
                })
            },
            (360.0, 480.0),
            Env::new(true, 1.0),
        );
        for _ in 0..4 {
            rt.frame(1.0 / 60.0);
        }
        let elements = rt.elements();
        let a11y = rt.accessibility_json().to_string();
        // Zero per-row controls, zero role chips, zero status pills, zero inline previews.
        assert!(rt.find("mission-task-eye-tsk-1").is_none());
        assert!(rt.find("mission-task-open-tsk-1").is_none());
        assert!(rt.find("mission-task-expand-tsk-1").is_none());
        assert!(rt.find("mission-task-preview-tsk-1").is_none());
        assert!(
            !a11y.contains("Business analyst") && !a11y.contains("Developer"),
            "task rows must not render role chips: {a11y}"
        );
        assert!(
            !elements.iter().any(|el| el.role == "status"),
            "task rows must not render inline status pills"
        );
        assert!(rt.find("mission-task-rail-tsk-1").is_some());
        assert!(rt.find("mission-task-rail-tsk-2").is_some());

        let (x, y) = rt
            .find("mission-task-select-tsk-1")
            .expect("task select button");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
        assert_eq!(
            rt.state.selected,
            Some(("tsk-1".to_owned(), "spec".to_owned()))
        );
    }
}
