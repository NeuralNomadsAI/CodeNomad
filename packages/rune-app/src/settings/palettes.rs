//! User palette presets, built-in overrides, legacy custom schemes, and Owner::State patches.
mod confirm;
mod legacy;
mod mutation;
mod resolve;
#[cfg(test)]
mod tests;

pub(super) use legacy::{
    legacy_config_fields, legacy_scheme, migrate_active_builtin_override, needs_slot_migration,
};
pub(super) use mutation::merge_edited_colors;
pub(super) use resolve::{
    custom_scheme, next_preset_name, normalize_overrides, normalize_presets, option_has_override,
    options, resolve_slot,
};

use rune_theme_codenomad::palettes::{
    ColorField, ColorSchemeColors, Palette, ResolvedPalette, built_in, custom, increased_contrast,
};
use serde_json::{Value, json};

pub(super) const MAX_PRESETS: usize = 50;
pub(super) const MAX_PRESET_NAME_LEN: usize = 80;
pub(super) const MAX_PRESET_ID_LEN: usize = 128;

#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) struct LegacyScheme {
    pub dark: bool,
    pub id: &'static str,
    pub colors: Option<ColorSchemeColors>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) struct UserPreset {
    pub id: String,
    pub name: String,
    pub dark: bool,
    pub colors: ColorSchemeColors,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) struct PaletteOption {
    pub key: String,
    pub builtin_id: Option<&'static str>,
    pub preset_id: Option<String>,
    pub name: String,
    pub dark: bool,
    pub colors: ColorSchemeColors,
    pub original_colors: ColorSchemeColors,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) struct SlotSelection {
    pub key: String,
    pub builtin_id: Option<&'static str>,
    pub preset_id: Option<String>,
    pub dark: bool,
    pub colors: Option<ColorSchemeColors>,
}

impl SlotSelection {
    pub(super) fn resolve(&self, high_contrast: bool) -> Option<ResolvedPalette> {
        if let Some(colors) = &self.colors {
            let id = self.builtin_id.filter(|id| *id != "custom");
            return Some(custom(id, self.dark, high_contrast, colors.clone()));
        }
        let palette = self
            .builtin_id
            .and_then(|id| {
                built_in()
                    .iter()
                    .find(|p| p.dark == self.dark && p.id == id)
            })
            .or_else(|| default_built_in(self.dark))?;
        let palette = if high_contrast {
            increased_contrast(Some(palette), self.dark).unwrap_or(palette)
        } else {
            palette
        };
        Some(ResolvedPalette::BuiltIn(palette))
    }

    pub(super) fn display_signature(&self) -> String {
        match &self.colors {
            Some(colors) => format!("{}|{}", self.key, colors.to_json()),
            None => self.key.clone(),
        }
    }

    pub(super) fn to_slot_json(&self) -> Value {
        let mode = mode_str(self.dark);
        let id = self.builtin_id.unwrap_or(if self.preset_id.is_some() {
            "custom"
        } else if self.dark {
            "mist"
        } else {
            "porcelain"
        });
        let colors_json = self
            .colors
            .as_ref()
            .map_or(Value::Null, ColorSchemeColors::to_json);
        json!({
            "scheme": {
                "id": id,
                "appearance": mode,
                "colors": colors_json,
            },
            "presetId": self.preset_id,
        })
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) enum PaletteOp {
    SelectBuiltIn {
        id: &'static str,
        dark: bool,
    },
    SelectCustom {
        dark: bool,
    },
    SelectPreset {
        preset_id: String,
        dark: bool,
        colors: ColorSchemeColors,
    },
    SaveOverride {
        id: &'static str,
        dark: bool,
        colors: ColorSchemeColors,
        edited_fields: Option<Vec<ColorField>>,
    },
    ResetOverride {
        id: &'static str,
        dark: bool,
        default_colors: ColorSchemeColors,
    },
    SaveCustom {
        dark: bool,
        colors: ColorSchemeColors,
    },
    SavePreset {
        preset_id: String,
        name: String,
        dark: bool,
        colors: ColorSchemeColors,
        allow_new: bool,
        edited_fields: Option<Vec<ColorField>>,
    },
    DeletePreset {
        preset_id: String,
    },
    SetMode {
        mode: &'static str,
    },
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) struct PaletteMutation {
    pub op: PaletteOp,
    pub legacy_config: Value,
}

impl PaletteOp {
    pub(super) fn target_dark(&self) -> Option<bool> {
        match self {
            Self::SelectBuiltIn { dark, .. }
            | Self::SelectCustom { dark, .. }
            | Self::SelectPreset { dark, .. }
            | Self::SaveOverride { dark, .. }
            | Self::ResetOverride { dark, .. }
            | Self::SaveCustom { dark, .. }
            | Self::SavePreset { dark, .. } => Some(*dark),
            Self::DeletePreset { .. } | Self::SetMode { .. } => None,
        }
    }
}

pub(super) fn mode_str(dark: bool) -> &'static str {
    if dark { "dark" } else { "light" }
}

pub(super) fn default_built_in(dark: bool) -> Option<&'static Palette> {
    let default_id = if dark { "mist" } else { "porcelain" };
    built_in().iter().find(|p| p.id == default_id)
}
