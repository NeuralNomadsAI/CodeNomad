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
