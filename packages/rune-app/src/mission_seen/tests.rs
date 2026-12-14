use super::*;

#[cfg(all(test, not(target_arch = "wasm32")))]
fn extend_client_state(seen: &mut SolidSeen, scope: &str, bytes: &[u8]) {
    crate::panel_layout::visit_layouts(bytes, |layout| {
        for (key, value) in layout {
            if let Some(value) = value.as_str() {
                seen.add(scope, key, value);
            }
        }
        false
    });
}

#[test]
fn reads_the_solid_first_observation_timestamp() {
    assert_eq!(parse_solid_baseline("m5d4ruo0"), Some(1_735_689_600_000));
    assert_eq!(parse_solid_baseline("+1"), None);
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn imports_solid_mission_watermarks_and_exact_task_versions() {
    let scope = solid_suffix(&json!([r"D:\Rune 📱", "project"]).to_string());
    assert_eq!(scope, "oua8oc"); // Solid hashes JavaScript UTF-16 code units.
    let mut solid = SolidSeen::default();
    extend_client_state(
        &mut solid,
        &scope,
        br#"{
          "version":3,"activeWindowId":"right",
          "windows":{
            "left":{"snapshot":{"layout":{
              "mission-tasks-seen-oua8oc-rtw25j":"p:mq1cjr"
            }}},
            "right":{"snapshot":{"layout":{
              "mission-tasks-seen-since-oua8oc":"a",
              "mission-tasks-seen-oua8oc-rtw25j":"k:lfqydsabc",
              "mission-tasks-seen-oua8oc-u4ylxv":"v:***",
              "mission-tasks-seen-zzzzzz-5ctfpu":"zz:"
            }}}
          }
        }"#,
    );
    extend_client_state(
        &mut solid,
        &scope,
        br#"{"layout":{"mission-tasks-seen-oua8oc-5ctfpu":"m:"}}"#,
    );
    let mut panel = TaskSeen::default();
    panel.seed(solid.baseline.unwrap() as f64);
    let import = Acknowledgement::ImportSolid(Arc::new(solid));
    assert!(panel.apply(&import));
    assert!(!panel.apply(&import));
    let mut projects = SeenProjects::new();
    apply_project(&mut projects, "project", 10, &[import]);
    let restored = &decode_projects(&encode_projects(&projects))["project"];
    assert!(restored.seen("msn-seen", "another-task", 20.0));
    assert!(!restored.seen("msn-seen", "another-task", 21.0));
    assert!(restored.seen("msn-seen", "task-1", 35.0));
    assert!(!restored.seen("msn-seen", "task-1", 36.0));
    assert!(!restored.seen("msn-seen", "task-2", 40.0));
    assert!(restored.seen("msn-other", "anything", 22.0));
    assert!(!restored.seen("msn-other", "task-1", 35.0));
    assert!(!restored.seen("msn-bad", "anything", 11.0));
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn import_of_a_new_page_preserves_its_marks_at_capacity() {
    let mark = SolidMissionSeen {
        order: 0,
        watermark: 25,
        versions: vec![],
    };
    let mut seen = TaskSeen::default();
    seen.seed(10.0);
    let source = |ids: std::ops::Range<u32>| SolidSeen {
        baseline: Some(10),
        missions: ids.map(|id| (id, mark.clone())).collect(),
    };
    assert!(seen.merge_solid(&source(50..50 + MAX_MISSIONS as u32)));
    assert!(seen.merge_solid(&source(0..20)));
    assert!(seen.marks.solid.keys().copied().take(20).eq(0..20));
    assert_eq!(seen.marks.solid.len(), MAX_MISSIONS);
    let mut remaining = 20 * mark.encoded_size();
    seen.budget_imported_marks(&mut remaining);
    assert!(seen.marks.solid.keys().copied().eq(0..20));
}

#[test]
fn imported_marks_take_spare_bytes_after_all_projects_local_marks() {
    let local = Arc::new(MissionSeen {
        order: 1,
        versions: (0..MAX_SEEN as u64).map(|id| MAX_TIMESTAMP - id).collect(),
    });
    let mut project = TaskSeen::default();
    project.seed(10.0);
    Arc::make_mut(&mut project.marks).missions = (0..80)
        .map(|id| (format!("mission-{id}"), local.clone()))
        .collect();
    let mut projects = BTreeMap::from([("another-project".to_owned(), project.clone())]);
    Arc::make_mut(&mut project.marks).solid = (0..MAX_MISSIONS as u32)
        .map(|id| {
            (
                id,
                SolidMissionSeen {
                    order: 0,
                    watermark: 25,
                    versions: (0..MAX_SEEN as u32).collect(),
                },
            )
        })
        .collect();
    store_project(&mut projects, "current-project".into(), project);
    assert_eq!(projects["another-project"].marks.missions.len(), 80);
    assert_eq!(projects["current-project"].marks.missions.len(), 80);
    assert!((1..MAX_MISSIONS).contains(&projects["current-project"].marks.solid.len()));
    assert!(encode_projects(&projects).len() <= STORE_BYTES);
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn a_closed_projects_seen_frontier_survives_reopening_the_store() {
    use crate::platform::{self, storage::Store};
    platform::block_on(async {
        let path = std::env::temp_dir().join(codenomad_client::http::client_id().unwrap());
        let store = Store::open(path.clone()).await.unwrap();
        std::fs::write(
            path.join("mission-task-seen.json"),
            r#"{
                "owned-project":{"through":11,"versions":[8103899148094562]},
                "owned-project-legacy":{"through":10,"versions":[3709249654331743],"watermarks":[[5241348483979086,20]]},
                "older-project":{"through":10,"versions":[3709249654331743]}
            }"#,
        )
        .unwrap();
        let saved = store.mission_task_seen();
        assert!(saved["older-project"].seen("legacy", "first", 31.0));
        let write = |changes| SeenWrite {
            key: "owned-project".into(),
            legacy_key: Some("owned-project-legacy".into()),
            baseline: 10,
            changes,
        };
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            for (mode, task) in [(0, "blocked-load"), (0x1 | 0x2, "blocked-save")] {
                let held = std::fs::OpenOptions::new()
                    .read(true)
                    .share_mode(mode)
                    .open(path.join("mission-task-seen.json"))
                    .unwrap();
                assert!(
                    store
                        .save_mission_task_seen(write(vec![task_ack("A", task, 33)]))
                        .await
                        .is_err()
                );
                drop(held);
            }
        }
        let first = store.save_mission_task_seen(write(vec![
            task_ack("A", "first", 31),
            Acknowledgement::Through {
                mission: "A".into(),
                at: 20,
            },
        ]));
        store
            .save_mission_task_seen(write(
                (101..=400).map(|at| task_ack("B", "task", at)).collect(),
            ))
            .await
            .unwrap();
        first.await.unwrap();
        drop(store);

        let store = Store::open(path.clone()).await.unwrap();
        let saved = store.mission_task_seen();
        let mut restored = saved["owned-project"].clone();
        restored.seed(100.0);
        assert!(restored.seen("legacy", "first", 31.0));
        assert!(restored.seen("legacy", "alias", 32.0));
        assert!(!restored.seen("legacy", "first", 32.0));
        assert!(!restored.seen("legacy-other", "older", 11.0));
        assert!(restored.seen("legacy", "second", 20.0));
        assert!(restored.seen("A", "first", 31.0));
        #[cfg(windows)]
        for task in ["blocked-load", "blocked-save"] {
            assert!(restored.seen("A", task, 33.0));
        }
        assert!(restored.seen("A", "second", 20.0));
        assert!(!restored.seen("A", "second", 21.0));
        assert!(restored.seen("B", "task", 101.0));
        assert!(restored.seen("B", "task", 400.0));
        assert!(saved["older-project"].seen("legacy", "first", 31.0));
        assert!(!saved.contains_key("owned-project-legacy"));
        drop(store);
        std::fs::remove_dir_all(path).unwrap();
    });
}

