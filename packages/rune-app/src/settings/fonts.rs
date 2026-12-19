use super::Preferences;
use crate::strings::t;
use rune::{El, TextEdit};
use rune_theme_codenomad::{form_controls, layout, settings as chrome};
use std::{cell::RefCell, rc::Rc};

pub(in crate::settings) const MAX_FONT_FAMILY_LEN: usize = 256;

pub(in crate::settings) fn normalize_font_family(raw: &str) -> Option<String> {
    let mut parts = Vec::new();
    for segment in raw.split(',') {
        let cleaned: String = segment
            .chars()
            .filter(|&c| !c.is_control() && c != '"' && c != '\'' && c != '\\')
            .collect();
        let trimmed = cleaned.trim();
        if !trimmed.is_empty() {
            parts.push(trimmed.to_owned());
        }
    }
    if parts.is_empty() {
        return None;
    }
    let joined = parts.join(", ");
    let clamped: String = joined.chars().take(MAX_FONT_FAMILY_LEN).collect();
    let trimmed = clamped.trim_matches(|c: char| c == ',' || c.is_whitespace());
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

pub(in crate::settings) fn resolved_font_families(
    ui: Option<&str>,
    mono: Option<&str>,
) -> (String, String) {
    let (default_sans, default_mono) = layout::font_families();
    let sans = ui.and_then(normalize_font_family).map_or_else(
        || default_sans.to_owned(),
        |c| format!("{c}, {default_sans}"),
    );
    let mono = mono.and_then(normalize_font_family).map_or_else(
        || default_mono.to_owned(),
        |c| format!("{c}, {default_mono}"),
    );
    (sans, mono)
}

fn clamp_input(mut edit: TextEdit) -> TextEdit {
    if edit.text.chars().count() > MAX_FONT_FAMILY_LEN {
        let clamped: String = edit.text.chars().take(MAX_FONT_FAMILY_LEN).collect();
        edit = TextEdit::new(&clamped);
    }
    edit
}

#[derive(Default)]
pub(super) struct Controls {
    ui_input: TextEdit,
    mono_input: TextEdit,
    help_open: bool,
    binding_epoch: u64,
    initialized: bool,
    synced_ui: Option<String>,
    synced_mono: Option<String>,
    dirty: bool,
}

impl Controls {
    pub(super) fn close(&mut self) {
        self.help_open = false;
        self.dirty = false;
        self.initialized = false;
    }

    pub(super) fn sync(&mut self, prefs: &Preferences) -> bool {
        let saved_ui = prefs.ui_font_family();
        let saved_mono = prefs.mono_font_family();
        let epoch = prefs.binding_epoch();
        if !self.initialized
            || self.binding_epoch != epoch
            || (!self.dirty
                && !prefs.fonts_failed()
                && (self.synced_ui != saved_ui || self.synced_mono != saved_mono))
        {
            self.initialized = true;
            self.binding_epoch = epoch;
            self.ui_input = TextEdit::new(saved_ui.as_deref().unwrap_or(""));
            self.mono_input = TextEdit::new(saved_mono.as_deref().unwrap_or(""));
            self.synced_ui = saved_ui;
            self.synced_mono = saved_mono;
            self.dirty = false;
            return true;
        }
        false
    }

    fn update_dirty(&mut self) {
        self.dirty = normalize_font_family(&self.ui_input.text) != self.synced_ui
            || normalize_font_family(&self.mono_input.text) != self.synced_mono;
    }

    fn save(&mut self, prefs: &mut Preferences) {
        if !prefs.locale_ready() || !prefs.can_retry() {
            return;
        }
        let ui = normalize_font_family(&self.ui_input.text);
        let mono = normalize_font_family(&self.mono_input.text);
        self.ui_input = TextEdit::new(ui.as_deref().unwrap_or(""));
        self.mono_input = TextEdit::new(mono.as_deref().unwrap_or(""));
        self.synced_ui = ui.clone();
        self.synced_mono = mono.clone();
        self.dirty = false;
        prefs.set_ui_font_family(ui);
        prefs.set_mono_font_family(mono);
    }

    fn reset(&mut self, prefs: &mut Preferences) {
        if !prefs.locale_ready() || !prefs.can_retry() {
            return;
        }
        self.ui_input = TextEdit::new("");
        self.mono_input = TextEdit::new("");
        self.synced_ui = None;
        self.synced_mono = None;
        self.dirty = false;
        prefs.set_ui_font_family(None);
        prefs.set_mono_font_family(None);
    }

    pub(super) fn view<S: 'static>(
        &self,
        shared: &Rc<RefCell<Preferences>>,
        prefs: &Preferences,
        access: impl Fn(&mut S) -> &mut Self + Copy + 'static,
    ) -> El {
        let disabled = !prefs.locale_ready() || !prefs.can_retry();
        let saved_ui = prefs.ui_font_family();
        let saved_mono = prefs.mono_font_family();
        let draft_ui = normalize_font_family(&self.ui_input.text);
        let draft_mono = normalize_font_family(&self.mono_input.text);
        let changed = draft_ui != saved_ui || draft_mono != saved_mono;
        let has_custom = saved_ui.is_some()
            || saved_mono.is_some()
            || draft_ui.is_some()
            || draft_mono.is_some();

        let title = t("settings.appearance.fonts.title");
        let info = t("settings.appearance.fonts.info");
        let placeholder = t("settings.appearance.fonts.defaultPlaceholder");
        let ui_label = t("settings.appearance.fonts.ui");
        let mono_label = t("settings.appearance.fonts.mono");

        let submit_ui = shared.clone();
        let ui_field = form_controls::build_text_input(
            layout::hinted_literal_field(&self.ui_input, placeholder)
                .label(ui_label)
                .disabled(disabled)
                .on_edit(move |s: &mut S| &mut access(s).ui_input)
                .on_change(move |s: &mut S, _| {
                    let controls = access(s);
                    let edit = std::mem::take(&mut controls.ui_input);
                    controls.ui_input = clamp_input(edit);
                    controls.update_dirty();
                })
                .on_submit(move |s: &mut S, _| {
                    access(s).save(&mut submit_ui.borrow_mut());
                }),
        )
        .key("font-family-ui");

        let submit_mono = shared.clone();
        let mono_field = form_controls::build_text_input(
            layout::hinted_literal_field(&self.mono_input, placeholder)
                .label(mono_label)
                .disabled(disabled)
                .on_edit(move |s: &mut S| &mut access(s).mono_input)
                .on_change(move |s: &mut S, _| {
                    let controls = access(s);
                    let edit = std::mem::take(&mut controls.mono_input);
                    controls.mono_input = clamp_input(edit);
                    controls.update_dirty();
                })
                .on_submit(move |s: &mut S, _| {
                    access(s).save(&mut submit_mono.borrow_mut());
                }),
        )
        .key("font-family-mono");

        let mut buttons = Vec::new();
        if has_custom {
            let reset_shared = shared.clone();
            buttons.push(
                chrome::secondary_action(
                    t("settings.appearance.colorScheme.custom.reset"),
                    disabled,
                    move |s: &mut S| access(s).reset(&mut reset_shared.borrow_mut()),
                )
                .key("fonts-reset"),
            );
        }
        if changed {
            let save_shared = shared.clone();
            buttons.push(
                chrome::primary_action(
                    t("settings.appearance.colorScheme.custom.save"),
                    disabled,
                    move |s: &mut S| access(s).save(&mut save_shared.borrow_mut()),
                )
                .key("fonts-save"),
            );
        }
        let actions =
            (!buttons.is_empty()).then(|| chrome::trailing_action_row().children(buttons));

        chrome::card(chrome::fonts_card(
            title,
            info,
            self.help_open,
            move |s: &mut S| {
                let controls = access(s);
                controls.help_open = !controls.help_open;
            },
            chrome::field_row(ui_label, None, ui_field),
            chrome::field_row(mono_label, None, mono_field),
            actions,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_trims_control_chars_commas_and_length() {
        assert_eq!(normalize_font_family(""), None);
        assert_eq!(normalize_font_family("  , , , \n\t "), None);
        assert_eq!(
            normalize_font_family(" , \"JetBrains Mono, 'Noto Sans CJK TC'\\, \n"),
            Some("JetBrains Mono, Noto Sans CJK TC".into())
        );
        let long = "a".repeat(MAX_FONT_FAMILY_LEN + 20);
        assert_eq!(
            normalize_font_family(&long).unwrap().chars().count(),
            MAX_FONT_FAMILY_LEN
        );
    }

    #[test]
    fn resolved_families_prepend_custom_lists_before_theme_defaults() {
        let (default_sans, default_mono) = layout::font_families();
        assert_eq!(
            resolved_font_families(None, None),
            (default_sans.to_owned(), default_mono.to_owned())
        );
        assert_eq!(
            resolved_font_families(Some("Noto Sans CJK TC"), Some("JetBrains Mono")),
            (
                format!("Noto Sans CJK TC, {default_sans}"),
                format!("JetBrains Mono, {default_mono}"),
            )
        );
    }
}
