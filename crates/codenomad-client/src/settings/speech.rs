//! Host speech settings (`config.server.speech`, `server.soundProviders`) and capabilities.
mod capabilities;
mod providers;
#[cfg(test)]
mod tests;
mod voice_conversation;

pub use capabilities::{
    SpeechCapabilities, SpeechCapabilitiesOutcome, SpeechPlaybackSupport, live_voice_consent_key,
    parse_speech_capabilities, read_desktop_voice_conversation_engine, read_speech_capabilities,
    set_desktop_voice_conversation_engine, speech_playback_support,
};
pub use providers::{
    DEFAULT_STT_MODEL, DEFAULT_TTS_MODEL, GEMINI_PROVIDER, OPENAI_PROVIDER,
    SUGGESTED_GEMINI_LIVE_MODEL, SUGGESTED_OPENAI_LIVE_MODEL, SoundKey, SoundProvider,
    same_base_url, valid_base_url,
};
pub use voice_conversation::{
    VoiceConversationCapabilities, VoiceConversationEngine, VoiceConversationProvider,
    VoiceConversationProviderCapabilities,
};

use serde_json::Value;
/// ECMAScript `String.prototype.trim()` whitespace (excludes U+0085 NEL, includes U+FEFF BOM).
pub fn js_trim(s: &str) -> &str {
    s.trim_matches(|c: char| (c.is_whitespace() && c != '\u{0085}') || c == '\u{feff}')
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpeechPlaybackMode {
    Streaming,
    Buffered,
}

impl SpeechPlaybackMode {
    pub const ALL: [Self; 2] = [Self::Streaming, Self::Buffered];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Streaming => "streaming",
            Self::Buffered => "buffered",
        }
    }

    pub fn label_key(self) -> &'static str {
        match self {
            Self::Streaming => "settings.speech.playbackMode.streaming",
            Self::Buffered => "settings.speech.playbackMode.buffered",
        }
    }

    pub fn parse(raw: Option<&str>) -> Option<Self> {
        match raw? {
            "streaming" => Some(Self::Streaming),
            "buffered" => Some(Self::Buffered),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpeechTtsFormat {
    Mp3,
    Wav,
    Opus,
    Aac,
}

impl SpeechTtsFormat {
    pub const ALL: [Self; 4] = [Self::Mp3, Self::Wav, Self::Opus, Self::Aac];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Mp3 => "mp3",
            Self::Wav => "wav",
            Self::Opus => "opus",
            Self::Aac => "aac",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Mp3 => "MP3",
            Self::Wav => "WAV",
            Self::Opus => "Opus",
            Self::Aac => "AAC",
        }
    }

    pub fn parse(raw: Option<&str>) -> Option<Self> {
        match raw? {
            "mp3" => Some(Self::Mp3),
            "wav" => Some(Self::Wav),
            "opus" => Some(Self::Opus),
            "aac" => Some(Self::Aac),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpeechSettings {
    pub playback_mode: SpeechPlaybackMode,
    pub tts_format: SpeechTtsFormat,
}

/// The playback choices of `config.server.speech`.
pub fn normalize_speech_settings(server_doc: Option<&Value>) -> SpeechSettings {
    let field = |name: &str| server_doc?.get("speech")?.get(name)?.as_str();
    SpeechSettings {
        playback_mode: SpeechPlaybackMode::parse(field("playbackMode"))
            .unwrap_or(SpeechPlaybackMode::Streaming),
        tts_format: SpeechTtsFormat::parse(field("ttsFormat")).unwrap_or(SpeechTtsFormat::Mp3),
    }
}

/// Whether a fresh server config snapshot shows every value of a `speech` / `soundProviders`
/// patch. A key write is never confirmed: `hasApiKey` cannot tell which key is stored.
pub fn speech_patch_confirmed(patch: &Value, snapshot: &Value) -> bool {
    let Some(owners) = patch.as_object() else {
        return false;
    };
    !owners.is_empty()
        && owners
            .iter()
            .all(|(owner, want)| confirmed(want, snapshot.get(owner)))
}

fn confirmed(want: &Value, have: Option<&Value>) -> bool {
    match want {
        Value::Null => have.is_none_or(Value::is_null),
        Value::Object(fields) => fields.iter().all(|(key, want)| {
            if key == "apiKey" {
                let kept = have.and_then(|have| have.get("hasApiKey"));
                want.is_null() && kept.and_then(Value::as_bool) != Some(true)
            } else {
                confirmed(want, have.and_then(|have| have.get(key)))
            }
        }),
        other => have == Some(other),
    }
}

fn non_empty_trimmed(value: Option<&Value>) -> Option<String> {
    let raw = value?.as_str()?;
    let trimmed = js_trim(raw);
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}
