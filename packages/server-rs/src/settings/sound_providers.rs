//! Sound providers: `server.soundProviders`, chosen by `speech.sttProvider` and `ttsProvider`.
//! The older `speech` and `voiceConversation` provider fields are converted into them: on each read while
//! `soundProviders` is absent, then once and for all by the first speech or sound save.
//! A key only goes to the base URL it was saved with; the environment key only to the host-configured URL.
use serde_json::{Value, json};

use super::{
    Settings,
    document::{Doc, merge, owner},
    normalize::speech_pairing,
};
use crate::shared::js_trim;

pub(crate) const OPENAI: &str = "openai";
pub(crate) const GEMINI: &str = "gemini";
pub(crate) const SYSTEM: &str = "system";
pub(crate) const OPENAI_BASE_URL: &str = "https://api.openai.com/v1";
pub(crate) const DEFAULT_STT_MODEL: &str = "gpt-transcribe";
pub(crate) const DEFAULT_TTS_MODEL: &str = "gpt-realtime-2.1-mini";
pub(crate) const DEFAULT_TTS_VOICE: &str = "alloy";
const PARTS: [&str; 3] = ["speech", "voiceConversation", "soundProviders"];
const SELECTIONS: [&str; 2] = ["sttProvider", "ttsProvider"];
/// The `speech` fields that described a provider.
/// Each live service's older name, and its older fields with their names here.
const LIVE: [(&str, &str); 2] = [("geminiLive", GEMINI), ("openaiRealtime", OPENAI)];
const LIVE_FIELDS: [(&str, &str); 3] = [("apiKey", "apiKey"), ("model", "liveModel"), ("voice", "liveVoice")];
/// A selection left by a removed provider: nothing is used until another is chosen.
const NONE: &str = "none";
const OLDER: [&str; 8] = ["apiKey", "baseUrl", "sttModel", "ttsModel", "ttsVoice", "stt", "tts", "separateProviders"];
const INVALID: &str = "Invalid sound provider settings patch";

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
    /// Absent: the provider does not offer that ability.
    pub stt_model: Option<String>,
    pub tts_model: Option<String>,
    pub live_model: Option<String>,
    pub tts_voice: String,
    pub live_voice: Option<String>,
}

pub(crate) struct Registry {
    pub providers: Vec<Provider>,
    /// The selected ids; `tts` may also be [`SYSTEM`].
    pub stt: String,
    pub tts: String,
}

impl Registry {
    pub fn load(settings: &Settings, server: &Doc) -> Self {
        let doc = converted(server, env_value(settings, "OPENAI_BASE_URL").as_deref());
        let entries = doc.get("soundProviders").and_then(Value::as_object);
        let added = entries
            .into_iter()
            .flatten()
            .filter(|(id, entry)| entry.is_object() && valid_id(id) && !builtin(id))
            .map(|(id, _)| id.as_str());
        let providers = [OPENAI, GEMINI]
            .into_iter()
            .chain(added)
            .map(|id| provider(settings, id, entries.and_then(|all| all.get(id))))
            .collect();
        let selected =
            |field| text(doc.get("speech").and_then(|speech| speech.get(field))).unwrap_or_else(|| OPENAI.into());
        Self { providers, stt: selected("sttProvider"), tts: selected("ttsProvider") }
    }

    pub fn get(&self, id: &str) -> Option<&Provider> {
        self.providers.iter().find(|provider| provider.id == id)
    }
}

fn builtin(id: &str) -> bool {
    id == OPENAI || id == GEMINI
}

fn provider(settings: &Settings, id: &str, entry: Option<&Value>) -> Provider {
    let field = |name: &str| text(entry.and_then(|entry| entry.get(name)));
    let model = |name: &str, default: &str| {
        field(name).or_else(|| (id == OPENAI).then(|| default.into())).filter(|_| id != GEMINI)
    };
    let base_url = match id {
        OPENAI => OPENAI_BASE_URL.to_owned(),
        GEMINI => String::new(),
        _ => field("baseUrl").filter(|url| canonical_base_url(url).is_some()).unwrap_or_default(),
    };
    let name = match id {
        OPENAI => "OpenAI".to_owned(),
        GEMINI => "Gemini".to_owned(),
        _ => field("name").unwrap_or_else(|| host_name(&base_url)),
    };
    let saved = field("apiKey");
    let environment = saved.is_none().then(|| env_key_for(settings, &base_url)).flatten();
    let state = match (&saved, &environment) {
        (Some(_), _) => KeyState::Saved,
        (None, Some(_)) => KeyState::Environment,
        (None, None) => KeyState::Missing,
    };
    Provider {
        id: id.to_owned(),
        name,
        // A compatible entry without a usable URL never gets a key anywhere.
        key: saved.or(environment).filter(|_| builtin(id) || !base_url.is_empty()),
        base_url,
        state,
        stt_model: model("sttModel", DEFAULT_STT_MODEL),
        tts_model: model("ttsModel", DEFAULT_TTS_MODEL),
        live_model: field("liveModel").filter(|_| builtin(id)),
        tts_voice: field("ttsVoice").unwrap_or_else(|| DEFAULT_TTS_VOICE.into()),
        live_voice: field("liveVoice").filter(|_| builtin(id)),
    }
}

