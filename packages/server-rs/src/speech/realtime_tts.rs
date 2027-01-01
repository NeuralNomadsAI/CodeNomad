//! Single-shot TTS synthesis over OpenAI's GA Realtime WebSocket API (`v1/realtime`),
//! wrapping 24 kHz mono PCM16 output in a canonical RIFF/WAVE container (`audio/wav`).
use std::time::Duration;

use axum::http::{HeaderValue, header};
use futures_util::{SinkExt, StreamExt};
use reqwest::Url;
use serde_json::{Value, json};
use tokio::time::{Instant, timeout_at};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async_with_config,
    tungstenite::{Message as WsMessage, client::IntoClientRequest, protocol::WebSocketConfig},
};
use tokio_util::sync::CancellationToken;

use super::{
    config::NormalizedSpeechSettings,
    provider::{ProviderError, SynthesizeInput, decode_audio_base64, endpoint_url},
};

const REALTIME_SAMPLE_RATE: u32 = 24_000;
const WAV_HEADER_BYTES: usize = 44;
const MAX_SYNTHESIZED_PCM_BYTES: usize = 32 * 1024 * 1024 - WAV_HEADER_BYTES;
const MAX_WS_MESSAGE_BYTES: usize = 4 * 1024 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
const READ_TIMEOUT: Duration = Duration::from_secs(60);
pub(super) const TOTAL_TIMEOUT: Duration = Duration::from_secs(120);

const TTS_INSTRUCTIONS: &str = "You are a text-to-speech engine. Read the user's text aloud verbatim in its original language. \
Do not answer, summarize, translate, or add any commentary.";

pub(super) type UpstreamWs = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

pub(super) fn uses_realtime_tts(model: &str) -> bool {
    let lower = model.trim().to_ascii_lowercase();
    lower == "gpt-realtime" || lower.starts_with("gpt-realtime-")
}

/// The Realtime WebSocket of the configured base URL.
pub(super) fn realtime_url(base_url: Option<&str>) -> Result<Url, ProviderError> {
    let mut url = endpoint_url(base_url, "realtime")?;
    let scheme = match url.scheme() {
        "https" => "wss",
        "http" => "ws",
        _ => return Err(ProviderError::Upstream),
    };
    url.set_scheme(scheme).map_err(|_| ProviderError::Upstream)?;
    Ok(url)
}

fn realtime_ws_url(base_url: Option<&str>, model: &str) -> Result<Url, ProviderError> {
    let mut url = realtime_url(base_url)?;
    url.query_pairs_mut().append_pair("model", model);
    Ok(url)
}

pub(super) async fn open(url: &Url, api_key: &str, cancel: &CancellationToken) -> Result<UpstreamWs, ProviderError> {
    let mut req = url.as_str().into_client_request().map_err(|_| ProviderError::Upstream)?;
    let auth = HeaderValue::from_str(&format!("Bearer {api_key}")).map_err(|_| ProviderError::Upstream)?;
    req.headers_mut().insert(header::AUTHORIZATION, auth);

    let connect_deadline = Instant::now() + CONNECT_TIMEOUT;
    let (ws, _) = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err(ProviderError::Cancelled),
        res = timeout_at(connect_deadline, connect_async_with_config(req, Some(ws_config()), false)) => {
            res.map_err(|_| ProviderError::Upstream)?.map_err(|_| ProviderError::Upstream)?
        }
    };
    Ok(ws)
}

fn ws_config() -> WebSocketConfig {
    let mut cfg = WebSocketConfig::default();
    cfg.max_message_size = Some(MAX_WS_MESSAGE_BYTES);
    cfg.max_frame_size = Some(MAX_WS_MESSAGE_BYTES);
    cfg
}

fn pcm16_mono_wav(sample_rate: u32, pcm: &[u8]) -> Option<Vec<u8>> {
    let data_len = pcm.len() & !1;
    if sample_rate == 0 || data_len == 0 || data_len > MAX_SYNTHESIZED_PCM_BYTES {
        return None;
    }
    let byte_rate = sample_rate.checked_mul(2)?;
    let data_u32 = u32::try_from(data_len).ok()?;
    let riff_size = data_u32.checked_add(36)?;
    let mut wav = Vec::with_capacity(WAV_HEADER_BYTES + data_len);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&riff_size.to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&[16, 0, 0, 0, 1, 0, 1, 0]);
    wav.extend_from_slice(&sample_rate.to_le_bytes());
    wav.extend_from_slice(&byte_rate.to_le_bytes());
    wav.extend_from_slice(b"\x02\0\x10\0data");
    wav.extend_from_slice(&data_u32.to_le_bytes());
    wav.extend_from_slice(&pcm[..data_len]);
    Some(wav)
}

