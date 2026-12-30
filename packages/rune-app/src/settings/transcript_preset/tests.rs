use super::*;

#[test]
fn audit_prefs_tool_override_survives_named_preset_round_trip() {
    let mut saved = patch("balanced");
    saved["toolCallExpansionDefaults"]["tools"]["read"] = json!("hidden");
    let minimal = patch_for("minimal", &saved);
    let restored = patch_for("custom", &minimal);
    assert_eq!(Row::Tool("read").mode(&restored), "hidden");
}

#[test]
fn presets_resolve_like_solid_including_the_effective_custom_label() {
    assert_eq!(selected(&json!({})), "balanced");
    for preset in PRESETS {
        let mut data = patch(preset);
        assert!(confirmed(&patch(preset), &data));
        assert_eq!(selected(&data), preset);
        for row in Row::all() {
            assert_eq!(row.preset_mode(preset), row.mode(&data));
        }
        data["showUsageMetrics"] = json!(preset != "everything");
        assert_eq!(selected(&data), "custom");
        assert!(!confirmed(&patch(preset), &data));
    }
    let balanced = patch("balanced");
    assert_eq!(Row::tool("shell").mode(&balanced), "expanded");
    assert_eq!(Row::tool("subagent").mode(&balanced), "expanded");
    assert_eq!(Row::tool("read").mode(&balanced), "collapsed");
    assert_eq!(Row::tool("apply_patch").mode(&balanced), "collapsed");
    assert_eq!(Row::tool("todowrite").mode(&balanced), "collapsed");
    assert_eq!(
        selected(&json!({
            "toolCallExpansionDefaults":{"preset":"balanced","thinking":"expanded"}
        })),
        "balanced",
        "hidden thinking ignores the remembered expansion"
    );
}

#[test]
fn manual_tool_changes_emit_minimal_merge_patches() {
    let saved =
        json!({"toolCallExpansionDefaults":{"preset":"everything", "tools":{"read":"hidden"}}});
    let mut changes = json!({});
    Row::Tool("task").put(&mut changes, &saved, "collapsed", true);
    Row::Tool("execute").put(&mut changes, &saved, "hidden", true);
    assert_eq!(
        changes,
        json!({
            "toolCallExpansionDefaults": {
                "preset": "custom",
                "tools": { "task": "collapsed", "execute": "hidden" }
            }
        })
    );
    assert!(changes.get("showThinkingBlocks").is_none());
    assert!(changes.get("thinkingBlocksExpansion").is_none());
    assert!(changes.get("toolOutputExpansion").is_none());
    assert!(changes.get("toolGroupVisibility").is_none());
    assert!(changes.get("usageMetricsExpansion").is_none());

    let populated = patch("nothing");
    let mut read_only = json!({});
    Row::Tool("read").put(&mut read_only, &populated, "expanded", true);
    assert_eq!(
        read_only,
        json!({"toolCallExpansionDefaults":{"preset":"custom","tools":{"read":"expanded"}}})
    );

    // Editing "other" to a visible mode updates toolOutputExpansion as in Solid.
    let mut other_edit = json!({});
    Row::Tool("other").put(&mut other_edit, &populated, "expanded", true);
    assert_eq!(
        other_edit,
        json!({
            "toolCallExpansionDefaults":{"preset":"custom","tools":{"other":"expanded"}},
            "toolOutputExpansion":"expanded"
        })
    );

    // Against an older apiContract:1 server without settings-atomic-patches (atomic == false),
    // switching from implicit balanced to custom materializes all omitted tool defaults so
    // collapsed/hidden tools never flip to expanded.
    let implicit_balanced = json!({"toolCallExpansionDefaults":{"preset":"balanced"}});
    let mut legacy_read = json!({});
    Row::Tool("read").put(&mut legacy_read, &implicit_balanced, "expanded", false);
    assert_eq!(
        legacy_read["toolCallExpansionDefaults"]["preset"],
        json!("custom")
    );
    assert_eq!(
        legacy_read["toolCallExpansionDefaults"]["tools"]["read"],
        json!("expanded")
    );
    assert_eq!(
        legacy_read["toolCallExpansionDefaults"]["tools"]["skill"],
        json!("collapsed")
    );
    assert_eq!(
        legacy_read["toolCallExpansionDefaults"]["tools"]["bash"],
        json!("expanded")
    );
    assert_eq!(legacy_read["usageMetricsExpansion"], json!("collapsed"));
}

