use super::{
    tests::{page, panel, summary},
    *,
};
use crate::missions::observation::RowActivity;
use codenomad_client::missions::{DirectoryChanged, Status};

#[test]
fn keeps_selection_until_complete_coverage_and_filters_search_rows() {
    let mut panel = panel();
    let kind = Kind::Summaries;
    assert!(panel.accept(
        kind,
        Read::Refresh,
        page("project", "first", 0, 2, vec![summary("a", "Alpha")])
    ));
    assert!(panel.accept(
        kind,
        Read::More,
        page("project", "first", 1, 2, vec![summary("b", "Beta")])
    ));
    panel.select("b");
    panel.filter = TextEdit::new("Alpha");
    assert_eq!(
        panel
            .shown_rows()
            .map(|row| row.id.as_str())
            .collect::<Vec<_>>(),
        ["a"]
    );
    assert_eq!(panel.selected.as_deref(), Some("b"));
    assert!(panel.accept(
        kind,
        Read::Refresh,
        page("project", "first", 0, 2, vec![summary("a", "Alpha")])
    ));
    assert_eq!(
        panel.summaries.len(),
        2,
        "same snapshot keeps previously loaded rows"
    );
    assert!(panel.accept(
        kind,
        Read::Refresh,
        page("project", "changed", 0, 2, vec![summary("a", "Alpha")])
    ));
    assert_eq!(panel.selected.as_deref(), Some("b"));
    assert!(!panel.accept(
        kind,
        Read::More,
        page("other", "changed", 1, 2, vec![summary("c", "Other")])
    ));
    assert!(!panel.accept(
        kind,
        Read::More,
        page("project", "first", 1, 2, vec![summary("c", "Other")])
    ));
    assert_eq!(
        panel.summaries.len(),
        2,
        "partial refresh retains last-good rows"
    );
    assert!(!panel.covered(kind));
    assert!(panel.accept(
        kind,
        Read::More,
        page("project", "changed", 1, 2, vec![summary("c", "Gamma")])
    ));
    assert!(panel.selected.is_none());
    assert_eq!(
        panel
            .summaries
            .iter()
            .map(|row| row.id.as_str())
            .collect::<Vec<_>>(),
        ["a", "c"]
    );
}

#[test]
fn an_older_parent_loading_keeps_the_selected_child_visible_without_undoing_a_fold() {
    let mut panel = panel();
    let child = || {
        let mut row = summary("child", "Child");
        row.parent_id = Some("parent".into());
        row
    };
    let kind = Kind::Summaries;
    assert!(panel.accept(
        kind,
        Read::Refresh,
        page("project", "v1", 0, 2, vec![child()])
    ));
    panel.select("child");
    let parent = || summary("parent", "Parent");
    assert!(panel.accept(
        kind,
        Read::More,
        page("project", "v1", 1, 2, vec![parent()])
    ));
    assert!(panel.is_mission_expanded("parent"));
    panel.toggle_mission_expanded("parent");
    assert!(panel.accept(
        kind,
        Read::Refresh,
        page("project", "v2", 0, 2, vec![child(), parent()])
    ));
    assert!(!panel.is_mission_expanded("parent"));
}

#[test]
fn interrupted_initial_load_preserves_new_completions_and_rejects_a_deleted_prefix() {
    let mut panel = panel();
    let kind = Kind::Summaries;
    assert!(panel.accept(
        kind,
        Read::Refresh,
        page("project", "first", 0, 2, vec![summary("a", "Alpha")])
    ));
    panel.summaries.clear();
    assert!(!panel.accept(
        kind,
        Read::More,
        page("project", "first", 1, 2, vec![summary("b", "Beta")])
    ));
    assert!(panel.summaries.is_empty());

    let mut completed = summary("a", "Alpha");
    completed.status = Status::Completed;
    assert!(panel.accept(
        kind,
        Read::Refresh,
        page("project", "new", 0, 1, vec![completed])
    ));
    assert!(!panel.seen_completed.contains_key("a"));
}

#[test]
fn automatic_paging_seeds_only_the_initial_completions() {
    let mut panel = panel();
    let completed = |id| {
        let mut row = summary(id, id);
        row.status = Status::Completed;
        row
    };
    let mut load = |order, first, last| {
        assert!(panel.accept(
            Kind::Summaries,
            Read::Refresh,
            page("project", order, 0, 3, vec![first]),
        ));
        assert!(panel.accept(
            Kind::Summaries,
            Read::More,
            page("project", order, 1, 3, vec![completed("old"), last]),
        ));
    };
    load(
        "initial",
        summary("first", "First"),
        summary("last", "Last"),
    );
    load("refresh", completed("first"), completed("last"));
    assert!(panel.seen_completed.contains_key("old"));
    assert!(!panel.seen_completed.contains_key("first"));
    assert!(!panel.seen_completed.contains_key("last"));
    panel.select("last");
    assert!(panel.seen_completed.contains_key("last"));
}

