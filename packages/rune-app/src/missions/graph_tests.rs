//! Unit and UI integration tests for the Missions left dependency rail (`graph.rs`) and
//! `mission-task-tree.tsx` / `mission-graph.tsx` parity.
use super::{
    graph::{
        GraphNodeState, MAX_RAIL_LANES, build_rail_layout, classify_node_state, classify_row_state,
        cycle_members, omitted_text,
    },
    observation::Observation,
    task_rows::TaskRows,
};
use crate::strings::with_locale;
use codenomad_client::missions::{Activity, Actor, ActorState, Coverage, Task, Window};
use rune::{Env, Runtime, ScrollSpec, col};
use rune_theme_codenomad::{
    catalogue,
    layout::Layout,
    missions::{
        FIRST_LANE, LANE_MARGIN, LANE_STEP, MISSION_GRAPH_WIDTH, ROW_ANCHOR_Y, RailVertical,
        StatusTone, mirror_x, task_rail_gutter,
    },
};
use serde_json::json;
use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
};

struct TaskSpec<'a> {
    id: &'a str,
    key: &'a str,
    title: &'a str,
    role: &'a str,
    status: &'a str,
    blocked_by: &'a [&'a str],
    order: u64,
    dependents: u64,
    report_count: u64,
    replaced_by: Option<&'a str>,
    actor_session_id: Option<&'a str>,
    report_session_id: Option<&'a str>,
}

fn build_task(spec: TaskSpec<'_>) -> Task {
    let mut obj = json!({
        "id": spec.id,
        "key": spec.key,
        "title": spec.title,
        "role": spec.role,
        "status": spec.status,
        "blockedBy": spec.blocked_by,
        "order": spec.order,
        "createdAt": 1,
        "updatedAt": 2,
        "dependents": spec.dependents,
        "reportCount": spec.report_count,
        "outstandingExecution": false,
    });
    if let Some(target) = spec.replaced_by {
        obj["replacedByTaskKey"] = json!(target);
    }
    if let Some(session) = spec.actor_session_id {
        obj["actorSessionId"] = json!(session);
    }
    if let Some(session) = spec.report_session_id {
        obj["report"] = json!({
            "id": format!("rep-{}", spec.id),
            "taskKey": spec.key,
            "sessionId": session,
            "outcome": "completed",
            "excerpt": "Summary excerpt",
            "createdAt": 2,
        });
    }
    serde_json::from_value(obj).expect("valid task fixture")
}

fn plain_task(
    id: &str,
    key: &str,
    title: &str,
    status: &str,
    blocked_by: &[&str],
    order: u64,
    dependents: u64,
) -> Task {
    build_task(TaskSpec {
        id,
        key,
        title,
        role: "developer",
        status,
        blocked_by,
        order,
        dependents,
        report_count: 0,
        replaced_by: None,
        actor_session_id: None,
        report_session_id: None,
    })
}

fn rail_for(tasks: Vec<Task>) -> super::graph::RailLayout {
    let rows: Vec<Rc<Task>> = tasks.into_iter().map(Rc::new).collect();
    let mut keys = HashMap::new();
    for (idx, task) in rows.iter().enumerate() {
        keys.entry(task.key.clone()).or_insert(idx);
    }
    build_rail_layout(&rows, &keys)
}

