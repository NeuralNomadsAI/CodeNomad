use super::super::{
    tests::{page, panel, summary},
    *,
};

#[test]
fn recursive_mission_tree_orders_children_safely_with_cycles_and_zero_task_parents() {
    use crate::missions::panel as view;
    use rune::{Env, Runtime};

    let make = |id: &str, title: &str, parent: Option<&str>, task_count: Option<u64>| {
        let mut row = summary(id, title);
        row.parent_id = parent.map(str::to_owned);
        row.task_count = task_count;
        row
    };
    let rows = vec![
        make("r1", "Root", None, Some(0)),
        make("c1", "Child 1", Some("r1"), Some(0)),
        make("g1", "Grandchild", Some("c1"), Some(0)),
        make("c2", "Child 2", Some("r1"), Some(0)),
        make("o1", "Orphan", Some("missing"), Some(0)),
        make("s1", "SelfLoop", Some("s1"), Some(0)),
        make("cyc_a", "Cycle A", Some("cyc_b"), Some(0)),
        make("cyc_b", "Cycle B", Some("cyc_a"), Some(0)),
    ];
    let refs: Vec<&Summary> = rows.iter().collect();

    // Collapsed: children and cycle descendants stay hidden behind their roots.
    let collapsed = project_mission_tree(&refs, &HashSet::new(), false);
    let collapsed_ids: Vec<(&str, usize, bool)> = collapsed
        .iter()
        .map(|n| (n.summary.id.as_str(), n.depth, n.has_children))
        .collect();
    assert_eq!(
        collapsed_ids,
        vec![
            ("r1", 0, true),
            ("o1", 0, false),
            ("s1", 0, false),
            ("cyc_a", 0, true),
        ]
    );

    // Expanded r1 and cyc_a: deterministic DFS order and cycle termination.
    let expanded_set: HashSet<String> = ["r1".into(), "cyc_a".into()].into_iter().collect();
    let expanded = project_mission_tree(&refs, &expanded_set, false);
    let expanded_ids: Vec<(&str, usize, bool, usize, usize)> = expanded
        .iter()
        .map(|n| {
            (
                n.summary.id.as_str(),
                n.depth,
                n.has_children,
                n.pos_in_set,
                n.set_size,
            )
        })
        .collect();
    assert_eq!(
        expanded_ids,
        vec![
            ("r1", 0, true, 1, 4),
            ("c1", 1, true, 1, 2),
            ("c2", 1, false, 2, 2),
            ("o1", 0, false, 2, 4),
            ("s1", 0, false, 3, 4),
            ("cyc_a", 0, true, 4, 4),
            ("cyc_b", 1, false, 1, 1),
        ]
    );

    // Search filter active: descendants nest immediately beneath parents even when collapsed.
    let filtered = project_mission_tree(&refs[..4], &HashSet::new(), true);
    let filtered_ids: Vec<(&str, usize)> = filtered
        .iter()
        .map(|n| (n.summary.id.as_str(), n.depth))
        .collect();
    assert_eq!(
        filtered_ids,
        vec![("r1", 0), ("c1", 1), ("g1", 2), ("c2", 1)]
    );

    // UI rendering: a parent with task_count == Some(0) and sub-Missions still has a chevron
    // that expands and exposes its child sub-Mission at tree level 2.
    let mut state = panel();
    state.fixture_seed_summaries(
        "project",
        vec![
            make("r1", "Root", None, Some(0)),
            make("c1", "Child 1", Some("r1"), Some(0)),
        ],
    );
    let mut rt = Runtime::new(
        (state, TextEdit::new("")),
        |s, _| {
            crate::strings::with_locale("en", || {
                view(&s.0, |s: &mut (Panel, TextEdit)| (Some(&mut s.0), &mut s.1))
            })
        },
        (360.0, 480.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    assert!(
        rt.find("mission-row-expand-r1").is_some(),
        "zero-task parent with child sub-Mission must render an expand chevron"
    );
    assert!(rt.find("mission-row-c1").is_none());

    let (ex, ey) = rt.find("mission-row-expand-r1").unwrap();
    rt.pointer_down(ex, ey);
    rt.pointer_up(ex, ey);
    rt.frame(0.02);
    assert!(rt.find("mission-row-c1").is_some());
    fn find_key<'a>(tree: &'a serde_json::Value, key: &str) -> Option<&'a serde_json::Value> {
        if tree["key"] == key {
            Some(tree)
        } else {
            tree["children"]
                .as_array()?
                .iter()
                .find_map(|child| find_key(child, key))
        }
    }
    let tree = rt.accessibility_json();
    let root_node = find_key(&tree, "mission-row-r1").expect("root mission tree-item");
    let child_node = find_key(&tree, "mission-row-c1").expect("child mission tree-item");
    assert_eq!(root_node["role"], "tree-item");
    assert_eq!(root_node["level"], 1);
    assert_eq!(child_node["role"], "tree-item");
    assert_eq!(child_node["level"], 2);
}

