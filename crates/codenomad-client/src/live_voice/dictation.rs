//! Live dictation: the text of what the user says, while they say it. It exists on a server whose
//! transcription model is `gpt-live-transcribe` ([`available`]).
//!
//! The app keeps its recording and sends it to [`crate::speech::transcribe_audio`] when
//! [`Dictation::push`] or [`Dictation::finish`] returns `false`, or when the events end before
//! [`DictationEvent::Final`].

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};

use super::*;

/// Keeps one audio message inside the server's 32 KiB limit.
const AUDIO_CHUNK_BYTES: usize = 16 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DictationEvent {
    Ready,
    /// The whole text so far; it replaces the previous one.
    Partial(String),
    Final(String),
    /// The socket ended: a failure unless `Final` came first, and the partial text is incomplete.
    Closed(LiveVoiceCloseReason),
}

#[derive(Clone, Debug)]
pub struct DictationStart {
    /// The true rate of the pushed audio: 8000, 16000 or 24000 Hz. The server resamples.
    pub sample_rate: u32,
    pub language: Option<String>,
    pub prompt: Option<String>,
}

/// One dictation. Dropping it cancels it.
pub struct Dictation {
    pub events: Receiver<DictationEvent>,
    outbound: Sender<OutboundCommand>,
    close_fn: Option<Box<dyn FnOnce() + Send>>,
}

impl Dictation {
    /// Queues mono 16-bit little-endian PCM, from the start on; a trailing odd byte is ignored.
    pub fn push(&self, pcm: &[u8]) -> bool {
        pcm[..pcm.len() & !1]
            .chunks(AUDIO_CHUNK_BYTES)
            .all(|chunk| {
                self.send(&LiveVoiceClientMessage::Audio {
                    pcm: STANDARD.encode(chunk),
                })
            })
    }

    /// Ends the audio; [`DictationEvent::Final`] follows.
    pub fn finish(&self) -> bool {
        self.send(&LiveVoiceClientMessage::AudioEnd)
    }

    pub fn cancel(&mut self) {
        self.outbound.close();
        if let Some(close) = self.close_fn.take() {
            close();
        }
    }

    fn send(&self, message: &LiveVoiceClientMessage) -> bool {
        let text = message.to_json_string();
        let queued = self.outbound.try_send(OutboundCommand::Text(text)).is_ok();
        if !queued {
            // A gap would be silently missing from the text: no `Final` may follow one.
            self.outbound.close();
        }
        queued
    }
}

impl Drop for Dictation {
    fn drop(&mut self) {
        self.cancel();
    }
}

fn parse_event(text: &str) -> Option<DictationEvent> {
    let value: Value = serde_json::from_str(text).ok()?;
    let words = || value.get("text")?.as_str().map(str::to_owned);
    match value.get("type")?.as_str()? {
        "ready" => Some(DictationEvent::Ready),
        "partial" => words().map(DictationEvent::Partial),
        "final" => words().map(DictationEvent::Final),
        _ => None,
    }
}

fn wire() -> Wire<DictationEvent> {
    Wire {
        query: "engine=dictation".into(),
        connected: None,
        parse: Box::new(parse_event),
        closed: DictationEvent::Closed,
        queue_until_open: true,
    }
}

fn start_message(start: &DictationStart) -> String {
    let mut message = json!({ "type": "start", "sampleRate": start.sample_rate });
    if let Some(language) = &start.language {
        message["language"] = json!(language);
    }
    if let Some(prompt) = &start.prompt {
        message["prompt"] = json!(prompt);
    }
    message.to_string()
}

fn started(dictation: Dictation, start: &DictationStart) -> Dictation {
    let _ = dictation
        .outbound
        .try_send(OutboundCommand::Text(start_message(start)));
    dictation
}

#[cfg(not(target_arch = "wasm32"))]
pub fn open_native(
    backend: &Backend,
    start: &DictationStart,
    wake: Wake,
) -> (
    Dictation,
    std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'static>>,
) {
    let (events, outbound, close, task) = native::connect_task(backend, wire(), wake);
    let dictation = Dictation {
        events,
        outbound,
        close_fn: Some(close),
    };
    (started(dictation, start), task)
}

#[cfg(target_arch = "wasm32")]
pub fn open(backend: &Backend, start: &DictationStart, wake: Wake) -> Dictation {
    let (events, outbound) = web::connect(backend, wire(), wake);
    let dictation = Dictation {
        events,
        outbound,
        close_fn: None,
    };
    started(dictation, start)
}

/// Whether this server transcribes live. An older server does not say, so it does not.
pub async fn available(backend: &Backend) -> bool {
    let url = format!("{}api/speech/capabilities", backend.base);
    let Ok(response) = backend.client.get(url).send().await else {
        return false;
    };
    response.status().is_success()
        && crate::backend::read_json(response)
            .await
            .is_ok_and(|value| value.get("supportsLiveStt") == Some(&Value::Bool(true)))
}
