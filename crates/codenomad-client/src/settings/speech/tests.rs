use super::*;
use serde_json::json;

#[test]
fn speech_patch_confirmed_verifies_values_and_clears_but_never_key_writes() {
    let snapshot = json!({
        "speech": {"sttProvider": "openai", "playbackMode": "buffered"},
        "soundProviders": {
            "openai": {"hasApiKey": false, "sttModel": "whisper-1"},
            "local": {"hasApiKey": true, "name": "Local", "ttsModel": ""}
        }
    });
    for confirmed in [
        json!({"speech": {"sttProvider": "openai", "playbackMode": "buffered"}}),
        json!({"soundProviders": {"openai": {"apiKey": null, "sttModel": "whisper-1"}}}),
        json!({"soundProviders": {"local": {"name": "Local", "ttsModel": ""}, "gone": null}}),
    ] {
        assert!(speech_patch_confirmed(&confirmed, &snapshot), "{confirmed}");
    }
    for unconfirmed in [
        json!({}),
        json!({"speech": {"ttsProvider": "system"}}),
        json!({"soundProviders": {"local": null}}),
        json!({"soundProviders": {"local": {"apiKey": null}}}),
        json!({"soundProviders": {"local": {"apiKey": "sk-new"}}}),
    ] {
        assert!(
            !speech_patch_confirmed(&unconfirmed, &snapshot),
            "{unconfirmed}"
        );
    }
}

#[test]
fn capabilities_name_the_providers_that_serve_each_direction() {
    let caps = parse_speech_capabilities(&json!({
        "available": true,
        "configured": true,
        "sttProvider": "openai",
        "ttsProvider": "system",
        "soundProviders": [
            {"id": "openai", "name": "OpenAI", "key": "environment", "sttModel": "gpt-transcribe"},
            {"id": "gemini", "name": "Gemini", "key": "missing", "liveModel": "live"}
        ]
    }))
    .unwrap();
    assert_eq!(caps.stt_provider.as_deref(), Some("openai"));
    assert_eq!(caps.tts_provider.as_deref(), Some(SYSTEM_PROVIDER));
    let openai = caps.sound_provider(OPENAI_PROVIDER).unwrap();
    assert!(openai.transcribes() && !openai.reads_aloud());
    let gemini = caps.sound_provider(GEMINI_PROVIDER).unwrap();
    assert_eq!(gemini.key, SoundKey::Missing);
    assert!(!gemini.transcribes());
}
