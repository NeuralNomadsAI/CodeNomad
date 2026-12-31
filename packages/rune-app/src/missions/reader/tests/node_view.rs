use super::{header_with, header_with_reports, spawn_http, task_and_report, text_reply};
use crate::{
    files::test_http::wait,
    missions::{
        directory::Panel,
        reader::ReaderTarget,
        task_seen::{Acknowledgement, TaskSeen},
    },
    platform::reads::Reads,
    test_ui::find_node,
};
use codenomad_client::{
    Wake, bounded,
    missions::{Status, Summary},
};
use rune::{Env, Key, KeyEvent, Mods, Runtime, edit::TextEdit};
use rune_theme_codenomad::missions::workflow::{WorkflowNodeKind, workflow_node_key};
use serde_json::json;
use std::{
    ops::{Deref, DerefMut},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

pub(super) struct TestState {
    panel: Panel,
    fallback: TextEdit,
}

impl Deref for TestState {
    type Target = Panel;

    fn deref(&self) -> &Self::Target {
        &self.panel
    }
}

impl DerefMut for TestState {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.panel
    }
}

pub(super) fn node_key(id: &str) -> String {
    workflow_node_key("mission-workflow-graph", id)
}

pub(super) fn press(rt: &mut Runtime<TestState>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} is not shown"));
    crate::strings::with_locale("en", || {
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        for _ in 0..4 {
            rt.frame(1.0 / 60.0);
        }
    });
}

pub(super) fn runtime(panel: Panel) -> Runtime<TestState> {
    Runtime::new(
        TestState {
            panel,
            fallback: TextEdit::new(""),
        },
        |s, _| {
            crate::strings::with_locale("en", || {
                crate::missions::reader_view(
                    &s.panel,
                    |s: &mut TestState| (Some(&mut s.panel), &mut s.fallback),
                    |s: &mut TestState, _| {
                        s.panel.close_reader();
                    },
                )
            })
        },
        (1100.0, 720.0),
        Env::new(true, 1.0),
    )
}

#[test]
fn node_view_opens_drawer_reopens_after_close_and_activates_full_task_page() {
    crate::platform::block_on(async {
        let backend = spawn_http(|_| (404, json!({}))).await;
        let mut panel = Panel::new(
            backend,
            Some("project".into()),
            Reads::default(),
            Arc::new(|| {}),
        );
        let (find, _) = task_and_report(
            "tsk_a",
            "find",
            "Find the cause",
            "completed",
            "completed",
            &[],
            0,
        );
        let (fix, _) = task_and_report(
            "tsk_b",
            "fix",
            "Fix it",
            "failed",
            "failed",
            &["find", "gone"],
            1,
        );
        panel.detail.observe("msn_1", 5);
        panel.detail.snapshot = Some(header_with("msn_1", 5, json!({}), vec![find, fix]));
        panel.selected = Some("msn_1".into());
        panel.reader.open_overview("msn_1".into());
        let mut rt = runtime(panel);
        rt.frame(0.0);
        assert!(rt.find(&node_key("step:find")).is_none());

        press(&mut rt, "mission-reader-mode-1");
        rt.update(|p, tx| {
            crate::strings::with_locale("en", || {
                p.sync_workflow_now();
                p.reader.workflow.graph_mut().fit_graph(tx);
            });
        });
        for _ in 0..4 {
            rt.frame(1.0 / 60.0);
        }
        let (_, root_y) = rt.find(&node_key("root")).expect("root node");
        let (_, above) = rt.find(&node_key("step:find")).expect("find node");
        let (_, below) = rt.find(&node_key("step:fix")).expect("fix node");
        assert!(root_y < above && above < below);

        press(&mut rt, &node_key("step:fix"));
        assert!(rt.state.reader.is_overview_open("msn_1"));
        let drawer = rt.accessibility_json().to_string();
        assert!(rt.find("mission-workflow-drawer").is_some());
        assert!(drawer.contains("Fix it") && drawer.contains("Failed"));

        press(&mut rt, "mission-workflow-drawer-close");
        assert!(rt.find("mission-workflow-drawer").is_none());
        assert_eq!(rt.state.reader.workflow.graph.selected_node(), None);

        press(&mut rt, &node_key("step:fix"));
        assert!(rt.find("mission-workflow-drawer").is_some());

        crate::strings::with_locale("en", || {
            rt.key(KeyEvent {
                key: Key::Enter,
                mods: Mods::NONE,
            });
            for _ in 0..4 {
                rt.frame(1.0 / 60.0);
            }
        });
        assert!(matches!(
            rt.state.reader.target(),
            Some(ReaderTarget::Task { task_id, .. }) if task_id == "tsk_b"
        ));

        press(&mut rt, "mission-reader-nodes");
        assert!(rt.state.reader.is_overview_open("msn_1"));
        assert!(rt.find(&node_key("step:fix")).is_some());

        rt.state.detail.failed = true;
        rt.update(|_, _| {});
        for _ in 0..10 {
            rt.frame(1.0 / 60.0);
        }
        assert!(rt.find(&node_key("step:fix")).is_some());
        press(&mut rt, "mission-reader-detail-retry");
        assert!(rt.state.reader.is_overview_open("msn_1"));

        press(&mut rt, "mission-reader-mode-0");
        assert!(rt.find(&node_key("step:fix")).is_none());
    });
}

