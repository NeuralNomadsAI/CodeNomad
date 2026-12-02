//! Unit tests for Live Voice Conversation UI, barge-in, `send_to_agent`, Classic Conversation Mode,
//! and desktop Hex/API dictation routing.
use std::sync::{Arc, atomic::Ordering};

use codenomad_client::{
    bounded,
    live_voice::{
        LiveVoiceCloseReason, LiveVoiceEngine, LiveVoiceEvent, LiveVoiceServerMessage,
        LiveVoiceSocket, LiveVoiceTool, LiveVoiceTranscriptRole,
    },
    settings::speech::{VoiceConversationEngine, parse_speech_capabilities},
};
use rune::{Env, Runtime};
use serde_json::{Value, json};

use crate::{
    Message, Phase, State,
    composer::{
        live_voice::{self, LivePhase, TranscriptRole},
        speech,
    },
    platform::speech::{
        DictationRoute, capture::mock_capture, live_audio, mock_dictation_route,
        playback::mock_playback,
    },
    transport::Command,
};

fn ready_state() -> (State, codenomad_client::Receiver<Command>) {
    let mut s = crate::init();
    let (cmd_tx, cmd_rx) = bounded(16);
    s.phase = Phase::Ready;
    s.chat_title = "Voice test session".into();
    s.commands = Some(cmd_tx);
    let mut backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.workspace = "ws_1".into();
    backend.session = "ses_1".into();
    s.composer.picker.bind(backend.clone());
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
            "ttsFormats": ["mp3", "wav"],
            "streamingTtsFormats": ["mp3", "wav"],
            "voiceConversation": {
                "geminiLive": { "configured": true },
                "openaiRealtime": { "configured": true }
            },
            "desktopVoiceConversationEngine": true
        }))
        .unwrap(),
    );
    (s, cmd_rx)
}

#[test]
fn dictation_routing_respects_hex_ready_hex_not_ready_and_preference_unavailable() {
    let (s, _rx) = ready_state();
    let _mic = mock_capture(true, None);

    {
        let _route = mock_dictation_route(DictationRoute::HexReady);
        assert_eq!(speech::unavailable_reason(&s), None);
    }
    {
        let _route = mock_dictation_route(DictationRoute::HexNotReady);
        assert_eq!(
            speech::unavailable_reason(&s),
            Some("voice.command.setupDictation")
        );
    }
    {
        let _route = mock_dictation_route(DictationRoute::PreferenceUnavailable);
        assert_eq!(
            speech::unavailable_reason(&s),
            Some("voice.command.setupDictation")
        );
    }
}

