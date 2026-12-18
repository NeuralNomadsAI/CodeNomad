use super::{
    LegacyScheme, MAX_PRESETS, PaletteMutation, PaletteOp, custom_scheme, legacy_scheme,
    migrate_active_builtin_override, mode_str, needs_slot_migration, normalize_presets,
    resolve_slot,
};
use rune_theme_codenomad::palettes::{ColorField, ColorSchemeColors, built_in};
use serde_json::{Value, json};

fn is_valid_mode(value: &Value) -> bool {
    matches!(value.as_str(), Some("light" | "dark" | "system"))
}

pub(in crate::settings) fn merge_edited_colors(
    live: &ColorSchemeColors,
    draft: &ColorSchemeColors,
    fields: &[ColorField],
) -> ColorSchemeColors {
    let mut merged = live.clone();
    for &field in fields {
        if let Some(updated) = merged.with(field, draft.get(field)) {
            merged = updated;
        }
    }
    merged
}

impl PaletteMutation {
    pub(in crate::settings) fn target_dark(&self) -> Option<bool> {
        self.op.target_dark()
    }

    pub(in crate::settings) fn needs_fresh_snapshot(&self, snapshot: &Value) -> bool {
        match &self.op {
            PaletteOp::SelectPreset { .. }
            | PaletteOp::SelectCustom { .. }
            | PaletteOp::SaveOverride {
                edited_fields: Some(_),
                ..
            }
            | PaletteOp::SavePreset { .. } => true,
            PaletteOp::SelectBuiltIn { dark, .. } => {
                needs_slot_migration(snapshot, &self.legacy_config, *dark, None)
            }
            PaletteOp::SaveOverride { id, dark, .. }
            | PaletteOp::ResetOverride { id, dark, .. } => {
                let sibling_dark = !*dark;
                let sibling_mode = mode_str(sibling_dark);
                !is_valid_mode(&snapshot["appearancePreferences"]["mode"])
                    || (snapshot["appearancePreferences"][sibling_mode].is_null()
                        && legacy_scheme(snapshot, &self.legacy_config)
                            .is_some_and(|l| l.dark == sibling_dark))
                    || needs_slot_migration(snapshot, &self.legacy_config, *dark, Some(*id))
            }
            PaletteOp::SaveCustom { dark, .. } => {
                let sibling_dark = !*dark;
                let sibling_mode = mode_str(sibling_dark);
                !is_valid_mode(&snapshot["appearancePreferences"]["mode"])
                    || (snapshot["appearancePreferences"][sibling_mode].is_null()
                        && legacy_scheme(snapshot, &self.legacy_config)
                            .is_some_and(|l| l.dark == sibling_dark))
                    || needs_slot_migration(snapshot, &self.legacy_config, *dark, Some("custom"))
            }
            PaletteOp::DeletePreset { .. } | PaletteOp::SetMode { .. } => false,
        }
    }

    pub(in crate::settings) fn reject_before_send(&self, snapshot: &Value) -> bool {
        match &self.op {
            PaletteOp::SelectPreset {
                preset_id, dark, ..
            } => !normalize_presets(snapshot)
                .iter()
                .any(|p| p.id == *preset_id && p.dark == *dark),
            PaletteOp::SavePreset {
                preset_id,
                allow_new,
                ..
            } => {
                let presets = normalize_presets(snapshot);
                let existing = presets.iter().any(|p| p.id == *preset_id);
                if *allow_new {
                    !existing && presets.len() >= MAX_PRESETS
                } else {
                    // Never resurrect a preset that was deleted elsewhere while editing.
                    !existing
                }
            }
            _ => false,
        }
    }

