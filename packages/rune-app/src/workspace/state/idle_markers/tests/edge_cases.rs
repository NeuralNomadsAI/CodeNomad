use super::super::super::Tab;
use super::super::hints::observe_bound_tab;
use super::super::{
    ActiveContinuation, ActiveHydration, ActiveHydrationReply, MAX_PENDING_PARENTS,
    MAX_TRACKED_SESSIONS, ParentLookupOutcome, SessionRowStatus, Tracker,
};
use crate::{
    Phase,
    catalog::Project,
    workspace::{self, Snapshot, Workspace},
};
use codenomad_client::bounded;
use std::collections::HashSet;

#[test]
fn intermediate_continuation_cap_overflow_preserves_omitted_working_markers() {
    let mut state = crate::init();
    crate::gallery::shell::fixture(&mut state);
    let project = Project {
        id: "ws1".into(),
        path: "/repo".into(),
        temporary: false,
    };
    let mut ui = workspace::Ui::new();
    ui.fixture_hydrate(Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: vec![Tab::Workspace(Workspace {
            backend_id: None,
            server_id: None,
            folder: "/repo".into(),
            project_name: None,
            temporary: false,
            occurrence: 0,
            workspace_id: Some("ws1".into()),
            active_session_id: Some("ses_other".into()),
            drafts: Default::default(),
            attachment_drafts: Default::default(),
            attachment_parts: Default::default(),
            view: Default::default(),
        })],
        active: Some(0),
    });
    ui.fixture_ready();
    ui.entries[0].project = Some(project);
    // Existing live marker that was omitted because the intermediate page exceeded cap.
    ui.entries[0]
        .idle_markers
        .observe_working("ses_omitted_live", Some(None), 0.5, true);

    let started_at = codenomad_client::stream::pending_observation();
    let (tx1, rx1) = bounded(1);
    let (cancel1, _c1) = bounded(1);
    let overflow_ids: HashSet<String> = (0..=MAX_TRACKED_SESSIONS)
        .map(|i| format!("ses_cap_{i}"))
        .collect();
    tx1.try_send(ActiveHydrationReply::Snapshot(
        codenomad_client::catalog::ActiveSessions {
            ids: overflow_ids,
            complete: false,
            next_cursor: Some("cur_final".into()),
            had_unresolved: false,
        },
    ))
    .unwrap();
    ui.entries[0].idle_markers.active_hydration = Some(ActiveHydration {
        workspace_id: "ws1".into(),
        backend: None,
        watch_id: ui.entries[0].idle_markers.watch_id,
        generation: ui.entries[0].idle_markers.watch_generation,
        started_at,
        reply: rx1,
        _cancel: cancel1,
    });

    state.workspace = Some(ui);
    let mut rt = rune::Runtime::new(
        state,
        |s, cx| crate::shell::tab_strip::strip(s, cx.touch_controls(), false),
        (800.0, 80.0),
        rune::Env::new(false, 1.0),
    );
    rt.poll = Some(workspace::poll);
    rt.frame(1.0);

    {
        let ws = rt.state.workspace.as_mut().unwrap();
        let cont = ws.entries[0]
            .idle_markers
            .active_continuation
            .as_ref()
            .expect("continuation must be retained with overflow flagged");
        assert!(
            cont.had_unresolved,
            "intermediate page exceeding MAX_TRACKED_SESSIONS must set had_unresolved"
        );
        // Deliver an empty final page; merged snapshot must remain incomplete.
        let (tx2, rx2) = bounded(1);
        let (cancel2, _c2) = bounded(1);
        tx2.try_send(ActiveHydrationReply::Snapshot(
            codenomad_client::catalog::ActiveSessions {
                ids: HashSet::new(),
                complete: true,
                next_cursor: None,
                had_unresolved: false,
            },
        ))
        .unwrap();
        ws.entries[0].idle_markers.active_hydration = Some(ActiveHydration {
            workspace_id: "ws1".into(),
            backend: None,
            watch_id: ws.entries[0].idle_markers.watch_id,
            generation: ws.entries[0].idle_markers.watch_generation,
            started_at,
            reply: rx2,
            _cancel: cancel2,
        });
    }
    rt.frame(1.5);

    let ws = rt.state.workspace.as_ref().unwrap();
    assert!(
        ws.entries[0].idle_markers.active_hydration_needed,
        "overflowed continuation must not mark hydration complete"
    );
    assert_eq!(
        ws.entries[0]
            .idle_markers
            .row_status("ses_omitted_live", 1.5, true),
        Some(SessionRowStatus::Working),
        "empty final page after cap overflow must not clear pre-existing Working marker"
    );
}

