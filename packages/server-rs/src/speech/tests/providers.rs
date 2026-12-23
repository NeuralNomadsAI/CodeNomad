//! `server.soundProviders`: the conversion of the older fields, and where a key may and may not go.
use serde_json::{Value, json};

use super::{Harness, test_client};
use crate::{
    settings::{Kind, sound_providers::converted},
    speech::config::{capabilities_json, resolve_stt_settings, resolve_tts_settings},
};

const TTS: &str = "gpt-realtime-2.1-mini";
const OPENAI: &str = "https://api.openai.com/v1";

fn server(value: Value) -> serde_json::Map<String, Value> {
    value.as_object().unwrap().clone()
}

/// The written document: the selections and the providers.
fn document(stt: &str, tts: &str, providers: Value) -> Value {
    json!({"speech": {"sttProvider": stt, "ttsProvider": tts}, "soundProviders": providers})
}

#[test]
fn older_configurations_convert_to_providers() {
    let input = json!({"apiKey": "sk-in", "baseUrl": "https://in.example/v1", "model": "in-model"});
    let custom = json!({"apiKey": "sk-c", "name": "corp.example", "baseUrl": "https://corp.example/v1",
        "sttModel": "whisper", "ttsModel": TTS});
    let cases = [
        (
            "shared key",
            json!({"speech": {"apiKey": "sk-one"}}),
            None,
            document("openai", "openai", json!({"openai": {"apiKey": "sk-one"}})),
        ),
        (
            "separate input and output",
            json!({"speech": {"separateProviders": true, "stt": input,
                "tts": {"apiKey": "sk-out", "baseUrl": "https://out.example/v1"}}}),
            None,
            document(
                "speech-input",
                "speech-output",
                json!({
                    "speech-input": {"apiKey": "sk-in", "name": "in.example", "baseUrl": "https://in.example/v1",
                        "sttModel": "in-model"},
                    "speech-output": {"apiKey": "sk-out", "name": "out.example", "baseUrl": "https://out.example/v1",
                        "ttsModel": TTS},
                }),
            ),
        ),
        (
            "input only",
            json!({"speech": {"separateProviders": true, "stt": input}}),
            None,
            document(
                "speech-input",
                "openai",
                json!({"speech-input": {"apiKey": "sk-in", "name": "in.example", "baseUrl": "https://in.example/v1",
                    "sttModel": "in-model"}}),
            ),
        ),
        (
            "conversation key only",
            json!({"voiceConversation": {"openaiRealtime": {"apiKey": "sk-live", "model": "gpt-realtime"}},
                "logLevel": "INFO"}),
            None,
            json!({"logLevel": "INFO", "speech": {"sttProvider": "openai", "ttsProvider": "openai"},
                "soundProviders": {"openai": {"apiKey": "sk-live", "liveModel": "gpt-realtime"}}}),
        ),
        ("environment only", json!({}), None, document("openai", "openai", json!({}))),
        (
            "environment with a host URL",
            json!({}),
            Some("https://corp.example/v1"),
            document(
                "speech",
                "speech",
                json!({"speech": {"name": "corp.example", "baseUrl": "https://corp.example/v1",
                    "sttModel": "gpt-transcribe", "ttsModel": TTS}}),
            ),
        ),
        (
            "custom URL",
            json!({"speech": {"apiKey": "sk-c", "baseUrl": "https://corp.example/v1", "sttModel": "whisper"}}),
            None,
            document("speech", "speech", json!({"speech": custom})),
        ),
        (
            "URL differing by a slash",
            json!({"speech": {"apiKey": "sk-c", "baseUrl": "https://corp.example/v1", "sttModel": "whisper",
                "separateProviders": true, "tts": {"baseUrl": "https://corp.example/v1/"}}}),
            None,
            document("speech", "speech", json!({"speech": custom})),
        ),
        (
            "another address on the OpenAI host",
            json!({"speech": {"apiKey": "sk-c", "baseUrl": "http://api.openai.com:8080/custom"}}),
            None,
            document(
                "speech",
                "speech",
                json!({"speech": {"apiKey": "sk-c", "name": "api.openai.com:8080",
                    "baseUrl": "http://api.openai.com:8080/custom", "sttModel": "gpt-transcribe", "ttsModel": TTS}}),
            ),
        ),
    ];
    for (case, before, host, after) in cases {
        assert_eq!(Value::Object(converted(&server(before), host)), after, "{case}");
    }
}