    pub(in crate::settings) fn put(&self, patch: &mut Value, snapshot: &Value) {
        if let PaletteOp::SetMode { mode } = &self.op {
            patch["appearancePreferences"]["mode"] = json!(mode);
            return;
        }
        if let PaletteOp::DeletePreset { preset_id } = &self.op {
            patch["colorSchemePresets"][preset_id] = Value::Null;
            return;
        }
        if let PaletteOp::SelectBuiltIn { id, dark } = &self.op {
            let legacy = legacy_scheme(snapshot, &self.legacy_config);
            migrate_active_builtin_override(
                patch,
                snapshot,
                &self.legacy_config,
                legacy.as_ref(),
                *dark,
                None,
            );
            let mode = mode_str(*dark);
            patch["appearancePreferences"][mode] = json!({
                "scheme": { "id": id, "appearance": mode, "colors": Value::Null },
                "presetId": Value::Null,
            });
            return;
        }
        if let PaletteOp::SelectCustom { dark } = &self.op {
            let legacy = legacy_scheme(snapshot, &self.legacy_config);
            migrate_active_builtin_override(
                patch,
                snapshot,
                &self.legacy_config,
                legacy.as_ref(),
                *dark,
                None,
            );
            let mode = mode_str(*dark);
            let (_, live_colors) = custom_scheme(snapshot, &self.legacy_config);
            patch["appearancePreferences"][mode] = json!({
                "scheme": { "id": "custom", "appearance": mode, "colors": live_colors.to_json() },
                "presetId": Value::Null,
            });
            return;
        }
        let legacy = legacy_scheme(snapshot, &self.legacy_config);
        if !is_valid_mode(&snapshot["appearancePreferences"]["mode"])
            && !is_valid_mode(&patch["appearancePreferences"]["mode"])
        {
            let mode = legacy
                .as_ref()
                .map_or("system", |scheme| mode_str(scheme.dark));
            patch["appearancePreferences"]["mode"] = json!(mode);
        }
        if let Some(target_dark) = self.op.target_dark() {
            let sibling_dark = !target_dark;
            let sibling_mode = mode_str(sibling_dark);
            if snapshot["appearancePreferences"][sibling_mode].is_null()
                && patch["appearancePreferences"][sibling_mode].is_null()
                && legacy.as_ref().is_some_and(|l| l.dark == sibling_dark)
            {
                let resolved =
                    resolve_slot(snapshot, &self.legacy_config, legacy.as_ref(), sibling_dark);
                patch["appearancePreferences"][sibling_mode] = resolved.to_slot_json();
            }
            let skip_builtin = match &self.op {
                PaletteOp::SaveOverride { id, .. } | PaletteOp::ResetOverride { id, .. } => {
                    Some(*id)
                }
                PaletteOp::SaveCustom { .. } => Some("custom"),
                _ => None,
            };
            migrate_active_builtin_override(
                patch,
                snapshot,
                &self.legacy_config,
                legacy.as_ref(),
                target_dark,
                skip_builtin,
            );
        }
        // Materialize a legacy inline custom scheme into customColorScheme before overwriting
        // top-level colorScheme so selecting a preset or built-in does not lose those colors.
        if !matches!(
            self.op,
            PaletteOp::SelectCustom { .. }
                | PaletteOp::SaveCustom { .. }
                | PaletteOp::DeletePreset { .. }
        ) && snapshot["customColorScheme"].is_null()
            && self.legacy_config["customColorScheme"].is_null()
            && patch["customColorScheme"].is_null()
            && snapshot["activeColorSchemePresetId"].is_null()
            && let Some(LegacyScheme {
                id: "custom",
                dark,
                colors: Some(legacy_colors),
            }) = legacy.as_ref()
        {
            patch["customColorScheme"] = json!({
                "id": "custom",
                "appearance": mode_str(*dark),
                "colors": legacy_colors.to_json(),
            });
        }
        match &self.op {
            PaletteOp::SaveCustom { dark, colors } => {
                let mode = mode_str(*dark);
                let scheme = json!({
                    "id": "custom",
                    "appearance": mode,
                    "colors": colors.to_json(),
                });
                patch["colorScheme"] = scheme.clone();
                patch["customColorScheme"] = scheme.clone();
                patch["activeColorSchemePresetId"] = Value::Null;
                patch["appearancePreferences"][mode] = json!({
                    "scheme": scheme,
                    "presetId": Value::Null,
                });
            }
            PaletteOp::SelectPreset {
                preset_id,
                dark,
                colors,
            } => {
                let mode = mode_str(*dark);
                let live_colors = normalize_presets(snapshot)
                    .into_iter()
                    .find(|p| p.id == *preset_id && p.dark == *dark)
                    .map(|p| p.colors)
                    .unwrap_or_else(|| colors.clone());
                let scheme = json!({
                    "id": "custom",
                    "appearance": mode,
                    "colors": live_colors.to_json(),
                });
                patch["colorScheme"] = scheme.clone();
                patch["activeColorSchemePresetId"] = json!(preset_id);
                patch["appearancePreferences"][mode] = json!({
                    "scheme": scheme,
                    "presetId": preset_id,
                });
            }
            PaletteOp::SaveOverride {
                id,
                dark,
                colors,
                edited_fields,
            } => {
                let mode = mode_str(*dark);
                let colors_json = if let Some(fields) = edited_fields {
                    let live = ColorSchemeColors::from_json(&snapshot["colorSchemeOverrides"][*id])
                        .or_else(|| {
                            let active =
                                resolve_slot(snapshot, &self.legacy_config, legacy.as_ref(), *dark);
                            active.colors.filter(|_| active.builtin_id == Some(*id))
                        })
                        .or_else(|| built_in().iter().find(|p| p.id == *id).map(|p| p.colors()));
                    merge_edited_colors(live.as_ref().unwrap_or(colors), colors, fields).to_json()
                } else {
                    colors.to_json()
                };
                let scheme = json!({
                    "id": id,
                    "appearance": mode,
                    "colors": colors_json,
                });
                patch["colorScheme"] = scheme.clone();
                patch["colorSchemeOverrides"][*id] = colors_json;
                patch["activeColorSchemePresetId"] = Value::Null;
                patch["appearancePreferences"][mode] = json!({
                    "scheme": scheme,
                    "presetId": Value::Null,
                });
            }
            PaletteOp::ResetOverride {
                id,
                dark,
                default_colors,
            } => {
                let mode = mode_str(*dark);
                patch["colorScheme"] = json!({
                    "id": id,
                    "appearance": mode,
                    "colors": default_colors.to_json(),
                });
                patch["colorSchemeOverrides"][*id] = Value::Null;
                patch["activeColorSchemePresetId"] = Value::Null;
                patch["appearancePreferences"][mode] = json!({
                    "scheme": {
                        "id": id,
                        "appearance": mode,
                        "colors": Value::Null,
                    },
                    "presetId": Value::Null,
                });
            }
            PaletteOp::SavePreset {
                preset_id,
                name,
                dark,
                colors,
                allow_new,
                edited_fields,
            } => {
                let mode = mode_str(*dark);
                let live_preset = (!*allow_new)
                    .then(|| {
                        normalize_presets(snapshot)
                            .into_iter()
                            .find(|p| p.id == *preset_id)
                    })
                    .flatten();
                let delta_fields = match (live_preset.as_ref(), edited_fields.as_deref()) {
                    (Some(live), Some(fields)) if live.dark == *dark && !fields.is_empty() => {
                        Some((live, fields))
                    }
                    _ => None,
                };
                if let Some((live, fields)) = delta_fields {
                    let mut delta = serde_json::Map::new();
                    for &field in fields {
                        delta.insert(field.key().to_owned(), json!(colors.get(field)));
                    }
                    let delta_colors = Value::Object(delta);
                    let full_colors = merge_edited_colors(&live.colors, colors, fields).to_json();
                    let top_matches_live = snapshot["activeColorSchemePresetId"].as_str()
                        == Some(preset_id.as_str())
                        && snapshot["colorScheme"]["id"].as_str() == Some("custom")
                        && snapshot["colorScheme"]["appearance"].as_str() == Some(mode)
                        && ColorSchemeColors::from_json(&snapshot["colorScheme"]["colors"])
                            .as_ref()
                            == Some(&live.colors);
                    let slot = &snapshot["appearancePreferences"][mode];
                    let slot_matches_live = slot["presetId"].as_str() == Some(preset_id.as_str())
                        && slot["scheme"]["id"].as_str() == Some("custom")
                        && slot["scheme"]["appearance"].as_str() == Some(mode)
                        && ColorSchemeColors::from_json(&slot["scheme"]["colors"]).as_ref()
                            == Some(&live.colors);
                    patch["colorScheme"] = json!({
                        "id": "custom",
                        "appearance": mode,
                        "colors": if top_matches_live { &delta_colors } else { &full_colors },
                    });
                    patch["colorSchemePresets"][preset_id] = json!({
                        "colors": delta_colors,
                    });
                    patch["activeColorSchemePresetId"] = json!(preset_id);
                    patch["appearancePreferences"][mode] = json!({
                        "scheme": {
                            "id": "custom",
                            "appearance": mode,
                            "colors": if slot_matches_live { &delta_colors } else { &full_colors },
                        },
                        "presetId": preset_id,
                    });
                } else {
                    let merged_colors = match (live_preset.as_ref(), edited_fields.as_deref()) {
                        (Some(live), Some(fields)) if !fields.is_empty() => {
                            merge_edited_colors(&live.colors, colors, fields)
                        }
                        _ => colors.clone(),
                    };
                    let colors_json = merged_colors.to_json();
                    let scheme = json!({
                        "id": "custom",
                        "appearance": mode,
                        "colors": colors_json,
                    });
                    patch["colorScheme"] = scheme.clone();
                    patch["colorSchemePresets"][preset_id] = json!({
                        "appearance": mode,
                        "colors": colors_json,
                    });
                    if *allow_new {
                        patch["colorSchemePresets"][preset_id]["name"] = json!(name);
                    }
                    patch["activeColorSchemePresetId"] = json!(preset_id);
                    patch["appearancePreferences"][mode] = json!({
                        "scheme": scheme,
                        "presetId": preset_id,
                    });
                }
            }
            PaletteOp::SelectBuiltIn { .. }
            | PaletteOp::SelectCustom { .. }
            | PaletteOp::DeletePreset { .. }
            | PaletteOp::SetMode { .. } => {}
        }
    }
}
