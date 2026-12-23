use super::*;
use serde_json::json;

#[test]
fn audit_prefs_voice_pairing_an_endpoint_keeps_the_input_model_inherited() {
    let saved = normalize_speech_settings(Some(&json!({
        "speech": {"separateProviders": true, "sttModel": "old"}
    })));
    let draft = SpeechDraft {
        stt_model: Some("new".into()),
        stt: SpeechDirectionDraft {
            key_write: Some(SpeechKeyWrite {
                api_key: "fixture".into(),
                base_url: "https://input.test/v1".into(),
            }),
            ..Default::default()
        },
        ..Default::default()
    };
    let patch = build_speech_patch(&saved, &draft, true, None).unwrap();
    assert_eq!(patch["speech"]["sttModel"], "new");
    assert_eq!(
        patch["speech"]["stt"],
        json!({"apiKey":"fixture", "baseUrl":"https://input.test/v1", "model":null})
    );
}

#[test]
fn audit_prefs_voice_pairing_keeps_an_explicit_input_model_equal_to_the_old_shared_model() {
    let saved = normalize_speech_settings(Some(&json!({
        "speech": {"separateProviders": true, "sttModel": "A", "stt": {"model": "A"}}
    })));
    let mut draft = SpeechDraft::default();
    draft.stt_model = Some("B".into());
    draft.stt.key_write = Some(SpeechKeyWrite {
        api_key: "fixture".into(),
        base_url: "https://input.test/v1".into(),
    });
    let patch = build_speech_patch(&saved, &draft, true, None).unwrap();
    assert_eq!(patch["speech"]["sttModel"], "B");
    assert_eq!(patch["speech"]["stt"]["apiKey"], "fixture");
    let model = patch["speech"]["stt"].get("model");
    assert!(model.is_none() || model == Some(&json!("A")), "{patch}");
}

#[test]
fn audit_prefs_voice_clearing_output_key_preserves_subsequent_model_edit() {
    let saved = normalize_speech_settings(Some(&json!({
        "speech": {"separateProviders": true, "tts": {"hasApiKey": true, "model": "old"}}
    })));
    let mut draft = SpeechDraft::default();
    draft.tts.clear_key = true;
    let clear = build_speech_patch(&saved, &draft, true, None).unwrap();
    assert_eq!(
        clear["speech"]["tts"],
        json!({"apiKey":null, "baseUrl":null, "model":null})
    );

    draft.tts.model = Some("new".into());
    let patch = build_speech_patch(&saved, &draft, true, None).unwrap();
    assert_eq!(
        patch["speech"]["tts"],
        json!({"apiKey":null, "baseUrl":null, "model":"new"})
    );
}

#[test]
fn normalize_uses_solid_defaults_and_derives_has_api_key_without_storing_secret() {
    let empty = normalize_speech_settings(None);
    assert_eq!(empty.provider, DEFAULT_PROVIDER);
    assert_eq!(empty.stt_model, DEFAULT_STT_MODEL);
    assert_eq!(empty.tts_model, DEFAULT_TTS_MODEL);
    assert_eq!(empty.tts_voice, DEFAULT_TTS_VOICE);
    assert_eq!(empty.playback_mode, SpeechPlaybackMode::Streaming);
    assert_eq!(empty.tts_format, SpeechTtsFormat::Mp3);
    assert!(!empty.has_api_key);
    assert!(!empty.separate_providers);
    assert_eq!(empty.stt.model, DEFAULT_STT_MODEL);
    assert_eq!(empty.tts.model, DEFAULT_TTS_MODEL);

    let doc = json!({
        "logLevel": "INFO",
        "speech": {
            "hasApiKey": true,
            "baseUrl": "  https://api.example.com/v1  ",
            "sttModel": "whisper-1",
            "ttsVoice": "nova",
            "playbackMode": "buffered",
            "ttsFormat": "opus",
            "separateProviders": true,
            "stt": { "apiKey": "sk-raw", "baseUrl": "https://stt.example/v1" },
            "tts": { "hasApiKey": false, "model": "tts-hd" }
        }
    });
    let parsed = normalize_speech_settings(Some(&doc));
    assert!(parsed.has_api_key);
    assert_eq!(
        parsed.base_url.as_deref(),
        Some("https://api.example.com/v1")
    );
    assert_eq!(parsed.stt_model, "whisper-1");
    assert_eq!(parsed.tts_voice, "nova");
    assert_eq!(parsed.playback_mode, SpeechPlaybackMode::Buffered);
    assert_eq!(parsed.tts_format, SpeechTtsFormat::Opus);
    assert!(parsed.separate_providers);
    assert!(parsed.stt.has_api_key);
    assert_eq!(
        parsed.stt.base_url.as_deref(),
        Some("https://stt.example/v1")
    );
    assert_eq!(parsed.stt.model, "whisper-1");
    assert!(!parsed.tts.has_api_key);
    assert_eq!(parsed.tts.model, "tts-hd");
}

