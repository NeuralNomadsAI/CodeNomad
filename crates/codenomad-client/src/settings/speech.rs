//! Host speech settings (`config.server.speech`) normalization, patch construction, and capabilities.
mod capabilities;
mod patch;
#[cfg(test)]
mod tests;
mod voice_conversation;

pub use capabilities::{
    SpeechCapabilities, SpeechCapabilitiesOutcome, SpeechPlaybackSupport, live_voice_consent_key,
    parse_speech_capabilities, read_desktop_voice_conversation_engine, read_speech_capabilities,
    set_desktop_voice_conversation_engine, speech_playback_support, url_display_host,
};
pub use patch::{
    build_dir_save, build_speech_patch, normalize_speech_settings, speech_patch_confirmed,
};
pub use voice_conversation::{
    VoiceConversationCapabilities, VoiceConversationConfig, VoiceConversationDraft,
    VoiceConversationEngine, VoiceConversationProvider, VoiceConversationProviderCapabilities,
    VoiceConversationProviderConfig, build_voice_conversation_patch,
    normalize_voice_conversation_config, voice_conversation_patch_confirmed,
};

use serde_json::{Map, Value};

pub const DEFAULT_PROVIDER: &str = "openai-compatible";
pub const DEFAULT_STT_MODEL: &str = "gpt-transcribe";
pub const DEFAULT_TTS_MODEL: &str = "gpt-realtime-2.1-mini";
pub const DEFAULT_TTS_VOICE: &str = "alloy";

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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpeechDirectionConfig {
    pub has_api_key: bool,
    pub base_url: Option<String>,
    pub model: String,
    pub model_inherited: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpeechSettings {
    pub provider: String,
    pub has_api_key: bool,
    pub base_url: Option<String>,
    pub stt_model: String,
    pub tts_model: String,
    pub tts_voice: String,
    pub playback_mode: SpeechPlaybackMode,
    pub tts_format: SpeechTtsFormat,
    pub separate_providers: bool,
    pub stt: SpeechDirectionConfig,
    pub tts: SpeechDirectionConfig,
}

impl Default for SpeechSettings {
    fn default() -> Self {
        Self {
            provider: DEFAULT_PROVIDER.to_owned(),
            has_api_key: false,
            base_url: None,
            stt_model: DEFAULT_STT_MODEL.to_owned(),
            tts_model: DEFAULT_TTS_MODEL.to_owned(),
            tts_voice: DEFAULT_TTS_VOICE.to_owned(),
            playback_mode: SpeechPlaybackMode::Streaming,
            tts_format: SpeechTtsFormat::Mp3,
            separate_providers: false,
            stt: SpeechDirectionConfig {
                has_api_key: false,
                base_url: None,
                model: DEFAULT_STT_MODEL.to_owned(),
                model_inherited: true,
            },
            tts: SpeechDirectionConfig {
                has_api_key: false,
                base_url: None,
                model: DEFAULT_TTS_MODEL.to_owned(),
                model_inherited: true,
            },
        }
    }
}

/// An explicit API key entry paired with the endpoint displayed beside it at entry time,
/// preventing concurrent server refreshes from re-pairing the typed key with another URL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpeechKeyWrite {
    pub api_key: String,
    pub base_url: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SpeechDirectionDraft {
    pub clear_key: bool,
    pub key_write: Option<SpeechKeyWrite>,
    pub base_url: Option<String>,
    pub model: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SpeechDraft {
    pub separate_providers: Option<bool>,
    pub shared_clear_key: bool,
    pub shared_key_write: Option<SpeechKeyWrite>,
    pub shared_base_url: Option<String>,
    pub stt_model: Option<String>,
    pub tts_model: Option<String>,
    pub tts_voice: Option<String>,
    pub playback_mode: Option<SpeechPlaybackMode>,
    pub tts_format: Option<SpeechTtsFormat>,
    pub stt: SpeechDirectionDraft,
    pub tts: SpeechDirectionDraft,
}

fn non_empty_trimmed(value: Option<&Value>) -> Option<String> {
    let raw = value?.as_str()?;
    let trimmed = js_trim(raw);
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn has_stored_key(map: &Map<String, Value>) -> bool {
    map.get("hasApiKey").and_then(Value::as_bool) == Some(true)
        || non_empty_trimmed(map.get("apiKey")).is_some()
}
