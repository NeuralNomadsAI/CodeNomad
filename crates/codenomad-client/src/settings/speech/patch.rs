//! Speech settings normalization, patch construction, and confirmation.
use super::voice_conversation::voice_conversation_patch_confirmed;
use super::{
    DEFAULT_PROVIDER, DEFAULT_STT_MODEL, DEFAULT_TTS_MODEL, DEFAULT_TTS_VOICE,
    SpeechDirectionConfig, SpeechDraft, SpeechPlaybackMode, SpeechSettings, SpeechTtsFormat,
    has_stored_key, js_trim, non_empty_trimmed,
};
use serde_json::{Map, Value, json};

/// Normalize `config.server.speech` matching Solid `normalizeSpeechSettings`.
/// Plaintext API keys are never retained on the returned model.
pub fn normalize_speech_settings(server_doc: Option<&Value>) -> SpeechSettings {
    let Some(speech) = server_doc
        .and_then(|doc| doc.get("speech"))
        .and_then(Value::as_object)
    else {
        return SpeechSettings::default();
    };
    let stt_model =
        non_empty_trimmed(speech.get("sttModel")).unwrap_or_else(|| DEFAULT_STT_MODEL.to_owned());
    let tts_model =
        non_empty_trimmed(speech.get("ttsModel")).unwrap_or_else(|| DEFAULT_TTS_MODEL.to_owned());
    let provider = match speech.get("provider").and_then(Value::as_str) {
        Some(DEFAULT_PROVIDER) => DEFAULT_PROVIDER.to_owned(),
        _ => DEFAULT_PROVIDER.to_owned(),
    };
    let direction = |key: &str, fallback_model: &str| -> SpeechDirectionConfig {
        let map = speech.get(key).and_then(Value::as_object);
        let model = map.and_then(|m| non_empty_trimmed(m.get("model")));
        SpeechDirectionConfig {
            has_api_key: map.is_some_and(has_stored_key),
            base_url: map.and_then(|m| non_empty_trimmed(m.get("baseUrl"))),
            model_inherited: model.is_none(),
            model: model.unwrap_or_else(|| fallback_model.to_owned()),
        }
    };
    let stt = direction("stt", &stt_model);
    let tts = direction("tts", &tts_model);
    SpeechSettings {
        provider,
        has_api_key: has_stored_key(speech),
        base_url: non_empty_trimmed(speech.get("baseUrl")),
        stt_model,
        tts_model,
        tts_voice: non_empty_trimmed(speech.get("ttsVoice"))
            .unwrap_or_else(|| DEFAULT_TTS_VOICE.to_owned()),
        playback_mode: SpeechPlaybackMode::parse(
            speech.get("playbackMode").and_then(Value::as_str),
        )
        .unwrap_or(SpeechPlaybackMode::Streaming),
        tts_format: SpeechTtsFormat::parse(speech.get("ttsFormat").and_then(Value::as_str))
            .unwrap_or(SpeechTtsFormat::Mp3),
        separate_providers: speech.get("separateProviders").and_then(Value::as_bool) == Some(true),
        stt,
        tts,
    }
}

/// Pair the endpoint with a key change, independently of the model override.
pub fn build_dir_save(
    clear_key: bool,
    draft_api_key: &str,
    draft_base_url: &str,
    draft_model: &str,
    stored_base_url: Option<&str>,
    shared_model: &str,
) -> Map<String, Value> {
    let mut out = Map::new();
    let trimmed_model = js_trim(draft_model);
    let model_matches_shared = trimmed_model == js_trim(shared_model);
    let model_value = if model_matches_shared || trimmed_model.is_empty() {
        Value::Null
    } else {
        json!(trimmed_model)
    };
    out.insert("model".into(), model_value);
    if clear_key {
        out.insert("apiKey".into(), Value::Null);
        out.insert("baseUrl".into(), Value::Null);
        return out;
    }
    let new_key = js_trim(draft_api_key);
    let trimmed_url = js_trim(draft_base_url);
    if !new_key.is_empty() || trimmed_url != stored_base_url.unwrap_or("") {
        out.insert(
            "apiKey".into(),
            if new_key.is_empty() {
                Value::Null
            } else {
                json!(new_key)
            },
        );
        out.insert(
            "baseUrl".into(),
            if trimmed_url.is_empty() {
                Value::Null
            } else {
                json!(trimmed_url)
            },
        );
    }
    out
}

