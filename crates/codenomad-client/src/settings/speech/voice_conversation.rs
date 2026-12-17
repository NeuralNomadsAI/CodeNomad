//! Voice conversation engine/provider settings, normalization, and patch construction.
use super::{has_stored_key, js_trim, non_empty_trimmed};
use serde_json::{Map, Value, json};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum VoiceConversationEngine {
    #[default]
    Classic,
    GeminiLive,
    OpenAiRealtime,
}

impl VoiceConversationEngine {
    pub const ALL: [Self; 3] = [Self::Classic, Self::GeminiLive, Self::OpenAiRealtime];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Classic => "classic",
            Self::GeminiLive => "gemini-live",
            Self::OpenAiRealtime => "openai-realtime",
        }
    }

    pub fn label_key(self) -> &'static str {
        match self {
            Self::Classic => "settings.voice.conversation.classic",
            Self::GeminiLive => "settings.voice.conversation.gemini-live",
            Self::OpenAiRealtime => "settings.voice.conversation.openai-realtime",
        }
    }

    pub fn parse(raw: Option<&str>) -> Option<Self> {
        match raw? {
            "classic" => Some(Self::Classic),
            "gemini-live" => Some(Self::GeminiLive),
            "openai-realtime" => Some(Self::OpenAiRealtime),
            _ => None,
        }
    }

    pub fn provider(self) -> Option<VoiceConversationProvider> {
        match self {
            Self::Classic => None,
            Self::GeminiLive => Some(VoiceConversationProvider::GeminiLive),
            Self::OpenAiRealtime => Some(VoiceConversationProvider::OpenAiRealtime),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VoiceConversationProvider {
    GeminiLive,
    OpenAiRealtime,
}

impl VoiceConversationProvider {
    pub fn json_key(self) -> &'static str {
        match self {
            Self::GeminiLive => "geminiLive",
            Self::OpenAiRealtime => "openaiRealtime",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VoiceConversationProviderCapabilities {
    pub configured: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VoiceConversationCapabilities {
    pub gemini_live: VoiceConversationProviderCapabilities,
    pub openai_realtime: VoiceConversationProviderCapabilities,
}

impl VoiceConversationCapabilities {
    pub fn provider(
        &self,
        provider: VoiceConversationProvider,
    ) -> VoiceConversationProviderCapabilities {
        match provider {
            VoiceConversationProvider::GeminiLive => self.gemini_live,
            VoiceConversationProvider::OpenAiRealtime => self.openai_realtime,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VoiceConversationProviderConfig {
    pub has_api_key: bool,
    pub model: Option<String>,
    pub voice: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VoiceConversationConfig {
    pub gemini_live: VoiceConversationProviderConfig,
    pub openai_realtime: VoiceConversationProviderConfig,
}

impl VoiceConversationConfig {
    pub fn provider(
        &self,
        provider: VoiceConversationProvider,
    ) -> &VoiceConversationProviderConfig {
        match provider {
            VoiceConversationProvider::GeminiLive => &self.gemini_live,
            VoiceConversationProvider::OpenAiRealtime => &self.openai_realtime,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VoiceConversationDraft {
    /// `None` = untouched, `Some(None)` = clear stored key, `Some(Some(key))` = set key.
    pub api_key: Option<Option<String>>,
    pub model: Option<String>,
    pub voice: Option<String>,
}

pub fn normalize_voice_conversation_config(server_doc: Option<&Value>) -> VoiceConversationConfig {
    let Some(vc) = server_doc
        .and_then(|doc| doc.get("voiceConversation"))
        .and_then(Value::as_object)
    else {
        return VoiceConversationConfig::default();
    };
    let parse_provider = |key: &str| -> VoiceConversationProviderConfig {
        let Some(map) = vc.get(key).and_then(Value::as_object) else {
            return VoiceConversationProviderConfig::default();
        };
        VoiceConversationProviderConfig {
            has_api_key: has_stored_key(map),
            model: non_empty_trimmed(map.get("model")),
            voice: non_empty_trimmed(map.get("voice")),
        }
    };
    VoiceConversationConfig {
        gemini_live: parse_provider("geminiLive"),
        openai_realtime: parse_provider("openaiRealtime"),
    }
}

pub fn build_voice_conversation_patch(
    provider: VoiceConversationProvider,
    saved: &VoiceConversationProviderConfig,
    draft: &VoiceConversationDraft,
) -> Option<Value> {
    let mut entry = Map::new();
    match &draft.api_key {
        Some(None) if saved.has_api_key => {
            entry.insert("apiKey".into(), Value::Null);
        }
        Some(Some(raw)) => {
            let trimmed = js_trim(raw);
            if !trimmed.is_empty() {
                entry.insert("apiKey".into(), json!(trimmed));
            }
        }
        _ => {}
    }
    if let Some(model) = draft.model.as_deref() {
        let trimmed = js_trim(model);
        if trimmed != saved.model.as_deref().unwrap_or("") {
            entry.insert(
                "model".into(),
                if trimmed.is_empty() {
                    Value::Null
                } else {
                    json!(trimmed)
                },
            );
        }
    }
    if let Some(voice) = draft.voice.as_deref() {
        let trimmed = js_trim(voice);
        if trimmed != saved.voice.as_deref().unwrap_or("") {
            entry.insert(
                "voice".into(),
                if trimmed.is_empty() {
                    Value::Null
                } else {
                    json!(trimmed)
                },
            );
        }
    }
    (!entry.is_empty())
        .then(|| json!({ "voiceConversation": { provider.json_key(): Value::Object(entry) } }))
}

pub fn voice_conversation_patch_confirmed(patch: &Value, snapshot: &Value) -> bool {
    let Some(vc) = patch.get("voiceConversation").and_then(Value::as_object) else {
        return false;
    };
    if vc.is_empty() {
        return false;
    }
    let saved = normalize_voice_conversation_config(Some(snapshot));
    for (key, value) in vc {
        let provider_saved = match key.as_str() {
            "geminiLive" => &saved.gemini_live,
            "openaiRealtime" => &saved.openai_realtime,
            _ => return false,
        };
        let Some(fields) = value.as_object() else {
            return false;
        };
        for (field, expected) in fields {
            let ok = match field.as_str() {
                "apiKey" => expected.is_null() && !provider_saved.has_api_key,
                "model" => {
                    let want = expected.as_str().map(js_trim).filter(|v| !v.is_empty());
                    provider_saved.model.as_deref() == want
                }
                "voice" => {
                    let want = expected.as_str().map(js_trim).filter(|v| !v.is_empty());
                    provider_saved.voice.as_deref() == want
                }
                _ => false,
            };
            if !ok {
                return false;
            }
        }
    }
    true
}
