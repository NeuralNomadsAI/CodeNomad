//! Persistence of composer voice mode across session switches, tab switches, and restarts.
use super::*;
use crate::{backend::Backend, catalog::Session, composer::live_voice::LivePhase};
use rune::Tx;
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};

fn two_session_workspace() -> (State, Backend, Backend) {
    let mut s = init();
    crate::gallery::shell::fixture(&mut s);
    let project = s.screen.launcher().unwrap().project.clone().unwrap();
    let mut ui = crate::workspace::Ui::new();
    ui.fixture_ready();
    s.workspace = Some(ui);
    crate::workspace::opened(&mut s, &project);

    let mut b_a = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    b_a.workspace = project.id.clone();
    b_a.session = "ses-a".into();
    b_a.session_directory = Some(project.path.clone());
    let mut b_b = b_a.clone();
    b_b.session = "ses-b".into();

    if let Some(l) = s.screen.launcher_mut() {
        l.connection = Some(b_a.clone());
        l.sessions = vec![
            Session {
                id: "ses-a".into(),
                title: "Session A".into(),
            },
            Session {
                id: "ses-b".into(),
                title: "Session B".into(),
            },
        ];
        l.listed_sessions.insert("ses-a".into());
        l.listed_sessions.insert("ses-b".into());
    }
    let mut tx = Tx::default();
    crate::launcher::bind_for_test(
        &mut s,
        b_a.clone(),
        "Session A".into(),
        None,
        "root",
        &mut tx,
    );
    (s, b_a, b_b)
}

#[test]
fn voice_mode_persists_across_session_switches_session_close_and_tab_switches() {
    let (mut s, b_a, b_b) = two_session_workspace();
    let mut tx = Tx::default();

    // Selecting Dictation mode keeps it active across session switches while still cancelling
    // any in-flight dictation.
    select_mode(&mut s, Mode::Dictation);
    assert_eq!(s.composer.voice.mode, Mode::Dictation);
    assert_eq!(crate::settings::composer_voice_mode(&s), Some("dictation"));

    let (_trans_tx, trans_rx) = bounded::<Result<String, &'static str>>(1);
    let cancelled = fixture_transcribing(&mut s, trans_rx);
    crate::launcher::bind_for_test(
        &mut s,
        b_b.clone(),
        "Session B".into(),
        None,
        "root",
        &mut tx,
    );
    assert!(cancelled.is_closed());
    assert_eq!(s.composer.voice.mode, Mode::Dictation);
    assert!(!s.composer.voice.is_recording());
    assert!(!s.composer.voice.is_transcribing());

    // Closing the active conversation and opening/switching tabs keep Dictation mode selected.
    crate::launcher::clear_conversation_only(&mut s, true);
    assert_eq!(s.composer.voice.mode, Mode::Dictation);

    crate::launcher::bind_for_test(
        &mut s,
        b_a.clone(),
        "Session A".into(),
        None,
        "root",
        &mut tx,
    );
    assert_eq!(s.composer.voice.mode, Mode::Dictation);

    crate::workspace::new_tab(&mut s, &mut tx);
    assert_eq!(s.composer.voice.mode, Mode::Dictation);
    crate::workspace::select_index(&mut s, 0, &mut tx);
    assert_eq!(s.composer.voice.mode, Mode::Dictation);

    // Selecting Conversation mode keeps it active across session and tab switches without
    // auto-starting a live voice session.
    select_mode(&mut s, Mode::Conversation);
    assert_eq!(s.composer.voice.mode, Mode::Conversation);
    assert_eq!(
        crate::settings::composer_voice_mode(&s),
        Some("conversation")
    );

    crate::launcher::bind_for_test(&mut s, b_b, "Session B".into(), None, "root", &mut tx);
    assert_eq!(s.composer.voice.mode, Mode::Conversation);
    assert_eq!(s.composer.live_voice.phase(), LivePhase::Closed);

    crate::workspace::select_index(&mut s, 1, &mut tx);
    assert_eq!(s.composer.voice.mode, Mode::Conversation);
    assert_eq!(s.composer.live_voice.phase(), LivePhase::Closed);

    // Toggling the active mode off persists "off".
    select_mode(&mut s, Mode::Conversation);
    assert_eq!(s.composer.voice.mode, Mode::Off);
    assert_eq!(crate::settings::composer_voice_mode(&s), Some("off"));
}

#[test]
fn saved_voice_mode_restores_on_startup_and_respects_local_override_and_active_dictation() {
    // Hydrating state.yaml restores the saved mode without auto-starting live voice.
    let mut s = init();
    assert_eq!(s.composer.voice.mode, Mode::Off);
    crate::settings::fixture_state(&mut s, json!({ "composerVoiceMode": "dictation" }));
    assert!(sync_persisted_mode(&mut s));
    assert_eq!(s.composer.voice.mode, Mode::Dictation);
    assert!(!sync_persisted_mode(&mut s));

    // A remote state update does not interrupt an in-flight dictation; it applies once idle.
    let (_trans_tx, trans_rx) = bounded::<Result<String, &'static str>>(1);
    let _cancelled = fixture_transcribing(&mut s, trans_rx);
    crate::settings::fixture_state(&mut s, json!({ "composerVoiceMode": "conversation" }));
    assert!(!sync_persisted_mode(&mut s));
    assert_eq!(s.composer.voice.mode, Mode::Dictation);
    assert!(s.composer.voice.cancel_dictation());
    assert!(sync_persisted_mode(&mut s));
    assert_eq!(s.composer.voice.mode, Mode::Conversation);
    assert_eq!(s.composer.live_voice.phase(), LivePhase::Closed);

    // A local choice made before state.yaml finishes loading is never overwritten by the older
    // snapshot arriving later.
    let mut early = init();
    select_mode(&mut early, Mode::Conversation);
    assert_eq!(early.composer.voice.mode, Mode::Conversation);
    crate::settings::fixture_state(&mut early, json!({ "composerVoiceMode": "dictation" }));
    assert!(!sync_persisted_mode(&mut early));
    assert_eq!(early.composer.voice.mode, Mode::Conversation);
}