/// Build the minimal `PATCH /api/storage/config/server` body (`{ "speech": { ... } }`),
/// preserving untouched sibling keys and enforcing credential/endpoint pairing.
pub fn build_speech_patch(
    saved: &SpeechSettings,
    draft: &SpeechDraft,
    separate_supported: bool,
    capabilities_voice: Option<&str>,
) -> Option<Value> {
    let mut speech = Map::new();

    if let Some(mode) = draft.playback_mode
        && mode != saved.playback_mode
    {
        speech.insert("playbackMode".into(), json!(mode.as_str()));
    }
    if let Some(format) = draft.tts_format
        && format != saved.tts_format
    {
        speech.insert("ttsFormat".into(), json!(format.as_str()));
    }
    let baseline_voice = capabilities_voice
        .map(js_trim)
        .filter(|v| !v.is_empty())
        .unwrap_or(saved.tts_voice.as_str());
    if let Some(voice) = draft.tts_voice.as_deref() {
        let trimmed = js_trim(voice);
        if trimmed != baseline_voice {
            speech.insert(
                "ttsVoice".into(),
                if trimmed.is_empty() {
                    Value::Null
                } else {
                    json!(trimmed)
                },
            );
        }
    }

    let effective_separate =
        separate_supported && draft.separate_providers.unwrap_or(saved.separate_providers);
    if separate_supported && effective_separate != saved.separate_providers {
        speech.insert("separateProviders".into(), json!(effective_separate));
    }

    let shared_key_write = draft
        .shared_key_write
        .as_ref()
        .filter(|kw| !js_trim(&kw.api_key).is_empty());
    let shared_new_key = shared_key_write.map_or("", |kw| js_trim(&kw.api_key));
    let shared_url = js_trim(
        draft
            .shared_base_url
            .as_deref()
            .or_else(|| shared_key_write.map(|kw| kw.base_url.as_str()))
            .unwrap_or(saved.base_url.as_deref().unwrap_or("")),
    );
    let shared_url_changed = shared_url != saved.base_url.as_deref().unwrap_or("");
    if draft.shared_clear_key || shared_url_changed || !shared_new_key.is_empty() {
        speech.insert(
            "apiKey".into(),
            if draft.shared_clear_key || shared_new_key.is_empty() {
                Value::Null
            } else {
                json!(shared_new_key)
            },
        );
        speech.insert(
            "baseUrl".into(),
            if shared_url.is_empty() {
                Value::Null
            } else {
                json!(shared_url)
            },
        );
    }

    let mut effective_stt_model = saved.stt_model.as_str();
    if let Some(model) = draft.stt_model.as_deref() {
        let trimmed = js_trim(model);
        if trimmed != saved.stt_model {
            speech.insert(
                "sttModel".into(),
                if trimmed.is_empty() {
                    Value::Null
                } else {
                    json!(trimmed)
                },
            );
            effective_stt_model = trimmed;
        }
    }

    let mut effective_tts_model = saved.tts_model.as_str();
    if let Some(model) = draft.tts_model.as_deref() {
        let trimmed = js_trim(model);
        if trimmed != saved.tts_model {
            speech.insert(
                "ttsModel".into(),
                if trimmed.is_empty() {
                    Value::Null
                } else {
                    json!(trimmed)
                },
            );
            effective_tts_model = trimmed;
        }
    }

    if effective_separate {
        let dirs = [
            ("stt", &draft.stt, &saved.stt, effective_stt_model),
            ("tts", &draft.tts, &saved.tts, effective_tts_model),
        ];
        for (name, dir_draft, dir_saved, shared_model) in dirs {
            let dir_key_write = dir_draft
                .key_write
                .as_ref()
                .filter(|kw| !js_trim(&kw.api_key).is_empty());
            let new_key = dir_key_write.map_or("", |kw| js_trim(&kw.api_key));
            let url = js_trim(
                dir_draft
                    .base_url
                    .as_deref()
                    .or_else(|| dir_key_write.map(|kw| kw.base_url.as_str()))
                    .unwrap_or(dir_saved.base_url.as_deref().unwrap_or("")),
            );
            let model = dir_draft.model.as_deref().map(js_trim);
            let url_changed = url != dir_saved.base_url.as_deref().unwrap_or("");
            let model_changed = model.is_some_and(|m| m != dir_saved.model);
            if dir_draft.clear_key || !new_key.is_empty() || url_changed || model_changed {
                let fallback = if dir_draft.clear_key || dir_saved.model_inherited {
                    ""
                } else {
                    &dir_saved.model
                };
                let dir_patch = build_dir_save(
                    dir_draft.clear_key,
                    new_key,
                    url,
                    model.unwrap_or(fallback),
                    dir_saved.base_url.as_deref(),
                    shared_model,
                );
                if !dir_patch.is_empty() {
                    speech.insert(name.into(), Value::Object(dir_patch));
                }
            }
        }
    }

    (!speech.is_empty()).then(|| json!({ "speech": Value::Object(speech) }))
}