/// `server` with its providers in the current form and no older provider field. `host_url` is the
/// environment's base URL.
pub(crate) fn converted(server: &Doc, host_url: Option<&str>) -> Doc {
    let mut out = server.clone();
    if !out.contains_key("soundProviders") {
        let (providers, selected) = from_older(server, host_url);
        out.insert("soundProviders".into(), providers.into());
        let speech = object(&mut out, "speech");
        for (field, id) in SELECTIONS.into_iter().zip(selected) {
            speech.entry(field).or_insert(id.into());
        }
    }
    out.remove("voiceConversation");
    if let Some(Value::Object(speech)) = out.get_mut("speech") {
        speech.retain(|field, _| !OLDER.contains(&field.as_str()));
    }
    out
}

/// The providers the older fields describe, and which of them transcribes and reads aloud.
fn from_older(server: &Doc, host_url: Option<&str>) -> (Doc, [String; 2]) {
    let mut entries = Doc::new();
    for (name, id) in LIVE {
        let conversation = server.get("voiceConversation").and_then(|all| all.get(name));
        for (from, to) in LIVE_FIELDS {
            if let Some(value) = text(conversation.and_then(|fields| fields.get(from))) {
                object(&mut entries, id).insert(to.into(), value.into());
            }
        }
    }
    let speech = server.get("speech").and_then(Value::as_object);
    let field = |name: &str| text(speech.and_then(|speech| speech.get(name)));
    let separate = speech.and_then(|speech| speech.get("separateProviders")) == Some(&Value::Bool(true));
    let shared_url = field("baseUrl");
    let directions = [
        ("speech-input", "stt", "sttModel", DEFAULT_STT_MODEL),
        ("speech-output", "tts", "ttsModel", DEFAULT_TTS_MODEL),
    ];
    let selected = directions.map(|(own_id, direction, model_field, default)| {
        let own = speech.and_then(|speech| speech.get(direction)).filter(|_| separate);
        let own_field = |name: &str| text(own.and_then(|own| own.get(name)));
        let key = own_field("apiKey");
        // The shared address repeated without a key is the shared service.
        let url = own_field("baseUrl")
            .filter(|url| key.is_some() || !shared_url.as_deref().is_some_and(|shared| same_url(shared, url)));
        let (new_id, url, key) = match (key, url) {
            (None, None) => ("speech", shared_url.clone().or_else(|| host_url.map(str::to_owned)), field("apiKey")),
            // A key without its URL is never sent: this direction has no provider.
            (Some(_), None) => return own_id.to_owned(),
            (key, url) => (own_id, url, key),
        };
        let url = url.unwrap_or_else(|| OPENAI_BASE_URL.into());
        let openai = is_openai(&url);
        let same = entries.iter().find(|(id, entry)| {
            let other = text(entry.get("apiKey"));
            match id.as_str() {
                OPENAI => openai && (key.is_none() || other.is_none() || other == key),
                GEMINI => false,
                _ => other == key && text(entry.get("baseUrl")).is_some_and(|base| same_url(&base, &url)),
            }
        });
        let id = match same {
            Some((id, _)) => id.clone(),
            None if openai && !entries.contains_key(OPENAI) => OPENAI.to_owned(),
            None => new_id.to_owned(),
        };
        let model = own_field("model").or_else(|| field(model_field));
        let entry = object(&mut entries, &id);
        if let Some(key) = key {
            entry.insert("apiKey".into(), key.into());
        }
        if id != OPENAI {
            entry.insert("name".into(), host_name(&url).into());
            entry.insert("baseUrl".into(), url.into());
            // A compatible service only does what it names a model for.
            entry.insert(model_field.into(), model.unwrap_or_else(|| default.into()).into());
        } else if let Some(model) = model.filter(|model| model != default) {
            entry.insert(model_field.into(), model.into());
        }
        if direction == "tts"
            && let Some(voice) = field("ttsVoice")
        {
            entry.insert("ttsVoice".into(), voice.into());
        }
        id
    });
    entries.retain(|_, entry| entry.as_object().is_some_and(|fields| !fields.is_empty()));
    (entries, selected)
}

