//! `server.soundProviders`, completed from `speech` and `voiceConversation` while an entry or field is absent.
//! A key only goes to the base URL it was saved with; the environment key only to the host-configured URL.
use serde_json::{Map, Value, json};

use super::Settings;
use crate::shared::js_trim;

pub(crate) const OPENAI: &str = "openai";
pub(crate) const GEMINI: &str = "gemini";
pub(crate) const SYSTEM: &str = "system";
pub(crate) const OPENAI_BASE_URL: &str = "https://api.openai.com/v1";
pub(crate) const DEFAULT_STT_MODEL: &str = "gpt-transcribe";
pub(crate) const DEFAULT_TTS_MODEL: &str = "gpt-realtime-2.1-mini";
pub(crate) const DEFAULT_TTS_VOICE: &str = "alloy";
type Path = &'static [&'static str];
const REALTIME_KEY: Path = &["voiceConversation", "openaiRealtime", "apiKey"];
const GEMINI_KEY: Path = &["voiceConversation", "geminiLive", "apiKey"];
const SHARED_KEY: Path = &["speech", "apiKey"];

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum KeyState {
    Saved,
    Environment,
    Missing,
}

pub(crate) struct Provider {
    pub id: String,
    pub name: String,
    /// Where the key goes; empty when the entry has no usable URL.
    pub base_url: String,
    pub key: Option<String>,
    pub state: KeyState,
    /// Present under `soundProviders`.
    pub stored: bool,
    /// Absent: the provider does not offer that ability.
    pub stt_model: Option<String>,
    pub tts_model: Option<String>,
    pub live_model: Option<String>,
    pub tts_voice: String,
    pub live_voice: Option<String>,
}

/// What the older fields set for one provider.
#[derive(Default)]
struct Configured {
    stt_model: Option<String>,
    tts_model: Option<String>,
    live_model: Option<String>,
    tts_voice: Option<String>,
    live_voice: Option<String>,
}

/// One provider as the older fields describe it.
struct Legacy {
    id: &'static str,
    url: String,
    key: Option<String>,
    /// The key fields it comes from.
    paths: Vec<Path>,
}

#[derive(Default)]
struct Older {
    entries: Vec<Legacy>,
    stt: Option<&'static str>,
    tts: Option<&'static str>,
}

impl Older {
    fn add(&mut self, id: &'static str, url: &str, key: Option<String>, path: Option<Path>) -> &'static str {
        let openai = is_openai(url);
        let found = self.entries.iter_mut().find(|entry| {
            if openai && entry.id == OPENAI {
                key.is_none() || entry.key.is_none() || entry.key == key
            } else {
                entry.id != OPENAI && entry.id != GEMINI && same_url(&entry.url, url) && entry.key == key
            }
        });
        if let Some(entry) = found {
            entry.key = entry.key.take().or(key);
            entry.paths.extend(path);
            return entry.id;
        }
        let id = if openai && !self.entries.iter().any(|entry| entry.id == OPENAI) { OPENAI } else { id };
        let url = if id == OPENAI { OPENAI_BASE_URL } else { url };
        self.entries.push(Legacy { id, url: url.to_owned(), key, paths: path.into_iter().collect() });
        id
    }

    fn get(&self, id: &str) -> Option<&Legacy> {
        self.entries.iter().find(|entry| entry.id == id)
    }

    /// An older model or voice only applies to the provider it was configured with.
    fn configured(&self, server: &Map<String, Value>, id: &str) -> Configured {
        let speech = server.get("speech").and_then(Value::as_object);
        let separate = speech.and_then(|speech| speech.get("separateProviders")) == Some(&Value::Bool(true));
        let model = |direction: &str, field: &str, default: &str| {
            let own = speech.and_then(|speech| speech.get(direction)?.get("model")).filter(|_| separate);
            text(own).or_else(|| text(speech?.get(field))).unwrap_or_else(|| default.into())
        };
        let live = |field: &str| {
            let provider = match id {
                OPENAI => "openaiRealtime",
                GEMINI => "geminiLive",
                _ => return None,
            };
            text(server.get("voiceConversation").and_then(|all| all.get(provider)?.get(field)))
        };
        Configured {
            stt_model: (self.stt == Some(id)).then(|| model("stt", "sttModel", DEFAULT_STT_MODEL)),
            tts_model: (self.tts == Some(id)).then(|| model("tts", "ttsModel", DEFAULT_TTS_MODEL)),
            live_model: live("model"),
            tts_voice: text(speech.and_then(|speech| speech.get("ttsVoice"))).filter(|_| self.tts == Some(id)),
            live_voice: live("voice"),
        }
    }
}

pub(crate) struct Registry {
    pub providers: Vec<Provider>,
    /// What an absent `sttProvider` / `ttsProvider` resolves to.
    pub stt: Option<&'static str>,
    pub tts: Option<&'static str>,
}

impl Registry {
    pub fn load(settings: &Settings, server: &Map<String, Value>) -> Self {
        let older = older(settings, server);
        let empty = Map::new();
        let stored = server.get("soundProviders").and_then(Value::as_object).unwrap_or(&empty);
        // A `null` written where nothing existed yet stays in the file: it is no entry.
        let entry = |id: &str| stored.get(id).filter(|entry| entry.is_object());
        // An older URL without any key is no provider.
        let usable = |legacy: &&Legacy| legacy.key.is_some() || env_key_for(settings, &legacy.url).is_some();
        let mut ids = vec![OPENAI, GEMINI];
        let older_ids = older.entries.iter().filter(usable).map(|legacy| legacy.id);
        for id in older_ids.chain(stored.keys().map(String::as_str).filter(|id| entry(id).is_some())) {
            if valid_id(id) && !ids.contains(&id) {
                ids.push(id);
            }
        }
        let providers = ids
            .into_iter()
            .map(|id| provider(settings, id, entry(id), older.get(id), older.configured(server, id)))
            .collect();
        Self { providers, stt: older.stt, tts: older.tts }
    }

