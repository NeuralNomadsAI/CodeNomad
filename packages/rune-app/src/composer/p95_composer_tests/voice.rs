use super::super::speech;
use super::{bound_runtime, click, has_state, help, node, press_key, rect, spawn_mock, wait_until};
use crate::strings::t;
use codenomad_client::{prompt_catalogue::Named, settings::speech::parse_speech_capabilities};
use rune::{Key, edit::TextEdit};
use rune_theme_codenomad::catalogue;
use serde_json::json;
use std::sync::{Arc, Mutex};

#[test]
fn voice_button_fits_four_selectors_on_desktop_and_mobile_and_reflects_real_capabilities() {
    // Keep microphone availability hermetically unavailable across both sections so
    // parallel dictation tests cannot flip `unavailable_reason` mid-assertion.
    let _mic_guard = crate::platform::speech::capture::mock_capture(false, None);
    for size in [(1600.0, 900.0), (1280.0, 800.0), (411.0, 914.0)] {
        let (mut rt, _rx) = bound_runtime("http://127.0.0.1:9/", size);
        rt.update(|s, _| {
            let mut backend =
                crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
            backend.workspace = "ws_1".into();
            backend.session = "ses_1".into();
            let mut agent = crate::agent::Ui::new(crate::agent::start(backend, Arc::new(|| {})));
            agent.known = true;
            agent.online = true;
            agent.fixture_ready();
            agent.current_agent = Some("build".into());
            agent.agents = vec![Named {
                id: "build".into(),
                name: "Build".into(),
                description: "Default coding agent".into(),
                primary: true,
                model: None,
            }];
            agent.current =
                Some(json!({"id": "claude-opus", "providerID": "anthropic", "variant": "high"}));
            agent.models = vec![crate::agent_api::Model {
                reference: json!({"id": "claude-opus", "providerID": "anthropic", "variant": "high"}),
                label: "anthropic · Claude Opus · high".into(),
                included: false,
                limit: None,
            }];
            s.agent = Some(agent);
            s.composer.voice.fixture_capabilities(
                parse_speech_capabilities(&json!({
                    "available": true,
                    "configured": true,
                    "provider": "openai",
                    "supportsStt": true,
                    "supportsTts": true,
                    "sttConfigured": true,
                    "ttsConfigured": true,
                    "supportsStreamingTts": true,
                    "supportsSeparateProviders": true,
                    "separateProviders": false
                }))
                .expect("parsed speech capabilities"),
            );
        });
        rt.frame(0.02);

        // SH20: when dictation mode is inactive, the footer hides the microphone button (matching Solid).
        assert!(
            rt.find("composer-voice").is_none(),
            "SH20 voice button must stay hidden in composer footer when dictation mode is inactive at {size:?}"
        );

        // When dictation mode IS active, all controls still fit on one row without overflow.
        rt.update(|s, _| s.composer.voice.mode = speech::Mode::Dictation);
        rt.frame(0.02);

        let footer = rect(&rt, "composer-footer");
        let agent = rect(&rt, "composer-agent-selector");
        let model = rect(&rt, "composer-model-selector");
        let thinking = rect(&rt, "composer-thinking-selector");
        let voice = rect(&rt, "composer-voice");
        let more = rect(&rt, "composer-more:trigger");
        let stop = rect(&rt, "composer-stop");
        let send_r = rect(&rt, "send");

        assert!(
            agent[0] < model[0]
                && model[0] < thinking[0]
                && thinking[0] + thinking[2] <= voice[0] + 1.5
                && voice[0] + voice[2] <= more[0] + 1.5
                && more[0] + more[2] <= stop[0] + 1.5
                && stop[0] + stop[2] <= send_r[0] + 1.5
                && send_r[0] + send_r[2] <= footer[0] + footer[2] + 1.0,
            "footer controls must fit on one row without overflow at {size:?}: footer={footer:?}, agent={agent:?}, model={model:?}, thinking={thinking:?}, voice={voice:?}, more={more:?}, stop={stop:?}, send={send_r:?}"
        );
        assert!(
            voice[2] >= 26.0 && voice[3] >= 26.0,
            "voice button size at {size:?}: {voice:?}"
        );
    }

    // Real HTTP capabilities read transitions to honest device-unavailable state when no mic exists.
    let mock = spawn_mock(4, |req, _| {
        if req.contains("/api/speech/capabilities") {
            return (
                200,
                json!({
                    "available": true,
                    "configured": true,
                    "provider": "openai",
                    "supportsStt": true,
                    "supportsTts": true,
                    "sttConfigured": true,
                    "ttsConfigured": true,
                    "supportsStreamingTts": true,
                    "supportsSeparateProviders": true,
                    "separateProviders": false
                })
                .to_string(),
            );
        }
        (404, "{}".into())
    });
    let (mut rt, _rx) = bound_runtime(&mock.base, (1280.0, 800.0));
    wait_until(&mut rt, |s| {
        speech::unavailable_reason_key(s) == "voice.command.device"
    });
    rt.update(|s, _| s.composer.voice.mode = speech::Mode::Dictation);
    rt.frame(0.02);

    let tree = rt.accessibility_json();
    let voice_node = node(&tree, "composer-voice").expect("voice node");
    assert_eq!(voice_node["role"], "button");
    assert!(has_state(voice_node, "disabled"));
    let expected_help = catalogue::format(
        crate::strings::locale(),
        "voice.command.unavailable",
        &[
            ("action", t("promptInput.voiceInput.dictate")),
            ("reason", t("voice.command.device")),
        ],
    );
    assert_eq!(
        help(&rt, "composer-voice").as_deref(),
        Some(expected_help.as_str())
    );

    // Shell mode reports composerUnavailable honestly.
    rt.update(|s, _| s.composer.shell_mode = true);
    rt.frame(0.02);
    assert_eq!(
        speech::unavailable_reason_key(&rt.state),
        "voice.command.composerUnavailable"
    );
}