#[test]
fn retired_completed_node_shows_retired_in_drawer_and_preserves_frozen_assignment() {
    crate::platform::block_on(async {
        let unrec_requests = Arc::new(AtomicUsize::new(0));
        let unrec_c = unrec_requests.clone();
        let backend = spawn_http(move |params| {
            let field = params.get("field").map(String::as_str).unwrap_or_default();
            let step = params.get("step").map(String::as_str);
            if field == "assignment" && step == Some("unrec") {
                unrec_c.fetch_add(1, Ordering::SeqCst);
            }
            if field == "assignment" && step == Some("old") {
                return text_reply(5, "Frozen prompt!");
            }
            (404, json!({}))
        })
        .await;
        let (wake_tx, wake_rx) = bounded(64);
        let wake: Wake = Arc::new(move || {
            let _ = wake_tx.try_send(());
        });
        let mut panel = Panel::new(backend, Some("project".into()), Reads::default(), wake);
        let old_report = json!({
            "id": "rep_old",
            "taskKey": "old",
            "sessionId": "ses_old",
            "outcome": "completed",
            "excerpt": "Initial check passed",
            "createdAt": 2
        });
        let old_task = serde_json::from_value(json!({
            "id": "tsk_old",
            "key": "old",
            "title": "Initial check",
            "role": "specialist",
            "status": "completed",
            "retired": true,
            "assignmentState": "delivered",
            "bodies": { "assignment": { "characters": 14 } },
            "blockedBy": [],
            "order": 0,
            "createdAt": 1,
            "updatedAt": 2,
            "dependents": 0,
            "reportCount": 1,
            "outstandingExecution": false,
            "report": old_report
        }))
        .unwrap();
        let unrec_task = serde_json::from_value(json!({
            "id": "tsk_unrec",
            "key": "unrec",
            "title": "Legacy check",
            "role": "specialist",
            "status": "completed",
            "retired": false,
            "assignmentState": "unrecorded",
            "blockedBy": [],
            "order": 1,
            "createdAt": 1,
            "updatedAt": 2,
            "dependents": 0,
            "reportCount": 0,
            "outstandingExecution": false
        }))
        .unwrap();
        panel.detail.observe("msn_1", 5);
        panel.detail.snapshot = Some(header_with_reports(
            "msn_1",
            5,
            json!({}),
            vec![old_task, unrec_task],
            vec![serde_json::from_value(old_report).unwrap()],
        ));
        panel.selected = Some("msn_1".into());
        panel.reader.open_overview("msn_1".into());
        let mut rt = runtime(panel);
        rt.frame(0.0);
        press(&mut rt, "mission-reader-mode-1");
        press(&mut rt, &node_key("step:old"));
        let drawer = find_node(&rt.accessibility_json(), "mission-workflow-drawer")
            .expect("drawer")
            .to_string();
        assert!(
            drawer.contains("Done")
                && drawer.contains("Retired")
                && drawer.contains("Initial check passed"),
            "drawer={drawer}"
        );
        press(&mut rt, "mission-reader-toggle-task-assignment");
        wait(async {
            loop {
                rt.update(|p, _| {
                    crate::strings::with_locale("en", || {
                        p.poll();
                    });
                });
                rt.frame(0.0);
                if rt
                    .accessibility_json()
                    .to_string()
                    .contains("Frozen prompt!")
                {
                    break;
                }
                wake_rx.recv().await.unwrap();
            }
        })
        .await;

        press(&mut rt, &node_key("step:unrec"));
        assert!(!rt.state.reader.is_disclosure_open("task-assignment"));
        press(&mut rt, "mission-reader-toggle-task-assignment");
        assert!(rt.state.reader.is_disclosure_open("task-assignment"));
        for _ in 0..4 {
            rt.update(|p, _| {
                crate::strings::with_locale("en", || {
                    p.poll();
                });
            });
            rt.frame(1.0 / 60.0);
        }
        assert_eq!(unrec_requests.load(Ordering::SeqCst), 0);
        assert!(rt.accessibility_json().to_string().contains("Not recorded"));
    });
}

