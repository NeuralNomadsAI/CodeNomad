//! `server.soundProviders`: older configurations, and where a key may and may not go.
use serde_json::{Value, json};

use super::Harness;
use crate::{
    settings::Kind,
    speech::config::{capabilities_json, resolve_stt_settings, resolve_tts_settings},
};

fn harness(label: &str, server: &str) -> Harness {
    Harness::new(label, Some(&format!("server:\n{server}")), false)
}

/// What a client is told, checked to hold no key.
fn capabilities(h: &Harness) -> Value {
    let caps = capabilities_json(&h.app.settings, true).unwrap();
    assert!(!caps.to_string().contains("sk-"), "a key left the server: {caps}");
    caps
}

/// The key and URL used to transcribe, then to read aloud.
fn used(h: &Harness) -> [(Option<String>, Option<String>); 2] {
    [resolve_stt_settings(&h.app.settings).unwrap(), resolve_tts_settings(&h.app.settings).unwrap()]
        .map(|settings| (settings.api_key, settings.base_url))
}

fn sent(key: &str, url: &str) -> (Option<String>, Option<String>) {
    (Some(key.into()), Some(url.into()))
}

fn patch(h: &Harness, patch: Value) -> bool {
    h.app.settings.patch(Kind::Config, "server", &patch).is_ok()
}

#[test]
fn one_shared_key_is_one_openai_provider() {
    let h = harness("sound-shared", "  speech:\n    apiKey: sk-one\n");
    let caps = capabilities(&h);
    assert_eq!(caps["sttProvider"], "openai");
    assert_eq!(caps["ttsProvider"], "openai");
    let ids: Vec<&str> = caps["soundProviders"].as_array().unwrap().iter().filter_map(|p| p["id"].as_str()).collect();
    assert_eq!(ids, ["openai", "gemini"]);
    let openai = sent("sk-one", "https://api.openai.com/v1");
    assert_eq!(used(&h), [openai.clone(), openai]);
}

#[test]
fn separate_input_and_output_keep_their_own_key_and_url() {
    let h = harness(
        "sound-separate",
        concat!(
            "  speech:\n",
            "    separateProviders: true\n",
            "    stt: {apiKey: sk-in, baseUrl: 'https://in.example/v1', model: in-model}\n",
            "    tts: {apiKey: sk-out, baseUrl: 'https://out.example/v1'}\n",
            "  voiceConversation:\n",
            "    geminiLive: {apiKey: sk-gem, model: gem-model}\n",
        ),
    );
    let caps = capabilities(&h);
    assert_eq!(caps["sttProvider"], "speech-input");
    assert_eq!(caps["ttsProvider"], "speech-output");
    assert_eq!(caps["sttModel"], "in-model");
    assert_eq!(caps["voiceConversation"]["geminiLive"]["configured"], true);
    assert_eq!(used(&h), [sent("sk-in", "https://in.example/v1"), sent("sk-out", "https://out.example/v1")]);
}

#[test]
fn a_conversation_only_key_registers_its_provider() {
    let h = harness("sound-live", "  voiceConversation:\n    openaiRealtime: {apiKey: sk-live, model: gpt-realtime}\n");
    let caps = capabilities(&h);
    assert_eq!(caps["voiceConversation"]["openaiRealtime"]["configured"], true);
    assert_eq!(caps["soundProviders"][0]["key"], "saved");
    assert_eq!(used(&h)[0], sent("sk-live", "https://api.openai.com/v1"));
}

#[test]
fn the_environment_key_only_goes_to_the_host_url() {
    let h = harness("sound-env", "  soundProviders:\n    other: {name: Other, baseUrl: 'https://other.example/v1'}\n");
    h.app.settings.set_speech_env_for_test(Some("sk-env"), None);
    let caps = capabilities(&h);
    assert_eq!(caps["soundProviders"][0]["key"], "environment");
    assert_eq!(caps["soundProviders"][2]["key"], "missing");
    assert_eq!(used(&h)[0], sent("sk-env", "https://api.openai.com/v1"));
    assert!(patch(&h, json!({"speech": {"sttProvider": "other"}})));
    assert_eq!(used(&h)[0].0, None);
}

#[test]
fn a_new_base_url_drops_the_key_saved_with_the_old_one() {
    let h = harness(
        "sound-moved",
        concat!(
            "  speech: {sttProvider: local}\n",
            "  soundProviders:\n",
            "    local: {name: Local, baseUrl: 'https://a.example/v1', apiKey: sk-a, sttModel: whisper}\n",
        ),
    );
    assert_eq!(used(&h)[0], sent("sk-a", "https://a.example/v1"));
    assert!(patch(&h, json!({"soundProviders": {"local": {"baseUrl": "https://b.example/v1"}}})));
    assert_eq!(used(&h)[0].0, None);
    assert!(!Value::Object(h.app.settings.owner(Kind::Config, "server")).to_string().contains("sk-a"));
    // The fixed services take no URL at all.
    assert!(!patch(&h, json!({"soundProviders": {"openai": {"baseUrl": "https://b.example/v1"}}})));
}

#[test]
fn clearing_a_key_also_clears_the_older_field_it_came_from() {
    let h = harness("sound-clear", "  speech:\n    apiKey: sk-old\n");
    assert!(patch(&h, json!({"soundProviders": {"openai": {"apiKey": null}}})));
    assert_eq!([used(&h)[0].0.clone(), used(&h)[1].0.clone()], [None, None]);
    assert!(!Value::Object(h.app.settings.owner(Kind::Config, "server")).to_string().contains("sk-old"));
}

#[test]
fn an_unknown_or_device_provider_gets_no_key() {
    let h = harness("sound-unknown", "  speech: {apiKey: sk-one, sttProvider: gone, ttsProvider: system}\n");
    assert_eq!([used(&h)[0].0.clone(), used(&h)[1].0.clone()], [None, None]);
}
