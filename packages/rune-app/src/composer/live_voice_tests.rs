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
    let filler = "long background transcript message ".repeat(30);
    for i in 0..4 {
        s.messages.push(
            Message {
                id: format!("bg_{i}"),
                role: "assistant".into(),
                completed: true,
                body: format!("Background {i}: {filler}"),
                usage: None,
                parts: Vec::new(),
            }
            .into(),
        );
    }
    s.revision += 1;

    let mut rt = Runtime::new(s, crate::view, (480.0, 260.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    for _ in 0..4 {
        rt.frame(0.02);
    }
    let chat_row_y_before = rt.presented("bg_3").map(|p| p.0[1]);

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
    let body = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("live-voice-consent-body"))
        .expect("consent disclosure scroll region");
    assert!(
        cancel.visible[2] > 0.0
            && cancel.visible[3] > 0.0
            && cancel.visible[1] >= 0.0
            && cancel.visible[1] + cancel.visible[3] <= 260.5,
        "cancel button must remain visible with non-zero bounds on short viewport: {:?}",
        cancel.visible
    );
    assert!(
        confirm.visible[2] > 0.0
            && confirm.visible[3] > 0.0
            && confirm.visible[1] >= 0.0
            && confirm.visible[1] + confirm.visible[3] <= 260.5,
        "confirm button must remain visible with non-zero bounds on short viewport: {:?}",
        confirm.visible
    );
    assert!(
        body.visible[2] > 0.0 && body.visible[3] > 0.0,
        "consent disclosure scroll region must have non-zero visible bounds: {:?}",
        body.visible
    );

    // Disclosure body is keyboard-focusable and consumes PageDown/Down without scrolling chat behind.
    rt.update(|_, tx| tx.focus("live-voice-consent-body", true));
    rt.frame(0.02);
    assert_eq!(
        rt.elements()
            .into_iter()
            .find(|el| el.focused)
            .and_then(|el| el.key)
            .as_deref(),
        Some("live-voice-consent-body"),
        "consent disclosure region must accept keyboard focus"
    );
    let page_down: rune::KeyEvent = rune::Key::PageDown.into();
    rt.key(page_down.clone());
    rt.key_up(page_down);
    for _ in 0..4 {
        rt.frame(0.02);
    }
    // `scrolled` is the offset ancestor viewports apply, so read it on the disclosure's content.
    let elements = rt.elements();
    let body_index = elements
        .iter()
        .position(|el| el.key.as_deref() == Some("live-voice-consent-body"))
        .expect("consent disclosure scroll region");
    let content = elements
        .iter()
        .find(|el| el.parent == Some(body_index))
        .expect("consent disclosure content");
    assert!(
        content.scrolled[1] > 0.0,
        "PageDown must scroll the consent disclosure itself: {:?}",
        content.scrolled
    );
    let chat_row_y_after = rt.presented("bg_3").map(|p| p.0[1]);
    assert_eq!(
        chat_row_y_after, chat_row_y_before,
        "scrolling consent disclosure must not scroll background chat"
    );

    // Escape from the focused disclosure body dismisses consent and restores focus to trigger.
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
fn capabilities_epoch_refreshes_same_session_and_missing_hardware_keeps_button_inert() {
    // 1. Missing hardware keeps the footer conversation button disabled, non-focusable, and inert.
    let (mut s, _rx) = ready_state();
    let _mic = mock_capture(false, None);
    let _pb = mock_playback(false);
    let (_audio_guard, _mock_audio) = live_audio::test_mock::install_mock();
    let backend = s.composer.picker.backend().unwrap().clone();
    s.composer.voice.mode = speech::Mode::Conversation;
    s.composer
        .live_voice
        .fixture_engine_for_backend(&backend, VoiceConversationEngine::OpenAiRealtime);
    let mut rt = Runtime::new(s, crate::view, (1100.0, 760.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    rt.frame(0.02);
    let btn = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("composer-conversation"))
        .expect("conversation footer button");
    assert!(
        btn.focusable,
        "missing hardware must keep conversation footer button keyboard-focusable so its explanation stays reachable"
    );
    let a11y = rt.accessibility_json();
    fn find_node<'a>(node: &'a Value, key: &str) -> Option<&'a Value> {
        if node.get("key").and_then(Value::as_str) == Some(key) {
            return Some(node);
        }
        node.get("children")
            .and_then(Value::as_array)
            .and_then(|children| children.iter().find_map(|c| find_node(c, key)))
    }
    let btn_a11y = find_node(&a11y, "composer-conversation")
        .expect("conversation footer button should appear in accessibility tree");
    assert!(
        btn_a11y
            .get("states")
            .and_then(Value::as_array)
            .is_some_and(|states| states.iter().any(|s| s.as_str() == Some("disabled"))),
        "missing hardware must mark conversation footer button aria-disabled: {btn_a11y}"
    );
    let (bx, by) = rt.find("composer-conversation").expect("button center");
    rt.pointer_down(bx, by);
    rt.pointer_up(bx, by);
    rt.frame(0.02);
    assert_eq!(
        rt.state.composer.live_voice.phase(),
        LivePhase::Closed,
        "clicking disabled missing-hardware conversation button must stay inert"
    );

    // 2. Bumping voice capabilities change epoch (as Settings → Voice does on save/retry)
    // invalidates the composer's cached capabilities in the same session so it reloads from backend.
    // The mock guards hold serialising locks: release in reverse acquisition order
    // (live_audio -> playback -> capture) before re-acquiring to prevent AB-BA deadlock.
    drop(_audio_guard);
    drop(_pb);
    drop(_mic);
    let _mic_ok = mock_capture(true, None);
    let _pb_ok = mock_playback(true);
    let (_audio_guard_ok, _mock_audio_ok) = live_audio::test_mock::install_mock();
    let unconfigured = parse_speech_capabilities(&json!({
        "available": false,
        "configured": false,
        "provider": "openai",
        "supportsStt": false,
        "supportsTts": false,
        "sttConfigured": false,
        "ttsConfigured": false,
        "supportsStreamingTts": false,
        "ttsFormats": [],
        "streamingTtsFormats": [],
        "voiceConversation": {
            "geminiLive": { "configured": false },
            "openaiRealtime": { "configured": false }
        },
        "desktopVoiceConversationEngine": true
    }))
    .expect("parsed speech capabilities");
    rt.update(|s, _| {
        let backend = s.composer.picker.backend().unwrap().clone();
        s.composer
            .voice
            .fixture_capabilities_for_backend(&backend, unconfigured);
    });
    rt.frame(0.02);
    assert!(
        speech::loaded_capabilities(&rt.state).is_some_and(|c| !c.available),
        "initial session capabilities should reflect unconfigured provider"
    );
    crate::settings::bump_voice_capabilities_change_epoch(&rt.state);
    rt.frame(0.02);
    assert!(
        rt.state.composer.voice.capabilities_read_pending(),
        "bumping voice capabilities epoch must re-read composer capabilities in the same session"
    );
    assert!(
        speech::loaded_capabilities(&rt.state).is_some(),
        "the current capabilities stay usable until the re-read answers, so queued speech is not lost"
    );
    // The fixture server is unreachable, so the re-read fails: the last valid capabilities stay.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while rt.state.composer.voice.capabilities_read_pending() {
        assert!(
            std::time::Instant::now() < deadline,
            "the capabilities re-read never settled"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
        rt.frame(0.02);
    }
    assert!(
        speech::loaded_capabilities(&rt.state).is_some(),
        "a failed re-read must keep the last valid capabilities so Classic replies are still spoken"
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
        cancelled = Some(speech::fixture_transcribing(s, rx_reply));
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
        cancelled_late = Some(speech::fixture_transcribing(s, rx_late));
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

#[test]
fn escape_dismisses_history_search_without_dismissing_active_live_voice_dock() {
    let (mut s, _cmd_rx) = ready_state();
    let _mic = mock_capture(true, None);
    let _pb = mock_playback(true);
    let (_audio_guard, _mock_audio) = live_audio::test_mock::install_mock();
    let backend = s.composer.picker.backend().unwrap().clone();
    crate::timeline::observe(&mut s, &crate::transport::Event::Connected(backend));
    s.composer
        .live_voice
        .fixture_engine(VoiceConversationEngine::OpenAiRealtime);

    let (_ev_tx, ev_rx) = bounded::<LiveVoiceEvent>(16);
    let (out_tx, _out_rx) = bounded::<String>(16);
    let sock = LiveVoiceSocket::from_test_channels(ev_rx, out_tx);
    let handle = live_audio::start_live_audio(24_000, 24_000, true, Arc::new(|| {}))
        .expect("mock live audio");
    live_voice::start_live_with_test_socket(&mut s, LiveVoiceEngine::OpenAiRealtime, sock, handle);

    let mut rt = Runtime::new(s, crate::view, (1100.0, 760.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    rt.on_key = Some(crate::shell::keys);
    rt.frame(0.02);
    rt.frame(0.02);

    assert!(rt.state.composer.live_voice.is_open());
    assert!(rt.find("live-voice-conversation").is_some());

    // Open History Search while Live Voice dock is active.
    rt.update(|s, tx| crate::timeline::search::toggle(s, tx));
    rt.frame(0.02);
    rt.frame(0.02);
    assert!(
        crate::timeline::search::is_open(&rt.state),
        "history search must be open"
    );

    // Pressing Escape must dismiss History Search without terminating the active Live Voice dock.
    let esc: rune::KeyEvent = rune::Key::Escape.into();
    rt.key(esc.clone());
    rt.key_up(esc.clone());
    rt.frame(0.02);
    rt.frame(0.02);
    assert!(
        !crate::timeline::search::is_open(&rt.state),
        "Escape must dismiss history search"
    );
    assert!(
        rt.state.composer.live_voice.is_open(),
        "Escape dismissing another non-modal surface must not dismiss active Live Voice dock"
    );
    assert!(
        rt.find("live-voice-conversation").is_some(),
        "Live Voice dock must remain mounted after dismissing history search"
    );

    // When focus moves inside the Live Voice dock, Escape still dismisses it.
    rt.update(|_, tx| tx.focus("live-voice-close", true));
    rt.frame(0.02);
    rt.key(esc.clone());
    rt.key_up(esc);
    rt.frame(0.02);
    rt.frame(0.02);
    assert!(
        !rt.state.composer.live_voice.is_open(),
        "Escape with focus inside Live Voice dock must still dismiss it"
    );
}

struct Realtime {
    rt: Runtime<State>,
    events: codenomad_client::Sender<LiveVoiceEvent>,
    outgoing: codenomad_client::Receiver<String>,
    commands: codenomad_client::Receiver<Command>,
    audio: live_audio::test_mock::MockLiveAudioState,
    _guard: live_audio::test_mock::LiveAudioMockGuard,
}

impl Realtime {
    fn new() -> Self {
        let (mut s, commands) = ready_state();
        let backend = s.composer.picker.backend().unwrap().clone();
        s.composer
            .live_voice
            .fixture_engine_for_backend(&backend, VoiceConversationEngine::OpenAiRealtime);
        let (_guard, audio) = live_audio::test_mock::install_mock();
        let handle = live_audio::start_live_audio(24_000, 24_000, true, Arc::new(|| {})).unwrap();
        let (events, rx) = bounded(16);
        let (tx, outgoing) = bounded(16);
        let socket = LiveVoiceSocket::from_test_channels(rx, tx);
        live_voice::start_live_with_test_socket(
            &mut s,
            LiveVoiceEngine::OpenAiRealtime,
            socket,
            handle,
        );
        let mut live = Self {
            rt: Runtime::new(s, crate::view, (1100.0, 760.0), Env::new(false, 1.0)),
            events,
            outgoing,
            commands,
            audio,
            _guard,
        };
        live.receive([LiveVoiceServerMessage::Ready {
            input_rate: 24_000,
            output_rate: 24_000,
        }]);
        live
    }

    fn receive(&mut self, messages: impl IntoIterator<Item = LiveVoiceServerMessage>) {
        for msg in messages {
            self.events.try_send(LiveVoiceEvent::Message(msg)).unwrap();
        }
        self.rt.update_if(live_voice::poll);
    }
}

#[test]
fn voice_cancel_received_before_dispatch_prevents_agent_send() {
    let mut live = Realtime::new();
    live.receive([
        LiveVoiceServerMessage::ToolCall {
            id: "call".into(),
            response_id: Some("response".into()),
            tool: LiveVoiceTool::SendToAgent {
                text: "hello".into(),
            },
        },
        LiveVoiceServerMessage::ToolCancel { id: "call".into() },
    ]);
    assert!(
        live.commands.is_empty(),
        "cancelled message reached the agent"
    );
    assert!(live.outgoing.is_empty());
    assert!(live.rt.state.composer.live_voice.transcript().is_empty());
}

#[test]
fn voice_socket_loss_without_close_event_releases_microphone() {
    let mut live = Realtime::new();
    live.events.close();
    live.rt.update_if(live_voice::poll);
    assert!(live.audio.event_tx.is_closed(), "microphone still attached");
    assert_eq!(
        live.rt.state.composer.live_voice.phase(),
        LivePhase::Ended(
            LiveVoiceEngine::OpenAiRealtime,
            live_voice::LiveStopReason::Connection
        )
    );
}

#[test]
fn voice_interrupt_flushes_queued_audio_before_playback_starts() {
    let mut live = Realtime::new();
    live.receive([
        LiveVoiceServerMessage::Thinking {
            response_id: Some("r".into()),
        },
        LiveVoiceServerMessage::Audio {
            pcm: "AAAAAA==".into(),
            item_id: Some("reply".into()),
            content_index: Some(0),
        },
        LiveVoiceServerMessage::TurnComplete { thinking: false },
        LiveVoiceServerMessage::Interrupted,
    ]);
    assert_eq!(live.audio.flush_count.load(Ordering::Acquire), 1);
    let msg: Value = serde_json::from_str(&live.outgoing.try_recv().unwrap()).unwrap();
    assert_eq!(msg["type"], "truncate");
    assert_eq!(msg["itemId"], "reply");
    assert_eq!(msg["audioEndMs"], 0);
}

#[test]
fn voice_interrupt_during_thinking_leaves_completed_audio_intact() {
    let mut live = Realtime::new();
    live.receive([
        LiveVoiceServerMessage::Thinking {
            response_id: Some("first".into()),
        },
        LiveVoiceServerMessage::Audio {
            pcm: base64::Engine::encode(&base64::engine::general_purpose::STANDARD, [0u8; 480]),
            item_id: Some("played".into()),
            content_index: Some(0),
        },
        LiveVoiceServerMessage::TurnComplete { thinking: false },
    ]);
    live.audio.played_bytes.store(480, Ordering::Release);
    for playing in [true, false] {
        live.audio
            .event_tx
            .try_send(live_audio::LiveAudioEvent::PlaybackChanged(playing))
            .unwrap();
    }
    live.receive([LiveVoiceServerMessage::Thinking {
        response_id: Some("second".into()),
    }]);
    live_voice::interrupt(&mut live.rt.state);
    let msg: Value = serde_json::from_str(&live.outgoing.try_recv().unwrap()).unwrap();
    assert_eq!(msg, json!({"type":"interrupt","responseId":"second"}));
    assert!(live.outgoing.is_empty(), "truncated the previous response");
}

#[test]
fn voice_transcript_respects_item_order_when_user_text_arrives_late() {
    let mut live = Realtime::new();
    live.receive([
        LiveVoiceServerMessage::ItemOrder {
            item_id: "question".into(),
            previous_item_id: Some(None),
        },
        LiveVoiceServerMessage::ItemOrder {
            item_id: "reply".into(),
            previous_item_id: Some(Some("question".into())),
        },
        LiveVoiceServerMessage::Transcript {
            role: LiveVoiceTranscriptRole::Assistant,
            text: "Yes".into(),
            finalized: true,
            item_id: Some("reply".into()),
            replace: true,
        },
        LiveVoiceServerMessage::Transcript {
            role: LiveVoiceTranscriptRole::User,
            text: "Ready?".into(),
            finalized: true,
            item_id: Some("question".into()),
            replace: true,
        },
    ]);
    let rows = live.rt.state.composer.live_voice.transcript();
    assert_eq!(
        [rows[0].text.as_str(), rows[1].text.as_str()],
        ["Ready?", "Yes"]
    );
}

#[test]
fn review_voice_openai_mute_only_sends_silence_with_mic_audio_already_queued() {
    let mut live = Realtime::new();
    let input = |pcm: &str, rms| live_audio::LiveAudioEvent::InputPcm {
        pcm_base64: pcm.into(),
        rms,
    };
    live.audio
        .event_tx
        .try_send(input("AEAAQA==", 0.5))
        .unwrap();
    live.audio
        .event_tx
        .try_send(input("AEAAQA==", 0.0))
        .unwrap();
    live_voice::toggle_mute(&mut live.rt.state);
    live.audio
        .event_tx
        .try_send(input("AAAAAA==", 0.0))
        .unwrap();
    live.receive([]);

    let mut frames = 0;
    while let Ok(raw) = live.outgoing.try_recv() {
        let msg: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(msg, json!({"type":"audio","pcm":"AAAAAA=="}));
        frames += 1;
    }
    assert!(frames > 0, "OpenAI still needs silence while muted");
}

fn review_pcm(item: &str, ms: usize) -> LiveVoiceServerMessage {
    LiveVoiceServerMessage::Audio {
        pcm: base64::Engine::encode(
            &base64::engine::general_purpose::STANDARD,
            vec![0u8; 48 * ms],
        ),
        item_id: Some(item.into()),
        content_index: Some(0),
    }
}

#[test]
fn review_voice_late_playback_stop_does_not_hide_queued_tail_after_turn_complete() {
    let mut live = Realtime::new();
    live.receive([
        LiveVoiceServerMessage::Thinking {
            response_id: Some("r".into()),
        },
        review_pcm("reply", 10),
    ]);
    live.audio
        .event_tx
        .try_send(live_audio::LiveAudioEvent::PlaybackChanged(true))
        .unwrap();
    live.audio.played_bytes.store(480, Ordering::Release);
    live.receive([
        review_pcm("reply", 10),
        LiveVoiceServerMessage::TurnComplete { thinking: false },
    ]);
    // The device reported the end of the first chunk before starting the second.
    live.audio
        .event_tx
        .try_send(live_audio::LiveAudioEvent::PlaybackChanged(false))
        .unwrap();
    live.receive([LiveVoiceServerMessage::Interrupted]);
    assert_eq!(live.audio.flush_count.load(Ordering::Acquire), 1);
    let msg: Value = serde_json::from_str(&live.outgoing.try_recv().unwrap()).unwrap();
    assert_eq!(msg["type"], "truncate");
    assert_eq!(msg["itemId"], "reply");
    assert_eq!(msg["audioEndMs"], 10);
}

#[test]
fn review_voice_late_played_bytes_from_previous_item_do_not_extend_truncation() {
    let mut live = Realtime::new();
    live.receive([
        LiveVoiceServerMessage::Thinking {
            response_id: Some("r1".into()),
        },
        review_pcm("first", 10),
        LiveVoiceServerMessage::TurnComplete { thinking: false },
    ]);
    live.audio
        .event_tx
        .try_send(live_audio::LiveAudioEvent::PlaybackChanged(true))
        .unwrap();
    live.receive([
        LiveVoiceServerMessage::Thinking {
            response_id: Some("r2".into()),
        },
        review_pcm("second", 20),
        review_pcm("second", 80),
    ]);
    // FIFO playback completes the first item, then just the first chunk of the second.
    live.audio.played_bytes.fetch_add(480, Ordering::AcqRel);
    live.audio.played_bytes.fetch_add(960, Ordering::AcqRel);
    live.receive([LiveVoiceServerMessage::Interrupted]);
    let msg: Value = serde_json::from_str(&live.outgoing.try_recv().unwrap()).unwrap();
    assert_eq!(msg["type"], "truncate");
    assert_eq!(msg["itemId"], "second");
    assert_eq!(msg["audioEndMs"], 20);
}

#[test]
fn final_input_openai_interrupt_after_previous_audio_drains_during_thinking() {
    let mut live = Realtime::new();
    live.receive([
        review_pcm("previous", 10),
        LiveVoiceServerMessage::TurnComplete { thinking: false },
        LiveVoiceServerMessage::Thinking {
            response_id: Some("current".into()),
        },
    ]);
    live.audio.played_bytes.store(480, Ordering::Release);
    live_voice::interrupt(&mut live.rt.state);
    let msg: Value = serde_json::from_str(&live.outgoing.try_recv().unwrap()).unwrap();
    assert_eq!(msg, json!({"type":"interrupt","responseId":"current"}));
    assert!(live.outgoing.is_empty(), "truncated the previous response");
}

#[test]
fn final_input_openai_interrupt_between_chunks_truncates_at_played_duration() {
    let mut live = Realtime::new();
    live.receive([
        LiveVoiceServerMessage::Thinking {
            response_id: Some("current".into()),
        },
        review_pcm("reply", 10),
    ]);
    // The device drained the first chunk, but the provider has not ended the turn.
    live.audio.played_bytes.store(480, Ordering::Release);
    for playing in [true, false] {
        live.audio
            .event_tx
            .try_send(live_audio::LiveAudioEvent::PlaybackChanged(playing))
            .unwrap();
    }
    live.receive([]);
    live_voice::interrupt(&mut live.rt.state);

    let messages: Vec<Value> = std::iter::from_fn(|| live.outgoing.try_recv().ok())
        .map(|raw| serde_json::from_str(&raw).unwrap())
        .collect();
    assert_eq!(
        messages,
        [
            json!({"type":"interrupt","responseId":"current"}),
            json!({"type":"truncate","itemId":"reply","contentIndex":0,"audioEndMs":10}),
        ]
    );
}
