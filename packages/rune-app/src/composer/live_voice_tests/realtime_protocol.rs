use std::sync::{Arc, atomic::Ordering};

use codenomad_client::{
    bounded,
    live_voice::{
        LiveVoiceEngine, LiveVoiceEvent, LiveVoiceServerMessage, LiveVoiceSocket, LiveVoiceTool,
        LiveVoiceTranscriptRole,
    },
    settings::speech::VoiceConversationEngine,
};
use rune::{Env, Runtime};
use serde_json::{Value, json};

use crate::{
    State,
    composer::live_voice::{self, LivePhase},
    platform::speech::live_audio,
    transport::Command,
};

use super::ready_state;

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

#[test]
fn waiting_status_and_fifteen_minute_reconnect_ceiling_apply_cleanly() {
    let mut live = Realtime::new();
    live.receive([LiveVoiceServerMessage::Waiting { active: true }]);
    let waiting_label = crate::strings::t("voice.live.status.waiting");
    assert_eq!(
        live_voice::status(&live.rt.state.composer.live_voice).label,
        waiting_label
    );
    live.receive([LiveVoiceServerMessage::Waiting { active: false }]);
    assert_ne!(
        live_voice::status(&live.rt.state.composer.live_voice).label,
        waiting_label
    );

    // Past the 15-minute ceiling without human speech, reconnect is refused.
    live.rt
        .state
        .composer
        .live_voice
        .set_last_human_age_ms_for_test(codenomad_client::live_voice::LIVE_VOICE_WORK_IDLE_MS + 1);
    assert!(!live.rt.state.composer.live_voice.check_resume_for_test(
        codenomad_client::live_voice::LiveVoiceCloseReason::ProviderDisconnected
    ));

    // Human activity resets the ceiling.
    live.receive([LiveVoiceServerMessage::Activity]);
    assert!(live.rt.state.composer.live_voice.check_resume_for_test(
        codenomad_client::live_voice::LiveVoiceCloseReason::ProviderDisconnected
    ));

    // Closing an active Session dock saves its transcript for callback.
    let backend = live.rt.state.composer.picker.backend().unwrap().clone();
    live.receive([LiveVoiceServerMessage::Transcript {
        role: LiveVoiceTranscriptRole::User,
        text: "Check CI status".into(),
        finalized: true,
        item_id: None,
        replace: false,
    }]);
    live.rt.state.composer.live_voice.save_call_memory();
    live.rt.state.composer.live_voice.dismiss();
    assert_eq!(
        live.rt
            .state
            .composer
            .live_voice
            .recall_memory(live_voice::Owner::Session, &backend)
            .as_deref(),
        Some("User: Check CI status")
    );
}