#[test]
fn retired_detailed_thinking_order_usage_hide_and_strict_confirmation_match_solid() {
    let retired = json!({
        "showUsageMetrics": true,
        "toolCallExpansionDefaults": {
            "preset": "detailed",
            "tools": { "bash": "hidden" }
        }
    });
    assert_eq!(selected(&retired), "custom");
    assert_eq!(Row::Usage.mode(&retired), "expanded");
    assert_eq!(Row::Groups.mode(&retired), "collapsed");
    assert_eq!(Row::Tool("bash").mode(&retired), "hidden");
    assert_eq!(Row::Tool("read").mode(&retired), "collapsed");
    assert_eq!(Row::Tool("skill").mode(&retired), "collapsed");
    assert_eq!(Row::Tool("invalid").mode(&retired), "collapsed");
    assert_eq!(Row::Tool("write").mode(&retired), "expanded");
    assert_eq!(Row::Tool("other").mode(&retired), "expanded");

    // Mutating a detailed profile on a non-atomic server materializes inherited defaults so
    // read/skill/invalid stay collapsed and other unconfigured tools stay expanded.
    let pure_detailed = json!({
        "toolCallExpansionDefaults": { "preset": "detailed" }
    });
    assert!(Row::Tool("write").needs_fresh_snapshot("hidden"));
    assert!(Row::Tool("read").needs_fresh_snapshot("expanded"));
    assert!(Row::Usage.needs_fresh_snapshot("hidden"));
    assert!(!Row::Usage.needs_fresh_snapshot("expanded"));
    let mut legacy_write = json!({});
    Row::Tool("write").put(&mut legacy_write, &pure_detailed, "hidden", false);
    assert_eq!(
        legacy_write["toolCallExpansionDefaults"]["preset"],
        "custom"
    );
    assert_eq!(
        legacy_write["toolCallExpansionDefaults"]["tools"]["write"],
        "hidden"
    );
    assert_eq!(
        legacy_write["toolCallExpansionDefaults"]["tools"]["read"],
        "collapsed"
    );
    assert_eq!(
        legacy_write["toolCallExpansionDefaults"]["tools"]["skill"],
        "collapsed"
    );
    assert_eq!(
        legacy_write["toolCallExpansionDefaults"]["tools"]["invalid"],
        "collapsed"
    );
    assert_eq!(
        legacy_write["toolCallExpansionDefaults"]["tools"]["bash"],
        "expanded"
    );
    let mut legacy_read = json!({});
    Row::Tool("read").put(&mut legacy_read, &pure_detailed, "expanded", false);
    assert_eq!(
        legacy_read["toolCallExpansionDefaults"]["tools"]["read"],
        "expanded"
    );
    assert_eq!(
        legacy_read["toolCallExpansionDefaults"]["tools"]["skill"],
        "collapsed"
    );
    assert_eq!(
        legacy_read["toolCallExpansionDefaults"]["tools"]["invalid"],
        "collapsed"
    );

    // Thinking fallback follows Solid (defaults.thinking -> thinkingBlocksExpansion -> collapsed).
    let everything_collapsed_thinking = json!({
        "showThinkingBlocks": true,
        "thinkingBlocksExpansion": "collapsed",
        "toolCallExpansionDefaults": { "preset": "everything" }
    });
    assert_eq!(
        Row::Thinking.mode(&everything_collapsed_thinking),
        "collapsed"
    );
    let balanced_expanded_thinking = json!({
        "showThinkingBlocks": true,
        "thinkingBlocksExpansion": "expanded",
        "toolCallExpansionDefaults": { "preset": "balanced" }
    });
    assert_eq!(Row::Thinking.mode(&balanced_expanded_thinking), "expanded");

    // Hiding Tokens sends only showUsageMetrics:false on atomic servers so concurrent
    // usageMetricsExpansion survives; legacy servers freeze the pre-hide expansion.
    let mut hidden_usage = json!({});
    Row::Usage.put(&mut hidden_usage, &retired, "hidden", true);
    assert_eq!(hidden_usage, json!({"showUsageMetrics": false}));
    let mut legacy_hidden_usage = json!({});
    Row::Usage.put(&mut legacy_hidden_usage, &retired, "hidden", false);
    assert_eq!(
        legacy_hidden_usage,
        json!({"showUsageMetrics": false, "usageMetricsExpansion": "expanded"})
    );

    let everything = patch("everything");
    let mut hidden_thinking = json!({});
    Row::Thinking.put(&mut hidden_thinking, &everything, "hidden", true);
    assert_eq!(
        hidden_thinking,
        json!({
            "showThinkingBlocks": false,
            "toolCallExpansionDefaults": { "preset": "custom" }
        })
    );

    let mut collapsed_thinking = json!({});
    Row::Thinking.put(&mut collapsed_thinking, &everything, "collapsed", true);
    assert_eq!(
        collapsed_thinking,
        json!({
            "showThinkingBlocks": true,
            "thinkingBlocksExpansion": "collapsed",
            "toolCallExpansionDefaults": { "preset": "custom", "thinking": "collapsed" }
        })
    );

    // Strict confirmation rejects malformed settings, dropped writes, and partial 200 responses.
    assert!(!Row::Diagnostics.confirmed("expanded", &json!(false)));
    assert!(!Row::Diagnostics.confirmed("expanded", &json!({})));
    assert!(Row::Diagnostics.confirmed("expanded", &json!({"diagnosticsExpansion": "expanded"})));
    assert!(!Row::Usage.confirmed("hidden", &json!({})));
    assert!(Row::Usage.confirmed("hidden", &json!({"showUsageMetrics": false})));
    assert!(!Row::Tool("read").confirmed("collapsed", &json!({})));
    assert!(!Row::Tool("read").confirmed(
        "collapsed",
        &json!({"toolCallExpansionDefaults": {"preset": "everything", "tools": {"read": "collapsed"}}})
    ));
    assert!(Row::Tool("read").confirmed(
        "collapsed",
        &json!({"toolCallExpansionDefaults": {"preset": "custom", "tools": {"read": "collapsed"}}})
    ));
    assert!(!Row::Tool("other").confirmed(
        "expanded",
        &json!({"toolCallExpansionDefaults": {"preset": "custom", "tools": {"other": "expanded"}}})
    ));
    assert!(Row::Tool("other").confirmed(
        "expanded",
        &json!({"toolOutputExpansion": "expanded", "toolCallExpansionDefaults": {"preset": "custom", "tools": {"other": "expanded"}}})
    ));
    assert!(!Row::Thinking.confirmed(
        "expanded",
        &json!({"showThinkingBlocks": true, "toolCallExpansionDefaults": {"preset": "custom", "thinking": "expanded"}})
    ));
    assert!(Row::Thinking.confirmed(
        "expanded",
        &json!({"showThinkingBlocks": true, "thinkingBlocksExpansion": "expanded", "toolCallExpansionDefaults": {"preset": "custom", "thinking": "expanded"}})
    ));
}

