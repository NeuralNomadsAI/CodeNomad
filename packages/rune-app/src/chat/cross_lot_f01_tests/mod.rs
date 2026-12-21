//! Deterministic, sleep-free cross-lot regression scenarios for F01 (C01-C06).
//!
//! Each interaction variant runs as an isolated unit test so any failure attributes
//! immediately to its exact cross-lot boundary.

mod composer_switch;
#[cfg(not(mobile))]
mod multi_window_restart;
mod reconnect_single_action;

use std::sync::Arc;

use codenomad_client::{
    Receiver, Sender, bounded,
    live_voice::{LiveVoiceEngine, LiveVoiceEvent, LiveVoiceSocket},
    settings::speech::{SpeechCapabilities, parse_speech_capabilities},
};
use rune::Tx;
use serde_json::json;

use crate::{
    Phase, State,
    agent_api::{Form, FormOwner},
    backend::Backend,
    catalog::Session,
    composer::{draft::Attachment, live_voice},
    history::Row,
    platform::speech::live_audio,
};

pub(super) fn sample_rows(prefix: &str, count: usize) -> Vec<Row> {
    (0..count)
        .map(|i| {
            let id = format!("{prefix}-{i:02}");
            let value = if i % 2 == 0 {
                json!({
                    "id": id,
                    "type": "user",
                    "time": { "created": 1_700_000_000_000u64 + (i as u64) * 1000 },
                    "text": format!(
                        "{prefix} user turn {i:02} with enough text to occupy multiple lines in the transcript."
                    ),
                })
            } else {
                json!({
                    "id": id,
                    "type": "assistant",
                    "agent": "build",
                    "model": { "providerID": "fixture", "id": "fixture" },
                    "time": {
                        "created": 1_700_000_000_000u64 + (i as u64) * 1000,
                        "completed": 1_700_000_000_500u64 + (i as u64) * 1000
                    },
                    "content": [{
                        "type": "text",
                        "text": format!(
                            "{prefix} assistant reply {i:02} describing details cleanly across the reading area."
                        )
                    }],
                })
            };
            crate::history::decode_message(&value).unwrap().into()
        })
        .collect()
}

pub(super) fn sample_device_attachment(name: &str, bytes: &[u8]) -> Attachment {
    Attachment::Device {
        name: name.into(),
        mime: "text/plain".into(),
        bytes: Arc::from(bytes),
        token: None,
    }
}

pub(super) fn sample_speech_caps() -> SpeechCapabilities {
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
    .unwrap()
}

pub(super) fn sample_question_form(id: &str) -> Form {
    Form {
        tool: None,
        kind: None,
        infer_websearch: false,
        owner: FormOwner::Session,
        id: id.into(),
        title: "Questions".into(),
        fields: vec![json!({
            "key": "color",
            "label": "Couleur",
            "description": "Quelle couleur ?",
            "type": "string",
            "required": false,
            "custom": true,
            "options": [
                { "value": "Bleu", "label": "Bleu" },
                { "value": "Vert", "label": "Vert" }
            ]
        })],
    }
}

pub(super) fn setup_two_session_workspace() -> (State, Backend, Backend) {
    let mut s = crate::init();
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
    assert!(b_a.same_checkout(&b_b));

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
    s.composer.picker.bind(b_a.clone());
    s.composer.picker.set_attachments_supported(true);
    s.phase = Phase::Ready;
    s.stream_offline = false;
    s.conversation_stream_connected = true;
    (s, b_a, b_b)
}

pub(super) fn start_test_live_voice(s: &mut State) -> (Sender<LiveVoiceEvent>, Receiver<String>) {
    let handle = live_audio::start_live_audio(24_000, 24_000, true, Arc::new(|| {})).unwrap();
    let (events_tx, events_rx) = bounded(8);
    let (out_tx, out_rx) = bounded(8);
    let socket = LiveVoiceSocket::from_test_channels(events_rx, out_tx);
    live_voice::start_live_with_test_socket(s, LiveVoiceEngine::OpenAiRealtime, socket, handle);
    (events_tx, out_rx)
}
