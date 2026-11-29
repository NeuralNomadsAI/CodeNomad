use super::{
    detail::Snapshot,
    directory::Panel,
    graph::{GraphNodeState, TaskViewMode, build_graph, classify_node_state},
    reader::ReaderTarget,
    task_rows::TaskRows,
    view::panel_body,
};
use crate::{platform::reads::Reads, strings::with_locale};
use codenomad_client::{
    backend::Backend,
    missions::{ActorState, MapHeader, Summary, Task},
};
use rune::{Env, Key, KeyEvent, Mods, Runtime, edit::TextEdit};
use rune_theme_codenomad::catalogue;
use serde_json::json;
use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
    sync::Arc,
};

#[allow(clippy::too_many_arguments)]
fn task_json(
    id: &str,
    key: &str,
    title: &str,
    role: &str,
    status: &str,
    blocked_by: &[&str],
    order: u64,
    dependents: u64,
    actor_session_id: Option<&str>,
    replaced_by: Option<&str>,
) -> Task {
    let mut obj = json!({
        "id": id,
        "key": key,
        "title": title,
        "role": role,
        "status": status,
        "blockedBy": blocked_by,
        "order": order,
        "createdAt": 100 + order,
        "updatedAt": 200 + order,
        "dependents": dependents,
        "reportCount": 0,
        "outstandingExecution": false,
        "bodies": {},
    });
    if let Some(sid) = actor_session_id {
        obj["actorSessionId"] = json!(sid);
    }
    if let Some(rep) = replaced_by {
        obj["replacedByTaskKey"] = json!(rep);
    }
    serde_json::from_value(obj).expect("valid task fixture")
}

fn mission_snapshot(mission_id: &str, tasks: Vec<Task>) -> Snapshot {
    let descriptor = json!({"characters":0,"digest":"0".repeat(43),"total":0,"array":true});
    let loaded = tasks.len() as u64;
    let mut counts = serde_json::Map::new();
    for t in &tasks {
        let k = match t.status {
            codenomad_client::missions::TaskStatus::Blocked => "blocked",
            codenomad_client::missions::TaskStatus::Ready => "ready",
            codenomad_client::missions::TaskStatus::Dispatching => "dispatching",
            codenomad_client::missions::TaskStatus::Queued => "queued",
            codenomad_client::missions::TaskStatus::Completed => "completed",
            codenomad_client::missions::TaskStatus::NeedsInput => "needs-input",
            codenomad_client::missions::TaskStatus::Failed => "failed",
            codenomad_client::missions::TaskStatus::Withdrawn => "withdrawn",
        };
        let prev = counts.get(k).and_then(|v| v.as_u64()).unwrap_or(0);
        counts.insert(k.to_owned(), json!(prev + 1));
    }
    let header: MapHeader = serde_json::from_value(json!({
        "root": {
            "version": 1,
            "id": mission_id,
            "projectID": "project",
            "projectCanonical": "/fixture",
            "title": "Topology Mission",
            "excerpt": "Multi-stage dependency graph fixture",
            "template": "delivery",
            "status": "active",
            "coordinatorSessionId": "ses_coord",
            "revision": 3,
            "createdAt": 1,
            "updatedAt": 2,
            "historyTruncated": false,
            "bodies": {},
        },
        "collections": {
            "actors": descriptor,
            "history": descriptor,
            "reports": descriptor,
        },
        "tasks": {
            "page": {
                "order": "a".repeat(43),
                "offset": 0,
                "end": loaded,
                "total": loaded,
                "counts": counts,
                "reports": 0,
            },
            "pins": [],
            "reportPins": [],
            "version": "b".repeat(43),
        }
    }))
    .expect("valid map header");
    Snapshot {
        header,
        tasks: Rc::new(TaskRows::new(tasks)),
        reports: HashMap::new(),
        end: loaded,
        attention_end: 0,
    }
}

fn mission_summary(mission_id: &str, task_count: u64) -> Summary {
    serde_json::from_value(json!({
        "id": mission_id,
        "title": "Topology Mission",
        "objective": "Multi-stage dependency graph fixture",
        "status": "active",
        "runState": "running",
        "coordinatorSessionId": "ses_coord",
        "actorCount": 1,
        "revision": 3,
        "updatedAt": 2,
        "taskCount": task_count,
    }))
    .expect("valid mission summary")
}

