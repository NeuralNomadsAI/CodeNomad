use super::probes::permission_error_key;
use super::*;
use crate::platform;
use codenomad_client::{bounded, settings::speech::SpeechPlaybackMode};
use rune::TextEdit;
use std::sync::Arc;

#[test]
fn audit_prefs_voice_reverted_endpoint_does_not_clear_a_later_server_key() {
    let mut sp = Speech::default();
    let mut saved = SpeechSettings {
        has_api_key: true,
        base_url: Some("https://a.test".into()),
        ..Default::default()
    };
    sp.drafts.sync_unedited(&saved, None);
    for url in ["https://a.test/x", "https://a.test"] {
        sp.drafts.shared_base_url.edit = TextEdit::new(url);
        sp.drafts.on_text_change(TextField::SharedBaseUrl);
    }
    assert!(sp.pending_patch(&saved).is_none());
    saved.base_url = Some("https://b.test".into());
    sp.drafts.sync_unedited(&saved, None);
    sp.drafts.playback_mode = Some(SpeechPlaybackMode::Buffered);
    assert_eq!(
        sp.pending_patch(&saved),
        Some(serde_json::json!({"speech":{"playbackMode":"buffered"}}))
    );
}

#[test]
fn audit_prefs_voice_failed_capabilities_refresh_keeps_confirmed_voice() {
    let mut sp = Speech::default();
    sp.cached_caps = codenomad_client::settings::speech::parse_speech_capabilities(
        &serde_json::json!({"available":true, "configured":true, "ttsVoice":"alloy"}),
    );
    sp.cap_state = CapState::Loaded;
    sp.cap_error = true;
    let mut prefs = Preferences::default();
    prefs.fixture_server(serde_json::json!({"speech":{"ttsVoice":"nova"}}));
    let wake: Waker = Arc::new(|| {});
    sp.poll(&mut prefs, &wake, false);
    assert_eq!(sp.drafts.tts_voice.edit.text, "nova");
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn audit_prefs_voice_api_input_test_does_not_test_local_hex() {
    use crate::files::test_http::{Http, wait};
    use platform::speech::{
        DictationRoute, RecordedAudio, capture::mock_capture, mock_dictation_route,
    };
    use serde_json::json;

    let _mic = mock_capture(
        true,
        Some(Ok(RecordedAudio {
            bytes: vec![1, 2, 3],
            mime_type: "audio/webm".into(),
            filename: "fixture.webm".into(),
            canonical_wav: false,
        })),
    );
    let _route = mock_dictation_route(DictationRoute::HexReady);
    platform::block_on(async {
        let http = Http::new().await;
        let mut prefs = Preferences::default();
        prefs.backend = Some(http.backend.clone());
        let wake: Waker = Arc::new(|| {});
        let mut sp = Speech::default();
        sp.wake = Some(wake.clone());
        sp.device.fixture_hex_ready();
        sp.toggle_test_input(&prefs);
        assert!(matches!(sp.test_input, TestInputPhase::Idle));
        sp.cached_caps = codenomad_client::settings::speech::parse_speech_capabilities(
            &json!({"available":true, "configured":true, "supportsStt":true}),
        );
        sp.toggle_test_input(&prefs);
        sp.poll_tests(&prefs, &wake);
        sp.toggle_test_input(&prefs);
        sp.poll_tests(&prefs, &wake);
        let request = http.accept().await;
        assert!(request.header.starts_with("POST /api/speech/transcribe "));
        assert_eq!(request.body["audioBase64"], "AQID");
        request.reply(200, json!({"text":"test API"})).await;
        wait(async {
            while !sp.poll_tests(&prefs, &wake) {
                tokio::task::yield_now().await;
            }
        })
        .await;
        assert_eq!(sp.test_input_result.as_deref(), Some("test API"));
    });
}

#[test]
fn poll_tests_recovers_from_closed_recording_transcribing_and_playback_channels() {
    let prefs = Preferences::default();
    let wake: Waker = Arc::new(|| {});
    let mut sp = Speech::default();

    // 1. Closed capture events channel resets Recording -> Idle with transcribe error.
    let (_mic, event_tx, _stop_rx) = platform::speech::capture::mock_deferred_capture();
    let handle = platform::speech::start_capture(
        platform::speech::HEX_PCM_RATE,
        platform::speech::HEX_MAX_PCM_BYTES,
        wake.clone(),
    )
    .expect("deferred capture handle");
    sp.test_input = TestInputPhase::Recording {
        started: true,
        handle,
    };
    drop(event_tx);
    assert!(sp.poll_tests(&prefs, &wake));
    assert!(matches!(sp.test_input, TestInputPhase::Idle));
    assert_eq!(
        sp.test_input_error,
        Some("promptInput.voiceInput.error.transcribe")
    );

    // 2. Closed transcription reply channel resets Transcribing -> Idle (no stuck disabled button).
    let (cancel_tx, _cancel_rx) = bounded(1);
    let (reply_tx, reply_rx) = bounded(1);
    sp.test_input = TestInputPhase::Transcribing {
        cancel: cancel_tx,
        replies: reply_rx,
    };
    drop(reply_tx);
    assert!(sp.poll_tests(&prefs, &wake));
    assert!(matches!(sp.test_input, TestInputPhase::Idle));

    // 3. Closed TTS synthesis reply channel resets Generating -> Idle.
    let (cancel_tx, _cancel_rx) = bounded(1);
    let (synth_tx, synth_rx) = bounded(1);
    sp.test_playback = TestPlaybackPhase::Generating {
        cancel: cancel_tx,
        replies: synth_rx,
    };
    drop(synth_tx);
    assert!(sp.poll_tests(&prefs, &wake));
    assert!(matches!(sp.test_playback, TestPlaybackPhase::Idle));
}

#[test]
fn permission_error_key_uses_macos_specific_copy_only_on_macos() {
    let expected = if cfg!(target_os = "macos") {
        "promptInput.voiceInput.error.permissionDenied"
    } else {
        "promptInput.voiceInput.error.permission"
    };
    assert_eq!(permission_error_key(), expected);
}

#[test]
fn poll_tests_processes_buffered_finished_and_permission_denied_before_closed_channel() {
    let prefs = Preferences::default();
    let wake: Waker = Arc::new(|| {});
    let mut sp = Speech::default();

    // 1. Buffered Started + Finished(Err(PermissionDenied)) followed immediately by sender drop
    // must surface the permission error, never discard it for generic closed-channel recovery.
    {
        let (_mic, event_tx, _stop_rx) = platform::speech::capture::mock_deferred_capture();
        let handle = platform::speech::start_capture(
            platform::speech::HEX_PCM_RATE,
            platform::speech::HEX_MAX_PCM_BYTES,
            wake.clone(),
        )
        .expect("deferred capture handle");
        sp.test_input = TestInputPhase::Recording {
            started: false,
            handle,
        };
        event_tx
            .try_send(platform::speech::CaptureEvent::Started)
            .unwrap();
        event_tx
            .try_send(platform::speech::CaptureEvent::Finished(Err(
                platform::speech::CaptureError::PermissionDenied,
            )))
            .unwrap();
        drop(event_tx);
        assert!(sp.poll_tests(&prefs, &wake));
        assert!(matches!(sp.test_input, TestInputPhase::Idle));
        assert_eq!(sp.test_input_error, Some(permission_error_key()));
    }

    // 2. Buffered Finished(Err(Empty)) followed immediately by sender drop must report empty.
    {
        let (_mic, event_tx, _stop_rx) = platform::speech::capture::mock_deferred_capture();
        let handle = platform::speech::start_capture(
            platform::speech::HEX_PCM_RATE,
            platform::speech::HEX_MAX_PCM_BYTES,
            wake.clone(),
        )
        .expect("deferred capture handle");
        sp.test_input = TestInputPhase::Recording {
            started: true,
            handle,
        };
        event_tx
            .try_send(platform::speech::CaptureEvent::Finished(Err(
                platform::speech::CaptureError::Empty,
            )))
            .unwrap();
        drop(event_tx);
        assert!(sp.poll_tests(&prefs, &wake));
        assert!(matches!(sp.test_input, TestInputPhase::Idle));
        assert_eq!(sp.test_input_error, Some("settings.speech.testInput.empty"));
    }

    // 3. Buffered transcription result followed immediately by sender drop must be delivered.
    let (cancel_tx, _cancel_rx) = bounded(1);
    let (reply_tx, reply_rx) = bounded(1);
    sp.test_input = TestInputPhase::Transcribing {
        cancel: cancel_tx,
        replies: reply_rx,
    };
    reply_tx.try_send(Ok("hello world".into())).unwrap();
    drop(reply_tx);
    assert!(sp.poll_tests(&prefs, &wake));
    assert!(matches!(sp.test_input, TestInputPhase::Idle));
    assert_eq!(sp.test_input_result.as_deref(), Some("hello world"));
    assert_eq!(sp.test_input_error, None);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn engine_switch_stops_test_only_on_real_change_and_inactivation_stops_all_tests() {
    let mut prefs = Preferences::default();
    let wake: Waker = Arc::new(|| {});
    let mut sp = Speech::default();
    sp.device.loaded = true;
    sp.device.engine = device::DeviceEngine::Api;
    sp.device.hex_ready = false;

    let (_mic, _event_tx, stop_rx) = platform::speech::capture::mock_deferred_capture();
    let handle = platform::speech::start_capture(
        platform::speech::API_PCM_RATE,
        platform::speech::API_MAX_PCM_BYTES,
        wake.clone(),
    )
    .expect("deferred capture handle");
    sp.test_input = TestInputPhase::Recording {
        started: true,
        handle,
    };

    // Re-selecting the already active engine or selecting unready Hex must NOT stop the test.
    assert!(!sp.stop_test_for_engine_change(device::DeviceEngine::Api));
    assert!(matches!(sp.test_input, TestInputPhase::Recording { .. }));
    assert!(stop_rx.try_recv().is_err());

    assert!(!sp.stop_test_for_engine_change(device::DeviceEngine::Hex));
    assert!(matches!(sp.test_input, TestInputPhase::Recording { .. }));
    assert!(stop_rx.try_recv().is_err());

    sp.device.hex_ready = true;
    sp.device.reading = true;
    assert!(!sp.stop_test_for_engine_change(device::DeviceEngine::Hex));
    assert!(stop_rx.try_recv().is_err());

    // Switching to a ready, different engine stops the active test recording.
    sp.device.reading = false;
    assert!(sp.stop_test_for_engine_change(device::DeviceEngine::Hex));
    assert!(matches!(sp.test_input, TestInputPhase::Idle));
    assert_eq!(stop_rx.try_recv().ok(), Some(false));

    // Navigating away from the Voice section (active = false) stops active input & playback tests.
    drop(_mic);
    let (_mic, _event_tx, stop_rx) = platform::speech::capture::mock_deferred_capture();
    let handle = platform::speech::start_capture(
        platform::speech::API_PCM_RATE,
        platform::speech::API_MAX_PCM_BYTES,
        wake.clone(),
    )
    .expect("deferred capture handle");
    sp.test_input = TestInputPhase::Recording {
        started: true,
        handle,
    };
    let (play_cancel_tx, play_cancel_rx) = bounded(1);
    let (_synth_tx, synth_rx) = bounded(1);
    sp.test_playback = TestPlaybackPhase::Generating {
        cancel: play_cancel_tx,
        replies: synth_rx,
    };

    assert!(sp.poll(&mut prefs, &wake, false));
    assert!(matches!(sp.test_input, TestInputPhase::Idle));
    assert!(matches!(sp.test_playback, TestPlaybackPhase::Idle));
    assert_eq!(stop_rx.try_recv().ok(), Some(false));
    assert!(play_cancel_rx.is_closed());
}