#[test]
fn live_voice_streams_audio_handles_barge_in_transcript_and_send_to_agent() {
    let (mut s, cmd_rx) = ready_state();
    let _mic = mock_capture(true, None);
    let _pb = mock_playback(true);
    let (_audio_guard, mock_audio) = live_audio::test_mock::install_mock();

    s.composer
        .live_voice
        .fixture_engine(VoiceConversationEngine::OpenAiRealtime);

    // Without consent yet, toggling opens the consent dialog.
    live_voice::toggle_conversation(&mut s);
    assert_eq!(
        s.composer.live_voice.phase(),
        LivePhase::Consent(LiveVoiceEngine::OpenAiRealtime)
    );

    let (ev_tx, ev_rx) = bounded::<LiveVoiceEvent>(32);
    let (out_tx, out_rx) = bounded::<String>(32);
    let sock = LiveVoiceSocket::from_test_channels(ev_rx, out_tx);
    let handle = live_audio::start_live_audio(24_000, 24_000, true, Arc::new(|| {}))
        .expect("mock live audio");

    live_voice::start_live_with_test_socket(&mut s, LiveVoiceEngine::OpenAiRealtime, sock, handle);
    let mut rt = Runtime::new(s, crate::view, (1100.0, 760.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    rt.frame(0.02);

    // Dock renders immediately in Connecting state.
    assert!(rt.find("live-voice-conversation").is_some());
    assert!(rt.find("live-voice-stop").is_some());

    // Socket connects -> client sends Start with session context.
    ev_tx.try_send(LiveVoiceEvent::Connected).unwrap();
    rt.frame(0.02);
    let start_msg: Value = serde_json::from_str(&out_rx.recv_blocking().unwrap()).unwrap();
    assert_eq!(start_msg["type"], "start");
    assert_eq!(start_msg["context"]["title"], "Voice test session");

    // Server sends Ready + Activity -> transitions to Live and stays live on Activity.
    ev_tx
        .try_send(LiveVoiceEvent::Message(LiveVoiceServerMessage::Ready {
            input_rate: 24_000,
            output_rate: 24_000,
        }))
        .unwrap();
    ev_tx
        .try_send(LiveVoiceEvent::Message(LiveVoiceServerMessage::Activity))
        .unwrap();
    rt.frame(0.02);
    assert_eq!(
        rt.state.composer.live_voice.phase(),
        LivePhase::Live(LiveVoiceEngine::OpenAiRealtime)
    );

    // Server sends Thinking + assistant Audio (4800 bytes = 100ms at 24kHz PCM16) + Transcript.
    // Simulate hardware having actually played only 2400 bytes (50ms) before barge-in.
    let big_pcm =
        base64::Engine::encode(&base64::engine::general_purpose::STANDARD, vec![0u8; 4800]);
    ev_tx
        .try_send(LiveVoiceEvent::Message(LiveVoiceServerMessage::Thinking {
            response_id: Some("resp_1".into()),
        }))
        .unwrap();
    ev_tx
        .try_send(LiveVoiceEvent::Message(LiveVoiceServerMessage::Audio {
            pcm: big_pcm,
            item_id: Some("item_1".into()),
            content_index: Some(0),
        }))
        .unwrap();
    ev_tx
        .try_send(LiveVoiceEvent::Message(
            LiveVoiceServerMessage::Transcript {
                role: LiveVoiceTranscriptRole::Assistant,
                text: "Hello from live voice".into(),
                finalized: true,
                item_id: Some("item_1".into()),
                replace: false,
            },
        ))
        .unwrap();
    rt.frame(0.02);
    assert_eq!(rt.state.composer.live_voice.transcript().len(), 1);
    assert_eq!(
        rt.state.composer.live_voice.transcript()[0].text,
        "Hello from live voice"
    );

    // Loud mic audio alone MUST NOT self-interrupt on speakers (echo protection);
    // explicit Interrupt flushes playback and truncates to actually-played ms (50ms, not 100ms).
    mock_audio
        .event_tx
        .try_send(live_audio::LiveAudioEvent::PlaybackChanged(true))
        .unwrap();
    mock_audio.played_bytes.store(2400, Ordering::Release);
    mock_audio
        .event_tx
        .try_send(live_audio::LiveAudioEvent::InputPcm {
            pcm_base64: "AAAA".into(),
            rms: 0.45,
        })
        .unwrap();
    rt.frame(0.02);
    assert_eq!(
        mock_audio.flush_count.load(Ordering::Acquire),
        0,
        "local mic energy alone must not self-interrupt playback"
    );

    rt.update(|s, _| live_voice::interrupt(s));
    rt.frame(0.02);

    let mut saw_interrupt = false;
    let mut truncate_ms: Option<u64> = None;
    while let Ok(raw) = out_rx.try_recv() {
        let msg: Value = serde_json::from_str(&raw).unwrap();
        if msg["type"] == "interrupt" && msg["responseId"] == "resp_1" {
            saw_interrupt = true;
        }
        if msg["type"] == "truncate" && msg["itemId"] == "item_1" {
            truncate_ms = msg["audioEndMs"].as_u64();
        }
    }
    assert!(
        saw_interrupt,
        "barge-in must emit interrupt for active response"
    );
    assert_eq!(
        truncate_ms,
        Some(50),
        "OpenAI truncate must use actually played bytes (50 ms), not received bytes (100 ms)"
    );
    assert!(
        mock_audio.flush_count.load(Ordering::Acquire) >= 1,
        "barge-in must immediately flush playback audio"
    );
    assert!(
        rt.state
            .composer
            .live_voice
            .transcript()
            .iter()
            .any(|r| r.role == TranscriptRole::Interrupted)
    );

    // Tool call `send_to_agent` dispatches a Prompt command and appends a Sent row.
    ev_tx
        .try_send(LiveVoiceEvent::Message(LiveVoiceServerMessage::ToolCall {
            id: "call_1".into(),
            response_id: Some("resp_2".into()),
            tool: LiveVoiceTool::SendToAgent {
                text: "Run cargo test".into(),
            },
        }))
        .unwrap();
    rt.frame(0.02);

    let Command::Prompt(prompt) = cmd_rx.try_recv().expect("dispatched prompt") else {
        panic!("expected Command::Prompt");
    };
    assert_eq!(prompt.text, "Run cargo test");
    let tool_res: Value = serde_json::from_str(&out_rx.recv_blocking().unwrap()).unwrap();
    assert_eq!(tool_res["type"], "tool-result");
    assert_eq!(tool_res["id"], "call_1");
    assert!(tool_res["output"].as_str().unwrap().contains("submitted"));
    assert!(
        rt.state
            .composer
            .live_voice
            .transcript()
            .iter()
            .any(|r| r.role == TranscriptRole::Sent)
    );

    // Server close transitions to Ended state and retains the dock until dismissed.
    ev_tx
        .try_send(LiveVoiceEvent::Closed(LiveVoiceCloseReason::Stopped))
        .unwrap();
    rt.frame(0.02);
    assert!(matches!(
        rt.state.composer.live_voice.phase(),
        LivePhase::Ended(LiveVoiceEngine::OpenAiRealtime, _)
    ));
    assert!(rt.find("live-voice-conversation").is_some());
}

#[test]
fn openai_server_barge_in_truncates_at_played_ms_and_get_recent_errors_excludes_tool_errors() {
    let (mut s, _cmd_rx) = ready_state();
    let (_audio_guard, mock_audio) = live_audio::test_mock::install_mock();
    let mut backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.workspace = "ws_1".into();
    backend.session = "ses_barge_and_errors".into();
    backend.clear_session_errors();
    backend.set_session_retry(Some("Upstream rate limit".into()));
    backend.record_message_error("asst_err", "Provider authentication failed".into());
    s.composer.picker.bind(backend.clone());
    // Add an assistant row with a tool-part error (must be ignored) plus an assistant row with a
    // recorded message-level error.
    let tool_parts = codenomad_client::content::decode(&json!({
        "type": "assistant",
        "content": [{
            "type": "tool",
            "id": "call_shell",
            "name": "shell",
            "state": {
                "status": "error",
                "input": { "command": "false" },
                "error": { "message": "command exited with status 1" }
            }
        }]
    }))
    .unwrap();
    s.messages.push(
        Message {
            id: "asst_tool_only".into(),
            role: "assistant".into(),
            completed: true,
            body: String::new(),
            usage: None,
            parts: tool_parts,
        }
        .into(),
    );
    s.messages.push(
        Message {
            id: "asst_err".into(),
            role: "assistant".into(),
            completed: true,
            body: String::new(),
            usage: None,
            parts: Vec::new(),
        }
        .into(),
    );

    let (ev_tx, ev_rx) = bounded(32);
    let (out_tx, out_rx) = bounded(32);
    let sock = LiveVoiceSocket::from_test_channels(ev_rx, out_tx);
    let handle = live_audio::start_live_audio(24_000, 24_000, true, Arc::new(|| {}))
        .expect("mock live audio");
    live_voice::start_live_with_test_socket(&mut s, LiveVoiceEngine::OpenAiRealtime, sock, handle);
    let mut rt = Runtime::new(s, crate::view, (1100.0, 760.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    rt.frame(0.02);

    ev_tx
        .try_send(LiveVoiceEvent::Message(LiveVoiceServerMessage::Ready {
            input_rate: 24_000,
            output_rate: 24_000,
        }))
        .unwrap();
    // Idle Interrupted on OpenAI Realtime must be ignored (no truncate, no marker).
    ev_tx
        .try_send(LiveVoiceEvent::Message(LiveVoiceServerMessage::Interrupted))
        .unwrap();
    rt.frame(0.02);
    assert!(out_rx.try_recv().is_err());
    assert!(rt.state.composer.live_voice.transcript().is_empty());

    // Start speaking response, receive 100 ms (4800 bytes), play 35 ms (1680 bytes), then server interrupts.
    ev_tx
        .try_send(LiveVoiceEvent::Message(LiveVoiceServerMessage::Thinking {
            response_id: Some("resp_srv".into()),
        }))
        .unwrap();
    ev_tx
        .try_send(LiveVoiceEvent::Message(LiveVoiceServerMessage::Audio {
            pcm: base64::Engine::encode(
                &base64::engine::general_purpose::STANDARD,
                vec![0u8; 4800],
            ),
            item_id: Some("item_srv".into()),
            content_index: Some(0),
        }))
        .unwrap();
    rt.frame(0.02);
    mock_audio
        .event_tx
        .try_send(live_audio::LiveAudioEvent::PlaybackChanged(true))
        .unwrap();
    mock_audio.played_bytes.store(1680, Ordering::Release);
    rt.frame(0.02);

    ev_tx
        .try_send(LiveVoiceEvent::Message(LiveVoiceServerMessage::Interrupted))
        .unwrap();
    rt.frame(0.02);

    let mut saw_interrupt = false;
    let mut truncate_ms: Option<u64> = None;
    while let Ok(raw) = out_rx.try_recv() {
        let msg: Value = serde_json::from_str(&raw).unwrap();
        if msg["type"] == "interrupt" {
            saw_interrupt = true;
        }
        if msg["type"] == "truncate" && msg["itemId"] == "item_srv" {
            truncate_ms = msg["audioEndMs"].as_u64();
        }
    }
    assert!(
        !saw_interrupt,
        "server-initiated OpenAI barge-in must not send client interrupt"
    );
    assert_eq!(
        truncate_ms,
        Some(35),
        "server-initiated OpenAI barge-in must send truncate at actually played ms (35 ms)"
    );
    assert!(
        mock_audio.flush_count.load(Ordering::Acquire) >= 1,
        "server-initiated barge-in must flush playback audio"
    );

    // Tool call `get_recent_errors` must return session retry + message error, NEVER tool-part error.
    ev_tx
        .try_send(LiveVoiceEvent::Message(LiveVoiceServerMessage::ToolCall {
            id: "call_errs".into(),
            response_id: Some("resp_next".into()),
            tool: LiveVoiceTool::GetRecentErrors,
        }))
        .unwrap();
    rt.frame(0.02);

    let tool_res: Value = serde_json::from_str(&out_rx.recv_blocking().unwrap()).unwrap();
    assert_eq!(tool_res["type"], "tool-result");
    assert_eq!(tool_res["id"], "call_errs");
    let parsed_output: Value = serde_json::from_str(tool_res["output"].as_str().unwrap()).unwrap();
    let errs: Vec<&str> = parsed_output["errors"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert_eq!(
        errs,
        vec!["Upstream rate limit", "Provider authentication failed"]
    );
    assert!(
        !errs.iter().any(|e| e.contains("command exited")),
        "tool-part errors must never appear in get_recent_errors"
    );
    backend.clear_session_errors();
}

#[test]
fn classic_conversation_mode_auto_speaks_new_replies_and_exposes_pause_and_stop() {
    let (mut s, _rx) = ready_state();
    let _pb = mock_playback(true);
    s.composer
        .live_voice
        .fixture_engine(VoiceConversationEngine::Classic);
    // Pre-existing completed assistant message must NOT be auto-spoken on enable.
    s.messages.push(
        Message {
            id: "old_1".into(),
            role: "assistant".into(),
            completed: true,
            body: "Old message".into(),
            usage: None,
            parts: Vec::new(),
        }
        .into(),
    );

    let mut rt = Runtime::new(s, crate::view, (1100.0, 760.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    rt.frame(0.02);

    rt.update(|s, _| {
        assert!(crate::chat::speech::toggle_conversation_mode(s));
    });
    rt.frame(0.02);

    assert!(crate::chat::speech::is_conversation_mode(&rt.state));
    assert!(rt.find("classic-conversation-bar").is_some());
    assert!(rt.find("classic-conversation-pause").is_some());
    assert!(rt.find("classic-conversation-stop").is_some());
    assert!(
        !rt.state
            .transcript_display
            .messages
            .speech
            .has_active_or_queued(),
        "historical assistant messages must not be spoken when toggling conversation mode on"
    );

    // Pause keeps conversation mode active while holding queue dispatch.
    rt.update(|s, _| crate::chat::speech::toggle_conversation_pause(s));
    rt.frame(0.02);
    assert!(
        rt.state
            .transcript_display
            .messages
            .speech
            .conversation_paused
    );

    // Plain assistant reply without a leading ```spoken block MUST NOT be queued.
    rt.update(|s, _| {
        s.messages.push(
            Message {
                id: "plain_1".into(),
                role: "assistant".into(),
                completed: true,
                body: "Long technical reply without a spoken block.".into(),
                usage: None,
                parts: Vec::new(),
            }
            .into(),
        );
    });
    rt.frame(0.02);
    assert!(
        !rt.state
            .transcript_display
            .messages
            .speech
            .has_active_or_queued(),
        "assistant replies without a leading spoken block must not be auto-spoken"
    );

    // New completed assistant message with a leading ```spoken block queues cleanly.
    rt.update(|s, _| {
        s.messages.push(
            Message {
                id: "new_1".into(),
                role: "assistant".into(),
                completed: true,
                body: "```spoken\nReady for review.\n```\nFull details.".into(),
                usage: None,
                parts: Vec::new(),
            }
            .into(),
        );
    });
    rt.frame(0.02);
    assert!(
        rt.state
            .transcript_display
            .messages
            .speech
            .has_active_or_queued()
    );

    // Stop clears active & queued playback without disabling conversation mode.
    rt.update(|s, _| {
        crate::chat::speech::stop(s);
    });
    rt.frame(0.02);
    assert!(crate::chat::speech::is_conversation_mode(&rt.state));
    assert!(
        !rt.state
            .transcript_display
            .messages
            .speech
            .has_active_or_queued()
    );
}

#[test]
fn unavailable_voice_modes_keep_setup_path_reachable_and_show_reason() {
    let (mut s, _rx) = ready_state();
    let _mic = mock_capture(true, None);
    let _pb = mock_playback(false);
    let backend = s.composer.picker.backend().cloned().unwrap();
    s.composer.voice.fixture_capabilities_for_backend(
        &backend,
        parse_speech_capabilities(&json!({
            "available": true,
            "configured": false,
            "provider": "openai",
            "supportsStt": true,
            "supportsTts": true,
            "sttConfigured": false,
            "ttsConfigured": false,
            "supportsStreamingTts": false,
            "voiceConversation": {
                "geminiLive": { "configured": false },
                "openaiRealtime": { "configured": false }
            },
            "desktopVoiceConversationEngine": true
        }))
        .unwrap(),
    );
    s.composer
        .live_voice
        .fixture_engine(VoiceConversationEngine::GeminiLive);

    let mut rt = Runtime::new(s, crate::view, (1100.0, 760.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    rt.frame(0.02);

    // Open More actions: mode checkboxes remain selectable, expose unavailability reasons,
    // and offer a reachable Voice settings entry.
    let (mx, my) = rt.find("composer-more:trigger").expect("more trigger");
    rt.pointer_down(mx, my);
    rt.pointer_up(mx, my);
    rt.frame(0.02);
    rt.frame(0.02);
    assert!(
        rt.find("composer-more:item:voice").is_some(),
        "dictation mode item must stay selectable"
    );
    assert!(
        rt.find("composer-more:item:conversation").is_some(),
        "conversation mode item must stay selectable"
    );
    assert!(
        rt.find("composer-more:item:voice-settings").is_some(),
        "Voice settings shortcut must appear in More menu when setup can resolve unavailability"
    );

    // Selecting Dictation still toggles the mode independently and reveals a focusable
    // footer button that leads to Voice settings instead of a dead disabled control.
    let (dx, dy) = rt.find("composer-more:item:voice").expect("dictation item");
    rt.pointer_down(dx, dy);
    rt.pointer_up(dx, dy);
    rt.frame(0.02);
    rt.frame(0.02);
    assert_eq!(rt.state.composer.voice.mode, speech::Mode::Dictation);
    let voice_el = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("composer-voice"))
        .expect("composer-voice button");
    assert!(
        voice_el.focusable,
        "setup-resolvable unavailable dictation button must stay focusable/actionable"
    );
}

#[test]
fn consent_dialog_stays_scrollable_with_visible_actions_on_short_viewport_and_restores_focus() {
    let (mut s, _rx) = ready_state();
    let _mic = mock_capture(true, None);
    let _pb = mock_playback(true);
    let (_audio_guard, _mock_audio) = live_audio::test_mock::install_mock();
    let backend = s.composer.picker.backend().unwrap().clone();
    s.composer.voice.mode = speech::Mode::Conversation;
    s.composer
        .live_voice
        .fixture_engine_for_backend(&backend, VoiceConversationEngine::OpenAiRealtime);

    let mut rt = Runtime::new(s, crate::view, (480.0, 260.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    rt.frame(0.02);
    rt.frame(0.02);

    // Activate Conversation footer button via keyboard to open consent dialog.
    rt.update(|_, tx| tx.focus("composer-conversation", true));
    rt.frame(0.02);
    let enter: rune::KeyEvent = rune::Key::Enter.into();
    rt.key(enter.clone());
    rt.key_up(enter);
    rt.frame(0.02);
    rt.frame(0.02);

    assert_eq!(
        rt.state.composer.live_voice.phase(),
        LivePhase::Consent(LiveVoiceEngine::OpenAiRealtime)
    );
    let focused = rt
        .elements()
        .into_iter()
        .find(|el| el.focused)
        .and_then(|el| el.key);
    assert_eq!(
        focused.as_deref(),
        Some("live-voice-consent-cancel"),
        "keyboard-opening consent dialog must focus Cancel"
    );

    let cancel = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("live-voice-consent-cancel"))
        .expect("cancel button");
    let confirm = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("live-voice-consent-confirm"))
        .expect("confirm button");
    assert!(
        cancel.visible[1] >= 0.0 && cancel.visible[1] + cancel.visible[3] <= 260.5,
        "cancel button must remain visible on short viewport: {:?}",
        cancel.visible
    );
    assert!(
        confirm.visible[1] >= 0.0 && confirm.visible[1] + confirm.visible[3] <= 260.5,
        "confirm button must remain visible on short viewport: {:?}",
        confirm.visible
    );

    // Escape dismisses consent and restores focus to composer conversation trigger.
    let esc: rune::KeyEvent = rune::Key::Escape.into();
    rt.key(esc.clone());
    rt.key_up(esc);
    rt.frame(0.02);
    rt.frame(0.02);
    assert_eq!(rt.state.composer.live_voice.phase(), LivePhase::Closed);
    let restored = rt
        .elements()
        .into_iter()
        .find(|el| el.focused)
        .and_then(|el| el.key);
    assert_eq!(
        restored.as_deref(),
        Some("composer-conversation"),
        "dismissing consent must restore focus to conversation trigger"
    );
}

#[test]
fn mode_switches_dismiss_consent_stop_classic_playback_and_ignore_late_transcription() {
    let (mut s, _rx) = ready_state();
    let _mic = mock_capture(true, None);
    let _pb = mock_playback(true);
    let (_audio_guard, _mock_audio) = live_audio::test_mock::install_mock();
    let orig = s.composer.picker.backend().unwrap().clone();
    s.composer.voice.mode = speech::Mode::Conversation;
    s.composer
        .live_voice
        .fixture_engine_for_backend(&orig, VoiceConversationEngine::OpenAiRealtime);
    live_voice::toggle_conversation(&mut s);
    assert_eq!(
        s.composer.live_voice.phase(),
        LivePhase::Consent(LiveVoiceEngine::OpenAiRealtime)
    );

    let mut rt = Runtime::new(s, crate::view, (1100.0, 760.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    rt.frame(0.02);

    // 1. Session change dismisses pending consent so stale confirmation cannot persist consent.
    let mut next = orig.clone();
    next.session = "ses_2".into();
    rt.update(move |s, _| {
        s.composer.picker.bind(next.clone());
    });
    rt.frame(0.02);
    assert_eq!(
        rt.state.composer.live_voice.phase(),
        LivePhase::Closed,
        "session switch must dismiss pending consent"
    );

    // 2. Switching from Conversation to Dictation dismisses consent dialog.
    rt.update(move |s, _| {
        s.composer.picker.bind(orig.clone());
        live_voice::toggle_conversation(s);
    });
    rt.frame(0.02);
    assert_eq!(
        rt.state.composer.live_voice.phase(),
        LivePhase::Consent(LiveVoiceEngine::OpenAiRealtime)
    );
    rt.update(|s, _| speech::select_mode(s, speech::Mode::Dictation));
    rt.frame(0.02);
    assert_eq!(rt.state.composer.voice.mode, speech::Mode::Dictation);
    assert_eq!(rt.state.composer.live_voice.phase(), LivePhase::Closed);

    // 3. Direct click on transcribing footer button cancels transcription while staying in Dictation.
    let (tx_reply, rx_reply) = bounded::<Result<String, &'static str>>(1);
    let mut cancelled = None;
    rt.update(|s, _| {
        let scope = std::rc::Rc::downgrade(&s.input_scope);
        cancelled = Some(s.composer.voice.fixture_transcribing(scope, rx_reply));
    });
    let cancelled = cancelled.expect("cancelled receiver");
    rt.frame(0.02);
    let (vx, vy) = rt.find("composer-voice").expect("transcribing button");
    rt.pointer_down(vx, vy);
    rt.pointer_up(vx, vy);
    rt.frame(0.02);
    assert!(
        cancelled.is_closed(),
        "clicking transcribing button must cancel transcription"
    );
    assert_eq!(rt.state.composer.voice.mode, speech::Mode::Dictation);
    let _ = tx_reply.try_send(Ok("must not appear".into()));
    rt.frame(0.02);
    assert!(rt.state.draft.text.is_empty());

    // 4. Switching away from Dictation while transcribing ignores late transcription replies.
    let (tx_late, rx_late) = bounded::<Result<String, &'static str>>(1);
    let mut cancelled_late = None;
    rt.update(|s, _| {
        let scope = std::rc::Rc::downgrade(&s.input_scope);
        cancelled_late = Some(s.composer.voice.fixture_transcribing(scope, rx_late));
    });
    let cancelled_late = cancelled_late.expect("cancelled_late receiver");
    rt.frame(0.02);
    let (mx, my) = rt.find("composer-more:trigger").expect("more trigger");
    rt.pointer_down(mx, my);
    rt.pointer_up(mx, my);
    rt.frame(0.02);
    let (cx, cy) = rt
        .find("composer-more:item:conversation")
        .expect("conversation item");
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    rt.frame(0.02);
    rt.frame(0.02);
    assert!(cancelled_late.is_closed());
    let _ = tx_late.try_send(Ok("late dictation text".into()));
    rt.frame(0.02);
    assert!(
        rt.state.draft.text.is_empty(),
        "late transcription must not insert into draft after switching modes"
    );

    // 5. Switching away from Conversation while Classic playback is active/queued stops playback and disables it.
    let (_tx_synth, rx_synth) = bounded(1);
    let mut synth_cancelled = None;
    rt.update(|s, _| {
        s.composer
            .live_voice
            .fixture_engine(VoiceConversationEngine::Classic);
        assert!(crate::chat::speech::toggle_conversation_mode(s));
        let scope = std::rc::Rc::downgrade(&s.input_scope);
        synth_cancelled = Some(s.transcript_display.messages.speech.fixture_synthesizing(
            "classic_active_1",
            scope,
            rx_synth,
        ));
        s.messages.push(
            Message {
                id: "classic_stop_1".into(),
                role: "assistant".into(),
                completed: true,
                body: "```spoken\nTesting mode switch stop.\n```".into(),
                usage: None,
                parts: Vec::new(),
            }
            .into(),
        );
    });
    let synth_cancelled = synth_cancelled.expect("synth_cancelled receiver");
    rt.frame(0.02);
    assert!(
        rt.state
            .transcript_display
            .messages
            .speech
            .has_active_or_queued()
    );
    let (mx, my) = rt.find("composer-more:trigger").expect("more trigger");
    rt.pointer_down(mx, my);
    rt.pointer_up(mx, my);
    rt.frame(0.02);
    let (dx, dy) = rt.find("composer-more:item:voice").expect("dictation item");
    rt.pointer_down(dx, dy);
    rt.pointer_up(dx, dy);
    rt.frame(0.02);
    rt.frame(0.02);
    assert!(!crate::chat::speech::is_conversation_mode(&rt.state));
    assert!(
        synth_cancelled.is_closed(),
        "switching away from Conversation must cancel active Classic synthesis"
    );
    assert!(
        !rt.state
            .transcript_display
            .messages
            .speech
            .has_active_or_queued(),
        "switching away from Conversation must stop Classic audio playback"
    );
}
