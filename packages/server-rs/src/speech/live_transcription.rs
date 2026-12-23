//! OpenAI live transcription (`gpt-live-transcribe`): one Realtime transcription session with a
//! manual commit. Live dictation feeds it while the user speaks; a finished recording goes through
//! it whole, because the file endpoint refuses this model.
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::{
    config::NormalizedSpeechSettings,
    provider::ProviderError,
    realtime_tts::{TOTAL_TIMEOUT, UpstreamWs, next_event, open, realtime_url, send_json, wait_for_type},
};

/// The only PCM rate the provider accepts.
const PROVIDER_RATE: i64 = 24_000;
/// The provider refuses to commit less than 100 ms.
pub(super) const MIN_COMMIT_BYTES: usize = PROVIDER_RATE as usize / 10 * 2;
const APPEND_BYTES: usize = 32 * 1024;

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
            let Some(previous) = self.previous.replace(sample) else { continue };
            while self.at < PROVIDER_RATE {
                let step = (i64::from(sample) - i64::from(previous)) * self.at / PROVIDER_RATE;
                out.extend_from_slice(&((i64::from(previous) + step) as i16).to_le_bytes());
                self.at += self.rate;
            }
            self.at -= PROVIDER_RATE;
        }
    }
}

/// The samples of a mono 16-bit PCM WAV at a capture rate, resampled for the provider.
pub(super) fn wav_samples(wav: &[u8]) -> Option<Vec<u8>> {
    let mut chunks = wav.get(12..).filter(|_| wav.starts_with(b"RIFF") && &wav[8..12] == b"WAVE")?;
    let mut resampler = None;
    while let Some((head, rest)) = chunks.split_at_checked(8) {
        let size = u32::from_le_bytes(head[4..].try_into().ok()?) as usize;
        let body = &rest[..size.min(rest.len())];
        if &head[..4] == b"fmt " {
            // PCM, one channel, 16 bits.
            if body.get(..4)? != [1, 0, 1, 0] || body.get(14..16)? != [16, 0] {
                return None;
            }
            resampler = Resampler::new(u32::from_le_bytes(body[4..8].try_into().ok()?).into());
        } else if &head[..4] == b"data" {
            let mut out = Vec::new();
            resampler?.push(body, &mut out);
            return Some(out);
        }
        chunks = rest.get(size.saturating_add(size & 1)..)?;
    }
    None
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

/// Runs a finished recording (24 kHz samples) through one session and returns its text.
pub(super) async fn transcribe(
    settings: &NormalizedSpeechSettings,
    pcm: &[u8],
    language: Option<&str>,
    prompt: Option<&str>,
    cancel: &CancellationToken,
) -> Result<String, ProviderError> {
    if pcm.len() < MIN_COMMIT_BYTES {
        return Ok(String::new());
    }
    let deadline = Instant::now() + TOTAL_TIMEOUT;
    let mut ws = connect(settings, language, prompt, cancel).await?;
    for chunk in pcm.chunks(APPEND_BYTES) {
        send_json(&mut ws, &append(chunk), deadline, cancel).await?;
    }
    send_json(&mut ws, &commit(), deadline, cancel).await?;
    let text = loop {
        match heard(&next_event(&mut ws, deadline, cancel).await?) {
            Heard::Completed(text) => break text.to_owned(),
            Heard::Failed => return Err(ProviderError::Upstream),
            Heard::Delta(_) | Heard::Other => {}
        }
    };
    let _ = tokio::time::timeout(std::time::Duration::from_secs(1), ws.close(None)).await;
    Ok(text)
}
