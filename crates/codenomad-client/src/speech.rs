//! Speech API client contracts: audio transcription (`POST /api/speech/transcribe`),
//! streaming TTS synthesis (`POST /api/speech/synthesize/stream`), and desktop live-voice consent.
use base64::{Engine as _, engine::general_purpose::STANDARD};
use futures_lite::StreamExt;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::{
    backend::{Backend, read_json},
    settings::speech::{SpeechTtsFormat, VoiceConversationEngine, live_voice_consent_key},
};

/// Server body limit for `POST /api/speech/transcribe` (1 MiB JSON envelope).
pub const MAX_TRANSCRIPTION_BODY_BYTES: usize = 1024 * 1024;
/// Upper bound on downloaded TTS audio per message (32 MiB).
const MAX_SYNTHESIZED_AUDIO_BYTES: usize = 32 * 1024 * 1024;
/// TTS synthesis request timeout, aligned above server-side Realtime synthesis (`120s`).
const SYNTHESIZE_REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(125);
pub const LIVE_VOICE_NOTICE_VERSION: u64 = 2;

#[derive(Clone, Debug)]
pub struct TranscribeAudioRequest {
    pub audio: Vec<u8>,
    pub mime_type: String,
    pub filename: Option<String>,
    pub language: Option<String>,
    pub prompt: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TranscriptionResponse {
    pub text: String,
    pub language: Option<String>,
    pub duration_ms: Option<i64>,
}

#[derive(Clone, Debug)]
pub struct SynthesizeSpeechRequest {
    pub text: String,
    pub format: Option<SpeechTtsFormat>,
    /// Asks for [`LIVE_PCM_MIME`] as it is made. The answer is in `format` when the server or its
    /// provider cannot.
    pub live: bool,
}

/// Mono PCM16 without a header.
pub const LIVE_PCM_MIME: &str = "audio/pcm;rate=24000";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SynthesizedAudio {
    pub bytes: Vec<u8>,
    pub mime_type: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpeechApiError {
    NotConfigured,
    PayloadTooLarge,
    InvalidRequest,
    Unsupported,
    Failed,
}

pub fn mime_type_for_tts_format(format: SpeechTtsFormat) -> &'static str {
    match format {
        SpeechTtsFormat::Mp3 => "audio/mpeg",
        SpeechTtsFormat::Wav => "audio/wav",
        SpeechTtsFormat::Opus => "audio/ogg",
        SpeechTtsFormat::Aac => "audio/aac",
    }
}

pub async fn transcribe_audio(
    backend: &Backend,
    request: TranscribeAudioRequest,
) -> Result<TranscriptionResponse, SpeechApiError> {
    if request.audio.is_empty() || request.mime_type.trim().is_empty() {
        return Err(SpeechApiError::InvalidRequest);
    }
    let audio_b64 = STANDARD.encode(&request.audio);
    let mut payload = Map::new();
    payload.insert("audioBase64".into(), json!(audio_b64));
    payload.insert("mimeType".into(), json!(request.mime_type));
    if let Some(filename) = request.filename.filter(|s| !s.trim().is_empty()) {
        payload.insert("filename".into(), json!(filename));
    }
    if let Some(language) = request.language.filter(|s| !s.trim().is_empty()) {
        payload.insert("language".into(), json!(language));
    }
    if let Some(prompt) = request.prompt.filter(|s| !s.trim().is_empty()) {
        payload.insert("prompt".into(), json!(prompt));
    }
    let body = serde_json::to_vec(&Value::Object(payload)).map_err(|_| SpeechApiError::Failed)?;
    if body.len() > MAX_TRANSCRIPTION_BODY_BYTES {
        return Err(SpeechApiError::PayloadTooLarge);
    }

    let req = backend
        .client
        .post(format!("{}api/speech/transcribe", backend.base))
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(body);
    let response = req.send().await.map_err(|_| SpeechApiError::Failed)?;
    match response.status() {
        s if s.is_success() => {}
        reqwest::StatusCode::BAD_REQUEST => return Err(SpeechApiError::InvalidRequest),
        reqwest::StatusCode::PAYLOAD_TOO_LARGE => return Err(SpeechApiError::PayloadTooLarge),
        reqwest::StatusCode::NOT_FOUND | reqwest::StatusCode::NOT_IMPLEMENTED => {
            return Err(SpeechApiError::Unsupported);
        }
        reqwest::StatusCode::SERVICE_UNAVAILABLE => return Err(SpeechApiError::NotConfigured),
        _ => return Err(SpeechApiError::Failed),
    }
    let value = read_json(response)
        .await
        .map_err(|_| SpeechApiError::Failed)?;
    let text = value
        .get("text")
        .and_then(Value::as_str)
        .ok_or(SpeechApiError::Failed)?
        .to_owned();
    let language = value
        .get("language")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let duration_ms = value.get("durationMs").and_then(Value::as_i64);
    Ok(TranscriptionResponse {
        text,
        language,
        duration_ms,
    })
}

pub async fn synthesize_speech(
    backend: &Backend,
    request: SynthesizeSpeechRequest,
) -> Result<SynthesizedAudio, SpeechApiError> {
    synthesize_stream(backend, request).await?.buffered().await
}

pub struct SpeechStream {
    pub mime_type: String,
    response: reqwest::Response,
}

impl SpeechStream {
    pub async fn buffered(self) -> Result<SynthesizedAudio, SpeechApiError> {
        let mut bytes = Vec::new();
        let mime_type = self
            .read_chunks(|chunk| {
                bytes.extend_from_slice(chunk);
                std::future::ready(Ok(()))
            })
            .await?;
        Ok(SynthesizedAudio { bytes, mime_type })
    }