#[test]
fn multi_level_diamond_dag_assigns_layers_edges_and_frontier() {
    let rows = TaskRows::new(vec![
        task_json(
            "tsk-1",
            "spec",
            "Write specification",
            "business-analyst",
            "completed",
            &[],
            0,
            2,
            None,
            None,
        ),
        task_json(
            "tsk-2",
            "docs",
            "Draft changelog",
            "specialist",
            "ready",
            &[],
            1,
            0,
            None,
            None,
        ),
        task_json(
            "tsk-3",
            "api",
            "Implement backend API",
            "developer",
            "ready",
            &["spec"],
            2,
            1,
            None,
            None,
        ),
        task_json(
            "tsk-4",
            "ui",
            "Build graph panel",
            "ui-ux-designer",
            "completed",
            &["spec"],
            3,
            1,
            None,
            None,
        ),
        task_json(
            "tsk-5",
            "e2e",
            "Verify integration",
            "qa-engineer",
            "blocked",
            &["api", "ui"],
            4,
            1,
            None,
            None,
        ),
        task_json(
            "tsk-6",
            "release",
            "Ship release",
            "tech-lead",
            "blocked",
            &["e2e"],
            5,
            0,
            None,
            None,
        ),
    ]);

    let graph = build_graph(&rows, "ses_coord", &HashSet::new(), None);
    assert!(!graph.has_cycles);
    assert!(!graph.truncated);
    assert_eq!(graph.stages.len(), 4);

    let stage_keys: Vec<Vec<&str>> = graph
        .stages
        .iter()
        .map(|s| s.nodes.iter().map(|n| n.task_key.as_str()).collect())
        .collect();
    assert_eq!(
        stage_keys,
        vec![
            vec!["spec", "docs"],
            vec!["api", "ui"],
            vec!["e2e"],
            vec!["release"],
        ]
    );
    assert_eq!(graph.frontier_keys, vec!["docs", "api"]);
    assert!(graph.stages[0].has_frontier);
    assert!(graph.stages[1].has_frontier);
    assert!(!graph.stages[2].has_frontier);
    assert!(!graph.stages[3].has_frontier);

    assert_eq!(graph.edges.len(), 5);
    let spec_to_api = graph
        .edges
        .iter()
        .find(|e| e.from_key == "spec" && e.to_key == "api")
        .expect("spec -> api edge");
    assert!(spec_to_api.satisfied);
    assert_eq!((spec_to_api.from_layer, spec_to_api.to_layer), (0, 1));

    let api_to_e2e = graph
        .edges
        .iter()
        .find(|e| e.from_key == "api" && e.to_key == "e2e")
        .expect("api -> e2e edge");
    assert!(!api_to_e2e.satisfied);
    assert_eq!((api_to_e2e.from_layer, api_to_e2e.to_layer), (1, 2));

    let e2e = &graph.stages[2].nodes[0];
    assert_eq!(
        e2e.depends_on,
        vec!["Implement backend API", "Build graph panel"]
    );
    assert_eq!(e2e.unblocks, vec!["Ship release"]);
}

#[test]
fn parallel_roots_stay_in_stage_zero_without_spurious_edges() {
    let rows = TaskRows::new(vec![
        task_json(
            "tsk-1",
            "a",
            "Alpha",
            "developer",
            "ready",
            &[],
            0,
            0,
            None,
            None,
        ),
        task_json(
            "tsk-2",
            "b",
            "Beta",
            "developer",
            "ready",
            &[],
            1,
            0,
            None,
            None,
        ),
        task_json(
            "tsk-3",
            "c",
            "Gamma",
            "developer",
            "completed",
            &[],
            2,
            0,
            None,
            None,
        ),
    ]);

    let graph = build_graph(&rows, "ses_coord", &HashSet::new(), None);
    assert_eq!(graph.stages.len(), 1);
    assert!(graph.edges.is_empty());
    assert!(!graph.has_cycles);
    let keys: Vec<&str> = graph.stages[0]
        .nodes
        .iter()
        .map(|n| n.task_key.as_str())
        .collect();
    assert_eq!(keys, vec!["a", "b", "c"]);
    assert_eq!(graph.frontier_keys, vec!["a", "b"]);
}

#[test]
fn empty_task_list_builds_empty_graph_without_panic() {
    let rows = TaskRows::new(vec![]);
    let graph = build_graph(&rows, "ses_coord", &HashSet::new(), None);
    assert!(graph.stages.is_empty());
    assert!(graph.edges.is_empty());
    assert!(graph.ordered_keys.is_empty());
    assert!(graph.frontier_keys.is_empty());
    assert!(!graph.has_cycles);
}

