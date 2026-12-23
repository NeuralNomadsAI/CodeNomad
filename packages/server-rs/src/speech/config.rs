//! Speech configuration resolution, voice-conversation capability projection,
//! and per-profile desktop voice engine/consent YAML stores.
use std::{
    env,
    path::PathBuf,
    sync::{Mutex, OnceLock},
};

use serde_json::{Map, Value, json};

use super::live_transcription::uses_live_transcription;
use crate::settings::{
    Kind, Settings,
    document::{self, Doc},
    profile,
    sound_providers::{GEMINI, KeyState, OPENAI, Registry, canonical_base_url},
};

pub(super) const DEFAULT_PROVIDER: &str = "openai-compatible";
pub(super) use crate::settings::sound_providers::{
    DEFAULT_STT_MODEL, DEFAULT_TTS_MODEL, DEFAULT_TTS_VOICE, OPENAI_BASE_URL as DEFAULT_BASE_URL,
};
pub(super) const DEFAULT_TTS_FORMAT: &str = "mp3";
pub(super) const LIVE_VOICE_NOTICE_VERSION: u64 = 2;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct NormalizedSpeechSettings {
    pub provider: String,
    pub api_key: Option<String>,
    pub base_url: Option<String>,
    pub stt_model: String,
    pub tts_model: String,
    pub tts_voice: String,
    pub tts_format: &'static str,
}

#[derive(Debug)]
pub(super) struct InvalidSpeechConfig;

#[derive(Clone, Copy)]
enum Direction {
    Stt,
    Tts,
}

#[derive(Debug)]
pub(super) enum DesktopStoreError {
    Unavailable,
    Io,
}

static VOICE_STORE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

fn voice_store_lock() -> &'static Mutex<()> {
    VOICE_STORE_LOCK.get_or_init(|| Mutex::new(()))
}

pub(super) use crate::shared::js_trim;

fn non_empty_trimmed(value: Option<&str>) -> Option<String> {
    value.map(js_trim).filter(|s| !s.is_empty()).map(str::to_owned)
}
pub(super) fn parse_tts_format(raw: &str) -> Option<&'static str> {
    match raw {
        "mp3" => Some("mp3"),
        "wav" => Some("wav"),
        "opus" => Some("opus"),
        "aac" => Some("aac"),
        _ => None,
    }
}

pub(super) fn parse_voice_engine(raw: &str) -> Option<&'static str> {
    match raw {
        "classic" => Some("classic"),
        "gemini-live" => Some("gemini-live"),
        "openai-realtime" => Some("openai-realtime"),
        _ => None,
    }
}

struct ParsedSpeech {
    provider: Option<String>,
    tts_format: Option<&'static str>,
    stt_provider: Option<String>,
    tts_provider: Option<String>,
    separate_providers: bool,
}
fn opt_string(map: &Map<String, Value>, key: &str) -> Result<Option<String>, InvalidSpeechConfig> {
    match map.get(key) {
        None => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(InvalidSpeechConfig),
    }
}

fn nullish_string(map: &Map<String, Value>, key: &str) -> Result<Option<String>, InvalidSpeechConfig> {
    match map.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(InvalidSpeechConfig),
    }
}