#[test]
fn diamond_dag_rail_packs_lanes_and_hands_off_chains_continuously() {
    let layout = rail_for(vec![
        plain_task("t1", "spec", "Spec", "completed", &[], 0, 2),
        plain_task("t2", "backend", "Backend", "queued", &["spec"], 1, 1),
        plain_task("t3", "ui", "UI", "needs-input", &["spec"], 2, 1),
        plain_task("t4", "tests", "Tests", "blocked", &["backend", "ui"], 3, 1),
        plain_task("t5", "release", "Release", "blocked", &["tests"], 4, 0),
    ]);

    assert!(layout.linked);
    assert_eq!(layout.lane_count, 2);
    assert_eq!(
        layout.width,
        (FIRST_LANE + LANE_STEP + LANE_MARGIN).max(MISSION_GRAPH_WIDTH)
    );

    // Row 0 (`spec`) starts lane 0 descending to row 2 (`ui`).
    let row0 = layout.row(0).expect("row 0 rail");
    assert_eq!(row0.lanes.len(), 1);
    assert_eq!(row0.lanes[0].x, FIRST_LANE);
    assert_eq!(row0.lanes[0].span, RailVertical::AnchorToBottom);
    assert_eq!(row0.horizontal_from, Some(FIRST_LANE));

    // Row 1 (`backend`) receives lane 0 passing through (`spec` -> `ui`) and starts lane 1.
    let row1 = layout.row(1).expect("row 1 rail");
    assert_eq!(row1.lanes.len(), 2);
    assert_eq!(row1.lanes[0].span, RailVertical::Through);
    assert_eq!(row1.lanes[1].span, RailVertical::AnchorToBottom);
    assert_eq!(row1.horizontal_from, Some(FIRST_LANE));

    // Row 2 (`ui`) ends `spec`'s span on lane 0 and immediately reuses lane 0 toward row 3,
    // merging TopToAnchor + AnchorToBottom into a continuous `Through` rail.
    let row2 = layout.row(2).expect("row 2 rail");
    assert_eq!(row2.lanes[0].span, RailVertical::Through);
    assert_eq!(row2.lanes[1].span, RailVertical::Through);

    // Row 3 (`tests`) terminates lane 0 & lane 1 and continues on lane 0 toward row 4.
    let row3 = layout.row(3).expect("row 3 rail");
    assert_eq!(row3.lanes[0].span, RailVertical::Through);
    assert_eq!(row3.lanes[1].span, RailVertical::TopToAnchor);

    // Row 4 (`release`) terminates cleanly at `TopToAnchor`.
    let row4 = layout.row(4).expect("row 4 rail");
    assert_eq!(row4.lanes.len(), 1);
    assert_eq!(row4.lanes[0].span, RailVertical::TopToAnchor);
    assert_eq!(row4.horizontal_from, Some(FIRST_LANE));
}

#[test]
fn unlinked_roots_hide_rail_and_empty_plan_is_safe() {
    let empty = rail_for(Vec::new());
    assert!(!empty.linked);
    assert!(empty.row(0).is_none());

    let flat = rail_for(vec![
        plain_task("t1", "a", "A", "ready", &[], 0, 0),
        plain_task("t2", "b", "B", "completed", &[], 1, 0),
    ]);
    assert!(!flat.linked);
    assert!(flat.row(0).is_none());
    assert!(flat.row(1).is_none());
}

#[test]
fn omitted_dependencies_dependents_and_self_loop_match_solid_parity() {
    // Self-loop-only plan MUST still be `linked` (Solid `mission-task-tree.tsx:115`) and draw
    // a short horizontal arm without inflating `omitted_dependents`.
    let self_only = rail_for(vec![plain_task(
        "t0",
        "loop",
        "Loop",
        "ready",
        &["loop"],
        0,
        1,
    )]);
    assert!(self_only.linked);
    let r0 = self_only.row(0).expect("self-loop rail");
    assert!(r0.lanes.is_empty());
    assert_eq!(r0.horizontal_from, Some(FIRST_LANE));
    assert!(!r0.omitted_up);
    assert!(!r0.omitted_down);
    assert_eq!(self_only.omitted_counts(0), (0, 0));

    // Off-page dependencies and dependents produce dashed stubs and exact omitted counts.
    let partial = rail_for(vec![
        plain_task("t1", "a", "A", "blocked", &["missing-1", "missing-2"], 0, 3),
        plain_task("t2", "b", "B", "blocked", &["a", "b"], 1, 2),
    ]);
    assert!(partial.linked);
    assert_eq!(partial.omitted_counts(0), (2, 2)); // 3 total - 1 shown (`b`) = 2 omitted
    assert_eq!(partial.omitted_counts(1), (0, 1)); // 2 total - 1 shown (self-loop `b`) = 1 omitted

    let rail_a = partial.row(0).expect("row a");
    assert!(rail_a.omitted_up);
    assert!(rail_a.omitted_down);
    let rail_b = partial.row(1).expect("row b");
    assert!(!rail_b.omitted_up);
    assert!(rail_b.omitted_down);
}

