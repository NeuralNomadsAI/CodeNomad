use super::{
    detail::Snapshot,
    directory::Panel,
    graph::{
        GraphNodeState, MAX_GRAPH_TASKS, MAX_RAIL_LANES, build_graph, classify_node_state,
        omitted_text, task_actor_activity,
    },
    reader::ReaderTarget,
    task_rows::TaskRows,
    view::panel_body,
};
use crate::{platform::reads::Reads, strings::with_locale};
use codenomad_client::{
    backend::Backend,
    missions::{ActorState, MapHeader, Summary, Task},
};
use rune::{Env, Runtime, edit::TextEdit};
use rune_theme_codenomad::{
    catalogue,
    missions::{FIRST_LANE, LANE_STEP, MISSION_GRAPH_WIDTH, RailVertical, mirror_x},
};
use serde_json::json;
use std::{collections::HashMap, rc::Rc, sync::Arc};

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
    let mut map = serde_json::Map::new();
    map.insert("id".into(), json!(id));
    map.insert("key".into(), json!(key));
    map.insert("title".into(), json!(title));
    map.insert("role".into(), json!(role));
    map.insert("status".into(), json!(status));
    map.insert("blockedBy".into(), json!(blocked_by));
    map.insert("order".into(), json!(order));
    map.insert("createdAt".into(), json!(1));
    map.insert("updatedAt".into(), json!(2));
    map.insert("dependents".into(), json!(dependents));
    map.insert("reportCount".into(), json!(0));
    map.insert("outstandingExecution".into(), json!(false));
    if let Some(session) = actor_session_id {
        map.insert("actorSessionId".into(), json!(session));
    }
    if let Some(replacement) = replaced_by {
        map.insert("replacedByTaskKey".into(), json!(replacement));
    }
    serde_json::from_value(serde_json::Value::Object(map)).expect("valid task fixture")
}

