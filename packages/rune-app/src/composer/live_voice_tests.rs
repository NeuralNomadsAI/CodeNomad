//! Unit tests for Live Voice Conversation UI, barge-in, `send_to_agent`, Classic Conversation Mode,
//! and desktop Hex/API dictation routing.

use codenomad_client::{bounded, settings::speech::parse_speech_capabilities};
use serde_json::json;

use crate::{Phase, State, transport::Command};

mod classic_and_mode_switches;
mod consent_and_focus;
mod dictation_and_capabilities;
mod realtime_protocol;
mod streaming_and_tools;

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