#[test]
fn tarjan_scc_marks_only_true_cycle_members_and_cyclic_rail_is_bounded() {
    // Graph: 0 -> 1 -> 2 -> 1 (cycle {1, 2}), 2 -> 3 (acyclic downstream), 4 -> 4 (self-loop).
    let out = vec![vec![1], vec![2], vec![1, 3], vec![], vec![]];
    let self_loops = vec![false, false, false, false, true];
    let in_cycle = cycle_members(&out, &self_loops);
    assert!(!in_cycle[0], "upstream node is not in cycle");
    assert!(in_cycle[1], "cycle member 1");
    assert!(in_cycle[2], "cycle member 2");
    assert!(!in_cycle[3], "downstream acyclic node is NOT in cycle");
    assert!(in_cycle[4], "self-loop is in cycle");

    // Verify `build_rail_layout` stays bounded and connects backward cycle edges cleanly.
    let layout = rail_for(vec![
        plain_task("t0", "up", "Up", "completed", &[], 0, 1),
        plain_task("t1", "c1", "C1", "blocked", &["up", "c2"], 1, 1),
        plain_task("t2", "c2", "C2", "blocked", &["c1"], 2, 2),
        plain_task("t3", "down", "Down", "blocked", &["c2"], 3, 0),
    ]);
    assert!(layout.linked);
    assert!(layout.lane_count <= MAX_RAIL_LANES);
    assert!(layout.row(1).expect("c1 rail").horizontal_from.is_some());
    assert!(layout.row(2).expect("c2 rail").horizontal_from.is_some());
    assert!(layout.row(3).expect("down rail").horizontal_from.is_some());
}

#[test]
fn lane_overflow_never_merges_unrelated_edges_and_degrades_to_dashed_stubs() {
    // 18 independent parallel edges all crossing rows 0..35 simultaneously (> MAX_RAIL_LANES=12).
    // Edges 0..12 allocate the 12 lanes; edges 12..18 MUST NOT share any occupied lane and must
    // instead set dashed omitted stubs at both endpoints without changing off-page `omitted_counts`.
    let count = 18usize;
    let mut tasks = Vec::with_capacity(count * 2);
    for i in 0..count {
        tasks.push(plain_task(
            &format!("s-{i}"),
            &format!("src-{i}"),
            &format!("Source {i}"),
            "ready",
            &[],
            i as u64,
            1,
        ));
    }
    for i in 0..count {
        tasks.push(plain_task(
            &format!("d-{i}"),
            &format!("dst-{i}"),
            &format!("Dest {i}"),
            "blocked",
            &[&format!("src-{i}")],
            (count + i) as u64,
            0,
        ));
    }

    let layout = rail_for(tasks);
    assert!(layout.linked);
    assert_eq!(layout.lane_count, MAX_RAIL_LANES);

    // First 12 sources own distinct lanes without overflow stubs.
    let mut used_lanes = HashSet::new();
    for i in 0..MAX_RAIL_LANES {
        let src_rail = layout.row(i).expect("src rail");
        assert!(src_rail.horizontal_from.is_some());
        assert!(!src_rail.omitted_down, "allocated edge {i} needs no stub");
        let x = src_rail.horizontal_from.unwrap();
        assert!(used_lanes.insert(x.to_bits()), "lane x must be unique");
    }

    // Overflowed sources 12..18 and their targets MUST NOT join any occupied lane; they draw
    // dashed stubs instead, while off-page omitted counts stay 0 (all tasks are loaded).
    for i in MAX_RAIL_LANES..count {
        let src_rail = layout.row(i).expect("overflow src rail");
        assert!(
            src_rail.horizontal_from.is_none(),
            "overflow src {i} must not attach to another source's lane"
        );
        assert!(
            src_rail.omitted_down,
            "overflow src {i} emits downward stub"
        );
        assert_eq!(layout.omitted_counts(i), (0, 0));

        let dst_rail = layout.row(count + i).expect("overflow dst rail");
        assert!(
            dst_rail.horizontal_from.is_none(),
            "overflow dst {i} must not attach to another source's lane"
        );
        assert!(dst_rail.omitted_up, "overflow dst {i} emits upward stub");
        assert_eq!(layout.omitted_counts(count + i), (0, 0));
    }
}