#[test]
fn composer_dictation_records_transcribes_and_inserts_into_draft_and_assistant_tts_toggles() {
    use crate::platform::speech::{
        capture::{RecordedAudio, mock_capture},
        playback::mock_playback,
    };

    let wav = crate::platform::speech::wav::encode_mono_s16le_wav(&[0u8; 64]).unwrap();
    let _mic_guard = mock_capture(
        true,
        Some(Ok(RecordedAudio {
            bytes: wav.clone(),
            mime_type: "audio/wav".into(),
            filename: "prompt-input.wav".into(),
            canonical_wav: true,
        })),
    );
    let _playback_guard = mock_playback(true);

    let tts_hits = Arc::new(Mutex::new(0usize));
    let tts_hits_c = Arc::clone(&tts_hits);
    let mock = spawn_mock(8, move |req, _| {
        if req.contains("/api/speech/capabilities") {
            return (
                200,
                json!({
                    "available": true,
                    "configured": true,
                    "provider": "openai-compatible",
                    "supportsStt": true,
                    "supportsTts": true,
                    "sttConfigured": true,
                    "ttsConfigured": true,
                    "supportsStreamingTts": true,
                    "separateProviders": false
                })
                .to_string(),
            );
        }
        if req.contains("/api/speech/transcribe") {
            return (
                200,
                json!({ "text": "hello from voice", "durationMs": 250 }).to_string(),
            );
        }
        if req.contains("/api/speech/synthesize/stream") {
            *tts_hits_c.lock().unwrap() += 1;
            return (200, "RIFFfakewavpayload".into());
        }
        (404, "{}".into())
    });

    let (mut rt, _rx) = bound_runtime(&mock.base, (1280.0, 800.0));
    rt.update(|s, _| {
        s.draft = TextEdit::new("Existing");
        s.draft.set_selection(8, 8);
        s.messages.push(crate::history::Row::from(crate::Message {
            id: "msg_a1".into(),
            role: "assistant".into(),
            completed: true,
            body: "Read this answer aloud.".into(),
            usage: None,
            parts: Vec::new(),
        }));
    });
    wait_until(&mut rt, |s| speech::unavailable_reason(s).is_none());
    rt.frame(0.02);

    assert!(
        rt.find("composer-voice").is_none(),
        "voice button must stay hidden in composer footer at rest even when dictation is ready"
    );
    assert!(
        rt.find("composer-conversation").is_none(),
        "conversation button must stay hidden in composer footer at rest"
    );
    rt.update(|s, _| {
        crate::settings::fixture_settings(s, json!({ "showPromptVoiceInput": false }));
    });
    rt.frame(0.02);
    assert_eq!(
        speech::unavailable_reason_key(&rt.state),
        "voice.command.off"
    );
    assert!(
        rt.find("composer-voice").is_none(),
        "voice button must stay hidden at rest when showPromptVoiceInput is false"
    );
    rt.update(|s, _| {
        crate::settings::fixture_settings(s, json!({ "showPromptVoiceInput": true }));
    });
    rt.frame(0.02);

    click(&mut rt, "composer-more:trigger");
    let menu_tree = rt.accessibility_json();
    let voice_item = node(&menu_tree, "composer-more:item:voice").expect("voice menu item");
    assert!(!has_state(voice_item, "disabled"));
    click(&mut rt, "composer-more:item:voice");
    assert!(!rt.state.composer.voice.is_recording());
    click(&mut rt, "composer-more:trigger");
    let menu = rt.accessibility_json();
    assert!(!has_state(
        node(&menu, "composer-more:item:conversation").unwrap(),
        "disabled"
    ));
    assert!(node(&menu, "composer-more:item:voice-cancel").is_none());
    press_key(&mut rt, Key::Escape);
    let (vx, vy) = rt.find("composer-voice").expect("voice button");
    rt.pointer_down(vx, vy);
    rt.frame(0.02);
    assert!(rt.state.composer.voice.is_recording());
    // While recording (`!idle`), the Stop mic control remains mounted even if showPromptVoiceInput turns off.
    rt.update(|s, _| {
        crate::settings::fixture_settings(s, json!({ "showPromptVoiceInput": false }));
    });
    rt.frame(0.02);
    assert!(
        rt.find("composer-voice").is_some(),
        "voice button must remain mounted while recording even when showPromptVoiceInput is false"
    );
    rt.update(|s, _| speech::age_hold_for_test(s));
    rt.pointer_up(vx, vy);
    rt.frame(0.02);
    wait_until(&mut rt, |s| s.draft.text == "Existing hello from voice");
    assert!(!rt.state.composer.voice.is_recording());
    assert!(!rt.state.composer.voice.is_transcribing());
    rt.frame(0.02);
    assert!(
        rt.find("composer-voice").is_some(),
        "dictation stays selected after transcription"
    );

    // 2. Completed assistant message exposes Speak button, fetches synthesize/stream, and toggles stop.
    rt.frame(0.02);
    assert!(rt.find("speak-message-msg_a1").is_some());
    click(&mut rt, "speak-message-msg_a1");
    wait_until(&mut rt, |s| {
        s.transcript_display.messages.speech.state_for("msg_a1")
            == crate::chat::speech::MessagePlaybackState::Playing
    });
    assert_eq!(*tts_hits.lock().unwrap(), 1);
    click(&mut rt, "speak-message-msg_a1");
    assert_eq!(
        rt.state
            .transcript_display
            .messages
            .speech
            .state_for("msg_a1"),
        crate::chat::speech::MessagePlaybackState::Idle
    );
}