#[test]
fn loop_rows_open_exact_passage_and_switch_expands_rounds() {
    crate::platform::block_on(async {
        let backend = spawn_http(|_| (404, json!({}))).await;
        let mut panel = Panel::new(
            backend,
            Some("project".into()),
            Reads::default(),
            Arc::new(|| {}),
        );
        let r1 = serde_json::from_value(json!({
            "id": "tsk_r1", "key": "rev1", "title": "Rev 1", "role": "specialist",
            "status": "completed", "retired": true, "verdict": "changes-required",
            "stage": "review", "round": 1, "blockedBy": [], "order": 0,
            "createdAt": 1, "updatedAt": 2, "dependents": 0, "reportCount": 0,
            "outstandingExecution": false
        }))
        .unwrap();
        let r2 = serde_json::from_value(json!({
            "id": "tsk_r2", "key": "rev2", "title": "Rev 2", "role": "specialist",
            "status": "dispatching", "stage": "review", "round": 2,
            "blockedBy": [], "order": 1, "createdAt": 1, "updatedAt": 3,
            "dependents": 0, "reportCount": 0, "outstandingExecution": true
        }))
        .unwrap();
        panel.detail.observe("msn_1", 5);
        panel.detail.snapshot = Some(header_with("msn_1", 5, json!({}), vec![r1, r2]));
        panel.selected = Some("msn_1".into());
        panel.reader.open_overview("msn_1".into());
        let mut rt = runtime(panel);
        rt.frame(0.0);
        press(&mut rt, "mission-reader-mode-1");
        press(&mut rt, "workflow-loop-step-step:rev1");
        let drawer = find_node(&rt.accessibility_json(), "mission-workflow-drawer")
            .expect("drawer")
            .to_string();
        assert!(
            drawer.contains("Rev 1") && drawer.contains("changes-required"),
            "drawer={drawer}"
        );

        rt.update(|p, _| {
            crate::strings::with_locale("en", || {
                let snap = p.detail.snapshot.take().expect("snapshot");
                assert!(p.reader.workflow.select_node_id(None, &snap));
                p.detail.snapshot = Some(snap);
                p.reader.workflow.graph_mut().select_node(None);
                p.reader.clear_disclosures();
                p.sync_workflow_now();
            });
        });
        for _ in 0..4 {
            rt.frame(1.0 / 60.0);
        }
        assert!(rt.find("mission-workflow-drawer").is_none());

        press(&mut rt, "mission-workflow-loop-mode-1");
        assert!(rt.find("workflow-loop-step-step:rev1").is_none());
        assert!(rt.find(&node_key("step:rev1")).is_some());
        assert!(rt.find(&node_key("step:rev2")).is_some());
    });
}

