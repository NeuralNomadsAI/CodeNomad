//! Speech capabilities parsing, playback support checks, and host speech API calls.
use super::{
    SpeechPlaybackMode, SpeechTtsFormat, VoiceConversationCapabilities, VoiceConversationEngine,
    VoiceConversationProviderCapabilities, js_trim, non_empty_trimmed,
};
use crate::backend::{Backend, read_json};
use serde_json::{Value, json};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpeechPlaybackSupport {
    Available,
    ProviderStreamingUnavailable,
    UnsupportedFormat,
}

pub fn speech_playback_support(
    mode: SpeechPlaybackMode,
    format: SpeechTtsFormat,
    caps: &SpeechCapabilities,
) -> SpeechPlaybackSupport {
    let format_code = format.as_str();
    match mode {
        SpeechPlaybackMode::Buffered => {
            if !caps.tts_formats.is_empty()
                && !caps
                    .tts_formats
                    .iter()
                    .any(|f| f.eq_ignore_ascii_case(format_code))
            {
                SpeechPlaybackSupport::UnsupportedFormat
            } else {
                SpeechPlaybackSupport::Available
            }
        }
        SpeechPlaybackMode::Streaming => {
            if !caps.supports_streaming_tts
                || (!caps.streaming_tts_formats.is_empty()
                    && !caps
                        .streaming_tts_formats
                        .iter()
                        .any(|f| f.eq_ignore_ascii_case(format_code)))
            {
                SpeechPlaybackSupport::ProviderStreamingUnavailable
            } else {
                SpeechPlaybackSupport::Available
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpeechCapabilities {
    pub available: bool,
    pub configured: bool,
    pub provider: String,
    pub supports_stt: bool,
    /// The server also transcribes while the user speaks. An older one does not say.
    pub supports_live_stt: bool,
    pub supports_tts: bool,
    pub supports_streaming_tts: bool,
    pub base_url: Option<String>,
    pub stt_model: String,
    pub tts_model: String,
    pub tts_voice: String,
    pub tts_formats: Vec<String>,
    pub streaming_tts_formats: Vec<String>,
    pub supports_separate_providers: bool,
    pub separate_providers: bool,
    pub stt_configured: bool,
    pub tts_configured: bool,
    pub stt_base_url: Option<String>,
    pub tts_base_url: Option<String>,
    pub voice_conversation: Option<VoiceConversationCapabilities>,
    pub desktop_voice_conversation_engine: bool,
    /// Version of each notice the user agreed to, by [`live_voice_consent_key`].
    pub desktop_live_voice_consents: HashMap<String, u64>,
    /// A Direct call of this server also acts on ordinary conversations.
    pub direct_call_conversations: bool,
}

impl SpeechCapabilities {
    pub fn has_desktop_live_voice_consent(
        &self,
        engine: VoiceConversationEngine,
        direct: bool,
    ) -> bool {
        engine == VoiceConversationEngine::Classic
            || self
                .desktop_live_voice_consents
                .get(&live_voice_consent_key(
                    engine,
                    direct,
                    self.direct_call_conversations,
                ))
                == Some(&crate::speech::LIVE_VOICE_NOTICE_VERSION)
    }
}

/// A call about Direct shares every thread, so agreeing to a session conversation does not cover it.
/// One that also reaches ordinary conversations shares more again.
pub fn live_voice_consent_key(
    engine: VoiceConversationEngine,
    direct: bool,
    conversations: bool,
) -> String {
    let scope = match (direct, conversations) {
        (false, _) => "",
        (true, false) => "direct-",
        (true, true) => "direct-conversations-",
    };
    format!("{scope}{}", engine.as_str())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SpeechCapabilitiesOutcome {
    Loaded(Box<SpeechCapabilities>),
    Unsupported,
    Failed,
}

pub fn parse_speech_capabilities(value: &Value) -> Option<SpeechCapabilities> {
    let map = value.as_object()?;
    let available = map.get("available").and_then(Value::as_bool)?;
    let configured = map.get("configured").and_then(Value::as_bool)?;
    let provider = map
        .get("provider")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let supports_stt = map
        .get("supportsStt")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let supports_live_stt = map
        .get("supportsLiveStt")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let supports_tts = map
        .get("supportsTts")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let supports_streaming_tts = map
        .get("supportsStreamingTts")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let string_list = |key: &str| -> Vec<String> {
        map.get(key)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect()
    };
    let supports_separate_providers = map.contains_key("separateProviders");
    let separate_providers = map
        .get("separateProviders")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let stt_configured = map
        .get("sttConfigured")
        .and_then(Value::as_bool)
        .unwrap_or(configured);
    let tts_configured = map
        .get("ttsConfigured")
        .and_then(Value::as_bool)
        .unwrap_or(configured);
    let voice_conversation = map
        .get("voiceConversation")
        .and_then(Value::as_object)
        .map(|vc| VoiceConversationCapabilities {
            gemini_live: VoiceConversationProviderCapabilities {
                configured: vc
                    .get("geminiLive")
                    .and_then(|v| v.get("configured"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            },
            openai_realtime: VoiceConversationProviderCapabilities {
                configured: vc
                    .get("openaiRealtime")
                    .and_then(|v| v.get("configured"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            },
        });
    let desktop_voice_conversation_engine = map
        .get("desktopVoiceConversationEngine")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let desktop_live_voice_consents = map
        .get("desktopLiveVoiceConsent")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter_map(|(key, version)| Some((key.clone(), version.as_u64()?)))
        .collect();
    let direct_call_conversations = map
        .get("directCallConversations")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    Some(SpeechCapabilities {
        available,
        configured,
        provider,
        supports_stt,
        supports_live_stt,
        supports_tts,
        supports_streaming_tts,
        base_url: non_empty_trimmed(map.get("baseUrl")),
        stt_model: map
            .get("sttModel")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        tts_model: map
            .get("ttsModel")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        tts_voice: map
            .get("ttsVoice")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        tts_formats: string_list("ttsFormats"),
        streaming_tts_formats: string_list("streamingTtsFormats"),
        supports_separate_providers,
        separate_providers,
        stt_configured,
        tts_configured,
        stt_base_url: non_empty_trimmed(map.get("sttBaseUrl")),
        tts_base_url: non_empty_trimmed(map.get("ttsBaseUrl")),
        voice_conversation,
        desktop_voice_conversation_engine,
        desktop_live_voice_consents,
        direct_call_conversations,
    })
}

/// Extract host (including optional port) from an HTTP(S) base URL for display, without leaking paths/userinfo.
pub fn url_display_host(raw: &str) -> Option<String> {
    let url = reqwest::Url::parse(js_trim(raw)).ok()?;
    let host = url.host_str()?;
    Some(match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    })
}

/// Read the persisted desktop voice conversation engine (`GET /api/speech/conversation/engine`).
/// A saved server's session follows this app's own choice, read from the local host.
/// `Ok(None)`: the host keeps no desktop engine setting (404); `Err` for any other failure.
#[allow(clippy::result_unit_err)]
pub async fn read_desktop_voice_conversation_engine(
    backend: &Backend,
) -> Result<Option<VoiceConversationEngine>, ()> {
    let request = backend
        .client
        .get(format!(
            "{}api/speech/conversation/engine",
            backend.host_base()
        ))
        .header(reqwest::header::CACHE_CONTROL, "no-store");
    #[cfg(target_arch = "wasm32")]
    let request = request.fetch_cache_no_store();
    let response = request.send().await.map_err(drop)?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if !response.status().is_success() {
        return Err(());
    }
    let value = read_json(response).await.map_err(drop)?;
    VoiceConversationEngine::parse(value.get("engine").and_then(Value::as_str))
        .map(Some)
        .ok_or(())
}

/// Persist the desktop voice conversation engine (`PATCH /api/speech/conversation/engine`).
pub async fn set_desktop_voice_conversation_engine(
    backend: &Backend,
    engine: VoiceConversationEngine,
) -> Option<VoiceConversationEngine> {
    let response = backend
        .client
        .patch(format!("{}api/speech/conversation/engine", backend.base))
        .json(&json!({ "engine": engine.as_str() }))
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let value = read_json(response).await.ok()?;
    VoiceConversationEngine::parse(value.get("engine").and_then(Value::as_str))
}

/// Lazy host read of `GET /api/speech/capabilities`.
/// `404` and `501` degrade cleanly to `Unsupported` so `config.server.speech` remains editable.
pub async fn read_speech_capabilities(backend: &Backend) -> SpeechCapabilitiesOutcome {
    let request = backend
        .client
        .get(format!("{}api/speech/capabilities", backend.base))
        .header(reqwest::header::CACHE_CONTROL, "no-store");
    #[cfg(target_arch = "wasm32")]
    let request = request.fetch_cache_no_store();
    let Ok(response) = request.send().await else {
        return SpeechCapabilitiesOutcome::Failed;
    };
    let status = response.status();
    if status == reqwest::StatusCode::NOT_FOUND || status == reqwest::StatusCode::NOT_IMPLEMENTED {
        return SpeechCapabilitiesOutcome::Unsupported;
    }
    if !status.is_success() {
        return SpeechCapabilitiesOutcome::Failed;
    }
    let Ok(value) = read_json(response).await else {
        return SpeechCapabilitiesOutcome::Failed;
    };
    parse_speech_capabilities(&value).map_or(SpeechCapabilitiesOutcome::Failed, |caps| {
        SpeechCapabilitiesOutcome::Loaded(Box::new(caps))
    })
}
