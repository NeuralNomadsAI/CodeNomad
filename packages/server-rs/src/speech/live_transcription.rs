//! OpenAI live transcription (`gpt-live-transcribe`): one Realtime transcription session with a
//! manual commit, fed while the user speaks.
use std::time::Duration;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::{
    config::NormalizedSpeechSettings,
    provider::ProviderError,
    realtime_tts::{TOTAL_TIMEOUT, UpstreamWs, open, realtime_url, send_json, wait_for_type},
};

/// The only PCM rate the provider accepts.
const PROVIDER_RATE: i64 = 24_000;
/// 100 ms of audio: what one `append` carries, and the least the provider accepts to commit.
pub(super) const CHUNK: Duration = Duration::from_millis(100);
pub(super) const CHUNK_BYTES: usize = PROVIDER_RATE as usize / 10 * 2;

pub(super) fn uses_live_transcription(model: &str) -> bool {
    let lower = model.trim().to_ascii_lowercase();
    lower == "gpt-live-transcribe" || lower.starts_with("gpt-live-transcribe-")
}

/// Linear interpolation of 16-bit mono PCM from a capture rate to the provider's, across chunks.
pub(super) struct Resampler {
    rate: i64,
    /// Where the next output sample falls after `previous`, in 1/24000 of an input sample.
    at: i64,
    previous: Option<i16>,
}

impl Resampler {
    /// `None` for a rate no capture of the app produces.
    pub(super) fn new(rate: u64) -> Option<Self> {
        matches!(rate, 8_000 | 16_000 | 24_000).then_some(Self { rate: rate as i64, at: 0, previous: None })
    }

    pub(super) fn push(&mut self, pcm: &[u8], out: &mut Vec<u8>) {
        for sample in pcm.chunks_exact(2).map(|pair| i16::from_le_bytes([pair[0], pair[1]])) {
            // One input sample late, so that the audio keeps its whole length.
            let previous = self.previous.replace(sample).unwrap_or(sample);
            while self.at < PROVIDER_RATE {
                let step = (i64::from(sample) - i64::from(previous)) * self.at / PROVIDER_RATE;
                out.extend_from_slice(&((i64::from(previous) + step) as i16).to_le_bytes());
                self.at += self.rate;
            }
            self.at -= PROVIDER_RATE;
        }
    }
}

/// Opens a transcription session and waits until the provider accepted its configuration.
pub(super) async fn connect(
    settings: &NormalizedSpeechSettings,
    language: Option<&str>,
    prompt: Option<&str>,
    cancel: &CancellationToken,
) -> Result<UpstreamWs, ProviderError> {
    let api_key = settings.api_key.as_deref().ok_or(ProviderError::NotConfigured)?;
    let mut url = realtime_url(settings.base_url.as_deref())?;
    url.query_pairs_mut().append_pair("intent", "transcription");
    let mut ws = open(&url, api_key, cancel).await?;
    let mut transcription = json!({ "model": settings.stt_model, "delay": "low" });
    if let Some(language) = language.filter(|s| !s.is_empty()) {
        transcription["languages"] = json!([language]);
    }
    if let Some(prompt) = prompt.filter(|s| !s.is_empty()) {
        transcription["prompt"] = json!(prompt);
    }
    let deadline = Instant::now() + TOTAL_TIMEOUT;
    let update = json!({
        "type": "session.update",
        "session": {
            "type": "transcription",
            "audio": { "input": {
                "format": { "type": "audio/pcm", "rate": PROVIDER_RATE },
                "transcription": transcription,
                "turn_detection": null,
            } },
        }
    });
    send_json(&mut ws, &update, deadline, cancel).await?;
    wait_for_type(&mut ws, "session.updated", deadline, cancel).await?;
    Ok(ws)
}

pub(super) fn append(pcm: &[u8]) -> Value {
    json!({ "type": "input_audio_buffer.append", "audio": STANDARD.encode(pcm) })
}

pub(super) fn commit() -> Value {
    json!({ "type": "input_audio_buffer.commit" })
}

pub(super) enum Heard<'a> {
    /// Words added to the text so far.
    Delta(&'a str),
    /// The whole text of the committed audio.
    Completed(&'a str),
    Failed,
    Other,
}

pub(super) fn heard(event: &Value) -> Heard<'_> {
    let field = |key: &str| event.get(key).and_then(Value::as_str);
    match field("type") {
        Some("conversation.item.input_audio_transcription.delta") => field("delta").map_or(Heard::Other, Heard::Delta),
        Some("conversation.item.input_audio_transcription.completed") => {
            field("transcript").map_or(Heard::Failed, Heard::Completed)
        }
        Some("conversation.item.input_audio_transcription.failed" | "error") => Heard::Failed,
        _ => Heard::Other,
    }
}