#[test]
fn clicking_sub_mission_node_selects_child_and_parent_breadcrumb_navigates_back() {
    use crate::missions::{detail::Snapshot, panel as view, task_rows::TaskRows};
    use codenomad_client::missions::{MapHeader, Task};
    use rune::{Env, Runtime};
    use serde_json::json;
    use std::rc::Rc;

    let mut parent = summary("msn-root", "Parent Mission");
    parent.task_count = Some(2);
    let mut child = summary("msn-sub", "Child Sub-Mission");
    child.parent_id = Some("msn-root".into());
    child.root_id = Some("msn-root".into());
    child.task_count = Some(2);

    let mut state = panel();
    state.fixture_seed_summaries("project", vec![parent, child]);
    state.select("msn-root");
    state.expanded_missions.insert("msn-root".into());

    let order = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    let descriptor = json!({"characters": 2, "digest": order, "total": 0, "array": true});
    let header: MapHeader = serde_json::from_value(json!({
        "root": {
            "id": "msn-root", "title": "Parent Mission", "excerpt": "Parent",
            "status": "active", "runState": "running", "revision": 1,
            "projectID": "project", "projectCanonical": "/repo",
            "coordinatorSessionId": "ses_root", "version": 1,
            "template": "custom", "createdAt": 1.0, "updatedAt": 2.0,
            "historyTruncated": false, "bodies": {}
        },
        "tasks": {
            "page": {"order": order, "offset": 0, "end": 2, "total": 2, "counts": {"ready": 2}, "reports": 0},
            "pins": [], "reportPins": [], "version": order
        },
        "collections": {"actors": descriptor, "history": descriptor, "reports": descriptor}
    }))
    .unwrap();
    let sub_task: Task = serde_json::from_value(json!({
        "id": "tsk-sub", "key": "sub-node", "kind": "mission", "childMissionID": "msn-sub",
        "title": "Child Sub-Mission", "role": "worker", "status": "ready",
        "blockedBy": [], "order": 0, "createdAt": 1, "updatedAt": 2,
        "dependents": 0, "reportCount": 0, "outstandingExecution": false
    }))
    .unwrap();
    let dag_sub_task: Task = serde_json::from_value(json!({
        "id": "tsk-dag", "key": "dag-sub", "kind": "mission", "childMissionID": "msn-sub",
        "title": "Dependent Sub-Mission", "role": "worker", "status": "ready",
        "blockedBy": ["other"], "order": 1, "createdAt": 1, "updatedAt": 2,
        "dependents": 0, "reportCount": 0, "outstandingExecution": false
    }))
    .unwrap();
    state.detail.snapshot = Some(Snapshot {
        header,
        tasks: Rc::new(TaskRows::new(vec![sub_task, dag_sub_task])),
        reports: HashMap::new(),
        end: 2,
        attention_end: 0,
    });

    let mut rt = Runtime::new(
        (state, TextEdit::new("")),
        |s, _| {
            crate::strings::with_locale("en", || {
                view(&s.0, |s: &mut (Panel, TextEdit)| (Some(&mut s.0), &mut s.1))
            })
        },
        (360.0, 560.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    assert!(
        rt.find("mission-task-select-tsk-sub").is_none(),
        "rail-free sub-mission task row must be omitted when child mission row is mounted in tree"
    );
    let sub_row = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("mission-task-select-tsk-dag"))
        .expect("sub-mission task node participating in dependency graph");
    assert!(
        sub_row
            .description
            .as_deref()
            .is_some_and(|d| d.contains("Sub-mission")),
        "sub-mission task row must include localized sub-mission cue, got {:?}",
        sub_row.description
    );

    let (tx, ty) = rt.find("mission-task-select-tsk-dag").unwrap();
    rt.pointer_down(tx, ty);
    rt.pointer_up(tx, ty);
    rt.frame(0.02);

    assert_eq!(rt.state.0.selected.as_deref(), Some("msn-sub"));
    assert!(rt.state.0.selected_task.is_none());
    assert!(!rt.state.0.has_reader());
    assert!(rt.state.0.is_mission_expanded("msn-root"));
    assert!(
        rt.state.0.is_mission_expanded("msn-sub"),
        "clicking a non-leaf childMissionID node must expand the child so detail and breadcrumb mount"
    );
    assert!(rt.find("mission-detail").is_some());

    // Parent breadcrumb jumps back up to the parent Mission.
    let (px, py) = rt
        .find("mission-parent-nav")
        .expect("parent breadcrumb button must render immediately for non-leaf sub-mission");
    rt.pointer_down(px, py);
    rt.pointer_up(px, py);
    rt.frame(0.02);
    assert_eq!(rt.state.0.selected.as_deref(), Some("msn-root"));
}

#[test]
fn clicking_off_page_child_mission_node_selects_expands_and_refreshes() {
    use crate::missions::{detail::Snapshot, task_rows::TaskRows};
    use codenomad_client::missions::{MapHeader, Task};
    use serde_json::json;
    use std::rc::Rc;

    let mut parent = summary("msn-root", "Parent Mission");
    parent.task_count = Some(1);

    let mut state = panel();
    state.fixture_seed_summaries("project", vec![parent]);
    state.select("msn-root");
    state.expanded_missions.insert("msn-root".into());

    let order = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    let descriptor = json!({"characters": 2, "digest": order, "total": 0, "array": true});
    let header: MapHeader = serde_json::from_value(json!({
        "root": {
            "id": "msn-root", "title": "Parent Mission", "excerpt": "Parent",
            "status": "active", "runState": "running", "revision": 1,
            "projectID": "project", "projectCanonical": "/repo",
            "coordinatorSessionId": "ses_root", "version": 1,
            "template": "custom", "createdAt": 1.0, "updatedAt": 2.0,
            "historyTruncated": false, "bodies": {}
        },
        "tasks": {
            "page": {"order": order, "offset": 0, "end": 1, "total": 1, "counts": {"ready": 1}, "reports": 0},
            "pins": [], "reportPins": [], "version": order
        },
        "collections": {"actors": descriptor, "history": descriptor, "reports": descriptor}
    }))
    .unwrap();
    let sub_task: Task = serde_json::from_value(json!({
        "id": "tsk-off", "key": "off-node", "kind": "mission", "childMissionID": "msn-offpage",
        "title": "Off-page Child", "role": "worker", "status": "ready",
        "blockedBy": [], "order": 0, "createdAt": 1, "updatedAt": 2,
        "dependents": 0, "reportCount": 0, "outstandingExecution": false
    }))
    .unwrap();
    state.detail.snapshot = Some(Snapshot {
        header,
        tasks: Rc::new(TaskRows::new(vec![sub_task])),
        reports: HashMap::new(),
        end: 1,
        attention_end: 0,
    });

    assert!(!state.busy(Kind::Summaries));
    state.select_task("msn-root", "tsk-off", "off-node");
    assert_eq!(state.selected.as_deref(), Some("msn-offpage"));
    assert!(state.is_mission_expanded("msn-root"));
    assert!(state.is_mission_expanded("msn-offpage"));
    assert!(
        state.busy(Kind::Summaries),
        "selecting an off-page childMissionID must trigger a directory refresh"
    );
}

#[test]
fn creating_sub_mission_under_collapsed_parent_expands_parent_and_shows_child() {
    use crate::files::test_http::Http;
    use crate::missions::one_time::Mode;
    use serde_json::json;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    let rt_io = tokio::runtime::Runtime::new().unwrap();
    rt_io.block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.workspace = "fixture".into();
        let woken = Arc::new(AtomicBool::new(false));
        let wake_flag = woken.clone();
        let mut state = Panel::new(
            backend,
            Some("project".into()),
            Reads::default(),
            Arc::new(move || wake_flag.store(true, Ordering::Relaxed)),
        );
        state.one_time.prefs_loaded = true;
        let mut parent = summary("msn-root", "Collapsed Parent");
        parent.task_count = Some(0);
        state.fixture_seed_summaries("project", vec![parent]);
        assert!(!state.is_mission_expanded("msn-root"));

        state.open_create_sub_mission("msn-root");
        if let Some(Mode::Create(draft)) = &mut state.one_time.mode {
            draft.objective = TextEdit::new("Deliver sub-mission");
        }
        woken.store(false, Ordering::Relaxed);
        state.submit_one_time();

        let req = http.accept().await;
        assert_eq!(req.body["parentID"], "msn-root");
        req.reply(
            200,
            json!({
                "mission": {
                    "id": "msn-child-new",
                    "revision": 1,
                    "projectID": "project",
                    "projectCanonical": "/repo",
                    "coordinatorSessionId": "ses_child"
                },
                "acknowledgement": "fresh"
            }),
        )
        .await;

        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
        while !woken.load(Ordering::Relaxed) && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(state.poll());
        assert_eq!(state.selected.as_deref(), Some("msn-child-new"));
        assert!(
            state.is_mission_expanded("msn-root"),
            "creating a sub-mission under a collapsed parent must expand the parent"
        );

        let mut parent_after = summary("msn-root", "Collapsed Parent");
        parent_after.task_count = Some(1);
        let mut child = summary("msn-child-new", "Deliver sub-mission");
        child.parent_id = Some("msn-root".into());
        child.root_id = Some("msn-root".into());
        assert!(state.accept(
            Kind::Summaries,
            Read::Refresh,
            page("project", "after-create", 0, 2, vec![parent_after, child]),
        ));
        let visible_ids: Vec<&str> = state
            .visible_mission_tree()
            .iter()
            .map(|n| n.summary.id.as_str())
            .collect();
        assert_eq!(visible_ids, vec!["msn-root", "msn-child-new"]);
    });
}