#[cfg(test)]
fn task_ack(mission: &str, task: &str, at: u64) -> Acknowledgement {
    Acknowledgement::Task {
        mission: mission.into(),
        task: task.into(),
        at,
    }
}

#[test]
fn each_mission_retains_its_own_versions_and_read_through() {
    let mut seen = TaskSeen::default();
    seen.seed(10.0);
    seen.acknowledge("A", "task", 32);
    seen.acknowledge_through("A", 20);
    for version in 1..=MAX_SEEN as u64 + 2 {
        seen.acknowledge("B", "task", version + 10);
    }

    assert!(seen.seen("A", "task", 32.0));
    assert!(seen.seen("A", "another task", 20.0));
    assert!(!seen.seen("A", "another task", 21.0));
    assert!(!seen.seen("B", "another task", 20.0));
    assert!(!seen.seen("B", "task", 12.0));
    assert!(seen.seen("B", "task", 13.0));
    assert!(seen.seen("B", "task", (MAX_SEEN + 12) as f64));
    assert!(!seen.seen("B", "task", (MAX_SEEN + 13) as f64));
}

#[test]
fn empty_slots_and_evictions_follow_mission_acknowledgement_order() {
    let mut seen = TaskSeen::default();
    seen.seed(10.0);
    seen.acknowledge_through("A", 20);
    for index in 1..=200 {
        seen.acknowledge(&format!("B{index}"), "task", 21);
    }
    assert!(seen.seen("A", "task", 20.0));
    assert!(!seen.seen("B1", "task", 21.0));
    assert!(seen.seen("B200", "task", 21.0));
    assert_eq!(seen.marks.missions.len(), MAX_MISSIONS);
    for index in 1..MAX_MISSIONS {
        seen.acknowledge_through(&format!("B{index}"), 20);
    }
    seen.acknowledge_through("C", 30);
    assert!(!seen.seen("A", "task", 20.0));
    assert!(seen.seen("B1", "task", 20.0));
    assert!(seen.seen("C", "task", 30.0));
    assert_eq!(seen.marks.watermarks.len(), MAX_MISSIONS);

    seen.acknowledge_through("A", 15);
    assert!(!seen.seen("A", "task", 20.0));
    assert!(seen.seen("A", "task", 15.0));
}

