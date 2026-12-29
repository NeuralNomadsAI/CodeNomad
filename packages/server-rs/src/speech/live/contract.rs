//! Wire contract and strict message validation for `/api/speech/conversation/live`,
//! matching `packages/server/src/speech/live-voice-contract.ts` and `live-voice-messages.ts`.
use serde_json::{Map, Value, json};

use super::super::config::{VoiceConversationProvider, js_trim};
use crate::direct::{voice::DirectTool, voice_conversation::ConversationTool};

pub const LIVE_VOICE_PATH: &str = "/api/speech/conversation/live";
pub const LIVE_VOICE_CLIENT_BYTES: usize = 32 * 1024;
pub const LIVE_VOICE_PROVIDER_BYTES: usize = 256 * 1024;
pub const LIVE_VOICE_OUTPUT_RATE: u32 = 24_000;
pub const LIVE_VOICE_TRACKED_IDS: usize = 32;
pub const LIVE_VOICE_IDLE_MS: u64 = 2 * 60_000;
/// Ceiling without human speech while a tracked agent works.
pub const LIVE_VOICE_WORK_IDLE_MS: u64 = 15 * 60_000;
/// Maximum size of a client-supplied summary from a recent previous call.
pub const LIVE_VOICE_MEMORY_BYTES: usize = 4 * 1024;
/// What a resumed call may repeat of its transcript.
const HISTORY_BYTES: usize = 16 * 1024;
pub const LIVE_VOICE_ESTABLISH_MS: u64 = 10_000;
pub const LIVE_VOICE_MAX_CALLS: usize = 256;
const SESSION_TOOLS: [&str; 4] = ["send_to_agent", "get_session_status", "get_last_reply", "get_recent_errors"];
/// The last three act on ordinary conversations: an application that does not follow the open
/// one gets the first four only.
const DIRECT_TOOLS: [&str; 7] = [
    "list_direct_threads",
    "read_direct_thread",
    "reply_direct_thread",
    "answer_question_form",
    "list_conversations",
    "read_conversation",
    "send_to_conversation",
];
const THREAD_TOOLS: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LiveVoiceEngine {
    GeminiLive,
    OpenAiRealtime,
}

impl LiveVoiceEngine {
    pub fn from_query(query: Option<&str>) -> Option<Self> {
        match query? {
            "engine=gemini-live" => Some(Self::GeminiLive),
            "engine=openai-realtime" => Some(Self::OpenAiRealtime),
            _ => None,
        }
    }

    pub fn input_rate(self) -> u32 {
        match self {
            Self::GeminiLive => 16_000,
            Self::OpenAiRealtime => 24_000,
        }
    }

    pub(in crate::speech) fn provider(self) -> VoiceConversationProvider {
        match self {
            Self::GeminiLive => VoiceConversationProvider::GeminiLive,
            Self::OpenAiRealtime => VoiceConversationProvider::OpenAiRealtime,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LiveVoiceEndReason {
    Stopped,
    Connection,
    Unconfigured,
    Busy,
    SetupTimeout,
    Idle,
    Limit,
    InvalidMessage,
    ProviderError,
    ProviderDisconnected,
    Revoked,
}

impl LiveVoiceEndReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stopped => "stopped",
            Self::Connection => "connection",
            Self::Unconfigured => "unconfigured",
            Self::Busy => "busy",
            Self::SetupTimeout => "setup-timeout",
            Self::Idle => "idle",
            Self::Limit => "limit",
            Self::InvalidMessage => "invalid-message",
            Self::ProviderError => "provider-error",
            Self::ProviderDisconnected => "provider-disconnected",
            Self::Revoked => "revoked",
        }
    }