/// The patch's older provider fields, and the rest.
fn split(patch: &Value) -> (Doc, Value) {
    let mut new = owner(Some(patch));
    let mut older = Doc::new();
    if let Some(conversation) = new.remove("voiceConversation") {
        older.insert("voiceConversation".into(), conversation);
    }
    match new.get_mut("speech") {
        Some(Value::Object(speech)) => {
            let fields: Doc =
                OLDER.iter().filter_map(|field| Some(((*field).to_owned(), speech.remove(*field)?))).collect();
            if !fields.is_empty() {
                older.insert("speech".into(), fields.into());
            }
        }
        Some(Value::Null) => {
            older.insert("speech".into(), Value::Null);
        }
        _ => {}
    }
    (older, new.into())
}

/// Older provider fields on a converted document: each lands on the provider in use.
fn apply_older(doc: &mut Doc, older: &Doc) -> Result<(), &'static str> {
    let speech = older.get("speech");
    let (mut selections, mut providers) = (Doc::new(), Doc::new());
    let directions = [
        ("sttProvider", "stt", "speech-input", "sttModel", DEFAULT_STT_MODEL),
        ("ttsProvider", "tts", "speech-output", "ttsModel", DEFAULT_TTS_MODEL),
    ];
    for (selection, direction, own_id, model_field, default) in directions {
        let own = speech.and_then(|speech| speech.get(direction));
        let field = |name: &str| match speech {
            // `speech: null` forgets the keys.
            Some(Value::Null) => (name == "apiKey").then_some(&Value::Null),
            speech => own
                .and_then(|own| own.get(if name == model_field { "model" } else { name }))
                .or_else(|| speech.and_then(|speech| speech.get(name))),
        };
        let url = text(field("baseUrl"));
        let current = text(doc.get("speech").and_then(|speech| speech.get(selection))).unwrap_or_else(|| OPENAI.into());
        let listed = builtin(&current) || doc.get("soundProviders").is_some_and(|all| all.get(&current).is_some());
        // With nothing in use and no address, the fields have nowhere to go.
        let Some(mut id) = listed.then_some(current).or_else(|| url.as_ref().map(|_| OPENAI.into())) else { continue };
        let mut entry = Doc::new();
        if let Some(url) = &url
            && builtin(&id)
            && !is_openai(url)
        {
            id = if own.and_then(|own| own.get("baseUrl")).is_some() { own_id } else { "speech" }.into();
            selections.insert(selection.into(), id.as_str().into());
            entry.insert("name".into(), host_name(url).into());
            entry.insert(model_field.into(), default.into());
        }
        if let Some(url) = url
            && !builtin(&id)
        {
            entry.insert("baseUrl".into(), url.into());
        }
        let voice = (direction == "tts").then_some("ttsVoice");
        for name in ["apiKey", model_field].into_iter().chain(voice) {
            if let Some(value) = field(name) {
                entry.insert(name.into(), value.clone());
            }
        }
        if !entry.is_empty() {
            object(&mut providers, &id).extend(entry);
        }
    }
    if let Some(conversation) = older.get("voiceConversation") {
        for (name, id) in LIVE {
            let fields = conversation.get(name);
            for (from, to) in LIVE_FIELDS {
                let forgotten = conversation.is_null() || fields.is_some_and(Value::is_null);
                let value = if forgotten { Some(&Value::Null) } else { fields.and_then(|fields| fields.get(from)) };
                if let Some(value) = value {
                    object(&mut providers, id).insert(to.into(), value.clone());
                }
            }
        }
    }
    apply(doc, &json!({"speech": selections, "soundProviders": providers}))
}