#[test]
fn build_speech_patch_preserves_siblings_omits_unchanged_key_and_pairs_url_changes() {
    let saved = normalize_speech_settings(Some(&json!({
        "speech": {
            "hasApiKey": true,
            "baseUrl": "https://old.example/v1",
            "sttModel": "whisper-1",
            "ttsModel": "tts-1",
            "ttsVoice": "alloy",
            "playbackMode": "streaming",
            "ttsFormat": "mp3",
            "separateProviders": true,
            "stt": { "hasApiKey": true, "baseUrl": "https://stt-old.example/v1", "model": "whisper-large" },
            "tts": { "hasApiKey": true, "baseUrl": "https://tts-old.example/v1", "model": "tts-1" }
        }
    })));

    // Editing playback only never sends apiKey or baseUrl.
    let playback_only = SpeechDraft {
        playback_mode: Some(SpeechPlaybackMode::Buffered),
        tts_format: Some(SpeechTtsFormat::Wav),
        tts_voice: Some("  echo ".into()),
        ..SpeechDraft::default()
    };
    assert_eq!(
        build_speech_patch(&saved, &playback_only, true, None),
        Some(json!({
            "speech": {
                "playbackMode": "buffered",
                "ttsFormat": "wav",
                "ttsVoice": "echo"
            }
        }))
    );

    // Changing shared baseUrl without a new key clears apiKey: null.
    let changed_url = SpeechDraft {
        shared_base_url: Some("https://new.example/v1".into()),
        ..SpeechDraft::default()
    };
    assert_eq!(
        build_speech_patch(&saved, &changed_url, true, None),
        Some(json!({
            "speech": {
                "apiKey": null,
                "baseUrl": "https://new.example/v1"
            }
        }))
    );

    // Explicit clear_key sends apiKey: null while keeping baseUrl value.
    let cleared = SpeechDraft {
        shared_clear_key: true,
        ..SpeechDraft::default()
    };
    assert_eq!(
        build_speech_patch(&saved, &cleared, true, None),
        Some(json!({
            "speech": {
                "apiKey": null,
                "baseUrl": "https://old.example/v1"
            }
        }))
    );

    // Directional STT key clear emits all nulls; TTS URL change without key emits apiKey: null.
    let dir_edit = SpeechDraft {
        stt: SpeechDirectionDraft {
            clear_key: true,
            ..SpeechDirectionDraft::default()
        },
        tts: SpeechDirectionDraft {
            base_url: Some("https://tts-new.example/v1".into()),
            ..SpeechDirectionDraft::default()
        },
        ..SpeechDraft::default()
    };
    assert_eq!(
        build_speech_patch(&saved, &dir_edit, true, None),
        Some(json!({
            "speech": {
                "stt": { "apiKey": null, "baseUrl": null, "model": null },
                "tts": { "apiKey": null, "baseUrl": "https://tts-new.example/v1", "model": null }
            }
        }))
    );

    // Directional explicit key write always carries its captured baseUrl, even if saved changed.
    let dir_key = SpeechDraft {
        stt: SpeechDirectionDraft {
            key_write: Some(SpeechKeyWrite {
                api_key: "  sk-stt-new ".into(),
                base_url: "https://stt-old.example/v1".into(),
            }),
            ..SpeechDirectionDraft::default()
        },
        ..SpeechDraft::default()
    };
    assert_eq!(
        build_speech_patch(&saved, &dir_key, true, None),
        Some(json!({
            "speech": {
                "stt": {
                    "apiKey": "sk-stt-new",
                    "baseUrl": "https://stt-old.example/v1",
                    "model": "whisper-large"
                }
            }
        }))
    );

    // Concurrent server URL change to B cannot re-pair a key typed against A (shared, STT, TTS).
    let saved_rotated = normalize_speech_settings(Some(&json!({
        "speech": {
            "hasApiKey": true,
            "baseUrl": "https://b.example/v1",
            "sttModel": "whisper-1",
            "ttsModel": "tts-1",
            "separateProviders": true,
            "stt": { "hasApiKey": true, "baseUrl": "https://stt-b.example/v1", "model": "whisper-1" },
            "tts": { "hasApiKey": true, "baseUrl": "https://tts-b.example/v1", "model": "tts-1" }
        }
    })));
    let pinned_keys = SpeechDraft {
        shared_key_write: Some(SpeechKeyWrite {
            api_key: "sk-for-a".into(),
            base_url: "https://a.example/v1".into(),
        }),
        stt: SpeechDirectionDraft {
            key_write: Some(SpeechKeyWrite {
                api_key: "sk-stt-a".into(),
                base_url: "https://stt-a.example/v1".into(),
            }),
            ..SpeechDirectionDraft::default()
        },
        tts: SpeechDirectionDraft {
            key_write: Some(SpeechKeyWrite {
                api_key: "sk-tts-a".into(),
                base_url: "https://tts-a.example/v1".into(),
            }),
            // Explicit URL edit overrides the earlier captured URL.
            base_url: Some("https://tts-c.example/v1".into()),
            ..SpeechDirectionDraft::default()
        },
        ..SpeechDraft::default()
    };
    assert_eq!(
        build_speech_patch(&saved_rotated, &pinned_keys, true, None),
        Some(json!({
            "speech": {
                "apiKey": "sk-for-a",
                "baseUrl": "https://a.example/v1",
                "stt": {
                    "apiKey": "sk-stt-a",
                    "baseUrl": "https://stt-a.example/v1",
                    "model": null
                },
                "tts": {
                    "apiKey": "sk-tts-a",
                    "baseUrl": "https://tts-c.example/v1",
                    "model": null
                }
            }
        }))
    );
}