#[test]
fn parked_tab_stale_streaming_cache_does_not_restore_working_after_reconciliation() {
    let mut state = crate::init();
    crate::gallery::shell::fixture(&mut state);
    state.phase = Phase::Streaming;
    let stale_cache = crate::workspace::state::Cache::take(&mut state);
    assert!(stale_cache.is_session_working());

    let mut ui = workspace::Ui::new();
    ui.fixture_hydrate(Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: vec![
            Tab::Workspace(Workspace {
                backend_id: None,
                server_id: None,
                folder: "/repo-parked".into(),
                project_name: None,
                temporary: false,
                occurrence: 0,
                workspace_id: Some("ws_parked".into()),
                active_session_id: Some("ses_parked".into()),
                drafts: Default::default(),
                attachment_drafts: Default::default(),
                attachment_parts: Default::default(),
                view: Default::default(),
            }),
            Tab::Workspace(Workspace {
                backend_id: None,
                server_id: None,
                folder: "/repo-active".into(),
                project_name: None,
                temporary: false,
                occurrence: 0,
                workspace_id: Some("ws_active".into()),
                active_session_id: Some("ses_active".into()),
                drafts: Default::default(),
                attachment_drafts: Default::default(),
                attachment_parts: Default::default(),
                view: Default::default(),
            }),
        ],
        active: Some(1),
    });
    ui.fixture_ready();
    ui.entries[0].cache = Some(stale_cache);

    // First poll observes the parked tab's initial Streaming cache without stamping fresh fence.
    observe_bound_tab(&mut ui.entries[0], false, &state, 1.0, true);
    assert_eq!(
        ui.entries[0]
            .idle_markers
            .row_status("ses_parked", 1.0, true),
        Some(SessionRowStatus::Working)
    );

    // Complete empty `/api/session/active` clears the stale Working badge.
    let started_at = codenomad_client::stream::pending_observation();
    let complete_empty = codenomad_client::catalog::ActiveSessions {
        ids: HashSet::new(),
        complete: true,
        next_cursor: None,
        had_unresolved: false,
    };
    ui.entries[0].idle_markers.apply_active_snapshot(
        &complete_empty,
        started_at,
        2.0,
        true,
        |_| Some(None),
    );
    assert_eq!(
        ui.entries[0]
            .idle_markers
            .row_status("ses_parked", 2.0, true),
        None,
        "complete active reconciliation must clear stale parked Working badge"
    );

    // Subsequent polls with the unchanged stale cache (even after reconnect/reset) must NOT
    // restore Working.
    observe_bound_tab(&mut ui.entries[0], false, &state, 3.0, true);
    assert_eq!(
        ui.entries[0]
            .idle_markers
            .row_status("ses_parked", 3.0, true),
        None,
        "unchanged parked Streaming cache must not restore Working after reconciliation"
    );
    ui.entries[0].idle_markers.reset_working_on_reconnect();
    observe_bound_tab(&mut ui.entries[0], false, &state, 4.0, true);
    assert_eq!(
        ui.entries[0]
            .idle_markers
            .row_status("ses_parked", 4.0, true),
        None,
        "reset_working_on_reconnect must not let stale parked cache restore Working"
    );
}

