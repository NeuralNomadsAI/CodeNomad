use super::{LegacyScheme, mode_str, resolve_slot};
use rune_theme_codenomad::palettes::{
    ColorField, ColorSchemeColors, built_in, luminance, parse_rgb,
};
use serde_json::{Value, json};

pub(in crate::settings) fn legacy_scheme(state: &Value, config: &Value) -> Option<LegacyScheme> {
    let scheme = state
        .get("colorScheme")
        .filter(|v| !v.is_null())
        .or_else(|| config.get("colorScheme").filter(|v| !v.is_null()));
    if let Some(scheme) = scheme {
        let id = scheme.as_str().or_else(|| scheme["id"].as_str());
        if id == Some("system") {
            if let Some(colors) = ColorSchemeColors::from_legacy_json(&scheme["colors"]) {
                let dark = match scheme["appearance"].as_str() {
                    Some("light") => false,
                    Some("dark") => true,
                    _ => {
                        luminance(
                            parse_rgb(colors.get(ColorField::SurfaceBase)).unwrap_or([0, 0, 0]),
                        ) <= 0.4
                    }
                };
                return Some(LegacyScheme {
                    dark,
                    id: "custom",
                    colors: Some(colors),
                });
            }
            return None;
        }
        if id == Some("custom") {
            let dark = scheme["appearance"].as_str() != Some("light");
            let colors = ColorSchemeColors::from_legacy_json(&scheme["colors"]);
            return Some(LegacyScheme {
                dark,
                id: "custom",
                colors,
            });
        }
        if let Some(palette) = built_in().iter().find(|p| Some(p.id) == id) {
            let colors = ColorSchemeColors::from_legacy_json(&scheme["colors"]);
            return Some(LegacyScheme {
                dark: palette.dark,
                id: palette.id,
                colors,
            });
        }
    }
    let (dark, id) = match state
        .get("theme")
        .or_else(|| config.get("theme"))
        .and_then(Value::as_str)
    {
        Some("light") => (false, "light"),
        Some("dark") => (true, "classic"),
        _ => return None,
    };
    Some(LegacyScheme {
        dark,
        id,
        colors: None,
    })
}

pub(in crate::settings) fn legacy_config_fields(config: &Value) -> Value {
    let mut out = serde_json::Map::new();
    for key in ["colorScheme", "customColorScheme", "theme"] {
        if let Some(val) = config.get(key).filter(|v| !v.is_null()) {
            out.insert(key.to_owned(), val.clone());
        }
    }
    if out.is_empty() {
        Value::Null
    } else {
        Value::Object(out)
    }
}

/// Returns true when replacing `target_dark`'s active slot would migrate unmigrated slot-only or
/// legacy inline colors into `colorSchemeOverrides` or `customColorScheme`.
pub(in crate::settings) fn needs_slot_migration(
    snapshot: &Value,
    legacy_config: &Value,
    target_dark: bool,
    skip_builtin: Option<&str>,
) -> bool {
    let legacy = legacy_scheme(snapshot, legacy_config);
    let current = resolve_slot(snapshot, legacy_config, legacy.as_ref(), target_dark);
    if current.preset_id.is_some() {
        return false;
    }
    let Some(prev_id) = current.builtin_id else {
        return false;
    };
    if skip_builtin == Some(prev_id) {
        return false;
    }
    let Some(prev_colors) = current.colors else {
        return false;
    };
    if prev_id == "custom" {
        return snapshot["customColorScheme"].is_null()
            && legacy_config["customColorScheme"].is_null()
            && (!prev_colors.is_default_custom() || !target_dark);
    }
    if !snapshot["colorSchemeOverrides"][prev_id].is_null() {
        return false;
    }
    !built_in()
        .iter()
        .find(|p| p.id == prev_id && p.dark == target_dark)
        .is_some_and(|p| p.colors() == prev_colors)
}

/// Migrates slot-only or legacy inline built-in custom colors into `colorSchemeOverrides`
/// before replacing the active slot, without overwriting an existing override or explicit reset.
pub(in crate::settings) fn migrate_active_builtin_override(
    patch: &mut Value,
    snapshot: &Value,
    legacy_config: &Value,
    legacy: Option<&LegacyScheme>,
    target_dark: bool,
    skip_builtin: Option<&str>,
) {
    let current = resolve_slot(snapshot, legacy_config, legacy, target_dark);
    if current.preset_id.is_some() {
        return;
    }
    let Some(prev_id) = current.builtin_id else {
        return;
    };
    if skip_builtin == Some(prev_id) {
        return;
    }
    let Some(prev_colors) = current.colors else {
        return;
    };
    if prev_id == "custom" {
        if snapshot["customColorScheme"].is_null()
            && legacy_config["customColorScheme"].is_null()
            && patch["customColorScheme"].is_null()
            && (!prev_colors.is_default_custom() || !target_dark)
        {
            patch["customColorScheme"] = json!({
                "id": "custom",
                "appearance": mode_str(target_dark),
                "colors": prev_colors.to_json(),
            });
        }
        return;
    }
    if !snapshot["colorSchemeOverrides"][prev_id].is_null()
        || !patch["colorSchemeOverrides"][prev_id].is_null()
    {
        return;
    }
    if built_in()
        .iter()
        .find(|p| p.id == prev_id && p.dark == target_dark)
        .is_some_and(|p| p.colors() == prev_colors)
    {
        return;
    }
    patch["colorSchemeOverrides"][prev_id] = prev_colors.to_json();
}
