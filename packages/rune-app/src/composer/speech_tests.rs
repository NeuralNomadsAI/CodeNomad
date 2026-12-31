use super::speech::*;
use crate::{
    Phase, State, init,
    platform::speech::{
        CaptureEvent, DictationRoute,
        capture::{RecordedAudio, mock_capture, mock_deferred_capture},
        mock_dictation_route,
    },
    strings::t,
    test_ui::find_node,
};
use codenomad_client::{bounded, settings::speech::parse_speech_capabilities};
use rune::{Env, Key, KeyEvent, Mods, Runtime, TouchPhase};
use serde_json::json;
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

mod gesture;
mod live;
mod mode_persistence;

fn has_state(node: &rune::rune_json::Value, state: &str) -> bool {
    node["states"]
        .as_array()
        .is_some_and(|states| states.iter().any(|entry| entry.as_str() == Some(state)))
}

fn click(rt: &mut Runtime<State>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing key: {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
}

fn dictation_runtime() -> Runtime<State> {
    let mut state = init();
    state.show_chat();
    state.phase = Phase::Ready;
    state.composer.voice.mode = Mode::Dictation;
    crate::settings::fixture_settings(&mut state, json!({ "showPromptVoiceInput": true }));
    let mut rt = Runtime::new(state, crate::view, (1000.0, 720.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    rt.frame(0.02);
    rt
}

#[test]
fn dictation_transcription_while_composer_blocked_retains_recovery_banner_and_inserts_when_unblocked()
 {
    let mut rt = dictation_runtime();
    let (tx_reply, rx_reply) = bounded::<Result<String, &'static str>>(1);
    let mut cancelled = None;
    rt.update(|s, _| {
        s.draft = rune::edit::TextEdit::new("Existing");
        cancelled = Some(fixture_transcribing(s, rx_reply));
        // Composer becomes blocked while transcription is in flight.
        s.composer.shell_mode = true;
    });
    let cancelled = cancelled.expect("cancelled receiver");
    rt.frame(0.02);
    assert!(
        !cancelled.is_closed(),
        "in-flight transcription in the same session must stay alive while composer is temporarily blocked"
    );

    // Transcription completes while composer cannot accept insertion.
    tx_reply
        .try_send(Ok("recovered dictation words".into()))
        .expect("send transcript");
    rt.frame(0.02);

    assert_eq!(rt.state.draft.text, "Existing");
    assert_eq!(
        recovered_transcript(&rt.state),
        Some("recovered dictation words")
    );
    assert_eq!(
        unavailable_reason_key(&rt.state),
        "voice.command.pendingTranscription"
    );

    let tree = rt.accessibility_json();
    let tree_text = tree.to_string();
    assert!(tree_text.contains(t("promptInput.voiceInput.recovery.saved")));
    assert!(tree_text.contains("recovered dictation words"));
    let insert_btn = find_node(&tree, "composer-dictation-recovery-insert").expect("insert button");
    assert!(
        has_state(insert_btn, "disabled"),
        "insert button must be disabled while composer cannot accept insertion"
    );
    assert_eq!(
        insert_btn["description"].as_str(),
        Some(t("voice.command.composerUnavailable"))
    );
    let discard_btn =
        find_node(&tree, "composer-dictation-recovery-discard").expect("discard button");
    assert!(!has_state(discard_btn, "disabled"));

    // Unblock composer -> insert button becomes enabled and inserts the recovered text.
    rt.update(|s, _| {
        s.composer.shell_mode = false;
    });
    rt.frame(0.02);
    let tree = rt.accessibility_json();
    let insert_btn = find_node(&tree, "composer-dictation-recovery-insert").expect("insert button");
    assert!(!has_state(insert_btn, "disabled"));

    click(&mut rt, "composer-dictation-recovery-insert");
    assert_eq!(rt.state.draft.text, "Existing recovered dictation words");
    assert_eq!(recovered_transcript(&rt.state), None);
    assert!(rt.find("composer-dictation-recovery").is_none());
}

#[test]
fn dictation_recovery_banner_discard_clears_buffer_without_modifying_draft() {
    let mut rt = dictation_runtime();
    let (tx_reply, rx_reply) = bounded::<Result<String, &'static str>>(1);
    rt.update(|s, _| {
        s.draft = rune::edit::TextEdit::new("Keep me");
        let _ = fixture_transcribing(s, rx_reply);
        s.composer.shell_mode = true;
    });
    tx_reply
        .try_send(Ok("discardable words".into()))
        .expect("send transcript");
    rt.frame(0.02);
    assert_eq!(recovered_transcript(&rt.state), Some("discardable words"));

    click(&mut rt, "composer-dictation-recovery-discard");
    assert_eq!(recovered_transcript(&rt.state), None);
    assert!(rt.find("composer-dictation-recovery").is_none());
    assert_eq!(rt.state.draft.text, "Keep me");
}

#[test]
fn dictation_recovery_buffer_retains_when_draft_changes_and_clears_on_scope_change() {
    let mut rt = dictation_runtime();
    let (tx_reply, rx_reply) = bounded::<Result<String, &'static str>>(1);
    rt.update(|s, _| {
        s.draft = rune::edit::TextEdit::new("Initial");
        let _ = fixture_transcribing(s, rx_reply);
        // User edits draft before transcription completes.
        s.draft = rune::edit::TextEdit::new("User edited draft");
    });
    tx_reply
        .try_send(Ok("spoken while editing".into()))
        .expect("send transcript");
    rt.frame(0.02);

    assert_eq!(rt.state.draft.text, "User edited draft");
    assert_eq!(
        recovered_transcript(&rt.state),
        Some("spoken while editing")
    );
    assert!(rt.find("composer-dictation-recovery").is_some());

    // Renewing session scope clears the recovery buffer so it never leaks to another session.
    rt.update(|s, _| {
        s.renew_scope();
    });
    rt.frame(0.02);
    assert_eq!(recovered_transcript(&rt.state), None);
    assert!(rt.find("composer-dictation-recovery").is_none());
}

fn sample_audio() -> RecordedAudio {
    RecordedAudio {
        bytes: b"RIFF0000WAVEfmt ".to_vec(),
        mime_type: "audio/wav".into(),
        filename: "prompt-input.wav".into(),
        canonical_wav: true,
    }
}

fn spawn_transcribe_mock(
    expected_requests: usize,
    transcript: &'static str,
) -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock listener");
    let addr = listener.local_addr().expect("mock local addr");
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_bg = hits.clone();
    thread::spawn(move || {
        let mut served = 0usize;
        let max_total = expected_requests.saturating_add(16);
        while hits_bg.load(Ordering::SeqCst) < expected_requests && served < max_total {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            served += 1;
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
            let req_line = head.lines().next().unwrap_or("").to_owned();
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
            let body = if req_line.contains("/api/speech/capabilities") {
                json!({
                    "available": true,
                    "configured": true,
                    "provider": "openai",
                    "supportsStt": true,
                    "supportsTts": false,
                    "sttConfigured": true,
                    "ttsConfigured": false,
                    "supportsStreamingTts": false,
                    "supportsSeparateProviders": false,
                    "separateProviders": false
                })
                .to_string()
            } else {
                hits_bg.fetch_add(1, Ordering::SeqCst);
                json!({ "text": transcript }).to_string()
            };
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });
    (format!("http://{addr}/"), hits)
}

fn wait_until(rt: &mut Runtime<State>, mut pred: impl FnMut(&State) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        rt.frame(0.02);
        if pred(&rt.state) {
            return;
        }
        thread::sleep(Duration::from_millis(10));
    }
    panic!("timed out waiting for dictation state transition");
}

fn ready_dictation_runtime(base_url: &str) -> Runtime<State> {
    let mut state = init();
    state.show_chat();
    state.phase = Phase::Ready;
    state.composer.voice.mode = Mode::Dictation;
    crate::settings::fixture_settings(&mut state, json!({ "showPromptVoiceInput": true }));
    let mut backend = crate::backend::Backend::unauthenticated(base_url).expect("test backend");
    backend.workspace = "ws_1".into();
    backend.session = "ses_1".into();
    state.composer.picker.bind(backend.clone());
    state.composer.voice.fixture_capabilities_for_backend(
        &backend,
        parse_speech_capabilities(&json!({
            "available": true,
            "configured": true,
            "provider": "openai",
            "supportsStt": true,
            "supportsTts": false,
            "sttConfigured": true,
            "ttsConfigured": false,
            "supportsStreamingTts": false,
            "supportsSeparateProviders": false,
            "separateProviders": false
        }))
        .expect("parsed speech capabilities"),
    );
    let mut rt = Runtime::new(state, crate::view, (1000.0, 720.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    rt.frame(0.02);
    rt
}

#[test]
fn pointer_push_to_talk_records_on_down_transcribes_on_up_and_cancels_on_lost_capture() {
    let (base, hits) = spawn_transcribe_mock(2, "spoken via pointer");
    let _mic = mock_capture(true, Some(Ok(sample_audio())));
    let _route = mock_dictation_route(DictationRoute::Api);
    let mut rt = ready_dictation_runtime(&base);

    assert_eq!(unavailable_reason(&rt.state), None);
    assert!(!rt.state.composer.voice.is_recording());
    assert!(rt.find("composer-voice-spinner").is_none());

    // Pointer down starts recording with pressed/checked state; dragging outside keeps capture.
    let (vx, vy) = rt.find("composer-voice").expect("voice button");
    rt.pointer_down(vx, vy);
    rt.frame(0.02);
    assert!(rt.state.composer.voice.is_recording());
    assert!(!rt.state.composer.voice.is_transcribing());
    assert!(rt.find("composer-voice-spinner").is_none());
    let tree = rt.accessibility_json();
    let voice = find_node(&tree, "composer-voice").expect("voice a11y node");
    assert_eq!(voice["role"], "button");
    assert!(!has_state(voice, "disabled"));
    assert!(has_state(voice, "checked"));

    // Pointer up (even moved outside the button) stops recording and transcribes into draft.
    rt.pointer_move(vx - 120.0, vy - 80.0);
    rt.update(|s, _| age_hold_for_test(s));
    rt.pointer_up(vx - 120.0, vy - 80.0);
    wait_until(&mut rt, |s| s.draft.text == "spoken via pointer");
    assert!(!rt.state.composer.voice.is_recording());
    assert!(!rt.state.composer.voice.is_transcribing());
    assert_eq!(hits.load(Ordering::SeqCst), 1);

    // Re-arm mock capture for lost-capture cancel path.
    drop(_route);
    drop(_mic);
    let _mic = mock_capture(true, Some(Ok(sample_audio())));
    let _route = mock_dictation_route(DictationRoute::Api);

    let (vx, vy) = rt.find("composer-voice").expect("voice button");
    rt.pointer_down(vx, vy);
    rt.frame(0.02);
    assert!(rt.state.composer.voice.is_recording());

    // Lost pointer capture / cancel_pointer cancels recording cleanly without transcribing.
    rt.cancel_pointer();
    rt.frame(0.02);
    rt.frame(0.02);
    assert!(!rt.state.composer.voice.is_recording());
    assert!(!rt.state.composer.voice.is_transcribing());
    assert_eq!(hits.load(Ordering::SeqCst), 1);
    assert_eq!(rt.state.draft.text, "spoken via pointer");

    // Touch push-to-talk: TouchPhase::Cancelled cancels cleanly, TouchPhase::Ended transcribes.
    drop(_route);
    drop(_mic);
    let _mic = mock_capture(true, Some(Ok(sample_audio())));
    let _route = mock_dictation_route(DictationRoute::Api);

    rt.touch(1, TouchPhase::Started, vx, vy, 0.0);
    rt.frame(0.02);
    assert!(rt.state.composer.voice.is_recording());
    rt.touch(1, TouchPhase::Cancelled, vx, vy, 0.04);
    rt.frame(0.02);
    rt.frame(0.02);
    assert!(!rt.state.composer.voice.is_recording());
    assert!(!rt.state.composer.voice.is_transcribing());
    assert_eq!(hits.load(Ordering::SeqCst), 1);

    drop(_route);
    drop(_mic);
    let _mic = mock_capture(true, Some(Ok(sample_audio())));
    let _route = mock_dictation_route(DictationRoute::Api);

    let (tx, ty) = rt.find("composer-voice").expect("touch voice button");
    rt.touch(2, TouchPhase::Started, tx, ty, 0.08);
    rt.frame(0.02);
    assert!(rt.state.composer.voice.is_recording());
    rt.update(|s, _| age_hold_for_test(s));
    rt.touch(2, TouchPhase::Ended, tx, ty, 0.12);
    wait_until(&mut rt, |s| {
        s.draft.text == "spoken via pointer spoken via pointer"
    });
    assert_eq!(hits.load(Ordering::SeqCst), 2);
}

#[test]
fn keyboard_hold_to_talk_ignores_repeat_transcribes_on_release_and_cancels_on_blur() {
    for (key, expected) in [
        (Key::Text(" ".into()), "spoken via space"),
        (Key::Enter, "spoken via enter"),
    ] {
        let (base, hits) = spawn_transcribe_mock(1, expected);
        let _mic = mock_capture(true, Some(Ok(sample_audio())));
        let _route = mock_dictation_route(DictationRoute::Api);
        let mut rt = ready_dictation_runtime(&base);

        rt.update(|_, tx| tx.focus("composer-voice", true));
        rt.frame(0.02);

        let ev = KeyEvent {
            key: key.clone(),
            mods: Mods::default(),
        };
        // Key down starts recording.
        rt.key(ev.clone());
        rt.frame(0.02);
        assert!(
            rt.state.composer.voice.is_recording(),
            "key down for {key:?} must start recording"
        );

        // Key repeat must be ignored and keep recording active.
        rt.repeat_key(ev.clone());
        rt.frame(0.02);
        assert!(
            rt.state.composer.voice.is_recording(),
            "key repeat for {key:?} must stay recording"
        );

        // Key up stops recording and transcribes into draft.
        rt.update(|s, _| age_hold_for_test(s));
        rt.key_up(ev);
        wait_until(&mut rt, |s| s.draft.text == expected);
        assert!(!rt.state.composer.voice.is_recording());
        assert!(!rt.state.composer.voice.is_transcribing());
        assert_eq!(hits.load(Ordering::SeqCst), 1);
    }

    // Focus blur during keyboard hold cancels recording cleanly without transcribing.
    let (base, hits) = spawn_transcribe_mock(1, "must not transcribe");
    let _mic = mock_capture(true, Some(Ok(sample_audio())));
    let _route = mock_dictation_route(DictationRoute::Api);
    let mut rt = ready_dictation_runtime(&base);

    rt.update(|_, tx| tx.focus("composer-voice", true));
    rt.frame(0.02);
    let space = KeyEvent {
        key: Key::Text(" ".into()),
        mods: Mods::default(),
    };
    rt.key(space.clone());
    rt.frame(0.02);
    assert!(rt.state.composer.voice.is_recording());

    rt.update(|_, tx| rune_theme_codenomad::layout::clear_focus(tx));
    rt.frame(0.02);
    rt.frame(0.02);
    assert!(
        !rt.state.composer.voice.is_recording(),
        "blur must cancel active keyboard hold recording"
    );
    assert!(
        !rt.state.composer.voice.is_transcribing(),
        "blur must not trigger transcription"
    );
    assert_eq!(hits.load(Ordering::SeqCst), 0);
    assert!(rt.state.draft.text.is_empty());

    // Late key_up after blur is a harmless no-op.
    rt.key_up(space);
    rt.frame(0.02);
    assert!(!rt.state.composer.voice.is_recording());
    assert!(!rt.state.composer.voice.is_transcribing());
    assert_eq!(hits.load(Ordering::SeqCst), 0);
}

#[test]
fn transcribing_state_shows_spinner_glyph_and_overflow_menu_toggles_dictation_mode() {
    let mut rt = dictation_runtime();
    rt.update(|s, _| s.composer.voice.mode = Mode::Off);
    rt.frame(0.02);
    assert!(rt.find("composer-voice").is_none());

    // Overflow menu toggles Dictation mode on without starting capture.
    click(&mut rt, "composer-more:trigger");
    rt.frame(0.02);
    click(&mut rt, "composer-more:item:voice");
    rt.frame(0.02);
    assert_eq!(rt.state.composer.voice.mode, Mode::Dictation);
    assert!(!rt.state.composer.voice.is_recording());
    assert!(rt.find("composer-voice").is_some());
    assert!(rt.find("composer-voice-spinner").is_none());

    // Transcribing state renders the animated spinner glyph and allows click-to-cancel.
    let (_tx_reply, rx_reply) = bounded::<Result<String, &'static str>>(1);
    let mut cancelled = None;
    rt.update(|s, _| {
        cancelled = Some(fixture_transcribing(s, rx_reply));
    });
    let cancelled = cancelled.expect("cancelled receiver");
    rt.frame(0.02);

    assert!(
        rt.find("composer-voice-spinner").is_some(),
        "transcribing state must render animated spinner glyph"
    );
    let tree = rt.accessibility_json();
    let voice = find_node(&tree, "composer-voice").expect("transcribing voice node");
    assert_eq!(voice["role"], "button");
    assert_eq!(
        voice["name"].as_str(),
        Some(t("promptInput.voiceInput.transcribing.title"))
    );
    assert!(!has_state(voice, "disabled"));
    assert!(
        !has_state(voice, "checked"),
        "transcribing state must not keep recording pressed/checked highlight"
    );

    click(&mut rt, "composer-voice");
    assert!(cancelled.is_closed());
    assert!(!rt.state.composer.voice.is_transcribing());
    assert!(rt.find("composer-voice-spinner").is_none());

    // Overflow menu toggles Dictation mode back off.
    click(&mut rt, "composer-more:trigger");
    rt.frame(0.02);
    click(&mut rt, "composer-more:item:voice");
    rt.frame(0.02);
    assert_eq!(rt.state.composer.voice.mode, Mode::Off);
    assert!(rt.find("composer-voice").is_none());
}

#[test]
fn window_deactivation_during_keyboard_hold_cancels_recording_and_releases_hold() {
    for key in [Key::Text(" ".into()), Key::Enter] {
        let (base, hits) = spawn_transcribe_mock(1, "recovered after refocus");
        let _mic = mock_capture(true, Some(Ok(sample_audio())));
        let _route = mock_dictation_route(DictationRoute::Api);
        let mut rt = ready_dictation_runtime(&base);

        rt.update(|_, tx| tx.focus("composer-voice", true));
        rt.frame(0.02);

        let ev = KeyEvent {
            key: key.clone(),
            mods: Mods::default(),
        };
        rt.key(ev);
        rt.frame(0.02);
        assert!(
            rt.state.composer.voice.is_recording(),
            "key down for {key:?} must start recording"
        );

        // OS window deactivation while holding Space/Enter must stop recording and clear hold.
        rt.window_focus(false);
        rt.frame(0.02);
        rt.frame(0.02);
        assert!(
            !rt.state.composer.voice.is_recording(),
            "window_focus(false) during {key:?} hold must cancel recording"
        );
        assert!(
            !rt.state.composer.voice.is_transcribing(),
            "window_focus(false) during {key:?} hold must not transcribe"
        );
        assert_eq!(hits.load(Ordering::SeqCst), 0);

        // Returning to the window allows a fresh pointer push-to-talk (hold is not stuck latched).
        rt.window_focus(true);
        rt.frame(0.02);
        drop(_route);
        drop(_mic);
        let _mic = mock_capture(true, Some(Ok(sample_audio())));
        let _route = mock_dictation_route(DictationRoute::Api);

        let (vx, vy) = rt.find("composer-voice").expect("voice button");
        rt.pointer_down(vx, vy);
        rt.frame(0.02);
        assert!(
            rt.state.composer.voice.is_recording(),
            "pointer push-to-talk must work after window_focus(false) released {key:?} hold"
        );
        rt.update(|s, _| age_hold_for_test(s));
        rt.pointer_up(vx, vy);
        wait_until(&mut rt, |s| s.draft.text == "recovered after refocus");
        assert_eq!(hits.load(Ordering::SeqCst), 1);
    }
}

#[test]
fn deferred_finish_transitions_immediately_to_transcribing_supports_cancel_and_preserves_recovery_banner()
 {
    // 1. Immediate spinner transition on release and click-to-cancel before CaptureEvent::Finished.
    let (base, hits) = spawn_transcribe_mock(1, "preserved during finalization");
    let (_mic, event_tx, stop_rx) = mock_deferred_capture();
    let _route = mock_dictation_route(DictationRoute::Api);
    let mut rt = ready_dictation_runtime(&base);

    let (vx, vy) = rt.find("composer-voice").expect("voice button");
    rt.pointer_down(vx, vy);
    rt.frame(0.02);
    assert!(rt.state.composer.voice.is_recording());
    event_tx
        .try_send(CaptureEvent::Started)
        .expect("send capture started");
    rt.frame(0.02);

    rt.update(|s, _| age_hold_for_test(s));
    rt.pointer_up(vx, vy);
    rt.frame(0.02);
    assert_eq!(
        stop_rx.try_recv().ok(),
        Some(true),
        "releasing push-to-talk must signal handle.finish()"
    );
    assert!(
        !rt.state.composer.voice.is_recording(),
        "finishing capture must immediately leave recording state"
    );
    assert!(
        rt.state.composer.voice.is_transcribing(),
        "finishing capture must immediately enter transcribing state"
    );
    assert!(
        rt.find("composer-voice-spinner").is_some(),
        "finishing capture must immediately render the transcribing spinner"
    );
    let tree = rt.accessibility_json();
    let voice = find_node(&tree, "composer-voice").expect("finishing voice node");
    assert_eq!(
        voice["name"].as_str(),
        Some(t("promptInput.voiceInput.transcribing.title"))
    );
    assert!(!has_state(voice, "checked"));

    // Clicking the spinner before CaptureEvent::Finished arrives cancels cleanly.
    click(&mut rt, "composer-voice");
    assert!(!rt.state.composer.voice.is_transcribing());
    assert!(rt.find("composer-voice-spinner").is_none());
    let _ = event_tx.try_send(CaptureEvent::Finished(Ok(sample_audio())));
    rt.frame(0.02);
    rt.frame(0.02);
    assert_eq!(hits.load(Ordering::SeqCst), 0);
    assert!(rt.state.draft.text.is_empty());

    // 2. Composer becoming blocked during deferred finalization keeps the finished capture alive
    //    so the completed transcript reaches the dictation recovery banner.
    drop(_route);
    drop(_mic);
    let (_mic, event_tx, stop_rx) = mock_deferred_capture();
    let _route = mock_dictation_route(DictationRoute::Api);

    let (vx, vy) = rt.find("composer-voice").expect("voice button");
    rt.pointer_down(vx, vy);
    rt.frame(0.02);
    event_tx
        .try_send(CaptureEvent::Started)
        .expect("send capture started");
    rt.frame(0.02);
    rt.update(|s, _| age_hold_for_test(s));
    rt.pointer_up(vx, vy);
    rt.frame(0.02);
    assert_eq!(stop_rx.try_recv().ok(), Some(true));
    assert!(rt.state.composer.voice.is_transcribing());
    assert!(rt.find("composer-voice-spinner").is_some());

    // Block composer (shell mode) while capture is still finalizing WAV/Blob data.
    rt.update(|s, _| s.composer.shell_mode = true);
    rt.frame(0.02);
    assert!(
        rt.state.composer.voice.is_transcribing(),
        "composer_blocked during finalization must not discard a finished recording"
    );

    // CaptureEvent::Finished arrives while composer is blocked -> transcribes into recovery banner.
    event_tx
        .try_send(CaptureEvent::Finished(Ok(sample_audio())))
        .expect("send capture finished");
    drop(event_tx);
    wait_until(&mut rt, |s| {
        recovered_transcript(s) == Some("preserved during finalization")
    });
    assert_eq!(hits.load(Ordering::SeqCst), 1);
    assert!(rt.state.draft.text.is_empty());
    assert!(rt.find("composer-dictation-recovery").is_some());

    // Unblock composer and insert from recovery banner.
    rt.update(|s, _| s.composer.shell_mode = false);
    rt.frame(0.02);
    click(&mut rt, "composer-dictation-recovery-insert");
    assert_eq!(rt.state.draft.text, "preserved during finalization");
    assert_eq!(recovered_transcript(&rt.state), None);
}

#[test]
fn heard_words_preview_above_the_editor_and_never_outlive_their_dictation() {
    let (base, _hits) = spawn_transcribe_mock(1, "final words");
    let (_mic, events, _stop) = mock_deferred_capture();
    let _route = mock_dictation_route(DictationRoute::Api);
    let mut rt = ready_dictation_runtime(&base);
    let record = |rt: &mut Runtime<State>, events: &codenomad_client::Sender<CaptureEvent>| {
        let (vx, vy) = rt.find("composer-voice").expect("voice button");
        rt.pointer_down(vx, vy);
        rt.frame(0.02);
        events.try_send(CaptureEvent::Started).unwrap();
        events
            .try_send(CaptureEvent::Partial("early words".into()))
            .unwrap();
        rt.frame(0.02);
        assert!(rt.find("composer-dictation-heard").is_some());
        assert!(rt.state.draft.text.is_empty());
        (vx, vy)
    };

    let (vx, vy) = record(&mut rt, &events);
    rt.update(|s, _| age_hold_for_test(s));
    rt.pointer_up(vx, vy);
    events
        .try_send(CaptureEvent::Finished(Ok(sample_audio())))
        .unwrap();
    wait_until(&mut rt, |s| s.draft.text == "final words");
    assert!(rt.find("composer-dictation-heard").is_none());

    drop(_route);
    drop(_mic);
    rt.update(|s, _| s.draft.text.clear());
    rt.frame(0.02);
    let (_mic, events, _stop) = mock_deferred_capture();
    let _route = mock_dictation_route(DictationRoute::Api);
    record(&mut rt, &events);
    rt.cancel_pointer();
    rt.frame(0.02);
    rt.frame(0.02);
    assert!(rt.find("composer-dictation-heard").is_none());
}

#[test]
fn global_escape_cancels_recording_and_transcribing_when_focus_is_outside_composer() {
    let (base, hits) = spawn_transcribe_mock(1, "must not transcribe");
    let _mic = mock_capture(true, Some(Ok(sample_audio())));
    let _route = mock_dictation_route(DictationRoute::Api);
    let mut rt = ready_dictation_runtime(&base);
    rt.on_key = Some(crate::shell::keys);

    // Clear focus so neither composer nor composer-voice is focused.
    rt.update(|_, tx| rune_theme_codenomad::layout::clear_focus(tx));
    rt.frame(0.02);

    // Pointer push-to-talk preserves focus (outside composer/voice button).
    let (vx, vy) = rt.find("composer-voice").expect("voice button");
    rt.pointer_down(vx, vy);
    rt.frame(0.02);
    assert!(rt.state.composer.voice.is_recording());

    // Pressing Escape cancels recording even when focus is outside the composer and mic button.
    let esc = KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    };
    rt.key(esc.clone());
    rt.frame(0.02);
    assert!(!rt.state.composer.voice.is_recording());
    assert!(!rt.state.composer.voice.is_transcribing());
    rt.update(|s, _| age_hold_for_test(s));
    rt.pointer_up(vx, vy);
    rt.frame(0.02);
    assert_eq!(hits.load(Ordering::SeqCst), 0);

    // Pressing Escape while transcribing with focus outside composer/mic button also cancels.
    drop(_route);
    drop(_mic);
    let (_mic, event_tx, stop_rx) = mock_deferred_capture();
    let _route = mock_dictation_route(DictationRoute::Api);

    let (vx, vy) = rt.find("composer-voice").expect("voice button");
    rt.pointer_down(vx, vy);
    rt.frame(0.02);
    event_tx
        .try_send(CaptureEvent::Started)
        .expect("send capture started");
    rt.frame(0.02);
    rt.update(|s, _| age_hold_for_test(s));
    rt.pointer_up(vx, vy);
    rt.frame(0.02);
    assert_eq!(stop_rx.try_recv().ok(), Some(true));
    assert!(rt.state.composer.voice.is_transcribing());
    assert!(rt.find("composer-voice-spinner").is_some());

    rt.key(esc);
    rt.frame(0.02);
    assert!(!rt.state.composer.voice.is_transcribing());
    assert!(rt.find("composer-voice-spinner").is_none());
    let _ = event_tx.try_send(CaptureEvent::Finished(Ok(sample_audio())));
    rt.frame(0.02);
    assert_eq!(hits.load(Ordering::SeqCst), 0);
}

#[test]
fn window_deactivation_during_pointer_hold_cancels_recording_but_preserves_transcribing() {
    let (base, hits) = spawn_transcribe_mock(1, "after pointer refocus");
    let _mic = mock_capture(true, Some(Ok(sample_audio())));
    let _route = mock_dictation_route(DictationRoute::Api);
    let mut rt = ready_dictation_runtime(&base);

    // Clear focus so pointer push-to-talk does not rely on composer-voice having keyboard focus.
    rt.update(|_, tx| rune_theme_codenomad::layout::clear_focus(tx));
    rt.frame(0.02);

    let (vx, vy) = rt.find("composer-voice").expect("voice button");
    rt.pointer_down(vx, vy);
    rt.frame(0.02);
    assert!(rt.state.composer.voice.is_recording());

    // OS window deactivation during pointer hold must cancel recording and clear hold latch.
    rt.window_focus(false);
    rt.frame(0.02);
    rt.frame(0.02);
    assert!(!rt.state.composer.voice.is_recording());
    assert!(!rt.state.composer.voice.is_transcribing());
    assert_eq!(hits.load(Ordering::SeqCst), 0);

    // Returning to the window allows a fresh pointer push-to-talk (hold is not stuck latched).
    rt.window_focus(true);
    rt.frame(0.02);
    drop(_route);
    drop(_mic);
    let _mic = mock_capture(true, Some(Ok(sample_audio())));
    let _route = mock_dictation_route(DictationRoute::Api);

    let (vx, vy) = rt.find("composer-voice").expect("voice button");
    rt.pointer_down(vx, vy);
    rt.frame(0.02);
    assert!(rt.state.composer.voice.is_recording());
    rt.update(|s, _| age_hold_for_test(s));
    rt.pointer_up(vx, vy);
    wait_until(&mut rt, |s| s.draft.text == "after pointer refocus");
    assert_eq!(hits.load(Ordering::SeqCst), 1);

    // Window deactivation during already-released transcribing must keep transcription alive.
    drop(_route);
    drop(_mic);
    let (_mic, event_tx, stop_rx) = mock_deferred_capture();
    let _route = mock_dictation_route(DictationRoute::Api);

    let (vx, vy) = rt.find("composer-voice").expect("voice button");
    rt.pointer_down(vx, vy);
    rt.frame(0.02);
    event_tx
        .try_send(CaptureEvent::Started)
        .expect("send capture started");
    rt.frame(0.02);
    rt.update(|s, _| age_hold_for_test(s));
    rt.pointer_up(vx, vy);
    rt.frame(0.02);
    assert_eq!(stop_rx.try_recv().ok(), Some(true));
    assert!(rt.state.composer.voice.is_transcribing());

    rt.window_focus(false);
    rt.frame(0.02);
    assert!(rt.state.composer.voice.is_transcribing());
}

#[test]
fn dictation_error_renders_visible_inline_alert_and_disabled_insert_remains_focusable() {
    let mut rt = dictation_runtime();
    let (tx_reply, rx_reply) = bounded::<Result<String, &'static str>>(1);
    rt.update(|s, _| {
        let _ = fixture_transcribing(s, rx_reply);
    });
    tx_reply
        .try_send(Err("promptInput.voiceInput.error.transcribe"))
        .expect("send error");
    rt.frame(0.02);
    rt.frame(0.02);

    assert!(
        rt.find("composer-voice-error").is_some(),
        "dictation error must render a visible inline alert without hover"
    );
    let tree = rt.accessibility_json();
    let alert = find_node(&tree, "composer-voice-error").expect("voice error a11y node");
    assert_eq!(alert["role"], "alert");
    click(&mut rt, "composer-voice-error-dismiss");
    assert!(rt.find("composer-voice-error").is_none());

    // Disabled recovery insert button with explanation stays keyboard-focusable and aria-disabled.
    let (tx_ok, rx_ok) = bounded::<Result<String, &'static str>>(1);
    rt.update(|s, _| {
        let _ = fixture_transcribing(s, rx_ok);
        s.composer.shell_mode = true;
    });
    tx_ok.try_send(Ok("saved words".into())).expect("send ok");
    rt.frame(0.02);
    rt.frame(0.02);
    let insert_el = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("composer-dictation-recovery-insert"))
        .expect("recovery insert element");
    assert!(
        insert_el.focusable,
        "disabled recovery insert button with explanation must remain keyboard-focusable"
    );
}

#[test]
fn voice_dictation_preserves_selection_after_attachment_only_edit() {
    let mut rt = dictation_runtime();
    let (reply, replies) = bounded(1);
    rt.update(|s, tx| {
        s.draft = rune::edit::TextEdit::new("Keep me");
        s.draft.set_selection(0, 7);
        let _ = fixture_transcribing(s, replies);
        assert!(s.composer.draft.attach_for(
            &s.draft,
            super::draft::Attachment::Device {
                name: "notes.txt".into(),
                mime: "text/plain".into(),
                bytes: Arc::from(&b"notes"[..]),
                token: None,
            },
        ));
        crate::workspace::draft_changed(s, tx);
    });
    reply.try_send(Ok("spoken".into())).unwrap();
    rt.update_if(poll);
    assert_eq!(rt.state.draft.text, "Keep me");
    assert_eq!(rt.state.draft.range(), (0, 7));
    assert_eq!(recovered_transcript(&rt.state), Some("spoken"));
}

#[test]
fn voice_conversation_reports_initial_capabilities_failure_instead_of_loading() {
    use crate::files::test_http::{Http, wait};

    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut rt = dictation_runtime();
        rt.state.composer.picker.bind(http.backend.clone());
        rt.update_if(poll);
        let request = http.accept().await;
        assert!(request.header.starts_with("GET /api/speech/capabilities "));
        request.reply(500, json!({})).await;
        wait(async {
            while rt.state.composer.voice.capabilities_read_pending() {
                tokio::task::yield_now().await;
                rt.update_if(poll);
            }
        })
        .await;
        rt.update_if(super::live_voice::poll);
        assert_eq!(
            super::live_voice::conversation_unavailable_reason(&rt.state),
            Some(("voice.command.capabilitiesError", true))
        );
    });
}
