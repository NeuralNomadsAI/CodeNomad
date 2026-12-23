use crate::shared::js_trim;
use serde_json::{Value, json};

use super::sound_providers::canonical_base_url;
use super::{Failure, document::Doc};

/// `normalizeServerConfigOwner`.
pub(super) fn normalize_server(mut server: Doc) -> Doc {
    if let Some(level) = server_log_level(server.get("logLevel")) {
        server.insert("logLevel".into(), json!(level));
    }
    if server.get("updateFeed").is_some_and(|feed| feed != "stable" && feed != "preview" && feed != "alpha") {
        server.remove("updateFeed");
    }
    if server.get("opencodeBinary").is_some_and(|binary| binary == "opencode") {
        server.insert("opencodeBinary".into(), json!("opencode2"));
    }
    server
}
pub(crate) fn server_log_level(value: Option<&Value>) -> Option<&'static str> {
    let value = value?;
    let value = value.as_str().map(|value| js_trim(value).to_uppercase()).unwrap_or_default();
    Some(["DEBUG", "INFO", "WARN", "ERROR"].into_iter().find(|level| *level == value).unwrap_or("DEBUG"))
}
pub(super) fn normalize_config(mut doc: Doc) -> Doc {
    if let Some(Value::Object(server)) = doc.get_mut("server") {
        *server = normalize_server(std::mem::take(server));
    }
    doc
}

/// `voice-conversation-config.ts`: shared JS-trim and field validation.
fn vc_trimmed(v: Option<&Value>) -> Option<&str> {
    v.and_then(Value::as_str).map(js_trim)
}
fn vc_valid_api_key(v: Option<&Value>) -> bool {
    vc_trimmed(v).is_some_and(|s| !s.is_empty() && s.len() <= 4096 && s.bytes().all(|b| (0x21..=0x7e).contains(&b)))
}
fn vc_valid_model(v: Option<&Value>) -> Option<&str> {
    vc_trimmed(v).filter(|s| {
        !s.is_empty()
            && s.len() <= 256
            && s.as_bytes()[0].is_ascii_alphanumeric()
            && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'/' | b'-'))
    })
}
fn vc_valid_voice(v: Option<&Value>) -> Option<&str> {
    vc_trimmed(v).filter(|s| {
        !s.is_empty()
            && s.len() <= 128
            && s.as_bytes()[0].is_ascii_alphanumeric()
            && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    })
}
fn vc_valid_provider_patch(raw: &Doc) -> bool {
    raw.keys().all(|k| matches!(k.as_str(), "apiKey" | "model" | "voice"))
        && raw.get("apiKey").is_none_or(|v| v.is_null() || vc_valid_api_key(Some(v)))
        && raw.get("model").is_none_or(|v| v.is_null() || vc_valid_model(Some(v)).is_some())
        && raw.get("voice").is_none_or(|v| v.is_null() || vc_valid_voice(Some(v)).is_some())
}

/// `assertVoiceConversationPatch` (`packages/server/src/speech/voice-conversation-config.ts`).
pub(super) fn assert_voice_conversation_patch(patch: &Value) -> Result<(), Failure> {
    let Some(vc) = patch.as_object().and_then(|o| o.get("voiceConversation")) else {
        return Ok(());
    };
    if vc.is_null() {
        return Ok(());
    }
    let valid = vc.as_object().is_some_and(|obj| {
        obj.keys().all(|k| matches!(k.as_str(), "geminiLive" | "openaiRealtime"))
            && obj.values().all(|v| v.is_null() || v.as_object().is_some_and(vc_valid_provider_patch))
    });
    if valid { Ok(()) } else { Err(Failure::Invalid("Invalid voice conversation settings patch".into())) }
}

/// `checkConversationDefault` (`packages/server/src/server/routes/settings.ts`).
pub(super) fn check_conversation_default(before: &Doc, after: &Doc) -> Result<(), Failure> {
    fn mode(doc: &Doc) -> Option<&Value> {
        doc.get("ui")
            .and_then(Value::as_object)
            .and_then(|ui| ui.get("settings"))
            .and_then(Value::as_object)
            .and_then(|s| s.get("newConversationPermissions"))
    }
    let next = mode(after);
    if next != mode(before) {
        let valid = match next {
            None => true,
            Some(Value::String(s)) if s == "autonomous" || s == "supervised" => true,
            _ => false,
        };
        if !valid {
            return Err(Failure::Invalid("Invalid new conversation permissions".into()));
        }
    }
    Ok(())
}

/// `publicVoiceConversationConfig` (`packages/server/src/speech/voice-conversation-config.ts`).
fn sanitize_voice_conversation(value: &Value) -> Option<Value> {
    let vc = value.as_object()?;
    let secrets: Vec<&str> = ["geminiLive", "openaiRealtime"]
        .into_iter()
        .filter_map(|p| vc.get(p).and_then(Value::as_object).and_then(|o| vc_trimmed(o.get("apiKey"))))
        .collect();
    let project = |provider: &str| {
        let Some(raw) = vc.get(provider).and_then(Value::as_object) else {
            return json!({ "hasApiKey": false });
        };
        let mut out = Doc::new();
        out.insert("hasApiKey".into(), json!(vc_valid_api_key(raw.get("apiKey"))));
        if let Some(model) = vc_valid_model(raw.get("model"))
            && !secrets.contains(&model)
        {
            out.insert("model".into(), json!(model));
        }
        if let Some(voice) = vc_valid_voice(raw.get("voice"))
            && vc_valid_provider_patch(raw)
            && !secrets.contains(&voice)
        {
            out.insert("voice".into(), json!(voice));
        }
        Value::Object(out)
    };
    Some(json!({
        "geminiLive": project("geminiLive"),
        "openaiRealtime": project("openaiRealtime"),
    }))
}

