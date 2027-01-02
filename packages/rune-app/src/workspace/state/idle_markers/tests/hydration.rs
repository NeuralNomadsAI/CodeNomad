use super::super::super::Tab;
use super::super::{
    ActiveHydration, MAX_PENDING_PARENTS, MAX_TRACKED_SESSIONS, ParentLookupOutcome,
    SessionRowStatus, Tracker,
};
use crate::{
    backend::Backend,
    catalog::Project,
    workspace::{self, Snapshot, Workspace},
};
use codenomad_client::bounded;
use serde_json::json;
use std::collections::HashSet;

#[test]
fn active_hydration_tracks_298_subsessions_and_restores_working_after_reconnect_with_fencing() {
    let mut tracker = Tracker::default();
    // Simulate a parent session with 298 subsessions: 258 idle + 40 running.
    for i in 0..258 {
        let id = format!("ses_m12_idle_{i}");
        tracker.observe_working(&id, Some(Some("ses_m12")), 1.0, true);
        tracker.observe_idle(&id, Some(Some("ses_m12")), 2.0);
    }
    for i in 0..40 {
        let id = format!("ses_m12_run_{i}");
        tracker.observe_working(&id, Some(Some("ses_m12")), 3.0, true);
    }
    tracker.observe_working("ses_m12", Some(None), 3.0, true);
    tracker.observe_working("ses_android", Some(None), 3.0, true);
    assert_eq!(tracker.sessions.len(), 300);

    // SSE reconnect clears stale working markers and schedules `/api/session/active` hydration.
    tracker.reset_working_on_reconnect();
    assert!(!tracker.any_working());
    assert!(tracker.active_hydration_needed);
    // All 258 idle markers survived without eviction.
    assert_eq!(
        tracker.row_status("ses_m12_idle_0", 4.0, true),
        Some(SessionRowStatus::Idle)
    );

    let started_at = codenomad_client::stream::pending_observation();
    // While `/api/session/active` is in flight, fresher SSE transitions arrive:
    // - `ses_m12_run_0` finishes (goes idle)
    // - `ses_new_sse` starts working
    // - `ses_untracked_idle` (not in `sessions`) finishes with an Idle event
    // - `ses_deleted_live` is deleted (`remove`)
    tracker.observe_working("ses_m12_run_0", Some(Some("ses_m12")), 5.0, true);
    tracker.observe_idle("ses_m12_run_0", Some(Some("ses_m12")), 5.5);
    tracker.observe_working("ses_new_sse", Some(Some("ses_m12")), 5.6, true);
    tracker.observe_idle("ses_untracked_idle", Some(None), 5.7);
    tracker.remove("ses_deleted_live");

    // Snapshot captured at `started_at` still listed `ses_m12_run_0`, `ses_untracked_idle`,
    // and `ses_deleted_live`, and did not yet list `ses_new_sse`.
    let mut active = HashSet::new();
    active.insert("ses_m12".to_owned());
    active.insert("ses_android".to_owned());
    active.insert("ses_untracked_idle".to_owned());
    active.insert("ses_deleted_live".to_owned());
    for i in 0..40 {
        active.insert(format!("ses_m12_run_{i}"));
    }
    let snapshot = codenomad_client::catalog::ActiveSessions {
        ids: active,
        complete: true,
        next_cursor: None,
        had_unresolved: false,
    };
    let changed = tracker.apply_active_snapshot(&snapshot, started_at, 6.0, true, |id| {
        if id == "ses_m12" || id == "ses_android" {
            Some(None)
        } else {
            Some(Some("ses_m12".to_owned()))
        }
    });
    assert!(changed);
    // Hydrated running sessions immediately reflect live OpenCode state.
    assert_eq!(
        tracker.row_status("ses_m12", 6.0, true),
        Some(SessionRowStatus::Working)
    );
    assert_eq!(
        tracker.row_status("ses_android", 6.0, true),
        Some(SessionRowStatus::Working)
    );
    assert_eq!(
        tracker.row_status("ses_m12_run_39", 6.0, true),
        Some(SessionRowStatus::Working)
    );
    // Stale HTTP snapshot must NOT clobber newer SSE transitions or resurrect idle/deleted sessions.
    assert_eq!(
        tracker.row_status("ses_m12_run_0", 6.0, true),
        Some(SessionRowStatus::Idle)
    );
    assert_eq!(
        tracker.row_status("ses_new_sse", 6.0, true),
        Some(SessionRowStatus::Working)
    );
    assert_eq!(
        tracker.row_status("ses_untracked_idle", 6.0, true),
        None,
        "stale snapshot must not resurrect an untracked session that transitioned to Idle"
    );
    assert_eq!(
        tracker.row_status("ses_deleted_live", 6.0, true),
        None,
        "stale snapshot must not resurrect a session that was Deleted while read was in flight"
    );
    // Count of currently working sessions: ses_m12 + ses_android + 39 hydrated + ses_new_sse = 42.
    assert_eq!(tracker.mission_working_sessions().count(), 42);

    // Partial (incomplete) snapshot must NOT clear omitted working or retrying sessions.
    tracker.observe_retrying(
        "ses_retrying_keep",
        30.0,
        2,
        Default::default(),
        Some(None),
        6.5,
        true,
    );
    let partial_started = codenomad_client::stream::pending_observation();
    let partial = codenomad_client::catalog::ActiveSessions {
        ids: HashSet::from(["ses_android".to_owned()]),
        complete: false,
        next_cursor: None,
        had_unresolved: true,
    };
    tracker.apply_active_snapshot(&partial, partial_started, 7.0, true, |_| Some(None));
    assert_eq!(
        tracker.row_status("ses_m12", 7.0, true),
        Some(SessionRowStatus::Working),
        "partial active snapshot must not mark omitted sessions idle"
    );
    assert!(matches!(
        tracker.row_status("ses_retrying_keep", 7.0, true),
        Some(SessionRowStatus::Retrying { .. })
    ));
}