#[test]
fn sub_mission_expands_inline_and_navigates_with_breadcrumbs() {
    crate::platform::block_on(async {
        let backend = spawn_http(|_| {
            (
                200,
                json!({
                    "projectID": "project",
                    "directory": "/fixture",
                    "mission": {
                        "id": "msn_child",
                        "parentID": "msn_1",
                        "title": "Child mission",
                        "excerpt": "Child objective",
                        "status": "running",
                        "scheduled": false,
                        "open": true,
                        "lastOutcome": null,
                        "sessionID": "ses_child",
                        "revision": 3,
                        "updatedAt": 2,
                        "template": "custom",
                        "projectCanonical": "/fixture",
                        "texts": {},
                        "schedules": [],
                        "control": null,
                        "plan": [{
                            "id": "inner",
                            "key": "inner",
                            "kind": "task",
                            "title": "Inner step",
                            "role": "specialist",
                            "status": "ready",
                            "blockedBy": [],
                            "createdAt": 1,
                            "updatedAt": 2,
                            "texts": {},
                            "results": []
                        }]
                    }
                }),
            )
        })
        .await;
        let (wake_tx, wake_rx) = bounded(64);
        let wake: Wake = Arc::new(move || {
            let _ = wake_tx.try_send(());
        });
        let mut panel = Panel::new(backend, Some("project".into()), Reads::default(), wake);
        let sub = serde_json::from_value(json!({
            "id": "tsk_sub", "key": "sub", "title": "Child mission",
            "kind": "mission", "childMissionID": "msn_child",
            "role": "coordinator", "status": "dispatching",
            "blockedBy": [], "order": 0, "createdAt": 1, "updatedAt": 2,
            "dependents": 0, "reportCount": 0, "outstandingExecution": true
        }))
        .unwrap();
        panel.summaries = vec![
            Summary {
                id: "msn_1".into(),
                parent_id: None,
                title: Some("Parent mission".into()),
                objective: "Parent".into(),
                status: Status::Active,
                run_state: None,
                coordinator_session_id: "ses_coord".into(),
                updated_at: 1.0,
                revision: 5,
                finish_sequence: None,
                task_count: Some(1),
            },
            Summary {
                id: "msn_child".into(),
                parent_id: Some("msn_1".into()),
                title: Some("Child mission".into()),
                objective: "Child".into(),
                status: Status::Active,
                run_state: None,
                coordinator_session_id: "ses_child".into(),
                updated_at: 2.0,
                revision: 3,
                finish_sequence: None,
                task_count: Some(1),
            },
        ];
        panel.detail.observe("msn_1", 5);
        panel.detail.snapshot = Some(header_with("msn_1", 5, json!({}), vec![sub]));
        panel.selected = Some("msn_1".into());
        panel.reader.open_overview("msn_1".into());
        let mut rt = runtime(panel);
        rt.frame(0.0);
        press(&mut rt, "mission-reader-mode-1");
        press(&mut rt, "workflow-sub-expand-step:sub");
        wait(async {
            loop {
                rt.update(|p, _| {
                    crate::strings::with_locale("en", || {
                        p.poll();
                    });
                });
                rt.frame(0.0);
                if rt.find(&node_key("sub:msn_child:step:inner")).is_some() {
                    break;
                }
                wake_rx.recv().await.unwrap();
            }
        })
        .await;

        press(&mut rt, "workflow-sub-open-step:sub");
        assert_eq!(rt.state.selected.as_deref(), Some("msn_child"));
    });
}