    pub fn get(&self, id: &str) -> Option<&Provider> {
        self.providers.iter().find(|provider| provider.id == id)
    }
}

fn provider(
    settings: &Settings,
    id: &str,
    stored: Option<&Value>,
    older: Option<&Legacy>,
    configured: Configured,
) -> Provider {
    let builtin = id == OPENAI || id == GEMINI;
    // A field of the entry, even empty, wins over the older one.
    let field = |name: &str, older: Option<String>| match stored.and_then(|entry| entry.get(name)) {
        Some(value) => text(Some(value)),
        None => older,
    };
    let speaks = id != GEMINI;
    let model = |name: &str, older: Option<String>, default: &str| {
        field(name, older).or_else(|| (id == OPENAI).then(|| default.into())).filter(|_| speaks)
    };
    let stt_model = model("sttModel", configured.stt_model, DEFAULT_STT_MODEL);
    let tts_model = model("ttsModel", configured.tts_model, DEFAULT_TTS_MODEL);
    let live_model = field("liveModel", configured.live_model).filter(|_| builtin);
    let tts_voice = field("ttsVoice", configured.tts_voice).unwrap_or_else(|| DEFAULT_TTS_VOICE.into());
    let live_voice = field("liveVoice", configured.live_voice).filter(|_| builtin);
    let (name, base_url, saved) = match stored {
        Some(entry) => (
            text(entry.get("name")).unwrap_or_default(),
            text(entry.get("baseUrl")).filter(|url| canonical_base_url(url).is_some()).unwrap_or_default(),
            valid_key(entry.get("apiKey")),
        ),
        None => (
            String::new(),
            older.map(|entry| entry.url.clone()).unwrap_or_default(),
            older.and_then(|entry| entry.key.clone()),
        ),
    };
    let base_url = match id {
        OPENAI => OPENAI_BASE_URL.to_owned(),
        GEMINI => String::new(),
        _ => base_url,
    };
    let name = match id {
        OPENAI => "OpenAI".to_owned(),
        GEMINI => "Gemini".to_owned(),
        _ if name.is_empty() => host_name(&base_url),
        _ => name,
    };
    let environment = (saved.is_none() && !base_url.is_empty()).then(|| env_key_for(settings, &base_url)).flatten();
    let state = match (&saved, &environment) {
        (Some(_), _) => KeyState::Saved,
        (None, Some(_)) => KeyState::Environment,
        (None, None) => KeyState::Missing,
    };
    // A compatible entry without a usable URL never gets a key anywhere.
    let key = saved.or(environment).filter(|_| builtin || !base_url.is_empty());
    Provider {
        id: id.to_owned(),
        name,
        base_url,
        key,
        state,
        stored: stored.is_some(),
        stt_model,
        tts_model,
        live_model,
        tts_voice,
        live_voice,
    }
}

fn older(settings: &Settings, server: &Map<String, Value>) -> Older {
    let speech = server.get("speech").and_then(Value::as_object);
    let conversation =
        |provider: &str| valid_key(server.get("voiceConversation").and_then(|all| all.get(provider)?.get("apiKey")));
    let field = |name: &str| text(speech.and_then(|speech| speech.get(name)));
    let mut older = Older::default();
    if let Some(key) = conversation("geminiLive") {
        older.entries.push(Legacy { id: GEMINI, url: String::new(), key: Some(key), paths: vec![GEMINI_KEY] });
    }
    if let Some(key) = conversation("openaiRealtime") {
        older.add(OPENAI, OPENAI_BASE_URL, Some(key), Some(REALTIME_KEY));
    }
    let shared_url = field("baseUrl");
    let url = shared_url.clone().or_else(|| env_value(settings, "OPENAI_BASE_URL"));
    let shared_key = field("apiKey");
    let path = shared_key.is_some().then_some(SHARED_KEY);
    let shared = older.add("speech", url.as_deref().unwrap_or(OPENAI_BASE_URL), shared_key, path);
    (older.stt, older.tts) = (Some(shared), Some(shared));
    if speech.and_then(|speech| speech.get("separateProviders")) != Some(&Value::Bool(true)) {
        return older;
    }
    let directions: [(&str, &'static str, Path); 2] =
        [("stt", "speech-input", &["speech", "stt", "apiKey"]), ("tts", "speech-output", &["speech", "tts", "apiKey"])];
    for (direction, id, path) in directions {
        let entry = speech.and_then(|speech| speech.get(direction));
        let key = text(entry.and_then(|entry| entry.get("apiKey")));
        let url = text(entry.and_then(|entry| entry.get("baseUrl")))
            .filter(|url| key.is_some() || shared_url.as_ref() != Some(url));
        let resolved = match (key, url) {
            (Some(key), Some(url)) => Some(older.add(id, &url, Some(key), Some(path))),
            (None, Some(url)) => Some(older.add(id, &url, None, None)),
            (None, None) => Some(shared),
            // A key without its URL is never sent.
            (Some(_), None) => None,
        };
        if direction == "stt" {
            older.stt = resolved;
        } else {
            older.tts = resolved;
        }
    }
    older
}

fn text(value: Option<&Value>) -> Option<String> {
    value.and_then(Value::as_str).map(js_trim).filter(|value| !value.is_empty()).map(str::to_owned)
}

pub(crate) fn valid_key(value: Option<&Value>) -> Option<String> {
    text(value).filter(|key| key.len() <= 4096 && key.bytes().all(|byte| (0x21..=0x7e).contains(&byte)))
}

/// An entry id; `system` and `hex` name the device's own engines.
pub(crate) fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        && id != SYSTEM
        && id != "hex"
}

pub(crate) fn canonical_base_url(raw: &str) -> Option<reqwest::Url> {
    let with_slash = if raw.ends_with('/') { raw.to_owned() } else { format!("{raw}/") };
    let url = reqwest::Url::parse(&with_slash).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    Some(url)
}

fn same_url(left: &str, right: &str) -> bool {
    left == right || canonical_base_url(left).is_some_and(|left| canonical_base_url(right) == Some(left))
}

fn is_openai(url: &str) -> bool {
    canonical_base_url(url).is_some_and(|url| url.host_str() == Some("api.openai.com"))
}

fn host_name(url: &str) -> String {
    if is_openai(url) {
        return "OpenAI".into();
    }
    let Some(url) = canonical_base_url(url) else { return "OpenAI-compatible".into() };
    let host = url.host_str().unwrap_or_default();
    url.port().map_or_else(|| host.to_owned(), |port| format!("{host}:{port}"))
}

fn env_value(settings: &Settings, key: &str) -> Option<String> {
    #[cfg(test)]
    if let Some((api_key, base_url)) = settings.speech_env_for_test() {
        return match key {
            "OPENAI_API_KEY" => api_key.filter(|s| !s.is_empty()),
            "OPENAI_BASE_URL" => base_url.filter(|s| !s.is_empty()),
            _ => None,
        };
    }
    let _ = settings;
    std::env::var(key).ok().filter(|s| !s.is_empty())
}

/// `OPENAI_API_KEY`, only for the host's `OPENAI_BASE_URL` (OpenAI's when unset).
fn env_key_for(settings: &Settings, url: &str) -> Option<String> {
    let key = env_value(settings, "OPENAI_API_KEY")?;
    let host = env_value(settings, "OPENAI_BASE_URL");
    let trusted = canonical_base_url(host.as_deref().unwrap_or(OPENAI_BASE_URL))?;
    (canonical_base_url(url)? == trusted).then_some(key)
}

fn short_text(value: &Value, max: usize) -> bool {
    value.as_str().is_some_and(|value| value.len() <= max && !value.chars().any(char::is_control))
}

fn valid_entry_patch(id: &str, entry: &Value) -> bool {
    let (openai, gemini) = (id == OPENAI, id == GEMINI);
    let compatible = !openai && !gemini;
    entry.is_null()
        || entry.as_object().is_some_and(|fields| {
            fields.iter().all(|(field, value)| match field.as_str() {
                "apiKey" => value.is_null() || valid_key(Some(value)).is_some(),
                "name" if compatible => text(Some(value)).is_some() && short_text(value, 128),
                "baseUrl" if compatible => {
                    short_text(value, 2048) && text(Some(value)).is_some_and(|url| canonical_base_url(&url).is_some())
                }
                "sttModel" | "ttsModel" if !gemini => value.is_null() || short_text(value, 256),
                "liveModel" if !compatible => value.is_null() || short_text(value, 256),
                "ttsVoice" if !gemini => value.is_null() || short_text(value, 128),
                "liveVoice" if !compatible => value.is_null() || short_text(value, 128),
                _ => false,
            })
        })
}
fn validate(patch: &Value) -> bool {
    let providers = patch.get("soundProviders").is_none_or(|providers| {
        providers
            .as_object()
            .is_some_and(|all| all.iter().all(|(id, entry)| valid_id(id) && valid_entry_patch(id, entry)))
    });
    let selection = |field: &str, system: bool| {
        patch.get("speech").and_then(|speech| speech.get(field)).is_none_or(|value| {
            value.is_null() || value.as_str().is_some_and(|id| valid_id(id) || system && id == SYSTEM)
        })
    };
    providers && selection("sttProvider", false) && selection("ttsProvider", true)
}

fn object<'a>(map: &'a mut Map<String, Value>, key: &str) -> &'a mut Map<String, Value> {
    let value = map.entry(key.to_owned()).or_insert_with(|| json!({}));
    if !value.is_object() {
        *value = json!({});
    }
    value.as_object_mut().expect("just made an object")
}