/// The registry reads the keys, URLs, models and voices; a malformed one still fails here.
fn check_older_fields(speech: &Map<String, Value>) -> Result<(), InvalidSpeechConfig> {
    for key in ["apiKey", "baseUrl", "sttModel", "ttsModel", "ttsVoice"] {
        opt_string(speech, key)?;
    }
    for direction in ["stt", "tts"] {
        match speech.get(direction) {
            None => {}
            Some(Value::Object(fields)) => {
                for key in ["apiKey", "baseUrl", "model"] {
                    nullish_string(fields, key)?;
                }
            }
            Some(_) => return Err(InvalidSpeechConfig),
        }
    }
    Ok(())
}
fn parse_server_speech(server: &Doc) -> Result<ParsedSpeech, InvalidSpeechConfig> {
    let empty = Map::new();
    let speech = match server.get("speech") {
        None => &empty,
        Some(Value::Object(obj)) => obj,
        Some(_) => return Err(InvalidSpeechConfig),
    };
    let tts_format = match speech.get("ttsFormat") {
        None => None,
        Some(Value::String(s)) => Some(parse_tts_format(s).ok_or(InvalidSpeechConfig)?),
        Some(_) => return Err(InvalidSpeechConfig),
    };
    let separate_providers = match speech.get("separateProviders") {
        None => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err(InvalidSpeechConfig),
    };
    check_older_fields(speech)?;
    Ok(ParsedSpeech {
        provider: opt_string(speech, "provider")?,
        tts_format,
        stt_provider: nullish_string(speech, "sttProvider")?,
        tts_provider: nullish_string(speech, "ttsProvider")?,
        separate_providers,
    })
}
/// The chosen provider's key, URL, model and voice, or those of the provider the older fields point
/// to while none is chosen.
fn resolve(settings: &Settings, server: &Doc, speech: &ParsedSpeech, direction: Direction) -> NormalizedSpeechSettings {
    let registry = Registry::load(settings, server);
    let (chosen, older) = match direction {
        Direction::Stt => (&speech.stt_provider, registry.stt),
        Direction::Tts => (&speech.tts_provider, registry.tts),
    };
    // An unknown id, `system` included, gets no key.
    let provider = chosen.as_deref().or(older).and_then(|id| registry.get(id));
    let model = provider.and_then(|provider| match direction {
        Direction::Stt => provider.stt_model.as_ref(),
        Direction::Tts => provider.tts_model.as_ref(),
    });
    let or = |value: Option<&String>, fallback: &str| value.map_or_else(|| fallback.to_owned(), String::clone);
    NormalizedSpeechSettings {
        provider: non_empty_trimmed(speech.provider.as_deref()).unwrap_or_else(|| DEFAULT_PROVIDER.into()),
        api_key: provider.filter(|_| model.is_some()).and_then(|provider| provider.key.clone()),
        base_url: provider.map(|provider| provider.base_url.clone()).filter(|url| !url.is_empty()),
        stt_model: or(model, DEFAULT_STT_MODEL),
        tts_model: or(model, DEFAULT_TTS_MODEL),
        tts_voice: or(provider.map(|provider| &provider.tts_voice), DEFAULT_TTS_VOICE),
        tts_format: speech.tts_format.unwrap_or(DEFAULT_TTS_FORMAT),
    }
}
fn resolve_direction(
    settings: &Settings,
    direction: Direction,
) -> Result<NormalizedSpeechSettings, InvalidSpeechConfig> {
    let server = settings.owner(Kind::Config, "server");
    let speech = parse_server_speech(&server)?;
    Ok(resolve(settings, &server, &speech, direction))
}

pub(super) fn resolve_stt_settings(settings: &Settings) -> Result<NormalizedSpeechSettings, InvalidSpeechConfig> {
    resolve_direction(settings, Direction::Stt)
}

pub(super) fn resolve_tts_settings(settings: &Settings) -> Result<NormalizedSpeechSettings, InvalidSpeechConfig> {
    resolve_direction(settings, Direction::Tts)
}
fn has_desktop_identity(settings: &Settings) -> bool {
    #[cfg(test)]
    if let Some((ref identity, _)) = settings.desktop_voice_env_for_test() {
        return identity.as_deref().is_some_and(|s| !s.is_empty());
    }
    let _ = settings;
    env::var_os("CODENOMAD_PROFILE_CONFIG_IDENTITY").is_some_and(|v| !v.is_empty())
}

fn desktop_voice_dir(settings: &Settings) -> Result<Option<PathBuf>, DesktopStoreError> {
    if !has_desktop_identity(settings) {
        return Ok(None);
    }
    #[cfg(test)]
    if let Some((ref identity, ref channel)) = settings.desktop_voice_env_for_test() {
        let scope = profile::scope_for_test(&settings.location.config, channel, identity.as_deref())
            .ok_or(DesktopStoreError::Unavailable)?;
        return Ok(Some(settings.location.base.join("voice").join(scope.key)));
    }
    let scope = profile::scope(&settings.location.config).ok_or(DesktopStoreError::Unavailable)?;
    Ok(Some(settings.location.base.join("voice").join(scope.key)))
}

pub(super) fn read_desktop_engine(settings: &Settings) -> Result<Option<&'static str>, DesktopStoreError> {
    let Some(dir) = desktop_voice_dir(settings)? else {
        return Ok(None);
    };
    let _lock = voice_store_lock().lock().unwrap_or_else(|e| e.into_inner());
    let doc = document::read(&dir.join("engine.yaml")).map_err(|_| DesktopStoreError::Io)?;
    let selection = match doc.get("selection") {
        None => return Ok(Some("classic")),
        Some(Value::Object(obj)) => obj,
        Some(_) => return Err(DesktopStoreError::Io),
    };
    match selection.get("engine") {
        None => Ok(Some("classic")),
        Some(Value::String(s)) => parse_voice_engine(s).map(Some).ok_or(DesktopStoreError::Io),
        Some(_) => Err(DesktopStoreError::Io),
    }
}

