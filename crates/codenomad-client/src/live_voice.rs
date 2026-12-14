//! Native + Web WebSocket client for `/api/speech/conversation/live`.
//! Speaks the exact JSON wire contract defined in `packages/server-rs/src/speech/live/contract.rs`.
use serde_json::{Map, Value, json};

use crate::{
    Receiver, Sender, Wake,
    backend::Backend,
    bounded,
    settings::speech::{VoiceConversationEngine, VoiceConversationProvider, js_trim},
};

pub const LIVE_VOICE_PATH: &str = "api/speech/conversation/live";
pub const LIVE_VOICE_OUTPUT_RATE: u32 = 24_000;
pub const LIVE_VOICE_PROVIDER_BYTES: usize = 256 * 1024;
pub const LIVE_VOICE_IDLE_MS: u64 = 2 * 60_000;
pub const LIVE_VOICE_ABSOLUTE_MS: u64 = 8 * 60_000;
pub const LIVE_VOICE_ESTABLISH_MS: u64 = 10_000;
pub const LIVE_VOICE_MAX_CALLS: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LiveVoiceEngine {
    GeminiLive,
    OpenAiRealtime,
}

impl LiveVoiceEngine {
    pub fn from_conversation(engine: VoiceConversationEngine) -> Option<Self> {
        match engine {
            VoiceConversationEngine::Classic => None,
            VoiceConversationEngine::GeminiLive => Some(Self::GeminiLive),
            VoiceConversationEngine::OpenAiRealtime => Some(Self::OpenAiRealtime),
        }
    }

    pub fn as_conversation(self) -> VoiceConversationEngine {
        match self {
            Self::GeminiLive => VoiceConversationEngine::GeminiLive,
            Self::OpenAiRealtime => VoiceConversationEngine::OpenAiRealtime,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::GeminiLive => "gemini-live",
            Self::OpenAiRealtime => "openai-realtime",
        }
    }

    pub fn provider(self) -> VoiceConversationProvider {
        match self {
            Self::GeminiLive => VoiceConversationProvider::GeminiLive,
            Self::OpenAiRealtime => VoiceConversationProvider::OpenAiRealtime,
        }
    }