/// `server` after `patch`, in the current form. While the stored fields are not converted, older ones
/// in the patch are merged with them and converted together.
fn patched(current: &Doc, patch: &Value, host_url: Option<&str>) -> Result<Doc, &'static str> {
    let (older, new) = split(patch);
    let mut doc = if current.contains_key("soundProviders") {
        let mut doc = converted(current, host_url);
        apply_older(&mut doc, &older)?;
        doc
    } else {
        let paired = speech_pairing(&older.into(), current);
        converted(&owner(Some(&merge(&Value::Object(current.clone()), &paired))), host_url)
    };
    apply(&mut doc, &new)?;
    Ok(doc)
}

/// One change in the current form. A moved base URL drops the key saved for the previous one, and a
/// removed provider leaves no selection behind.
fn apply(doc: &mut Doc, change: &Value) -> Result<(), &'static str> {
    if let Some(speech) = change.get("speech") {
        match merge(&Value::Object(owner(doc.get("speech"))), speech) {
            Value::Null => doc.remove("speech"),
            speech => doc.insert("speech".into(), speech),
        };
    }
    let Some(changes) = change.get("soundProviders").and_then(Value::as_object) else { return Ok(()) };
    let mut removed = Vec::new();
    let all = object(doc, "soundProviders");
    for (id, fields) in changes {
        let before = all.get(id).cloned().unwrap_or_else(|| json!({}));
        let mut next = if fields.is_object() {
            owner(Some(&merge(&before, fields)))
        } else {
            if !builtin(id) {
                removed.push(id.as_str());
            }
            Doc::new()
        };
        let url = |entry: &Value| text(entry.get("baseUrl"));
        let moved = url(&before).zip(url(fields)).is_some_and(|(before, after)| !same_url(&before, &after));
        if moved && fields.get("apiKey").is_none() {
            next.remove("apiKey");
        }
        if next.is_empty() {
            all.remove(id);
        } else if !builtin(id) && (text(next.get("name")).is_none() || text(next.get("baseUrl")).is_none()) {
            return Err(INVALID);
        } else {
            all.insert(id.clone(), next.into());
        }
    }
    if let Some(Value::Object(speech)) = doc.get_mut("speech") {
        for field in SELECTIONS {
            if speech.get(field).and_then(Value::as_str).is_some_and(|id| removed.contains(&id)) {
                speech.insert(field.into(), NONE.into());
            }
        }
    }
    Ok(())
}

/// For a speech or sound `patch`: converts the whole document, applies the patch and replaces those
/// parts of `merged`.
pub(super) fn settle(settings: &Settings, merged: &mut Doc, current: &Doc, patch: &Value) -> Result<(), &'static str> {
    if !PARTS.iter().any(|part| patch.get(part).is_some()) {
        return Ok(());
    }
    if !valid_patch(patch) {
        return Err(INVALID);
    }
    let mut doc = patched(current, patch, env_value(settings, "OPENAI_BASE_URL").as_deref())?;
    for part in PARTS {
        match doc.remove(part) {
            Some(value) => merged.insert(part.into(), value),
            None => merged.remove(part),
        };
    }
    Ok(())
}

fn text(value: Option<&Value>) -> Option<String> {
    value.and_then(Value::as_str).map(js_trim).filter(|value| !value.is_empty()).map(str::to_owned)
}

/// An entry id; `system` and `hex` name the device's own engines, `none` no choice.
pub(crate) fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        && id != SYSTEM
        && id != "hex"
        && id != NONE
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

pub(crate) fn same_url(left: &str, right: &str) -> bool {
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
                "apiKey" => value.is_null() || text(Some(value)).is_some(),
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

fn valid_patch(patch: &Value) -> bool {
    let providers = patch.get("soundProviders").is_none_or(|providers| {
        providers
            .as_object()
            .is_some_and(|all| all.iter().all(|(id, entry)| valid_id(id) && valid_entry_patch(id, entry)))
    });
    let speech = patch.get("speech").is_none_or(|speech| speech.is_null() || speech.is_object());
    let selection = |field: &str, system: bool| {
        patch.get("speech").and_then(|speech| speech.get(field)).is_none_or(|value| {
            value.is_null() || value.as_str().is_some_and(|id| valid_id(id) || system && id == SYSTEM)
        })
    };
    providers && speech && selection("sttProvider", false) && selection("ttsProvider", true)
}

fn object<'a>(map: &'a mut Doc, key: &str) -> &'a mut Doc {
    let value = map.entry(key.to_owned()).or_insert_with(|| json!({}));
    if !value.is_object() {
        *value = json!({});
    }
    value.as_object_mut().expect("just made an object")
}
