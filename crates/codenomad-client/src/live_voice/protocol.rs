use serde_json::{Map, Value, json};

use crate::settings::speech::{VoiceConversationEngine, VoiceConversationProvider, js_trim};

pub const LIVE_VOICE_PATH: &str = "api/speech/conversation/live";
pub const LIVE_VOICE_OUTPUT_RATE: u32 = 24_000;
pub const LIVE_VOICE_PROVIDER_BYTES: usize = 256 * 1024;
pub const LIVE_VOICE_IDLE_MS: u64 = 2 * 60_000;
pub const LIVE_VOICE_WORK_IDLE_MS: u64 = 15 * 60_000;
pub const LIVE_VOICE_MEMORY_BYTES: usize = 4 * 1024;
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
    pub session_id: Option<String>,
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
        let mut value = json!({
            "project": clip(&self.project),
            "branch": clip(&self.branch),
            "worktree": clip(&self.worktree),
            "title": clip(&self.title),
            "status": self.status,
        });
        if let Some(id) = self.session_id.as_deref().filter(|id| !id.is_empty()) {
            value["sessionId"] = json!(id);
        }
        value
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
        memory: Option<String>,
    },
    /// A call about the Direct threads, which the server reads and answers itself. A server that
    /// also reaches ordinary conversations is told the one open on screen, `Some(None)` when none
    /// is; `None` keeps the call to the threads.
    StartDirect {
        conversation: Option<Option<String>>,
        memory: Option<String>,
    },
    /// The conversation now open on screen, during such a call.
    Conversation {
        session: Option<String>,
    },
    /// `start` again after a cut, with what was said before it.
    Resume {
        start: Box<LiveVoiceClientMessage>,
        history: String,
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
        self.to_json().to_string()
    }

    fn to_json(&self) -> Value {
        match self {
            Self::Start { context, memory } => {
                let mut value = json!({ "type": "start", "context": context.to_json() });
                if let Some(mem) = memory.as_deref().filter(|m| !m.is_empty()) {
                    value["memory"] = json!(mem);
                }
                value
            }
            Self::StartDirect {
                conversation,
                memory,
            } => {
                let mut value = json!({ "type": "start", "scope": "direct" });
                if let Some(open) = conversation {
                    value["conversation"] = json!(open);
                }
                if let Some(mem) = memory.as_deref().filter(|m| !m.is_empty()) {
                    value["memory"] = json!(mem);
                }
                value
            }
            Self::Conversation { session } => {
                json!({ "type": "conversation", "sessionId": session })
            }
            Self::Resume { start, history } => {
                let mut value = start.to_json();
                value["history"] = json!(history);
                value
            }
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
        }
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
    Waiting {
        active: bool,
    },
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
        "waiting" => Some(LiveVoiceServerMessage::Waiting {
            active: obj.get("active")?.as_bool()?,
        }),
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