#[test]
fn reconnect_preserves_compacting_and_full_capacity_replacement_retires_before_insert_and_refills_parents()
 {
    let mut tracker = Tracker::default();
    tracker.observe_compacting("ses_compact", Some(None), 1.0, true);
    tracker.observe_working("ses_worker", Some(None), 1.0, true);

    // SSE reconnect schedules hydration without prematurely clearing Working or Compacting.
    tracker.schedule_reconnect_hydration();
    assert!(tracker.active_hydration_needed);
    assert_eq!(
        tracker.row_status("ses_compact", 2.0, true),
        Some(SessionRowStatus::Compacting)
    );
    assert_eq!(
        tracker.row_status("ses_worker", 2.0, true),
        Some(SessionRowStatus::Working)
    );

    // An incomplete snapshot listing only `ses_compact` preserves both `Compacting` and `ses_worker`.
    let t1 = codenomad_client::stream::pending_observation();
    let partial = codenomad_client::catalog::ActiveSessions {
        ids: HashSet::from(["ses_compact".to_owned()]),
        complete: false,
        next_cursor: None,
        had_unresolved: true,
    };
    tracker.apply_active_snapshot(&partial, t1, 3.0, true, |_| Some(None));
    assert_eq!(
        tracker.row_status("ses_compact", 3.0, true),
        Some(SessionRowStatus::Compacting),
        "confirming active status must preserve Compacting"
    );
    assert_eq!(
        tracker.row_status("ses_worker", 3.0, true),
        Some(SessionRowStatus::Working),
        "incomplete snapshot must not drop preserved Working marker"
    );

    // A complete snapshot confirms `ses_compact` stays Compacting and retires `ses_worker`.
    let t2 = codenomad_client::stream::pending_observation();
    let complete = codenomad_client::catalog::ActiveSessions {
        ids: HashSet::from(["ses_compact".to_owned()]),
        complete: true,
        next_cursor: None,
        had_unresolved: false,
    };
    tracker.apply_active_snapshot(&complete, t2, 4.0, true, |_| Some(None));
    assert_eq!(
        tracker.row_status("ses_compact", 4.0, true),
        Some(SessionRowStatus::Compacting)
    );
    assert_eq!(tracker.row_status("ses_worker", 4.0, true), None);

    // Full-capacity replacement: fill to MAX_TRACKED_SESSIONS live markers, then replace with new IDs.
    let mut cap_tracker = Tracker::default();
    for i in 0..MAX_TRACKED_SESSIONS {
        cap_tracker.observe_working(&format!("ses_old_{i}"), None, 1.0, true);
    }
    assert_eq!(cap_tracker.sessions.len(), MAX_TRACKED_SESSIONS);
    assert_eq!(cap_tracker.pending_parents.len(), MAX_PENDING_PARENTS);
    // Draining pending_parents and refilling must surface unresolved markers dropped at cap.
    cap_tracker.pending_parents.clear();
    cap_tracker.refill_pending_parents(2.0);
    assert_eq!(cap_tracker.pending_parents.len(), MAX_PENDING_PARENTS);

    let t_replace = codenomad_client::stream::pending_observation();
    let replacement = codenomad_client::catalog::ActiveSessions {
        ids: (0..10).map(|i| format!("ses_new_{i}")).collect(),
        complete: true,
        next_cursor: None,
        had_unresolved: false,
    };
    assert!(cap_tracker.apply_active_snapshot(&replacement, t_replace, 5.0, true, |_| Some(None)));
    assert_eq!(cap_tracker.sessions.len(), 10);
    for i in 0..10 {
        assert_eq!(
            cap_tracker.row_status(&format!("ses_new_{i}"), 5.0, true),
            Some(SessionRowStatus::Working),
            "complete replacement snapshot must retire stale markers before inserting new IDs"
        );
    }

    // Transient parent lookup failure must preserve confirmed Working activity and schedule retry,
    // whereas ConfirmedAbsent removes the marker.
    let mut parent_tracker = Tracker::default();
    parent_tracker.observe_working("ses_transient", None, 1.0, true);
    let retry_at = parent_tracker.apply_parent_outcome(
        "ses_transient",
        ParentLookupOutcome::TransientFailure,
        2.0,
    );
    assert!(retry_at.is_some());
    assert_eq!(
        parent_tracker.row_status("ses_transient", 2.0, true),
        Some(SessionRowStatus::Working),
        "transient parent lookup failure must not discard confirmed Working marker"
    );
    parent_tracker.apply_parent_outcome("ses_transient", ParentLookupOutcome::ConfirmedAbsent, 3.0);
    assert_eq!(parent_tracker.row_status("ses_transient", 3.0, true), None);

    // Evicting a recent_activity stamp newer than an in-flight hydration must invalidate hydration.
    let mut evict_tracker = Tracker::default();
    let (_tx, rx) = bounded(1);
    let (cancel, _cancelled) = bounded(1);
    evict_tracker.active_hydration = Some(ActiveHydration {
        workspace_id: "ws1".into(),
        backend: None,
        watch_id: 0,
        generation: 1,
        started_at: 1,
        reply: rx,
        _cancel: cancel,
    });
    for i in 0..=(MAX_TRACKED_SESSIONS * 2) {
        evict_tracker.record_recent_activity(&format!("ses_ev_{i}"), 10 + i as u64);
    }
    assert!(
        evict_tracker.active_hydration.is_none() && evict_tracker.active_hydration_needed,
        "evicting a recent_activity stamp newer than in-flight hydration must invalidate it"
    );
}