#[test]
fn dictation_shortcut_persists_dictation_mode() {
    let mods = Mods {
        ctrl: !cfg!(target_os = "macos"),
        cmd: true,
        logo: cfg!(target_os = "macos"),
        shift: true,
        alt: false,
    };
    let chord = KeyEvent {
        key: Key::Command('d'),
        mods,
    };
    let (base, _hits) = spawn_transcribe_mock(1, "shortcut");
    let _mic = mock_capture(true, Some(Ok(sample_audio())));
    let _route = mock_dictation_route(DictationRoute::Api);
    let mut rt = ready_dictation_runtime(&base);
    rt.on_key = Some(crate::shell::keys);
    rt.update(|s, _| s.composer.voice.mode = Mode::Off);
    rt.frame(0.02);

    rt.key(chord);
    rt.frame(0.02);
    assert_eq!(rt.state.composer.voice.mode, Mode::Dictation);
    assert_eq!(
        crate::settings::composer_voice_mode(&rt.state),
        Some("dictation")
    );
    rt.update(|s, _| {
        let _ = s.composer.voice.cancel_dictation();
    });
}

#[test]
fn state_yaml_round_trip_writes_and_restores_composer_voice_mode() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind state mock");
    let addr = listener.local_addr().expect("mock addr");
    listener.set_nonblocking(true).expect("nonblocking");
    let stored = Arc::new(Mutex::new(json!({})));
    let stored_bg = Arc::clone(&stored);
    let stop = Arc::new(AtomicBool::new(false));
    let stop_bg = Arc::clone(&stop);

    let server = thread::spawn(move || {
        while !stop_bg.load(Ordering::SeqCst) {
            let mut stream = match listener.accept() {
                Ok((stream, _)) => stream,
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5));
                    continue;
                }
                Err(_) => break,
            };
            let _ = stream.set_nonblocking(false);
            let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
            let mut buf = Vec::new();
            let mut tmp = [0u8; 4096];
            let head_end = loop {
                match stream.read(&mut tmp) {
                    Ok(0) | Err(_) => break buf.len(),
                    Ok(n) => {
                        buf.extend_from_slice(&tmp[..n]);
                        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            break pos + 4;
                        }
                    }
                }
            };
            let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
            let req_line = head.lines().next().unwrap_or("");
            let content_len = head
                .lines()
                .find_map(|line| {
                    let (k, v) = line.split_once(':')?;
                    k.eq_ignore_ascii_case("content-length")
                        .then(|| v.trim().parse::<usize>().ok())
                        .flatten()
                })
                .unwrap_or(0);
            while buf.len() < head_end + content_len {
                match stream.read(&mut tmp) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => buf.extend_from_slice(&tmp[..n]),
                }
            }
            let body = if req_line.starts_with("GET /api/storage/state/ui") {
                stored_bg.lock().unwrap().to_string()
            } else if req_line.starts_with("PATCH /api/storage/state/ui") {
                if let Ok(patch) = serde_json::from_slice::<serde_json::Value>(
                    &buf[head_end..head_end + content_len],
                ) && let Some(obj) = patch.as_object()
                {
                    let mut doc = stored_bg.lock().unwrap();
                    if let Some(target) = doc.as_object_mut() {
                        for (k, v) in obj {
                            target.insert(k.clone(), v.clone());
                        }
                    }
                }
                stored_bg.lock().unwrap().to_string()
            } else {
                "{}".to_owned()
            };
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });

    let base = format!("http://{addr}/");
    let poll_until = |s: &mut State, mut pred: Box<dyn FnMut(&State) -> bool>| {
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            let _ = s.settings.shared.borrow_mut().poll();
            let _ = sync_persisted_mode(s);
            if pred(s) {
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        panic!("timed out waiting for state.yaml voice mode sync");
    };

    // First launch: select Dictation mode and verify it is written to state.yaml.
    let mut first = init();
    let backend = Backend::unauthenticated(&base).unwrap();
    first.settings.shared.borrow_mut().bind(Some(backend));
    select_mode(&mut first, Mode::Dictation);
    let stored_check = Arc::clone(&stored);
    poll_until(
        &mut first,
        Box::new(move |_| stored_check.lock().unwrap()["composerVoiceMode"] == "dictation"),
    );

    // Simulated restart: fresh app state loads state.yaml and restores Dictation mode.
    let mut restarted = init();
    let backend = Backend::unauthenticated(&base).unwrap();
    restarted.settings.shared.borrow_mut().bind(Some(backend));
    poll_until(
        &mut restarted,
        Box::new(|s| s.composer.voice.mode == Mode::Dictation),
    );

    // Toggling off writes "off", and a subsequent restart stays Off.
    select_mode(&mut restarted, Mode::Dictation);
    let stored_check = Arc::clone(&stored);
    poll_until(
        &mut restarted,
        Box::new(move |_| stored_check.lock().unwrap()["composerVoiceMode"] == "off"),
    );

    let mut after_off = init();
    let backend = Backend::unauthenticated(&base).unwrap();
    after_off.settings.shared.borrow_mut().bind(Some(backend));
    poll_until(
        &mut after_off,
        Box::new(|s| crate::settings::state_loaded(s)),
    );
    assert_eq!(after_off.composer.voice.mode, Mode::Off);

    stop.store(true, Ordering::SeqCst);
    let _ = server.join();
}