#[test]
fn duplicate_keys_and_blocked_by_entries_are_deduplicated() {
    let layout = rail_for(vec![
        plain_task("t1", "root", "Root", "completed", &[], 0, 1),
        plain_task(
            "t2",
            "child",
            "Child",
            "blocked",
            &["root", "root", "missing", "missing"],
            1,
            0,
        ),
    ]);
    assert!(layout.linked);
    assert_eq!(layout.lane_count, 1);
    assert_eq!(layout.omitted_counts(1), (1, 0));
}

#[test]
fn row_state_classification_icons_and_mark_tones_match_solid_css_verbatim() {
    let mut actors = HashMap::new();
    actors.insert("ses-coord".to_owned(), ActorState::Running);
    actors.insert("ses-run".to_owned(), ActorState::Running);
    actors.insert("ses-bg".to_owned(), ActorState::Background);
    actors.insert("ses-perm".to_owned(), ActorState::Permission);
    actors.insert("ses-form".to_owned(), ActorState::Form);
    actors.insert("ses-unknown".to_owned(), ActorState::Unknown);
    actors.insert("ses-conv".to_owned(), ActorState::Running);

    // 1. Open question (`asked = true`) always wins first -> Input.
    let ready = plain_task("t-ready", "ready", "Ready", "ready", &[], 0, 0);
    assert_eq!(
        classify_row_state(&ready, "ses-coord", Some(&actors), None, true),
        GraphNodeState::Input
    );

    // 2. Declared actor overrides conversation; coordinator session is never treated as worker.
    let coord_task = build_task(TaskSpec {
        id: "t-coord",
        key: "coord",
        title: "Coord",
        role: "developer",
        status: "queued",
        blocked_by: &[],
        order: 1,
        dependents: 0,
        report_count: 0,
        replaced_by: None,
        actor_session_id: Some("ses-coord"),
        report_session_id: None,
    });
    assert_eq!(
        classify_row_state(&coord_task, "ses-coord", Some(&actors), None, false),
        GraphNodeState::Assigned
    );

    // 3. Natively delegated task with no declared actor falls back to its owned conversation.
    let native_task = build_task(TaskSpec {
        id: "t-native",
        key: "native",
        title: "Native",
        role: "developer",
        status: "queued",
        blocked_by: &[],
        order: 2,
        dependents: 0,
        report_count: 0,
        replaced_by: None,
        actor_session_id: None,
        report_session_id: Some("ses-conv"),
    });
    assert_eq!(
        classify_row_state(
            &native_task,
            "ses-coord",
            Some(&actors),
            Some("ses-conv"),
            false
        ),
        GraphNodeState::Active
    );

    // 4. ActorState::Unknown falls back to conversation activity.
    let unknown_actor = build_task(TaskSpec {
        id: "t-unk",
        key: "unk",
        title: "Unknown",
        role: "developer",
        status: "queued",
        blocked_by: &[],
        order: 3,
        dependents: 0,
        report_count: 0,
        replaced_by: None,
        actor_session_id: Some("ses-unknown"),
        report_session_id: None,
    });
    assert_eq!(
        classify_row_state(
            &unknown_actor,
            "ses-coord",
            Some(&actors),
            Some("ses-conv"),
            false
        ),
        GraphNodeState::Active
    );

    // 5. All 9 states: exact Solid `mission-task-tree.tsx` ICONS and `mission-task-tree.css` tones.
    let retired = build_task(TaskSpec {
        id: "t-ret",
        key: "ret",
        title: "Retired",
        role: "developer",
        status: "ready",
        blocked_by: &[],
        order: 4,
        dependents: 0,
        report_count: 0,
        replaced_by: Some("replacement"),
        actor_session_id: None,
        report_session_id: None,
    });
    let cases = [
        (
            plain_task("1", "done", "Done", "completed", &[], 0, 0),
            Some(ActorState::Permission),
            GraphNodeState::Done,
            "lucide-check",
            StatusTone::Idle,
            StatusTone::Completed,
        ),
        (
            plain_task("2", "act", "Active", "queued", &[], 1, 0),
            Some(ActorState::Background),
            GraphNodeState::Active,
            "lucide-circle-dot",
            StatusTone::Running,
            StatusTone::Running,
        ),
        (
            plain_task("3", "inp", "Input", "queued", &[], 2, 0),
            Some(ActorState::Form),
            GraphNodeState::Input,
            "lucide-message-circle-question",
            StatusTone::Blocked,
            StatusTone::Blocked,
        ),
        (
            plain_task("4", "asg", "Assigned", "dispatching", &[], 3, 0),
            None,
            GraphNodeState::Assigned,
            "lucide-circle",
            StatusTone::Prepared,
            StatusTone::Prepared,
        ),
        (
            plain_task("5", "rdy", "Ready", "ready", &[], 4, 0),
            None,
            GraphNodeState::Ready,
            "lucide-circle",
            StatusTone::Prepared,
            StatusTone::Prepared,
        ),
        (
            plain_task("6", "wait", "Waiting", "blocked", &[], 5, 0),
            None,
            GraphNodeState::Waiting,
            "lucide-clock",
            StatusTone::Prepared,
            StatusTone::Neutral,
        ),
        (
            plain_task("7", "blk", "Blocked", "needs-input", &[], 6, 0),
            None,
            GraphNodeState::Blocked,
            "lucide-triangle-alert",
            StatusTone::Idle,
            StatusTone::Blocked,
        ),
        (
            plain_task("8", "fail", "Failed", "failed", &[], 7, 0),
            None,
            GraphNodeState::Failed,
            "lucide-circle-x",
            StatusTone::Idle,
            StatusTone::Failed,
        ),
        (
            retired,
            Some(ActorState::Running),
            GraphNodeState::Retired,
            "lucide-circle-slash",
            StatusTone::Idle,
            StatusTone::Idle,
        ),
    ];

    with_locale("en", || {
        for (task, activity, expected_state, expected_icon, expected_mark, expected_badge) in cases
        {
            let state = classify_node_state(&task, activity);
            assert_eq!(state, expected_state);
            let meta = state.meta();
            assert_eq!(meta.glyph.name, expected_icon);
            assert_eq!(meta.mark_tone, expected_mark);
            assert_eq!(meta.badge_tone, expected_badge);
        }
    });
}

