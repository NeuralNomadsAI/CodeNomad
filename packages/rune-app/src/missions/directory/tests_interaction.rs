mod sub_missions;

use super::{
    tests::{page, panel, summary},
    *,
};
use codenomad_client::missions::Status;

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
        // The journal can advance between the summary and the exact activity read.
        interrupted.revision = 4;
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
fn row_click_selects_without_expanding_and_chevron_alone_toggles_expansion() {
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
        "clicking/selecting a mission row must not auto-expand it"
    );

    // Only toggling the chevron expands and collapses the mission.
    state.toggle_mission_expanded("m-2");
    assert!(
        state.is_mission_expanded("m-2"),
        "chevron toggle must expand the mission"
    );
    state.toggle_mission_expanded("m-2");
    assert!(
        !state.is_mission_expanded("m-2"),
        "second chevron toggle must collapse the mission"
    );
}

#[test]
fn single_selection_toolbar_handoff_no_scenario_chip_and_task_reader_parity() {
    use crate::missions::{
        detail::Snapshot, panel_body, reader_view_with_open, task_rows::TaskRows,
    };
    use codenomad_client::missions::{MapHeader, Report, Task, content_digest};
    use rune::{Env, Runtime};
    use serde_json::json;
    use std::rc::Rc;

    struct Harness {
        panel: Panel,
        fallback: TextEdit,
        opened_sessions: Vec<String>,
    }

    let mut state = panel();
    state.visible = true;
    state.supported = Some(true);
    let mut m1 = summary("msn-1", "Fiche 25 — Authentification");
    m1.task_count = Some(2);
    assert!(state.accept(
        Kind::Summaries,
        Read::Refresh,
        page("project", "first", 0, 1, vec![m1]),
    ));
    state.select("msn-1");
    state.toggle_mission_expanded("msn-1");

    let brief_digest = content_digest("Write complete specification.");
    let summary_digest = content_digest("Spec completed cleanly.");
    let evidence_digest = content_digest("[\"docs/spec.md\"]");
    let task_with_worker_json = json!({
        "id": "tsk-spec",
        "key": "spec",
        "title": "Rédiger la spécification",
        "role": "business-analyst",
        "status": "completed",
        "blockedBy": [],
        "order": 0,
        "createdAt": 1,
        "updatedAt": 2,
        "dependents": 1,
        "reportCount": 1,
        "outstandingExecution": false,
        "actorSessionId": "ses_worker_spec",
        "bodies": { "brief": { "characters": 29, "digest": brief_digest } },
        "report": {
            "id": "rep-spec",
            "taskKey": "spec",
            "sessionId": "ses_worker_spec",
            "outcome": "completed",
            "excerpt": "Spec completed cleanly.",
            "createdAt": 2
        }
    });
    let task_with_worker: Task = serde_json::from_value(task_with_worker_json.clone()).unwrap();
    let task_without_worker: Task = serde_json::from_value(json!({
        "id": "tsk-impl",
        "key": "impl",
        "title": "Implémenter la couche API",
        "role": "developer",
        "status": "ready",
        "blockedBy": ["spec"],
        "order": 1,
        "createdAt": 1,
        "updatedAt": 2,
        "dependents": 0,
        "reportCount": 0,
        "outstandingExecution": false
    }))
    .unwrap();
    let report: Report = serde_json::from_value(json!({
        "id": "rep-spec",
        "taskKey": "spec",
        "sessionId": "ses_worker_spec",
        "outcome": "completed",
        "excerpt": "Spec completed cleanly.",
        "createdAt": 2,
        "bodies": {
            "summary": { "characters": 23, "digest": summary_digest },
            "evidence": { "characters": 17, "digest": evidence_digest }
        }
    }))
    .unwrap();
    let header: MapHeader = serde_json::from_value(json!({
        "root": {
            "version": 1, "id": "msn-1", "projectID": "project", "projectCanonical": "/fixture",
            "title": "Fiche 25 — Authentification", "excerpt": "Deliver auth",
            "template": "delivery", "status": "active", "coordinatorSessionId": "ses_fixture",
            "revision": 2, "createdAt": 1, "updatedAt": 2, "historyTruncated": false, "bodies": {}
        },
        "collections": {},
        "tasks": {
            "page": {"order": "", "offset": 0, "end": 2, "total": 2, "counts": {"completed": 1, "ready": 1}, "reports": 1},
            "pins": [], "reportPins": [], "version": ""
        }
    }))
    .unwrap();
    let mut reports = HashMap::new();
    reports.insert(report.id.clone(), report);
    state.detail.observe("msn-1", 2);
    state.detail.snapshot = Some(Snapshot {
        header,
        tasks: Rc::new(TaskRows::new(vec![task_with_worker, task_without_worker])),
        reports,
        end: 2,
        attention_end: 0,
    });
    state.observation.fixture_actor("ses_worker_spec");

    let harness = Harness {
        panel: state,
        fallback: TextEdit::new(""),
        opened_sessions: Vec::new(),
    };
    let mut rt = Runtime::new(
        harness,
        |s, _| {
            crate::strings::with_locale("en", || {
                let open_conv = Rc::new(|h: &mut Harness, session_id: String, _: &mut rune::Tx| {
                    h.opened_sessions.push(session_id);
                });
                let panel_el = panel_body(
                    &s.panel,
                    |h: &mut Harness| (Some(&mut h.panel), &mut h.fallback),
                    None,
                    None,
                    false,
                    |_, _| {},
                );
                let reader_el = reader_view_with_open(
                    &s.panel,
                    |h: &mut Harness| Some(&mut h.panel),
                    Some(open_conv),
                    |h: &mut Harness, _| {
                        let _ = h.panel.close_reader();
                    },
                );
                if s.panel.visible {
                    rune::row().child(panel_el).child(reader_el)
                } else {
                    reader_el
                }
            })
        },
        (1100.0, 680.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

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

    // Selected mission title stays regular weight (400) and no scenario chip row mounts.
    let initial_tree = rt.accessibility_json();
    let initial_dump = initial_tree.to_string();
    assert!(
        rt.find("mission-detail-playbook").is_none() && !initial_dump.contains("Product delivery"),
        "expanded one-time mission must omit scenario/playbook chip row"
    );
    let mission_title = rt
        .elements()
        .into_iter()
        .find(|el| el.text.as_deref() == Some("Fiche 25 — Authentification"))
        .expect("mission title text");
    assert_eq!(
        mission_title.text_style.as_ref().map(|f| f.weight),
        Some(400.0),
        "selected mission title must keep regular weight (400)"
    );

    // Zero per-row controls, zero role chips, zero inline preview cards on tasks.
    assert!(rt.find("mission-task-eye-tsk-spec").is_none());
    assert!(rt.find("mission-task-open-tsk-spec").is_none());
    assert!(rt.find("mission-task-expand-tsk-spec").is_none());
    assert!(rt.find("mission-task-preview-tsk-spec").is_none());
    assert!(!initial_dump.contains("Business analyst"));
    assert!(!initial_dump.contains("Developer"));

    // Clicking a task selects ONLY the task (clearing mission row highlight) without opening reader.
    let (tx, ty) = rt
        .find("mission-task-select-tsk-spec")
        .expect("task select button");
    rt.pointer_down(tx, ty);
    rt.pointer_up(tx, ty);
    rt.frame(0.02);
    assert!(
        !rt.state.panel.has_reader(),
        "click alone must not open reader"
    );
    let mission_container = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("mission-row-container-msn-1"))
        .expect("mission row container");
    let task_container = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("mission-task-tsk-spec"))
        .expect("task row container");
    assert_eq!(
        mission_container.fill.a, 0.0,
        "mission row highlight must clear when a child task is selected"
    );
    assert!(
        task_container.fill.a > 0.0,
        "selected task row must hold the single tree highlight"
    );

    // Toolbar hands off to the selected task: Play/Stop/Delete/More disabled, Eye & Open enabled.
    let task_tree = rt.accessibility_json();
    assert!(is_disabled(
        find_key(&task_tree, "mission-control-primary").unwrap()
    ));
    assert!(is_disabled(
        find_key(&task_tree, "mission-control-stop").unwrap()
    ));
    assert!(!is_disabled(
        find_key(&task_tree, "mission-toolbar-overview").unwrap()
    ));
    let open_node = find_key(&task_tree, "mission-toolbar-open-conversation").unwrap();
    assert!(!is_disabled(open_node));
    assert!(is_disabled(
        find_key(&task_tree, "mission-toolbar-delete").unwrap()
    ));
    assert!(is_disabled(
        find_key(&task_tree, "mission-toolbar-more").unwrap()
    ));

    // Clicking Open conversation on the toolbar opens the task's owned worker conversation.
    let (ox, oy) = rt.find("mission-toolbar-open-conversation").unwrap();
    rt.pointer_down(ox, oy);
    rt.pointer_up(ox, oy);
    rt.frame(0.02);
    assert_eq!(
        rt.state.panel.take_pending_conversation(None),
        Some(("ses_worker_spec".into(), None))
    );
    rt.click("mission-task-select-tsk-impl");
    rt.frame(0.02);
    assert!(rt.state.panel.follow_conversation);
    assert!(rt.state.panel.take_pending_conversation(None).is_none());
    rt.click("mission-task-select-tsk-spec");
    rt.frame(0.02);
    let follow_epoch = rt.state.panel.navigation_epoch();
    assert_eq!(
        rt.state.panel.take_pending_conversation(None),
        Some(("ses_worker_spec".into(), None))
    );
    // A stale epoch or a superseded navigation ticket disarms the retry.
    let panel = &mut rt.state.panel;
    panel.retry_followed_conversation((follow_epoch.0 + 1, follow_epoch.1), 7);
    assert!(panel.take_pending_conversation_at(None, Some(7)).is_none());
    panel.retry_followed_conversation(follow_epoch, 7);
    assert!(panel.take_pending_conversation_at(None, Some(8)).is_none());
    assert!(!panel.has_pending_conversation());
    panel.retry_followed_conversation(follow_epoch, 8);
    assert_eq!(
        panel.take_pending_conversation_at(None, Some(8)),
        Some(("ses_worker_spec".into(), None))
    );

    // Clicking the single Eye button opens the Task Reader for the selected task.
    let (ex, ey) = rt.find("mission-toolbar-overview").unwrap();
    rt.pointer_down(ex, ey);
    rt.pointer_up(ex, ey);
    rt.frame(0.02);
    assert!(rt.state.panel.reader.is_task_open("msn-1", "tsk-spec"));

    // Task Reader header has title + Open conversation + close, NO status pill, NO `key · role` subtitle.
    assert!(rt.find("mission-reader-open-conversation").is_some());
    assert!(rt.find("mission-reader-info").is_some());

    // Hiding the Missions panel while the Task Reader stays open must preserve observed actors
    // so the reader's Open conversation button stays mounted and clickable.
    let epoch_before_hide = rt.state.panel.navigation_epoch();
    rt.update(|h, _| h.panel.show(false));
    rt.frame(0.02);
    assert!(
        rt.state.panel.observation.includes_actor("ses_worker_spec"),
        "hiding panel while reader is open must keep observed actors alive"
    );
    let (rox, roy) = rt
        .find("mission-reader-open-conversation")
        .expect("reader Open conversation must remain mounted while panel is hidden");
    rt.pointer_down(rox, roy);
    rt.pointer_up(rox, roy);
    rt.frame(0.02);
    assert_eq!(rt.state.opened_sessions, vec!["ses_worker_spec"]);
    assert_eq!(rt.state.panel.navigation_epoch(), epoch_before_hide);
    rt.update(|h, _| h.panel.fixture_set_visible(true));
    rt.frame(0.02);
    let reader_elements = rt.elements();
    let reader_el = reader_elements
        .iter()
        .find(|el| el.key.as_deref() == Some("mission-reader"))
        .expect("mission reader");
    let reader_prefix = format!("{}/", reader_el.path);
    let outcome_el = reader_elements
        .iter()
        .find(|el| el.path.starts_with(&reader_prefix) && el.text.as_deref() == Some("Complete"))
        .expect("plain text outcome line in Task Reader");
    assert!(
        outcome_el.fill.a == 0.0 && outcome_el.radius == 0.0 && outcome_el.role != "status",
        "Task Reader must render outcome as plain text without a status badge pill: {outcome_el:?}"
    );
    assert!(
        !reader_elements.iter().any(|el| {
            el.path.starts_with(&reader_prefix)
                && el.role == "status"
                && el
                    .text
                    .as_deref()
                    .is_some_and(|s| s == "Complete" || s == "Completed")
        }),
        "Task Reader must not mount a status pill for task/report outcome"
    );
    assert!(
        !reader_elements.iter().any(|el| {
            el.path.starts_with(&reader_prefix)
                && el
                    .text
                    .as_deref()
                    .is_some_and(|s| s.contains("spec · Business analyst"))
        }),
        "Task Reader header must not render visible `key · role` subtitle"
    );
    // Collapsible Brief and Technical details disclosures are present, closed by default, and not full-width buttons.
    let brief_btn = reader_elements
        .iter()
        .find(|el| el.key.as_deref() == Some("mission-reader-toggle-task-brief"))
        .expect("brief disclosure");
    let tech_btn = reader_elements
        .iter()
        .find(|el| el.key.as_deref() == Some("mission-reader-toggle-task-technical"))
        .expect("technical details disclosure");
    assert!(
        brief_btn.rect[2] < 300.0 && tech_btn.rect[2] < 300.0,
        "Brief and Technical details disclosures must not be full-width buttons: brief={:?} tech={:?}",
        brief_btn.rect,
        tech_btn.rect
    );

    // Selecting the second task (no worker conversation) while the Eye is open follows the reader,
    // advances navigation_epoch (invalidating any in-flight conversation open), and disables Open conversation.
    let epoch_before_switch = rt.state.panel.navigation_epoch();
    let (t2x, t2y) = rt.find("mission-task-select-tsk-impl").unwrap();
    rt.pointer_down(t2x, t2y);
    rt.pointer_up(t2x, t2y);
    rt.frame(0.02);
    assert_ne!(rt.state.panel.navigation_epoch(), epoch_before_switch);
    assert!(rt.state.panel.reader.is_task_open("msn-1", "tsk-impl"));
    assert!(rt.find("mission-reader-open-conversation").is_none());
    let t2_tree = rt.accessibility_json();
    assert!(is_disabled(
        find_key(&t2_tree, "mission-toolbar-open-conversation").unwrap()
    ));

    // Clicking the mission row while the Eye is open returns selection and reader to mission overview.
    let (mx, my) = rt.find("mission-row-msn-1").unwrap();
    rt.pointer_down(mx, my);
    rt.pointer_up(mx, my);
    rt.frame(0.02);
    assert!(rt.state.panel.selected_task.is_none());
    assert!(rt.state.panel.reader.is_overview_open("msn-1"));

    // Clicking the Eye again closes the reader.
    let (ex, ey) = rt.find("mission-toolbar-overview").unwrap();
    rt.pointer_down(ex, ey);
    rt.pointer_up(ex, ey);
    rt.frame(0.02);
    assert!(!rt.state.panel.has_reader());

    // An in-flight open follows a reassignment of the same task.
    let panel = &mut rt.state.panel;
    panel.select_task("msn-1", "tsk-spec", "spec");
    panel.toggle_conversation();
    let epoch = panel.navigation_epoch();
    assert_eq!(
        panel.take_pending_conversation(None),
        Some(("ses_worker_spec".into(), None))
    );
    let mut reassigned = task_with_worker_json;
    reassigned["actorSessionId"] = json!("ses_reassigned");
    let task: Task = serde_json::from_value(reassigned).unwrap();
    let snap = panel.detail.snapshot.as_mut().unwrap();
    snap.tasks = Rc::new(TaskRows::new(vec![task]));
    snap.header.tasks.page.total = 1;
    snap.header.tasks.page.end = 1;
    snap.end = 1;
    panel.observation.fixture_actor("ses_reassigned");
    assert!(!panel.matches_active_conversation_target("ses_worker_spec"));
    panel.retry_followed_conversation(epoch, 9);
    assert_eq!(
        panel.take_pending_conversation_at(None, Some(9)),
        Some(("ses_reassigned".into(), None))
    );

    // The replacement is still opening when the selected task disappears.
    let opening = panel.navigation_epoch();
    let snap = panel.detail.snapshot.as_mut().unwrap();
    snap.tasks = Rc::new(TaskRows::new(Vec::new()));
    snap.header.tasks.page.total = 0;
    snap.header.tasks.page.end = 0;
    snap.end = 0;
    assert!(panel.poll());
    assert!(panel.selected_task.is_none());
    assert!(panel.follow_conversation);
    assert_eq!(
        panel.selected_conversation().as_deref(),
        Some("ses_fixture")
    );
    panel.retry_followed_conversation(opening, 10);
    assert!(panel.take_pending_conversation_at(None, Some(10)).is_none());
    rt.frame(0.02);
    let restored_tree = rt.accessibility_json();
    assert!(
        !is_disabled(find_key(&restored_tree, "mission-toolbar-delete").unwrap()),
        "toolbar must return to mission controls after disappeared task selection clears"
    );
}