#[test]
fn poll_hydrates_active_sessions_on_initial_load_and_after_stream_reconnect() {
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    };
    use std::time::{Duration, Instant};
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_srv = stop.clone();
    let phase2 = Arc::new(AtomicBool::new(false));
    let phase2_srv = phase2.clone();
    let active_calls = Arc::new(AtomicUsize::new(0));
    let calls_srv = active_calls.clone();
    let (sse_connected_tx, sse_connected_rx) = mpsc::channel::<()>();
    let (sse_release_tx, sse_release_rx) = mpsc::channel::<()>();
    let sse_release_rx = Arc::new(std::sync::Mutex::new(sse_release_rx));
    let server = std::thread::spawn(move || {
        for incoming in listener.incoming() {
            if stop_srv.load(Ordering::SeqCst) {
                break;
            }
            let Ok(mut stream) = incoming else {
                break;
            };
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap_or(0);
            if n == 0 {
                continue;
            }
            let head = String::from_utf8_lossy(&buf[..n]);
            let first = head.lines().next().unwrap_or("");
            if first.starts_with("GET /api/events ") || first.starts_with("GET /api/events?") {
                let release_rx = sse_release_rx.clone();
                let connected_tx = sse_connected_tx.clone();
                let stop_sse = stop_srv.clone();
                std::thread::spawn(move || {
                    let headers = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: keep-alive\r\n\r\n";
                    let _ = stream.write_all(headers.as_bytes());
                    let _ = stream.write_all(
                        b"data: {\"type\":\"instance.eventStatus\",\"instanceId\":\"ws1\",\"status\":\"connected\",\"generation\":1}\n\n",
                    );
                    let _ = stream.flush();
                    let _ = connected_tx.send(());
                    if release_rx
                        .lock()
                        .unwrap()
                        .recv_timeout(Duration::from_secs(30))
                        .is_ok()
                    {
                        // Emit disconnect -> reconnect with the same generation to exercise the
                        // reconnect ResetWorkspace transition through CatalogueWatch.
                        let _ = stream.write_all(
                            b"data: {\"type\":\"instance.eventStatus\",\"instanceId\":\"ws1\",\"status\":\"disconnected\",\"generation\":1}\n\n",
                        );
                        let _ = stream.write_all(
                            b"data: {\"type\":\"instance.eventStatus\",\"instanceId\":\"ws1\",\"status\":\"connected\",\"generation\":1}\n\n",
                        );
                        let _ = stream.flush();
                    }
                    while !stop_sse.load(Ordering::SeqCst) {
                        std::thread::sleep(Duration::from_millis(20));
                    }
                });
                continue;
            }
            let active_req = first.starts_with("GET /workspaces/ws1/instance/api/session/active");
            let (status, body) = if active_req {
                calls_srv.fetch_add(1, Ordering::SeqCst);
                if !phase2_srv.load(Ordering::SeqCst) {
                    (
                        "200 OK",
                        json!({"paginated": true, "data": {"ses_android": {}, "ses_m12": {}}})
                            .to_string(),
                    )
                } else {
                    (
                        "200 OK",
                        json!({"paginated": true, "data": {"ses_android": {}}}).to_string(),
                    )
                }
            } else {
                ("404 Not Found", r#"{"error":"unexpected"}"#.to_string())
            };
            let resp = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });

    let mut state = crate::init();
    crate::gallery::shell::fixture(&mut state);
    let backend = Backend::unauthenticated(&format!("http://{addr}")).unwrap();
    let project = Project {
        id: "ws1".into(),
        path: "/repo".into(),
        temporary: false,
    };
    let (watch, watch_task) =
        codenomad_client::stream::CatalogueWatch::new(backend.clone(), state.wake.clone());
    crate::platform::spawn(watch_task);
    if let Some(l) = state.screen.launcher_mut() {
        l.connection = Some(backend.clone());
        l.project = Some(project.clone());
        l.catalogue_watch = Some(watch);
        l.listed_sessions.insert("ses_android".into());
        l.listed_sessions.insert("ses_m12".into());
    }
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
    ui.entries[0].binding = Some(backend);
    state.workspace = Some(ui);

    let mut rt = rune::Runtime::new(
        state,
        |s, cx| crate::shell::tab_strip::strip(s, cx.touch_controls(), false),
        (800.0, 80.0),
        rune::Env::new(false, 1.0),
    );
    rt.poll = Some(workspace::poll);

    // Phase 1: wait for initial SSE connection and initial `/api/session/active` hydration.
    sse_connected_rx
        .recv_timeout(Duration::from_secs(30))
        .expect("CatalogueWatch must open /api/events stream");
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut clock = 1.0;
    while Instant::now() < deadline {
        rt.frame(clock);
        clock += 0.01;
        let settled = rt.state.workspace.as_ref().is_some_and(|ws| {
            ws.entries[0].idle_markers.watch_generation > 0
                && !ws.entries[0].idle_markers.active_hydration_needed
                && ws.entries[0].idle_markers.active_hydration.is_none()
        });
        if settled
            && crate::workspace::session_badge_state(&rt.state, "ses_android")
                == Some(SessionRowStatus::Working)
            && crate::workspace::session_badge_state(&rt.state, "ses_m12")
                == Some(SessionRowStatus::Working)
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        crate::workspace::session_badge_state(&rt.state, "ses_android"),
        Some(SessionRowStatus::Working)
    );
    assert_eq!(
        crate::workspace::session_badge_state(&rt.state, "ses_m12"),
        Some(SessionRowStatus::Working)
    );
    let calls_before_reconnect = active_calls.load(Ordering::SeqCst);
    assert!(calls_before_reconnect >= 1);

    // Phase 2: drive `instance.eventStatus` disconnect -> reconnect through `CatalogueWatch`.
    phase2.store(true, Ordering::SeqCst);
    sse_release_tx.send(()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        rt.frame(clock);
        clock += 0.01;
        if active_calls.load(Ordering::SeqCst) > calls_before_reconnect
            && crate::workspace::session_badge_state(&rt.state, "ses_android")
                == Some(SessionRowStatus::Working)
            && crate::workspace::session_badge_state(&rt.state, "ses_m12").is_none()
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        active_calls.load(Ordering::SeqCst) > calls_before_reconnect,
        "reconnect must trigger a fresh /api/session/active read"
    );
    assert_eq!(
        crate::workspace::session_badge_state(&rt.state, "ses_android"),
        Some(SessionRowStatus::Working)
    );
    assert_eq!(
        crate::workspace::session_badge_state(&rt.state, "ses_m12"),
        None,
        "session no longer active after reconnect must not remain Working"
    );

    stop.store(true, Ordering::SeqCst);
    let _ = TcpStream::connect(addr);
    let _ = server.join();
}

#[test]
fn reconnect_expired_retry_after_confirmed_absence_does_not_become_permanent_working() {
    let mut tracker = Tracker::default();
    tracker.observe_retrying(
        "ses_retry_done",
        15.0,
        2,
        Default::default(),
        Some(None),
        10.0,
        true,
    );
    assert!(matches!(
        tracker.row_status("ses_retry_done", 10.0, true),
        Some(SessionRowStatus::Retrying { .. })
    ));

    // Reconnect marks the retry as recovering while preserving working/retry until hydration.
    tracker.schedule_reconnect_hydration();
    assert!(matches!(
        tracker.row_status("ses_retry_done", 11.0, true),
        Some(SessionRowStatus::Retrying { .. })
    ));

    // Complete hydration finishes before the retry expires and proves `ses_retry_done` is
    // no longer active. Retry display stays until expiry, then clears instead of becoming Working.
    let started = codenomad_client::stream::pending_observation();
    let complete_empty = codenomad_client::catalog::ActiveSessions {
        ids: HashSet::new(),
        complete: true,
        next_cursor: None,
        had_unresolved: false,
    };
    tracker.apply_active_snapshot(&complete_empty, started, 12.0, true, |_| Some(None));
    assert!(
        matches!(
            tracker.row_status("ses_retry_done", 12.0, true),
            Some(SessionRowStatus::Retrying { .. })
        ),
        "retry display must remain intact until its timer expires"
    );
    let (changed, _) = tracker.poll_retry_deadlines(16.0);
    assert!(changed);
    assert_eq!(
        tracker.row_status("ses_retry_done", 16.0, true),
        None,
        "expired retry after confirmed absence must clear cleanly instead of becoming a permanent Working badge"
    );
}

#[test]
fn active_hydration_retains_continuation_cursor_across_calls_until_tail_completes() {
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::{
            Arc,
            atomic::{AtomicBool, AtomicUsize, Ordering},
        },
        time::{Duration, Instant},
    };

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_srv = stop.clone();
    let page2_attempts = Arc::new(AtomicUsize::new(0));
    let page2_srv = page2_attempts.clone();
    let page1_calls = Arc::new(AtomicUsize::new(0));
    let page1_srv = page1_calls.clone();

    let server = std::thread::spawn(move || {
        for incoming in listener.incoming() {
            if stop_srv.load(Ordering::SeqCst) {
                break;
            }
            let Ok(mut stream) = incoming else {
                break;
            };
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap_or(0);
            if n == 0 {
                continue;
            }
            let req = String::from_utf8_lossy(&buf[..n]);
            let first = req.lines().next().unwrap_or("");
            let (status, body) = if first
                .starts_with("GET /workspaces/ws1/instance/api/session/active?paginated=1 ")
            {
                page1_srv.fetch_add(1, Ordering::SeqCst);
                (
                    "200 OK",
                    json!({"paginated": true, "data": {"ses_head": {}}, "nextCursor": "cur_tail"})
                        .to_string(),
                )
            } else if first.starts_with(
                "GET /workspaces/ws1/instance/api/session/active?paginated=1&after=cur_tail ",
            ) {
                let n = page2_srv.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    // First attempt on page 2 fails transiently so client returns page 1 + cursor.
                    (
                        "503 Service Unavailable",
                        json!({"error": "slow"}).to_string(),
                    )
                } else {
                    (
                        "200 OK",
                        json!({"paginated": true, "data": {"ses_tail": {}}}).to_string(),
                    )
                }
            } else {
                ("404 Not Found", json!({"error": "unexpected"}).to_string())
            };
            let resp = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });

    let mut state = crate::init();
    crate::gallery::shell::fixture(&mut state);
    let backend = Backend::unauthenticated(&format!("http://{addr}")).unwrap();
    let project = Project {
        id: "ws1".into(),
        path: "/repo".into(),
        temporary: false,
    };
    if let Some(l) = state.screen.launcher_mut() {
        l.connection = Some(backend.clone());
        l.project = Some(project.clone());
        l.listed_sessions.insert("ses_head".into());
        l.listed_sessions.insert("ses_tail".into());
    }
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
    ui.entries[0].binding = Some(backend);
    ui.entries[0]
        .idle_markers
        .observe_working("ses_stale", Some(None), 0.5, true);
    state.workspace = Some(ui);
    let mut rt = rune::Runtime::new(
        state,
        |s, cx| crate::shell::tab_strip::strip(s, cx.touch_controls(), false),
        (800.0, 80.0),
        rune::Env::new(false, 1.0),
    );
    rt.poll = Some(workspace::poll);
    let mut clock = 1.0;
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        rt.frame(clock);
        clock += 0.01;
        let settled = rt.state.workspace.as_ref().is_some_and(|ws| {
            !ws.entries[0].idle_markers.active_hydration_needed
                && ws.entries[0].idle_markers.active_hydration.is_none()
                && ws.entries[0].idle_markers.active_continuation.is_none()
        });
        if settled {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        page1_calls.load(Ordering::SeqCst),
        1,
        "client must continue from retained cursor instead of restarting page 1"
    );
    assert_eq!(page2_attempts.load(Ordering::SeqCst), 2);
    assert_eq!(
        crate::workspace::session_badge_state(&rt.state, "ses_head"),
        Some(SessionRowStatus::Working)
    );
    assert_eq!(
        crate::workspace::session_badge_state(&rt.state, "ses_tail"),
        Some(SessionRowStatus::Working)
    );
    assert_eq!(
        crate::workspace::session_badge_state(&rt.state, "ses_stale"),
        None,
        "completed multi-call continuation must retire stale marker while keeping page 1 + page 2"
    );

    stop.store(true, Ordering::SeqCst);
    let _ = std::net::TcpStream::connect(addr);
    let _ = server.join();
}