#[test]
fn speech_patch_confirmed_verifies_public_fields_and_null_clears_but_never_secret_writes() {
    let snapshot = json!({
        "speech": {
            "hasApiKey": true,
            "baseUrl": "https://a.example/v1",
            "sttModel": "whisper-1",
            "playbackMode": "buffered",
            "ttsFormat": "wav",
            "ttsVoice": "nova",
            "separateProviders": true,
            "stt": { "hasApiKey": false, "baseUrl": null, "model": "whisper-1" },
            "tts": { "hasApiKey": true, "baseUrl": "https://tts.example/v1", "model": "tts-hd" }
        }
    });
    assert!(speech_patch_confirmed(
        &json!({"speech": {"playbackMode": "buffered", "ttsFormat": "wav", "ttsVoice": "nova"}}),
        &snapshot
    ));
    assert!(speech_patch_confirmed(
        &json!({"speech": {"stt": {"apiKey": null, "baseUrl": null, "model": null}}}),
        &snapshot
    ));
    assert!(!speech_patch_confirmed(
        &json!({"speech": {"apiKey": "sk-new", "baseUrl": "https://a.example/v1"}}),
        &snapshot
    ));
    assert!(!speech_patch_confirmed(
        &json!({"speech": {"tts": {"apiKey": "sk-tts", "baseUrl": "https://tts.example/v1", "model": "tts-hd"}}}),
        &snapshot
    ));
    assert!(!speech_patch_confirmed(
        &json!({"speech": {"playbackMode": "streaming"}}),
        &snapshot
    ));
}

#[test]
fn parse_capabilities_tracks_separate_providers_and_configured_fallbacks() {
    let legacy = parse_speech_capabilities(&json!({
        "available": true,
        "configured": true,
        "provider": "openai-compatible",
        "supportsStt": true,
        "supportsTts": true,
        "supportsStreamingTts": false,
        "sttModel": "whisper-1",
        "ttsModel": "tts-1",
        "ttsVoice": "alloy",
        "ttsFormats": ["mp3"],
        "streamingTtsFormats": []
    }))
    .unwrap();
    assert!(!legacy.supports_separate_providers);
    assert!(legacy.stt_configured);
    assert!(legacy.tts_configured);
    assert!(!legacy.supports_streaming_tts);

    let modern = parse_speech_capabilities(&json!({
        "available": true,
        "configured": false,
        "provider": "openai-compatible",
        "supportsStt": true,
        "supportsTts": true,
        "supportsStreamingTts": true,
        "separateProviders": true,
        "sttConfigured": true,
        "ttsConfigured": false,
        "ttsBaseUrl": "https://tts.example.org:8443/v1"
    }))
    .unwrap();
    assert!(modern.supports_separate_providers);
    assert!(modern.separate_providers);
    assert!(modern.stt_configured);
    assert!(!modern.tts_configured);
    assert_eq!(
        url_display_host(modern.tts_base_url.as_deref().unwrap()).as_deref(),
        Some("tts.example.org:8443")
    );
    for mode in SpeechPlaybackMode::ALL {
        for format in SpeechTtsFormat::ALL {
            assert_eq!(
                speech_playback_support(mode, format, &modern),
                SpeechPlaybackSupport::Available
            );
        }
    }
}
