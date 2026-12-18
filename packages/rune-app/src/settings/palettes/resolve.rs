use super::{
    LegacyScheme, MAX_PRESET_ID_LEN, MAX_PRESET_NAME_LEN, PaletteOption, SlotSelection, UserPreset,
    default_built_in, legacy_scheme, mode_str,
};
use crate::strings::t;
use rune_theme_codenomad::palettes::{ColorField, ColorSchemeColors, Palette, built_in};
use serde_json::Value;
use std::collections::BTreeMap;

pub(in crate::settings) fn normalize_presets(state: &Value) -> Vec<UserPreset> {
    let Some(map) = state["colorSchemePresets"].as_object() else {
        return Vec::new();
    };
    let mut presets = Vec::new();
    for (id, candidate) in map {
        if id.is_empty() || id.len() > MAX_PRESET_ID_LEN {
            continue;
        }
        let Some(obj) = candidate.as_object() else {
            continue;
        };
        let Some(raw_name) = obj.get("name").and_then(Value::as_str) else {
            continue;
        };
        let name: String = raw_name.trim().chars().take(MAX_PRESET_NAME_LEN).collect();
        if name.is_empty() {
            continue;
        }
        let dark = match obj.get("appearance").and_then(Value::as_str) {
            Some("dark") => true,
            Some("light") => false,
            _ => continue,
        };
        let Some(colors) = obj.get("colors").and_then(ColorSchemeColors::from_json) else {
            continue;
        };
        presets.push(UserPreset {
            id: id.clone(),
            name,
            dark,
            colors,
        });
    }
    presets
}

pub(in crate::settings) fn normalize_overrides(
    state: &Value,
) -> BTreeMap<&'static str, ColorSchemeColors> {
    let Some(map) = state["colorSchemeOverrides"].as_object() else {
        return BTreeMap::new();
    };
    let mut overrides = BTreeMap::new();
    for (id, value) in map {
        let Some(palette) = built_in().iter().find(|p| p.id == id) else {
            continue;
        };
        if let Some(colors) = ColorSchemeColors::from_json(value) {
            overrides.insert(palette.id, colors);
        }
    }
    overrides
}

pub(in crate::settings) fn custom_scheme(
    state: &Value,
    config: &Value,
) -> (bool, ColorSchemeColors) {
    let candidate = state
        .get("customColorScheme")
        .filter(|v| !v.is_null())
        .or_else(|| config.get("customColorScheme").filter(|v| !v.is_null()));
    if let Some(candidate) = candidate {
        let dark = candidate["appearance"].as_str() != Some("light");
        let colors = ColorSchemeColors::from_legacy_json(&candidate["colors"])
            .unwrap_or_else(ColorSchemeColors::default_custom);
        return (dark, colors);
    }
    if state["activeColorSchemePresetId"].is_null()
        && let Some(LegacyScheme {
            id: "custom",
            dark,
            colors: Some(colors),
        }) = legacy_scheme(state, config)
    {
        return (dark, colors);
    }
    (true, ColorSchemeColors::default_custom())
}

pub(in crate::settings) fn resolve_slot(
    state: &Value,
    config: &Value,
    legacy: Option<&LegacyScheme>,
    dark: bool,
) -> SlotSelection {
    let mode = mode_str(dark);
    let presets = normalize_presets(state);
    let overrides = normalize_overrides(state);
    let slot = &state["appearancePreferences"][mode];

    let slot_preset_id = slot["presetId"].as_str().or_else(|| {
        slot.is_null()
            .then(|| state["activeColorSchemePresetId"].as_str())
            .flatten()
    });
    if let Some(preset_id) = slot_preset_id
        && let Some(preset) = presets.iter().find(|p| p.id == preset_id && p.dark == dark)
    {
        return SlotSelection {
            key: format!("preset:{}", preset.id),
            builtin_id: None,
            preset_id: Some(preset.id.clone()),
            dark,
            colors: Some(preset.colors.clone()),
        };
    }

    let matching_legacy = legacy.filter(|l| l.dark == dark);
    let slot_id = slot["scheme"]["id"].as_str();
    let raw_id = slot_id.or_else(|| matching_legacy.map(|l| l.id));

    if raw_id == Some("custom") {
        let (custom_dark, custom_colors) = custom_scheme(state, config);
        let legacy_colors = matching_legacy
            .filter(|l| l.id == "custom")
            .and_then(|l| l.colors.clone());
        let colors = ColorSchemeColors::from_legacy_json(&slot["scheme"]["colors"])
            .or(legacy_colors)
            .or_else(|| (custom_dark == dark).then_some(custom_colors))
            .unwrap_or_else(ColorSchemeColors::default_custom);
        return SlotSelection {
            key: "builtin:custom".to_owned(),
            builtin_id: Some("custom"),
            preset_id: None,
            dark,
            colors: Some(colors),
        };
    }

    let builtin = raw_id
        .and_then(|id| built_in().iter().find(|p| p.dark == dark && p.id == id))
        .or_else(|| default_built_in(dark));
    if let Some(palette) = builtin {
        let override_colors = overrides
            .get(palette.id)
            .cloned()
            .or_else(|| {
                (slot_id == Some(palette.id))
                    .then(|| ColorSchemeColors::from_legacy_json(&slot["scheme"]["colors"]))
                    .flatten()
            })
            .or_else(|| {
                (slot_id.is_none())
                    .then(|| {
                        matching_legacy
                            .filter(|l| l.id == palette.id)
                            .and_then(|l| l.colors.clone())
                    })
                    .flatten()
            })
            .filter(|colors| !is_previous_builtin(palette, colors));
        return SlotSelection {
            key: format!("builtin:{}", palette.id),
            builtin_id: Some(palette.id),
            preset_id: None,
            dark,
            colors: override_colors,
        };
    }

    SlotSelection {
        key: format!("builtin:{}", if dark { "mist" } else { "porcelain" }),
        builtin_id: Some(if dark { "mist" } else { "porcelain" }),
        preset_id: None,
        dark,
        colors: None,
    }
}

