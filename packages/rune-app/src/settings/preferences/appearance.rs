use super::{Choice, Owner, Preferences};
#[cfg(not(test))]
use crate::platform;
use crate::settings::palettes;
use rune_theme_codenomad::palettes::{
    ColorSchemeColors, Palette, ResolvedPalette, built_in, custom, increased_contrast,
};
use serde_json::Value;

#[cfg(not(test))]
const THEME_OVERRIDE_ENV: &str = "RUNE_THEME_OVERRIDE";

pub(in crate::settings) fn parse_theme_override(raw: &str) -> Option<bool> {
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("dark") {
        Some(true)
    } else if trimmed.eq_ignore_ascii_case("light") {
        Some(false)
    } else {
        None
    }
}

#[cfg(not(test))]
pub(super) fn env_theme_override() -> Option<bool> {
    static OVERRIDE: std::sync::OnceLock<Option<bool>> = std::sync::OnceLock::new();
    *OVERRIDE.get_or_init(|| {
        platform::setting(THEME_OVERRIDE_ENV)
            .as_deref()
            .and_then(parse_theme_override)
    })
}

impl Preferences {
    pub fn locale(&self) -> Option<&'static str> {
        self.saved(Owner::Config)
            .and_then(|doc| doc["settings"]["locale"].as_str())
            .map(rune_theme_codenomad::catalogue::canonical_locale)
            .or(self.local_locale)
    }

    pub fn contrast(&self) -> &'static str {
        let confirmed = self
            .saved(Owner::Config)
            .and_then(|doc| doc["settings"]["highContrast"].as_str());
        let proposed = (!self.contrast_failed())
            .then(|| self.config.requested(Choice::Contrast))
            .flatten();
        match proposed.or(confirmed) {
            Some("on") => "on",
            Some("off") => "off",
            _ => "auto",
        }
    }

    pub(in crate::settings) fn contrast_failed(&self) -> bool {
        self.config.choice_failed(Choice::Contrast)
    }

    pub(in crate::settings) fn set_contrast(&mut self, contrast: &'static str) {
        if self.locale_ready()
            && self.can_retry()
            && (contrast != self.contrast() || self.contrast_failed())
        {
            self.config.stage(Choice::Contrast, contrast);
            if let Some(wake) = &self.main_wake {
                wake();
            }
        }
    }

    fn font_family(&self, choice: Choice, key: &str) -> Option<String> {
        if let Some(requested) = self.config.requested_optional_text(choice) {
            return requested.map(str::to_owned);
        }
        self.saved(Owner::Config)?["settings"][key]
            .as_str()
            .and_then(crate::settings::fonts::normalize_font_family)
    }

    pub(in crate::settings) fn ui_font_family(&self) -> Option<String> {
        self.font_family(Choice::UiFontFamily, "uiFontFamily")
    }

    pub(in crate::settings) fn mono_font_family(&self) -> Option<String> {
        self.font_family(Choice::MonoFontFamily, "monoFontFamily")
    }

    pub(in crate::settings) fn fonts_failed(&self) -> bool {
        self.config.choice_failed(Choice::UiFontFamily)
            || self.config.choice_failed(Choice::MonoFontFamily)
    }

    fn set_font_family(&mut self, choice: Choice, key: &str, value: Option<String>) {
        let normalized = value
            .as_deref()
            .and_then(crate::settings::fonts::normalize_font_family);
        if self.locale_ready()
            && self.can_retry()
            && (normalized != self.font_family(choice, key) || self.config.choice_failed(choice))
        {
            self.config.stage_optional_text(choice, normalized);
            self.revision += 1;
            for wake in [&self.main_wake, &self.window_wake].into_iter().flatten() {
                wake();
            }
        }
    }

    pub(in crate::settings) fn set_ui_font_family(&mut self, value: Option<String>) {
        self.set_font_family(Choice::UiFontFamily, "uiFontFamily", value);
    }

    pub(in crate::settings) fn set_mono_font_family(&mut self, value: Option<String>) {
        self.set_font_family(Choice::MonoFontFamily, "monoFontFamily", value);
    }

    pub(in crate::settings) fn resolved_font_families(&self) -> (String, String) {
        let ui = self.ui_font_family();
        let mono = self.mono_font_family();
        crate::settings::fonts::resolved_font_families(ui.as_deref(), mono.as_deref())
    }

    pub fn locale_display(&self) -> Option<&'static str> {
        self.config
            .requested(Choice::Locale)
            .map(rune_theme_codenomad::catalogue::canonical_locale)
            .or_else(|| self.locale())
    }

    pub fn locale_ready(&self) -> bool {
        !self.authentication_required
            && self.config.snapshot.is_some()
            && !self.config.read_failed()
    }

    pub fn locale_local_only(&self) -> bool {
        self.backend.is_none() || (self.authentication_required && self.config.snapshot.is_none())
    }

    pub fn can_select_locale(&self) -> bool {
        self.locale_ready() || self.locale_local_only()
    }

    pub fn set_locale(&mut self, locale: &'static str) {
        if self.locale_ready() && self.backend.is_some() && Some(locale) != self.locale_display() {
            self.local_locale = None;
            self.config.stage(Choice::Locale, locale);
            crate::strings::remember_web_locale(locale);
        }
    }

    pub fn select_locale(&mut self, locale: &'static str) {
        if self.locale_ready() && self.backend.is_some() {
            self.set_locale(locale);
        } else if self.locale_local_only() {
            let canonical = rune_theme_codenomad::catalogue::canonical_locale(locale);
            if self.local_locale != Some(canonical) {
                self.local_locale = Some(canonical);
                crate::strings::remember_web_locale(canonical);
                self.revision += 1;
                for wake in [&self.main_wake, &self.window_wake].into_iter().flatten() {
                    wake();
                }
            }
        }
    }

    pub fn mode(&self) -> &'static str {
        let Some(state) = self.saved(Owner::State) else {
            return "system";
        };
        match state["appearancePreferences"]["mode"].as_str() {
            Some("light") => "light",
            Some("dark") => "dark",
            Some("system") => "system",
            _ => self
                .legacy_scheme(state)
                .map_or("system", |legacy| palettes::mode_str(legacy.dark)),
        }
    }

    fn active_theme_override(&self) -> Option<bool> {
        #[cfg(test)]
        {
            self.theme_override.flatten()
        }
        #[cfg(not(test))]
        {
            env_theme_override()
        }
    }

    pub(in crate::settings) fn theme_override_active(&self) -> bool {
        self.active_theme_override().is_some()
    }

    #[cfg(test)]
    pub(in crate::settings) fn set_test_theme_override(&mut self, override_dark: Option<bool>) {
        self.theme_override = Some(override_dark);
        self.state.set_appearance_locked(override_dark.is_some());
    }

    pub(in crate::settings) fn dark(&self, system_dark: bool) -> bool {
        self.dark_with_override(system_dark, self.active_theme_override())
    }

    pub(in crate::settings) fn note_system_dark(&self, system_dark: bool) {
        if self.last_system_dark.replace(system_dark) != system_dark
            && let Some(wake) = &self.main_wake
        {
            wake();
        }
    }

    pub(in crate::settings) fn resolved_dark(&self) -> bool {
        self.dark(self.last_system_dark.get())
    }

    pub(in crate::settings) fn dark_with_override(
        &self,
        system_dark: bool,
        override_dark: Option<bool>,
    ) -> bool {
        if let Some(dark) = override_dark {
            return dark;
        }
        match self.mode() {
            "light" => false,
            "dark" => true,
            _ => system_dark,
        }
    }

    pub fn set_mode(&mut self, mode: &'static str) {
        if self.theme_override_active()
            || !self.mode_ready()
            || self.backend.is_none()
            || self.mode_display() == mode
        {
            return;
        }
        // The legacy selection still supplies a missing slot. Only update the
        // mode, so neither defaults nor another window's palette move with it.
        self.state.stage(Choice::Mode, mode);
    }

    pub fn mode_ready(&self) -> bool {
        !self.theme_override_active()
            && !self.authentication_required
            && self.state.snapshot.is_some()
            && !self.state.read_failed()
    }

    pub fn mode_display(&self) -> &'static str {
        self.state
            .requested(Choice::Mode)
            .unwrap_or_else(|| self.mode())
    }

    fn legacy_scheme(&self, state: &Value) -> Option<palettes::LegacyScheme> {
        let config = self.saved(Owner::Config).unwrap_or(&Value::Null);
        palettes::legacy_scheme(state, config)
    }

    #[cfg(test)]
    pub fn palette(&self, dark: bool) -> Option<&'static Palette> {
        let state = self.saved(Owner::State)?;
        let mode = if dark { "dark" } else { "light" };
        let legacy = self.legacy_scheme(state).filter(|l| l.dark == dark);
        let id = state["appearancePreferences"][mode]["scheme"]["id"]
            .as_str()
            .or_else(|| legacy.as_ref().map(|l| l.id));
        let palettes = built_in();
        palettes
            .iter()
            .find(|p| p.dark == dark && Some(p.id) == id)
            .or_else(|| {
                palettes
                    .iter()
                    .find(|p| p.id == if dark { "mist" } else { "porcelain" })
            })
    }

    pub fn set_palette(&mut self, palette: &'static Palette) {
        if !self.palette_ready() || self.backend.is_none() {
            return;
        }
        if self.needs_slot_migration(palette.dark) {
            let mutation = self.wrap_palette_mutation(palettes::PaletteOp::SelectBuiltIn {
                id: palette.id,
                dark: palette.dark,
            });
            self.state.stage_palette_mutation(mutation);
            return;
        }
        self.state.clear_palette_mutation();
        let choice = Choice::Palette(palette.dark);
        if self.state.choice_failed(choice) || self.state.requested(choice) != Some(palette.id) {
            self.state.stage(choice, palette.id);
        }
    }

    fn needs_slot_migration(&self, dark: bool) -> bool {
        let Some(state) = self.saved(Owner::State) else {
            return false;
        };
        let config = self.saved(Owner::Config).unwrap_or(&Value::Null);
        palettes::needs_slot_migration(state, config, dark, None)
    }

    pub(in crate::settings) fn set_palette_preview(
        &mut self,
        preview: Option<(bool, Option<&'static str>, ColorSchemeColors)>,
    ) {
        if self.palette_preview != preview {
            self.palette_preview = preview;
            self.revision += 1;
        }
    }

    pub(in crate::settings) fn has_palette_preview(&self) -> bool {
        self.palette_preview.is_some()
    }

    pub(in crate::settings) fn palette_slot(&self, dark: bool) -> Option<palettes::SlotSelection> {
        let state = self.saved(Owner::State)?;
        let config = self.saved(Owner::Config).unwrap_or(&Value::Null);
        let legacy = self.legacy_scheme(state);
        if !self.state.choice_failed(Choice::Palette(dark))
            && let Some(id) = self.state.requested(Choice::Palette(dark))
            && let Some(palette) = built_in().iter().find(|p| p.dark == dark && p.id == id)
        {
            let override_colors = palettes::normalize_overrides(state)
                .get(palette.id)
                .cloned();
            return Some(palettes::SlotSelection {
                key: format!("builtin:{}", palette.id),
                builtin_id: Some(palette.id),
                preset_id: None,
                dark,
                colors: override_colors,
            });
        }
        Some(palettes::resolve_slot(state, config, legacy.as_ref(), dark))
    }

    pub(in crate::settings) fn resolved_palette(
        &self,
        dark: bool,
        high_contrast: bool,
        include_preview: bool,
    ) -> Option<ResolvedPalette> {
        if include_preview
            && let Some((preview_dark, builtin_id, colors)) = &self.palette_preview
            && *preview_dark == dark
        {
            let id = builtin_id.filter(|id| *id != "custom");
            return Some(custom(id, dark, high_contrast, colors.clone()));
        }
        if let Some(slot) = self.palette_slot(dark) {
            return slot.resolve(high_contrast);
        }
        high_contrast
            .then(|| increased_contrast(None, dark).map(ResolvedPalette::BuiltIn))
            .flatten()
    }

    pub(in crate::settings) fn palette_display_signature(&self, dark: bool) -> String {
        self.palette_slot(dark)
            .map_or_else(String::new, |slot| slot.display_signature())
    }

    pub(in crate::settings) fn palette_options(&self, dark: bool) -> Vec<palettes::PaletteOption> {
        let Some(state) = self.saved(Owner::State) else {
            return Vec::new();
        };
        let config = self.saved(Owner::Config).unwrap_or(&Value::Null);
        let Some(active) = self.palette_slot(dark) else {
            return Vec::new();
        };
        palettes::options(state, config, &active, dark)
    }

    pub(in crate::settings) fn has_saved_override(&self, builtin_id: &str) -> bool {
        self.saved(Owner::State)
            .is_some_and(|state| palettes::normalize_overrides(state).contains_key(builtin_id))
    }

    pub(in crate::settings) fn preset_count(&self) -> usize {
        self.saved(Owner::State)
            .map_or(0, |state| palettes::normalize_presets(state).len())
    }

    pub(in crate::settings) fn preset_names(&self) -> Vec<String> {
        self.saved(Owner::State).map_or_else(Vec::new, |state| {
            palettes::normalize_presets(state)
                .into_iter()
                .map(|p| p.name)
                .collect()
        })
    }

    pub(in crate::settings) fn palette_saving(&self) -> bool {
        self.state.palette_mutation_pending()
    }

    pub(in crate::settings) fn palette_save_failed(&self) -> bool {
        self.state.palette_mutation_failed()
    }

    pub(in crate::settings) fn set_mode_confirmed(&mut self, mode: &'static str) -> bool {
        if !self.mode_ready() || self.backend.is_none() || self.mode_display() == mode {
            return false;
        }
        let mutation = self.wrap_palette_mutation(palettes::PaletteOp::SetMode { mode });
        self.state.stage_palette_mutation(mutation);
        true
    }

    pub(in crate::settings) fn clear_palette_save_failed(&mut self) {
        self.state.clear_palette_mutation();
    }

    fn wrap_palette_mutation(&self, op: palettes::PaletteOp) -> palettes::PaletteMutation {
        let config = self.saved(Owner::Config).unwrap_or(&Value::Null);
        palettes::PaletteMutation {
            op,
            legacy_config: palettes::legacy_config_fields(config),
        }
    }

    pub(in crate::settings) fn select_palette_option(
        &mut self,
        option: &palettes::PaletteOption,
        force_mutation: bool,
    ) -> bool {
        if !self.palette_ready() || self.backend.is_none() {
            return false;
        }
        if let Some(preset_id) = &option.preset_id {
            let mutation = self.wrap_palette_mutation(palettes::PaletteOp::SelectPreset {
                preset_id: preset_id.clone(),
                dark: option.dark,
                colors: option.colors.clone(),
            });
            self.state.stage_palette_mutation(mutation);
            return true;
        }
        let Some(id) = option.builtin_id else {
            return false;
        };
        if id == "custom" {
            let mutation =
                self.wrap_palette_mutation(palettes::PaletteOp::SelectCustom { dark: option.dark });
            self.state.stage_palette_mutation(mutation);
            return true;
        }
        if force_mutation || self.needs_slot_migration(option.dark) {
            let mutation = self.wrap_palette_mutation(palettes::PaletteOp::SelectBuiltIn {
                id,
                dark: option.dark,
            });
            self.state.stage_palette_mutation(mutation);
            return true;
        }
        if let Some(palette) = built_in()
            .iter()
            .find(|p| p.id == id && p.dark == option.dark)
        {
            self.set_palette(palette);
            return true;
        }
        false
    }

    pub(in crate::settings) fn save_palette_override(
        &mut self,
        id: &'static str,
        dark: bool,
        colors: ColorSchemeColors,
    ) -> bool {
        self.save_palette_override_fields(id, dark, colors, None)
    }

    pub(in crate::settings) fn save_palette_override_fields(
        &mut self,
        id: &'static str,
        dark: bool,
        colors: ColorSchemeColors,
        edited_fields: Option<Vec<rune_theme_codenomad::palettes::ColorField>>,
    ) -> bool {
        if !self.palette_ready() || self.backend.is_none() {
            return false;
        }
        let op = if id == "custom" {
            palettes::PaletteOp::SaveCustom { dark, colors }
        } else {
            palettes::PaletteOp::SaveOverride {
                id,
                dark,
                colors,
                edited_fields,
            }
        };
        let mutation = self.wrap_palette_mutation(op);
        self.state.stage_palette_mutation(mutation);
        true
    }

    pub(in crate::settings) fn reset_palette_override(
        &mut self,
        id: &'static str,
        dark: bool,
    ) -> bool {
        if !self.palette_ready() || self.backend.is_none() {
            return false;
        }
        if id == "custom" {
            let mutation = self.wrap_palette_mutation(palettes::PaletteOp::SaveCustom {
                dark,
                colors: ColorSchemeColors::default_custom(),
            });
            self.state.stage_palette_mutation(mutation);
            return true;
        }
        let Some(palette) = built_in().iter().find(|p| p.id == id && p.dark == dark) else {
            return false;
        };
        let mutation = self.wrap_palette_mutation(palettes::PaletteOp::ResetOverride {
            id,
            dark,
            default_colors: palette.colors(),
        });
        self.state.stage_palette_mutation(mutation);
        true
    }

    pub(in crate::settings) fn save_palette_preset(
        &mut self,
        name: &str,
        dark: bool,
        colors: ColorSchemeColors,
        preset_id: Option<String>,
        allow_new_id: bool,
    ) -> Option<String> {
        self.save_palette_preset_fields(name, dark, colors, preset_id, allow_new_id, None)
    }

    pub(in crate::settings) fn save_palette_preset_fields(
        &mut self,
        name: &str,
        dark: bool,
        colors: ColorSchemeColors,
        preset_id: Option<String>,
        allow_new_id: bool,
        edited_fields: Option<Vec<rune_theme_codenomad::palettes::ColorField>>,
    ) -> Option<String> {
        if !self.palette_ready() || self.backend.is_none() {
            return None;
        }
        let trimmed: String = name
            .trim()
            .chars()
            .take(palettes::MAX_PRESET_NAME_LEN)
            .collect();
        if trimmed.is_empty() {
            return None;
        }
        let existing = preset_id.as_ref().is_some_and(|existing_id| {
            self.saved(Owner::State).is_some_and(|state| {
                palettes::normalize_presets(state)
                    .iter()
                    .any(|p| p.id == *existing_id)
            })
        });
        if !existing && self.preset_count() >= palettes::MAX_PRESETS {
            return None;
        }
        if preset_id.is_some() && !existing && !allow_new_id {
            return None;
        }
        let id = match preset_id {
            Some(id) => id,
            None => codenomad_client::http::client_id().ok()?,
        };
        let mutation = self.wrap_palette_mutation(palettes::PaletteOp::SavePreset {
            preset_id: id.clone(),
            name: trimmed,
            dark,
            colors,
            allow_new: allow_new_id,
            edited_fields,
        });
        self.state.stage_palette_mutation(mutation);
        Some(id)
    }

    pub(in crate::settings) fn delete_palette_preset(&mut self, preset_id: &str) -> bool {
        if !self.palette_ready() || self.backend.is_none() {
            return false;
        }
        let Some(state) = self.saved(Owner::State) else {
            return false;
        };
        if !palettes::normalize_presets(state)
            .iter()
            .any(|p| p.id == preset_id)
        {
            return false;
        }
        let mutation = self.wrap_palette_mutation(palettes::PaletteOp::DeletePreset {
            preset_id: preset_id.to_owned(),
        });
        self.state.stage_palette_mutation(mutation);
        true
    }

    pub fn palette_ready(&self) -> bool {
        self.mode_ready()
            && (self.config.snapshot.is_some()
                || self.config.read_failed()
                || self.state.snapshot.as_ref().is_some_and(|state| {
                    state["appearancePreferences"]["mode"].is_string()
                        || state.get("theme").is_some()
                        || state.get("colorScheme").is_some()
                }))
            && self.state.requested(Choice::Mode).is_none()
    }

    #[cfg(test)]
    pub fn palette_display(&self, dark: bool) -> Option<&'static Palette> {
        (!self.state.choice_failed(Choice::Palette(dark)))
            .then(|| self.state.requested(Choice::Palette(dark)))
            .flatten()
            .and_then(|id| built_in().iter().find(|p| p.dark == dark && p.id == id))
            .or_else(|| self.palette(dark))
    }
}