#[test]
fn observation_actor_states_ranks_permission_over_running_over_queued_over_unknown() {
    let mut obs = Observation::default();
    let page = Activity {
        revision: 3,
        observed_at: 42.0,
        window: Window {
            order: "ord".into(),
            offset: 0,
            end: 4,
            total: 4,
        },
        coverage: Coverage::Observed,
        requests: Coverage::Observed,
        actors: vec![
            Actor {
                session_id: "ses-1".into(),
                title: "A".into(),
                state: ActorState::Unknown,
                request: None,
            },
            Actor {
                session_id: "ses-1".into(),
                title: "A".into(),
                state: ActorState::Queued,
                request: None,
            },
            Actor {
                session_id: "ses-1".into(),
                title: "A".into(),
                state: ActorState::Running,
                request: None,
            },
            Actor {
                session_id: "ses-1".into(),
                title: "A".into(),
                state: ActorState::Running,
                request: Some(ActorState::Permission),
            },
            Actor {
                session_id: "ses-2".into(),
                title: "B".into(),
                state: ActorState::Queued,
                request: None,
            },
            Actor {
                session_id: "ses-2".into(),
                title: "B".into(),
                state: ActorState::Background,
                request: None,
            },
        ],
    };
    obs.fixture_page(page);
    let states = obs.actor_states();
    assert_eq!(states.get("ses-1"), Some(&ActorState::Permission));
    assert_eq!(states.get("ses-2"), Some(&ActorState::Background));
}