#[test]
fn filtering_reaches_the_last_mission_without_manual_paging() {
    use codenomad_client::missions::content_digest;
    use serde_json::json;
    crate::platform::block_on(async {
        let http = crate::files::test_http::Http::new().await;
        let mut panel = Panel::new(
            http.backend.clone(),
            Some("project".into()),
            Reads::default(),
            Arc::new(|| {}),
        );
        panel.visible = true;
        panel.filter = TextEdit::new("Mission 104");
        panel.lanes[Kind::Summaries as usize].failed = true;
        panel.start(Kind::Summaries, Read::Refresh);
        let order = "a".repeat(43);
        for offset in [0, 50, 100] {
            let request = http.accept().await;
            assert_eq!(request.body["window"]["offset"], offset);
            if offset > 0 {
                assert_eq!(request.body["window"]["order"], order);
            }
            let end = (offset + 50).min(105);
            let rows: Vec<_> = (offset..end)
                .map(|i| {
                    json!({
                "id":format!("m-{i}"), "title":format!("Mission {i}"), "objective":"Demo",
                "status":"active","runState":"running","coordinatorSessionId":format!("ses_{i}"),
                "actorCount":1,"taskCount":0,"updatedAt":1,"revision":3
            }).to_string()
                })
                .collect();
            let pieces: Vec<_> = rows.iter().enumerate().map(|(index, text)| {
                json!({"index":index,"offset":0,"characters":text.encode_utf16().count(),"text":text})
            }).collect();
            request.reply(200, json!({
                "available":true,"version":1,"projectID":"project","source":"summaries",
                "discardedEvents":0,"controlUnavailable":false,"notificationUnavailable":false,
                "cleanupUnavailable":false,"finishHighWater":(offset == 0).then_some(0),
                "window":{"order":order,"offset":offset,"end":end,"total":105},
                "page":{"total":rows.len(),"digest":content_digest(&format!("[{}]", rows.join(","))),"pieces":pieces}
            })).await;
            tokio::time::timeout(std::time::Duration::from_secs(3), async {
                while panel.summaries.len() < end {
                    panel.poll();
                    assert!(panel.busy(Kind::Summaries) || !panel.failed(Kind::Summaries));
                    tokio::task::yield_now().await;
                }
            })
            .await
            .unwrap();
            assert!(!panel.failed(Kind::Summaries));
        }
        assert!(panel.covered(Kind::Summaries));
        assert_eq!(panel.shown_rows().next().unwrap().id, "m-104");
    });
}

#[test]
fn a_changed_order_queues_a_fresh_read_without_a_sticky_error() {
    let mut panel = panel();
    panel.visible = true;
    let kind = Kind::Summaries;
    assert!(panel.accept(
        kind,
        Read::Refresh,
        page("project", "first", 0, 2, vec![summary("a", "Alpha")])
    ));
    let (cancel, _) = CancelToken::new();
    panel.lanes[kind as usize].active = Some((1, cancel));
    panel
        .out
        .try_send(Completion {
            kind,
            read: Read::More,
            serial: 1,
            page: Err(DirectoryChanged.into()),
        })
        .unwrap();
    assert!(panel.poll());
    assert!(!panel.failed(kind));
    assert!(panel.refresh_due.is_some());
    assert_eq!(panel.summaries.len(), 1);
}

#[test]
fn hide_cancels_reads_and_rejects_stale_completions() {
    let mut panel = panel();
    panel.visible = true;
    let (cancel, cancelled) = CancelToken::new();
    panel.lanes[Kind::Summaries as usize].active = Some((3, cancel));
    panel.show(false);
    assert!(cancelled.is_cancelled());
    let (cancel, _) = CancelToken::new();
    panel.lanes[Kind::Summaries as usize].active = Some((4, cancel));
    panel
        .out
        .try_send(Completion {
            kind: Kind::Summaries,
            read: Read::Refresh,
            serial: 3,
            page: Ok(page(
                "project",
                "old",
                0,
                1,
                vec![summary("other", "Stale")],
            )),
        })
        .unwrap();
    assert!(!panel.poll());
    assert!(panel.summaries.is_empty());
    assert!(panel.busy(Kind::Summaries));
}