#[test]
fn missing_blocked_by_and_unloaded_dependents_track_omitted_stubs() {
    let rows = TaskRows::new(vec![
        task_json(
            "tsk-1",
            "mid",
            "Middle task",
            "developer",
            "blocked",
            &["unloaded-parent"],
            0,
            3,
            None,
            None,
        ),
        task_json(
            "tsk-2",
            "child",
            "Child task",
            "qa-engineer",
            "blocked",
            &["mid"],
            1,
            0,
            None,
            None,
        ),
    ]);

    let graph = build_graph(&rows, "ses_coord", &HashSet::new(), None);
    assert!(!graph.has_cycles);
    assert_eq!(graph.stages.len(), 2);
    let mid = &graph.stages[0].nodes[0];
    assert_eq!(mid.task_key, "mid");
    assert_eq!(mid.omitted_dependencies, 1);
    assert_eq!(mid.omitted_dependents, 2);
    assert_eq!(mid.unblocks, vec!["Child task"]);
}

#[test]
fn cycles_and_self_loops_terminate_bounded_in_fallback_stage() {
    let rows = TaskRows::new(vec![
        task_json(
            "tsk-1",
            "root",
            "Root",
            "developer",
            "completed",
            &[],
            0,
            1,
            None,
            None,
        ),
        task_json(
            "tsk-2",
            "cyc-a",
            "Cycle A",
            "developer",
            "blocked",
            &["root", "cyc-b"],
            1,
            1,
            None,
            None,
        ),
        task_json(
            "tsk-3",
            "cyc-b",
            "Cycle B",
            "developer",
            "blocked",
            &["cyc-a"],
            2,
            2,
            None,
            None,
        ),
        task_json(
            "tsk-4",
            "downstream",
            "Downstream of cycle",
            "qa-engineer",
            "blocked",
            &["cyc-b"],
            3,
            0,
            None,
            None,
        ),
        task_json(
            "tsk-5",
            "self-ref",
            "Self loop",
            "specialist",
            "ready",
            &["self-ref"],
            4,
            0,
            None,
            None,
        ),
    ]);

    let graph = build_graph(&rows, "ses_coord", &HashSet::new(), None);
    assert!(graph.has_cycles);
    assert_eq!(graph.stages.len(), 2);
    assert!(!graph.stages[0].is_cycle_stage);
    assert_eq!(graph.stages[0].nodes.len(), 1);
    assert_eq!(graph.stages[0].nodes[0].task_key, "root");
    assert!(graph.stages[1].is_cycle_stage);
    let cycle_keys: Vec<&str> = graph.stages[1]
        .nodes
        .iter()
        .map(|n| n.task_key.as_str())
        .collect();
    assert_eq!(cycle_keys, vec!["cyc-a", "cyc-b", "downstream", "self-ref"]);
    assert!(graph.stages[1].nodes.iter().all(|n| n.in_cycle));
    // Cyclic nodes must never be promoted to actionable frontier.
    assert!(graph.frontier_keys.is_empty());
    assert!(graph.edges.iter().any(|e| e.in_cycle));
}

#[test]
fn node_states_mirror_solid_and_observed_actor_activity() {
    let completed = task_json(
        "t1",
        "k1",
        "Done",
        "developer",
        "completed",
        &[],
        0,
        0,
        None,
        None,
    );
    let withdrawn = task_json(
        "t2",
        "k2",
        "Withdrawn",
        "developer",
        "withdrawn",
        &[],
        1,
        0,
        None,
        None,
    );
    let replaced = task_json(
        "t3",
        "k3",
        "Replaced",
        "developer",
        "ready",
        &[],
        2,
        0,
        None,
        Some("k4"),
    );
    let failed = task_json(
        "t4",
        "k4",
        "Failed",
        "developer",
        "failed",
        &[],
        3,
        0,
        None,
        None,
    );
    let needs_input = task_json(
        "t5",
        "k5",
        "Needs input",
        "developer",
        "needs-input",
        &[],
        4,
        0,
        None,
        None,
    );
    let waiting = task_json(
        "t6",
        "k6",
        "Waiting",
        "developer",
        "blocked",
        &["k1"],
        5,
        0,
        None,
        None,
    );
    let queued = task_json(
        "t7",
        "k7",
        "Queued",
        "developer",
        "queued",
        &[],
        6,
        0,
        Some("ses_w1"),
        None,
    );
    let ready = task_json(
        "t8",
        "k8",
        "Ready",
        "developer",
        "ready",
        &[],
        7,
        0,
        None,
        None,
    );

    assert_eq!(classify_node_state(&completed, None), GraphNodeState::Done);
    assert_eq!(
        classify_node_state(&withdrawn, None),
        GraphNodeState::Retired
    );
    assert_eq!(
        classify_node_state(&replaced, None),
        GraphNodeState::Retired
    );
    assert_eq!(classify_node_state(&failed, None), GraphNodeState::Failed);
    assert_eq!(
        classify_node_state(&needs_input, None),
        GraphNodeState::Blocked
    );
    assert_eq!(
        classify_node_state(&needs_input, Some(ActorState::Permission)),
        GraphNodeState::Input
    );
    assert_eq!(classify_node_state(&waiting, None), GraphNodeState::Waiting);
    assert_eq!(classify_node_state(&queued, None), GraphNodeState::Assigned);
    assert_eq!(
        classify_node_state(&queued, Some(ActorState::Running)),
        GraphNodeState::Active
    );
    assert_eq!(
        classify_node_state(&queued, Some(ActorState::Form)),
        GraphNodeState::Input
    );
    assert_eq!(classify_node_state(&ready, None), GraphNodeState::Ready);

    let mut activities = HashMap::new();
    activities.insert("ses_w1".to_owned(), ActorState::Running);
    let rows = TaskRows::new(vec![replaced, queued, ready]);
    let graph = build_graph(&rows, "ses_coord", &HashSet::new(), Some(&activities));
    assert_eq!(graph.frontier_keys, vec!["k8"]);
    let active_node = graph.stages[0]
        .nodes
        .iter()
        .find(|n| n.task_key == "k7")
        .expect("k7 node");
    assert_eq!(active_node.state, GraphNodeState::Active);
}