#[test]
fn live_session_rows_follow_only_the_authenticated_matching_connection() {
    use codenomad_client::stream::{SessionActivityHint, SessionActivityKind};
    use std::collections::VecDeque;

    let mut state = crate::init();
    crate::gallery::shell::fixture(&mut state);
    let conn_a = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    let conn_b = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    let project = crate::catalog::Project {
        id: "ws1".into(),
        path: "/repo".into(),
        temporary: false,
    };
    // Activity hints only ever come from a catalogue watch.
    let (watch, _task) =
        codenomad_client::stream::CatalogueWatch::new(conn_a.clone(), state.wake.clone());
    if let Some(l) = state.screen.launcher_mut() {
        l.connection = Some(conn_a.clone());
        l.catalogue_watch = Some(watch);
        l.project = Some(project.clone());
    }
    let mut ui = crate::workspace::Ui::new();
    ui.entries[0].project = Some(project.clone());
    ui.entries[0].binding = Some(conn_a.clone());

    let mk_hint = |ws: &str, sid: &str, kind: SessionActivityKind| SessionActivityHint {
        workspace: ws.into(),
        session: sid.into(),
        kind,
        observed: 1,
        directory: Some("/repo".into()),
        updated: None,
    };

    let root = |ws, sid| {
        mk_hint(
            ws,
            sid,
            SessionActivityKind::RootCreated {
                title: "Mission".into(),
                updated: 99,
                created: 99,
            },
        )
    };
    // Both the click's reply and its event can insert the same session.
    let hints = VecDeque::from([
        root("ws1", "ses_mission"),
        mk_hint(
            "ws1",
            "ses_mission",
            SessionActivityKind::Renamed("Reviewed".into()),
        ),
        root("ws1", "ses_mission"),
        root("ws_other", "ses_wrong_project"),
        mk_hint(
            "ws1",
            "ses_child",
            SessionActivityKind::ChildCreated {
                parent_id: "ses_root".into(),
                title: "Explore".into(),
                updated: 100,
                created: 100,
            },
        ),
        mk_hint(
            "ws1",
            "ses_child",
            SessionActivityKind::Renamed("Explore updated".into()),
        ),
        // Different workspace must be ignored for ws1.
        mk_hint(
            "ws_other",
            "ses_cross",
            SessionActivityKind::ChildCreated {
                parent_id: "ses_root".into(),
                title: "Cross".into(),
                updated: 200,
                created: 200,
            },
        ),
    ]);
    assert!(super::super::hints::apply_hints(
        &mut ui, &mut state, 0, 1, hints, 1.0, true
    ));
    let children = conn_a.session_children(&project, "ses_root");
    assert_eq!(children.len(), 1);
    assert_eq!(children[0].id, "ses_child");
    assert_eq!(children[0].title, "Explore updated");
    let launcher = state.screen.launcher_mut().unwrap();
    launcher.insert_created(crate::catalog::Session {
        id: "ses_mission".into(),
        title: "Mission".into(),
    });
    assert_eq!(
        conn_a
            .cached_session_directory(&project, "ses_mission")
            .as_deref(),
        Some("/repo")
    );
    assert_eq!(conn_a.cached_session_updated(&project, "ses_mission"), 99);

    // 2. authentication_required fences new child hints.
    state.screen.launcher_mut().unwrap().authentication_required = true;
    let blocked_hints = VecDeque::from([
        root("ws1", "ses_auth"),
        mk_hint(
            "ws1",
            "ses_blocked_auth",
            SessionActivityKind::ChildCreated {
                parent_id: "ses_root".into(),
                title: "Blocked".into(),
                updated: 300,
                created: 300,
            },
        ),
    ]);
    super::super::hints::apply_hints(&mut ui, &mut state, 0, 1, blocked_hints, 2.0, true);
    assert_eq!(conn_a.session_children(&project, "ses_root").len(), 1);

    // 3. Mismatched connection binding fences new child hints.
    state.screen.launcher_mut().unwrap().authentication_required = false;
    state.screen.launcher_mut().unwrap().connection = Some(conn_b.clone());
    let stale_conn_hints = VecDeque::from([
        root("ws1", "ses_stale"),
        mk_hint(
            "ws1",
            "ses_stale_conn",
            SessionActivityKind::ChildCreated {
                parent_id: "ses_root".into(),
                title: "Stale".into(),
                updated: 400,
                created: 400,
            },
        ),
    ]);
    super::super::hints::apply_hints(&mut ui, &mut state, 0, 1, stale_conn_hints, 3.0, true);
    assert!(conn_b.session_children(&project, "ses_root").is_empty());
    assert_eq!(conn_a.session_children(&project, "ses_root").len(), 1);
    let launcher = state.screen.launcher().unwrap();
    let rows: Vec<_> = launcher
        .sessions
        .iter()
        .filter(|s| s.id.starts_with("ses_"))
        .map(|s| (s.id.as_str(), s.title.as_str()))
        .collect();
    assert_eq!(rows, [("ses_mission", "Reviewed")]);
}

