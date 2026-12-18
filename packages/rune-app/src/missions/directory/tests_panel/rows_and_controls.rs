use super::super::{
    tests::{find_key, page, panel, summary},
    *,
};
use crate::missions::observation::RowActivity;
use codenomad_client::missions::Status;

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
    let tree = rt.accessibility_json();
    let row = find_key(&tree, "mission-row-a").unwrap();
    assert_eq!(row["name"], "Alpha");
    assert_eq!(row["description"], "In progress");
    let tree = tree.to_string();
    assert!(tree.contains("Search filters loaded missions only"));
    assert!(!tree.contains("No missions yet"));
    assert!(!tree.contains("No matching mission"));

    // Refresh stays enabled even while a summaries read is in flight so coalesced refresh
    // can queue a trailing read and refresh detail/activity/calendars immediately.
    let (cancel, _cancelled) = CancelToken::new();
    rt.state.0.lanes[Kind::Summaries as usize].active = Some((1, cancel));
    rt.frame(0.04);
    assert!(rt.state.0.busy(Kind::Summaries));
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
    fn is_disabled(node: &rune::rune_json::Value) -> bool {
        node["states"]
            .as_array()
            .is_some_and(|states| states.iter().any(|s| s == "disabled"))
    }
    let selected_tree = rt.accessibility_json();
    let primary_node = find_key(&selected_tree, "mission-control-primary").expect("primary button");
    assert_eq!(primary_node["name"], "Scheduling · Pause");
    assert!(!is_disabled(primary_node));
    let stop_node = find_key(&selected_tree, "mission-control-stop").expect("stop button");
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
    assert!(find_key(&menu_tree, "mission-toolbar-more-menu").is_some());
    assert!(find_key(&menu_tree, "mission-menu-request").is_none());
    assert!(find_key(&menu_tree, "mission-menu-interrupt").is_some());
    assert!(find_key(&menu_tree, "mission-menu-edit").is_some());

    // Escape dismisses the modal overflow menu and restores row accessibility.
    rt.key(rune::Key::Escape.into());
    rt.frame(0.02);
    assert!(!rt.state.0.overflow_menu_open);

    // Opening the calendar editor disables Barre 2 and closes when selecting another mission.
    rt.update(|s, _| s.0.open_calendar_editor("cal-sync"));
    rt.frame(0.02);
    let edit_tree = rt.accessibility_json();
    assert!(is_disabled(
        find_key(&edit_tree, "mission-control-primary").unwrap()
    ));
    assert!(is_disabled(
        find_key(&edit_tree, "missions-create").unwrap()
    ));
    rt.update(|s, _| s.0.select("m-paused"));
    assert!(rt.state.0.calendars.editor.is_none());

    // A failed calendar refresh keeps the displayed rows and offers one retry.
    rt.update(|s, _| s.0.calendars.failed = true);
    rt.frame(0.02);
    let failed_tree = rt.accessibility_json();
    assert!(find_key(&failed_tree, "mission-inventory-retry").is_some());
    rt.update(|s, _| s.0.calendars.failed = false);
    rt.frame(0.02);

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
