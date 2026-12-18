use super::*;

#[test]
fn next_preset_name_matches_solid_numbering() {
    let existing = vec!["Mist 2".to_owned(), "mist 3".to_owned()];
    assert_eq!(next_preset_name("Mist", &existing), "Mist 4");
    assert_eq!(next_preset_name("Mist 2", &existing), "Mist 4");
    assert_eq!(next_preset_name("Slate 5", &[]), "Slate 6");
    assert_eq!(next_preset_name("   ", &[]), "Custom 2");
    let long = "a".repeat(MAX_PRESET_NAME_LEN);
    let copied = next_preset_name(&long, &[long.clone()]);
    assert!(copied.chars().count() <= MAX_PRESET_NAME_LEN);
    assert!(copied.ends_with(" 2"), "{copied}");
    assert_eq!(next_preset_name("Mist 4294967295", &[]), "Mist 4294967296");
    assert_eq!(
        next_preset_name("Mist 18446744073709551615", &[]),
        "Mist 18446744073709551615 2"
    );
}

#[test]
fn normalize_presets_keeps_overflow_visible_and_validates_fields() {
    let colors = ColorSchemeColors::default_custom().to_json();
    let mut map = serde_json::Map::new();
    for i in 0..55 {
        map.insert(
            format!("p{i}"),
            json!({ "name": format!("Preset {i}"), "appearance": "dark", "colors": colors }),
        );
    }
    map.insert(
        "bad".to_owned(),
        json!({ "name": "   ", "appearance": "dark", "colors": colors }),
    );
    let state = json!({ "colorSchemePresets": map });
    let parsed = normalize_presets(&state);
    assert_eq!(parsed.len(), 55);
    assert!(!parsed.iter().any(|p| p.id == "bad"));
    let create = PaletteMutation {
        op: PaletteOp::SavePreset {
            preset_id: "p-new".to_owned(),
            name: "Overflow".to_owned(),
            dark: true,
            colors: ColorSchemeColors::default_custom(),
            allow_new: true,
            edited_fields: None,
        },
        legacy_config: Value::Null,
    };
    assert!(create.reject_before_send(&state));
}

fn merge_patch(target: &Value, patch: &Value) -> Value {
    let Some(patch_obj) = patch.as_object() else {
        return patch.clone();
    };
    let mut out = target.as_object().cloned().unwrap_or_default();
    for (key, value) in patch_obj {
        if value.is_null() {
            out.remove(key);
        } else {
            let base = out.get(key).cloned().unwrap_or(Value::Null);
            out.insert(key.clone(), merge_patch(&base, value));
        }
    }
    Value::Object(out)
}

#[test]
fn save_preset_emits_per_key_color_delta_preserving_concurrent_edits() {
    let base = ColorSchemeColors::default_custom();
    let client_a_colors = base.with(ColorField::AccentPrimary, "#FF2266").unwrap();
    let client_b_colors = base.with(ColorField::BorderBase, "#33AA99").unwrap();
    let snapshot = json!({
        "appearancePreferences": {
            "mode": "dark",
            "dark": {
                "scheme": { "id": "custom", "appearance": "dark", "colors": base.to_json() },
                "presetId": "p1"
            }
        },
        "colorScheme": { "id": "custom", "appearance": "dark", "colors": base.to_json() },
        "activeColorSchemePresetId": "p1",
        "colorSchemePresets": {
            "p1": { "name": "Midnight", "appearance": "dark", "colors": base.to_json() }
        }
    });
    let op_a = PaletteMutation {
        op: PaletteOp::SavePreset {
            preset_id: "p1".to_owned(),
            name: "Midnight".to_owned(),
            dark: true,
            colors: client_a_colors,
            allow_new: false,
            edited_fields: Some(vec![ColorField::AccentPrimary]),
        },
        legacy_config: Value::Null,
    };
    let op_b = PaletteMutation {
        op: PaletteOp::SavePreset {
            preset_id: "p1".to_owned(),
            name: "Midnight".to_owned(),
            dark: true,
            colors: client_b_colors,
            allow_new: false,
            edited_fields: Some(vec![ColorField::BorderBase]),
        },
        legacy_config: Value::Null,
    };

    let mut patch_a = json!({});
    op_a.put(&mut patch_a, &snapshot);
    let mut patch_b = json!({});
    op_b.put(&mut patch_b, &snapshot);

    // Each client sends only its modified color key and omits name/unedited keys.
    assert!(patch_a["colorSchemePresets"]["p1"].get("name").is_none());
    assert_eq!(
        patch_a["colorSchemePresets"]["p1"]["colors"]
            .as_object()
            .map(|m| m.len()),
        Some(1)
    );
    assert_eq!(
        patch_a["colorSchemePresets"]["p1"]["colors"]["accentPrimary"],
        "#FF2266"
    );
    assert!(
        patch_a["appearancePreferences"]["dark"]["scheme"]["colors"]
            .get("borderBase")
            .is_none()
    );
    assert!(patch_a["colorScheme"]["colors"].get("borderBase").is_none());

    assert_eq!(
        patch_b["colorSchemePresets"]["p1"]["colors"]
            .as_object()
            .map(|m| m.len()),
        Some(1)
    );
    assert_eq!(
        patch_b["colorSchemePresets"]["p1"]["colors"]["borderBase"],
        "#33AA99"
    );

    // Simulate a third client renaming p1 before either color PATCH arrives; both apply orders
    // must keep the rename and both edited color keys without overwriting one another.
    let renamed_server = merge_patch(
        &snapshot,
        &json!({ "colorSchemePresets": { "p1": { "name": "Midnight Renamed" } } }),
    );
    for (first, second) in [(&patch_a, &patch_b), (&patch_b, &patch_a)] {
        let after_first = merge_patch(&renamed_server, first);
        let after_both = merge_patch(&after_first, second);
        assert_eq!(
            after_both["colorSchemePresets"]["p1"]["name"],
            "Midnight Renamed"
        );
        for path in [
            &after_both["colorSchemePresets"]["p1"]["colors"],
            &after_both["appearancePreferences"]["dark"]["scheme"]["colors"],
            &after_both["colorScheme"]["colors"],
        ] {
            assert_eq!(path["accentPrimary"], "#FF2266");
            assert_eq!(path["borderBase"], "#33AA99");
        }
        assert!(op_a.confirmed(&after_both));
        assert!(op_b.confirmed(&after_both));
    }

    // Editing a non-active preset still emits a per-key delta on colorSchemePresets while
    // writing a complete scheme to the newly activated slot.
    let inactive_snapshot = json!({
        "appearancePreferences": {
            "mode": "dark",
            "dark": {
                "scheme": { "id": "mist", "appearance": "dark" },
                "presetId": Value::Null
            }
        },
        "colorSchemePresets": {
            "p1": { "name": "Midnight", "appearance": "dark", "colors": base.to_json() }
        }
    });
    let mut inactive_patch = json!({});
    op_a.put(&mut inactive_patch, &inactive_snapshot);
    assert_eq!(
        inactive_patch["colorSchemePresets"]["p1"]["colors"]
            .as_object()
            .map(|m| m.len()),
        Some(1)
    );
    assert_eq!(
        inactive_patch["appearancePreferences"]["dark"]["scheme"]["colors"]
            .as_object()
            .map(|m| m.len()),
        Some(ColorField::ALL.len())
    );
}

