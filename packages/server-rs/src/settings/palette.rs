use serde_json::Value;

use super::{Failure, document::Doc};

// Match normalize_presets and ColorSchemeColors::from_json without rewriting unreadable entries.
fn visible_preset(id: &str, preset: &Value) -> bool {
    const COLORS: [&str; 13] = [
        "surfaceBase",
        "surfaceSecondary",
        "surfaceMuted",
        "borderBase",
        "textPrimary",
        "textMuted",
        "accentPrimary",
        "statusSuccess",
        "statusWarning",
        "statusError",
        "userAccent",
        "agentAccent",
        "compactionAccent",
    ];
    !id.is_empty()
        && id.len() <= 128
        && preset["name"].as_str().is_some_and(|name| !name.trim().is_empty())
        && matches!(preset["appearance"].as_str(), Some("light" | "dark"))
        && COLORS.iter().all(|&key| {
            preset["colors"][key].as_str().is_some_and(|hex| {
                hex.len() == 7
                    && hex.starts_with('#')
                    && hex.bytes().skip(1).all(|b| matches!(b, b'0'..=b'9' | b'A'..=b'F'))
            })
        })
}

pub(super) fn check_palette_patch(before: Option<&Value>, after: &Doc, patch: &Value) -> Result<(), Failure> {
    const MAX_PRESETS: usize = 50;
    let existing = before.and_then(|ui| ui["colorSchemePresets"].as_object());
    let presets = after.get("colorSchemePresets").and_then(Value::as_object);
    let complete = |preset: &Value| {
        preset["name"].is_string()
            && matches!(preset["appearance"].as_str(), Some("light" | "dark"))
            && preset["colors"].is_object()
    };
    if let (Some(changes), Some(presets)) = (patch["colorSchemePresets"].as_object(), presets) {
        let mut created = false;
        for id in changes.keys() {
            let Some(preset) = presets.get(id) else { continue };
            let previous = existing.and_then(|saved| saved.get(id));
            if previous.is_none() && !complete(preset) {
                return Err(Failure::PaletteConflict);
            }
            created |= visible_preset(id, preset) && !previous.is_some_and(|old| visible_preset(id, old));
        }
        if created && presets.iter().filter(|(id, preset)| visible_preset(id, preset)).count() > MAX_PRESETS {
            return Err(Failure::PaletteConflict);
        }
    }
    // Deletion keeps the inline colors. Only explicit selections need a live preset.
    for (selection, mode) in [
        (&patch["activeColorSchemePresetId"], None),
        (&patch["appearancePreferences"]["light"]["presetId"], Some("light")),
        (&patch["appearancePreferences"]["dark"]["presetId"], Some("dark")),
    ] {
        if selection.is_null() {
            continue;
        }
        let id = selection.as_str().ok_or(Failure::PaletteConflict)?;
        let preset = presets.and_then(|saved| saved.get(id)).ok_or(Failure::PaletteConflict)?;
        if !complete(preset) || mode.is_some_and(|mode| preset["appearance"] != mode) {
            return Err(Failure::PaletteConflict);
        }
    }
    Ok(())
}