#[test]
fn omitted_text_covers_all_10_locales_and_rtl_gutter_mirrors_horizontally() {
    let locales = [
        "en", "fr", "de", "es", "he", "ja", "ne", "ru", "tr", "zh-Hans",
    ];
    for lang in locales {
        let one = omitted_text(lang, 1, 0).expect("singular omitted dep");
        let both = omitted_text(lang, 2, 3).expect("plural deps and dependents");
        assert!(one.contains('1'), "locale {lang} omitted dep: {one}");
        assert!(
            both.contains('2') && both.contains('3'),
            "locale {lang}: {both}"
        );
        assert!(both.contains(" · "));
        assert!(catalogue::message(lang, "missionsPanel.task.done").is_some());
        assert!(catalogue::message(lang, "missionsPanel.task.assigned").is_some());
    }
    assert!(omitted_text("en", 0, 0).is_none());

    // Verify `mirror_x` arithmetic.
    assert_eq!(mirror_x(30.0, FIRST_LANE, 1.0, false), 14.0);
    assert_eq!(mirror_x(30.0, FIRST_LANE, 1.0, true), 15.0);

    // Verify actual rendered `task_rail_gutter` geometry in both LTR and RTL (`he`).
    let layout = rail_for(vec![
        plain_task("t1", "a", "A", "completed", &[], 0, 1),
        plain_task("t2", "b", "B", "ready", &["a"], 1, 0),
    ]);
    let row0 = layout.row(0).expect("row 0").clone();

    let mut ltr_rt = Runtime::new(
        row0.clone(),
        |rail, _| task_rail_gutter("rail-ltr".into(), rail, false),
        (100.0, 60.0),
        Env::new(false, 1.0),
    );
    ltr_rt.frame(0.0);
    let ltr_arm = ltr_rt
        .elements()
        .into_iter()
        .find(|e| e.path.ends_with("rail-ltr/#1"))
        .expect("LTR horizontal arm");

    let mut rtl_rt = Runtime::new(
        row0.clone(),
        |rail, _| task_rail_gutter("rail-rtl".into(), rail, true),
        (100.0, 60.0),
        Env::new(false, 1.0),
    );
    rtl_rt.frame(0.0);
    let rtl_arm = rtl_rt
        .elements()
        .into_iter()
        .find(|e| e.path.ends_with("rail-rtl/#1"))
        .expect("RTL horizontal arm");

    let [lx, ly, lw, _] = ltr_arm.rect;
    let [rx, ry, rw, _] = rtl_arm.rect;
    assert_eq!(lx, FIRST_LANE);
    assert_eq!(ly, ROW_ANCHOR_Y);
    assert_eq!(lw, row0.width - FIRST_LANE);
    assert_eq!(rx, 0.0);
    assert_eq!(ry, ROW_ANCHOR_Y);
    assert_eq!(rw, row0.width - FIRST_LANE);
}