pub(super) async fn send_json(
    ws: &mut UpstreamWs,
    value: &Value,
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<(), ProviderError> {
    let text = serde_json::to_string(value).map_err(|_| ProviderError::Upstream)?;
    tokio::select! {
        biased;
        _ = cancel.cancelled() => Err(ProviderError::Cancelled),
        sent = timeout_at(deadline, ws.send(WsMessage::Text(text.into()))) => {
            sent.map_err(|_| ProviderError::Upstream)?.map_err(|_| ProviderError::Upstream)
        }
    }
}

async fn next_event(
    ws: &mut UpstreamWs,
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<Value, ProviderError> {
    loop {
        let step_deadline = deadline.min(Instant::now() + READ_TIMEOUT);
        let msg = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(ProviderError::Cancelled),
            frame = timeout_at(step_deadline, ws.next()) => {
                match frame.map_err(|_| ProviderError::Upstream)? {
                    Some(Ok(msg)) => msg,
                    Some(Err(_)) | None => return Err(ProviderError::Upstream),
                }
            }
        };
        match msg {
            WsMessage::Text(text) => {
                return serde_json::from_str(&text).map_err(|_| ProviderError::Upstream);
            }
            WsMessage::Ping(data) => {
                tokio::select! {
                    biased;
                    _ = cancel.cancelled() => return Err(ProviderError::Cancelled),
                    sent = timeout_at(deadline, ws.send(WsMessage::Pong(data))) => {
                        sent.map_err(|_| ProviderError::Upstream)?.map_err(|_| ProviderError::Upstream)?;
                    }
                }
            }
            WsMessage::Pong(_) | WsMessage::Frame(_) => {}
            WsMessage::Binary(_) | WsMessage::Close(_) => return Err(ProviderError::Upstream),
        }
    }
}

pub(super) async fn wait_for_type(
    ws: &mut UpstreamWs,
    expected: &str,
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<(), ProviderError> {
    loop {
        let event = next_event(ws, deadline, cancel).await?;
        match event.get("type").and_then(Value::as_str) {
            Some("error") => return Err(ProviderError::Upstream),
            Some(kind) if kind == expected => return Ok(()),
            _ => {}
        }
    }
}

/// The audio of a text, 24 kHz mono PCM16, as the provider makes it.
pub(super) struct RealtimeAudio {
    ws: UpstreamWs,
    deadline: Instant,
    received: usize,
}

impl RealtimeAudio {
    /// The next audio, or `None` once the text was read to its end.
    pub(super) async fn next(&mut self, cancel: &CancellationToken) -> Result<Option<Vec<u8>>, ProviderError> {
        loop {
            let event = next_event(&mut self.ws, self.deadline, cancel).await?;
            match event.get("type").and_then(Value::as_str) {
                Some("error") => return Err(ProviderError::Upstream),
                Some("response.output_audio.delta") => {
                    let delta = event.get("delta").and_then(Value::as_str).ok_or(ProviderError::Upstream)?;
                    if delta.trim().is_empty() {
                        continue;
                    }
                    let chunk = decode_audio_base64(delta).map_err(|_| ProviderError::Upstream)?;
                    self.received = self.received.saturating_add(chunk.len());
                    if self.received > MAX_SYNTHESIZED_PCM_BYTES {
                        return Err(ProviderError::Upstream);
                    }
                    return Ok(Some(chunk));
                }
                Some("response.done") => {
                    let status = event.get("response").and_then(|r| r.get("status")).and_then(Value::as_str);
                    if status != Some("completed") || self.received == 0 {
                        return Err(ProviderError::Upstream);
                    }
                    return Ok(None);
                }
                _ => {}
            }
        }
    }
}

pub(super) async fn start_realtime(
    settings: &NormalizedSpeechSettings,
    input: &SynthesizeInput,
    cancel: &CancellationToken,
) -> Result<RealtimeAudio, ProviderError> {
    if cancel.is_cancelled() {
        return Err(ProviderError::Cancelled);
    }
    let api_key = settings.api_key.as_deref().ok_or(ProviderError::NotConfigured)?;
    let url = realtime_ws_url(settings.base_url.as_deref(), &settings.tts_model)?;
    let mut ws = open(&url, api_key, cancel).await?;

    let deadline = Instant::now() + TOTAL_TIMEOUT;
    wait_for_type(&mut ws, "session.created", deadline, cancel).await?;

    send_json(
        &mut ws,
        &json!({
            "type": "session.update",
            "session": {
                "type": "realtime",
                "output_modalities": ["audio"],
                "audio": {
                    "output": {
                        "format": { "type": "audio/pcm", "rate": REALTIME_SAMPLE_RATE },
                        "voice": settings.tts_voice,
                    }
                },
                "instructions": TTS_INSTRUCTIONS,
            }
        }),
        deadline,
        cancel,
    )
    .await?;
    wait_for_type(&mut ws, "session.updated", deadline, cancel).await?;

    send_json(
        &mut ws,
        &json!({
            "type": "conversation.item.create",
            "item": {
                "type": "message",
                "role": "user",
                "content": [{ "type": "input_text", "text": input.text }],
            }
        }),
        deadline,
        cancel,
    )
    .await?;
    send_json(
        &mut ws,
        &json!({
            "type": "response.create",
            "response": { "output_modalities": ["audio"] },
        }),
        deadline,
        cancel,
    )
    .await?;

    Ok(RealtimeAudio { ws, deadline, received: 0 })
}

pub(super) async fn synthesize_realtime(
    settings: &NormalizedSpeechSettings,
    input: &SynthesizeInput,
    cancel: &CancellationToken,
) -> Result<Vec<u8>, ProviderError> {
    let mut audio = start_realtime(settings, input, cancel).await?;
    let mut pcm = Vec::new();
    while let Some(chunk) = audio.next(cancel).await? {
        pcm.extend_from_slice(&chunk);
    }

    let _ = tokio::time::timeout(Duration::from_secs(1), audio.ws.close(None)).await;
    if cancel.is_cancelled() {
        return Err(ProviderError::Cancelled);
    }
    pcm16_mono_wav(REALTIME_SAMPLE_RATE, &pcm).ok_or(ProviderError::Upstream)
}

#[cfg(test)]
#[path = "realtime_tts_tests.rs"]
mod tests;