pub(super) fn write_desktop_engine(
    settings: &Settings,
    engine: &'static str,
) -> Result<Option<&'static str>, DesktopStoreError> {
    let Some(dir) = desktop_voice_dir(settings)? else {
        return Ok(None);
    };
    let _lock = voice_store_lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut doc = Doc::new();
    doc.insert("selection".into(), json!({ "engine": engine }));
    document::write(&dir.join("engine.yaml"), &doc).map_err(|_| DesktopStoreError::Io)?;
    Ok(Some(engine))
}

/// The notices a user agrees to: per engine for a conversation, and separately for Direct, which
/// shares every thread, then every thread and conversation.
pub(super) const CONSENTS: [&str; 6] = [
    "gemini-live",
    "openai-realtime",
    "direct-gemini-live",
    "direct-openai-realtime",
    "direct-conversations-gemini-live",
    "direct-conversations-openai-realtime",
];

pub(super) fn read_desktop_consent(settings: &Settings, engine: &str) -> Result<Option<u64>, DesktopStoreError> {
    let Some(dir) = desktop_voice_dir(settings)? else {
        return Ok(None);
    };
    let _lock = voice_store_lock().lock().unwrap_or_else(|e| e.into_inner());
    let Ok(doc) = document::read(&dir.join(format!("consent-{engine}.yaml"))) else {
        return Ok(None);
    };
    let version = doc.get("notice").and_then(Value::as_object).and_then(|o| o.get("version")).and_then(Value::as_f64);
    Ok((version == Some(LIVE_VOICE_NOTICE_VERSION as f64)).then_some(LIVE_VOICE_NOTICE_VERSION))
}

