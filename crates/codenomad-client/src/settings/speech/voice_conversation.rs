//! Voice conversation engines and their providers.
use super::{GEMINI_PROVIDER, OPENAI_PROVIDER};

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
    /// The registered provider whose key, model and voice this conversation uses.
    pub fn sound_provider(self) -> &'static str {
        match self {
            Self::GeminiLive => GEMINI_PROVIDER,
            Self::OpenAiRealtime => OPENAI_PROVIDER,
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
