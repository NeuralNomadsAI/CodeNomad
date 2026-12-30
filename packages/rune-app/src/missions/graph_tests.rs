//! Unit and UI integration tests for the Missions left dependency rail (`graph.rs`).
use super::{
    graph::{MAX_RAIL_LANES, build_rail_layout, omitted_text},
    task_rows::TaskRows,
};
use crate::strings::with_locale;
use codenomad_client::missions::Task;
use rune::{Env, Runtime, ScrollSpec, col};
use rune_theme_codenomad::{
    catalogue,
    layout::{self, Layout},
    missions::{FIRST_LANE, LANE_MARGIN, LANE_STEP, MISSION_GRAPH_WIDTH, RailVertical},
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
        plain_task("t2", "backend", "Backend", "dispatching", &["spec"], 1, 1),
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
fn cyclic_graph_rail_stays_bounded_and_connects_backward_edges() {
    // Verify `build_rail_layout` stays bounded and connects cyclic backward edges cleanly
    // without hanging or losing downstream task links.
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
fn omitted_text_covers_all_locales() {
    for &lang in rune_theme_codenomad::catalogue::SUPPORTED_LOCALES {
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
}

#[test]
fn task_rows_ui_mounts_rail_selects_rows_and_virtualizes_large_plans() {
    struct Host {
        rows: Rc<TaskRows>,
        locale: &'static str,
        selected_task: Option<String>,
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
            status: "dispatching",
            blocked_by: &["k-1", "k-2", "k-3", "k-4", "k-5", "ext-1"],
            order: 5,
            dependents: 0,
            report_count: 0,
            actor_session_id: Some("ses-worker"),
            report_session_id: None,
        }),
    ]));

    assert!(linked_rows.rail().linked);

    let host = Host {
        rows: linked_rows,
        locale: "en",
        selected_task: None,
    };

    let mut rt = Runtime::new(
        host,
        |h: &Host, _| {
            with_locale(h.locale, || {
                let on_select = Rc::new(
                    |h: &mut Host, id: String, _key: String, _tx: &mut rune::Tx| {
                        h.selected_task = Some(id);
                    },
                );
                col().full_width().full_height().child(h.rows.view_tasks(
                    h.selected_task.clone(),
                    Some(on_select),
                    None,
                    Rc::default(),
                ))
            })
        },
        (420.0, 640.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.0);

    assert!(rt.find("mission-task-rail-tsk_1").is_some());
    assert!(rt.find("mission-task-tsk_1").is_some());
    assert!(rt.find("mission-task-rail-tsk_6").is_some());

    // Off-page omission appears in the row's accessible description; zero per-row controls or chips.
    let a11y_text = rt.accessibility_json().to_string();
    assert!(
        a11y_text.contains(&omitted_text("en", 1, 0).unwrap()),
        "a11y={a11y_text}"
    );
    assert!(
        !a11y_text.contains("ext-1"),
        "off-page raw key must not leak into inline text"
    );
    assert!(rt.find("mission-task-expand-tsk_1").is_none());
    assert!(rt.find("mission-task-eye-tsk_6").is_none());
    assert!(rt.find("mission-task-open-tsk_6").is_none());

    // Clicking a task row selects that task cleanly.
    let (sx, sy) = rt
        .find("mission-task-select-tsk_6")
        .expect("task select btn");
    rt.pointer_down(sx, sy);
    rt.pointer_up(sx, sy);
    rt.frame(0.02);
    assert_eq!(rt.state.selected_task.as_deref(), Some("tsk_6"));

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
    let mut vrt = Runtime::new(
        virtual_rows,
        |rows: &Rc<TaskRows>, _| {
            with_locale("en", || {
                col()
                    .full_width()
                    .full_height()
                    .scroll(ScrollSpec {
                        stick_bottom: false,
                    })
                    .child(rows.view::<Rc<TaskRows>>())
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

#[test]
fn retired_completed_row_is_marked_retired_without_unseen_dot_and_preserves_missing_active_dependents()
 {
    use super::task_rows::TaskMarks;
    use crate::test_ui::find_node;

    let retired_rail = rail_for(vec![
        plain_task("a", "a", "A", "completed", &[], 0, 1),
        build_task(TaskSpec {
            id: "old",
            key: "old",
            title: "Old",
            role: "specialist",
            status: "completed",
            blocked_by: &["a"],
            order: 1,
            dependents: 0,
            report_count: 0,
            actor_session_id: None,
            report_session_id: None,
        }),
    ]);
    assert_eq!(retired_rail.omitted_counts(0), (0, 0));

    let retired_dep = || -> Task {
        serde_json::from_value(json!({
            "id": "old", "key": "old", "title": "Old", "role": "specialist",
            "status": "completed", "retired": true, "blockedBy": ["a"], "order": 1,
            "createdAt": 1, "updatedAt": 11, "dependents": 0,
            "reportCount": 0, "outstandingExecution": false
        }))
        .unwrap()
    };
    let active_dep: Task = serde_json::from_value(json!({
        "id": "active", "key": "active", "title": "Active", "role": "specialist",
        "status": "completed", "retired": false, "blockedBy": [], "order": 2,
        "createdAt": 1, "updatedAt": 11, "dependents": 0,
        "reportCount": 0, "outstandingExecution": false
    }))
    .unwrap();
    let only_retired = rail_for(vec![
        plain_task("a", "a", "A", "completed", &[], 0, 1),
        retired_dep(),
    ]);
    assert_eq!(only_retired.omitted_counts(0), (0, 1));

    struct Harness {
        rows: Rc<TaskRows>,
        seen: super::TaskSeen,
        selected: Option<String>,
    }
    let mut seen = super::TaskSeen::default();
    seen.seed(10.0);
    let mut rt = Runtime::new(
        Harness {
            rows: Rc::new(TaskRows::new(vec![retired_dep(), active_dep])),
            seen,
            selected: None,
        },
        |state, cx| {
            layout::render(cx, |_| {
                with_locale("en", || {
                    state.rows.view_tasks(
                        None,
                        Some(Rc::new(|h: &mut Harness, id, _, _| {
                            h.selected = Some(id);
                        })),
                        Some(TaskMarks {
                            mission: "mission".into(),
                            seen: state.seen.clone(),
                            acknowledge: Rc::new(|_, _, _, _| {}),
                        }),
                        Rc::default(),
                    )
                })
            })
        },
        (360.0, 240.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.0);
    assert!(rt.find("mission-task-seen-old").is_none());
    assert!(rt.find("mission-task-seen-active").is_some());

    let tree = rt.accessibility_json();
    let old_desc = find_node(&tree, "mission-task-select-old")
        .expect("retired row")
        .get("description")
        .and_then(|v| v.as_str())
        .unwrap_or_default();
    assert!(
        old_desc.contains("Done") && old_desc.contains("Retired"),
        "old_desc={old_desc}"
    );
    let active_desc = find_node(&tree, "mission-task-select-active")
        .expect("active row")
        .get("description")
        .and_then(|v| v.as_str())
        .unwrap_or_default();
    assert!(
        active_desc.contains("Done") && !active_desc.contains("Retired"),
        "active_desc={active_desc}"
    );

    let (x, y) = rt.find("mission-task-select-old").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.0);
    assert_eq!(rt.state.selected.as_deref(), Some("old"));
}