#[test]
fn voice_modes_are_mutually_exclusive_and_control_footer_button_visibility() {
    use crate::platform::speech::{capture::mock_capture, live_audio, playback::mock_playback};
    use codenomad_client::{
        bounded,
        live_voice::{LiveVoiceEngine, LiveVoiceEvent, LiveVoiceSocket},
        settings::speech::VoiceConversationEngine,
    };

    let _capture_guard = mock_capture(true, None);
    let _playback_guard = mock_playback(true);
    let (_live_audio_guard, _mock_audio) = live_audio::test_mock::install_mock();

    let (mut rt, _rx) = bound_runtime("http://127.0.0.1:9", (1280.0, 800.0));
    rt.update(|s, _| {
        let backend = s.composer.picker.backend().cloned().expect("backend");
        s.composer.voice.fixture_capabilities_for_backend(
            &backend,
            parse_speech_capabilities(&json!({
                "available": true,
                "configured": true,
                "provider": "openai",
                "supportsStt": true,
                "supportsTts": true,
                "sttConfigured": true,
                "ttsConfigured": true,
                "supportsStreamingTts": true,
                "supportsSeparateProviders": true,
                "separateProviders": false
            }))
            .expect("speech capabilities"),
        );
        s.composer
            .live_voice
            .fixture_engine(VoiceConversationEngine::Classic);
    });
    rt.frame(0.02);

    // Off: neither footer button is shown.
    assert!(rt.find("composer-voice").is_none());
    assert!(rt.find("composer-conversation").is_none());

    // Selecting Conversation mode shows only the conversation button without starting it.
    click(&mut rt, "composer-more:trigger");
    click(&mut rt, "composer-more:item:conversation");
    assert!(rt.find("composer-conversation").is_some());
    assert!(rt.find("composer-voice").is_none());
    assert!(!crate::chat::speech::is_conversation_mode(&rt.state));

    // Clicking the conversation footer button starts and stops classic conversation while keeping the button.
    click(&mut rt, "composer-conversation");
    assert!(crate::chat::speech::is_conversation_mode(&rt.state));
    click(&mut rt, "composer-conversation");
    assert!(!crate::chat::speech::is_conversation_mode(&rt.state));
    assert!(rt.find("composer-conversation").is_some());

    // Re-open conversation, then switch to Dictation mode: conversation stops and button swaps to mic.
    click(&mut rt, "composer-conversation");
    assert!(crate::chat::speech::is_conversation_mode(&rt.state));
    click(&mut rt, "composer-more:trigger");
    let menu = rt.accessibility_json();
    assert!(!has_state(
        node(&menu, "composer-more:item:voice").expect("voice item"),
        "disabled"
    ));
    click(&mut rt, "composer-more:item:voice");
    assert!(!crate::chat::speech::is_conversation_mode(&rt.state));
    assert!(rt.find("composer-voice").is_some());
    assert!(rt.find("composer-conversation").is_none());

    // In Dictation mode (even while recording), Conversation stays clickable and toggles directly to Conversation,
    // stopping dictation cleanly; unchecking Conversation returns to Off.
    let (vx, vy) = rt.find("composer-voice").expect("voice button");
    rt.pointer_down(vx, vy);
    rt.frame(0.02);
    assert!(rt.state.composer.voice.is_recording());
    click(&mut rt, "composer-more:trigger");
    let menu = rt.accessibility_json();
    assert!(!has_state(
        node(&menu, "composer-more:item:conversation").expect("conversation item"),
        "disabled"
    ));
    click(&mut rt, "composer-more:item:conversation");
    assert!(!rt.state.composer.voice.is_recording());
    assert!(rt.find("composer-conversation").is_some());
    assert!(rt.find("composer-voice").is_none());
    click(&mut rt, "composer-more:trigger");
    click(&mut rt, "composer-more:item:conversation");
    assert!(rt.find("composer-voice").is_none());
    assert!(rt.find("composer-conversation").is_none());

    // Live Voice conversation open -> draggable inside window, and switching to Dictation dismisses it.
    let (_ev_tx, ev_rx) = bounded::<LiveVoiceEvent>(8);
    rt.update(|s, _| {
        s.composer.voice.mode = speech::Mode::Conversation;
        s.composer
            .live_voice
            .fixture_engine(VoiceConversationEngine::OpenAiRealtime);
        let (out_tx, _out_rx) = bounded::<String>(8);
        let sock = LiveVoiceSocket::from_test_channels(ev_rx, out_tx);
        let handle = live_audio::start_live_audio(24_000, 24_000, true, Arc::new(|| {}))
            .expect("mock live audio");
        super::super::live_voice::start_live_with_test_socket(
            s,
            LiveVoiceEngine::OpenAiRealtime,
            sock,
            handle,
        );
    });
    rt.frame(0.02);
    assert!(rt.state.composer.live_voice.is_running());

    let before = rect(&rt, "live-voice-conversation");
    let handle = rect(&rt, "live-voice-drag");
    let sx = handle[0] + handle[2] * 0.5;
    let sy = handle[1] + handle[3] * 0.5;
    rt.pointer_down(sx, sy);
    rt.pointer_move(sx - 180.0, sy + 120.0);
    rt.pointer_up(sx - 180.0, sy + 120.0);
    rt.frame(0.02);
    let moved = rect(&rt, "live-voice-conversation");
    assert!(
        (moved[0] - (before[0] - 180.0)).abs() < 4.0
            && (moved[1] - (before[1] + 120.0)).abs() < 4.0,
        "live voice window must follow drag: before={before:?}, moved={moved:?}"
    );
    // Dragging past window edges clamps strictly inside the window.
    let handle = rect(&rt, "live-voice-drag");
    let sx = handle[0] + handle[2] * 0.5;
    let sy = handle[1] + handle[3] * 0.5;
    rt.pointer_down(sx, sy);
    rt.pointer_move(sx - 2000.0, sy - 2000.0);
    rt.pointer_up(sx - 2000.0, sy - 2000.0);
    rt.frame(0.02);
    let clamped = rect(&rt, "live-voice-conversation");
    assert!(
        clamped[0] >= 12.0 && clamped[1] >= 12.0,
        "live voice window must clamp inside window bounds: {clamped:?}"
    );

    click(&mut rt, "composer-more:trigger");
    click(&mut rt, "composer-more:item:voice");
    assert!(!rt.state.composer.live_voice.is_running());
    assert!(!rt.state.composer.live_voice.is_open());
    assert!(rt.find("composer-voice").is_some());
    assert!(rt.find("composer-conversation").is_none());
}