#[test]
fn the_read_only_panel_exposes_the_search_status_and_selection() {
    use crate::missions::panel as view;
    use rune::{Env, Runtime};

    let mut state = panel();
    assert!(state.accept(
        Kind::Summaries,
        Read::Refresh,
        page("project", "first", 0, 2, vec![summary("a", "Alpha")])
    ));
    let mut rt = Runtime::new(
        (state, TextEdit::new("")),
        |s, _| {
            crate::strings::with_locale("en", || {
                view(&s.0, |s: &mut (Panel, TextEdit)| (Some(&mut s.0), &mut s.1))
            })
        },
        (360.0, 600.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    assert!(rt.find("missions-search").is_some());
    let (x, y) = rt.find("mission-row-a").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    assert_eq!(rt.state.0.selected.as_deref(), Some("a"));
    fn row(tree: &serde_json::Value) -> Option<&serde_json::Value> {
        if tree["key"] == "mission-row-a" {
            Some(tree)
        } else {
            tree["children"].as_array()?.iter().find_map(row)
        }
    }
    let tree = rt.accessibility_json();
    let row = row(&tree).unwrap();
    assert_eq!(row["name"], "Alpha");
    assert_eq!(row["description"], "In progress");
    let tree = tree.to_string();
    assert!(tree.contains("Search filters loaded missions only"));
    assert!(!tree.contains("No missions yet"));
    assert!(!tree.contains("No matching mission"));

    // Visual parity (MI9-MI13): no extra panel heading, Barre 1 = Create/Preferences/Refresh
    // on row 1, Barre 2 = 6 Solid buttons in exact order, selected row = 37px without duplicate
    // status pill.
    let elements = rt.elements();
    assert!(
        !elements
            .iter()
            .any(|el| el.role == "heading" && el.rect[1] < 60.0),
        "MI9: Missions header must not render an extra title heading"
    );
    let find_el = |key: &str| {
        elements
            .iter()
            .find(|el| el.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("missing {key}"))
    };
    let create = find_el("missions-create");
    let prefs = find_el("missions-preferences");
    let refresh = find_el("missions-refresh");
    assert!(
        refresh.rect[2] <= 36.0 && refresh.rect[3] <= 36.0,
        "missions-refresh must be a compact icon button: {:?}",
        refresh.rect
    );
    assert!(
        create.rect[0] < prefs.rect[0] && prefs.rect[0] < refresh.rect[0],
        "MI10 Barre 1 order must be Create < Preferences < Refresh: create={:?} prefs={:?} refresh={:?}",
        create.rect,
        prefs.rect,
        refresh.rect
    );
    assert!(
        (create.rect[1] - refresh.rect[1]).abs() <= 1.0 && create.rect[1] <= 12.0,
        "MI9/MI10 Barre 1 must be the top row of the panel: create={:?} refresh={:?}",
        create.rect,
        refresh.rect
    );
    let bar2_keys = [
        "mission-control-primary",
        "mission-control-stop",
        "mission-toolbar-overview",
        "mission-toolbar-open-conversation",
        "mission-toolbar-delete",
        "mission-toolbar-more",
    ];
    let bar2: Vec<_> = bar2_keys.iter().map(|k| find_el(k)).collect();
    for pair in bar2.windows(2) {
        assert!(
            pair[0].rect[0] < pair[1].rect[0],
            "MI10 Barre 2 buttons must stay in exact Solid order: left={:?} right={:?}",
            pair[0].rect,
            pair[1].rect
        );
    }
    assert!(
        !elements
            .iter()
            .any(|el| el.key.as_deref() == Some("mission-toolbar-edit")),
        "MI10: Edit belongs in the overflow menu, not as a top-level Barre 2 button"
    );
    let container = find_el("mission-row-container-a");
    assert!(
        container.fill.a > 0.0,
        "selected mission row container must highlight the entire row: {:?}",
        container.fill
    );
    assert!(
        (container.rect[3] - 37.0).abs() <= 0.5,
        "MI13: mission row height must match Solid 37px, got {:?}",
        container.rect
    );
    assert!(
        !elements.iter().any(|el| el.role == "status"
            && el.rect[1] >= container.rect[1]
            && el.rect[1] < container.rect[1] + container.rect[3]),
        "MI11: selected mission row must not render a duplicate status pill"
    );

    // Refresh stays enabled even while a summaries read is in flight so coalesced refresh
    // can queue a trailing read and refresh detail/activity/calendars immediately.
    let (cancel, _cancelled) = CancelToken::new();
    rt.state.0.lanes[Kind::Summaries as usize].active = Some((1, cancel));
    rt.frame(0.04);
    assert!(rt.state.0.busy(Kind::Summaries));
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
    let busy_tree = rt.accessibility_json();
    let refresh_node = find_key(&busy_tree, "missions-refresh").expect("missions-refresh node");
    assert!(
        !refresh_node["states"]
            .as_array()
            .is_some_and(|states| states.iter().any(|s| s == "disabled")),
        "missions-refresh must remain enabled while Kind::Summaries is busy: {refresh_node}"
    );
}

#[test]
fn mission_row_chevron_toggles_expansion_and_omits_settled_cleanups() {
    use crate::missions::panel as view;
    use rune::{Env, Runtime};

    let mut state = panel();
    let mut with_tasks = summary("a", "Alpha");
    with_tasks.task_count = Some(3);
    let mut leaf = summary("b", "Beta");
    leaf.task_count = Some(0);
    assert!(state.accept(
        Kind::Summaries,
        Read::Refresh,
        page("project", "first", 0, 2, vec![with_tasks, leaf])
    ));
    let settled = Cleanup {
        mission_id: "old".into(),
        deletion_id: "del-settled".into(),
        request_id: "req-1".into(),
        expected_revision: 1,
        delete_managed_sessions: true,
        objective: "Settled cleanup".into(),
        created_at: 1.0,
        removed: 2,
        retained: 0,
        pending: 0,
        reasons: vec![],
        document_pending: None,
    };
    let pending = Cleanup {
        mission_id: "cur".into(),
        deletion_id: "del-pending".into(),
        request_id: "req-2".into(),
        expected_revision: 2,
        delete_managed_sessions: true,
        objective: "Pending cleanup".into(),
        created_at: 2.0,
        removed: 1,
        retained: 0,
        pending: 1,
        reasons: vec![],
        document_pending: None,
    };
    assert!(state.accept(
        Kind::Cleanups,
        Read::Refresh,
        DirectoryPage {
            project_id: "project".into(),
            finish_high_water: None,
            window: Window {
                order: "cleanups".into(),
                offset: 0,
                end: 2,
                total: 2,
            },
            rows: DirectoryRows::Cleanups(vec![settled, pending]),
        }
    ));

    let mut rt = Runtime::new(
        (state, TextEdit::new("")),
        |s, _| {
            crate::strings::with_locale("en", || {
                view(&s.0, |s: &mut (Panel, TextEdit)| (Some(&mut s.0), &mut s.1))
            })
        },
        (360.0, 600.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    // Non-leaf row exposes chevron; leaf row does not.
    assert!(rt.find("mission-row-expand-a").is_some());
    assert!(rt.find("mission-row-expand-b").is_none());
    // Settled cleanups stay out of the panel; pending cleanups stay visible.
    assert!(rt.find("mission-cleanup-old-del-settled").is_none());
    assert!(rt.find("mission-cleanup-cur-del-pending").is_some());

    // Clicking chevron expands and selects the mission; clicking again collapses it.
    let (x, y) = rt.find("mission-row-expand-a").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    assert_eq!(rt.state.0.selected.as_deref(), Some("a"));
    assert!(rt.state.0.is_mission_expanded("a"));

    let (x, y) = rt.find("mission-row-expand-a").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.04);
    assert!(!rt.state.0.is_mission_expanded("a"));
}

#[test]
fn mission_rows_distinguish_programmed_waiting_interrupted_and_hide_internal_control_fields() {
    use crate::missions::{
        Lifecycle, controls, detail::Snapshot, panel as view, task_rows::TaskRows,
    };
    use codenomad_client::missions::{ActorState, CalendarView, MapHeader, RunState};
    use rune::{Env, Runtime};
    use serde_json::json;
    use std::rc::Rc;

    let mut state = panel();
    let mut waiting_cal_mission = summary("m-sched", "Sync Rust");
    waiting_cal_mission.status = Status::Completed;
    waiting_cal_mission.task_count = Some(0);
    let mut paused_cal_mission = summary("m-paused", "Security");
    paused_cal_mission.status = Status::Completed;
    paused_cal_mission.task_count = Some(0);
    let mut interrupted = summary("m-int", "Backlog #10");
    interrupted.status = Status::Active;
    interrupted.run_state = Some(RunState::Running);
    interrupted.task_count = Some(4);
    let running = summary("m-run", "Active work");
    assert!(state.accept(
        Kind::Summaries,
        Read::Refresh,
        page(
            "project",
            "first",
            0,
            4,
            vec![
                waiting_cal_mission,
                paused_cal_mission,
                interrupted,
                running
            ]
        )
    ));
    let waiting_cal: CalendarView = serde_json::from_value(json!({
        "id": "cal-sync",
        "title": "Sync Rust",
        "paused": false,
        "missionID": "m-sched",
        "mission": {"title": "Sync Rust", "objective": "Sync"},
        "last": {
            "at": 1700000000000u64,
            "launches": 14,
            "missionID": "m-sched",
            "outcome": "idle",
            "status": "completed",
            "history": []
        },
        "rules": [{
            "automationID": "aut-1",
            "trigger": {"type": "cron", "cron": "0 9 * * *", "tz": "UTC"},
            "tz": "UTC",
            "nextDueAt": 1700000000000u64,
            "runCount": 1
        }]
    }))
    .unwrap();
    let paused_cal: CalendarView = serde_json::from_value(json!({
        "id": "cal-sec",
        "title": "Security",
        "paused": true,
        "missionID": "m-paused",
        "mission": {"title": "Security", "objective": "Audit"},
        "rules": [{
            "automationID": "aut-2",
            "trigger": {"type": "cron", "cron": "0 9 * * *", "tz": "UTC"},
            "tz": "UTC",
            "nextDueAt": 1700000000000u64,
            "runCount": 1
        }]
    }))
    .unwrap();
    state.calendars.entries = vec![waiting_cal, paused_cal];
    state.fixture_row_activity(
        "m-int",
        0,
        RowActivity {
            has_permission: false,
            has_working: false,
            coordinator_state: Some(ActorState::IdleWithoutReport),
        },
    );

    let mut rt = Runtime::new(
        (state, TextEdit::new("")),
        |s, _| {
            crate::strings::with_locale("en", || {
                view(&s.0, |s: &mut (Panel, TextEdit)| (Some(&mut s.0), &mut s.1))
            })
        },
        (360.0, 600.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    // Programmed missions with 0 tasks still expose chevrons because their schedule detail unfolds,
    // and there is no invented "Programming" section rendered below the mission list (MI12).
    assert!(rt.find("mission-row-expand-m-sched").is_some());
    assert!(rt.find("mission-row-expand-m-paused").is_some());
    assert!(
        rt.find("mission-calendars-section").is_none(),
        "MI12: no standalone Programming section may appear below the mission list"
    );

    // Selecting a programmed mission between runs surfaces Programming · Pause and Stop
    // programming permanently on Barre 2, and More actions (`…`) exposes Edit.
    let (sx, sy) = rt.find("mission-row-m-sched").unwrap();
    rt.pointer_down(sx, sy);
    rt.pointer_up(sx, sy);
    rt.frame(0.02);
    fn find_key_tree<'a>(tree: &'a serde_json::Value, key: &str) -> Option<&'a serde_json::Value> {
        if tree["key"] == key {
            Some(tree)
        } else {
            tree["children"]
                .as_array()?
                .iter()
                .find_map(|child| find_key_tree(child, key))
        }
    }
    fn is_disabled(node: &serde_json::Value) -> bool {
        node["states"]
            .as_array()
            .is_some_and(|states| states.iter().any(|s| s == "disabled"))
    }
    let selected_tree = rt.accessibility_json();
    let primary_node =
        find_key_tree(&selected_tree, "mission-control-primary").expect("primary button");
    assert_eq!(primary_node["name"], "Scheduling · Pause");
    assert!(!is_disabled(primary_node));
    let stop_node = find_key_tree(&selected_tree, "mission-control-stop").expect("stop button");
    assert_eq!(stop_node["name"], "Stop scheduling permanently");
    assert!(!is_disabled(stop_node));

    // Clicking Stop programming opens the calendar delete confirmation.
    let (stx, sty) = rt.find("mission-control-stop").unwrap();
    rt.pointer_down(stx, sty);
    rt.pointer_up(stx, sty);
    rt.frame(0.02);
    assert!(rt.state.0.calendars.pending_delete().is_some());
    rt.state.0.calendars.cancel();

    // Clicking `…` opens the overflow menu with Interrupt now and Edit.
    let (mx, my) = rt.find("mission-toolbar-more").unwrap();
    rt.pointer_down(mx, my);
    rt.pointer_up(mx, my);
    rt.frame(0.02);
    let menu_tree = rt.accessibility_json();
    assert!(find_key_tree(&menu_tree, "mission-toolbar-more-menu").is_some());
    assert!(find_key_tree(&menu_tree, "mission-menu-request").is_none());
    assert!(find_key_tree(&menu_tree, "mission-menu-interrupt").is_some());
    assert!(find_key_tree(&menu_tree, "mission-menu-edit").is_some());

    // Escape dismisses the modal overflow menu and restores row accessibility.
    rt.key(rune::Key::Escape.into());
    rt.frame(0.02);
    assert!(!rt.state.0.overflow_menu_open);

    // Opening the calendar editor disables Barre 2 and closes when selecting another mission.
    rt.update(|s, _| s.0.open_calendar_editor("cal-sync"));
    rt.frame(0.02);
    let edit_tree = rt.accessibility_json();
    assert!(is_disabled(
        find_key_tree(&edit_tree, "mission-control-primary").unwrap()
    ));
    assert!(is_disabled(
        find_key_tree(&edit_tree, "missions-create").unwrap()
    ));
    rt.update(|s, _| s.0.select("m-paused"));
    assert!(rt.state.0.calendars.editor.is_none());

    // A failed calendar refresh keeps the displayed rows and offers one retry.
    rt.update(|s, _| s.0.calendars.failed = true);
    rt.frame(0.02);
    let failed_tree = rt.accessibility_json();
    assert!(find_key_tree(&failed_tree, "mission-inventory-retry").is_some());
    rt.update(|s, _| s.0.calendars.failed = false);
    rt.frame(0.02);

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
    let sched_desc = find_key(&tree, "mission-row-m-sched").unwrap()["description"]
        .as_str()
        .unwrap();
    assert!(
        sched_desc.starts_with("Waiting for scheduled run · "),
        "programmed waiting description: {sched_desc}"
    );
    assert_eq!(
        find_key(&tree, "mission-row-m-paused").unwrap()["description"],
        "Paused"
    );
    assert_eq!(
        find_key(&tree, "mission-row-m-int").unwrap()["description"],
        "Interrupted"
    );
    assert_eq!(
        find_key(&tree, "mission-row-m-run").unwrap()["description"],
        "In progress"
    );

    // Internal control_fields diagnostic labels stay out of the normal lifecycle controls view.
    let mut panel_with_control = panel();
    let header: MapHeader = serde_json::from_value(json!({
        "root": {
            "version": 1, "id": "m-int", "projectID": "project", "projectCanonical": "/fixture",
            "excerpt": "Backlog #10", "template": "custom", "status": "active",
            "coordinatorSessionId": "ses_fixture", "revision": 5, "createdAt": 1, "updatedAt": 1,
            "historyTruncated": false, "bodies": {}
        },
        "collections": {},
        "tasks": {"page": {"order": "", "offset": 0, "end": 0, "total": 0, "counts": {}, "reports": 0}, "pins": [], "reportPins": [], "version": ""},
        "control": {"id": "op", "requestID": "req", "action": "pause", "expectedRevision": 4,
            "pending": 0, "receipts": 1, "unconfirmedReceipts": 0, "partialDescendants": 0}
    }))
    .unwrap();
    panel_with_control.detail.snapshot = Some(Snapshot {
        header,
        tasks: Rc::new(TaskRows::new(vec![])),
        reports: Default::default(),
        end: 0,
        attention_end: 0,
    });
    let owner = Lifecycle::default();
    let mut ctrl_rt = Runtime::new(
        (panel_with_control, owner),
        |s, _| {
            crate::strings::with_locale("en", || {
                controls(&s.0, &s.1, "occ", |_, _, _| {}).unwrap_or_else(rune::el)
            })
        },
        (360.0, 200.0),
        Env::new(true, 1.0),
    );
    ctrl_rt.frame(0.0);
    let ctrl_tree = ctrl_rt.accessibility_json().to_string();
    assert!(!ctrl_tree.contains("control.receipts"));
    assert!(!ctrl_tree.contains("control.pending"));
    assert!(!ctrl_tree.contains("Read recorded fields"));
}

#[test]
fn offpage_selected_mission_enables_open_conversation_and_edit_from_loaded_detail() {
    use crate::missions::{detail::Snapshot, one_time::Mode, panel_body, task_rows::TaskRows};
    use codenomad_client::missions::{MapHeader, Template};
    use rune::{Env, Runtime};
    use serde_json::json;
    use std::rc::Rc;

    struct Harness {
        panel: Panel,
        fallback: TextEdit,
    }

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

    fn is_disabled(node: &serde_json::Value) -> bool {
        node["states"]
            .as_array()
            .is_some_and(|states| states.iter().any(|s| s == "disabled"))
    }

    let mut state = panel();
    state.visible = true;
    state.supported = Some(true);
    assert!(state.accept(
        Kind::Summaries,
        Read::Refresh,
        page("project", "v1", 0, 2, vec![summary("m-onpage", "On-page")]),
    ));
    // 1. On-page active Mission without loaded detail keeps Edit disabled so Edit never opens
    // with guessed Custom/Native/None defaults before detail arrives.
    state.selected = Some("m-onpage".into());
    state.overflow_menu_open = true;

    let mut rt = Runtime::new(
        Harness {
            panel: state,
            fallback: TextEdit::new(""),
        },
        |h, _| {
            crate::strings::with_locale("en", || {
                panel_body(
                    &h.panel,
                    |h: &mut Harness| (Some(&mut h.panel), &mut h.fallback),
                    None,
                    None,
                    false,
                    |_, _| {},
                )
            })
        },
        (360.0, 600.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let tree = rt.accessibility_json();
    let edit_before_detail = find_key(&tree, "mission-menu-edit").expect("edit menu item");
    assert!(
        is_disabled(edit_before_detail),
        "one-time Edit must wait for detail snapshot before opening: {edit_before_detail}"
    );

    // 2. Off-page selected Mission (absent from summaries) with loaded detail enables both
    // Open Conversation and Edit using the detail snapshot's coordinator, status, and template.
    let header: MapHeader = serde_json::from_value(json!({
        "root": {
            "version": 1, "id": "m-offpage", "projectID": "project", "projectCanonical": "/fixture",
            "title": "Off-page Debug", "excerpt": "Off-page Debug", "template": "debug",
            "status": "active", "runState": "running",
            "coordinatorSessionId": "ses_offpage", "revision": 9, "createdAt": 1, "updatedAt": 2,
            "historyTruncated": false, "bodies": {}
        },
        "collections": {},
        "tasks": {"page": {"order": "", "offset": 0, "end": 0, "total": 0, "counts": {}, "reports": 0}, "pins": [], "reportPins": [], "version": ""}
    }))
    .unwrap();
    rt.update(|h, _| {
        h.panel.selected = Some("m-offpage".into());
        h.panel.overflow_menu_open = false;
        h.panel.detail.snapshot = Some(Snapshot {
            header,
            tasks: Rc::new(TaskRows::new(vec![])),
            reports: Default::default(),
            end: 0,
            attention_end: 0,
        });
    });
    rt.frame(0.02);

    let offpage_tree = rt.accessibility_json();
    let open_btn =
        find_key(&offpage_tree, "mission-toolbar-open-conversation").expect("open conversation");
    assert!(
        !is_disabled(open_btn),
        "off-page selected Mission with loaded detail must enable Open Conversation: {open_btn}"
    );
    let (ox, oy) = rt.find("mission-toolbar-open-conversation").unwrap();
    rt.pointer_down(ox, oy);
    rt.pointer_up(ox, oy);
    rt.frame(0.02);
    assert_eq!(
        rt.state.panel.take_pending_conversation(None),
        Some(("ses_offpage".into(), None))
    );
    assert!(rt.state.panel.follow_conversation);
    rt.click("mission-toolbar-overview");
    rt.frame(0.02);
    assert!(!rt.state.panel.follow_conversation);
    assert!(rt.state.panel.has_reader());
    rt.click("mission-toolbar-open-conversation");
    rt.frame(0.02);
    assert!(!rt.state.panel.has_reader());
    rt.click("mission-toolbar-open-conversation");
    rt.frame(0.02);
    assert!(!rt.state.panel.follow_conversation);
    assert!(rt.state.panel.take_pending_conversation(None).is_none());
    // A rapid off/on while a previous launch is pending must leave a fresh request.
    for _ in 0..3 {
        rt.click("mission-toolbar-open-conversation");
        rt.frame(0.02);
    }
    assert_eq!(
        rt.state.panel.take_pending_conversation(None),
        Some(("ses_offpage".into(), None))
    );

    let (mx, my) = rt.find("mission-toolbar-more").unwrap();
    rt.pointer_down(mx, my);
    rt.pointer_up(mx, my);
    rt.frame(0.02);
    let menu_tree = rt.accessibility_json();
    let edit_btn = find_key(&menu_tree, "mission-menu-edit").expect("edit menu item");
    assert!(
        !is_disabled(edit_btn),
        "off-page selected active Mission with loaded detail must enable Edit: {edit_btn}"
    );
    let (ex, ey) = rt.find("mission-menu-edit").unwrap();
    rt.pointer_down(ex, ey);
    rt.pointer_up(ex, ey);
    rt.frame(0.02);
    assert!(
        matches!(
            &rt.state.panel.one_time.mode,
            Some(Mode::Edit(draft))
                if draft.mission_id == "m-offpage"
                    && draft.form.title.text == "Off-page Debug"
                    && draft.expected_revision == 9
                    && draft.form.template == Template::Debug
        ),
        "clicking Edit on an off-page selected Mission must open EditDraft from loaded detail"
    );

    rt.update(|h, _| h.panel.one_time.close());
    rt.frame(0.02);
    rt.click("mission-row-m-onpage");
    rt.frame(0.02);
    assert_eq!(
        rt.state.panel.take_pending_conversation(None),
        Some(("ses_fixture".into(), None))
    );
    assert!(rt.state.panel.take_pending_conversation(None).is_none());

    // 3. When selected_summary has a strictly newer revision than detail.snapshot, one-time Edit
    // stays disabled and open_edit_mission refuses to stamp the newer summary revision onto stale
    // detail fields.
    let stale_detail: MapHeader = serde_json::from_value(json!({
        "root": {
            "version": 1, "id": "m-stale", "projectID": "project", "projectCanonical": "/fixture",
            "title": "Stale Rev 8", "excerpt": "Stale Rev 8", "template": "debug",
            "status": "active", "runState": "running",
            "coordinatorSessionId": "ses_stale", "revision": 8, "createdAt": 1, "updatedAt": 2,
            "historyTruncated": false, "bodies": {}
        },
        "collections": {},
        "tasks": {"page": {"order": "", "offset": 0, "end": 0, "total": 0, "counts": {}, "reports": 0}, "pins": [], "reportPins": [], "version": ""}
    }))
    .unwrap();
    let mut newer_summary = summary("m-stale", "Newer Rev 10");
    newer_summary.revision = 10;
    rt.update(|h, _| {
        h.panel.one_time.close();
        h.panel.summaries = vec![newer_summary];
        h.panel.selected = Some("m-stale".into());
        h.panel.overflow_menu_open = true;
        h.panel.detail.snapshot = Some(Snapshot {
            header: stale_detail,
            tasks: Rc::new(TaskRows::new(vec![])),
            reports: Default::default(),
            end: 0,
            attention_end: 0,
        });
    });
    rt.frame(0.02);
    let stale_tree = rt.accessibility_json();
    let stale_edit_btn = find_key(&stale_tree, "mission-menu-edit").expect("stale edit menu item");
    assert!(
        is_disabled(stale_edit_btn),
        "one-time Edit must stay disabled when summary revision is newer than detail.snapshot: {stale_edit_btn}"
    );
    rt.update(|h, _| h.panel.open_edit_mission("m-stale"));
    assert!(
        rt.state.panel.one_time.mode.is_none(),
        "open_edit_mission must refuse opening when summary revision exceeds detail.snapshot revision"
    );
}

#[test]
fn collapsed_selected_mission_keeps_calendar_editor_feedback_and_action_callouts_visible() {
    use crate::missions::panel_body;
    use codenomad_client::missions::CalendarView;
    use rune::{Env, Runtime};
    use rune_theme_codenomad::missions::{self as mtheme, CalloutTone};
    use serde_json::json;

    struct Harness {
        panel: Panel,
        fallback: TextEdit,
        show_action_callout: bool,
    }

    let mut state = panel();
    state.visible = true;
    state.supported = Some(true);
    let mut row = summary("msn-cal", "Nightly sweep");
    row.task_count = Some(2);
    assert!(state.accept(
        Kind::Summaries,
        Read::Refresh,
        page("project", "first", 0, 1, vec![row]),
    ));
    let cal: CalendarView = serde_json::from_value(json!({
        "id": "cal-1",
        "title": "Nightly sweep",
        "paused": false,
        "missionID": "msn-cal",
        "mission": {"title": "Nightly sweep", "objective": "Run nightly sweep"},
        "last": {
            "at": 1700000000000u64,
            "launches": 3,
            "missionID": "msn-cal",
            "outcome": "idle",
            "status": "completed",
            "history": []
        },
        "rules": [{
            "automationID": "aut-1",
            "trigger": {"type": "cron", "cron": "0 9 * * *", "tz": "UTC"},
            "tz": "UTC",
            "nextDueAt": 1900000000000u64,
            "runCount": 3
        }]
    }))
    .unwrap();
    state.calendars.fixture_set_entries(vec![cal]);
    state.select("msn-cal");
    assert!(!state.is_mission_expanded("msn-cal"));

    let mut rt = Runtime::new(
        Harness {
            panel: state,
            fallback: TextEdit::new(""),
            show_action_callout: false,
        },
        |h, _| {
            crate::strings::with_locale("en", || {
                let actions = h.show_action_callout.then(|| {
                    mtheme::callout("Follow-up needed", CalloutTone::Danger, "alert")
                        .key("mission-collapsed-action-callout")
                });
                panel_body(
                    &h.panel,
                    |h: &mut Harness| (Some(&mut h.panel), &mut h.fallback),
                    actions,
                    None,
                    false,
                    |_, _| {},
                )
            })
        },
        (420.0, 900.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    // Idle collapsed selection mounts no empty detail shell.
    assert!(rt.find("mission-detail").is_none());
    assert!(rt.find("mission-calendar-detail").is_none());

    // Live lifecycle/briefing action callouts render beneath the collapsed row without expanding facts.
    rt.update(|h, tx| {
        h.show_action_callout = true;
        tx.instant();
    });
    rt.frame(0.02);
    assert!(rt.find("mission-collapsed-action-callout").is_some());
    assert!(rt.find("mission-calendar-launch").is_none());

    // Calendar mutation feedback renders beneath the collapsed row without expanding schedule facts.
    rt.update(|h, tx| {
        h.show_action_callout = false;
        h.panel.calendars.feedback = Some("missions.control.mutation.conflict");
        tx.instant();
    });
    rt.frame(0.04);
    assert!(rt.find("mission-calendar-feedback").is_some());
    assert!(rt.find("mission-calendar-launch").is_none());

    // Opening the calendar editor expands the row; collapsing via chevron keeps the editor usable.
    rt.update(|h, tx| {
        h.panel.calendars.feedback = None;
        h.panel.open_calendar_editor("cal-1");
        tx.instant();
    });
    rt.frame(0.06);
    assert!(rt.state.panel.is_mission_expanded("msn-cal"));
    assert!(rt.find("mission-calendar-launch").is_some());
    assert!(rt.find("mission-calendar-editor").is_some());

    let (ex, ey) = rt.find("mission-row-expand-msn-cal").unwrap();
    rt.pointer_down(ex, ey);
    rt.pointer_up(ex, ey);
    rt.frame(0.08);
    assert!(!rt.state.panel.is_mission_expanded("msn-cal"));
    assert!(
        rt.find("mission-calendar-launch").is_none(),
        "collapsing the row hides schedule facts"
    );
    assert!(
        rt.find("mission-calendar-editor").is_some(),
        "open calendar editor must stay visible when its selected row is collapsed"
    );

    // Cancelling the visible editor unlocks the toolbar and removes the collapsed shell.
    let (cx, cy) = rt
        .find("mission-calendar-cancel")
        .expect("cancel button remains reachable");
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    rt.frame(0.10);
    assert!(rt.state.panel.calendars.editor.is_none());
    assert!(rt.find("mission-calendar-editor").is_none());
    assert!(rt.find("mission-detail").is_none());
    let (create_x, create_y) = rt.find("missions-create").expect("create button");
    rt.pointer_down(create_x, create_y);
    rt.pointer_up(create_x, create_y);
    rt.frame(0.12);
    assert!(
        rt.state.panel.one_time.is_open(),
        "closing the calendar editor must unlock the panel toolbar"
    );
}

#[test]
fn collapsing_parent_of_selected_sub_mission_keeps_open_calendar_editor_accessible() {
    use crate::missions::panel as view;
    use codenomad_client::missions::CalendarView;
    use rune::{Env, Runtime};
    use serde_json::json;

    let mut state = panel();
    state.visible = true;
    state.supported = Some(true);
    let mut parent = summary("msn-root", "Parent Mission");
    parent.task_count = Some(1);
    let mut child = summary("msn-sub", "Scheduled Sub-Mission");
    child.parent_id = Some("msn-root".into());
    child.root_id = Some("msn-root".into());
    child.task_count = Some(0);
    assert!(state.accept(
        Kind::Summaries,
        Read::Refresh,
        page("project", "first", 0, 2, vec![parent, child]),
    ));
    let cal: CalendarView = serde_json::from_value(json!({
        "id": "cal-sub",
        "title": "Scheduled Sub-Mission",
        "paused": false,
        "missionID": "msn-sub",
        "mission": {"title": "Scheduled Sub-Mission", "objective": "Run child"},
        "last": {
            "at": 1700000000000u64,
            "launches": 1,
            "missionID": "msn-sub",
            "outcome": "idle",
            "status": "completed",
            "history": []
        },
        "rules": [{
            "automationID": "aut-sub",
            "trigger": {"type": "cron", "cron": "0 9 * * *", "tz": "UTC"},
            "tz": "UTC",
            "nextDueAt": 1900000000000u64,
            "runCount": 1
        }]
    }))
    .unwrap();
    state.calendars.fixture_set_entries(vec![cal]);
    state.select("msn-sub");
    state.open_calendar_editor("cal-sub");

    let mut rt = Runtime::new(
        (state, TextEdit::new("")),
        |s, _| {
            crate::strings::with_locale("en", || {
                view(&s.0, |s: &mut (Panel, TextEdit)| (Some(&mut s.0), &mut s.1))
            })
        },
        (420.0, 900.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    assert!(rt.find("mission-row-msn-sub").is_some());
    assert!(rt.find("mission-calendar-editor").is_some());

    // Collapsing the parent hides the child row, yet the open calendar editor remains reachable.
    let (px, py) = rt.find("mission-row-expand-msn-root").unwrap();
    rt.pointer_down(px, py);
    rt.pointer_up(px, py);
    rt.frame(0.02);
    assert!(!rt.state.0.is_mission_expanded("msn-root"));
    assert!(rt.find("mission-row-msn-sub").is_none());
    assert!(
        rt.find("mission-calendar-editor").is_some(),
        "collapsing an ancestor must not strand an open calendar editor"
    );

    let (cx, cy) = rt.find("mission-calendar-cancel").unwrap();
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    rt.frame(0.04);
    assert!(rt.state.0.calendars.editor.is_none());
    assert!(rt.find("mission-calendar-editor").is_none());
}

#[test]
fn search_no_match_tooltips_calendar_retry_and_briefs_locking_work() {
    use crate::missions::{
        briefs::{Editor as BriefEditor, Mode as BriefMode},
        panel as view,
    };
    use rune::{Env, Runtime};

    let mut state = panel();
    assert!(state.accept(
        Kind::Summaries,
        Read::Refresh,
        page(
            "project",
            "v1",
            0,
            1,
            vec![summary("a", "Alpha Mission With Very Long Title")],
        ),
    ));
    state.select("a");
    state.filter = TextEdit::new("unmatched-query");

    let mut rt = Runtime::new(
        (state, TextEdit::new("")),
        |s, _| {
            crate::strings::with_locale("en", || {
                view(&s.0, |s: &mut (Panel, TextEdit)| (Some(&mut s.0), &mut s.1))
            })
        },
        (360.0, 600.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    assert!(
        rt.find("mission-row-a").is_none(),
        "unmatched selected mission must not hide noMatch state"
    );
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("No matching mission"),
        "active search with no matches must render noMatch even with a selection"
    );

    // Clearing the filter restores the row with a hover tooltip carrying the full title.
    rt.update(|s, _| s.0.filter = TextEdit::new(""));
    rt.frame(0.02);
    let row_el = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("mission-row-a"))
        .expect("mission row");
    assert_eq!(
        row_el.help.as_deref(),
        Some("Alpha Mission With Very Long Title")
    );

    // Concurrent failures share a single retry action.
    rt.update(|s, _| {
        s.0.calendars.failed = true;
        s.0.lanes[Kind::Summaries as usize].failed = true;
    });
    rt.frame(0.02);
    assert_eq!(
        rt.elements()
            .iter()
            .filter(|e| e.key.as_deref() == Some("mission-inventory-retry"))
            .count(),
        1
    );

    // Briefs open locks Create and toolbar controls consistently and participates in Escape.
    rt.update(|s, _| s.0.briefs.mode = Some(BriefMode::Choose(BriefEditor::Create)));
    rt.frame(0.02);
    assert!(rt.state.0.inline_form_open());
    fn find_node<'a>(tree: &'a serde_json::Value, key: &str) -> Option<&'a serde_json::Value> {
        if tree["key"] == key {
            Some(tree)
        } else {
            tree["children"]
                .as_array()?
                .iter()
                .find_map(|child| find_node(child, key))
        }
    }
    let tree = rt.accessibility_json();
    let create_node = find_node(&tree, "missions-create").expect("create button");
    assert!(
        create_node["states"]
            .as_array()
            .is_some_and(|states| states.iter().any(|st| st == "disabled")),
        "briefs open must lock Create button: {create_node}"
    );
    let briefs_node = find_node(&tree, "mission-brief-editor").expect("briefs card");
    assert_eq!(briefs_node["role"], "region");
    assert!(rt.find("mission-brief-cancel").is_some());
    let (cx, cy) = rt.find("mission-brief-cancel").unwrap();
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    rt.frame(0.02);
    assert!(rt.state.0.briefs.mode.is_none());

    // Pressing Escape inside Briefs dismisses it cleanly.
    rt.update(|s, _| s.0.briefs.mode = Some(BriefMode::Choose(BriefEditor::Create)));
    rt.frame(0.02);
    rt.update(|_, tx| tx.focus("mission-brief-cancel", true));
    rt.frame(0.02);
    rt.key(rune::Key::Escape.into());
    rt.frame(0.02);
    assert!(
        rt.state.0.briefs.mode.is_none(),
        "Escape must close inline Briefs card"
    );
}