#[test]
fn moved_and_confirmed_absent_fence_inflight_active_snapshot() {
    let mut tracker = Tracker::default();
    tracker.observe_working("ses_moved", Some(None), 1.0, true);
    tracker.observe_working("ses_absent", None, 1.0, true);

    // Start `/api/session/active` before the move and confirmed-absence observations.
    let started_before = codenomad_client::stream::pending_observation();
    tracker.observe_moved("ses_moved");
    assert!(tracker.active_hydration_needed);
    tracker.apply_parent_outcome("ses_absent", ParentLookupOutcome::ConfirmedAbsent, 2.0);
    assert_eq!(tracker.row_status("ses_moved", 2.0, true), None);
    assert_eq!(tracker.row_status("ses_absent", 2.0, true), None);

    // Late snapshot started before the move/absence arrives listing both sessions.
    let late_snapshot = codenomad_client::catalog::ActiveSessions {
        ids: HashSet::from(["ses_moved".to_owned(), "ses_absent".to_owned()]),
        complete: true,
        next_cursor: None,
        had_unresolved: false,
    };
    tracker.apply_active_snapshot(&late_snapshot, started_before, 3.0, true, |_| Some(None));
    assert_eq!(
        tracker.row_status("ses_moved", 3.0, true),
        None,
        "in-flight snapshot started before session move must not resurrect departed marker"
    );
    assert_eq!(
        tracker.row_status("ses_absent", 3.0, true),
        None,
        "in-flight snapshot started before ConfirmedAbsent must not resurrect foreign marker"
    );
}

#[test]
fn per_session_parent_backoff_does_not_starve_deferred_unresolved_sessions() {
    let mut tracker = Tracker::default();
    for i in 0..(MAX_PENDING_PARENTS + 8) {
        tracker.observe_working(&format!("ses_p_{i}"), None, 1.0, true);
    }
    assert_eq!(tracker.pending_parents.len(), MAX_PENDING_PARENTS);
    let initially_queued: HashSet<String> = tracker.pending_parents.iter().cloned().collect();
    let deferred_ids: HashSet<String> = tracker
        .sessions
        .keys()
        .filter(|id| !initially_queued.contains(*id))
        .cloned()
        .collect();
    assert_eq!(deferred_ids.len(), 8);

    // Pop the first queued ID and fail it transiently; only that ID enters backoff.
    let failing_id = tracker.pending_parents.pop_front().unwrap();
    let retry_at = tracker
        .apply_parent_outcome(&failing_id, ParentLookupOutcome::TransientFailure, 2.0)
        .unwrap();
    assert!(
        !tracker.pending_parents.iter().any(|id| id == &failing_id),
        "failing session must not be immediately re-queued ahead of healthy sessions"
    );

    // Even AFTER `failing_id`'s retry backoff expires, refilling the single open slot must
    // strictly prioritize an exact never-attempted deferred ID over the ready retry.
    let _ = tracker.refill_pending_parents(retry_at + 1.0);
    assert_eq!(tracker.pending_parents.len(), MAX_PENDING_PARENTS);
    assert!(
        !tracker.pending_parents.iter().any(|id| id == &failing_id),
        "ready retry must not take an open slot ahead of never-attempted deferred sessions"
    );
    assert!(
        tracker
            .pending_parents
            .iter()
            .any(|id| deferred_ids.contains(id)),
        "an exact never-attempted deferred session beyond cap must be admitted without starvation"
    );

    // Once all other unresolved sessions settle, refill reports the backed-off session's
    // retry deadline while cooling and re-admits it when that deadline arrives.
    tracker.pending_parents.clear();
    for (id, marker) in &mut tracker.sessions {
        if id != &failing_id {
            marker.parent_known = true;
        }
    }
    assert_eq!(tracker.refill_pending_parents(2.0), Some(retry_at));
    assert!(tracker.pending_parents.is_empty());
    assert_eq!(tracker.refill_pending_parents(retry_at), None);
    assert_eq!(tracker.pending_parents.len(), 1);
    assert_eq!(tracker.pending_parents[0], failing_id);

    // Fresh arrival behind an already-queued backlog of ready retries must jump to the front
    // of `pending_parents` instead of waiting behind hundreds of retries.
    let mut backlog = Tracker::default();
    for i in 0..MAX_PENDING_PARENTS {
        let id = format!("ses_retry_{i}");
        backlog.observe_working(&id, None, 1.0, true);
        backlog.apply_parent_outcome(&id, ParentLookupOutcome::TransientFailure, 1.0);
    }
    backlog.pending_parents.clear();
    let _ = backlog.refill_pending_parents(10.0);
    assert_eq!(backlog.pending_parents.len(), MAX_PENDING_PARENTS);
    backlog.observe_working("ses_fresh_arrival", None, 11.0, true);
    assert_eq!(backlog.pending_parents.len(), MAX_PENDING_PARENTS);
    assert_eq!(
        backlog.pending_parents.front().map(String::as_str),
        Some("ses_fresh_arrival"),
        "fresh session must jump ahead of already-queued retries"
    );
}