#[test]
fn saving_from_a_stale_panel_updates_only_its_new_acknowledgements() {
    let mut seen = TaskSeen::default();
    seen.seed(10.0);
    for at in 11..10 + MAX_SEEN as u64 {
        seen.acknowledge("A", "task", at);
    }
    let mut stale = seen.clone();
    let mut projects = BTreeMap::from([("project".into(), seen)]);
    let stale_ack = task_ack("A", "first", 1000);
    stale.apply(&stale_ack);
    apply_project(&mut projects, "project", 10, &[stale_ack]);
    apply_project(
        &mut projects,
        "project",
        10,
        &[task_ack("A", "second", 1001)],
    );
    assert!(projects["project"].seen("A", "second", 1001.0));
    for at in 1001..=1301 {
        let ack = task_ack("B", "task", at);
        assert!(stale.apply(&ack));
        apply_project(&mut projects, "project", 10, &[ack]);
    }
    assert!(!projects["project"].seen("A", "task", 11.0));
    assert!(projects["project"].seen("A", "first", 1000.0));
    assert!(projects["project"].seen("A", "second", 1001.0));
}

#[test]
fn a_stale_panel_cannot_restore_an_evicted_watermark_or_task() {
    let mut stale = TaskSeen::default();
    stale.seed(10.0);
    stale.acknowledge_through("A", 20);
    stale.acknowledge("A", "old", 21);
    for i in 1..MAX_MISSIONS {
        let id = format!("B{i}");
        stale.acknowledge_through(&id, 20);
        stale.acknowledge(&id, "task", 21);
    }
    let mut projects = BTreeMap::from([("project".into(), stale.clone())]);
    apply_project(
        &mut projects,
        "project",
        10,
        &[
            Acknowledgement::Through {
                mission: "C".into(),
                at: 20,
            },
            task_ack("C", "task", 21),
        ],
    );
    let ack = task_ack("A", "new", 22);
    assert!(stale.apply(&ack));
    apply_project(&mut projects, "project", 10, &[ack]);
    let seen = &projects["project"];
    assert!(seen.seen("A", "new", 22.0));
    assert!(!seen.seen("A", "old", 21.0));
    assert!(!seen.seen("A", "task", 20.0));
}

#[test]
fn the_profile_budget_keeps_the_updated_project_whole() {
    let mut seen = TaskSeen::default();
    seen.seed(10.0);
    let mark = Arc::new(MissionSeen {
        order: 1,
        versions: (0..MAX_SEEN as u64).map(|i| MAX_TIMESTAMP - i).collect(),
    });
    let marks = Arc::make_mut(&mut seen.marks);
    for i in 0..MAX_MISSIONS {
        marks.missions.insert(format!("{i:0240}"), mark.clone());
        marks.watermarks.push((format!("{i:0240}"), 20));
    }
    let mut projects = BTreeMap::from([("b".into(), seen.clone())]);
    store_project(&mut projects, "a".into(), seen.clone());
    let bytes = encode_projects(&projects);
    let mut saved = decode_projects(&bytes);
    assert!(bytes.len() <= STORE_BYTES);
    assert_eq!(saved, projects);
    assert_eq!(saved.get("a"), Some(&seen));
    let old_id = format!("{:0240}", 0);
    assert_eq!(saved["a"].through(&old_id), Some(20));
    assert_eq!(saved["b"].through(&old_id), Some(10));
    apply_project(&mut saved, "b", 10, &[task_ack("B", "new", 30)]);
    let saved = decode_projects(&encode_projects(&saved));
    assert!(saved["b"].seen("B", "new", 30.0));
    assert!(!saved["b"].seen("B", "another", 11.0));
}