#[test]
fn legacy_modified_builtin_shows_override_and_reset_clears_it() {
    let mist = built_in()
        .iter()
        .find(|p| p.id == "mist" && p.dark)
        .expect("mist palette");
    let default_colors = mist.colors();
    let modified = default_colors
        .with(ColorField::AccentPrimary, "#FF2266")
        .unwrap();

    let cases = [
        (
            "slot-inline",
            json!({
                "appearancePreferences": {
                    "mode": "dark",
                    "dark": {
                        "scheme": {
                            "id": "mist",
                            "appearance": "dark",
                            "colors": modified.to_json()
                        }
                    }
                }
            }),
            Value::Null,
        ),
        (
            "legacy-config",
            json!({}),
            json!({
                "colorScheme": {
                    "id": "mist",
                    "appearance": "dark",
                    "colors": modified.to_json()
                }
            }),
        ),
    ];

    for (label, state, legacy_config) in cases {
        let legacy = legacy_scheme(&state, &legacy_config);
        let active = resolve_slot(&state, &legacy_config, legacy.as_ref(), true);
        let opts = options(&state, &legacy_config, &active, true);
        let mist_opt = opts
            .iter()
            .find(|o| o.builtin_id == Some("mist"))
            .expect("mist option");
        assert_eq!(mist_opt.colors, modified, "{label}");
        assert!(
            !normalize_overrides(&state).contains_key("mist"),
            "{label}: test requires no colorSchemeOverrides entry"
        );
        assert!(
            option_has_override(mist_opt, false),
            "{label}: Reset must appear for legacy modified built-in before migration"
        );

        let reset = PaletteMutation {
            op: PaletteOp::ResetOverride {
                id: "mist",
                dark: true,
                default_colors: default_colors.clone(),
            },
            legacy_config: legacy_config_fields(&legacy_config),
        };
        let mut patch = json!({});
        reset.put(&mut patch, &state);
        let merged = merge_patch(&state, &patch);
        assert!(reset.confirmed(&merged), "{label}: reset must confirm");
        assert!(
            merged["colorSchemeOverrides"]["mist"].is_null(),
            "{label}: reset must not migrate legacy colors into colorSchemeOverrides"
        );
        assert!(
            merged["appearancePreferences"]["dark"]["scheme"]["colors"].is_null(),
            "{label}: reset must clear legacy slot colors"
        );

        let after_legacy = legacy_scheme(&merged, &legacy_config);
        let after_active = resolve_slot(&merged, &legacy_config, after_legacy.as_ref(), true);
        assert_eq!(after_active.colors, None, "{label}");
        let after_opts = options(&merged, &legacy_config, &after_active, true);
        let after_mist = after_opts
            .iter()
            .find(|o| o.builtin_id == Some("mist"))
            .expect("mist option after reset");
        assert_eq!(after_mist.colors, default_colors, "{label}");
        assert!(
            !option_has_override(after_mist, false),
            "{label}: Reset must hide once legacy override is cleared"
        );
        // An explicit colorSchemeOverrides entry still shows Reset even if colors match defaults.
        assert!(option_has_override(after_mist, true), "{label}");
    }
}