#[test]
fn all_graph_i18n_keys_resolve_across_all_ten_locales() {
    let keys = [
        "missionsPanel.tasks",
        "missions.playbook.steps",
        "missions.control.task.blockedBy",
        "missions.control.task.details",
        "missionsPanel.task.done",
        "missionsPanel.task.active",
        "missionsPanel.task.input",
        "missionsPanel.task.assigned",
        "missionsPanel.task.ready",
        "missionsPanel.task.waiting",
        "missionsPanel.task.blocked",
        "missionsPanel.task.failed",
        "missionsPanel.task.retired",
        "missionsPanel.task.unblocks",
        "missionsPanel.task.openConversation",
        "missionsPanel.task.omittedDependencies.one",
        "missionsPanel.task.omittedDependencies.other",
        "missionsPanel.task.omittedDependents.one",
        "missionsPanel.task.omittedDependents.other",
    ];
    for lang in [
        "en", "fr", "de", "es", "he", "ja", "ne", "ru", "tr", "zh-Hans",
    ] {
        for key in keys {
            assert!(
                catalogue::message(lang, key).is_some_and(|msg| !msg.is_empty()),
                "missing i18n key {key} in locale {lang}"
            );
        }
    }
}

struct Host {
    panel: Panel,
    fallback: TextEdit,
    reader_opened: usize,
}

fn fixture_host() -> Host {
    let backend = Backend::unauthenticated("http://127.0.0.1:9/").expect("fixture backend");
    let mut panel = Panel::new(
        backend,
        Some("project".into()),
        Reads::default(),
        Arc::new(|| {}),
    );
    let tasks = vec![
        task_json(
            "tsk-1",
            "spec",
            "Write specification",
            "business-analyst",
            "completed",
            &[],
            0,
            2,
            None,
            None,
        ),
        task_json(
            "tsk-2",
            "api",
            "Implement backend API",
            "developer",
            "ready",
            &["spec"],
            1,
            1,
            None,
            None,
        ),
        task_json(
            "tsk-3",
            "ui",
            "Build graph panel",
            "ui-ux-designer",
            "completed",
            &["spec"],
            2,
            1,
            None,
            None,
        ),
        task_json(
            "tsk-4",
            "e2e",
            "Verify integration",
            "qa-engineer",
            "blocked",
            &["api", "ui"],
            3,
            0,
            None,
            None,
        ),
    ];
    panel.summaries = vec![mission_summary("mis-1", tasks.len() as u64)];
    panel.selected = Some("mis-1".into());
    panel.expanded_missions.insert("mis-1".into());
    panel.detail.snapshot = Some(mission_snapshot("mis-1", tasks));
    Host {
        panel,
        fallback: TextEdit::new(""),
        reader_opened: 0,
    }
}

fn find_rect(rt: &Runtime<Host>, key: &str) -> Option<(f32, f32, f32, f32)> {
    rt.elements().into_iter().find_map(|el| {
        if el.key.as_deref() == Some(key) {
            let [x, y, w, h] = el.rect;
            Some((x, y, w, h))
        } else {
            None
        }
    })
}