/// A `null` for each older key field that exists.
fn forget(patch: &mut Map<String, Value>, current: &Map<String, Value>, path: Path) {
    let (leaf, parents) = path.split_last().expect("a key path");
    let mut existing = current;
    for parent in parents {
        let Some(child) = existing.get(*parent).and_then(Value::as_object) else { return };
        existing = child;
    }
    if !existing.contains_key(*leaf) {
        return;
    }
    let mut target = patch;
    for parent in parents {
        target = object(target, parent);
    }
    target.insert((*leaf).to_owned(), Value::Null);
}

/// Completes a `server` patch that writes providers or selects one: the providers still described
/// by the older fields are saved in the new form, a changed base URL drops its key, and a dropped
/// key also leaves the older field it came from.
pub(crate) fn complete_patch(
    settings: &Settings,
    patch: &Value,
    current: &Map<String, Value>,
) -> Result<Value, &'static str> {
    const INVALID: &str = "Invalid sound provider settings patch";
    if !validate(patch) {
        return Err(INVALID);
    }
    let selects = ["sttProvider", "ttsProvider"]
        .iter()
        .any(|field| patch.get("speech").and_then(|speech| speech.get(*field)).is_some());
    if patch.get("soundProviders").is_none() && !selects {
        return Ok(patch.clone());
    }
    let older = older(settings, current);
    let registry = Registry::load(settings, current);
    let empty = Map::new();
    let stored = current.get("soundProviders").and_then(Value::as_object).unwrap_or(&empty);
    let mut out = patch.as_object().cloned().ok_or(INVALID)?;
    let mut providers = patch.get("soundProviders").and_then(Value::as_object).cloned().unwrap_or_default();
    let mut dropped = Vec::new();
    for (id, entry) in &mut providers {
        let before = registry.get(id);
        if let Some(fields) = entry.as_object_mut() {
            let url = fields.get("baseUrl").and_then(Value::as_str).map(js_trim);
            let moved = url.is_some_and(|url| before.is_some_and(|before| !same_url(&before.base_url, url)));
            if moved && !fields.contains_key("apiKey") {
                fields.insert("apiKey".into(), Value::Null);
            }
            let kept =
                |field: &str| fields.contains_key(field) || stored.get(id).is_some_and(|old| old.get(field).is_some());
            if id != OPENAI && id != GEMINI && older.get(id).is_none() && !(kept("name") && kept("baseUrl")) {
                return Err(INVALID);
            }
            if !moved && fields.get("apiKey") != Some(&Value::Null) {
                continue;
            }
        }
        // Its own older fields, and any holding the same key for the same URL.
        let same = |entry: &&Legacy| {
            entry.id == id
                || before.is_some_and(|before| {
                    before.state == KeyState::Saved && entry.key == before.key && same_url(&entry.url, &before.base_url)
                })
        };
        dropped.extend(older.entries.iter().filter(same).flat_map(|entry| entry.paths.iter().copied()));
    }
    for entry in &older.entries {
        let patched = providers.get(entry.id);
        if stored.get(entry.id).is_some_and(Value::is_object)
            || patched.is_some_and(Value::is_null)
            || patched.is_none() && entry.key.is_none()
        {
            continue;
        }
        let mut saved = Map::new();
        if entry.id != OPENAI && entry.id != GEMINI {
            saved.insert("name".into(), json!(host_name(&entry.url)));
            saved.insert("baseUrl".into(), json!(entry.url));
        }
        if let Some(key) = &entry.key {
            saved.insert("apiKey".into(), json!(key));
        }
        // Saved with it: which older key serves a provider may change later.
        let configured = older.configured(current, entry.id);
        let default = |value: &str| if entry.id == OPENAI { Some(value.to_owned()) } else { None };
        for (field, value, unless) in [
            ("sttModel", configured.stt_model, default(DEFAULT_STT_MODEL)),
            ("ttsModel", configured.tts_model, default(DEFAULT_TTS_MODEL)),
            ("ttsVoice", configured.tts_voice, None),
        ] {
            if let Some(value) = value.filter(|value| unless.as_ref() != Some(value)) {
                saved.insert(field.into(), json!(value));
            }
        }
        if let Some(fields) = patched.and_then(Value::as_object) {
            saved.extend(fields.clone());
        }
        providers.insert(entry.id.to_owned(), Value::Object(saved));
    }
    if !providers.is_empty() {
        out.insert("soundProviders".into(), Value::Object(providers));
    }
    let speech = current.get("speech").and_then(Value::as_object);
    for (field, legacy) in [("sttProvider", older.stt), ("ttsProvider", older.tts)] {
        let Some(legacy) = legacy.filter(|_| speech.is_none_or(|speech| !speech.contains_key(field))) else { continue };
        let selected = patch.get("speech").and_then(|speech| speech.get(field));
        if selected.is_none() && older.get(legacy).is_some_and(|entry| entry.key.is_some()) {
            object(&mut out, "speech").insert(field.into(), json!(legacy));
        }
    }
    for path in dropped {
        forget(&mut out, current, path);
    }
    Ok(Value::Object(out))
}