pub(super) fn write_desktop_consent(settings: &Settings, engine: &str) -> Result<Option<u64>, DesktopStoreError> {
    let Some(dir) = desktop_voice_dir(settings)? else {
        return Ok(None);
    };
    let _lock = voice_store_lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut doc = Doc::new();
    doc.insert("notice".into(), json!({ "version": LIVE_VOICE_NOTICE_VERSION }));
    document::write(&dir.join(format!("consent-{engine}.yaml")), &doc).map_err(|_| DesktopStoreError::Io)?;
    Ok(Some(LIVE_VOICE_NOTICE_VERSION))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum VoiceConversationProvider {
    GeminiLive,
    OpenAiRealtime,
}

impl VoiceConversationProvider {
    fn sound_provider(self) -> &'static str {
        match self {
            Self::GeminiLive => GEMINI,
            Self::OpenAiRealtime => OPENAI,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct VoiceConversationProviderSettings {
    pub provider: VoiceConversationProvider,
    pub api_key: String,
    pub model: String,
    pub voice: Option<String>,
}

fn vc_valid_model(value: Option<&str>) -> Option<String> {
    value
        .map(js_trim)
        .filter(|s| {
            !s.is_empty()
                && s.len() <= 256
                && s.as_bytes()[0].is_ascii_alphanumeric()
                && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'/' | b'-'))
        })
        .map(str::to_owned)
}

fn vc_valid_voice(value: &str) -> Option<String> {
    Some(js_trim(value))
        .filter(|s| {
            !s.is_empty()
                && s.len() <= 128
                && s.as_bytes()[0].is_ascii_alphanumeric()
                && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        })
        .map(str::to_owned)
}
pub(super) fn resolve_voice_conversation_provider(
    settings: &Settings,
    provider: VoiceConversationProvider,
) -> Option<VoiceConversationProviderSettings> {
    let server = settings.owner(Kind::Config, "server");
    conversation_provider(&Registry::load(settings, &server), provider)
}

fn conversation_provider(
    registry: &Registry,
    provider: VoiceConversationProvider,
) -> Option<VoiceConversationProviderSettings> {
    // Both live services have fixed URLs: only the OpenAI and Gemini entries serve them.
    let entry = registry.get(provider.sound_provider())?;
    let api_key = entry.key.clone()?;
    let model = vc_valid_model(entry.live_model.as_deref())?;
    let voice = match &entry.live_voice {
        None => None,
        Some(voice) => Some(vc_valid_voice(voice)?),
    };
    Some(VoiceConversationProviderSettings { provider, api_key, model, voice })
}

pub(super) fn capabilities_json(settings: &Settings, is_local: bool) -> Result<Value, ()> {
    let server = settings.owner(Kind::Config, "server");
    let speech = parse_server_speech(&server).map_err(|_| ())?;
    let registry = Registry::load(settings, &server);
    let separate = speech.separate_providers;
    let stt = resolve(settings, &server, &speech, Direction::Stt);
    let tts = resolve(settings, &server, &speech, Direction::Tts);
    let stt_configured = stt.api_key.is_some();
    let tts_configured = tts.api_key.is_some();
    let configured = if separate { stt_configured && tts_configured } else { stt_configured || tts_configured };
    let desktop_engine = is_local && has_desktop_identity(settings);

    let mut out = Map::new();
    out.insert("available".into(), json!(true));
    out.insert("configured".into(), json!(configured));
    out.insert("provider".into(), json!(stt.provider));
    out.insert("supportsStt".into(), json!(true));
    out.insert("supportsTts".into(), json!(true));
    out.insert("supportsStreamingTts".into(), json!(true));
    out.insert("supportsLiveStt".into(), json!(uses_live_transcription(&stt.stt_model)));
    out.insert("sttModel".into(), json!(stt.stt_model));
    out.insert("ttsModel".into(), json!(tts.tts_model));
    out.insert("ttsVoice".into(), json!(tts.tts_voice));
    out.insert("ttsFormats".into(), json!(["mp3", "wav", "opus", "aac"]));
    out.insert("streamingTtsFormats".into(), json!(["mp3", "wav", "opus", "aac"]));
    out.insert("separateProviders".into(), json!(separate));
    out.insert("sttConfigured".into(), json!(stt_configured));
    out.insert("ttsConfigured".into(), json!(tts_configured));
    out.insert("soundProviders".into(), public_providers(&registry));
    if let Some(id) = speech.stt_provider.as_deref().or(registry.stt) {
        out.insert("sttProvider".into(), json!(id));
    }
    if let Some(id) = speech.tts_provider.as_deref().or(registry.tts) {
        out.insert("ttsProvider".into(), json!(id));
    }
    out.insert("desktopVoiceConversationEngine".into(), json!(desktop_engine));
    // A Direct call of this server also acts on ordinary conversations.
    out.insert("directCallConversations".into(), json!(true));
    let live = |provider| json!({ "configured": conversation_provider(&registry, provider).is_some() });
    out.insert(
        "voiceConversation".into(),
        json!({
            "geminiLive": live(VoiceConversationProvider::GeminiLive),
            "openaiRealtime": live(VoiceConversationProvider::OpenAiRealtime),
        }),
    );
    if desktop_engine {
        let mut consent = Map::new();
        for engine in CONSENTS {
            if let Some(version) = read_desktop_consent(settings, engine).map_err(|_| ())? {
                consent.insert(engine.into(), json!(version));
            }
        }
        out.insert("desktopLiveVoiceConsent".into(), Value::Object(consent));
    }
    Ok(Value::Object(out))
}

/// What a client may know of each provider: never its key.
fn public_providers(registry: &Registry) -> Value {
    let providers = registry.providers.iter().map(|provider| {
        let secret = |value: &str| registry.providers.iter().any(|other| other.key.as_deref() == Some(value));
        let state = match provider.state {
            KeyState::Saved => "saved",
            KeyState::Environment => "environment",
            KeyState::Missing => "missing",
        };
        let mut out = Map::new();
        out.insert("id".into(), json!(provider.id));
        out.insert("name".into(), json!(if secret(&provider.name) { &provider.id } else { &provider.name }));
        out.insert("key".into(), json!(state));
        out.insert("stored".into(), json!(provider.stored));
        if provider.id != OPENAI && !secret(&provider.base_url) && canonical_base_url(&provider.base_url).is_some() {
            out.insert("baseUrl".into(), json!(provider.base_url));
        }
        for (field, value) in [
            ("sttModel", provider.stt_model.as_ref()),
            ("ttsModel", provider.tts_model.as_ref()),
            ("liveModel", provider.live_model.as_ref()),
            ("ttsVoice", Some(&provider.tts_voice)),
            ("liveVoice", provider.live_voice.as_ref()),
        ] {
            if let Some(value) = value.filter(|value| !secret(value.as_str())) {
                out.insert(field.into(), json!(value));
            }
        }
        Value::Object(out)
    });
    Value::Array(providers.collect())
}