/// Checks whether a fresh authoritative server config snapshot confirms every field in a
/// previously submitted `speech` or `voiceConversation` patch. Returns `false` if the patch
/// included any non-null `apiKey` write, because `hasApiKey: true` cannot prove which secret
/// value is stored.
pub fn speech_patch_confirmed(patch: &Value, snapshot: &Value) -> bool {
    if patch.get("voiceConversation").is_some() && patch.get("speech").is_none() {
        return voice_conversation_patch_confirmed(patch, snapshot);
    }
    let Some(speech) = patch.get("speech").and_then(Value::as_object) else {
        return false;
    };
    let saved = normalize_speech_settings(Some(snapshot));
    for (key, value) in speech {
        let ok = match key.as_str() {
            "playbackMode" => value.as_str() == Some(saved.playback_mode.as_str()),
            "ttsFormat" => value.as_str() == Some(saved.tts_format.as_str()),
            "ttsVoice" => {
                let expected = value
                    .as_str()
                    .map(js_trim)
                    .filter(|v| !v.is_empty())
                    .unwrap_or(DEFAULT_TTS_VOICE);
                saved.tts_voice == expected
            }
            "separateProviders" => value.as_bool() == Some(saved.separate_providers),
            "baseUrl" => {
                let expected = value.as_str().map(js_trim).filter(|v| !v.is_empty());
                saved.base_url.as_deref() == expected
            }
            "sttModel" => {
                let expected = value
                    .as_str()
                    .map(js_trim)
                    .filter(|v| !v.is_empty())
                    .unwrap_or(DEFAULT_STT_MODEL);
                saved.stt_model == expected
            }
            "ttsModel" => {
                let expected = value
                    .as_str()
                    .map(js_trim)
                    .filter(|v| !v.is_empty())
                    .unwrap_or(DEFAULT_TTS_MODEL);
                saved.tts_model == expected
            }
            "apiKey" => value.is_null() && !saved.has_api_key,
            "stt" => dir_patch_confirmed(value, &saved.stt, &saved.stt_model),
            "tts" => dir_patch_confirmed(value, &saved.tts, &saved.tts_model),
            _ => false,
        };
        if !ok {
            return false;
        }
    }
    true
}

fn dir_patch_confirmed(patch: &Value, saved: &SpeechDirectionConfig, shared_model: &str) -> bool {
    let Some(map) = patch.as_object() else {
        return false;
    };
    for (key, value) in map {
        let ok = match key.as_str() {
            "apiKey" => value.is_null() && !saved.has_api_key,
            "baseUrl" => {
                let expected = value.as_str().map(js_trim).filter(|v| !v.is_empty());
                saved.base_url.as_deref() == expected
            }
            "model" => {
                let expected = value
                    .as_str()
                    .map(js_trim)
                    .filter(|v| !v.is_empty())
                    .unwrap_or(shared_model);
                saved.model == expected
            }
            _ => false,
        };
        if !ok {
            return false;
        }
    }
    true
}