#[test]
fn live_rename_updates_header_title_for_active_session_only() {
    use codenomad_client::stream::{SessionActivityHint, SessionActivityKind};
    use std::collections::VecDeque;

    let mut state = crate::init();
    crate::gallery::shell::fixture(&mut state);
    let conn = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    let project = crate::catalog::Project {
        id: "ws1".into(),
        path: "/repo".into(),
        temporary: false,
    };
    // Activity hints only ever come from a catalogue watch.
    let (watch, _task) =
        codenomad_client::stream::CatalogueWatch::new(conn.clone(), state.wake.clone());
    if let Some(l) = state.screen.launcher_mut() {
        l.connection = Some(conn.clone());
        l.catalogue_watch = Some(watch);
        l.project = Some(project.clone());
    }
    let mut ui = crate::workspace::Ui::new();
    ui.entries[0].project = Some(project.clone());
    ui.entries[0].binding = Some(conn.clone());
    ui.entries[0].saved = crate::workspace::Tab::Workspace(crate::workspace::Workspace {
        backend_id: None,
        server_id: None,
        folder: "/repo".into(),
        project_name: None,
        temporary: false,
        occurrence: 0,
        workspace_id: None,
        active_session_id: Some("ses_active".into()),
        drafts: Default::default(),
        attachment_drafts: Default::default(),
        attachment_parts: Default::default(),
        view: Default::default(),
    });
    // The header displays the active conversation under its pre-rename title.
    state.chat_title = "Explore".into();

    let mk_hint = |sid: &str, title: &str| SessionActivityHint {
        workspace: "ws1".into(),
        session: sid.into(),
        kind: SessionActivityKind::Renamed(title.into()),
        observed: 1,
        directory: Some("/repo".into()),
        updated: None,
    };

    // A rename of a background session must leave the header untouched.
    assert!(super::super::hints::apply_hints(
        &mut ui,
        &mut state,
        0,
        1,
        VecDeque::from([mk_hint("ses_background", "Background renamed")]),
        1.0,
        true,
    ));
    assert_eq!(state.chat_title, "Explore");

    // Renaming the active session refreshes the header title in place.
    assert!(super::super::hints::apply_hints(
        &mut ui,
        &mut state,
        0,
        1,
        VecDeque::from([mk_hint("ses_active", "Explore updated")]),
        2.0,
        true,
    ));
    assert_eq!(state.chat_title, "Explore updated");
}