#[test]
fn lanes_clears_create_draft_parent_id_on_project_change_unless_uncertain() {
    use crate::missions::one_time::Mode;

    // 1. First project page clears parent_id unconditionally even on a paginated Summaries page.
    let mut state = Panel::new(
        Backend::unauthenticated("http://127.0.0.1:1/").unwrap(),
        None,
        Reads::default(),
        Arc::new(|| {}),
    );
    state.one_time.prefs_loaded = true;
    state.open_create_sub_mission("msn-old-parent");
    assert!(state.accept(
        Kind::Summaries,
        Read::Refresh,
        page(
            "project-b",
            "order-b",
            0,
            2,
            vec![summary("msn-other", "Other")]
        ),
    ));
    let Some(Mode::Create(draft)) = &state.one_time.mode else {
        panic!("expected create draft");
    };
    assert_eq!(draft.parent_id, None);

    // 1b. First project page arriving via Kind::Cleanups before Kind::Summaries also clears parent_id.
    let mut cleanups_first = Panel::new(
        Backend::unauthenticated("http://127.0.0.1:1/").unwrap(),
        None,
        Reads::default(),
        Arc::new(|| {}),
    );
    cleanups_first.one_time.prefs_loaded = true;
    cleanups_first.open_create_sub_mission("msn-old-parent");
    assert!(cleanups_first.accept(
        Kind::Cleanups,
        Read::Refresh,
        DirectoryPage {
            project_id: "project-b".into(),
            window: Window {
                order: "order-b".into(),
                offset: 0,
                end: 0,
                total: 0,
            },
            rows: DirectoryRows::Cleanups(Vec::new()),
            finish_high_water: None,
        },
    ));
    let Some(Mode::Create(draft)) = &cleanups_first.one_time.mode else {
        panic!("expected create draft");
    };
    assert_eq!(draft.parent_id, None);

    // 2. When uncertain_request is Some, parent_id is preserved across refresh.
    let mut uncertain = Panel::new(
        Backend::unauthenticated("http://127.0.0.1:1/").unwrap(),
        None,
        Reads::default(),
        Arc::new(|| {}),
    );
    uncertain.one_time.prefs_loaded = true;
    uncertain.open_create_sub_mission("msn-old-parent");
    if let Some(Mode::Create(draft)) = &mut uncertain.one_time.mode {
        draft.uncertain_request = Some("req-in-flight".into());
    }
    assert!(uncertain.accept(
        Kind::Summaries,
        Read::Refresh,
        page(
            "project-b",
            "order-b",
            0,
            1,
            vec![summary("msn-other", "Other")]
        ),
    ));
    let Some(Mode::Create(draft)) = &uncertain.one_time.mode else {
        panic!("expected create draft");
    };
    assert_eq!(draft.parent_id.as_deref(), Some("msn-old-parent"));
}