fn mission_snapshot(mission_id: &str, tasks: Vec<Task>) -> Snapshot {
    let loaded = tasks.len() as u64;
    let descriptor = json!({
        "characters": 2,
        "digest": "0".repeat(43),
        "total": 0,
        "array": true,
    });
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

fn mission_summary(mission_id: &str, title: &str, task_count: u64) -> Summary {
    serde_json::from_value(json!({
        "id": mission_id,
        "title": title,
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
fn multi_level_diamond_dag_assigns_layers_edges_frontier_and_rail_lanes() {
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
            "api",
            "Implement API",
            "developer",
            "ready",
            &["spec"],
            1,
            1,
            Some("ses_dev"),
            None,
        ),
        task_json(
            "tsk-3",
            "ui",
            "Design graph view",
            "ui-ux-designer",
            "queued",
            &["spec"],
            2,
            1,
            None,
            None,
        ),
        task_json(
            "tsk-4",
            "qa",
            "Run end-to-end tests",
            "qa-engineer",
            "blocked",
            &["api", "ui"],
            3,
            0,
            None,
            None,
        ),
    ]);

    let mut activities = HashMap::new();
    activities.insert("ses_dev".into(), ActorState::Running);

    let graph = build_graph(&rows, "ses_coord", Some(&activities));
    assert!(!graph.has_cycles);
    assert!(!graph.truncated);
    assert_eq!(graph.stages.len(), 3);
    assert_eq!(graph.ordered_keys, vec!["spec", "api", "ui", "qa"]);

    assert_eq!(graph.stages[0].nodes.len(), 1);
    assert_eq!(graph.stages[0].nodes[0].state, GraphNodeState::Done);
    assert!(!graph.stages[0].nodes[0].frontier);

    assert_eq!(graph.stages[1].nodes.len(), 2);
    assert_eq!(graph.stages[1].nodes[0].state, GraphNodeState::Active);
    assert!(graph.stages[1].nodes[0].frontier);
    assert_eq!(graph.stages[1].nodes[1].state, GraphNodeState::Assigned);
    assert!(graph.stages[1].nodes[1].frontier);

    assert_eq!(graph.stages[2].nodes.len(), 1);
    assert_eq!(graph.stages[2].nodes[0].state, GraphNodeState::Waiting);
    assert_eq!(graph.stages[2].nodes[0].blocked_by_keys, vec!["api", "ui"]);
    assert_eq!(graph.edges.len(), 4);

    // Cached mission-graph.tsx left rail:
    // Row 0 (`spec`) -> targets 1 & 2 on lane 0 (span 0..=2).
    // Row 1 (`api`) -> target 3 on lane 1 (lane 0 ends at 2 > 1).
    // Row 2 (`ui`) -> target 3 reuses lane 0 because lane 0 ended right at row 2!
    let rail = rows.rail();
    assert!(rail.linked);
    assert!(!rail.has_cycles);
    assert_eq!(rail.lane_count, 2);
    assert_eq!(rail.width, MISSION_GRAPH_WIDTH);

    let r0 = rail.row(0).expect("row 0 rail");
    assert_eq!(r0.lanes.len(), 1);
    assert_eq!(r0.lanes[0].x, FIRST_LANE);
    assert_eq!(r0.lanes[0].span, RailVertical::AnchorToBottom);
    assert_eq!(r0.horizontal_from, Some((FIRST_LANE, false)));

    let r1 = rail.row(1).expect("row 1 rail");
    assert_eq!(r1.lanes.len(), 2);
    assert_eq!(r1.lanes[0].span, RailVertical::Through);
    assert_eq!(r1.lanes[1].x, FIRST_LANE + LANE_STEP);
    assert_eq!(r1.lanes[1].span, RailVertical::AnchorToBottom);
    assert_eq!(r1.horizontal_from, Some((FIRST_LANE, false)));

    // Row 2 merges TopToAnchor (from spec) + AnchorToBottom (to qa) on lane 0 into Through.
    let r2 = rail.row(2).expect("row 2 rail");
    assert_eq!(r2.lanes.len(), 2);
    assert_eq!(r2.lanes[0].span, RailVertical::Through);
    assert_eq!(r2.lanes[1].span, RailVertical::Through);

    let r3 = rail.row(3).expect("row 3 rail");
    assert_eq!(r3.lanes.len(), 2);
    assert_eq!(r3.lanes[0].span, RailVertical::TopToAnchor);
    assert_eq!(r3.lanes[1].span, RailVertical::TopToAnchor);
    assert_eq!(r3.horizontal_from, Some((FIRST_LANE, false)));
}

#[test]
fn parallel_roots_stay_unlinked_without_rail_or_spurious_edges() {
    let rows = TaskRows::new(vec![
        task_json(
            "tsk-a",
            "a",
            "First root",
            "developer",
            "ready",
            &[],
            0,
            0,
            None,
            None,
        ),
        task_json(
            "tsk-b",
            "b",
            "Second root",
            "developer",
            "ready",
            &[],
            1,
            0,
            None,
            None,
        ),
    ]);
    let graph = build_graph(&rows, "ses_coord", None);
    assert_eq!(graph.stages.len(), 1);
    assert!(graph.edges.is_empty());
    assert!(!rows.rail().linked);
    assert!(rows.rail().row(0).is_none());
    assert!(rows.rail().row(1).is_none());
}

#[test]
fn empty_task_list_builds_empty_graph_and_unlinked_rail() {
    let rows = TaskRows::new(vec![]);
    let graph = build_graph(&rows, "ses_coord", None);
    assert!(graph.stages.is_empty());
    assert!(graph.edges.is_empty());
    assert!(!graph.has_cycles);
    assert!(!graph.truncated);
    assert!(!rows.rail().linked);
}

#[test]
fn missing_blocked_by_and_unloaded_dependents_produce_omitted_stubs_including_self_loop_parity() {
    let rows = TaskRows::new(vec![
        task_json(
            "tsk-mid",
            "mid",
            "Middle task",
            "developer",
            "blocked",
            &["offpage-dep-1", "offpage-dep-2"],
            0,
            3,
            None,
            None,
        ),
        task_json(
            "tsk-next",
            "next",
            "Loaded dependent",
            "developer",
            "blocked",
            &["mid"],
            1,
            0,
            None,
            None,
        ),
        // Self-loop task with `dependents = 1`: Solid counts the self-loop in `shown`, so 0 omitted.
        task_json(
            "tsk-self",
            "self",
            "Self loop",
            "developer",
            "blocked",
            &["self"],
            2,
            1,
            None,
            None,
        ),
    ]);

    let graph = build_graph(&rows, "ses_coord", None);
    let mid = graph
        .stages
        .iter()
        .flat_map(|s| &s.nodes)
        .find(|n| n.task_key == "mid")
        .expect("mid node");
    assert_eq!(mid.omitted_dependencies, 2);
    assert_eq!(mid.omitted_dependents, 2);

    let self_node = graph
        .stages
        .iter()
        .flat_map(|s| &s.nodes)
        .find(|n| n.task_key == "self")
        .expect("self node");
    assert!(self_node.in_cycle);
    assert_eq!(self_node.omitted_dependents, 0);

    let rail = rows.rail();
    assert!(rail.linked);
    let r_mid = rail.row(0).expect("mid rail");
    assert!(r_mid.omitted_up);
    assert!(r_mid.omitted_down);
    assert_eq!(rail.omitted_counts(0), (2, 2));
    assert_eq!(rail.omitted_counts(2), (0, 0));
    assert!(!rail.row(2).expect("self rail").omitted_down);
}

#[test]
fn tarjan_scc_marks_only_true_cycle_members_and_terminates_bounded() {
    let rows = TaskRows::new(vec![
        task_json(
            "tsk-0",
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
            "tsk-1",
            "cycle-a",
            "Cycle A",
            "developer",
            "blocked",
            &["root", "cycle-b"],
            1,
            1,
            None,
            None,
        ),
        task_json(
            "tsk-2",
            "cycle-b",
            "Cycle B",
            "developer",
            "blocked",
            &["cycle-a"],
            2,
            2,
            None,
            None,
        ),
        task_json(
            "tsk-3",
            "self-loop",
            "Self loop",
            "developer",
            "blocked",
            &["self-loop"],
            3,
            0,
            None,
            None,
        ),
        task_json(
            "tsk-4",
            "downstream",
            "Downstream of cycle",
            "qa-engineer",
            "blocked",
            &["cycle-b"],
            4,
            0,
            None,
            None,
        ),
    ]);

    let graph = build_graph(&rows, "ses_coord", None);
    assert!(graph.has_cycles);
    assert_eq!(graph.ordered_keys.len(), 5);
    assert_eq!(graph.stages[0].nodes[0].task_key, "root");
    assert!(!graph.stages[0].nodes[0].in_cycle);

    let by_key: HashMap<&str, bool> = graph
        .stages
        .iter()
        .flat_map(|s| &s.nodes)
        .map(|n| (n.task_key.as_str(), n.in_cycle))
        .collect();
    assert!(!by_key["root"]);
    assert!(by_key["cycle-a"]);
    assert!(by_key["cycle-b"]);
    assert!(by_key["self-loop"]);
    // Downstream acyclic node depending on a cycle is NOT a cycle member.
    assert!(!by_key["downstream"]);

    assert!(rows.rail().has_cycles);
}

#[test]
fn truncation_beyond_512_tasks_sets_flag_and_bounds_rail_lanes() {
    let tasks: Vec<Task> = (0..=MAX_GRAPH_TASKS)
        .map(|i| {
            let deps: Vec<String> = if i == 0 {
                Vec::new()
            } else {
                vec![format!("task-{}", i.saturating_sub(1))]
            };
            let dep_refs: Vec<&str> = deps.iter().map(String::as_str).collect();
            task_json(
                &format!("tsk-{i}"),
                &format!("task-{i}"),
                &format!("Step {i}"),
                "developer",
                "blocked",
                &dep_refs,
                i as u64,
                u64::from(i < MAX_GRAPH_TASKS),
                None,
                None,
            )
        })
        .collect();
    let rows = TaskRows::new(tasks);
    let graph = build_graph(&rows, "ses_coord", None);
    assert!(graph.truncated);
    assert_eq!(graph.ordered_keys.len(), MAX_GRAPH_TASKS);

    // Rail layout covers all 513 loaded rows in a single straight chain on 1 lane.
    assert!(rows.rail().linked);
    assert_eq!(rows.rail().lane_count, 1);
    assert!(rows.rail().row(MAX_GRAPH_TASKS).is_some());

    // Fan-out with 20 parallel roots targeting the last row stays capped at MAX_RAIL_LANES.
    let mut fan_tasks = Vec::new();
    let mut last_deps = Vec::new();
    for i in 0..20 {
        let key = format!("root-{i}");
        last_deps.push(key.clone());
        fan_tasks.push(task_json(
            &format!("f-{i}"),
            &key,
            &format!("Root {i}"),
            "developer",
            "ready",
            &[],
            i as u64,
            1,
            None,
            None,
        ));
    }
    let dep_refs: Vec<&str> = last_deps.iter().map(String::as_str).collect();
    fan_tasks.push(task_json(
        "f-sink",
        "sink",
        "Sink",
        "qa-engineer",
        "blocked",
        &dep_refs,
        20,
        0,
        None,
        None,
    ));
    let fan_rows = TaskRows::new(fan_tasks);
    assert!(fan_rows.rail().lane_count <= MAX_RAIL_LANES);
}

#[test]
fn deduplicates_duplicate_task_keys_and_duplicate_blocked_by() {
    let rows = TaskRows::new(vec![
        task_json(
            "tsk-1",
            "a",
            "Alpha",
            "developer",
            "completed",
            &[],
            0,
            1,
            None,
            None,
        ),
        task_json(
            "tsk-1-dup",
            "a",
            "Alpha dup",
            "developer",
            "ready",
            &[],
            1,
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
            &["a", "a", "missing", "missing"],
            2,
            0,
            None,
            None,
        ),
    ]);
    let graph = build_graph(&rows, "ses_coord", None);
    assert_eq!(graph.ordered_keys, vec!["a", "b"]);
    assert_eq!(graph.edges.len(), 1);
    let beta = graph
        .stages
        .iter()
        .flat_map(|s| &s.nodes)
        .find(|n| n.task_key == "b")
        .expect("beta node");
    assert_eq!(beta.blocked_by_keys, vec!["a"]);
    assert_eq!(beta.omitted_dependencies, 1);
}

#[test]
fn node_states_mirror_solid_and_observed_actor_activity() {
    let done = task_json(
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
    let retired_status = task_json(
        "t2",
        "k2",
        "Retired",
        "developer",
        "withdrawn",
        &[],
        1,
        0,
        None,
        None,
    );
    let retired_replaced = task_json(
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
        &[],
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
        Some("ses_worker"),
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
        Some("ses_coord"),
        None,
    );

    assert_eq!(
        classify_node_state(&done, Some(ActorState::Running)),
        GraphNodeState::Done
    );
    assert_eq!(
        classify_node_state(&retired_status, None),
        GraphNodeState::Retired
    );
    assert_eq!(
        classify_node_state(&retired_replaced, None),
        GraphNodeState::Retired
    );
    assert_eq!(classify_node_state(&failed, None), GraphNodeState::Failed);
    assert_eq!(
        classify_node_state(&queued, Some(ActorState::Form)),
        GraphNodeState::Input
    );
    assert_eq!(
        classify_node_state(&queued, Some(ActorState::Permission)),
        GraphNodeState::Input
    );
    assert_eq!(
        classify_node_state(&needs_input, None),
        GraphNodeState::Blocked
    );
    assert_eq!(classify_node_state(&waiting, None), GraphNodeState::Waiting);
    assert_eq!(
        classify_node_state(&queued, Some(ActorState::Running)),
        GraphNodeState::Active
    );
    assert_eq!(
        classify_node_state(&queued, Some(ActorState::Background)),
        GraphNodeState::Active
    );
    assert_eq!(classify_node_state(&queued, None), GraphNodeState::Assigned);
    assert_eq!(classify_node_state(&ready, None), GraphNodeState::Ready);

    // Coordinator session activity is ignored for worker task classification.
    let mut activities = HashMap::new();
    activities.insert("ses_coord".into(), ActorState::Running);
    activities.insert("ses_worker".into(), ActorState::Unknown);
    assert_eq!(
        task_actor_activity(&ready, "ses_coord", Some(&activities)),
        None
    );
    assert_eq!(
        task_actor_activity(&queued, "ses_coord", Some(&activities)),
        None
    );
}

#[test]
fn all_graph_i18n_keys_resolve_across_all_ten_locales_and_rtl_mirrors_coordinates() {
    let locales = [
        "en", "fr", "de", "es", "he", "ja", "ne", "ru", "tr", "zh-Hans",
    ];
    let keys = [
        "missionsPanel.task.done",
        "missionsPanel.task.active",
        "missionsPanel.task.input",
        "missionsPanel.task.assigned",
        "missionsPanel.task.ready",
        "missionsPanel.task.waiting",
        "missionsPanel.task.blocked",
        "missionsPanel.task.failed",
        "missionsPanel.task.retired",
        "missionsPanel.task.openConversation",
        "missionsPanel.task.omittedDependencies.one",
        "missionsPanel.task.omittedDependencies.other",
        "missionsPanel.task.omittedDependents.one",
        "missionsPanel.task.omittedDependents.other",
        "missions.control.task.blockedBy",
    ];
    for lang in locales {
        for key in keys {
            let value = catalogue::message(lang, key)
                .unwrap_or_else(|| panic!("missing key {key} in locale {lang}"));
            assert!(
                !value.is_empty() && value != key,
                "empty key {key} in locale {lang}"
            );
        }
        let note = omitted_text(lang, 1, 2).expect("omitted text");
        assert!(note.contains('1') && note.contains('2'));
    }

    // RTL horizontal mirroring symmetry.
    assert_eq!(mirror_x(30.0, 14.0, 1.0, false), 14.0);
    assert_eq!(mirror_x(30.0, 14.0, 1.0, true), 15.0);
    assert_eq!(mirror_x(30.0, 14.0, 16.0, true), 0.0);
}

struct Host {
    panel: Panel,
    fallback: TextEdit,
    reader_opened: usize,
    opened_conversations: Vec<String>,
}

fn linked_tasks() -> Vec<Task> {
    let root: Task = serde_json::from_value(json!({
        "id": "tsk-1",
        "key": "spec",
        "title": "Write specification",
        "role": "business-analyst",
        "status": "completed",
        "blockedBy": [],
        "order": 0,
        "createdAt": 1,
        "updatedAt": 2,
        "dependents": 2,
        "reportCount": 1,
        "outstandingExecution": false,
        "report": {
            "id": "rep-1",
            "taskKey": "spec",
            "sessionId": "ses_arch",
            "outcome": "completed",
            "excerpt": "Spec approved.",
            "createdAt": 2
        }
    }))
    .expect("valid root task with report");

    vec![
        root,
        task_json(
            "tsk-2",
            "api",
            "Implement backend API",
            "developer",
            "queued",
            &["spec"],
            1,
            1,
            Some("ses_worker"),
            None,
        ),
        task_json(
            "tsk-3",
            "ui",
            "Build rail gutter",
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
            &["api", "ui", "ext-1", "ext-2", "ext-3"],
            3,
            0,
            None,
            None,
        ),
    ]
}

fn fixture_host() -> Host {
    let backend = Backend::unauthenticated("http://127.0.0.1:9/").expect("fixture backend");
    let mut panel = Panel::new(
        backend,
        Some("project".into()),
        Reads::default(),
        Arc::new(|| {}),
    );
    let tasks = linked_tasks();
    panel.summaries = vec![
        mission_summary("mis-1", "Linked Mission", tasks.len() as u64),
        mission_summary("mis-2", "Unlinked Mission", 1),
    ];
    panel.selected = Some("mis-1".into());
    panel.expanded_missions.insert("mis-1".into());
    panel.observation.fixture_actor("ses_worker");
    panel.detail.snapshot = Some(mission_snapshot("mis-1", tasks));
    Host {
        panel,
        fallback: TextEdit::new(""),
        reader_opened: 0,
        opened_conversations: Vec::new(),
    }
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
fn linked_panel_mounts_dependency_rail_opens_reader_and_worker_and_bounds_inline_deps() {
    with_locale("en", || {
        let mut rt = Runtime::new(
            fixture_host(),
            |state: &Host, _| {
                let open_conv = Rc::new(|s: &mut Host, sid: String, _tx: &mut rune::Tx| {
                    s.opened_conversations.push(sid);
                });
                panel_body(
                    &state.panel,
                    |s: &mut Host| (Some(&mut s.panel), &mut s.fallback),
                    rune::el(),
                    Some(open_conv),
                    |s: &mut Host, _| s.reader_opened += 1,
                )
            },
            (360.0, 800.0),
            Env::new(false, 1.0),
        );
        rt.frame(1.0 / 60.0);

        // Linked mission mounts the Solid-parity left dependency rail directly in the task list
        // with zero artificial List/Graph toggle.
        assert!(rt.find("mission-task-tsk-1").is_some());
        assert!(rt.find("mission-task-rail-tsk-1").is_some());
        assert!(rt.find("mission-task-rail-tsk-2").is_some());
        assert!(rt.find("mission-task-rail-tsk-4").is_some());
        assert!(rt.find("mission-tasks-mode-graph").is_none());

        // Task 4 has 5 dependencies (3 off-page): inline summary bounds displayed titles to 3
        // + localized omitted count, and the row description surfaces the 3 omitted dependencies.
        let a11y = rt.accessibility_json().to_string();
        assert!(a11y.contains("Implement backend API"));
        assert!(a11y.contains(&omitted_text("en", 3, 0).expect("en omitted 3")));
        assert!(a11y.contains(&omitted_text("en", 2, 0).expect("en omitted 2")));

        // Expanding tsk-1's inline report preview preserves the rail gutter continuously.
        click_key(&mut rt, "mission-task-expand-tsk-1");
        assert!(rt.find("mission-task-preview-tsk-1").is_some());
        assert!(rt.find("mission-task-rail-tsk-1").is_some());

        // Clicking task eye opens Mission Reader on tsk-2.
        click_key(&mut rt, "mission-task-eye-tsk-2");
        assert_eq!(rt.state.reader_opened, 1);
        assert_eq!(
            rt.state.panel.reader.target(),
            Some(&ReaderTarget::Task {
                mission_id: "mis-1".into(),
                task_id: "tsk-2".into(),
                task_key: "api".into(),
            })
        );

        // Clicking worker conversation button invokes the conversation handler.
        click_key(&mut rt, "mission-task-open-tsk-2");
        assert_eq!(rt.state.opened_conversations, vec!["ses_worker".to_owned()]);

        // Switching to an unlinked mission omits the dependency rail cleanly.
        rt.update(|host, _| {
            host.panel.selected = Some("mis-2".into());
            host.panel.expanded_missions.clear();
            host.panel.expanded_missions.insert("mis-2".into());
            host.panel.detail.snapshot = Some(mission_snapshot(
                "mis-2",
                vec![task_json(
                    "tsk-solo",
                    "solo",
                    "Independent task",
                    "developer",
                    "ready",
                    &[],
                    0,
                    0,
                    None,
                    None,
                )],
            ));
        });
        rt.frame(1.0 / 60.0);
        assert!(rt.find("mission-task-tsk-solo").is_some());
        assert!(rt.find("mission-task-rail-tsk-solo").is_none());
    });
}