    /// Await each append before pulling the next fragment from the same response.
    pub async fn read_chunks<F: Future<Output = Result<(), SpeechApiError>>>(
        self,
        mut append: impl FnMut(&[u8]) -> F,
    ) -> Result<String, SpeechApiError> {
        let mut chunks = self.response.bytes_stream();
        let mut total = 0usize;
        while let Some(chunk) = chunks.next().await {
            let chunk = chunk.map_err(|_| SpeechApiError::Failed)?;
            total = total.saturating_add(chunk.len());
            if total > MAX_SYNTHESIZED_AUDIO_BYTES {
                return Err(SpeechApiError::PayloadTooLarge);
            }
            if !chunk.is_empty() {
                append(&chunk).await?;
            }
        }
        if total == 0 {
            return Err(SpeechApiError::Failed);
        }
        Ok(self.mime_type)
    }
}

pub async fn synthesize_stream(
    backend: &Backend,
    request: SynthesizeSpeechRequest,
) -> Result<SpeechStream, SpeechApiError> {
    let trimmed = request.text.trim();
    if trimmed.is_empty() {
        return Err(SpeechApiError::InvalidRequest);
    }
    let mut payload = Map::new();
    payload.insert("text".into(), json!(trimmed));
    if let Some(format) = request.format {
        payload.insert("format".into(), json!(format.as_str()));
    }
    if request.live {
        payload.insert("live".into(), json!(true));
    }
    let fallback_mime = mime_type_for_tts_format(request.format.unwrap_or(SpeechTtsFormat::Mp3));

    let req = backend
        .client
        .post(format!("{}api/speech/synthesize/stream", backend.base))
        .timeout(SYNTHESIZE_REQUEST_TIMEOUT)
        .json(&Value::Object(payload));
    let response = req.send().await.map_err(|_| SpeechApiError::Failed)?;
    match response.status() {
        s if s.is_success() => {}
        reqwest::StatusCode::BAD_REQUEST => return Err(SpeechApiError::InvalidRequest),
        reqwest::StatusCode::NOT_FOUND | reqwest::StatusCode::NOT_IMPLEMENTED => {
            return Err(SpeechApiError::Unsupported);
        }
        reqwest::StatusCode::SERVICE_UNAVAILABLE => return Err(SpeechApiError::NotConfigured),
        _ => return Err(SpeechApiError::Failed),
    }
    let mime_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback_mime)
        .to_owned();
    if let Some(len) = response
        .headers()
        .get(reqwest::header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
        && len > MAX_SYNTHESIZED_AUDIO_BYTES as u64
    {
        return Err(SpeechApiError::PayloadTooLarge);
    }
    Ok(SpeechStream {
        mime_type,
        response,
    })
}

/// Computes lowercase hex SHA-256 of an in-memory byte slice.
pub fn sha256_bytes_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// Streams a regular non-symlink file and returns its lowercase hex SHA-256 digest,
/// failing if its exact byte count differs from `expected_len`.
#[cfg(not(target_arch = "wasm32"))]
pub fn sha256_file_hex(path: &std::path::Path, expected_len: u64) -> std::io::Result<String> {
    sha256_file_hex_cancellable(path, expected_len, || false)
}

/// Streams a regular non-symlink file and returns its lowercase hex SHA-256 digest,
/// failing if its exact byte count differs from `expected_len` or returning `Interrupted`
/// once `cancelled()` becomes true (dropping the file handle before returning).
#[cfg(not(target_arch = "wasm32"))]
pub fn sha256_file_hex_cancellable(
    path: &std::path::Path,
    expected_len: u64,
    mut cancelled: impl FnMut() -> bool,
) -> std::io::Result<String> {
    use std::io::Read;
    if cancelled() {
        return Err(std::io::Error::from(std::io::ErrorKind::Interrupted));
    }
    let link_meta = std::fs::symlink_metadata(path)?;
    if link_meta.file_type().is_symlink() || !link_meta.is_file() || link_meta.len() != expected_len
    {
        return Err(std::io::Error::from(std::io::ErrorKind::InvalidData));
    }
    let mut file = std::fs::File::open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.len() != expected_len {
        return Err(std::io::Error::from(std::io::ErrorKind::InvalidData));
    }
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    let mut total = 0u64;
    loop {
        if cancelled() {
            return Err(std::io::Error::from(std::io::ErrorKind::Interrupted));
        }
        let n = match file.read(&mut buf) {
            Ok(n) => n,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        };
        if n == 0 {
            break;
        }
        total = total.saturating_add(n as u64);
        if total > expected_len {
            return Err(std::io::Error::from(std::io::ErrorKind::InvalidData));
        }
        hasher.update(&buf[..n]);
    }
    if total != expected_len {
        return Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof));
    }
    Ok(format!("{:x}", hasher.finalize()))
}

