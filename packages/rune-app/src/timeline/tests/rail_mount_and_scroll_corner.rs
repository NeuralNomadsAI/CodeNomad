use super::*;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn backend_for(base: &str, session: &str) -> Backend {
    Backend {
        client: codenomad_client::http::Http::new().unwrap(),
        base: base.into(),
        workspace: "w".into(),
        session: session.into(),
        client_id: "c".into(),
        session_directory: Some("/project".into()),
        fresh_mode: false,
    }
}

fn spawn_outline_server(session_id: &str, entry_id: &str) -> (String, std::thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let session_id = session_id.to_owned();
    let entry_id = entry_id.to_owned();
    // Exact 3 requests for a single-page outline scan: initial session, outline page, post-page session.
    let handle = std::thread::spawn(move || {
        for _ in 0..3 {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let first = req.lines().next().unwrap_or("");
            let body = if first.contains("/session-history/outline") {
                json!({
                    "status": "outline",
                    "entries": [
                        {"id": entry_id, "seq": 1, "type": "user", "tools": 0, "reasoning": 0, "text": 1},
                        {"id": "row-0", "seq": 2, "type": "user", "tools": 0, "reasoning": 0, "text": 1}
                    ],
                    "total": 2,
                    "cursor": null,
                    "checkpoints": [
                        {"after": -1, "through": 2, "digest": "a".repeat(64), "changed": true}
                    ]
                })
                .to_string()
            } else {
                json!({
                    "data": {
                        "id": session_id,
                        "projectID": "proj-1",
                        "location": {"directory": "/project"},
                        "revert": null
                    }
                })
                .to_string()
            };
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });
    (format!("http://{addr}/"), handle)
}

#[test]
fn rail_mounts_after_connected_and_renew_scope_without_wedging_width() {
    let mut s = crate::init();
    s.messages = vec![user("m-1"), assistant("m-2"), user("m-3")];
    let mut rt = Runtime::new(s, view, (1280.0, 720.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);

    // Cold start (t.width starts at 0.0, never manually seeded).
    settle(&mut rt);
    assert!(
        rt.find("timeline").is_some(),
        "initial 3-message session must mount timeline rail without manual width seeding"
    );

    // Simulate a fast session switch: Display::bind resets timeline, followed immediately
    // by Event::Connected + s.renew_scope() while conversation-history keeps the exact same rect.
    let backend = backend_for("http://127.0.0.1:9/", "ses-3-msg");
    rt.update(|s, _| {
        s.transcript_display
            .bind(&backend.base, &backend.workspace, &backend.session);
        s.messages = vec![user("s2-1"), assistant("s2-2"), user("s2-3")];
        s.renew_scope();
    });
    // One frame mounts threshold_probe for scope_1 while t.width == 0.0.
    rt.frame(0.016);
    // Event::Connected + renew_scope() arrives before threshold_probe unmounts!
    rt.update(|s, _| {
        super::observe(s, &crate::transport::Event::Connected(backend.clone()));
        s.renew_scope();
    });
    settle(&mut rt);

    assert!(
        rt.state.transcript_display.timeline.width >= 420.0,
        "width must converge after bind + Event::Connected + renew_scope, got {}",
        rt.state.transcript_display.timeline.width
    );
    assert!(
        rt.find("timeline").is_some(),
        "timeline rail must mount after session switch even when conversation-history rect is unchanged"
    );
    assert!(
        rt.state.transcript_display.timeline.markers.len() >= 3,
        "resident messages must project immediately without waiting for ReaderSync"
    );
}

#[test]
#[cfg(any(target_os = "windows", target_os = "linux", target_os = "macos"))]
fn first_outline_scan_waits_for_the_store_but_resident_markers_do_not() {
    let dir = tempfile::tempdir().unwrap();
    let store = crate::platform::block_on(crate::platform::storage::Store::open(
        dir.path().join("profile"),
    ))
    .unwrap();
    let mut s = crate::init();
    crate::gallery::shell::fixture(&mut s);
    s.screen.launcher_mut().unwrap().project = Some(crate::catalog::Project {
        id: "w".into(),
        path: "/project".into(),
        temporary: false,
    });
    let mut ui = crate::workspace::Ui::new();
    ui.fixture_primary_store(store);
    s.workspace = Some(ui);
    s.messages = vec![user("row-0")];
    let (base, server) = spawn_outline_server("ses-first", "hist-1");
    let mut rt = Runtime::new(s, view, (1400., 900.), Env::new(false, 1.));
    rt.update(|s, tx| {
        let t = owner(s);
        t.width = 900.;
        t.online = true;
        t.refresh = true;
        t.backend = Some(backend_for(&base, "ses-first"));
        // Display polls the rail before the first workspace cache poll.
        poll(s, tx);
        assert!(owner(s).markers.iter().any(|m| m.message == "row-0"));
        assert!(
            owner(s).scan.is_none(),
            "must not dispatch a premature cold scan"
        );
    });
    let deadline = Instant::now() + Duration::from_secs(30);
    while owner(&mut rt.state).outline.is_none() {
        assert!(
            Instant::now() < deadline,
            "empty store must admit a live scan"
        );
        rt.update(|s, tx| {
            poll(s, tx);
            crate::workspace::outlines::poll(s, super::conversation_shown(s));
        });
        std::thread::yield_now();
    }
    server.join().unwrap();
}

#[test]
fn outline_scan_completes_while_background_and_preview_reads_are_saturated() {
    let (base, server) = spawn_outline_server("ses-big", "hist-1");
    let backend = backend_for(&base, "ses-big");

    let mut s = crate::init();
    s.messages = vec![user("row-0")];
    // Saturate ALL background permits AND the preview permit (11k-session catalogue sweep + active diff preview).
    let (_cancel_tx, cancel_rx) = codenomad_client::bounded::<()>(1);
    let (release_tx, release_rx) = codenomad_client::bounded::<()>(1);
    let held_permits = Arc::new(Mutex::new(0usize));
    let reads = s.reads.clone();
    let held_clone = Arc::clone(&held_permits);
    crate::platform::spawn(async move {
        let _p1 = reads.background(&cancel_rx).await.unwrap();
        let _p2 = reads.background(&cancel_rx).await.unwrap();
        let _p3 = reads.preview(&cancel_rx).await.unwrap();
        *held_clone.lock().unwrap() = 3;
        let _ = release_rx.recv().await;
    });
    let wait_start = Instant::now();
    while *held_permits.lock().unwrap() < 3 {
        assert!(wait_start.elapsed() < Duration::from_secs(2));
        std::thread::sleep(Duration::from_millis(5));
    }

    let mut rt = Runtime::new(s, view, (1280.0, 720.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    rt.frame(0.016);
    rt.update(|s, _| {
        super::observe(s, &crate::transport::Event::Connected(backend.clone()));
        super::observe(
            s,
            &crate::transport::Event::Sync(crate::history::Page {
                rows: vec![user("row-0")],
                older: None,
                newer: None,
                running: false,
                user_file_references: false,
            }),
        );
    });

    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        rt.frame(0.016);
        if rt
            .state
            .transcript_display
            .timeline
            .markers
            .iter()
            .any(|m| m.message == "hist-1")
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let _ = release_tx.try_send(());
    server
        .join()
        .expect("mock outline server must finish cleanly");

    assert!(
        rt.state
            .transcript_display
            .timeline
            .markers
            .iter()
            .any(|m| m.message == "hist-1"),
        "active outline scan must complete even when both background and preview read permits are held"
    );
}

#[test]
fn audit_chat_unchanged_outline_still_offers_retry_for_disjoint_history() {
    let outline = || Outline {
        entries: vec![
            serde_json::from_value(json!({
                "id":"newer","seq":2,"type":"user","tools":0,"reasoning":0,"text":1
            }))
            .unwrap(),
        ],
        total: 1,
        cacheable: true,
        saved: None,
    };
    let mut s = crate::init();
    s.messages = vec![user("older")];
    s.history_detached = true;
    let t = owner(&mut s);
    t.width = 900.;
    t.outline = Some(Arc::new(outline()));
    t.index_changed = true;
    let mut rt = Runtime::new(s, view, (900., 600.), Env::new(false, 1.));
    rt.update(|s, tx| {
        poll(s, tx);
    });
    settle(&mut rt);
    let [x, y, w, h] = super::banners::snapshot(&rt).outline_retry_button.unwrap();
    rt.pointer_down(x + w / 2., y + h / 2.);
    rt.pointer_up(x + w / 2., y + h / 2.);
    rt.frame(0.016);
    rt.update(|s, tx| {
        let t = owner(s);
        assert!(std::mem::take(&mut t.refresh));
        let (cancel, _cancelled) = bounded(1);
        let (out, inbox) = bounded(1);
        let fence = backend_for("http://127.0.0.1:9/", "s").history_fence();
        t.scan = Some((cancel, inbox, fence));
        out.try_send(ScanUpdate::Complete(Ok(outline())))
            .ok()
            .unwrap();
        poll(s, tx);
        assert!(owner(s).scan.is_none());
        assert_eq!(notice_key(s), Some("timeline-outline-retry"));
    });
}

#[test]
fn non_unplaced_projection_error_falls_back_to_resident_markers_and_shows_retry() {
    let mut s = crate::init();
    s.messages = vec![user("row-0")];
    owner(&mut s).width = 900.0;
    owner(&mut s).online = true;
    owner(&mut s).refresh = false;
    // Invalid layout byte ('Z') triggers a non-UnplacedWindow projection error.
    owner(&mut s).outline = Some(Arc::new(Outline {
        entries: vec![
            serde_json::from_value(json!({
                "id": "bad-entry",
                "seq": 1,
                "type": "assistant",
                "tools": 0,
                "reasoning": 0,
                "text": 1,
                "layout": "Z"
            }))
            .unwrap(),
            serde_json::from_value(json!({
                "id": "row-0",
                "seq": 2,
                "type": "user",
                "tools": 0,
                "reasoning": 0,
                "text": 1
            }))
            .unwrap(),
        ],
        total: 2,
        cacheable: false,
        saved: None,
    }));
    owner(&mut s).changed = true;
    owner(&mut s).index_changed = true;

    let mut rt = Runtime::new(s, view, (900.0, 600.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    settle(&mut rt);

    assert!(
        rt.state.transcript_display.timeline.projection_error,
        "non-UnplacedWindow projection failure must surface projection_error"
    );
    assert!(
        rt.find("timeline-outline-retry").is_some(),
        "retry notice must render when outline projection fails"
    );
    assert!(
        rt.find("timeline").is_some()
            && rt
                .state
                .transcript_display
                .timeline
                .markers
                .iter()
                .any(|m| m.message == "row-0"),
        "resident markers must still render as fallback when outline projection fails"
    );

    // When projection recovers to Ok (e.g. valid outline replaces bad one), retry notice clears.
    rt.update(|s, _| {
        owner(s).outline = None;
        owner(s).changed = true;
        owner(s).index_changed = true;
    });
    settle(&mut rt);
    assert!(
        !rt.state.transcript_display.timeline.projection_error
            && rt.find("timeline-outline-retry").is_none(),
        "projection_error and retry notice must clear once projection succeeds again"
    );
}

#[test]
fn scroll_controls_in_timeline_corner_toggles_floating_vs_corner() {
    let mut s = crate::init();
    s.messages = (0..12).map(|i| user(&format!("m-{i}"))).collect();
    s.can_older = true;
    let mut rt = Runtime::new(s, view, (1200.0, 640.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    settle(&mut rt);

    // 1. Default (`scrollControlsInTimelineCorner: false`): floating button shown, corner absent.
    assert!(
        !crate::timeline::uses_scroll_corner(&rt.state),
        "corner mode must be off by default"
    );
    assert!(
        rt.find("oldest").is_some(),
        "floating scroll-to-first button must render when scrollControlsInTimelineCorner is false"
    );
    assert!(
        rt.find("composer-scroll-corner").is_none(),
        "composer scroll corner must not render when scrollControlsInTimelineCorner is false"
    );

    // 2. Enabled (`scrollControlsInTimelineCorner: true`) with visible timeline rail:
    //    corner owns controls and floating buttons disappear.
    rt.update(|s, _| {
        crate::settings::fixture_transcript(
            s,
            json!({ "showMessageTimeline": true, "scrollControlsInTimelineCorner": true }),
        );
    });
    settle(&mut rt);
    assert!(
        crate::timeline::uses_scroll_corner(&rt.state),
        "corner mode must activate when setting is true and timeline rail is shown"
    );
    assert!(
        rt.find("oldest").is_none() && rt.find("latest").is_none(),
        "floating scroll controls must hide when scrollControlsInTimelineCorner is true and rail is shown"
    );
    assert!(
        rt.find("composer-scroll-first").is_some() && rt.find("composer-scroll-latest").is_some(),
        "composer scroll corner must mount when scrollControlsInTimelineCorner is true and rail is shown"
    );

    // 3. When `showMessageTimeline: false` hides the rail, corner hides and floating fallback returns.
    rt.update(|s, _| {
        crate::settings::fixture_transcript(
            s,
            json!({ "showMessageTimeline": false, "scrollControlsInTimelineCorner": true }),
        );
    });
    settle(&mut rt);
    assert!(
        !crate::timeline::uses_scroll_corner(&rt.state),
        "corner mode must fall back when timeline rail is disabled"
    );
    assert!(
        rt.find("composer-scroll-corner").is_none(),
        "composer scroll corner must hide when timeline rail is disabled"
    );
    assert!(
        rt.find("oldest").is_some(),
        "floating scroll control must return when timeline rail is disabled"
    );
}

#[test]
fn rail_reaches_bottom_beside_composer_and_hosts_scroll_corner() {
    let rect_of = |rt: &Runtime<State>, key: &str| {
        rt.elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some(key))
            .map(|el| el.rect)
            .unwrap_or_else(|| panic!("missing element {key}"))
    };

    let mut s = crate::init();
    s.messages = (0..12).map(|i| user(&format!("m-{i}"))).collect();
    s.can_older = true;
    let mut rt = Runtime::new(s, view, (1200.0, 640.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    settle(&mut rt);

    // 1. Default (`scrollControlsInTimelineCorner: false`):
    //    timeline rail runs down beside the composer to the bottom of the window,
    //    and floating scroll controls are horizontally centered in the transcript lane.
    let rail_r = rect_of(&rt, "timeline");
    let composer_r = rect_of(&rt, "session-composer");
    let footer_r = rect_of(&rt, "composer-footer");
    let history_r = rect_of(&rt, "history");
    let controls_r = rect_of(&rt, "transcript-scroll-controls");
    assert!(
        rail_r[0] >= composer_r[0] + composer_r[2] - 1.0,
        "timeline rail must sit beside the composer, not above it: rail={rail_r:?}, composer={composer_r:?}"
    );
    assert!(
        (rail_r[1] + rail_r[3] - (footer_r[1] + footer_r[3])).abs() <= 2.0,
        "timeline rail must extend to the bottom of the composer footer: rail={rail_r:?}, footer={footer_r:?}"
    );
    let lane_center = history_r[0] + history_r[2] * 0.5;
    let controls_center = controls_r[0] + controls_r[2] * 0.5;
    assert!(
        (controls_center - lane_center).abs() <= 4.0,
        "floating scroll controls must be horizontally centered in transcript lane: controls={controls_r:?}, history={history_r:?}"
    );

    // 2. Enabled (`scrollControlsInTimelineCorner: true`):
    //    scroll corner sits at the foot of the timeline rail column, outside composer-footer,
    //    with no duplicated floating scroll controls.
    rt.update(|s, _| {
        crate::settings::fixture_transcript(
            s,
            json!({ "showMessageTimeline": true, "scrollControlsInTimelineCorner": true }),
        );
    });
    settle(&mut rt);
    let rail_r = rect_of(&rt, "timeline");
    let corner_r = rect_of(&rt, "composer-scroll-corner");
    let footer_r = rect_of(&rt, "composer-footer");
    assert!(
        rt.find("transcript-scroll-controls").is_none(),
        "floating scroll controls must not duplicate corner controls"
    );
    assert!(
        corner_r[0] >= footer_r[0] + footer_r[2] - 1.0,
        "scroll corner must sit outside composer-footer at the foot of the rail: corner={corner_r:?}, footer={footer_r:?}"
    );
    assert!(
        (corner_r[0] - rail_r[0]).abs() <= 1.0 && (corner_r[2] - rail_r[2]).abs() <= 1.0,
        "scroll corner must align horizontally with the timeline rail column: corner={corner_r:?}, rail={rail_r:?}"
    );
    assert!(
        (rail_r[1] + rail_r[3] - corner_r[1]).abs() <= 1.5,
        "timeline rail must meet the top of scroll corner directly: rail={rail_r:?}, corner={corner_r:?}"
    );
    assert!(
        (corner_r[1] + corner_r[3] - (footer_r[1] + footer_r[3])).abs() <= 2.0,
        "scroll corner bottom must align with composer footer bottom: corner={corner_r:?}, footer={footer_r:?}"
    );
}

#[test]
fn outline_scan_waits_for_installed_window_while_keeping_cached_outline_visible() {
    let (base, server) = spawn_outline_server("ses-defer", "hist-1");
    let backend = backend_for(&base, "ses-defer");
    let mut s = crate::init();
    s.messages = vec![user("row-0")];
    let (reader, _lane) = crate::chat::reader::Reader::open();
    s.reader = Some(reader);
    let cached = Arc::new(Outline {
        entries: vec![
            serde_json::from_value(json!({
                "id": "cached-0",
                "seq": 1,
                "type": "user",
                "tools": 0,
                "reasoning": 0,
                "text": 1
            }))
            .unwrap(),
            serde_json::from_value(json!({
                "id": "row-0",
                "seq": 2,
                "type": "user",
                "tools": 0,
                "reasoning": 0,
                "text": 1
            }))
            .unwrap(),
        ],
        total: 2,
        cacheable: true,
        saved: None,
    });
    let t = owner(&mut s);
    t.width = 900.0;
    t.online = true;
    t.refresh = true;
    t.backend = Some(backend);
    t.outline = Some(cached);
    t.index_changed = true;

    let mut rt = Runtime::new(s, view, (1280.0, 720.0), Env::new(false, 1.0));
    rt.update(|s, tx| {
        poll(s, tx);
        assert!(
            owner(s).markers.iter().any(|m| m.message == "cached-0"),
            "cached outline must remain visible while the authoritative window loads"
        );
        assert!(
            owner(s).scan.is_none() && owner(s).refresh,
            "outline network scan must defer until the reader installs its authoritative window"
        );
        s.reader.as_mut().unwrap().install(false);
        s.phase = crate::Phase::Ready;
        poll(s, tx);
        assert!(
            owner(s).scan.is_some(),
            "outline scan must start immediately once the authoritative window is installed"
        );
    });

    let deadline = Instant::now() + Duration::from_secs(30);
    while !owner(&mut rt.state)
        .markers
        .iter()
        .any(|m| m.message == "hist-1")
    {
        assert!(
            Instant::now() < deadline,
            "deferred outline scan did not complete after window installation"
        );
        rt.update(|s, tx| {
            poll(s, tx);
        });
        std::thread::sleep(Duration::from_millis(5));
    }
    server
        .join()
        .expect("mock outline server must finish cleanly");
}