#[test]
fn move_during_inflight_active_hydration_cancels_stale_read_and_refreshes() {
    let mut state = crate::init();
    crate::gallery::shell::fixture(&mut state);
    let project = Project {
        id: "ws1".into(),
        path: "/repo".into(),
        temporary: false,
    };
    let mut ui = workspace::Ui::new();
    ui.fixture_hydrate(Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: vec![Tab::Workspace(Workspace {
            backend_id: None,
            server_id: None,
            folder: "/repo".into(),
            project_name: None,
            temporary: false,
            occurrence: 0,
            workspace_id: Some("ws1".into()),
            active_session_id: Some("ses_other".into()),
            drafts: Default::default(),
            attachment_drafts: Default::default(),
            attachment_parts: Default::default(),
            view: Default::default(),
        })],
        active: Some(0),
    });
    ui.fixture_ready();
    ui.entries[0].project = Some(project);
    let generation = ui.entries[0].idle_markers.watch_generation;

    // A pre-move `/api/session/active` read is already in flight and completes empty.
    let started_before = codenomad_client::stream::pending_observation();
    let (stale_tx, stale_rx) = bounded(1);
    let (cancel, _c) = bounded(1);
    stale_tx
        .try_send(ActiveHydrationReply::Snapshot(
            codenomad_client::catalog::ActiveSessions {
                ids: HashSet::new(),
                complete: true,
                next_cursor: None,
                had_unresolved: false,
            },
        ))
        .unwrap();
    ui.entries[0].idle_markers.active_hydration = Some(ActiveHydration {
        workspace_id: "ws1".into(),
        backend: None,
        watch_id: ui.entries[0].idle_markers.watch_id,
        generation,
        started_at: started_before,
        reply: stale_rx,
        _cancel: cancel,
    });

    // A session moves into the workspace BEFORE the stale read is drained in `poll()`.
    ui.entries[0].idle_markers.observe_moved("ses_moved_in");
    assert!(
        ui.entries[0].idle_markers.active_hydration.is_none(),
        "observe_moved must cancel any pre-move in-flight hydration"
    );
    assert!(ui.entries[0].idle_markers.active_hydration_needed);

    state.workspace = Some(ui);
    let mut rt = rune::Runtime::new(
        state,
        |s, cx| crate::shell::tab_strip::strip(s, cx.touch_controls(), false),
        (800.0, 80.0),
        rune::Env::new(false, 1.0),
    );
    rt.poll = Some(workspace::poll);
    rt.frame(1.0);

    // Stale read cannot have cleared `active_hydration_needed`.
    {
        let ws = rt.state.workspace.as_mut().unwrap();
        assert!(
            ws.entries[0].idle_markers.active_hydration_needed,
            "pre-move reply must not clear active_hydration_needed after observe_moved"
        );
        // A fresh post-move hydration discovers the moved-in session and restores Working.
        let started_after = codenomad_client::stream::pending_observation();
        let (fresh_tx, fresh_rx) = bounded(1);
        let (cancel2, _c2) = bounded(1);
        fresh_tx
            .try_send(ActiveHydrationReply::Snapshot(
                codenomad_client::catalog::ActiveSessions {
                    ids: HashSet::from(["ses_moved_in".to_owned()]),
                    complete: true,
                    next_cursor: None,
                    had_unresolved: false,
                },
            ))
            .unwrap();
        ws.entries[0].idle_markers.active_hydration = Some(ActiveHydration {
            workspace_id: "ws1".into(),
            backend: None,
            watch_id: ws.entries[0].idle_markers.watch_id,
            generation,
            started_at: started_after,
            reply: fresh_rx,
            _cancel: cancel2,
        });
    }
    rt.frame(1.5);
    let ws = rt.state.workspace.as_ref().unwrap();
    assert!(!ws.entries[0].idle_markers.active_hydration_needed);
    assert_eq!(
        ws.entries[0]
            .idle_markers
            .row_status("ses_moved_in", 1.5, true),
        Some(SessionRowStatus::Working),
        "post-move hydration must discover and display the moved-in session"
    );
}