    pub fn input_rate(self) -> u32 {
        match self {
            Self::GeminiLive => 16_000,
            Self::OpenAiRealtime => 24_000,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveVoiceContext {
    pub project: String,
    pub branch: String,
    pub worktree: String,
    pub title: String,
    pub status: &'static str,
}

impl LiveVoiceContext {
    pub fn to_json(&self) -> Value {
        let clip = |s: &str| -> String {
            let mut units = 0;
            s.chars()
                .take_while(|ch| {
                    units += ch.len_utf16();
                    units <= 256
                })
                .collect()
        };
        json!({
            "project": clip(&self.project),
            "branch": clip(&self.branch),
            "worktree": clip(&self.worktree),
            "title": clip(&self.title),
            "status": self.status,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LiveVoiceTool {
    SendToAgent { text: String },
    GetSessionStatus,
    GetLastReply,
    GetRecentErrors,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LiveVoiceClientMessage {
    Start {
        context: LiveVoiceContext,
    },
    Audio {
        pcm: String,
    },
    AudioEnd,
    Interrupt {
        response_id: String,
    },
    Truncate {
        item_id: String,
        content_index: u32,
        audio_end_ms: u64,
    },
    ToolResult {
        id: String,
        output: String,
    },
    Stop,
}

impl LiveVoiceClientMessage {
    pub fn to_json_string(&self) -> String {
        let value = match self {
            Self::Start { context } => json!({ "type": "start", "context": context.to_json() }),
            Self::Audio { pcm } => json!({ "type": "audio", "pcm": pcm }),
            Self::AudioEnd => json!({ "type": "audio-end" }),
            Self::Interrupt { response_id } => {
                json!({ "type": "interrupt", "responseId": response_id })
            }
            Self::Truncate {
                item_id,
                content_index,
                audio_end_ms,
            } => json!({
                "type": "truncate",
                "itemId": item_id,
                "contentIndex": content_index,
                "audioEndMs": audio_end_ms,
            }),
            Self::ToolResult { id, output } => {
                json!({ "type": "tool-result", "id": id, "output": output })
            }
            Self::Stop => json!({ "type": "stop" }),
        };
        value.to_string()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LiveVoiceTranscriptRole {
    User,
    Assistant,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LiveVoiceServerMessage {
    Ready {
        input_rate: u32,
        output_rate: u32,
    },
    SpeechStart,
    Thinking {
        response_id: Option<String>,
    },
    Audio {
        pcm: String,
        item_id: Option<String>,
        content_index: Option<u32>,
    },
    Transcript {
        role: LiveVoiceTranscriptRole,
        text: String,
        finalized: bool,
        item_id: Option<String>,
        replace: bool,
    },
    ItemOrder {
        item_id: String,
        previous_item_id: Option<Option<String>>,
    },
    TurnComplete {
        thinking: bool,
    },
    Activity,
    Interrupted,
    ToolCall {
        id: String,
        response_id: Option<String>,
        tool: LiveVoiceTool,
    },
    ToolCancel {
        id: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LiveVoiceCloseReason {
    Stopped,
    Connection,
    Unconfigured,
    Busy,
    SetupTimeout,
    Idle,
    Duration,
    Limit,
    InvalidMessage,
    ProviderError,
    ProviderDisconnected,
    Revoked,
}

impl LiveVoiceCloseReason {
    pub fn from_close_frame(code: u16, reason: &str) -> Self {
        if code == 1000 && reason == "stopped" {
            return Self::Stopped;
        }
        if code != 4000 {
            return Self::Connection;
        }
        match reason {
            "stopped" => Self::Stopped,
            "connection" => Self::Connection,
            "unconfigured" => Self::Unconfigured,
            "busy" => Self::Busy,
            "setup-timeout" => Self::SetupTimeout,
            "idle" => Self::Idle,
            "duration" => Self::Duration,
            "limit" => Self::Limit,
            "invalid-message" => Self::InvalidMessage,
            "provider-error" => Self::ProviderError,
            "provider-disconnected" => Self::ProviderDisconnected,
            "revoked" => Self::Revoked,
            _ => Self::Connection,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LiveVoiceEvent {
    Connected,
    Message(LiveVoiceServerMessage),
    Closed(LiveVoiceCloseReason),
}

fn valid_identifier(value: Option<&Value>) -> Option<&str> {
    let s = value?.as_str()?;
    (!s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-')))
    .then_some(s)
}

fn parse_tool(name: Option<&Value>, args: Option<&Value>) -> Option<LiveVoiceTool> {
    let name = name?.as_str()?;
    let obj = args?.as_object()?;
    match name {
        "send_to_agent" => {
            let text = obj.get("text")?.as_str()?;
            if js_trim(text).is_empty() || text.len() > 4096 {
                return None;
            }
            Some(LiveVoiceTool::SendToAgent {
                text: text.to_owned(),
            })
        }
        "get_session_status" if obj.is_empty() => Some(LiveVoiceTool::GetSessionStatus),
        "get_last_reply" if obj.is_empty() => Some(LiveVoiceTool::GetLastReply),
        "get_recent_errors" if obj.is_empty() => Some(LiveVoiceTool::GetRecentErrors),
        _ => None,
    }
}

pub fn parse_server_message(engine: LiveVoiceEngine, raw: &str) -> Option<LiveVoiceServerMessage> {
    let value: Value = serde_json::from_str(raw).ok()?;
    let obj: &Map<String, Value> = value.as_object()?;
    match obj.get("type")?.as_str()? {
        "ready" => {
            let input_rate = obj.get("inputRate")?.as_u64()? as u32;
            let output_rate = obj.get("outputRate")?.as_u64()? as u32;
            if input_rate != engine.input_rate() || output_rate != LIVE_VOICE_OUTPUT_RATE {
                return None;
            }
            Some(LiveVoiceServerMessage::Ready {
                input_rate,
                output_rate,
            })
        }
        "activity" => Some(LiveVoiceServerMessage::Activity),
        "speech-start" => Some(LiveVoiceServerMessage::SpeechStart),
        "thinking" => {
            let response_id = match obj.get("responseId") {
                None => None,
                Some(v) => Some(valid_identifier(Some(v))?.to_owned()),
            };
            Some(LiveVoiceServerMessage::Thinking { response_id })
        }
        "audio" => {
            let pcm = obj.get("pcm")?.as_str()?;
            if pcm.is_empty() {
                return None;
            }
            let item_id = match obj.get("itemId") {
                None => None,
                Some(v) => Some(valid_identifier(Some(v))?.to_owned()),
            };
            let content_index = match obj.get("contentIndex") {
                None => None,
                Some(v) => Some(v.as_u64().filter(|n| *n <= 32)? as u32),
            };
            Some(LiveVoiceServerMessage::Audio {
                pcm: pcm.to_owned(),
                item_id,
                content_index,
            })
        }
        "transcript" => {
            let role = match obj.get("role")?.as_str()? {
                "user" => LiveVoiceTranscriptRole::User,
                "assistant" => LiveVoiceTranscriptRole::Assistant,
                _ => return None,
            };
            let text = obj.get("text")?.as_str()?.to_owned();
            let finalized = obj.get("final")?.as_bool()?;
            let item_id = match obj.get("itemId") {
                None => None,
                Some(v) => Some(valid_identifier(Some(v))?.to_owned()),
            };
            let replace = match obj.get("replace") {
                None => false,
                Some(Value::Bool(true)) => true,
                Some(_) => return None,
            };
            Some(LiveVoiceServerMessage::Transcript {
                role,
                text,
                finalized,
                item_id,
                replace,
            })
        }
        "item-order" => {
            if engine != LiveVoiceEngine::OpenAiRealtime {
                return None;
            }
            let item_id = valid_identifier(obj.get("itemId"))?.to_owned();
            let previous_item_id = match obj.get("previousItemId") {
                None => None,
                Some(Value::Null) => Some(None),
                Some(v) => Some(Some(valid_identifier(Some(v))?.to_owned())),
            };
            Some(LiveVoiceServerMessage::ItemOrder {
                item_id,
                previous_item_id,
            })
        }
        "turn-complete" => {
            let thinking = match obj.get("thinking") {
                None => false,
                Some(Value::Bool(true)) if engine == LiveVoiceEngine::GeminiLive => true,
                Some(_) => return None,
            };
            Some(LiveVoiceServerMessage::TurnComplete { thinking })
        }
        "interrupted" => Some(LiveVoiceServerMessage::Interrupted),
        "tool-cancel" => {
            let id = valid_identifier(obj.get("id"))?.to_owned();
            Some(LiveVoiceServerMessage::ToolCancel { id })
        }
        "tool-call" => {
            let id = valid_identifier(obj.get("id"))?.to_owned();
            let tool = parse_tool(obj.get("name"), obj.get("arguments"))?;
            let response_id = if engine == LiveVoiceEngine::OpenAiRealtime {
                Some(valid_identifier(obj.get("responseId"))?.to_owned())
            } else {
                None
            };
            Some(LiveVoiceServerMessage::ToolCall {
                id,
                response_id,
                tool,
            })
        }
        _ => None,
    }
}

pub struct LiveVoiceSocket {
    pub events: Receiver<LiveVoiceEvent>,
    outbound: Sender<OutboundCommand>,
    test_outbound: Option<Sender<String>>,
    close_fn: Option<Box<dyn FnOnce() + Send>>,
}

enum OutboundCommand {
    Text(String),
    Close,
}

impl LiveVoiceSocket {
    fn new(
        events: Receiver<LiveVoiceEvent>,
        outbound: Sender<OutboundCommand>,
        close_fn: Option<Box<dyn FnOnce() + Send>>,
    ) -> Self {
        Self {
            events,
            outbound,
            test_outbound: None,
            close_fn,
        }
    }

    pub fn send(&self, message: &LiveVoiceClientMessage) -> bool {
        let text = message.to_json_string();
        if let Some(out) = &self.test_outbound {
            return out.try_send(text).is_ok();
        }
        self.outbound.try_send(OutboundCommand::Text(text)).is_ok()
    }

    pub fn close(&mut self) {
        let _ = self.outbound.try_send(OutboundCommand::Close);
        self.outbound.close();
        if let Some(out) = &self.test_outbound {
            out.close();
        }
        if let Some(close) = self.close_fn.take() {
            close();
        }
    }

    #[doc(hidden)]
    pub fn from_test_channels(
        events: Receiver<LiveVoiceEvent>,
        outbound_tx: Sender<String>,
    ) -> Self {
        let (cmd_tx, _cmd_rx) = bounded::<OutboundCommand>(1);
        let close_out = outbound_tx.clone();
        Self {
            events,
            outbound: cmd_tx,
            test_outbound: Some(outbound_tx),
            close_fn: Some(Box::new(move || {
                close_out.close();
            })),
        }
    }
}

impl Drop for LiveVoiceSocket {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub fn connect_native(
    backend: &Backend,
    engine: LiveVoiceEngine,
    wake: Wake,
) -> (
    LiveVoiceSocket,
    std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'static>>,
) {
    native::connect_task(backend, engine, wake)
}

#[cfg(any(target_arch = "wasm32", test))]
pub fn connect(backend: &Backend, engine: LiveVoiceEngine, wake: Wake) -> LiveVoiceSocket {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let (sock, task) = native::connect_task(backend, engine, wake);
        tokio::spawn(task);
        sock
    }
    #[cfg(target_arch = "wasm32")]
    {
        web::connect(backend, engine, wake)
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use super::*;
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

    const WS_GUID: &[u8] = b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

    /// Minimal RFC 3174 SHA-1 used exclusively for the RFC 6455 `Sec-WebSocket-Accept` digest.
    pub(super) fn sha1(data: &[u8]) -> [u8; 20] {
        let mut h: [u32; 5] = [
            0x6745_2301,
            0xEFCD_AB89,
            0x98BA_DCFE,
            0x1032_5476,
            0xC3D2_E1F0,
        ];
        let bit_len = (data.len() as u64).wrapping_mul(8);
        let mut msg = Vec::with_capacity((data.len() + 9).div_ceil(64) * 64);
        msg.extend_from_slice(data);
        msg.push(0x80);
        while msg.len() % 64 != 56 {
            msg.push(0);
        }
        msg.extend_from_slice(&bit_len.to_be_bytes());
        for chunk in msg.chunks_exact(64) {
            let mut w = [0u32; 80];
            for (i, word) in chunk.chunks_exact(4).enumerate() {
                w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
            }
            for i in 16..80 {
                w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
            }
            let [mut a, mut b, mut c, mut d, mut e] = h;
            for (i, &wi) in w.iter().enumerate() {
                let (f, k) = match i {
                    0..=19 => ((b & c) | ((!b) & d), 0x5A82_7999u32),
                    20..=39 => (b ^ c ^ d, 0x6ED9_EBA1u32),
                    40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                    _ => (b ^ c ^ d, 0xCA62_C1D6),
                };
                let temp = a
                    .rotate_left(5)
                    .wrapping_add(f)
                    .wrapping_add(e)
                    .wrapping_add(k)
                    .wrapping_add(wi);
                e = d;
                d = c;
                c = b.rotate_left(30);
                b = a;
                a = temp;
            }
            h[0] = h[0].wrapping_add(a);
            h[1] = h[1].wrapping_add(b);
            h[2] = h[2].wrapping_add(c);
            h[3] = h[3].wrapping_add(d);
            h[4] = h[4].wrapping_add(e);
        }
        let mut out = [0u8; 20];
        for (i, word) in h.iter().enumerate() {
            out[i * 4..(i + 1) * 4].copy_from_slice(&word.to_be_bytes());
        }
        out
    }

    pub(super) fn accept_key(client_key: &str) -> String {
        let mut input = Vec::with_capacity(client_key.len() + WS_GUID.len());
        input.extend_from_slice(client_key.as_bytes());
        input.extend_from_slice(WS_GUID);
        STANDARD.encode(sha1(&input))
    }

    pub(super) async fn write_masked_frame<W: AsyncWrite + Unpin>(
        writer: &mut W,
        opcode: u8,
        payload: &[u8],
    ) -> std::io::Result<()> {
        let mut mask = [0u8; 4];
        getrandom::fill(&mut mask).map_err(|_| std::io::Error::other("rng failed"))?;
        let mut header = Vec::with_capacity(14 + payload.len());
        header.push(0x80 | (opcode & 0x0F));
        let len = payload.len();
        if len < 126 {
            header.push(0x80 | (len as u8));
        } else if len <= u16::MAX as usize {
            header.push(0x80 | 126);
            header.extend_from_slice(&(len as u16).to_be_bytes());
        } else {
            header.push(0x80 | 127);
            header.extend_from_slice(&(len as u64).to_be_bytes());
        }
        header.extend_from_slice(&mask);
        for (i, &byte) in payload.iter().enumerate() {
            header.push(byte ^ mask[i & 3]);
        }
        writer.write_all(&header).await?;
        writer.flush().await
    }

    enum RawFrame {
        Text(String),
        Ping(Vec<u8>),
        Pong,
        Close(u16, String),
        Invalid,
    }

    async fn read_next_frame<R: AsyncRead + Unpin>(
        reader: &mut R,
        fragment_buf: &mut Vec<u8>,
        in_fragment: &mut bool,
    ) -> std::io::Result<RawFrame> {
        loop {
            let mut head = [0u8; 2];
            reader.read_exact(&mut head).await?;
            let fin = (head[0] & 0x80) != 0;
            let rsv = head[0] & 0x70;
            let opcode = head[0] & 0x0F;
            let masked = (head[1] & 0x80) != 0;
            if rsv != 0 || masked {
                return Ok(RawFrame::Invalid);
            }
            let len_code = head[1] & 0x7F;
            let len: usize = if len_code < 126 {
                len_code as usize
            } else if len_code == 126 {
                let mut ext = [0u8; 2];
                reader.read_exact(&mut ext).await?;
                u16::from_be_bytes(ext) as usize
            } else {
                let mut ext = [0u8; 8];
                reader.read_exact(&mut ext).await?;
                let raw = u64::from_be_bytes(ext);
                if raw > LIVE_VOICE_PROVIDER_BYTES as u64 {
                    return Ok(RawFrame::Invalid);
                }
                raw as usize
            };
            if len > LIVE_VOICE_PROVIDER_BYTES {
                return Ok(RawFrame::Invalid);
            }
            let mut payload = vec![0u8; len];
            if len > 0 {
                reader.read_exact(&mut payload).await?;
            }
            match opcode {
                0x8 => {
                    if !fin || len > 125 {
                        return Ok(RawFrame::Invalid);
                    }
                    if payload.len() == 1 {
                        return Ok(RawFrame::Invalid);
                    }
                    let (code, reason) = if payload.len() >= 2 {
                        let code = u16::from_be_bytes([payload[0], payload[1]]);
                        let Ok(reason) = String::from_utf8(payload[2..].to_vec()) else {
                            return Ok(RawFrame::Invalid);
                        };
                        (code, reason)
                    } else {
                        (1005, String::new())
                    };
                    return Ok(RawFrame::Close(code, reason));
                }
                0x9 => {
                    if !fin || len > 125 {
                        return Ok(RawFrame::Invalid);
                    }
                    return Ok(RawFrame::Ping(payload));
                }
                0xA => {
                    if !fin || len > 125 {
                        return Ok(RawFrame::Invalid);
                    }
                    return Ok(RawFrame::Pong);
                }
                0x1 => {
                    if *in_fragment {
                        return Ok(RawFrame::Invalid);
                    }
                    if fin {
                        let Ok(text) = String::from_utf8(payload) else {
                            return Ok(RawFrame::Invalid);
                        };
                        return Ok(RawFrame::Text(text));
                    }
                    fragment_buf.clear();
                    fragment_buf.extend_from_slice(&payload);
                    *in_fragment = true;
                }
                0x0 => {
                    if !*in_fragment {
                        return Ok(RawFrame::Invalid);
                    }
                    if fragment_buf.len().saturating_add(payload.len()) > LIVE_VOICE_PROVIDER_BYTES
                    {
                        return Ok(RawFrame::Invalid);
                    }
                    fragment_buf.extend_from_slice(&payload);
                    if fin {
                        *in_fragment = false;
                        let bytes = std::mem::take(fragment_buf);
                        let Ok(text) = String::from_utf8(bytes) else {
                            return Ok(RawFrame::Invalid);
                        };
                        return Ok(RawFrame::Text(text));
                    }
                }
                _ => return Ok(RawFrame::Invalid),
            }
        }
    }

    pub fn connect_task(
        backend: &Backend,
        engine: LiveVoiceEngine,
        wake: Wake,
    ) -> (
        LiveVoiceSocket,
        std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'static>>,
    ) {
        let (event_tx, event_rx) = bounded(128);
        let (cmd_tx, cmd_rx) = bounded::<OutboundCommand>(128);
        let (cancel_tx, cancel_rx) = bounded::<()>(1);
        let backend = backend.clone();
        let task = Box::pin(async move {
            let reason = futures_lite::future::or(
                run_socket(&backend, engine, &event_tx, &cmd_rx, &wake),
                async {
                    let _ = cancel_rx.recv().await;
                    LiveVoiceCloseReason::Stopped
                },
            )
            .await;
            let _ = event_tx.send(LiveVoiceEvent::Closed(reason)).await;
            wake();
        });
        let sock = LiveVoiceSocket::new(
            event_rx,
            cmd_tx,
            Some(Box::new(move || {
                cancel_tx.close();
            })),
        );
        (sock, task)
    }

    async fn run_socket(
        backend: &Backend,
        engine: LiveVoiceEngine,
        event_tx: &Sender<LiveVoiceEvent>,
        cmd_rx: &Receiver<OutboundCommand>,
        wake: &Wake,
    ) -> LiveVoiceCloseReason {
        let url_str = format!(
            "{}{LIVE_VOICE_PATH}?engine={}",
            backend.base,
            engine.as_str()
        );
        let Ok(parsed) = reqwest::Url::parse(&url_str) else {
            return LiveVoiceCloseReason::Connection;
        };
        let origin = parsed.origin().ascii_serialization();
        let mut nonce = [0u8; 16];
        if getrandom::fill(&mut nonce).is_err() {
            return LiveVoiceCloseReason::Connection;
        }
        let ws_key = STANDARD.encode(nonce);
        let expected_accept = accept_key(&ws_key);

        let request = backend.client.get(url_str);
        // A saved server's relay request already names the local origin with its proof.
        let request = if backend.client.relayed() {
            request
        } else {
            request.header(reqwest::header::ORIGIN, origin)
        };
        let response = match request
            .header(reqwest::header::CONNECTION, "Upgrade")
            .header(reqwest::header::UPGRADE, "websocket")
            .header("Sec-WebSocket-Version", "13")
            .header("Sec-WebSocket-Key", &ws_key)
            .send()
            .await
        {
            Ok(resp) => resp,
            Err(_) => return LiveVoiceCloseReason::Connection,
        };

        if response.status() != reqwest::StatusCode::SWITCHING_PROTOCOLS {
            return match response.status() {
                reqwest::StatusCode::SERVICE_UNAVAILABLE => LiveVoiceCloseReason::Unconfigured,
                reqwest::StatusCode::TOO_MANY_REQUESTS | reqwest::StatusCode::CONFLICT => {
                    LiveVoiceCloseReason::Busy
                }
                reqwest::StatusCode::UNAUTHORIZED | reqwest::StatusCode::FORBIDDEN => {
                    LiveVoiceCloseReason::Revoked
                }
                _ => LiveVoiceCloseReason::Connection,
            };
        }

        let accept_ok = response
            .headers()
            .get("sec-websocket-accept")
            .and_then(|v| v.to_str().ok())
            == Some(expected_accept.as_str());
        if !accept_ok {
            return LiveVoiceCloseReason::Connection;
        }

        let Ok(upgraded) = response.upgrade().await else {
            return LiveVoiceCloseReason::Connection;
        };
        let (mut reader, mut writer) = tokio::io::split(upgraded);
        if event_tx.send(LiveVoiceEvent::Connected).await.is_err() {
            return LiveVoiceCloseReason::Stopped;
        }
        wake();

        enum ControlOut {
            Pong(Vec<u8>),
            CloseEcho(u16),
        }
        let (ctrl_tx, ctrl_rx) = bounded::<ControlOut>(8);
        let write_cmd_rx = cmd_rx.clone();
        let write_task = tokio::spawn(async move {
            loop {
                enum Out {
                    Cmd(Result<OutboundCommand, async_channel::RecvError>),
                    Ctrl(Result<ControlOut, async_channel::RecvError>),
                }
                let next = futures_lite::future::or(
                    async { Out::Cmd(write_cmd_rx.recv().await) },
                    async { Out::Ctrl(ctrl_rx.recv().await) },
                )
                .await;
                match next {
                    Out::Cmd(Ok(OutboundCommand::Text(text))) => {
                        if write_masked_frame(&mut writer, 0x1, text.as_bytes())
                            .await
                            .is_err()
                        {
                            break;
                        }
                    }
                    Out::Cmd(Ok(OutboundCommand::Close) | Err(_)) => {
                        let _ = write_masked_frame(&mut writer, 0x8, &1000u16.to_be_bytes()).await;
                        break;
                    }
                    Out::Ctrl(Ok(ControlOut::Pong(payload))) => {
                        if write_masked_frame(&mut writer, 0xA, &payload)
                            .await
                            .is_err()
                        {
                            break;
                        }
                    }
                    Out::Ctrl(Ok(ControlOut::CloseEcho(code))) => {
                        let payload = if code == 1005 {
                            Vec::new()
                        } else {
                            code.to_be_bytes().to_vec()
                        };
                        let _ = write_masked_frame(&mut writer, 0x8, &payload).await;
                        break;
                    }
                    Out::Ctrl(Err(_)) => break,
                }
            }
        });

        let mut fragment_buf = Vec::new();
        let mut in_fragment = false;
        let close_reason = loop {
            match read_next_frame(&mut reader, &mut fragment_buf, &mut in_fragment).await {
                Ok(RawFrame::Text(text)) => {
                    let Some(parsed) = parse_server_message(engine, &text) else {
                        break LiveVoiceCloseReason::InvalidMessage;
                    };
                    if event_tx
                        .send(LiveVoiceEvent::Message(parsed))
                        .await
                        .is_err()
                    {
                        break LiveVoiceCloseReason::Stopped;
                    }
                    wake();
                }
                Ok(RawFrame::Ping(payload)) => {
                    let _ = ctrl_tx.try_send(ControlOut::Pong(payload));
                }
                Ok(RawFrame::Pong) => {}
                Ok(RawFrame::Close(code, reason)) => {
                    let _ = ctrl_tx.try_send(ControlOut::CloseEcho(code));
                    break LiveVoiceCloseReason::from_close_frame(code, &reason);
                }
                Ok(RawFrame::Invalid) => break LiveVoiceCloseReason::InvalidMessage,
                Err(_) => break LiveVoiceCloseReason::Connection,
            }
        };
        ctrl_tx.close();
        let _ = tokio::time::timeout(std::time::Duration::from_millis(150), write_task).await;
        close_reason
    }
}

#[cfg(target_arch = "wasm32")]
mod web {
    use super::*;
    use std::{cell::RefCell, rc::Rc};
    use wasm_bindgen::{JsCast, closure::Closure};
    use web_sys::{CloseEvent, Event, MessageEvent, WebSocket};

    fn ws_url(base: &str, engine: LiveVoiceEngine) -> Option<String> {
        let http = format!("{base}{LIVE_VOICE_PATH}?engine={}", engine.as_str());
        if let Some(rest) = http.strip_prefix("https://") {
            Some(format!("wss://{rest}"))
        } else if let Some(rest) = http.strip_prefix("http://") {
            Some(format!("ws://{rest}"))
        } else if let Some(origin) = web_sys::window().and_then(|w| w.location().origin().ok()) {
            let prefix = if let Some(rest) = origin.strip_prefix("https://") {
                format!("wss://{rest}")
            } else if let Some(rest) = origin.strip_prefix("http://") {
                format!("ws://{rest}")
            } else {
                return None;
            };
            let slash = if base.starts_with('/') { "" } else { "/" };
            Some(format!(
                "{prefix}{slash}{base}{LIVE_VOICE_PATH}?engine={}",
                engine.as_str()
            ))
        } else {
            None
        }
    }

    pub fn connect(backend: &Backend, engine: LiveVoiceEngine, wake: Wake) -> LiveVoiceSocket {
        let (event_tx, event_rx) = bounded(128);
        let (cmd_tx, cmd_rx) = bounded::<OutboundCommand>(128);

        let Some(url) = ws_url(&backend.base, engine) else {
            let _ = event_tx.try_send(LiveVoiceEvent::Closed(LiveVoiceCloseReason::Connection));
            wake();
            return LiveVoiceSocket::new(event_rx, cmd_tx, None);
        };
        // A browser WebSocket cannot send the saved server relay's proof header; the relay
        // accepts it in the query, as for EventSource.
        let proof = reqwest::Url::parse(&format!("{}{LIVE_VOICE_PATH}", backend.base))
            .ok()
            .and_then(|http| backend.client.relay_authority(&http).map(str::to_owned));
        let url = match proof {
            Some(proof) => format!("{url}&__codenomad_authority={proof}"),
            None => url,
        };

        let Ok(socket) = WebSocket::new(&url) else {
            let _ = event_tx.try_send(LiveVoiceEvent::Closed(LiveVoiceCloseReason::Connection));
            wake();
            return LiveVoiceSocket::new(event_rx, cmd_tx, None);
        };

        struct Holders {
            socket: Option<WebSocket>,
            _onopen: Option<Closure<dyn FnMut(Event)>>,
            _onmessage: Option<Closure<dyn FnMut(MessageEvent)>>,
            _onclose: Option<Closure<dyn FnMut(CloseEvent)>>,
            _onerror: Option<Closure<dyn FnMut(Event)>>,
        }

        impl Holders {
            fn cleanup(&mut self) {
                if let Some(ws) = self.socket.take() {
                    ws.set_onopen(None);
                    ws.set_onmessage(None);
                    ws.set_onclose(None);
                    ws.set_onerror(None);
                    let _ = ws.close();
                }
                self._onopen = None;
                self._onmessage = None;
                self._onclose = None;
                self._onerror = None;
            }
        }

        let holders = Rc::new(RefCell::new(Holders {
            socket: Some(socket.clone()),
            _onopen: None,
            _onmessage: None,
            _onclose: None,
            _onerror: None,
        }));

        let open_tx = event_tx.clone();
        let open_wake = wake.clone();
        let onopen = Closure::wrap(Box::new(move |_: Event| {
            let _ = open_tx.try_send(LiveVoiceEvent::Connected);
            open_wake();
        }) as Box<dyn FnMut(Event)>);
        socket.set_onopen(Some(onopen.as_ref().unchecked_ref()));

        let msg_tx = event_tx.clone();
        let msg_wake = wake.clone();
        let onmessage = Closure::wrap(Box::new(move |event: MessageEvent| {
            let Some(text) = event.data().as_string() else {
                let _ =
                    msg_tx.try_send(LiveVoiceEvent::Closed(LiveVoiceCloseReason::InvalidMessage));
                msg_wake();
                return;
            };
            match parse_server_message(engine, &text) {
                Some(parsed) => {
                    let _ = msg_tx.try_send(LiveVoiceEvent::Message(parsed));
                }
                None => {
                    let _ = msg_tx
                        .try_send(LiveVoiceEvent::Closed(LiveVoiceCloseReason::InvalidMessage));
                }
            }
            msg_wake();
        }) as Box<dyn FnMut(MessageEvent)>);
        socket.set_onmessage(Some(onmessage.as_ref().unchecked_ref()));

        let close_tx = event_tx.clone();
        let close_wake = wake.clone();
        let close_holders = holders.clone();
        let onclose = Closure::wrap(Box::new(move |event: CloseEvent| {
            let reason = LiveVoiceCloseReason::from_close_frame(event.code(), &event.reason());
            let _ = close_tx.try_send(LiveVoiceEvent::Closed(reason));
            close_wake();
            close_holders.borrow_mut().cleanup();
        }) as Box<dyn FnMut(CloseEvent)>);
        socket.set_onclose(Some(onclose.as_ref().unchecked_ref()));

        let err_tx = event_tx;
        let err_wake = wake;
        let err_holders = holders.clone();
        let onerror = Closure::wrap(Box::new(move |_: Event| {
            let _ = err_tx.try_send(LiveVoiceEvent::Closed(LiveVoiceCloseReason::Connection));
            err_wake();
            err_holders.borrow_mut().cleanup();
        }) as Box<dyn FnMut(Event)>);
        socket.set_onerror(Some(onerror.as_ref().unchecked_ref()));

        {
            let mut h = holders.borrow_mut();
            h._onopen = Some(onopen);
            h._onmessage = Some(onmessage);
            h._onclose = Some(onclose);
            h._onerror = Some(onerror);
        }

        let send_holders = holders;
        wasm_bindgen_futures::spawn_local(async move {
            while let Ok(cmd) = cmd_rx.recv().await {
                match cmd {
                    OutboundCommand::Text(text) => {
                        if let Some(ws) = send_holders.borrow().socket.as_ref()
                            && ws.ready_state() == WebSocket::OPEN
                        {
                            let _ = ws.send_with_str(&text);
                        }
                    }
                    OutboundCommand::Close => {
                        send_holders.borrow_mut().cleanup();
                        break;
                    }
                }
            }
            send_holders.borrow_mut().cleanup();
        });

        LiveVoiceSocket::new(event_rx, cmd_tx, None)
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

    #[test]
    fn audit_prefs_live_start_clips_title_to_gateway_utf16_budget() {
        let context = LiveVoiceContext {
            project: "demo".into(),
            branch: format!("{}🚀!", "b".repeat(255)),
            worktree: String::new(),
            title: format!("{}🚀!", "a".repeat(254)),
            status: "idle",
        };
        let wire = LiveVoiceClientMessage::Start { context }.to_json_string();
        let start: Value = serde_json::from_str(&wire).unwrap();
        assert_eq!(start["context"]["title"], format!("{}🚀", "a".repeat(254)));
        assert_eq!(start["context"]["branch"], "b".repeat(255));
    }

    #[test]
    fn rfc6455_accept_key_matches_spec_vector() {
        assert_eq!(
            native::accept_key("dGhlIHNhbXBsZSBub25jZQ=="),
            "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
        );
    }

    #[test]
    fn parse_server_messages_validates_protocol() {
        assert_eq!(
            parse_server_message(
                LiveVoiceEngine::GeminiLive,
                r#"{"type":"ready","inputRate":16000,"outputRate":24000}"#,
            ),
            Some(LiveVoiceServerMessage::Ready {
                input_rate: 16_000,
                output_rate: 24_000,
            })
        );
        assert_eq!(
            parse_server_message(
                LiveVoiceEngine::GeminiLive,
                r#"{"type":"tool-call","id":"call_1","name":"send_to_agent","arguments":{"text":"run tests"}}"#,
            ),
            Some(LiveVoiceServerMessage::ToolCall {
                id: "call_1".into(),
                response_id: None,
                tool: LiveVoiceTool::SendToAgent {
                    text: "run tests".into(),
                },
            })
        );
        // OpenAI tool-call requires responseId.
        assert_eq!(
            parse_server_message(
                LiveVoiceEngine::OpenAiRealtime,
                r#"{"type":"tool-call","id":"call_1","name":"get_session_status","arguments":{}}"#,
            ),
            None
        );
        assert_eq!(
            LiveVoiceCloseReason::from_close_frame(4000, "unconfigured"),
            LiveVoiceCloseReason::Unconfigured
        );
        assert_eq!(
            LiveVoiceCloseReason::from_close_frame(1000, "stopped"),
            LiveVoiceCloseReason::Stopped
        );
    }

    #[test]
    fn native_websocket_client_handshakes_exchanges_json_and_handles_close() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut req = Vec::new();
            let mut buf = [0u8; 1024];
            loop {
                let n = stream.read(&mut buf).await.unwrap();
                req.extend_from_slice(&buf[..n]);
                if req.windows(4).any(|w| w == b"\r\n\r\n") {
                    break;
                }
            }
            let text = String::from_utf8_lossy(&req);
            assert!(text.starts_with("GET /api/speech/conversation/live?engine=gemini-live HTTP/1.1"));
            assert!(text.to_ascii_lowercase().contains("origin: http://127.0.0.1:"));
            let key = text
                .lines()
                .find_map(|line| {
                    let (k, v) = line.split_once(':')?;
                    k.eq_ignore_ascii_case("sec-websocket-key")
                        .then(|| v.trim().to_owned())
                })
                .unwrap();
            let accept = native::accept_key(&key);
            let resp = format!(
                "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
            );
            stream.write_all(resp.as_bytes()).await.unwrap();

            // Read client masked Start frame.
            let mut head = [0u8; 2];
            stream.read_exact(&mut head).await.unwrap();
            assert_eq!(head[0], 0x81);
            assert_ne!(head[1] & 0x80, 0);
            let len_code = head[1] & 0x7F;
            let len = if len_code < 126 {
                len_code as usize
            } else {
                let mut ext = [0u8; 2];
                stream.read_exact(&mut ext).await.unwrap();
                u16::from_be_bytes(ext) as usize
            };
            let mut mask = [0u8; 4];
            stream.read_exact(&mut mask).await.unwrap();
            let mut body = vec![0u8; len];
            stream.read_exact(&mut body).await.unwrap();
            for (i, b) in body.iter_mut().enumerate() {
                *b ^= mask[i & 3];
            }
            let client_json: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(client_json["type"], "start");
            assert_eq!(client_json["context"]["project"], "demo");

            // Send unmasked server Ready + Activity frames.
            let ready = br#"{"type":"ready","inputRate":16000,"outputRate":24000}"#;
            stream.write_all(&[0x81, ready.len() as u8]).await.unwrap();
            stream.write_all(ready).await.unwrap();
            let activity = br#"{"type":"activity"}"#;
            stream
                .write_all(&[0x81, activity.len() as u8])
                .await
                .unwrap();
            stream.write_all(activity).await.unwrap();

            // Send server Close(4000, "idle").
            let mut close = Vec::new();
            close.extend_from_slice(&4000u16.to_be_bytes());
            close.extend_from_slice(b"idle");
            stream.write_all(&[0x88, close.len() as u8]).await.unwrap();
            stream.write_all(&close).await.unwrap();
        });

        let backend = Backend {
            client: Http::new().unwrap(),
            base: format!("http://{addr}/"),
            workspace: "ws_1".into(),
            session: "ses_1".into(),
            session_directory: None,
            client_id: "c_1".into(),
            fresh_mode: false,
        };
        let wake: Wake = std::sync::Arc::new(|| {});
        let mut sock = connect(&backend, LiveVoiceEngine::GeminiLive, wake);

        assert_eq!(sock.events.recv().await.unwrap(), LiveVoiceEvent::Connected);
        assert!(sock.send(&LiveVoiceClientMessage::Start {
            context: LiveVoiceContext {
                project: "demo".into(),
                branch: "main".into(),
                worktree: String::new(),
                title: "Chat".into(),
                status: "idle",
            },
        }));
        assert_eq!(
            sock.events.recv().await.unwrap(),
            LiveVoiceEvent::Message(LiveVoiceServerMessage::Ready {
                input_rate: 16_000,
                output_rate: 24_000,
            })
        );
        assert_eq!(
            sock.events.recv().await.unwrap(),
            LiveVoiceEvent::Message(LiveVoiceServerMessage::Activity)
        );
        assert_eq!(
            sock.events.recv().await.unwrap(),
            LiveVoiceEvent::Closed(LiveVoiceCloseReason::Idle)
        );
        sock.close();
        server.await.unwrap();
        });
    }
}