#[test]
fn workflow_selection_skips_rebuild_acknowledges_completed_tasks_and_returns_focus() {
    crate::platform::block_on(async {
        let backend = spawn_http(|_| (404, json!({}))).await;
        let mut panel = Panel::new(
            backend,
            Some("project".into()),
            Reads::default(),
            Arc::new(|| {}),
        );
        let mk = |id: &str,
                  key: &str,
                  title: &str,
                  status: &str,
                  retired: bool,
                  blocked_by: &[&str],
                  stage: Option<&str>,
                  round: Option<u32>,
                  order: usize,
                  updated_at: u64,
                  outstanding: bool| {
            let mut val = json!({
                "id": id,
                "key": key,
                "title": title,
                "role": "specialist",
                "status": status,
                "retired": retired,
                "blockedBy": blocked_by,
                "order": order,
                "createdAt": 1,
                "updatedAt": updated_at,
                "dependents": 0,
                "reportCount": 0,
                "outstandingExecution": outstanding
            });
            if let Some(s) = stage {
                val["stage"] = json!(s);
            }
            if let Some(r) = round {
                val["round"] = json!(r);
            }
            serde_json::from_value(val).unwrap()
        };
        let done = mk(
            "tsk_done",
            "done",
            "Done task",
            "completed",
            false,
            &[],
            None,
            None,
            0,
            10,
            false,
        );
        let fail = mk(
            "tsk_fail",
            "fail",
            "Failed task",
            "failed",
            false,
            &["done"],
            None,
            None,
            1,
            11,
            false,
        );
        let ret = mk(
            "tsk_ret",
            "ret",
            "Retired task",
            "completed",
            true,
            &["fail"],
            None,
            None,
            2,
            12,
            false,
        );
        let l1 = mk(
            "tsk_l1",
            "l1",
            "Rev 1",
            "completed",
            false,
            &["ret"],
            Some("review"),
            Some(1),
            3,
            13,
            false,
        );
        let l2 = mk(
            "tsk_l2",
            "l2",
            "Rev 2",
            "dispatching",
            false,
            &["ret"],
            Some("review"),
            Some(2),
            4,
            14,
            true,
        );

        // Without a starting point, as the first load sets it, every task counts as seen.
        panel.task_seen.apply(&Acknowledgement::Seed(0.0));
        panel.detail.observe("msn_1", 5);
        panel.detail.snapshot = Some(header_with(
            "msn_1",
            5,
            json!({}),
            vec![done, fail, ret, l1, l2],
        ));
        panel.selected = Some("msn_1".into());
        panel.reader.open_overview("msn_1".into());
        let mut rt = runtime(panel);
        rt.frame(0.0);

        press(&mut rt, "mission-reader-mode-1");
        rt.update(|p, tx| {
            crate::strings::with_locale("en", || {
                p.sync_workflow_now();
                p.reader.workflow.graph_mut().fit_graph(tx);
            });
        });
        crate::strings::with_locale("en", || {
            for _ in 0..4 {
                rt.frame(1.0 / 60.0);
            }
        });
        let initial_rebuilds = rt.state.reader.workflow.scene_rebuilds;
        assert!(initial_rebuilds >= 1);

        let loop_row_selected = |p: &Panel, step_id: &str| {
            p.reader.workflow.cached_scene.nodes.iter().find_map(|n| {
                if let WorkflowNodeKind::CollapsedLoop { rows, .. } = &n.kind {
                    rows.iter()
                        .find(|r| r.step_id == step_id)
                        .map(|r| r.selected)
                } else {
                    None
                }
            })
        };

        for target in [
            node_key("root"),
            node_key("step:done"),
            node_key("step:fail"),
            node_key("step:ret"),
            "workflow-loop-step-step:l1".to_owned(),
        ] {
            press(&mut rt, &target);
            rt.update(|p, _| {
                crate::strings::with_locale("en", || {
                    p.poll();
                    p.sync_workflow_now();
                });
            });
            crate::strings::with_locale("en", || {
                rt.frame(1.0 / 60.0);
            });
            assert_eq!(
                rt.state.reader.workflow.scene_rebuilds, initial_rebuilds,
                "unexpected rebuild after selecting {target}"
            );
        }
        assert_eq!(loop_row_selected(&rt.state, "step:l1"), Some(true));
        assert_eq!(loop_row_selected(&rt.state, "step:l2"), Some(false));

        press(&mut rt, "mission-workflow-drawer-close");
        rt.update(|p, _| {
            crate::strings::with_locale("en", || {
                p.poll();
                p.sync_workflow_now();
            });
        });
        assert_eq!(rt.state.reader.workflow.scene_rebuilds, initial_rebuilds);
        assert_eq!(loop_row_selected(&rt.state, "step:l1"), Some(false));
        assert_eq!(loop_row_selected(&rt.state, "step:l2"), Some(false));

        let mut writes = Vec::new();
        rt.state
            .sync_task_seen(&mut TaskSeen::default(), &mut writes);
        let acks: Vec<(&str, &str, u64)> = writes
            .iter()
            .filter_map(|w| match w {
                Acknowledgement::Task { mission, task, at } => {
                    Some((mission.as_str(), task.as_str(), *at))
                }
                _ => None,
            })
            .collect();
        assert!(acks.contains(&("msn_1", "tsk_done", 10)), "acks={acks:?}");
        assert!(acks.contains(&("msn_1", "tsk_l1", 13)), "acks={acks:?}");
        assert!(!acks.iter().any(|(_, id, _)| *id == "tsk_fail"));
        assert!(!acks.iter().any(|(_, id, _)| *id == "tsk_ret"));
        assert!(!acks.iter().any(|(_, id, _)| *id == "tsk_l2"));

        rt.update(|p, _| {
            p.select_task("msn_1", "tsk_done", "done");
        });
        crate::strings::with_locale("en", || {
            rt.frame(1.0 / 60.0);
        });
        assert!(matches!(
            rt.state.reader.target(),
            Some(ReaderTarget::Task { task_id, .. }) if task_id == "tsk_done"
        ));
        rt.update(|_, tx| tx.focus("mission-reader-nodes", true));
        crate::strings::with_locale("en", || {
            rt.frame(1.0 / 60.0);
            rt.key(KeyEvent {
                key: Key::Enter,
                mods: Mods::NONE,
            });
            for _ in 0..4 {
                rt.frame(1.0 / 60.0);
            }
        });
        assert!(rt.state.reader.is_overview_open("msn_1"));
        assert!(rt.state.reader.is_graph_open());
        let mut focused = None;
        rt.update(|_, tx| focused = tx.focused().map(str::to_owned));
        assert_eq!(focused.as_deref(), Some("mission-reader-mode-1"));
    });
}
