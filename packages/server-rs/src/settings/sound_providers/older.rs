//! Patches from clients that send the older provider fields.
use serde_json::{Value, json};

use super::*;

/// The patch's older provider fields, and the rest.
pub(super) fn split(patch: &Value) -> (Doc, Value) {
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

/// Older provider fields on a converted document: each lands on the provider in use, and a key never
/// reaches a service it was not typed for.
pub(super) fn apply_older(doc: &mut Doc, older: &Doc) -> Result<(), &'static str> {
    let speech = older.get("speech");
    let (mut selections, mut providers) = (Doc::new(), Doc::new());
    let directions = [
        ("sttProvider", "stt", "speech-input", "sttModel", DEFAULT_STT_MODEL),
        ("ttsProvider", "tts", "speech-output", "ttsModel", DEFAULT_TTS_MODEL),
    ];
    // The provider each direction uses. Gemini takes no speech field.
    let in_use = SELECTIONS.map(|selection| {
        let id = text(doc.get("speech").and_then(|speech| speech.get(selection))).unwrap_or_else(|| OPENAI.into());
        let listed = doc.get("soundProviders").is_some_and(|all| all.get(&id).is_some());
        (id == OPENAI || id != GEMINI && listed).then_some(id)
    });
    let shared = in_use[0].is_some() && in_use[0] == in_use[1];
    let differ = matches!(&in_use, [Some(stt), Some(tts)] if stt != tts);
    for ((selection, direction, own_id, model_field, default), current) in directions.into_iter().zip(in_use) {
        let own = speech.and_then(|speech| speech.get(direction));
        let own_url = text(own.and_then(|own| own.get("baseUrl")));
        let paired = own.is_some_and(|own| own.get("apiKey").or_else(|| own.get("baseUrl")).is_some());
        let field = |name: &str| match speech {
            // `speech: null` forgets the keys.
            Some(Value::Null) => (name == "apiKey").then_some(&Value::Null),
            speech => own
                .and_then(|own| own.get(if name == model_field { "model" } else { name }))
                // A shared provider takes one direction's key only with that direction's URL.
                .filter(|value| name != "apiKey" || value.is_null() || !shared || own_url.is_some())
                .or_else(|| {
                    speech.and_then(|speech| speech.get(name)).filter(|value| {
                        // The shared key and URL never pair with a direction's own, and do not say
                        // which of two providers they are for. Forgetting a key applies to both.
                        value.is_null() || !matches!(name, "apiKey" | "baseUrl") || !(paired || differ)
                    })
                }),
        };
        let url = text(field("baseUrl"));
        // With nothing in use and no address, the fields have nowhere to go.
        let Some(mut id) = current.or_else(|| url.as_ref().map(|_| OPENAI.into())) else { continue };
        let mut entry = Doc::new();
        if let Some(url) = &url {
            let address = if id == OPENAI {
                Some(OPENAI_BASE_URL.to_owned())
            } else {
                text(doc.get("soundProviders").and_then(|all| all.get(&id)?.get("baseUrl")))
            };
            let elsewhere = !address.is_some_and(|address| same_url(&address, url));
            let own_key = text(own.and_then(|own| own.get("apiKey"))).is_some();
            // The fixed service takes no URL, and one direction does not rewrite a shared provider.
            if id == OPENAI && elsewhere || shared && own_url.is_some() && (elsewhere || own_key) {
                id = if own_url.is_some() { own_id } else { "speech" }.into();
                selections.insert(selection.into(), id.as_str().into());
                entry.insert("name".into(), host_name(url).into());
                entry.insert(model_field.into(), default.into());
            }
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