/// Colors saved from a built-in palette's earlier values, which follow the palette's current ones:
/// Classic Dark's agent accent was `#D97706`.
fn is_previous_builtin(palette: &Palette, colors: &ColorSchemeColors) -> bool {
    palette.dark
        && palette.id == "classic"
        && palette
            .colors()
            .with(ColorField::AgentAccent, "#D97706")
            .as_ref()
            == Some(colors)
}

pub(in crate::settings) fn options(
    state: &Value,
    config: &Value,
    active: &SlotSelection,
    dark: bool,
) -> Vec<PaletteOption> {
    let overrides = normalize_overrides(state);
    let presets = normalize_presets(state);
    let (custom_dark, custom_colors) = custom_scheme(state, config);
    let active_custom = active.builtin_id == Some("custom") && active.preset_id.is_none();
    let show_legacy_custom = !custom_colors.is_default_custom() || !custom_dark || active_custom;

    let mut out = Vec::new();
    for palette in built_in().iter().filter(|p| p.dark == dark) {
        let original_colors = palette.colors();
        let saved_colors = overrides.get(palette.id).cloned().or_else(|| {
            (active.builtin_id == Some(palette.id))
                .then(|| active.colors.clone())
                .flatten()
        });
        out.push(PaletteOption {
            key: format!("builtin:{}", palette.id),
            builtin_id: Some(palette.id),
            preset_id: None,
            name: t(palette.label).to_owned(),
            dark: palette.dark,
            colors: saved_colors.unwrap_or_else(|| original_colors.clone()),
            original_colors,
        });
    }

    if show_legacy_custom {
        let appearance_dark = if active_custom {
            active.dark
        } else {
            custom_dark
        };
        if appearance_dark == dark {
            let colors = if active_custom {
                active
                    .colors
                    .clone()
                    .unwrap_or_else(|| custom_colors.clone())
            } else {
                custom_colors
            };
            out.push(PaletteOption {
                key: "builtin:custom".to_owned(),
                builtin_id: Some("custom"),
                preset_id: None,
                name: t("settings.appearance.palette.saved").to_owned(),
                dark,
                colors,
                original_colors: ColorSchemeColors::default_custom(),
            });
        }
    }

    for preset in presets.into_iter().filter(|p| p.dark == dark) {
        out.push(PaletteOption {
            key: format!("preset:{}", preset.id),
            builtin_id: None,
            preset_id: Some(preset.id),
            name: preset.name,
            dark: preset.dark,
            colors: preset.colors.clone(),
            original_colors: preset.colors,
        });
    }
    out
}

pub(in crate::settings) fn option_has_override(
    option: &PaletteOption,
    has_saved_override: bool,
) -> bool {
    let Some(id) = option.builtin_id else {
        return false;
    };
    if id == "custom" {
        option.colors != option.original_colors
    } else {
        has_saved_override || option.colors != option.original_colors
    }
}

pub(in crate::settings) fn next_preset_name(
    source_name: &str,
    existing_names: &[String],
) -> String {
    let source = source_name.trim();
    let source = if source.is_empty() { "Custom" } else { source };
    let (base, mut suffix) = split_numeric_suffix(source);
    let used: std::collections::HashSet<String> = existing_names
        .iter()
        .map(|name| name.trim().to_lowercase())
        .collect();
    let mut candidate = format_suffixed_name(base, suffix);
    while used.contains(&candidate.to_lowercase()) {
        let Some(next) = suffix.checked_add(1) else {
            break;
        };
        suffix = next;
        candidate = format_suffixed_name(base, suffix);
    }
    candidate
}

fn format_suffixed_name(base: &str, suffix: u64) -> String {
    let suffix_text = format!(" {suffix}");
    let budget = MAX_PRESET_NAME_LEN.saturating_sub(suffix_text.chars().count());
    let prefix: String = base.chars().take(budget).collect();
    let prefix = prefix.trim_end();
    if prefix.is_empty() {
        suffix.to_string()
    } else {
        format!("{prefix}{suffix_text}")
    }
}

fn split_numeric_suffix(source: &str) -> (&str, u64) {
    if let Some((prefix, tail)) = source.rsplit_once(char::is_whitespace) {
        let base = prefix.trim_end();
        if !base.is_empty()
            && !tail.is_empty()
            && tail.bytes().all(|b| b.is_ascii_digit())
            && let Ok(num) = tail.parse::<u64>()
            && let Some(next) = num.checked_add(1)
        {
            return (base, next);
        }
    }
    (source, 2)
}