#[test]
fn continuation_retains_cursor_on_transient_failure_and_resets_on_cursor_rejected() {
    let mut state = crate::init();
    crate::gallery::shell::fixture(&mut state);
    let project = Project {
        id: "ws1".into(),
        path: "/repo".into(),
        temporary: false,
    };
    let mut ui = workspace::Ui::new();
    ui.fixture_hydrate(Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: vec![Tab::Workspace(Workspace {
            backend_id: None,
            server_id: None,
            folder: "/repo".into(),
            project_name: None,
            temporary: false,
            occurrence: 0,
            workspace_id: Some("ws1".into()),
            active_session_id: Some("ses_other".into()),
            drafts: Default::default(),
            attachment_drafts: Default::default(),
            attachment_parts: Default::default(),
            view: Default::default(),
        })],
        active: Some(0),
    });
    ui.fixture_ready();
    ui.entries[0].project = Some(project);
    let generation = ui.entries[0].idle_markers.watch_generation;
    ui.entries[0].idle_markers.active_continuation = Some(ActiveContinuation {
        started_at: 10,
        ids: HashSet::from(["ses_head".to_owned()]),
        had_unresolved: false,
        next_cursor: "cur_keep".into(),
        steps: 1,
        retries: 0,
    });

    let (tx1, rx1) = bounded(1);
    let (cancel1, _c1) = bounded(1);
    tx1.try_send(ActiveHydrationReply::TransientFailure)
        .unwrap();
    ui.entries[0].idle_markers.active_hydration = Some(ActiveHydration {
        workspace_id: "ws1".into(),
        backend: None,
        watch_id: ui.entries[0].idle_markers.watch_id,
        generation,
        started_at: 10,
        reply: rx1,
        _cancel: cancel1,
    });

    state.workspace = Some(ui);
    let mut rt = rune::Runtime::new(
        state,
        |s, cx| crate::shell::tab_strip::strip(s, cx.touch_controls(), false),
        (800.0, 80.0),
        rune::Env::new(false, 1.0),
    );
    rt.poll = Some(workspace::poll);
    rt.frame(1.0);

    {
        let ws = rt.state.workspace.as_mut().unwrap();
        let cont = ws.entries[0]
            .idle_markers
            .active_continuation
            .as_ref()
            .expect("transient failure must retain active continuation cursor");
        assert_eq!(cont.next_cursor, "cur_keep");
        assert_eq!(cont.retries, 1);

        // Explicit cursor rejection (HTTP 400) must clear the cursor and restart from page 1.
        let (tx2, rx2) = bounded(1);
        let (cancel2, _c2) = bounded(1);
        tx2.try_send(ActiveHydrationReply::CursorRejected).unwrap();
        ws.entries[0].idle_markers.active_hydration = Some(ActiveHydration {
            workspace_id: "ws1".into(),
            backend: None,
            watch_id: ws.entries[0].idle_markers.watch_id,
            generation,
            started_at: 10,
            reply: rx2,
            _cancel: cancel2,
        });
    }
    rt.frame(2.0);

    let ws = rt.state.workspace.as_ref().unwrap();
    assert!(
        ws.entries[0].idle_markers.active_continuation.is_none(),
        "CursorRejected must drop the invalid cursor so hydration restarts from page 1"
    );
    assert!(ws.entries[0].idle_markers.active_hydration_needed);
}