    pub fn close_code(self) -> u16 {
        if matches!(self, Self::Stopped) { 1000 } else { 4000 }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveVoiceContext {
    pub project: String,
    pub branch: String,
    pub worktree: String,
    pub title: String,
    pub status: &'static str,
    pub session_id: Option<String>,
}

impl LiveVoiceContext {
    pub fn to_json(&self) -> Value {
        json!({
            "project": self.project,
            "branch": self.branch,
            "worktree": self.worktree,
            "title": self.title,
            "status": self.status,
        })
    }
}

/// What a call talks to. The client runs a session's tools; the server, which owns the
/// threads, runs Direct's, so that call depends on no open conversation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LiveVoiceScope {
    Session(LiveVoiceContext),
    /// `Some` when the application follows the conversation open on screen, itself `None` when
    /// there is none. Only then does the call reach ordinary conversations.
    Direct(Option<Option<String>>),
}

impl LiveVoiceScope {
    pub fn tool_names(&self) -> &'static [&'static str] {
        match self {
            Self::Session(_) => &SESSION_TOOLS,
            Self::Direct(None) => &DIRECT_TOOLS[..THREAD_TOOLS],
            Self::Direct(Some(_)) => &DIRECT_TOOLS,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LiveVoiceTool {
    SendToAgent { text: String },
    GetSessionStatus,
    GetLastReply,
    GetRecentErrors,
    Direct(DirectTool),
}

impl LiveVoiceTool {
    pub fn name(&self) -> &'static str {
        match self {
            Self::SendToAgent { .. } => "send_to_agent",
            Self::GetSessionStatus => "get_session_status",
            Self::GetLastReply => "get_last_reply",
            Self::GetRecentErrors => "get_recent_errors",
            Self::Direct(DirectTool::List) => "list_direct_threads",
            Self::Direct(DirectTool::Read { .. }) => "read_direct_thread",
            Self::Direct(DirectTool::Reply { .. }) => "reply_direct_thread",
            Self::Direct(DirectTool::AnswerForm { .. }) => "answer_question_form",
            Self::Direct(DirectTool::Conversation(ConversationTool::List { .. })) => "list_conversations",
            Self::Direct(DirectTool::Conversation(ConversationTool::Read { .. })) => "read_conversation",
            Self::Direct(DirectTool::Conversation(ConversationTool::Send { .. })) => "send_to_conversation",
        }
    }

    pub fn arguments_json(&self) -> Value {
        match self {
            Self::SendToAgent { text } => json!({ "text": text }),
            Self::GetSessionStatus | Self::GetLastReply | Self::GetRecentErrors | Self::Direct(_) => json!({}),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LiveVoiceClientMessage {
    /// `history` is what was said before the connection was cut, when the call resumes.
    /// `memory` is a bounded summary of a recent previous call in the same scope.
    Start {
        scope: LiveVoiceScope,
        history: Option<String>,
        memory: Option<String>,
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
    /// The conversation now open on the user's screen, during a Direct call.
    Conversation {
        session: Option<String>,
    },
    Stop,
}

pub fn valid_identifier(value: Option<&Value>) -> Option<&str> {
    let s = value?.as_str()?;
    (!s.is_empty()
        && s.len() <= 128
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':' | b'-')))
    .then_some(s)
}

pub fn keys_match(obj: &Map<String, Value>, expected: &[&str]) -> bool {
    obj.len() == expected.len() && expected.iter().all(|k| obj.contains_key(*k))
}

pub fn transcript_text(value: Option<&Value>) -> Option<&str> {
    let s = value?.as_str()?;
    (!s.is_empty() && s.len() <= 24 * 1024).then_some(s)
}

/// Inspect strict canonical base64 framing and even byte count (16-bit PCM).
pub fn pcm_bytes(value: Option<&Value>) -> usize {
    let Some(s) = value.and_then(Value::as_str) else {
        return 0;
    };
    pcm_bytes_str(s)
}

pub fn pcm_bytes_str(s: &str) -> usize {
    if s.is_empty() || s.len() % 4 != 0 {
        return 0;
    }
    let trimmed = s.trim_end_matches('=');
    let padding = s.len() - trimmed.len();
    if padding > 2 || trimmed.is_empty() {
        return 0;
    }
    if !trimmed.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/')) {
        return 0;
    }
    let bytes = (s.len() / 4) * 3 - padding;
    if bytes % 2 == 0 { bytes } else { 0 }
}

pub fn read_live_voice_tool(name: Option<&Value>, args: Option<&Value>) -> Option<LiveVoiceTool> {
    let name = name?.as_str()?;
    let obj = args?.as_object()?;
    match name {
        "send_to_agent" => {
            if !keys_match(obj, &["text"]) {
                return None;
            }
            let text = obj.get("text")?.as_str()?;
            if js_trim(text).is_empty() || text.len() > 4096 {
                return None;
            }
            Some(LiveVoiceTool::SendToAgent { text: text.to_owned() })
        }
        "get_session_status" if obj.is_empty() => Some(LiveVoiceTool::GetSessionStatus),
        "get_last_reply" if obj.is_empty() => Some(LiveVoiceTool::GetLastReply),
        "get_recent_errors" if obj.is_empty() => Some(LiveVoiceTool::GetRecentErrors),
        // A wrong thread or an empty text is answered as a tool error, so the model can correct it.
        "list_direct_threads" => Some(LiveVoiceTool::Direct(DirectTool::List)),
        "read_direct_thread" => Some(LiveVoiceTool::Direct(DirectTool::Read { thread_id: argument(obj, "threadId") })),
        "reply_direct_thread" => Some(LiveVoiceTool::Direct(DirectTool::Reply {
            thread_id: argument(obj, "threadId"),
            text: argument(obj, "text"),
        })),
        "answer_question_form" => Some(LiveVoiceTool::Direct(DirectTool::AnswerForm {
            thread_id: argument(obj, "threadId"),
            form_id: argument(obj, "formId"),
            answers: obj.get("answers").cloned().unwrap_or_default(),
        })),
        "list_conversations" => conversation_tool(ConversationTool::List { title: argument(obj, "title") }),
        "read_conversation" => conversation_tool(ConversationTool::Read { session_id: session_argument(obj) }),
        "send_to_conversation" => {
            conversation_tool(ConversationTool::Send { session_id: session_argument(obj), text: argument(obj, "text") })
        }
        _ => None,
    }
}

fn conversation_tool(tool: ConversationTool) -> Option<LiveVoiceTool> {
    Some(LiveVoiceTool::Direct(DirectTool::Conversation(tool)))
}

/// A session ID, or `null` when no conversation is open.
fn read_open_conversation(value: &Value) -> Option<Option<String>> {
    match value {
        Value::Null => Some(None),
        other => valid_identifier(Some(other)).map(|id| Some(id.to_owned())),
    }
}

fn argument(obj: &Map<String, Value>, key: &str) -> String {
    obj.get(key).and_then(Value::as_str).unwrap_or_default().trim().to_owned()
}

/// Empty, the open conversation, only when the model named none. Anything but a string or null becomes an
/// ID no session has, so the call is refused as a tool error.
fn session_argument(obj: &Map<String, Value>) -> String {
    if obj.get("sessionId").is_some_and(|id| !id.is_string() && !id.is_null()) {
        return "?".to_owned();
    }
    argument(obj, "sessionId")
}

pub fn read_object(bytes: &[u8]) -> Option<Map<String, Value>> {
    let text = std::str::from_utf8(bytes).ok()?;
    match serde_json::from_str::<Value>(text).ok()? {
        Value::Object(map) => Some(map),
        _ => None,
    }
}

fn bounded_text(value: Option<&Value>, max_bytes: usize) -> Option<String> {
    let s = value?.as_str()?;
    (!js_trim(s).is_empty() && s.len() <= max_bytes).then(|| s.to_owned())
}

fn json_u64_int(value: Option<&Value>) -> Option<u64> {
    let v = value?;
    if let Some(u) = v.as_u64() {
        return Some(u);
    }
    let f = v.as_f64()?;
    if f.is_finite() && f >= 0.0 && f.fract() == 0.0 && f <= (u64::MAX as f64) { Some(f as u64) } else { None }
}

fn read_start(mut obj: Map<String, Value>) -> Option<LiveVoiceClientMessage> {
    let history = match obj.remove("history") {
        None => None,
        Some(Value::String(text)) if text.len() <= HISTORY_BYTES => Some(text),
        Some(_) => return None,
    };
    let memory = match obj.remove("memory") {
        None => None,
        Some(Value::String(text)) if text.len() <= LIVE_VOICE_MEMORY_BYTES => {
            (!js_trim(&text).is_empty()).then_some(text)
        }
        Some(_) => return None,
    };
    if obj.contains_key("scope") {
        let open = match obj.remove("conversation") {
            None => None,
            Some(value) => Some(read_open_conversation(&value)?),
        };
        return (keys_match(&obj, &["type", "scope"]) && obj["scope"] == "direct")
            .then_some(LiveVoiceClientMessage::Start { scope: LiveVoiceScope::Direct(open), history, memory });
    }
    if !keys_match(&obj, &["type", "context"]) {
        return None;
    }
    let mut ctx = obj.get("context")?.as_object()?.clone();
    let session_id = match ctx.remove("sessionId") {
        None => None,
        Some(value) => Some(valid_identifier(Some(&value))?.to_owned()),
    };
    if !keys_match(&ctx, &["project", "branch", "worktree", "title", "status"]) {
        return None;
    }
    let label =
        |key: &str| ctx.get(key).and_then(Value::as_str).filter(|s| s.encode_utf16().count() <= 256).map(str::to_owned);
    let status = match ctx.get("status")?.as_str()? {
        "running" => "running",
        "idle" => "idle",
        "waiting_permission" => "waiting_permission",
        "waiting_question" => "waiting_question",
        _ => return None,
    };
    Some(LiveVoiceClientMessage::Start {
        scope: LiveVoiceScope::Session(LiveVoiceContext {
            project: label("project")?,
            branch: label("branch")?,
            worktree: label("worktree")?,
            title: label("title")?,
            status,
            session_id,
        }),
        history,
        memory,
    })
}

pub fn read_client_message(obj: &Map<String, Value>) -> Option<LiveVoiceClientMessage> {
    match obj.get("type")?.as_str()? {
        "start" => read_start(obj.clone()),
        "conversation" => {
            if !keys_match(obj, &["type", "sessionId"]) {
                return None;
            }
            Some(LiveVoiceClientMessage::Conversation { session: read_open_conversation(&obj["sessionId"])? })
        }
        "stop" => keys_match(obj, &["type"]).then_some(LiveVoiceClientMessage::Stop),
        "audio-end" => keys_match(obj, &["type"]).then_some(LiveVoiceClientMessage::AudioEnd),
        "audio" => {
            if !keys_match(obj, &["type", "pcm"]) || pcm_bytes(obj.get("pcm")) == 0 {
                return None;
            }
            Some(LiveVoiceClientMessage::Audio { pcm: obj.get("pcm")?.as_str()?.to_owned() })
        }
        "interrupt" => {
            if !keys_match(obj, &["type", "responseId"]) {
                return None;
            }
            Some(LiveVoiceClientMessage::Interrupt { response_id: valid_identifier(obj.get("responseId"))?.to_owned() })
        }
        "truncate" => {
            if !keys_match(obj, &["type", "itemId", "contentIndex", "audioEndMs"]) {
                return None;
            }
            let item_id = valid_identifier(obj.get("itemId"))?.to_owned();
            let content_index = json_u64_int(obj.get("contentIndex")).filter(|v| *v <= 32)? as u32;
            let audio_end_ms = json_u64_int(obj.get("audioEndMs"))?;
            Some(LiveVoiceClientMessage::Truncate { item_id, content_index, audio_end_ms })
        }
        "tool-result" => {
            if !keys_match(obj, &["type", "id", "output"]) {
                return None;
            }
            let id = valid_identifier(obj.get("id"))?.to_owned();
            let output = bounded_text(obj.get("output"), 16 * 1024)?;
            Some(LiveVoiceClientMessage::ToolResult { id, output })
        }
        _ => None,
    }
}