#[test]
fn custom_preset_saves_explicit_rows_restores_and_normalizes() {
    fn apply(base: &Value, patch: Value) -> Value {
        let mut next = base.clone();
        if let Value::Object(fields) = patch {
            for (key, value) in fields {
                if let (Some(dst), Some(src)) = (next.get_mut(&key), value.as_object())
                    && let Some(dst_obj) = dst.as_object_mut()
                {
                    for (sub_k, sub_v) in src {
                        dst_obj.insert(sub_k.clone(), sub_v.clone());
                    }
                } else {
                    next[key] = value;
                }
            }
        }
        next
    }

    let balanced = patch("balanced");
    assert_eq!(patch_for("custom", &balanced), json!({}));

    // Both tool + detail changes and detail-only changes save explicit Custom rows and round-trip.
    for changes in [
        vec![(Row::Tool("read"), "hidden"), (Row::Diagnostics, "hidden")],
        vec![(Row::Diagnostics, "hidden")],
    ] {
        let mut custom = balanced.clone();
        for (row, mode) in changes {
            let mut row_patch = json!({});
            row.put(&mut row_patch, &custom, mode, false);
            custom = apply(&custom, row_patch);
        }
        assert_eq!(selected(&custom), "custom");

        let to_everything = patch_for("everything", &custom);
        assert_eq!(
            to_everything["transcriptCustomPreset"]["toolCallExpansionDefaults"]["preset"],
            "custom"
        );
        let replaced = apply(&custom, to_everything);
        assert_eq!(selected(&replaced), "everything");
        assert!(replaced["transcriptCustomPreset"].is_object());

        // Switching to another named preset leaves the saved Custom rows untouched.
        let to_minimal = patch_for("minimal", &replaced);
        assert!(to_minimal.get("transcriptCustomPreset").is_none());

        // Restoring Custom applies every saved tool and detail row verbatim.
        let restore_patch = patch_for("custom", &replaced);
        let restored = apply(&replaced, restore_patch.clone());
        assert_eq!(selected(&restored), "custom");
        assert!(confirmed(&restore_patch, &restored));
        for row in Row::all() {
            assert_eq!(
                row.mode(&restored),
                row.mode(&custom),
                "restored row mismatch for {row:?}"
            );
        }
        assert_eq!(patch_for("custom", &restored), json!({}));

        // A newer Custom state replaces the previously saved one on the next preset switch.
        let mut newer_patch = json!({});
        Row::Inputs.put(&mut newer_patch, &restored, "expanded", false);
        let newer = apply(&restored, newer_patch);
        let to_nothing = patch_for("nothing", &newer);
        assert_eq!(
            to_nothing["transcriptCustomPreset"]["toolInputsVisibility"],
            "expanded"
        );
        let after_nothing = apply(&newer, to_nothing);
        let restored_newer = apply(&after_nothing, patch_for("custom", &after_nothing));
        assert_eq!(Row::Inputs.mode(&restored_newer), "expanded");
        for row in Row::all() {
            assert_eq!(row.mode(&restored_newer), row.mode(&newer));
        }
    }

    // Partial, retired-detailed, or noisy transcriptCustomPreset normalizes cleanly on restore.
    let noisy_saved = json!({
        "showThinkingBlocks": true,
        "thinkingBlocksExpansion": "expanded",
        "toolCallExpansionDefaults": { "preset": "everything", "thinking": "expanded", "tools": tools(|_| "expanded") },
        "toolOutputExpansion": "expanded",
        "diagnosticsExpansion": "expanded",
        "systemMessagesVisibility": "expanded",
        "toolGroupVisibility": "expanded",
        "toolInputsVisibility": "expanded",
        "showUsageMetrics": true,
        "usageMetricsExpansion": "expanded",
        "transcriptCustomPreset": {
            "locale": "fr",
            "diagnosticsExpansion": "bogus",
            "toolCallExpansionDefaults": {
                "preset": "detailed",
                "tools": { "bash": "hidden" }
            }
        }
    });
    let normalized = patch_for("custom", &noisy_saved);
    assert!(normalized.get("locale").is_none());
    assert_eq!(normalized["diagnosticsExpansion"], "expanded");
    assert_eq!(normalized["systemMessagesVisibility"], "hidden");
    assert_eq!(normalized["toolGroupVisibility"], "collapsed");
    assert_eq!(normalized["toolInputsVisibility"], "collapsed");
    assert_eq!(normalized["showThinkingBlocks"], false);
    assert_eq!(normalized["showUsageMetrics"], false);
    assert_eq!(normalized["usageMetricsExpansion"], "expanded");
    assert_eq!(normalized["toolCallExpansionDefaults"]["preset"], "custom");
    assert_eq!(
        normalized["toolCallExpansionDefaults"]["tools"]["bash"],
        "hidden"
    );
    assert_eq!(
        normalized["toolCallExpansionDefaults"]["tools"]["read"],
        "collapsed"
    );
    assert_eq!(
        normalized["toolCallExpansionDefaults"]["tools"]["write"],
        "expanded"
    );
}

