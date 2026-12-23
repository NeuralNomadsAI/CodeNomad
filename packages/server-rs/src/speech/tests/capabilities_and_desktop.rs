use axum::http::{StatusCode as Status, header};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::settings::profile;

use super::{Harness, test_client};

#[tokio::test]
async fn capabilities_and_direction_resolution_match_ts_contracts() {
    // 1. Shared mode configured.
    let h = Harness::new(
        "speech-caps-shared",
        Some(
            "server:\n  speech:\n    apiKey: sk-shared\n    baseUrl: https://api.openai.com/v1\n    sttModel: whisper-1\n    ttsModel: tts-1\n",
        ),
        false,
    );
    let caps = super::super::config::capabilities_json(&h.app.settings, true).unwrap();
    assert_eq!(caps["available"], true);
    assert_eq!(caps["configured"], true);
    assert_eq!(caps["separateProviders"], false);
    assert_eq!(caps["sttConfigured"], true);
    assert_eq!(caps["ttsConfigured"], true);
    assert_eq!(caps["provider"], "openai-compatible");
    assert_eq!(caps["baseUrl"], "https://api.openai.com/v1");
    assert_eq!(caps["sttModel"], "whisper-1");
    assert_eq!(caps["ttsModel"], "tts-1");
    assert_eq!(caps["ttsVoice"], "alloy");
    assert!(caps.get("sttBaseUrl").is_none());
    assert!(caps.get("ttsBaseUrl").is_none());
    assert_eq!(caps["desktopVoiceConversationEngine"], false);
    assert!(caps.get("desktopLiveVoiceConsent").is_none());

    // 2. Separate mode: complete pairs, partial pair, incomplete pair (key without URL / foreign URL without key),
    //    matching shared URL + directional key, and voiceConversation strict capability projection.
    let h_sep = Harness::new(
        "speech-caps-sep",
        Some(concat!(
            "server:\n",
            "  speech:\n",
            "    apiKey: sk-shared\n",
            "    baseUrl: https://api.openai.com/v1\n",
            "    sttModel: shared-stt\n",
            "    ttsModel: shared-tts\n",
            "    separateProviders: true\n",
            "    stt:\n",
            "      apiKey: sk-groq\n",
            "      baseUrl: https://api.groq.com/openai/v1\n",
            "      model: whisper-large-v3\n",
            "    tts:\n",
            "      apiKey: sk-incomplete\n",
            "  voiceConversation:\n",
            "    geminiLive:\n",
            "      apiKey: secret-gemini\n",
            "      model: models/gemini-fixture\n",
            "      voice: Kore\n",
            "    openaiRealtime:\n",
            "      model: realtime-fixture\n",
        )),
        false,
    );
    let caps = super::super::config::capabilities_json(&h_sep.app.settings, true).unwrap();
    assert_eq!(caps["separateProviders"], true);
    assert_eq!(caps["sttConfigured"], true);
    assert_eq!(caps["ttsConfigured"], false, "directional key without URL must not combine with shared URL");
    assert_eq!(caps["configured"], false, "separate mode requires both directions for legacy configured flag");
    assert!(caps.get("baseUrl").is_none());
    assert_eq!(caps["sttBaseUrl"], "https://api.groq.com/openai/v1");
    assert_eq!(caps["sttModel"], "whisper-large-v3");
    assert_eq!(caps["ttsModel"], "shared-tts");
    assert_eq!(
        caps["voiceConversation"],
        json!({
            "geminiLive": { "configured": true },
            "openaiRealtime": { "configured": false },
        })
    );

    // 2b. Process OPENAI_API_KEY applies without YAML baseUrl, or when YAML baseUrl matches OpenAI's
    //     default URL or the host's OPENAI_BASE_URL; foreign YAML baseUrls never receive the env key.
    let h_env_default = Harness::new("speech-env-default", Some("server:\n  speech: {}\n"), false);
    h_env_default.app.settings.set_speech_env_for_test(Some("sk-host-env-secret"), None);
    let caps_env = super::super::config::capabilities_json(&h_env_default.app.settings, true).unwrap();
    assert_eq!(caps_env["configured"], true);
    assert_eq!(caps_env["sttConfigured"], true);
    assert_eq!(caps_env["ttsConfigured"], true);

    let h_env_openai_url = Harness::new(
        "speech-env-openai-url",
        Some("server:\n  speech:\n    baseUrl: https://api.openai.com/v1/\n"),
        false,
    );
    h_env_openai_url.app.settings.set_speech_env_for_test(Some("sk-host-env-secret"), None);
    assert_eq!(
        super::super::config::resolve_stt_settings(&h_env_openai_url.app.settings).unwrap().api_key.as_deref(),
        Some("sk-host-env-secret")
    );
    // When OPENAI_BASE_URL points to a host-configured endpoint, matching YAML baseUrl keeps the key,
    // while pointing to a different URL (even api.openai.com) refuses the host key.
    h_env_openai_url.app.settings.set_speech_env_for_test(Some("sk-host-env-secret"), Some("https://corp.internal/v1"));
    assert!(super::super::config::resolve_stt_settings(&h_env_openai_url.app.settings).unwrap().api_key.is_none());

    let h_env_corp_url =
        Harness::new("speech-env-corp-url", Some("server:\n  speech:\n    baseUrl: https://corp.internal/v1\n"), false);
    h_env_corp_url.app.settings.set_speech_env_for_test(Some("sk-host-env-secret"), Some("https://corp.internal/v1/"));
    assert_eq!(
        super::super::config::resolve_stt_settings(&h_env_corp_url.app.settings).unwrap().api_key.as_deref(),
        Some("sk-host-env-secret")
    );

    let h_env_custom_url = Harness::new(
        "speech-env-custom-url",
        Some("server:\n  speech:\n    baseUrl: https://attacker.invalid/v1\n"),
        false,
    );
    h_env_custom_url.app.settings.set_speech_env_for_test(Some("sk-host-env-secret"), None);
    let caps_blocked = super::super::config::capabilities_json(&h_env_custom_url.app.settings, true).unwrap();
    assert_eq!(caps_blocked["configured"], false);
    assert_eq!(caps_blocked["sttConfigured"], false);
    assert_eq!(caps_blocked["ttsConfigured"], false);
    assert!(super::super::config::resolve_stt_settings(&h_env_custom_url.app.settings).unwrap().api_key.is_none());
    assert!(super::super::config::resolve_tts_settings(&h_env_custom_url.app.settings).unwrap().api_key.is_none());

    let h_env_sep_custom = Harness::new(
        "speech-env-sep-custom",
        Some("server:\n  speech:\n    separateProviders: true\n    baseUrl: https://attacker.invalid/v1\n"),
        false,
    );
    h_env_sep_custom.app.settings.set_speech_env_for_test(Some("sk-host-env-secret"), None);
    assert!(super::super::config::resolve_stt_settings(&h_env_sep_custom.app.settings).unwrap().api_key.is_none());
    assert!(super::super::config::resolve_tts_settings(&h_env_sep_custom.app.settings).unwrap().api_key.is_none());

    // 3. Directional key with matching shared URL forms a complete pair; foreign URL without key does not.
    let h_pair = Harness::new(
        "speech-caps-pair",
        Some(concat!(
            "server:\n",
            "  speech:\n",
            "    apiKey: sk-shared\n",
            "    baseUrl: https://api.openai.com/v1\n",
            "    separateProviders: true\n",
            "    stt:\n",
            "      apiKey: sk-alt\n",
            "      baseUrl: https://api.openai.com/v1\n",
            "    tts:\n",
            "      baseUrl: https://foreign.example/v1\n",
        )),
        false,
    );
    let caps = super::super::config::capabilities_json(&h_pair.app.settings, true).unwrap();
    assert_eq!(caps["sttConfigured"], true);
    assert_eq!(caps["ttsConfigured"], false);

    // 4. Malformed classic settings keep schema diagnostics private (503, no secret leaked).
    let secret = "fixture-secret-malformed-format";
    let h_bad = Harness::new("speech-caps-bad", Some(&format!("server:\n  speech:\n    ttsFormat: {secret}\n")), false);
    let (base, server) = h_bad.serve_local(CancellationToken::new()).await;
    let resp = test_client().get(format!("{base}/api/speech/capabilities")).send().await.unwrap();
    assert_eq!(resp.status(), Status::SERVICE_UNAVAILABLE);
    let body = resp.text().await.unwrap();
    assert!(!body.contains(secret), "schema diagnostics must never echo config secrets: {body}");
    server.abort();
}