pub async fn save_live_voice_consent(
    backend: &Backend,
    engine: VoiceConversationEngine,
    direct: bool,
    conversations: bool,
) -> Result<(), SpeechApiError> {
    if engine == VoiceConversationEngine::Classic {
        return Err(SpeechApiError::InvalidRequest);
    }
    let response = backend
        .client
        .put(format!("{}api/speech/conversation/consent", backend.base))
        .json(&json!({ "engine": live_voice_consent_key(engine, direct, conversations), "version": LIVE_VOICE_NOTICE_VERSION }))
        .send()
        .await
        .map_err(|_| SpeechApiError::Failed)?;
    match response.status() {
        s if s.is_success() => Ok(()),
        reqwest::StatusCode::BAD_REQUEST => Err(SpeechApiError::InvalidRequest),
        reqwest::StatusCode::NOT_FOUND | reqwest::StatusCode::NOT_IMPLEMENTED => {
            Err(SpeechApiError::Unsupported)
        }
        _ => Err(SpeechApiError::Failed),
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::http::Http;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    fn test_backend(base: String) -> Backend {
        Backend {
            client: Http::new().unwrap(),
            base,
            workspace: "ws_1".into(),
            session: "ses_1".into(),
            session_directory: None,
            client_id: "client_1".into(),
            fresh_mode: false,
        }
    }

    async fn serve_once(
        status: &str,
        content_type: &str,
        body: Vec<u8>,
    ) -> (String, tokio::task::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let status = status.to_owned();
        let content_type = content_type.to_owned();
        let task = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 64 * 1024];
            let n = stream.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..n]).into_owned();
            let head = format!(
                "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            stream.write_all(head.as_bytes()).await.unwrap();
            stream.write_all(&body).await.unwrap();
            let _ = stream.shutdown().await;
            req
        });
        (format!("http://{addr}/"), task)
    }

    #[test]
    fn transcribe_and_synthesize_round_trip() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let (base, req_task) = serve_once(
                "200 OK",
                "application/json",
                br#"{"text":"bonjour rune","language":"fr","durationMs":420}"#.to_vec(),
            )
            .await;
            let backend = test_backend(base);
            let res = transcribe_audio(
                &backend,
                TranscribeAudioRequest {
                    audio: vec![1, 2, 3, 4],
                    mime_type: "audio/wav".into(),
                    filename: Some("dictation.wav".into()),
                    language: Some("fr".into()),
                    prompt: None,
                },
            )
            .await
            .unwrap();
            assert_eq!(res.text, "bonjour rune");
            assert_eq!(res.language.as_deref(), Some("fr"));
            assert_eq!(res.duration_ms, Some(420));
            let raw_req = req_task.await.unwrap();
            assert!(raw_req.starts_with("POST /api/speech/transcribe "));
            assert!(raw_req.contains("AQIDBA=="));

            let (base_tts, tts_task) =
                serve_once("200 OK", "audio/wav", b"RIFFfakewavdata".to_vec()).await;
            let backend_tts = test_backend(base_tts);
            let audio = synthesize_speech(
                &backend_tts,
                SynthesizeSpeechRequest {
                    text: "Hello world".into(),
                    format: Some(SpeechTtsFormat::Wav),
                    live: false,
                },
            )
            .await
            .unwrap();
            assert_eq!(audio.mime_type, "audio/wav");
            assert_eq!(audio.bytes, b"RIFFfakewavdata");
            let raw_tts = tts_task.await.unwrap();
            assert!(raw_tts.starts_with("POST /api/speech/synthesize/stream "));
            assert!(raw_tts.contains(r#""format":"wav""#));
        });
    }
}