#[test]
fn parent_breadcrumb_guards_self_parent_handles_off_page_and_filter_chevron_matches_children() {
    use crate::missions::panel as view;
    use rune::{Env, Runtime};

    // 1. Self-parent never renders a breadcrumb; off-page parent renders and triggers refresh.
    let mut self_loop = summary("msn-self", "Self Loop");
    self_loop.parent_id = Some("msn-self".into());
    self_loop.task_count = Some(0);
    let mut orphan = summary("msn-orphan", "Orphan Child");
    orphan.parent_id = Some("msn-offpage-parent".into());
    orphan.task_count = Some(0);

    let mut state = panel();
    state.fixture_seed_summaries("project", vec![self_loop, orphan]);
    state.select("msn-self");
    let mut rt = Runtime::new(
        (state, TextEdit::new("")),
        |s, _| {
            crate::strings::with_locale("en", || {
                view(&s.0, |s: &mut (Panel, TextEdit)| (Some(&mut s.0), &mut s.1))
            })
        },
        (360.0, 560.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    assert!(
        rt.find("mission-parent-nav").is_none(),
        "self-parent mission must not render a parent breadcrumb"
    );

    rt.update(|s, _| s.0.select("msn-orphan"));
    rt.frame(0.02);
    let (px, py) = rt
        .find("mission-parent-nav")
        .expect("off-page parent breadcrumb must render");
    rt.pointer_down(px, py);
    rt.pointer_up(px, py);
    rt.frame(0.04);
    assert_eq!(rt.state.0.selected.as_deref(), Some("msn-offpage-parent"));
    assert!(rt.state.0.busy(Kind::Summaries));

    // 2. When filter_active shows children beneath a collapsed parent, its chevron reports Collapse.
    let mut root = summary("r1", "Alpha Root");
    root.task_count = Some(0);
    let mut child = summary("c1", "Alpha Child");
    child.parent_id = Some("r1".into());
    child.task_count = Some(0);
    let mut filtered_state = panel();
    filtered_state.fixture_seed_summaries("project", vec![root, child]);
    filtered_state.filter = TextEdit::new("Alpha");
    assert!(!filtered_state.is_mission_expanded("r1"));
    let mut rt_filter = Runtime::new(
        (filtered_state, TextEdit::new("")),
        |s, _| {
            crate::strings::with_locale("en", || {
                view(&s.0, |s: &mut (Panel, TextEdit)| (Some(&mut s.0), &mut s.1))
            })
        },
        (360.0, 480.0),
        Env::new(true, 1.0),
    );
    rt_filter.frame(0.0);
    assert!(rt_filter.find("mission-row-c1").is_some());
    fn find_key<'a>(tree: &'a serde_json::Value, key: &str) -> Option<&'a serde_json::Value> {
        if tree["key"] == key {
            Some(tree)
        } else {
            tree["children"]
                .as_array()?
                .iter()
                .find_map(|child| find_key(child, key))
        }
    }
    let tree = rt_filter.accessibility_json();
    let expander = find_key(&tree, "mission-row-expand-r1").expect("parent expander button");
    assert!(
        expander["states"]
            .as_array()
            .is_some_and(|states| states.iter().any(|s| s == "expanded")),
        "collapsed parent with visible filtered children must render expanded chevron state: {expander}"
    );
}

