use super::*;
use codenomad_client::missions::Status;

fn panel() -> Panel {
    let mut backend = Backend::unauthenticated("http://127.0.0.1:1/").unwrap();
    backend.workspace = "fixture".into();
    Panel::new(
        backend,
        Some("project".into()),
        Reads::default(),
        std::sync::Arc::new(|| {}),
    )
}

fn summary(id: &str, title: &str) -> Summary {
    Summary {
        id: id.into(),
        title: Some(title.into()),
        objective: "Fixture".into(),
        status: Status::Active,
        run_state: None,
        coordinator_session_id: "ses_fixture".into(),
        actor_count: 1,
        updated_at: 0.0,
        revision: 0,
        finish_sequence: None,
        task_count: None,
    }
}

fn page(project: &str, order: &str, offset: u64, total: u64, rows: Vec<Summary>) -> DirectoryPage {
    DirectoryPage {
        project_id: project.into(),
        finish_high_water: None,
        window: Window {
            order: order.into(),
            offset,
            end: offset + rows.len() as u64,
            total,
        },
        rows: DirectoryRows::Summaries(rows),
    }
}

#[test]
fn keeps_selection_until_complete_coverage_and_pins_it_in_search() {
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
        ["a", "b"]
    );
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
fn a_changed_order_parks_retry_at_the_first_window() {
    let mut panel = panel();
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
    assert_eq!(panel.lanes[kind as usize].failed, Some(Read::Refresh));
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

    // Clicking `…` opens the overflow menu with Request an update, Interrupt now, and Edit.
    let (mx, my) = rt.find("mission-toolbar-more").unwrap();
    rt.pointer_down(mx, my);
    rt.pointer_up(mx, my);
    rt.frame(0.02);
    let menu_tree = rt.accessibility_json();
    assert!(find_key_tree(&menu_tree, "mission-toolbar-more-menu").is_some());
    assert!(find_key_tree(&menu_tree, "mission-menu-request").is_some());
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

    // A calendar read failure still surfaces a visible alert in the panel.
    rt.update(|s, _| s.0.calendars.failed = true);
    rt.frame(0.02);
    let failed_tree = rt.accessibility_json();
    assert!(find_key_tree(&failed_tree, "mission-calendars-error").is_some());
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
        |s, _| crate::strings::with_locale("en", || controls(&s.0, &s.1, "occ", |_, _, _| {})),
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
fn passive_row_activity_probe_marks_interrupted_before_selection_and_survives_selection_refresh() {
    use crate::files::test_http::Http;
    use crate::missions::{panel as view, view::mission_status_and_tone};
    use codenomad_client::missions::{RunState, content_digest};
    use rune::{Env, Runtime};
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
        state.visible = true;
        state.supported = Some(true);

        let mut interrupted = summary("m-int", "Backlog #10");
        interrupted.status = Status::Active;
        interrupted.run_state = Some(RunState::Running);
        interrupted.revision = 5;
        interrupted.task_count = Some(4);
        assert!(state.accept(
            Kind::Summaries,
            Read::Refresh,
            page("project", "first", 0, 1, vec![interrupted]),
        ));

        let mut tx = rune::Tx::default();
        // Arm and fire the passive row-activity probe without selecting `m-int`.
        state.refresh_when_due(0.30, &mut tx);
        let req = http.accept().await;
        assert!(
            req.header
                .starts_with("POST /api/workspaces/fixture/missions/panel-page "),
            "unexpected request: {}",
            req.header
        );
        assert_eq!(req.body["source"], "activity");
        assert_eq!(req.body["missionID"], "m-int");

        let obs = json!({
            "context": {
                "id": "m-int",
                "projectID": "project",
                "revision": 5,
                "status": "active",
                "coordinatorSessionId": "ses_fixture",
                "actors": [{
                    "sessionId": "ses_fixture",
                    "title": "Coordinator",
                    "location": {"directory": "/fixture"},
                    "reportOwed": true,
                    "callOpen": false
                }],
                "actorPage": {"order": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "offset": 0, "end": 1, "total": 1},
                "discardedEvents": 0,
                "controlUnavailable": false,
                "notificationUnavailable": false,
                "cleanupUnavailable": false
            },
            "coverage": "observed",
            "requests": {"state": "observed", "items": []},
            "activity": {
                "actors": [{"sessionId": "ses_fixture", "state": "idle-without-report"}],
                "family": {"state": "observed", "members": []}
            }
        })
        .to_string();
        let digest = content_digest(&format!("[{obs}]"));
        woken.store(false, Ordering::Relaxed);
        req.reply(
            200,
            json!({
                "available": true,
                "version": 1,
                "projectID": "project",
                "source": "activity",
                "missionID": "m-int",
                "revision": 5,
                "phase": "observed",
                "observedAt": 100,
                "discardedEvents": 0,
                "controlUnavailable": false,
                "notificationUnavailable": false,
                "cleanupUnavailable": false,
                "page": {
                    "digest": digest,
                    "total": 1,
                    "pieces": [{"index": 0, "offset": 0, "characters": obs.encode_utf16().count(), "text": obs}]
                }
            }),
        )
        .await;

        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
        while !woken.load(Ordering::Relaxed) && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(state.poll(), "passive activity completion must wake and settle");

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

        // Before selection: unselected row already shows Interrupted.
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
        let before_tree = rt.accessibility_json();
        assert_eq!(
            find_key(&before_tree, "mission-row-m-int").unwrap()["description"],
            "Interrupted"
        );

        // Selecting the mission and running sync_row_activities must preserve Interrupted
        // while the selected mission's detail and observation reads are still in flight.
        rt.state.0.select("m-int");
        rt.state.0.sync_row_activities();
        rt.frame(0.05);
        let after_tree = rt.accessibility_json();
        assert_eq!(
            find_key(&after_tree, "mission-row-m-int").unwrap()["description"],
            "Interrupted"
        );
        crate::strings::with_locale("en", || {
            let (reader_label, reader_tone) = mission_status_and_tone(
                &rt.state.0,
                "m-int",
                Status::Active,
                Some(RunState::Running),
            );
            assert_eq!(reader_label, "Interrupted");
            assert_eq!(reader_tone, rune_theme_codenomad::missions::StatusTone::Paused);
        });
    });
}

#[test]
fn ba57_row_click_selects_without_expanding_and_chevron_alone_toggles_expansion() {
    let mut state = panel();
    state.visible = true;
    state.supported = Some(true);
    let mut first = summary("m-1", "First mission");
    first.task_count = Some(3);
    let mut second = summary("m-2", "Second mission");
    second.task_count = Some(2);
    assert!(state.accept(
        Kind::Summaries,
        Read::Refresh,
        page("project", "first", 0, 2, vec![first, second]),
    ));

    // Selecting a mission row selects it without expanding its disclosure.
    state.select("m-2");
    assert_eq!(state.selected.as_deref(), Some("m-2"));
    assert!(
        !state.is_mission_expanded("m-2"),
        "BA57: clicking/selecting a mission row must not auto-expand it"
    );

    // Only toggling the chevron expands and collapses the mission.
    state.toggle_mission_expanded("m-2");
    assert!(
        state.is_mission_expanded("m-2"),
        "BA57: chevron toggle must expand the mission"
    );
    state.toggle_mission_expanded("m-2");
    assert!(
        !state.is_mission_expanded("m-2"),
        "BA57: second chevron toggle must collapse the mission"
    );
}