#[test]
fn task_rows_ui_mounts_rail_handles_expanded_preview_actions_and_virtualized_plans() {
    struct Host {
        rows: Rc<TaskRows>,
        locale: &'static str,
        open_task: Option<String>,
        opened_session: Option<String>,
        expanded: HashSet<String>,
        actors: Rc<HashSet<String>>,
        actor_states: Rc<HashMap<String, ActorState>>,
    }

    let linked_rows = Rc::new(TaskRows::new(vec![
        build_task(TaskSpec {
            id: "tsk_1",
            key: "k-1",
            title: "Spec",
            role: "technical-architect",
            status: "completed",
            blocked_by: &[],
            order: 0,
            dependents: 1,
            report_count: 1,
            replaced_by: None,
            actor_session_id: None,
            report_session_id: Some("ses-arch"),
        }),
        plain_task("tsk_2", "k-2", "Backend", "completed", &[], 1, 1),
        plain_task("tsk_3", "k-3", "Design", "completed", &[], 2, 1),
        plain_task("tsk_4", "k-4", "Docs", "completed", &[], 3, 1),
        plain_task("tsk_5", "k-5", "QA", "completed", &[], 4, 1),
        build_task(TaskSpec {
            id: "tsk_6",
            key: "k-6",
            title: "Ship",
            role: "developer",
            status: "queued",
            blocked_by: &["k-1", "k-2", "k-3", "k-4", "k-5", "ext-1"],
            order: 5,
            dependents: 0,
            report_count: 0,
            replaced_by: None,
            actor_session_id: Some("ses-worker"),
            report_session_id: None,
        }),
    ]));

    assert!(linked_rows.rail().linked);

    let mut actor_set = HashSet::new();
    actor_set.insert("ses-worker".to_owned());
    let mut state_map = HashMap::new();
    state_map.insert("ses-worker".to_owned(), ActorState::Running);

    let host = Host {
        rows: linked_rows,
        locale: "en",
        open_task: None,
        opened_session: None,
        expanded: HashSet::new(),
        actors: Rc::new(actor_set),
        actor_states: Rc::new(state_map),
    };

    let mut rt = Runtime::new(
        host,
        |h: &Host, _| {
            with_locale(h.locale, || {
                let on_open = Rc::new(
                    |h: &mut Host, id: String, _key: String, _tx: &mut rune::Tx| {
                        h.open_task = Some(id);
                    },
                );
                let on_conv = Rc::new(|h: &mut Host, session: String, _tx: &mut rune::Tx| {
                    h.opened_session = Some(session);
                });
                let on_expand = Rc::new(|h: &mut Host, id: String, _tx: &mut rune::Tx| {
                    if !h.expanded.remove(&id) {
                        h.expanded.insert(id);
                    }
                });
                col()
                    .full_width()
                    .full_height()
                    .child(h.rows.view_with_expandable(
                        h.open_task.clone(),
                        Some(on_open),
                        Some(("ses-coord".to_owned(), h.actors.clone(), on_conv)),
                        Some(Rc::new(h.expanded.clone())),
                        Some(on_expand),
                        Some(("ses-coord".to_owned(), h.actor_states.clone())),
                    ))
            })
        },
        (420.0, 640.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.0);

    // Rail gutter mounts for every linked row and aligns vertically with the row height.
    let rect_of = |rt: &Runtime<Host>, key: &str| {
        rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("missing element {key}"))
            .rect
    };
    let rail_1 = rect_of(&rt, "mission-task-rail-tsk_1");
    let row_1 = rect_of(&rt, "mission-task-tsk_1");
    assert_eq!(rail_1[3], row_1[3]);
    assert!(rt.find("mission-task-rail-tsk_6").is_some());

    // Inline blockedBy lists only the first 3 loaded titles + `+2` (no raw off-page key `ext-1`),
    // while the off-page omission appears cleanly in the row's accessible description.
    let a11y_text = rt.accessibility_json().to_string();
    assert!(
        a11y_text.contains(&omitted_text("en", 1, 0).unwrap()),
        "a11y={a11y_text}"
    );
    assert!(a11y_text.contains("+2"), "bounded +2 overflow summary");
    assert!(
        !a11y_text.contains("ext-1"),
        "off-page raw key must not leak into inline text"
    );

    // Expanding task 1 stretches its rail seamlessly through the expanded preview box.
    let (ex, ey) = rt.find("mission-task-expand-tsk_1").expect("expand btn");
    rt.pointer_down(ex, ey);
    rt.pointer_up(ex, ey);
    rt.frame(0.02);
    assert!(rt.find("mission-task-preview-tsk_1").is_some());
    let expanded_rail = rect_of(&rt, "mission-task-rail-tsk_1");
    let expanded_row = rect_of(&rt, "mission-task-tsk_1");
    assert!(expanded_rail[3] > row_1[3]);
    assert_eq!(expanded_rail[3], expanded_row[3]);

    // Clicking the eye opens Mission Reader target, and clicking conversation opens worker session.
    let (eyex, eyey) = rt.find("mission-task-eye-tsk_6").expect("eye btn");
    rt.pointer_down(eyex, eyey);
    rt.pointer_up(eyex, eyey);
    let (ox, oy) = rt.find("mission-task-open-tsk_6").expect("open btn");
    rt.pointer_down(ox, oy);
    rt.pointer_up(ox, oy);
    rt.frame(0.02);
    assert_eq!(rt.state.open_task.as_deref(), Some("tsk_6"));
    assert_eq!(rt.state.opened_session.as_deref(), Some("ses-worker"));

    // Switching to an unlinked mission removes the rail completely.
    let unlinked = Rc::new(TaskRows::new(vec![
        plain_task("u1", "solo-1", "Solo 1", "ready", &[], 0, 0),
        plain_task("u2", "solo-2", "Solo 2", "completed", &[], 1, 0),
    ]));
    rt.update(move |h, _| h.rows = unlinked.clone());
    rt.frame(0.02);
    assert!(rt.find("mission-task-rail-u1").is_none());
    assert!(rt.find("mission-task-u1").is_some());

    // Virtualized path (> 60 rows) also mounts the left dependency rail on visible rows.
    let big_tasks: Vec<Task> = (0..70)
        .map(|i| {
            let dep = (i > 0).then(|| format!("v-{}", i - 1));
            let deps: Vec<&str> = dep.as_deref().into_iter().collect();
            plain_task(
                &format!("vt-{i}"),
                &format!("v-{i}"),
                &format!("Virtual Task {i}"),
                if i == 0 { "completed" } else { "blocked" },
                &deps,
                i as u64,
                u64::from(i < 69),
            )
        })
        .collect();
    let virtual_rows = Rc::new(TaskRows::new(big_tasks));
    let mut vrt =
        Runtime::new(
            virtual_rows,
            |rows: &Rc<TaskRows>, _| {
                with_locale("en", || {
                    col()
                        .full_width()
                        .full_height()
                        .scroll(ScrollSpec {
                            stick_bottom: false,
                        })
                        .child(rows.view_with_expandable::<Rc<TaskRows>>(
                            None, None, None, None, None, None,
                        ))
                })
            },
            (420.0, 400.0),
            Env::new(false, 1.0),
        );
    for _ in 0..8 {
        vrt.frame(1.0 / 60.0);
    }
    assert!(
        vrt.find("mission-task-rail-vt-0").is_some(),
        "virtualized >60-row plan mounts dependency rail on visible rows"
    );
    assert!(
        vrt.find("mission-task-vt-69").is_none(),
        "tail row stays virtualized offscreen"
    );
}