/// Each entry's known fields only: the key becomes `hasApiKey`, and no field may repeat a key.
fn sanitize_sound_providers(value: &Value) -> Option<Value> {
    let all = value.as_object()?;
    let secrets: Vec<&str> =
        all.values().filter_map(|entry| vc_trimmed(entry.get("apiKey"))).filter(|key| !key.is_empty()).collect();
    let project = |raw: &Doc| {
        let mut out = Doc::new();
        out.insert("hasApiKey".into(), json!(vc_trimmed(raw.get("apiKey")).is_some_and(|key| !key.is_empty())));
        for field in ["name", "baseUrl", "sttModel", "ttsModel", "liveModel", "ttsVoice", "liveVoice"] {
            let Some(value) = raw.get(field).and_then(Value::as_str) else { continue };
            let url = field != "baseUrl" || canonical_base_url(value).is_some();
            if url && !secrets.iter().any(|secret| value.contains(secret)) {
                out.insert(field.into(), json!(value));
            }
        }
        Value::Object(out)
    };
    Some(Value::Object(all.iter().filter_map(|(id, entry)| Some((id.clone(), project(entry.as_object()?)))).collect()))
}

/// `sanitizeServerOwner`: speech, voiceConversation and soundProviders keys are replaced by
/// `hasApiKey`.
pub(super) fn sanitize_server(mut server: Doc) -> Doc {
    if let Some(providers) = server.remove("soundProviders").and_then(|v| sanitize_sound_providers(&v)) {
        server.insert("soundProviders".into(), providers);
    }
    if let Some(vc) = server.remove("voiceConversation").and_then(|v| sanitize_voice_conversation(&v)) {
        server.insert("voiceConversation".into(), vc);
    }
    let hide = |owner: &mut Doc| {
        let key = owner.remove("apiKey");
        owner.insert(
            "hasApiKey".into(),
            json!(key.as_ref().and_then(Value::as_str).is_some_and(|s| !js_trim(s).is_empty())),
        );
    };
    let Some(Value::Object(speech)) = server.get_mut("speech") else {
        server.remove("speech");
        return server;
    };
    hide(speech);
    for direction in ["stt", "tts"] {
        if let Some(Value::Object(sub)) = speech.get_mut(direction) {
            hide(sub);
        } else {
            speech.remove(direction);
        }
    }
    server
}

fn multi_backend_flag(doc: &Doc) -> Option<&Value> {
    doc.get("ui")?.get("settings")?.get("multiBackend")
}

/// Check host-owned config fields against the complete document under the write lock.
pub(super) fn host_only(before: &Doc, after: &Doc) -> Result<(), Failure> {
    if multi_backend_flag(before) != multi_backend_flag(after) {
        return Err(Failure::HostOnly);
    }
    let (before, after) = (before.get("server"), after.get("server"));
    let sidecars = |server: Option<&Value>| {
        server.and_then(|s| s.get("sidecarsOverDirectHttps")).and_then(Value::as_bool) == Some(true)
    };
    match before.and_then(|s| s.get("listeningMode")) == after.and_then(|s| s.get("listeningMode"))
        && before.and_then(|s| s.get("httpsPort")) == after.and_then(|s| s.get("httpsPort"))
        && before.and_then(|s| s.get("serverId")) == after.and_then(|s| s.get("serverId"))
        && sidecars(before) == sidecars(after)
    {
        true => Ok(()),
        false => Err(Failure::HostOnly),
    }
}

pub(crate) fn check_memory_patch(before: &Doc, patch: &Value, needs_opt_in: bool) -> Result<(), Failure> {
    if needs_opt_in
        && multi_backend_flag(before).and_then(Value::as_bool) != Some(true)
        && patch.get("memoryEnabled").is_some()
    {
        return Err(Failure::HostOnly);
    }
    Ok(())
}

/// `enforceSpeechCredentialPairing`: a changed base URL saved without its key clears the stored key.
pub(super) fn speech_pairing(patch: &Value, current: &Doc) -> Value {
    let mut patch = patch.clone();
    let Some(Value::Object(speech)) = patch.get_mut("speech") else { return patch };
    let current = current.get("speech").and_then(Value::as_object);
    let url = |o: Option<&Doc>| o.and_then(|o| o.get("baseUrl")).filter(|v| !v.is_null()).cloned().unwrap_or(json!(""));
    let unpaired = |patch: &Doc, current: Option<&Doc>| {
        patch.contains_key("baseUrl") && !patch.contains_key("apiKey") && url(Some(patch)) != url(current)
    };
    if unpaired(speech, current) {
        speech.insert("apiKey".into(), Value::Null);
    }
    for direction in ["stt", "tts"] {
        if let Some(Value::Object(fields)) = speech.get_mut(direction)
            && fields.contains_key("baseUrl")
            && !fields.contains_key("apiKey")
            && unpaired(fields, current.and_then(|c| c.get(direction)).and_then(Value::as_object))
        {
            fields.insert("apiKey".into(), Value::Null);
        }
    }
    patch
}
