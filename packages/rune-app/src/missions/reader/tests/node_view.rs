use super::{header_with, spawn_http, task_and_report};
use crate::{
    missions::{directory::Panel, reader::ReaderTarget},
    platform::reads::Reads,
    test_ui::find_node,
};
use rune::{Env, Runtime};
use serde_json::json;
use std::sync::Arc;

fn press(rt: &mut Runtime<Panel>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} is not shown"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
}

#[test]
fn a_node_opens_its_task_and_the_switch_returns_to_the_nodes() {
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
        let mut rt = Runtime::new(
            panel,
            |p, _| {
                crate::strings::with_locale("en", || {
                    crate::missions::reader_view(
                        p,
                        |p: &mut Panel| Some(p),
                        |p: &mut Panel, _| {
                            p.close_reader();
                        },
                    )
                })
            },
            (900.0, 600.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        assert!(rt.find("mission-node-tsk_a").is_none());

        press(&mut rt, "mission-reader-mode-1");
        let tree = rt.accessibility_json();
        let node = find_node(&tree, "mission-node-tsk_b").expect("one node per task");
        assert_eq!(node["name"], "Fix it");
        let described = node["description"].as_str().unwrap();
        assert!(described.contains("Failed"), "{described}");
        assert!(described.contains("Find the cause, gone"), "{described}");
        let (_, above) = rt.find("mission-node-tsk_a").unwrap();
        let (_, below) = rt.find("mission-node-tsk_b").unwrap();
        assert!(above < below);

        press(&mut rt, "mission-node-tsk_b");
        assert!(matches!(
            rt.state.reader.target(),
            Some(ReaderTarget::Task { task_id, .. }) if task_id == "tsk_b"
        ));
        assert!(rt.find("mission-node-tsk_b").is_none());

        press(&mut rt, "mission-reader-nodes");
        assert!(rt.state.reader.is_overview_open("msn_1"));
        assert!(rt.find("mission-node-tsk_b").is_some());

        rt.state.detail.failed = true;
        rt.update(|_, _| {});
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
        assert!(rt.find("mission-node-tsk_b").is_some());
        press(&mut rt, "mission-reader-detail-retry");
        assert!(rt.state.reader.is_overview_open("msn_1"));

        press(&mut rt, "mission-reader-mode-0");
        assert!(rt.find("mission-node-tsk_b").is_none());
        assert!(rt.state.reader.is_overview_open("msn_1"));
    });
}

#[test]
fn retired_completed_node_is_marked_retired_and_still_opens_its_result() {
    crate::platform::block_on(async {
        let backend = spawn_http(|_| (404, json!({}))).await;
        let mut panel = Panel::new(
            backend,
            Some("project".into()),
            Reads::default(),
            Arc::new(|| {}),
        );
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
        let (now_task, now_report) = task_and_report(
            "tsk_now",
            "now",
            "Final check",
            "completed",
            "completed",
            &[],
            1,
        );
        panel.detail.observe("msn_1", 5);
        panel.detail.snapshot = Some(super::header_with_reports(
            "msn_1",
            5,
            json!({}),
            vec![old_task, now_task],
            vec![serde_json::from_value(old_report).unwrap(), now_report],
        ));
        panel.selected = Some("msn_1".into());
        panel.reader.open_overview("msn_1".into());
        let mut rt = Runtime::new(
            panel,
            |p, _| {
                crate::strings::with_locale("en", || {
                    crate::missions::reader_view(
                        p,
                        |p: &mut Panel| Some(p),
                        |p: &mut Panel, _| {
                            p.close_reader();
                        },
                    )
                })
            },
            (900.0, 600.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        press(&mut rt, "mission-reader-mode-1");
        let tree = rt.accessibility_json();
        let old_desc = find_node(&tree, "mission-node-tsk_old")
            .expect("retired node")
            .get("description")
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        assert!(
            old_desc.contains("Done") && old_desc.contains("Retired"),
            "old_desc={old_desc}"
        );
        let now_desc = find_node(&tree, "mission-node-tsk_now")
            .expect("active node")
            .get("description")
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        assert!(
            now_desc.contains("Done") && !now_desc.contains("Retired"),
            "now_desc={now_desc}"
        );

        press(&mut rt, "mission-node-tsk_old");
        assert!(matches!(
            rt.state.reader.target(),
            Some(ReaderTarget::Task { task_id, .. }) if task_id == "tsk_old"
        ));
        let task_tree = rt.accessibility_json();
        let info = find_node(&task_tree, "mission-reader-info")
            .expect("reader info")
            .to_string();
        assert!(
            info.contains("Done") && info.contains("Retired"),
            "info={info}"
        );
        assert!(
            task_tree.to_string().contains("Initial check passed"),
            "task_tree={task_tree}"
        );
    });
}
