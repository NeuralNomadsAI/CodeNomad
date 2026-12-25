//! The server's registered sound providers, as `/api/speech/capabilities` lists them. Never a key.
use super::non_empty_trimmed;
use serde_json::Value;

pub const OPENAI_PROVIDER: &str = "openai";
pub const GEMINI_PROVIDER: &str = "gemini";
/// What the server uses for OpenAI while its model is blank.
pub const DEFAULT_STT_MODEL: &str = "gpt-transcribe";
pub const DEFAULT_TTS_MODEL: &str = "gpt-realtime-2.1-mini";
/// Conversation models offered in the form; the server assumes none.
pub const SUGGESTED_OPENAI_LIVE_MODEL: &str = "gpt-realtime-2.1";
pub const SUGGESTED_GEMINI_LIVE_MODEL: &str = "gemini-live-1";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SoundKey {
    Saved,
    Environment,
    #[default]
    Missing,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SoundProvider {
    pub id: String,
    pub name: String,
    pub key: SoundKey,
    pub base_url: Option<String>,
    /// Absent: the provider does not offer that ability.
    pub stt_model: Option<String>,
    pub tts_model: Option<String>,
    pub live_model: Option<String>,
    pub tts_voice: Option<String>,
    pub live_voice: Option<String>,
}

impl SoundProvider {
    pub fn transcribes(&self) -> bool {
        self.key != SoundKey::Missing && self.stt_model.is_some()
    }

    pub fn reads_aloud(&self) -> bool {
        self.key != SoundKey::Missing && self.tts_model.is_some()
    }
}

/// Whether the server accepts `url` as a provider's base URL.
pub fn valid_base_url(url: &str) -> bool {
    reqwest::Url::parse(url).is_ok_and(|url| {
        matches!(url.scheme(), "http" | "https")
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
    })
}

/// Whether two base URLs name the same endpoint, as the server compares them.
pub fn same_base_url(left: &str, right: &str) -> bool {
    let parse = |url: &str| reqwest::Url::parse(&format!("{}/", url.trim_end_matches('/'))).ok();
    left == right || parse(left).is_some_and(|left| parse(right) == Some(left))
}

pub(super) fn parse_sound_providers(value: Option<&Value>) -> Vec<SoundProvider> {
    let entries = value.and_then(Value::as_array).into_iter().flatten();
    entries
        .filter_map(|entry| {
            let field = |name: &str| non_empty_trimmed(entry.get(name));
            let id = field("id")?;
            Some(SoundProvider {
                name: field("name").unwrap_or_else(|| id.clone()),
                id,
                key: match entry.get("key").and_then(Value::as_str) {
                    Some("saved") => SoundKey::Saved,
                    Some("environment") => SoundKey::Environment,
                    _ => SoundKey::Missing,
                },
                base_url: field("baseUrl"),
                stt_model: field("sttModel"),
                tts_model: field("ttsModel"),
                live_model: field("liveModel"),
                tts_voice: field("ttsVoice"),
                live_voice: field("liveVoice"),
            })
        })
        .collect()
}