fn click_key(rt: &mut Runtime<Host>, key: &str) {
    let (x, y) = rt
        .find(key)
        .unwrap_or_else(|| panic!("missing element {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
}

#[test]
fn panel_toggles_between_list_and_graph_and_opens_task_via_click_and_keyboard() {
    with_locale("en", || {
        let mut rt = Runtime::new(
            fixture_host(),
            |state: &Host, _| {
                panel_body(
                    &state.panel,
                    |s: &mut Host| (Some(&mut s.panel), &mut s.fallback),
                    rune::el(),
                    None,
                    |s: &mut Host, _| s.reader_opened += 1,
                )
            },
            (360.0, 760.0),
            Env::new(false, 1.0),
        );
        rt.frame(1.0 / 60.0);

        // Default mode is List.
        assert_eq!(rt.state.panel.task_view, TaskViewMode::List);
        assert!(find_rect(&rt, "mission-tasks-mode-list").is_some());
        assert!(find_rect(&rt, "mission-tasks-mode-graph").is_some());
        assert!(find_rect(&rt, "mission-task-tsk-1").is_some());
        assert!(find_rect(&rt, "mission-tasks-graph").is_none());

        // Switch to Graph mode via click.
        click_key(&mut rt, "mission-tasks-mode-graph");
        assert_eq!(rt.state.panel.task_view, TaskViewMode::Graph);
        assert!(find_rect(&rt, "mission-tasks-graph").is_some());
        assert!(find_rect(&rt, "mission-graph-stage-0").is_some());
        assert!(find_rect(&rt, "mission-graph-stage-1").is_some());
        assert!(find_rect(&rt, "mission-graph-stage-2").is_some());
        assert!(find_rect(&rt, "mission-graph-node-tsk-2").is_some());
        assert!(find_rect(&rt, "mission-task-tsk-1").is_none());

        // Click Stage 0 node directly (visible in initial horizontal viewport).
        click_key(&mut rt, "mission-graph-node-tsk-1");
        assert_eq!(rt.state.reader_opened, 1);
        assert_eq!(
            rt.state.panel.reader.target(),
            Some(&ReaderTarget::Task {
                mission_id: "mis-1".into(),
                task_id: "tsk-1".into(),
                task_key: "spec".into(),
            })
        );

        // Scroll Stage 1 into view horizontally and click its node to open in the Mission Reader.
        rt.update(|_, tx| {
            tx.scroll_into_view("mission-graph-node-tsk-2");
        });
        rt.frame(1.0 / 60.0);
        click_key(&mut rt, "mission-graph-node-tsk-2");
        assert_eq!(rt.state.reader_opened, 2);
        assert_eq!(
            rt.state.panel.reader.target(),
            Some(&ReaderTarget::Task {
                mission_id: "mis-1".into(),
                task_id: "tsk-2".into(),
                task_key: "api".into(),
            })
        );

        // Keyboard Enter on another graph node switches selection to that task.
        rt.update(|_, tx| {
            tx.focus("mission-graph-node-tsk-3", true);
        });
        rt.frame(1.0 / 60.0);
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.reader_opened, 3);
        assert_eq!(
            rt.state.panel.reader.target(),
            Some(&ReaderTarget::Task {
                mission_id: "mis-1".into(),
                task_id: "tsk-3".into(),
                task_key: "ui".into(),
            })
        );

        // Switch back to List mode cleanly.
        click_key(&mut rt, "mission-tasks-mode-list");
        assert_eq!(rt.state.panel.task_view, TaskViewMode::List);
        assert!(find_rect(&rt, "mission-tasks-graph").is_none());
        assert!(find_rect(&rt, "mission-task-tsk-1").is_some());
    });
}

#[test]
fn graph_viewport_stays_bounded_at_mobile_and_desktop_widths() {
    with_locale("fr", || {
        for (width, height) in [(411.0_f32, 914.0_f32), (340.0_f32, 800.0_f32)] {
            let mut host = fixture_host();
            host.panel.task_view = TaskViewMode::Graph;
            let mut rt = Runtime::new(
                host,
                |state: &Host, _| {
                    panel_body(
                        &state.panel,
                        |s: &mut Host| (Some(&mut s.panel), &mut s.fallback),
                        rune::el(),
                        None,
                        |_, _| {},
                    )
                },
                (width, height),
                Env::new(false, 1.0),
            );
            rt.frame(1.0 / 60.0);
            let (gx, _, gw, gh) =
                find_rect(&rt, "mission-tasks-graph").expect("graph viewport mounted");
            assert!(
                gx + gw <= width + 1.0,
                "graph viewport overflowed width {width}: x={gx} w={gw}"
            );
            assert!(gh > 0.0, "graph viewport must have positive height");
        }
    });
}
