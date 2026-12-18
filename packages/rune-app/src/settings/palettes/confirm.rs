use super::{PaletteMutation, PaletteOp, mode_str};
use rune_theme_codenomad::palettes::{ColorField, ColorSchemeColors};
use serde_json::Value;

impl PaletteMutation {
    pub(in crate::settings) fn confirmed(&self, snapshot: &Value) -> bool {
        let appearance = &snapshot["appearancePreferences"];
        match &self.op {
            PaletteOp::SelectBuiltIn { id, dark } => {
                let mode = mode_str(*dark);
                let slot = &appearance[mode];
                slot["scheme"]["id"] == *id
                    && slot["scheme"]["appearance"] == mode
                    && slot["scheme"]["colors"].is_null()
                    && slot["presetId"].is_null()
            }
            PaletteOp::SelectCustom { dark } => {
                let mode = mode_str(*dark);
                let slot = &appearance[mode];
                slot["scheme"]["id"] == "custom"
                    && slot["scheme"]["appearance"] == mode
                    && slot["presetId"].is_null()
            }
            PaletteOp::SaveCustom { dark, colors } => {
                let mode = mode_str(*dark);
                let slot = &appearance[mode];
                slot["scheme"]["id"] == "custom"
                    && slot["scheme"]["appearance"] == mode
                    && ColorSchemeColors::from_json(&slot["scheme"]["colors"]).as_ref()
                        == Some(colors)
                    && slot["presetId"].is_null()
                    && snapshot["activeColorSchemePresetId"].is_null()
                    && ColorSchemeColors::from_json(&snapshot["customColorScheme"]["colors"])
                        .as_ref()
                        == Some(colors)
            }
            PaletteOp::SelectPreset {
                preset_id, dark, ..
            } => {
                let mode = mode_str(*dark);
                let slot = &appearance[mode];
                let preset = &snapshot["colorSchemePresets"][preset_id];
                let preset_colors = ColorSchemeColors::from_json(&preset["colors"]);
                preset["appearance"] == mode
                    && preset_colors.is_some()
                    && snapshot["activeColorSchemePresetId"] == *preset_id
                    && slot["presetId"] == *preset_id
                    && slot["scheme"]["id"] == "custom"
                    && slot["scheme"]["appearance"] == mode
                    && ColorSchemeColors::from_json(&slot["scheme"]["colors"]) == preset_colors
            }
            PaletteOp::SaveOverride {
                id,
                dark,
                colors,
                edited_fields,
            } => {
                let mode = mode_str(*dark);
                let slot = &appearance[mode];
                let Some(saved) =
                    ColorSchemeColors::from_json(&snapshot["colorSchemeOverrides"][*id])
                else {
                    return false;
                };
                let fields = edited_fields.as_deref().unwrap_or(&ColorField::ALL);
                fields
                    .iter()
                    .all(|&field| saved.get(field) == colors.get(field))
                    && slot["scheme"]["id"] == *id
                    && slot["scheme"]["appearance"] == mode
                    && ColorSchemeColors::from_json(&slot["scheme"]["colors"]) == Some(saved)
                    && slot["presetId"].is_null()
                    && snapshot["activeColorSchemePresetId"].is_null()
            }
            PaletteOp::ResetOverride { id, dark, .. } => {
                let mode = mode_str(*dark);
                let slot = &appearance[mode];
                snapshot["colorSchemeOverrides"][*id].is_null()
                    && slot["scheme"]["id"] == *id
                    && slot["scheme"]["appearance"] == mode
                    && slot["scheme"]["colors"].is_null()
                    && slot["presetId"].is_null()
                    && snapshot["activeColorSchemePresetId"].is_null()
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
                let slot = &appearance[mode];
                let preset = &snapshot["colorSchemePresets"][preset_id];
                let preset_colors = ColorSchemeColors::from_json(&preset["colors"]);
                let slot_colors = ColorSchemeColors::from_json(&slot["scheme"]["colors"]);
                let name_ok = if *allow_new {
                    preset["name"] == *name
                } else {
                    preset["name"]
                        .as_str()
                        .is_some_and(|s| !s.trim().is_empty())
                };
                let colors_ok = match (preset_colors, slot_colors, edited_fields.as_deref()) {
                    (Some(saved_preset), Some(saved_slot), Some(fields))
                        if !*allow_new && !fields.is_empty() =>
                    {
                        saved_preset == saved_slot
                            && fields
                                .iter()
                                .all(|&field| saved_preset.get(field) == colors.get(field))
                    }
                    (Some(saved_preset), Some(saved_slot), _) => {
                        saved_preset == *colors && saved_slot == *colors
                    }
                    _ => false,
                };
                name_ok
                    && preset["appearance"] == mode
                    && colors_ok
                    && snapshot["activeColorSchemePresetId"] == *preset_id
                    && slot["presetId"] == *preset_id
                    && slot["scheme"]["id"] == "custom"
                    && slot["scheme"]["appearance"] == mode
            }
            PaletteOp::DeletePreset { preset_id } => {
                snapshot["colorSchemePresets"][preset_id].is_null()
            }
            PaletteOp::SetMode { mode } => appearance["mode"] == *mode,
        }
    }
}
