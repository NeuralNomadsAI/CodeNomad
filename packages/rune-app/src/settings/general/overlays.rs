//! Overlay layers (swatch color editor, confirmation dialogs, and pickers) for Settings -> General.
use super::{Controls, Draft, PendingDiscard, Picker, SavedTarget, wake_all};
use crate::{
    settings::{Preferences, palettes::PaletteOption},
    strings::t,
};
use rune::{El, TextEdit};
use rune_theme_codenomad::{
    palettes::{ColorSchemeColors, format_hex, normalize_hex},
    settings::{self as chrome, palette as palette_ui},
};
use std::{cell::RefCell, rc::Rc};

impl Controls {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn push_overlays<S: 'static>(
        &self,
        draft: &Draft,
        prefs: &Preferences,
        shared: &Rc<RefCell<Preferences>>,
        dark: bool,
        saving: bool,
        options: &[PaletteOption],
        editing_option: Option<&PaletteOption>,
        display_colors: &ColorSchemeColors,
        layers: &mut Vec<El>,
        access: fn(&mut S) -> &mut Self,
    ) {
        if let Some(ref swatch) = draft.active_swatch
            && let Some(option) = editing_option
            && swatch.dark == dark
            && swatch.key == option.key
        {
            let field = swatch.field;
            let hex = display_colors.get(field);
            let channels = display_colors.channels(field);
            let hex_shared = shared.clone();
            let chan_shared = shared.clone();
            let hex_opt = option.clone();
            let chan_opt = option.clone();
            layers.push(palette_ui::color_editor(
                t(field.label_key()),
                hex,
                channels,
                &self.hex_input,
                t("toastHistory.close"),
                move |s: &mut S| &mut access(s).hex_input,
                move |s: &mut S| {
                    let controls = access(s);
                    if let Some(hex) = normalize_hex(&controls.hex_input.text) {
                        controls.update_swatch_color(
                            &mut hex_shared.borrow_mut(),
                            &hex_opt,
                            field,
                            &hex,
                        );
                    }
                },
                move |s: &mut S, channel, value| {
                    let controls = access(s);
                    let mut next_channels = controls.draft.borrow().colors.channels(field);
                    next_channels[channel] = value;
                    let hex = format_hex(next_channels);
                    controls.hex_input = TextEdit::new(&hex);
                    controls.update_swatch_color(
                        &mut chan_shared.borrow_mut(),
                        &chan_opt,
                        field,
                        &hex,
                    );
                },
                move |s: &mut S| {
                    access(s).draft.borrow_mut().active_swatch = None;
                },
            ));
        }

        if let Some((_, ref name)) = draft.pending_delete {
            let delete_shared = shared.clone();
            let message =
                t("settings.appearance.colorScheme.custom.deleteConfirm").replace("{name}", name);
            layers.push(palette_ui::confirm_dialog(
                &message,
                t("settings.appearance.colorScheme.custom.delete"),
                t("alertDialog.actions.cancel"),
                move |s: &mut S, accept, _| {
                    let controls = access(s);
                    if accept {
                        controls.confirm_delete_preset(&mut delete_shared.borrow_mut());
                    } else {
                        controls.draft.borrow_mut().pending_delete = None;
                    }
                },
            ));
        } else if let Some(target) = draft.pending_discard.clone().filter(|target| {
            !saving
                && match target {
                    PendingDiscard::Mode(mode) => {
                        prefs.mode_ready() && prefs.mode_display() != *mode
                    }
                    PendingDiscard::Palette {
                        dark: slot_dark,
                        key,
                    } => {
                        *slot_dark == dark
                            && prefs.palette_ready()
                            && options.iter().any(|o| &o.key == key)
                    }
                }
        }) {
            let discard_shared = shared.clone();
            layers.push(palette_ui::confirm_dialog(
                t("settings.configFiles.confirmDiscard.message"),
                t("settings.configFiles.confirmDiscard.confirmLabel"),
                t("settings.configFiles.confirmDiscard.cancelLabel"),
                move |s: &mut S, accept, _| {
                    let controls = access(s);
                    controls.draft.borrow_mut().pending_discard = None;
                    if !accept {
                        return;
                    }
                    let mut prefs = discard_shared.borrow_mut();
                    if controls.busy(&prefs) {
                        return;
                    }
                    match &target {
                        PendingDiscard::Mode(mode) => {
                            if prefs.set_mode_confirmed(mode) {
                                let mut draft = controls.draft.borrow_mut();
                                draft.binding_epoch = prefs.binding_epoch();
                                draft.local_error = false;
                                draft.awaiting_save = Some(SavedTarget::Mode);
                                wake_all(&prefs);
                            }
                        }
                        PendingDiscard::Palette {
                            dark: slot_dark,
                            key,
                        } => {
                            if *slot_dark != dark || !prefs.palette_ready() {
                                return;
                            }
                            let options = prefs.palette_options(*slot_dark);
                            let Some(option) = options.iter().find(|o| &o.key == key) else {
                                return;
                            };
                            controls.apply_option_selection(&mut prefs, option);
                        }
                    }
                },
            ));
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn select<S: 'static>(
        &self,
        picker: Picker,
        label: &str,
        options: &[&str],
        current: Option<&str>,
        disabled: bool,
        layers: &mut Vec<El>,
        anchor_bounds: Option<&str>,
        access: fn(&mut S) -> &mut Self,
        choose: impl FnOnce(&mut S, &str) + Clone + 'static,
    ) -> El {
        if disabled && self.picker.get() == Some(picker) {
            self.picker.set(None);
        }
        // Pick callbacks run outside the scoped render.
        let locale = crate::strings::locale();
        let trigger = match picker {
            Picker::Locale => {
                let open = self.picker.get() == Some(picker);
                chrome::build_language_picker_in(
                    picker.key(),
                    label,
                    options,
                    current,
                    open,
                    disabled,
                    layers,
                    anchor_bounds,
                    move |s: &mut S| access(s).toggle_picker(picker),
                    move |s: &mut S| access(s).picker.set(None),
                    move |s: &mut S, value| {
                        if access(s).picker.get() == Some(picker) {
                            access(s).picker.set(None);
                            crate::strings::with_locale(locale, || choose.clone()(s, value));
                        }
                    },
                )
            }
            Picker::Palette(_) => {
                let control = chrome::palette_picker(picker.key(), label, options)
                    .current(current)
                    .disabled(disabled)
                    .open(self.picker.get() == Some(picker))
                    .anchor_bounds(anchor_bounds)
                    .on_toggle(move |s: &mut S| access(s).toggle_picker(picker))
                    .on_close(move |s: &mut S| access(s).picker.set(None))
                    .on_choose(move |s: &mut S, value, _| {
                        if access(s).picker.get() == Some(picker) {
                            access(s).picker.set(None);
                            crate::strings::with_locale(locale, || choose.clone()(s, value));
                        }
                    });
                chrome::build_picker(control, layers)
            }
        };
        // The browser mirror exposes the select trigger as a button without its native value.
        #[cfg(target_arch = "wasm32")]
        let trigger = trigger.description(current.unwrap_or(""));
        trigger
    }
}
