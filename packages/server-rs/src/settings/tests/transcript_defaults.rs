use super::super::*;

#[test]
fn legacy_transcript_defaults_derive_only_from_authoritative_absent_fields() {
    let dir = crate::shared::test_dir("settings-transcript-legacy");
    let settings = Settings::new(Location::resolve(dir.join("config.yaml").to_str().unwrap()));
    // Legacy Everything without saved toolGroupVisibility preserves expanded on switch to custom.
    settings
        .patch(Kind::Config, "ui", &json!({"settings": {"toolCallExpansionDefaults": {"preset": "everything"}}}))
        .ok()
        .unwrap();
    let saved = settings
        .patch(
            Kind::Config,
            "ui",
            &json!({"settings": {"toolCallExpansionDefaults": {"preset": "custom", "tools": {"read": "collapsed"}}}}),
        )
        .ok()
        .unwrap();
    assert_eq!(saved["settings"]["toolGroupVisibility"], "expanded");
    assert!(saved["settings"].get("usageMetricsExpansion").is_none());
    assert_eq!(saved["settings"]["toolCallExpansionDefaults"]["tools"]["read"], "collapsed");
    assert_eq!(saved["settings"]["toolCallExpansionDefaults"]["tools"]["bash"], "expanded");
    assert_eq!(saved["settings"]["toolCallExpansionDefaults"]["thinking"], "collapsed");

    // Balanced with thinkingBlocksExpansion: expanded and a concurrent skill edit keeps both.
    settings
        .patch(
            Kind::Config,
            "ui",
            &json!({"settings": {
                "showThinkingBlocks": true,
                "thinkingBlocksExpansion": "expanded",
                "toolCallExpansionDefaults": {"preset": "balanced", "thinking": null, "tools": null},
                "toolGroupVisibility": "hidden"
            }}),
        )
        .ok()
        .unwrap();
    let first = settings
        .patch(
            Kind::Config,
            "ui",
            &json!({"settings": {"toolCallExpansionDefaults": {"preset": "custom", "tools": {"skill": "hidden"}}}}),
        )
        .ok()
        .unwrap();
    assert_eq!(first["settings"]["toolGroupVisibility"], "hidden");
    assert_eq!(first["settings"]["usageMetricsExpansion"], "collapsed");
    assert_eq!(first["settings"]["toolCallExpansionDefaults"]["thinking"], "expanded");
    assert_eq!(first["settings"]["toolCallExpansionDefaults"]["tools"]["skill"], "hidden");
    assert_eq!(first["settings"]["toolCallExpansionDefaults"]["tools"]["bash"], "expanded");
    assert_eq!(first["settings"]["toolCallExpansionDefaults"]["tools"]["read"], "collapsed");

    // A concurrent minimal patch for read arriving after skill:hidden keeps skill:hidden.
    let second = settings
        .patch(
            Kind::Config,
            "ui",
            &json!({"settings": {"toolCallExpansionDefaults": {"preset": "custom", "tools": {"read": "expanded"}}}}),
        )
        .ok()
        .unwrap();
    assert_eq!(second["settings"]["toolCallExpansionDefaults"]["tools"]["read"], "expanded");
    assert_eq!(second["settings"]["toolCallExpansionDefaults"]["tools"]["skill"], "hidden");

    // Retired detailed with other:hidden preserves hidden for unlisted tools like write.
    settings
        .patch(
            Kind::Config,
            "ui",
            &json!({"settings": {"toolCallExpansionDefaults": {"preset": "detailed", "tools": null}}}),
        )
        .ok()
        .unwrap();
    settings
        .patch(
            Kind::Config,
            "ui",
            &json!({"settings": {"toolCallExpansionDefaults": {"preset": "detailed", "tools": {"other": "hidden"}}}}),
        )
        .ok()
        .unwrap();
    let detailed = settings
        .patch(
            Kind::Config,
            "ui",
            &json!({"settings": {"toolCallExpansionDefaults": {"preset": "custom", "tools": {"read": "expanded"}}}}),
        )
        .ok()
        .unwrap();
    assert_eq!(detailed["settings"]["toolCallExpansionDefaults"]["tools"]["read"], "expanded");
    assert_eq!(detailed["settings"]["toolCallExpansionDefaults"]["tools"]["write"], "hidden");
    assert_eq!(detailed["settings"]["toolCallExpansionDefaults"]["tools"]["skill"], "collapsed");

    // Retired detailed with tools.other: "hidden" switching to custom via thinking expansion alone
    // must still freeze read/skill/invalid at "collapsed" and other tools at "hidden".
    settings
        .patch(
            Kind::Config,
            "ui",
            &json!({"settings": {"toolCallExpansionDefaults": {"preset": "detailed", "tools": null}}}),
        )
        .ok()
        .unwrap();
    settings
        .patch(
            Kind::Config,
            "ui",
            &json!({"settings": {"toolCallExpansionDefaults": {"preset": "detailed", "tools": {"other": "hidden"}}}}),
        )
        .ok()
        .unwrap();
    let detailed_thinking = settings
        .patch(
            Kind::Config,
            "ui",
            &json!({"settings": {"thinkingBlocksExpansion": "expanded", "toolCallExpansionDefaults": {"preset": "custom", "thinking": "expanded"}}}),
        )
        .ok()
        .unwrap();
    assert_eq!(detailed_thinking["settings"]["toolCallExpansionDefaults"]["thinking"], "expanded");
    assert_eq!(detailed_thinking["settings"]["toolCallExpansionDefaults"]["tools"]["read"], "collapsed");
    assert_eq!(detailed_thinking["settings"]["toolCallExpansionDefaults"]["tools"]["write"], "hidden");

    settings
        .patch(
            Kind::Config,
            "ui",
            &json!({"settings": {"toolCallExpansionDefaults": {"preset": "detailed", "thinking": null, "tools": null}}}),
        )
        .ok()
        .unwrap();
    settings
        .patch(
            Kind::Config,
            "ui",
            &json!({"settings": {"toolCallExpansionDefaults": {"preset": "detailed", "tools": {"other": "hidden"}}}}),
        )
        .ok()
        .unwrap();
    let detailed_legacy_thinking = settings
        .patch(
            Kind::Config,
            "ui",
            &json!({"settings": {"thinkingBlocksExpansion": "expanded", "toolCallExpansionDefaults": {"preset": "custom"}}}),
        )
        .ok()
        .unwrap();
    assert_eq!(detailed_legacy_thinking["settings"]["toolCallExpansionDefaults"]["thinking"], "expanded");
    assert_eq!(detailed_legacy_thinking["settings"]["toolCallExpansionDefaults"]["tools"]["read"], "collapsed");
    assert_eq!(detailed_legacy_thinking["settings"]["toolCallExpansionDefaults"]["tools"]["write"], "hidden");

    // Partial custom hiding "other" freezes unlisted tools at their pre-patch effective value.
    settings
        .patch(
            Kind::Config,
            "ui",
            &json!({"settings": {"toolOutputExpansion": "expanded", "toolCallExpansionDefaults": {"preset": "custom", "tools": null}}}),
        )
        .ok()
        .unwrap();
    settings
        .patch(
            Kind::Config,
            "ui",
            &json!({"settings": {"toolCallExpansionDefaults": {"preset": "custom", "tools": {"bash": "collapsed"}}}}),
        )
        .ok()
        .unwrap();
    let partial_custom = settings
        .patch(
            Kind::Config,
            "ui",
            &json!({"settings": {"toolCallExpansionDefaults": {"preset": "custom", "tools": {"other": "hidden"}}}}),
        )
        .ok()
        .unwrap();
    assert_eq!(partial_custom["settings"]["toolCallExpansionDefaults"]["tools"]["other"], "hidden");
    assert_eq!(partial_custom["settings"]["toolCallExpansionDefaults"]["tools"]["bash"], "collapsed");
    assert_eq!(partial_custom["settings"]["toolCallExpansionDefaults"]["tools"]["write"], "expanded");

    // Explicit tools: null deletion is honored rather than overwritten.
    settings
        .patch(
            Kind::Config,
            "ui",
            &json!({"settings": {"toolCallExpansionDefaults": {"preset": "balanced", "tools": {"read": "hidden"}}}}),
        )
        .ok()
        .unwrap();
    let deleted = settings
        .patch(
            Kind::Config,
            "ui",
            &json!({"settings": {"showThinkingBlocks": false, "toolCallExpansionDefaults": {"preset": "custom", "tools": null}}}),
        )
        .ok()
        .unwrap();
    assert!(deleted["settings"]["toolCallExpansionDefaults"].get("tools").is_none());

    // Explicit thinkingBlocksExpansion in the same PATCH is not clobbered by legacy fallback.
    settings
        .patch(
            Kind::Config,
            "ui",
            &json!({"settings": {"thinkingBlocksExpansion": "collapsed", "toolCallExpansionDefaults": {"preset": "balanced", "thinking": null, "tools": null}}}),
        )
        .ok()
        .unwrap();
    let explicit_thinking = settings
        .patch(
            Kind::Config,
            "ui",
            &json!({"settings": {"thinkingBlocksExpansion": "expanded", "toolCallExpansionDefaults": {"preset": "custom", "tools": {"read": "expanded"}}}}),
        )
        .ok()
        .unwrap();
    assert_eq!(explicit_thinking["settings"]["thinkingBlocksExpansion"], "expanded");
    assert_eq!(explicit_thinking["settings"]["toolCallExpansionDefaults"]["thinking"], "expanded");

    // Hiding Tokens on a partial detailed profile freezes implicit usageMetricsExpansion ("expanded"),
    // without clobbering an explicit concurrent usageMetricsExpansion ("collapsed").
    settings
        .patch(
            Kind::Config,
            "ui",
            &json!({"settings": {"usageMetricsExpansion": null, "toolCallExpansionDefaults": {"preset": "detailed"}}}),
        )
        .ok()
        .unwrap();
    let hidden_detailed_usage =
        settings.patch(Kind::Config, "ui", &json!({"settings": {"showUsageMetrics": false}})).ok().unwrap();
    assert_eq!(hidden_detailed_usage["settings"]["showUsageMetrics"], false);
    assert_eq!(hidden_detailed_usage["settings"]["usageMetricsExpansion"], "expanded");

    settings.patch(Kind::Config, "ui", &json!({"settings": {"usageMetricsExpansion": "collapsed"}})).ok().unwrap();
    let hidden_explicit_usage =
        settings.patch(Kind::Config, "ui", &json!({"settings": {"showUsageMetrics": false}})).ok().unwrap();
    assert_eq!(hidden_explicit_usage["settings"]["usageMetricsExpansion"], "collapsed");

    // Explicit null entries on a fresh empty profile strip nulls instead of storing null keys.
    let fresh_settings = Settings::new(Location::resolve(dir.join("fresh-config.yaml").to_str().unwrap()));
    let fresh_deleted = fresh_settings
        .patch(
            Kind::Config,
            "ui",
            &json!({"settings": {"showThinkingBlocks": false, "toolCallExpansionDefaults": {"preset": "custom", "thinking": null, "tools": null}}}),
        )
        .ok()
        .unwrap();
    assert!(fresh_deleted["settings"]["toolCallExpansionDefaults"].get("tools").is_none());
    assert!(fresh_deleted["settings"]["toolCallExpansionDefaults"].get("thinking").is_none());
    let fresh_usage_settings = Settings::new(Location::resolve(dir.join("fresh-usage-null.yaml").to_str().unwrap()));
    let fresh_usage_null = fresh_usage_settings
        .patch(Kind::Config, "ui", &json!({"settings": {"showUsageMetrics": false, "usageMetricsExpansion": null}}))
        .ok()
        .unwrap();
    assert_eq!(fresh_usage_null["settings"]["showUsageMetrics"], false);
    assert!(fresh_usage_null["settings"].get("usageMetricsExpansion").is_none());
    let fresh_balanced_settings = Settings::new(Location::resolve(dir.join("fresh-balanced.yaml").to_str().unwrap()));
    let fresh_balanced = fresh_balanced_settings
        .patch(
            Kind::Config,
            "ui",
            &json!({"settings": {"toolCallExpansionDefaults": {"preset": "balanced", "tools": null}}}),
        )
        .ok()
        .unwrap();
    assert!(fresh_balanced["settings"]["toolCallExpansionDefaults"].get("tools").is_none());

    // Pure preset:"custom" PATCH on a partial "nothing" profile preserves inherited hidden tools.
    let nothing_settings = Settings::new(Location::resolve(dir.join("nothing-config.yaml").to_str().unwrap()));
    nothing_settings
        .patch(Kind::Config, "ui", &json!({"settings": {"toolCallExpansionDefaults": {"preset": "nothing"}}}))
        .ok()
        .unwrap();
    let pure_custom = nothing_settings
        .patch(Kind::Config, "ui", &json!({"settings": {"toolCallExpansionDefaults": {"preset": "custom"}}}))
        .ok()
        .unwrap();
    assert_eq!(pure_custom["settings"]["usageMetricsExpansion"], "collapsed");
    assert_eq!(pure_custom["settings"]["toolCallExpansionDefaults"]["tools"]["read"], "hidden");
    assert_eq!(pure_custom["settings"]["toolCallExpansionDefaults"]["tools"]["bash"], "hidden");

    // Partial "detailed" profile without a tools object strips explicit read:null instead of persisting null.
    let detailed_null = Settings::new(Location::resolve(dir.join("detailed-null.yaml").to_str().unwrap()));
    detailed_null
        .patch(Kind::Config, "ui", &json!({"settings": {"toolCallExpansionDefaults": {"preset": "detailed"}}}))
        .ok()
        .unwrap();
    let detailed_deleted_read = detailed_null
        .patch(
            Kind::Config,
            "ui",
            &json!({"settings": {"toolCallExpansionDefaults": {"preset": "custom", "tools": {"read": null}}}}),
        )
        .ok()
        .unwrap();
    assert!(detailed_deleted_read["settings"]["toolCallExpansionDefaults"]["tools"].get("read").is_none());
    assert_eq!(detailed_deleted_read["settings"]["toolCallExpansionDefaults"]["tools"]["skill"], "collapsed");
    assert_eq!(detailed_deleted_read["settings"]["toolCallExpansionDefaults"]["tools"]["bash"], "expanded");

    // Deeply nested RFC 7396 nulls inside newly created containers under settings are stripped recursively.
    let nested_null_settings = Settings::new(Location::resolve(dir.join("nested-null.yaml").to_str().unwrap()));
    let nested_null = nested_null_settings
        .patch(Kind::Config, "ui", &json!({"settings": {"notificationRouting": {"sessionDone": {"system": null}}}}))
        .ok()
        .unwrap();
    assert_eq!(nested_null["settings"]["notificationRouting"]["sessionDone"]["screen"], false);
    assert!(nested_null["settings"]["notificationRouting"]["sessionDone"].get("system").is_none());

    // Top-level {settings: null} on an empty profile strips settings instead of storing null.
    let null_settings = Settings::new(Location::resolve(dir.join("null-settings.yaml").to_str().unwrap()));
    let stripped_ui = null_settings.patch(Kind::Config, "ui", &json!({"settings": null})).ok().unwrap();
    assert!(stripped_ui.get("settings").is_none());
    assert!(null_settings.raw_config_owner("ui").is_ok());

    // First notificationRouting migration seeds legacy flags under the write lock without clobbering concurrent cells.
    let routing_settings = Settings::new(Location::resolve(dir.join("routing.yaml").to_str().unwrap()));
    routing_settings
        .patch(Kind::Config, "ui", &json!({"settings": {"osNotificationsEnabled": false, "notifyOnIdle": false}}))
        .ok()
        .unwrap();
    let routed1 = routing_settings
        .patch(Kind::Config, "ui", &json!({"settings": {"notificationRouting": {"copy": {"history": true}}}}))
        .ok()
        .unwrap();
    assert_eq!(routed1["settings"]["notificationRouting"]["copy"]["history"], true);
    assert_eq!(routed1["settings"]["notificationRouting"]["updates"]["system"], false);
    assert_eq!(routed1["settings"]["notificationRouting"]["sessionDone"]["system"], false);
    let routed2 = routing_settings
        .patch(Kind::Config, "ui", &json!({"settings": {"notificationRouting": {"files": {"screen": false}}}}))
        .ok()
        .unwrap();
    assert_eq!(routed2["settings"]["notificationRouting"]["copy"]["history"], true);
    assert_eq!(routed2["settings"]["notificationRouting"]["files"]["screen"], false);

    let env_settings = super::server_policy::assert_env_mask_and_voice_normalization(&dir);
    super::remote_history_and_yaml::assert_remote_history_and_yaml_parity(&dir, &env_settings);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn transcript_custom_preset_persists_reloads_replaces_and_restores() {
    let dir = std::env::temp_dir().join(format!("codenomad-custom-preset-{}", Uuid::new_v4()));
    let config_path = dir.join("config.yaml");
    let settings = Settings::new(Location::resolve(config_path.to_str().unwrap()));

    let custom_v1 = json!({
        "showThinkingBlocks": true,
        "thinkingBlocksExpansion": "expanded",
        "toolCallExpansionDefaults": {
            "preset": "custom",
            "thinking": "expanded",
            "tools": {
                "bash": "collapsed",
                "read": "hidden",
                "write": "expanded",
                "edit": "expanded",
                "patch": "expanded",
                "webfetch": "collapsed",
                "websearch": "collapsed",
                "glob": "collapsed",
                "grep": "collapsed",
                "task": "expanded",
                "execute": "expanded",
                "skill": "collapsed",
                "question": "expanded",
                "invalid": "collapsed",
                "other": "collapsed"
            }
        },
        "toolOutputExpansion": "collapsed",
        "diagnosticsExpansion": "hidden",
        "systemMessagesVisibility": "hidden",
        "toolGroupVisibility": "collapsed",
        "toolInputsVisibility": "hidden",
        "showUsageMetrics": false,
        "usageMetricsExpansion": "collapsed"
    });

    // Save Balanced over Custom, persisting transcriptCustomPreset.
    let saved_balanced = settings
        .patch(
            Kind::Config,
            "ui",
            &json!({
                "settings": {
                    "toolCallExpansionDefaults": { "preset": "balanced" },
                    "diagnosticsExpansion": "expanded",
                    "toolInputsVisibility": "collapsed",
                    "showThinkingBlocks": false,
                    "transcriptCustomPreset": custom_v1
                }
            }),
        )
        .ok()
        .unwrap();
    assert_eq!(saved_balanced["settings"]["transcriptCustomPreset"], custom_v1);

    // Reload from disk in a fresh Settings instance (simulated restart).
    let restarted = Settings::new(Location::resolve(config_path.to_str().unwrap()));
    let raw_ui = restarted.raw_config_owner("ui").unwrap();
    assert_eq!(raw_ui["settings"]["transcriptCustomPreset"], custom_v1);
    let display_ui = restarted.owner(Kind::Config, "ui");
    assert_eq!(display_ui["settings"]["transcriptCustomPreset"], custom_v1);

    // Switching to another named preset preserves transcriptCustomPreset verbatim.
    let after_minimal = restarted
        .patch(
            Kind::Config,
            "ui",
            &json!({"settings": {"toolCallExpansionDefaults": {"preset": "minimal"}, "diagnosticsExpansion": "collapsed"}}),
        )
        .ok()
        .unwrap();
    assert_eq!(after_minimal["settings"]["transcriptCustomPreset"], custom_v1);

    // Restoring Custom applies every saved field without preserve_legacy_transcript_defaults clobbering any row.
    let restored = restarted.patch(Kind::Config, "ui", &json!({"settings": custom_v1})).ok().unwrap();
    assert_eq!(restored["settings"]["toolCallExpansionDefaults"]["preset"], "custom");
    assert_eq!(restored["settings"]["toolCallExpansionDefaults"]["tools"]["bash"], "collapsed");
    assert_eq!(restored["settings"]["toolCallExpansionDefaults"]["tools"]["read"], "hidden");
    assert_eq!(restored["settings"]["diagnosticsExpansion"], "hidden");
    assert_eq!(restored["settings"]["toolInputsVisibility"], "hidden");
    assert_eq!(restored["settings"]["showThinkingBlocks"], true);
    assert_eq!(restored["settings"]["transcriptCustomPreset"], custom_v1);

    // A newer Custom state saved over by Everything replaces transcriptCustomPreset on disk.
    let mut custom_v2 = custom_v1.clone();
    custom_v2["toolInputsVisibility"] = json!("expanded");
    custom_v2["toolCallExpansionDefaults"]["tools"]["read"] = json!("expanded");
    restarted
        .patch(
            Kind::Config,
            "ui",
            &json!({"settings": {"toolCallExpansionDefaults": {"preset": "everything"}, "transcriptCustomPreset": custom_v2}}),
        )
        .ok()
        .unwrap();
    let restarted_again = Settings::new(Location::resolve(config_path.to_str().unwrap()));
    assert_eq!(restarted_again.raw_config_owner("ui").unwrap()["settings"]["transcriptCustomPreset"], custom_v2);
    let _ = std::fs::remove_dir_all(dir);
}