fn harness(label: &str, server: &str) -> Harness {
    Harness::new(label, Some(&format!("server:\n{server}")), false)
}

/// The key and URL used to transcribe, then to read aloud.
fn used(h: &Harness) -> [(Option<String>, Option<String>); 2] {
    [resolve_stt_settings(&h.app.settings).unwrap(), resolve_tts_settings(&h.app.settings).unwrap()]
        .map(|settings| (settings.api_key, settings.base_url))
}

fn keys(h: &Harness) -> [Option<String>; 2] {
    used(h).map(|(key, _)| key)
}

fn sent(key: &str, url: &str) -> (Option<String>, Option<String>) {
    (Some(key.into()), Some(url.into()))
}

fn patch(h: &Harness, patch: Value) -> bool {
    h.app.settings.patch(Kind::Config, "server", &patch).is_ok()
}

fn written(h: &Harness) -> String {
    Value::Object(h.app.settings.owner(Kind::Config, "server")).to_string()
}

const SHARED_CUSTOM: &str = "  speech: {apiKey: sk-old, baseUrl: 'https://a.example/v1'}\n";

#[test]
fn the_first_save_converts_and_deletes_the_older_fields() {
    let h = harness("sound-first", "  speech: {apiKey: sk-old, playbackMode: buffered}\n  logLevel: INFO\n");
    assert!(patch(&h, json!({"soundProviders": {"openai": {"apiKey": null}}})));
    assert_eq!(keys(&h), [None, None]);
    let written = written(&h);
    assert!(!written.contains("sk-old"), "{written}");
    assert!(written.contains("buffered") && written.contains("INFO"), "{written}");
}

#[test]
fn a_removed_provider_leaves_no_key_and_no_selection() {
    let h = harness("sound-remove", SHARED_CUSTOM);
    assert_eq!(keys(&h)[0].as_deref(), Some("sk-old"));
    assert!(patch(&h, json!({"soundProviders": {"speech": null}})));
    assert!(!written(&h).contains("sk-old"));
    assert_eq!(keys(&h), [None, None]);
    let caps = capabilities_json(&h.app.settings, true).unwrap();
    assert!(caps.get("sttProvider").is_none() && caps.get("ttsProvider").is_none(), "{caps}");
}

#[test]
fn a_new_key_or_base_url_leaves_no_older_key() {
    let h = harness("sound-change", SHARED_CUSTOM);
    assert!(patch(&h, json!({"soundProviders": {"speech": {"apiKey": "sk-new"}}})));
    assert_eq!(used(&h)[0], sent("sk-new", "https://a.example/v1"));
    assert!(!written(&h).contains("sk-old"));
    assert!(patch(&h, json!({"soundProviders": {"speech": {"baseUrl": "https://b.example/v1"}}})));
    assert_eq!(keys(&h), [None, None]);
    assert!(!written(&h).contains("sk-new"));
    // The fixed services take no URL at all.
    assert!(!patch(&h, json!({"soundProviders": {"openai": {"baseUrl": "https://b.example/v1"}}})));

    // Both forms in the first save.
    let h = harness("sound-mixed", SHARED_CUSTOM);
    assert!(patch(
        &h,
        json!({"speech": {"baseUrl": "https://b.example/v1"},
            "soundProviders": {"openai": {"liveModel": "gpt-realtime"}}}),
    ));
    assert_eq!(keys(&h), [None, None]);
    assert!(!written(&h).contains("sk-old"));
}

#[test]
fn an_added_base_url_takes_no_stored_key() {
    let h = harness("sound-orphan", "  soundProviders:\n    x: {name: X, apiKey: sk-orphan}\n");
    assert!(patch(&h, json!({"soundProviders": {"x": {"baseUrl": "https://b.example/v1"}}})));
    assert!(!written(&h).contains("sk-orphan"));
}

