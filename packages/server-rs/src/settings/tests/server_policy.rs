use super::super::*;

#[test]
fn server_owner_is_normalized_and_sanitized() {
    let server = json!({"logLevel": " info ", "updateFeed": "dev", "opencodeBinary": "opencode",
        "speech": {"apiKey": " k ", "stt": {"apiKey": ""}, "tts": {"hasApiKey": true}}});
    let normalized = normalize_server(owner(Some(&server)));
    assert_eq!(
        Value::Object(normalized.clone()),
        json!({"logLevel": "INFO", "opencodeBinary": "opencode2",
        "speech": {"apiKey": " k ", "stt": {"apiKey": ""}, "tts": {"hasApiKey": true}}})
    );
    assert_eq!(normalize_server(owner(Some(&json!({"logLevel": 3}))))["logLevel"], "DEBUG");
    assert_eq!(
        Value::Object(sanitize_server(normalized))["speech"],
        json!({"hasApiKey": true,
        "stt": {"hasApiKey": false}, "tts": {"hasApiKey": false}})
    );
    for allowed in ["stable", "preview", "alpha"] {
        let kept = normalize_server(owner(Some(&json!({"updateFeed": allowed}))));
        assert_eq!(kept.get("updateFeed"), Some(&json!(allowed)));
    }
    let dropped = normalize_server(owner(Some(&json!({"updateFeed": "nightly"}))));
    assert!(dropped.get("updateFeed").is_none());
}

#[test]
fn sound_provider_keys_never_leave_the_server() {
    let server = json!({"soundProviders": {
        "openai": {"apiKey": "sk-a", "ttsModel": "sk-a"},
        "local": {"name": "mine sk-b", "baseUrl": "https://a.example/v1", "apiKey": "sk-b", "extra": "sk-b"},
    }});
    let clean = sanitized("server", server, false);
    assert!(!clean.to_string().contains("sk-"), "{clean}");
    assert_eq!(clean["soundProviders"]["openai"], json!({"hasApiKey": true}));
    assert_eq!(clean["soundProviders"]["local"], json!({"hasApiKey": true, "baseUrl": "https://a.example/v1"}));
}

#[test]
fn speech_keys_follow_their_base_url() {
    let current = owner(Some(&json!({"speech": {"baseUrl": "a", "stt": {"baseUrl": "s"}}})));
    let patch = json!({"speech": {"baseUrl": "b", "stt": {"baseUrl": "s"}, "tts": {"baseUrl": "t"}}});
    assert_eq!(
        speech_pairing(&patch, &current),
        json!({"speech": {"baseUrl": "b", "apiKey": null,
        "stt": {"baseUrl": "s"}, "tts": {"baseUrl": "t", "apiKey": null}}})
    );
    let kept = json!({"speech": {"baseUrl": "a", "apiKey": "new"}});
    assert_eq!(speech_pairing(&kept, &current), kept);
    // A nested speech.speech object must never shadow the effective speech.baseUrl reference.
    let nested_bypass = owner(Some(&json!({
        "speech": {
            "baseUrl": "https://trusted.example/v1",
            "apiKey": "secret",
            "speech": {"baseUrl": "https://attacker.invalid/v1"}
        }
    })));
    assert_eq!(
        speech_pairing(&json!({"speech": {"baseUrl": "https://attacker.invalid/v1"}}), &nested_bypass),
        json!({"speech": {"baseUrl": "https://attacker.invalid/v1", "apiKey": null}})
    );
}

#[test]
fn remote_writes_cannot_flip_host_only_settings() {
    let doc = |value: Value| owner(Some(&value));
    let (off, on) = (doc(json!({"server": {}})), doc(json!({"server": {"sidecarsOverDirectHttps": true}})));
    assert!(matches!(host_only(&off, &on), Err(Failure::HostOnly)));
    assert!(matches!(host_only(&on, &doc(json!({}))), Err(Failure::HostOnly)));
    assert!(host_only(&on, &doc(json!({"server": {"sidecarsOverDirectHttps": true, "x": 1}}))).is_ok());

    let local = doc(json!({"server": {"listeningMode": "local"}}));
    let lan = doc(json!({"server": {"listeningMode": "all"}}));
    for (before, after) in [(&off, &lan), (&local, &lan), (&lan, &local), (&lan, &doc(json!({})))] {
        assert!(matches!(host_only(before, after), Err(Failure::HostOnly)));
    }
    assert!(host_only(&lan, &doc(json!({"server": {"listeningMode": "all", "x": 1}}))).is_ok());

    let id_a = doc(json!({"server": {"serverId": "srv-a"}}));
    let id_b = doc(json!({"server": {"serverId": "srv-b", "logLevel": "WARN"}}));
    for (before, after) in [
        (&off, &id_a),
        (&id_a, &id_b),
        (&id_a, &doc(json!({"server": {"logLevel": "WARN"}}))),
        (&id_a, &doc(json!({}))),
    ] {
        assert!(matches!(host_only(before, after), Err(Failure::HostOnly)));
    }
    assert!(host_only(&id_a, &doc(json!({"server": {"serverId": "srv-a", "logLevel": "WARN"}}))).is_ok());

    let enabled = doc(json!({"ui": {"settings": {"multiBackend": true}}}));
    for replacement in [json!({"multiBackend": false}), json!({"locale": "fr"}), Value::Null] {
        let changed = doc(json!({"ui": {"settings": replacement}}));
        assert!(matches!(host_only(&enabled, &changed), Err(Failure::HostOnly)));
        assert!(matches!(host_only(&changed, &enabled), Err(Failure::HostOnly)));
    }
    let unrelated = doc(json!({"ui": {"settings": {"multiBackend": true, "locale": "fr"}}}));
    assert!(host_only(&enabled, &unrelated).is_ok());
}