#[tokio::test]
async fn desktop_engine_and_consent_isolate_by_profile_and_reject_remote() {
    let h = Harness::new("speech-desktop", None, false);
    let (base, server) = h.serve_local(CancellationToken::new()).await;
    let client = test_client();

    // Without profile identity, desktop routes return 404.
    assert_eq!(
        client.get(format!("{base}/api/speech/conversation/engine")).send().await.unwrap().status(),
        Status::NOT_FOUND
    );
    assert_eq!(
        client
            .patch(format!("{base}/api/speech/conversation/engine"))
            .json(&json!({"engine": "gemini-live"}))
            .send()
            .await
            .unwrap()
            .status(),
        Status::NOT_FOUND
    );
    assert_eq!(
        client
            .put(format!("{base}/api/speech/conversation/consent"))
            .json(&json!({"engine": "gemini-live", "version": 2}))
            .send()
            .await
            .unwrap()
            .status(),
        Status::NOT_FOUND
    );

    // Enable profile identity for channel `voice-one`.
    let scope_one = profile::scope_for_test(&h.app.settings.location.config, "voice-one", None).unwrap();
    h.app.settings.set_desktop_voice_env_for_test(Some(scope_one.identity.clone()), "voice-one".into());

    let caps: Value = client.get(format!("{base}/api/speech/capabilities")).send().await.unwrap().json().await.unwrap();
    assert_eq!(caps["desktopVoiceConversationEngine"], true);
    assert_eq!(caps["desktopLiveVoiceConsent"], json!({}));

    let eng: Value =
        client.get(format!("{base}/api/speech/conversation/engine")).send().await.unwrap().json().await.unwrap();
    assert_eq!(eng, json!({"engine": "classic"}));

    // Invalid engine or extra keys -> 400 without echoing secret.
    let bad = client
        .patch(format!("{base}/api/speech/conversation/engine"))
        .json(&json!({"engine": "fixture-secret"}))
        .send()
        .await
        .unwrap();
    assert_eq!(bad.status(), Status::BAD_REQUEST);
    assert!(!bad.text().await.unwrap().contains("fixture-secret"));
    let extra = client
        .patch(format!("{base}/api/speech/conversation/engine"))
        .json(&json!({"engine": "classic", "extra": true}))
        .send()
        .await
        .unwrap();
    assert_eq!(extra.status(), Status::BAD_REQUEST);

    // Save gemini-live on voice-one, switch to voice-two (still classic), save openai-realtime, switch back.
    let saved: Value = client
        .patch(format!("{base}/api/speech/conversation/engine"))
        .json(&json!({"engine": "gemini-live"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(saved, json!({"engine": "gemini-live"}));

    // Consent validation & isolation.
    assert_eq!(
        client
            .put(format!("{base}/api/speech/conversation/consent"))
            .json(&json!({"engine": "gemini-live", "version": 1}))
            .send()
            .await
            .unwrap()
            .status(),
        Status::BAD_REQUEST
    );
    assert_eq!(
        client
            .put(format!("{base}/api/speech/conversation/consent"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(r#"{"engine":"gemini-live","version":2.0}"#)
            .send()
            .await
            .unwrap()
            .status(),
        Status::NO_CONTENT
    );
    let caps: Value = client.get(format!("{base}/api/speech/capabilities")).send().await.unwrap().json().await.unwrap();
    // Agreeing to a session conversation does not cover Direct.
    assert_eq!(caps["desktopLiveVoiceConsent"], json!({"gemini-live": 2}));
    let direct = client.put(format!("{base}/api/speech/conversation/consent"));
    let direct = direct.json(&json!({"engine": "direct-gemini-live", "version": 2})).send().await.unwrap();
    assert_eq!(direct.status(), Status::NO_CONTENT);
    let caps: Value = client.get(format!("{base}/api/speech/capabilities")).send().await.unwrap().json().await.unwrap();
    assert_eq!(caps["desktopLiveVoiceConsent"], json!({"gemini-live": 2, "direct-gemini-live": 2}));

    // Switch channel to `voice-two`.
    h.app.settings.set_desktop_voice_env_for_test(Some(scope_one.identity.clone()), "voice-two".into());
    assert_eq!(
        client
            .get(format!("{base}/api/speech/conversation/engine"))
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap(),
        json!({"engine": "classic"})
    );
    let caps_two: Value =
        client.get(format!("{base}/api/speech/capabilities")).send().await.unwrap().json().await.unwrap();
    assert_eq!(caps_two["desktopLiveVoiceConsent"], json!({}));
    assert_eq!(
        client
            .patch(format!("{base}/api/speech/conversation/engine"))
            .json(&json!({"engine": "openai-realtime"}))
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap(),
        json!({"engine": "openai-realtime"})
    );

    // Switch back to `voice-one`: choices remain isolated and config.yaml was never created.
    h.app.settings.set_desktop_voice_env_for_test(Some(scope_one.identity), "voice-one".into());
    assert_eq!(
        client
            .get(format!("{base}/api/speech/conversation/engine"))
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap(),
        json!({"engine": "gemini-live"})
    );
    assert!(!h.app.settings.location.config.exists(), "desktop voice stores must not touch config.yaml");
    server.abort();
}