#[test]
fn an_older_client_never_moves_a_key_to_another_service() {
    let h = harness("sound-older-own", SHARED_CUSTOM);
    assert!(patch(&h, json!({"soundProviders": {}})));
    assert!(patch(&h, json!({"speech": {"tts": {"apiKey": "sk-out", "baseUrl": "https://b.example/v1"}}})));
    let split = [sent("sk-old", "https://a.example/v1"), sent("sk-out", "https://b.example/v1")];
    assert_eq!(used(&h), split);
    // Two providers: a shared key names neither.
    assert!(patch(&h, json!({"speech": {"apiKey": "sk-which"}})));
    assert_eq!(used(&h), split);

    let h =
        harness("sound-older-gemini", "  speech: {sttProvider: gemini, ttsProvider: gemini}\n  soundProviders: {}\n");
    assert!(patch(&h, json!({"speech": {"apiKey": "sk-speech"}})));
    assert!(!written(&h).contains("sk-speech"));
}

#[test]
fn an_older_client_still_reaches_the_providers_in_use() {
    let h = harness("sound-older", SHARED_CUSTOM);
    assert!(patch(&h, json!({"soundProviders": {}})));
    assert!(patch(&h, json!({"speech": {"apiKey": "sk-next"}})));
    assert_eq!(used(&h)[1], sent("sk-next", "https://a.example/v1"));
    assert!(!written(&h).contains("sk-old"));
    assert!(patch(&h, json!({"speech": {"apiKey": null}})));
    assert_eq!(keys(&h), [None, None]);
    assert!(!written(&h).contains("sk-next"));

    assert!(patch(&h, json!({"speech": {"apiKey": "sk-a"}})));
    assert!(patch(&h, json!({"speech": {"baseUrl": "https://b.example/v1"}})));
    assert_eq!(keys(&h), [None, None]);
    assert!(!written(&h).contains("sk-a"));

    assert!(patch(&h, json!({"voiceConversation": {"geminiLive": {"apiKey": "sk-gem"}}})));
    assert!(written(&h).contains("sk-gem"));
    assert!(patch(&h, json!({"voiceConversation": null})));
    assert!(!written(&h).contains("sk-gem"));
}

#[test]
fn the_environment_key_only_goes_to_the_host_url() {
    let h = harness("sound-env", "  soundProviders:\n    other: {name: Other, baseUrl: 'https://other.example/v1'}\n");
    h.app.settings.set_speech_env_for_test(Some("sk-env"), None);
    let caps = capabilities_json(&h.app.settings, true).unwrap();
    assert_eq!(caps["soundProviders"][0]["key"], "environment");
    assert_eq!(caps["soundProviders"][2]["key"], "missing");
    assert_eq!(used(&h)[0], sent("sk-env", OPENAI));
    assert!(patch(&h, json!({"speech": {"sttProvider": "other"}})));
    assert_eq!(keys(&h)[0], None);
}

#[test]
fn an_unknown_or_device_provider_gets_no_key() {
    let h = harness("sound-unknown", "  speech: {apiKey: sk-one, sttProvider: gone, ttsProvider: system}\n");
    assert_eq!(keys(&h), [None, None]);
}

#[tokio::test]
async fn no_route_or_event_returns_a_key() {
    let h = harness(
        "sound-secret",
        concat!(
            "  speech: {apiKey: sk-shared, separateProviders: true, stt: {apiKey: sk-in, baseUrl: 'https://in.example/v1'}}\n",
            "  voiceConversation: {geminiLive: {apiKey: sk-gem}}\n",
        ),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/api/storage/config/server", listener.local_addr().unwrap());
    let router = crate::settings::routes().with_state(h.app.clone());
    let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let events = h.app.events.subscribe();
    let client = test_client();
    let clean = |text: String| {
        assert!(!text.contains("sk-"), "a key left the server: {text}");
        text
    };
    let read = async |url: String| clean(client.get(url).send().await.unwrap().text().await.unwrap());
    // Before and after the conversion.
    for body in [json!({"logLevel": "INFO"}), json!({"soundProviders": {"openai": {"apiKey": "sk-new"}}})] {
        read(url.clone()).await;
        read(format!("{url}?authoritative=1")).await;
        clean(capabilities_json(&h.app.settings, true).unwrap().to_string());
        let reply = client.patch(&url).json(&body).send().await.unwrap();
        assert!(reply.status().is_success());
        clean(reply.text().await.unwrap());
    }
    let mut published = 0;
    while let crate::events::Next::Frame(frame) = h.app.events.pop(&events) {
        published += usize::from(frame.contains("storage.configChanged"));
        clean(frame.to_string());
    }
    assert_eq!(published, 2);
    task.abort();
}