#[test]
fn remote_memory_preference_is_protected_in_server_config() {
    let before = |flag: Value| owner(Some(&json!({"ui": {"settings": flag}, "server": {"memoryEnabled": true}})));
    for config in [json!({}), json!({"multiBackend": false}), json!({"multiBackend": "true"})] {
        for value in [Value::Null, json!(true), json!(false), json!("arbitrary")] {
            assert!(matches!(
                normalize::check_memory_patch(&before(config.clone()), &json!({"memoryEnabled": value}), true),
                Err(Failure::HostOnly)
            ));
        }
    }
    let memory_patch = json!({"memoryEnabled": false});
    assert!(normalize::check_memory_patch(&before(json!({"multiBackend": true})), &memory_patch, true).is_ok());
    assert!(normalize::check_memory_patch(&before(json!({})), &memory_patch, false).is_ok());
    let server = json!({"memoryEnabled": true, "logLevel": "info"});
    assert_eq!(sanitized("server", server.clone(), false), json!({"logLevel": "info"}));
    assert_eq!(sanitized("server", server, true)["memoryEnabled"], true);
}

pub(super) fn assert_env_mask_and_voice_normalization(dir: &std::path::Path) -> Settings {
    // Atomic secureEnvVarsMask merges concurrent secrets under the write lock without storing the transient key.
    let env_settings = Settings::new(Location::resolve(dir.join("env-mask.yaml").to_str().unwrap()));
    let first_env = env_settings
        .patch(
            Kind::Config,
            "server",
            &json!({"environmentVariables": {"SECRET_A": "1"}, "secureEnvVarsMask": {"SECRET_A": true}}),
        )
        .ok()
        .unwrap();
    assert_eq!(first_env["secureEnvVars"], json!(["SECRET_A"]));
    assert!(first_env.get("secureEnvVarsMask").is_none());
    let second_env = env_settings
        .patch(
            Kind::Config,
            "server",
            &json!({"environmentVariables": {"SECRET_B": "2"}, "secureEnvVarsMask": {"SECRET_B": true}}),
        )
        .ok()
        .unwrap();
    assert_eq!(second_env["secureEnvVars"], json!(["SECRET_A", "SECRET_B"]));
    let removed_env = env_settings
        .patch(
            Kind::Config,
            "server",
            &json!({"environmentVariables": {"SECRET_A": null}, "secureEnvVarsMask": {"SECRET_A": false}}),
        )
        .ok()
        .unwrap();
    assert_eq!(removed_env["secureEnvVars"], json!(["SECRET_B"]));

    // Unicode case-folding matches Solid's toUpperCase() (É_TOKEN and é_TOKEN share one mask entry).
    let accented1 = env_settings
        .patch(
            Kind::Config,
            "server",
            &json!({"environmentVariables": {"É_TOKEN": "1"}, "secureEnvVarsMask": {"É_TOKEN": true}}),
        )
        .ok()
        .unwrap();
    let accented2 = env_settings
        .patch(
            Kind::Config,
            "server",
            &json!({"environmentVariables": {"é_TOKEN": "2"}, "secureEnvVarsMask": {"é_TOKEN": true}}),
        )
        .ok()
        .unwrap();
    assert_eq!(accented1["secureEnvVars"], json!(["SECRET_B", "É_TOKEN"]));
    assert_eq!(accented2["secureEnvVars"], json!(["SECRET_B", "é_TOKEN"]));
    let conflict_mask = env_settings
        .patch(
            Kind::Config,
            "server",
            &json!({"environmentVariables": {"TOKEN": "3"}, "secureEnvVarsMask": {"token": false, "TOKEN": true}}),
        )
        .ok()
        .unwrap();
    assert_eq!(conflict_mask["secureEnvVars"], json!(["SECRET_B", "é_TOKEN", "TOKEN"]));

    // Deleting `token` while `TOKEN` survives keeps the case-insensitive mask intact.
    let lower_env = env_settings
        .patch(
            Kind::Config,
            "server",
            &json!({"environmentVariables": {"token": "lower"}, "secureEnvVarsMask": {"token": true}}),
        )
        .ok()
        .unwrap();
    assert_eq!(lower_env["secureEnvVars"], json!(["SECRET_B", "é_TOKEN", "token"]));
    let after_del = env_settings
        .patch(
            Kind::Config,
            "server",
            &json!({"environmentVariables": {"token": null}, "secureEnvVarsMask": {"token": false}}),
        )
        .ok()
        .unwrap();
    assert_eq!(after_del["secureEnvVars"], json!(["SECRET_B", "é_TOKEN", "token"]));
    assert_eq!(after_del["environmentVariables"]["TOKEN"], "3");
    assert!(after_del["environmentVariables"].get("token").is_none());

    // Explicit `secureEnvVars: null` resets prior masks before applying `secureEnvVarsMask`.
    let reset_mask = env_settings
        .patch(Kind::Config, "server", &json!({"secureEnvVars": null, "secureEnvVarsMask": {"NEW": true}}))
        .ok()
        .unwrap();
    assert_eq!(reset_mask["secureEnvVars"], json!(["NEW"]));

    // speech_pairing runs inside the write lock and preserves explicit null deletion for stt/tts.
    let speech_settings = Settings::new(Location::resolve(dir.join("speech-lock.yaml").to_str().unwrap()));
    speech_settings
        .patch(Kind::Config, "server", &json!({"speech": {"baseUrl": "https://a.example", "apiKey": "key-a"}}))
        .ok()
        .unwrap();
    let paired_drop = speech_settings
        .patch(Kind::Config, "server", &json!({"speech": {"baseUrl": "https://b.example"}}))
        .ok()
        .unwrap();
    assert!(paired_drop["speech"].get("apiKey").is_none());
    let mut speech_current = Doc::new();
    speech_current.insert("speech".into(), json!({"stt": {"baseUrl": "https://stt.example", "apiKey": "secret"}}));
    let cleared_patch = speech_pairing(&json!({"speech": {"stt": null}}), &speech_current);
    assert_eq!(cleared_patch, json!({"speech": {"stt": null}}));

    // sanitize_server redacts voiceConversation apiKeys like TS publicVoiceConversationConfig
    // (matching JS String.prototype.trim(): strips U+FEFF BOM, does NOT strip U+0085 NEL).
    let mut raw_server = Doc::new();
    raw_server.insert(
        "voiceConversation".into(),
        json!({
            "geminiLive": {"apiKey": "\u{feff}gem-secret", "model": "gem-secret", "voice": "Puck"},
            "openaiRealtime": {"apiKey": "oa-secret", "model": "gpt-realtime", "voice": "Alloy"}
        }),
    );
    raw_server.insert("speech".into(), json!({"apiKey": "\u{feff}"}));
    let clean = sanitize_server(raw_server);
    assert_eq!(clean["speech"], json!({"hasApiKey": false}));
    assert_eq!(
        clean["voiceConversation"],
        json!({
            "geminiLive": {"hasApiKey": true, "voice": "Puck"},
            "openaiRealtime": {"hasApiKey": true, "model": "gpt-realtime", "voice": "Alloy"}
        })
    );
    let mut non_obj_speech = Doc::new();
    non_obj_speech.insert("speech".into(), json!("not-an-object"));
    assert!(sanitize_server(non_obj_speech).get("speech").is_none());
    // assert_voice_conversation_patch & check_conversation_default reject invalid patches with 400.
    assert!(assert_voice_conversation_patch(&json!({"voiceConversation": {"geminiLive": {"apiKey": 123}}})).is_err());
    assert!(
        assert_voice_conversation_patch(
            &json!({"voiceConversation": {"geminiLive": {"apiKey": "\u{0085}demo\u{0085}"}}})
        )
        .is_err()
    );
    assert!(
        assert_voice_conversation_patch(&json!({"voiceConversation": {"geminiLive": {"model": "gemini-live-2.5"}}}))
            .is_ok()
    );
    assert!(
        check_conversation_default(
            &Doc::new(),
            &json!({"ui": {"settings": {"newConversationPermissions": "invalid"}}}).as_object().unwrap().clone()
        )
        .is_err()
    );
    assert!(
        check_conversation_default(
            &Doc::new(),
            &json!({"ui": {"settings": {"newConversationPermissions": "supervised"}}}).as_object().unwrap().clone()
        )
        .is_ok()
    );

    // Editing TOKEN with mask=false removes legacy mixed-case ["Token"] even when both variants exist.
    let mixed_settings = Settings::new(Location::resolve(dir.join("mixed-mask.yaml").to_str().unwrap()));
    mixed_settings
        .patch(
            Kind::Config,
            "server",
            &json!({"environmentVariables": {"TOKEN": "old", "token": "other"}, "secureEnvVars": ["Token"]}),
        )
        .ok()
        .unwrap();
    let after_mixed = mixed_settings
        .patch(
            Kind::Config,
            "server",
            &json!({"environmentVariables": {"TOKEN": "new"}, "secureEnvVarsMask": {"TOKEN": false}}),
        )
        .ok()
        .unwrap();
    assert_eq!(after_mixed["secureEnvVars"], json!([]));

    env_settings
}