#[test]
fn timeline_visibility_keeps_named_presets_synchronized_and_round_trips_custom() {
    for preset in PRESETS {
        let mut settings = patch(preset);
        assert_eq!(selected(&settings), preset);
        assert!(timeline_all_visible(&settings["timelineVisibility"]));
        settings["timelineVisibility"]["read"] = json!(false);
        assert_eq!(selected(&settings), "custom");
        settings["timelineVisibility"]["read"] = json!(true);
        assert_eq!(selected(&settings), preset);
    }

    let mut custom = patch("balanced");
    custom["timelineVisibility"]["bash"] = json!(false);
    custom["timelineVisibility"]["thinking"] = json!(false);
    assert_eq!(selected(&custom), "custom");

    let to_minimal = patch_for("minimal", &custom);
    assert!(timeline_all_visible(&to_minimal["timelineVisibility"]));
    assert_eq!(
        to_minimal["transcriptCustomPreset"]["timelineVisibility"]["bash"],
        false
    );
    assert_eq!(
        to_minimal["transcriptCustomPreset"]["timelineVisibility"]["thinking"],
        false
    );
    let mut after_minimal = custom.clone();
    if let Value::Object(fields) = to_minimal {
        for (key, value) in fields {
            after_minimal[key] = value;
        }
    }
    assert_eq!(selected(&after_minimal), "minimal");

    let restore = patch_for("custom", &after_minimal);
    assert_eq!(restore["timelineVisibility"]["bash"], false);
    assert_eq!(restore["timelineVisibility"]["thinking"], false);
    assert_eq!(restore["timelineVisibility"]["read"], true);
}