#[test]
fn open_create_sub_mission_prefills_parent_clears_and_omits_task_mode_selector() {
    use crate::missions::{one_time::Mode, panel as view};
    use codenomad_client::missions::TaskMode;
    use rune::{Env, Runtime};

    let mut state = panel();
    state.one_time.prefs_loaded = true;
    state.fixture_seed_summaries("project", vec![summary("msn-root", "Parent Mission")]);
    state.select("msn-root");
    state.overflow_menu_open = true;

    let mut rt = Runtime::new(
        (state, TextEdit::new("")),
        |s, _| {
            crate::strings::with_locale("en", || {
                view(&s.0, |s: &mut (Panel, TextEdit)| (Some(&mut s.0), &mut s.1))
            })
        },
        (380.0, 720.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    let (mx, my) = rt
        .find("mission-menu-new-sub-mission")
        .expect("More overflow menu must expose New sub-mission");
    rt.pointer_down(mx, my);
    rt.pointer_up(mx, my);
    rt.frame(0.02);

    match &mut rt.state.0.one_time.mode {
        Some(Mode::Create(draft)) => {
            assert_eq!(draft.parent_id.as_deref(), Some("msn-root"));
            draft.objective = TextEdit::new("Deliver sub-task");
            let req = draft.build_request().unwrap();
            assert_eq!(req.parent_id.as_deref(), Some("msn-root"));
            assert_eq!(req.task_mode, Some(TaskMode::Native));
            let wire = serde_json::to_value(&req).unwrap();
            assert_eq!(wire["parentID"], "msn-root");
        }
        _ => panic!("expected create draft"),
    }

    assert!(rt.find("mission-one-time-parent-trigger").is_some());
    assert!(
        rt.find("mission-one-time-task-mode-Native").is_none()
            && rt.find("mission-one-time-task-mode-Independent").is_none(),
        "retired TaskMode radio group must not render"
    );

    rt.click("mission-one-time-parent-trigger");
    rt.frame(0.02);
    rt.click("option0");
    rt.frame(0.02);
    assert!(matches!(
        &rt.state.0.one_time.mode,
        Some(Mode::Create(draft)) if draft.parent_id.is_none()
    ));
    assert!(rt.find("mission-one-time-parent-content").is_none());
}
