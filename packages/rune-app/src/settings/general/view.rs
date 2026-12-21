//! Language and appearance section view rendering for Settings -> General.
use super::{ActiveSwatch, Controls, PendingDiscard, Picker, clamp_preset_name};
use crate::{
    settings::{
        Preferences, contrast,
        palettes::{self, PaletteOption},
    },
    strings::t,
};
use rune::{El, TextEdit, col};
use rune_theme_codenomad::{
    catalogue::LANGUAGE_NAMES,
    layout::{self, Layout},
    palettes::{ColorField, ColorSchemeColors},
    settings::{self as chrome, palette as palette_ui},
};
use std::{cell::RefCell, rc::Rc};

const MODES: [(&str, &str); 3] = [
    ("system", "settings.appearance.palette.auto"),
    (
        "dark",
        "settings.appearance.colorScheme.custom.appearance.dark",
    ),
    (
        "light",
        "settings.appearance.colorScheme.custom.appearance.light",
    ),
];

fn unique_picker_pairs(options: &[PaletteOption]) -> Vec<(String, String)> {
    let mut used: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut out = Vec::with_capacity(options.len());
    for option in options {
        let label = if used.insert(option.name.clone()) {
            option.name.clone()
        } else {
            let mut suffix = 2usize;
            let mut candidate = format!("{} ({})", option.name, suffix);
            while !used.insert(candidate.clone()) {
                suffix += 1;
                candidate = format!("{} ({})", option.name, suffix);
            }
            candidate
        };
        out.push((label, option.key.clone()));
    }
    out
}

impl Controls {
    #[allow(clippy::too_many_arguments)]
    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    pub(in crate::settings) fn view<S: 'static>(
        &self,
        shared: &Rc<RefCell<Preferences>>,
        system_dark: bool,
        system_more: bool,
        workbench_width: f32,
        actions_width: f32,
        coarse: bool,
        layers: &mut Vec<El>,
        access: fn(&mut S) -> &mut Self,
    ) -> El {
        self.view_in(
            shared,
            system_dark,
            system_more,
            workbench_width,
            actions_width,
            coarse,
            layers,
            None,
            access,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::settings) fn view_in<S: 'static>(
        &self,
        shared: &Rc<RefCell<Preferences>>,
        system_dark: bool,
        system_more: bool,
        workbench_width: f32,
        actions_width: f32,
        coarse: bool,
        layers: &mut Vec<El>,
        anchor_bounds: Option<&str>,
        access: fn(&mut S) -> &mut Self,
    ) -> El {
        let prefs = shared.borrow();
        let locale = prefs
            .locale_display()
            .unwrap_or_else(crate::strings::locale);
        let language = t("folderSelection.language.ariaLabel");
        let labels: Vec<_> = LANGUAGE_NAMES.iter().map(|(_, label)| *label).collect();
        let locale_shared = shared.clone();
        let language_picker = self.select(
            Picker::Locale,
            language,
            &labels,
            LANGUAGE_NAMES
                .iter()
                .find(|(id, _)| *id == locale)
                .map(|(_, label)| *label),
            !prefs.can_select_locale(),
            layers,
            anchor_bounds,
            access,
            move |_, value| {
                if let Some((id, _)) = LANGUAGE_NAMES.iter().find(|(_, label)| *label == value) {
                    locale_shared.borrow_mut().select_locale(id);
                }
            },
        );
        let saving = self.busy(&prefs);
        let mode = t("settings.appearance.palette.mode");
        let mode_shared = shared.clone();
        let segments = chrome::theme_segments(
            "theme-mode",
            mode,
            &MODES.map(|(_, label)| t(label)),
            MODES.iter().position(|(id, _)| *id == prefs.mode_display()),
            !prefs.mode_ready() || saving,
            move |s: &mut S, i| {
                let Some((mode, _)) = MODES.get(i) else {
                    return;
                };
                let controls = access(s);
                let mut prefs = mode_shared.borrow_mut();
                if prefs.mode_display() == *mode {
                    return;
                }
                if controls.draft.borrow().dirty {
                    controls.draft.borrow_mut().pending_discard = Some(PendingDiscard::Mode(mode));
                } else {
                    prefs.set_mode(mode);
                }
            },
        );
        let draft = self.draft.borrow();
        let dark = if draft.dirty || draft.awaiting_save.is_some() {
            draft.dark
        } else {
            layout::dark()
        };
        let options = prefs.palette_options(dark);
        let found_option = options
            .iter()
            .find(|option| option.key == draft.editing_key)
            .cloned();
        let missing_legacy_custom = draft.dirty
            && !draft.creating
            && draft.editing_key == "builtin:custom"
            && found_option.is_none();
        let missing_target = draft.dirty
            && !draft.creating
            && draft.editing_key.starts_with("preset:")
            && found_option.is_none();
        let editing_option = found_option.or_else(|| {
            if missing_legacy_custom {
                Some(PaletteOption {
                    key: "builtin:custom".to_owned(),
                    builtin_id: Some("custom"),
                    preset_id: None,
                    name: t("settings.appearance.palette.saved").to_owned(),
                    dark: draft.dark,
                    colors: draft.colors.clone(),
                    original_colors: ColorSchemeColors::default_custom(),
                })
            } else if missing_target || (draft.dirty && draft.creating) {
                Some(PaletteOption {
                    key: draft.editing_key.clone(),
                    builtin_id: None,
                    preset_id: None,
                    name: draft.source_name.clone(),
                    dark: draft.dark,
                    colors: draft.colors.clone(),
                    original_colors: draft.colors.clone(),
                })
            } else {
                options.first().cloned()
            }
        });
        let option_pairs = unique_picker_pairs(&options);
        let option_labels: Vec<&str> = option_pairs
            .iter()
            .map(|(label, _)| label.as_str())
            .collect();
        let current_label = editing_option.as_ref().and_then(|opt| {
            option_pairs
                .iter()
                .find(|(_, key)| *key == opt.key)
                .map(|(label, _)| label.as_str())
                .or_else(|| {
                    (missing_target || missing_legacy_custom || draft.creating)
                        .then_some(opt.name.as_str())
                })
        });
        let choose_pairs = option_pairs.clone();
        let palette_title = t("settings.appearance.colorScheme.title");
        let palette_picker = self.select(
            Picker::Palette(dark),
            palette_title,
            &option_labels,
            current_label,
            !prefs.palette_ready() || saving,
            layers,
            anchor_bounds,
            access,
            move |s, value| {
                if let Some((_, key)) = choose_pairs.iter().find(|(label, _)| label == value) {
                    access(s).palette_choice.set(Some(key.clone()));
                }
            },
        );

        let stacked = palette_ui::workbench_stacked(workbench_width, actions_width, coarse);
        let saved_builtin_override = editing_option.as_ref().is_some_and(|option| {
            let has_saved = option
                .builtin_id
                .is_some_and(|id| id != "custom" && prefs.has_saved_override(id));
            palettes::option_has_override(option, has_saved)
        });
        let display_colors = if draft.dirty {
            draft.colors.clone()
        } else {
            editing_option
                .as_ref()
                .map_or_else(|| draft.colors.clone(), |opt| opt.colors.clone())
        };
        let swatches = editing_option.as_ref().map(|option| {
            let option_key = option.key.clone();
            let items: Vec<palette_ui::SwatchItem<'_>> = ColorField::ALL
                .into_iter()
                .map(|field| {
                    let hex = display_colors.get(field);
                    let label = t(field.label_key());
                    palette_ui::SwatchItem {
                        key: field.key(),
                        hex,
                        label,
                        accessible_label: format!("{} · {} · {}", option.name, label, hex),
                        selected: draft.active_swatch.as_ref().is_some_and(|swatch| {
                            swatch.field == field && swatch.dark == dark && swatch.key == option_key
                        }),
                        disabled: !prefs.palette_ready() || saving,
                    }
                })
                .collect();
            let colors_for_pick = display_colors.clone();
            palette_ui::swatch_strip(&items, stacked, coarse, move |s: &mut S, index| {
                if let Some(&field) = ColorField::ALL.get(index) {
                    let controls = access(s);
                    let next_hex = {
                        let mut draft = controls.draft.borrow_mut();
                        let same = draft.active_swatch.as_ref().is_some_and(|swatch| {
                            swatch.field == field && swatch.dark == dark && swatch.key == option_key
                        });
                        if same {
                            draft.active_swatch = None;
                            None
                        } else {
                            let hex = if draft.dirty {
                                draft.colors.get(field).to_owned()
                            } else {
                                colors_for_pick.get(field).to_owned()
                            };
                            draft.active_swatch = Some(ActiveSwatch {
                                field,
                                dark,
                                key: option_key.clone(),
                            });
                            Some(hex)
                        }
                    };
                    if let Some(hex) = next_hex {
                        controls.hex_input = TextEdit::new(&hex);
                    }
                }
            })
        });

        let mut action_buttons = Vec::new();
        if let Some(option) = editing_option.as_ref()
            && let Some(preset_id) = &option.preset_id
        {
            let preset_id = preset_id.clone();
            let preset_name = option.name.clone();
            action_buttons.push(
                chrome::secondary_action(
                    t("settings.appearance.colorScheme.custom.delete"),
                    draft.creating || saving,
                    move |s: &mut S| {
                        access(s).draft.borrow_mut().pending_delete =
                            Some((preset_id.clone(), preset_name.clone()));
                    },
                )
                .key("palette-delete"),
            );
        }
        if saved_builtin_override {
            let reset_shared = shared.clone();
            action_buttons.push(
                chrome::secondary_action(
                    t("settings.appearance.colorScheme.custom.reset"),
                    draft.creating || saving,
                    move |s: &mut S| {
                        access(s).reset_builtin(&mut reset_shared.borrow_mut(), dark);
                    },
                )
                .key("palette-reset"),
            );
        }
        if !draft.creating {
            let new_shared = shared.clone();
            action_buttons.push(
                chrome::secondary_action(
                    t("settings.appearance.colorScheme.custom.new"),
                    !prefs.palette_ready() || saving,
                    move |s: &mut S| {
                        access(s).start_new_preset(&mut new_shared.borrow_mut());
                    },
                )
                .key("palette-new"),
            );
        }
        if draft.dirty {
            let save_disabled = saving
                || !prefs.palette_ready()
                || (draft.creating && self.name_input.text.trim().is_empty());
            let save_shared = shared.clone();
            action_buttons.push(
                chrome::primary_action(
                    t("settings.appearance.colorScheme.custom.save"),
                    save_disabled,
                    move |s: &mut S| {
                        access(s).save_draft(&mut save_shared.borrow_mut(), dark);
                    },
                )
                .key("palette-save"),
            );
        }

        let workbench = palette_ui::workbench(
            palette_picker,
            swatches.or_else(|| Some(rune::el())),
            palette_ui::action_bar(action_buttons, stacked),
            stacked,
        );
        let name_editor = draft.creating.then(|| {
            palette_ui::name_editor(
                t("settings.appearance.colorScheme.custom.name"),
                &self.name_input,
                saving,
                move |s: &mut S| &mut access(s).name_input,
                move |s: &mut S| {
                    let controls = access(s);
                    let edit = std::mem::take(&mut controls.name_input);
                    controls.name_input = clamp_preset_name(edit);
                },
            )
        });
        let error =
            (missing_target || draft.local_error || prefs.palette_save_failed()).then(|| {
                rune_theme_codenomad::feedback::inline_error(t(
                    "settings.appearance.colorScheme.custom.saveError",
                ))
            });

        self.push_overlays(
            &draft,
            &prefs,
            shared,
            dark,
            saving,
            &options,
            editing_option.as_ref(),
            &display_colors,
            layers,
            access,
        );
        drop(draft);

        let key_shared = shared.clone();
        let contrast_shared = shared.clone();
        col()
            .key("general-appearance")
            .full_width()
            .on_key(move |s: &mut S, event, tx| {
                if event.mods != rune::Mods::default() || access(s).picker.get().is_some() {
                    return false;
                }
                if event.key == rune::Key::Enter && !tx.key_repeat() {
                    match tx.focused() {
                        Some("locale-trigger") if key_shared.borrow().can_select_locale() => {
                            access(s).toggle_picker(Picker::Locale);
                            return true;
                        }
                        Some("palette-trigger")
                            if key_shared.borrow().palette_ready()
                                && !access(s).busy(&key_shared.borrow()) =>
                        {
                            access(s).toggle_picker(Picker::Palette(dark));
                            return true;
                        }
                        _ => {}
                    }
                }
                if tx.focused() != Some("palette-trigger") {
                    return false;
                }
                let step = match event.key {
                    rune::Key::Up => -1,
                    rune::Key::Down => 1,
                    _ => return false,
                };
                let controls = access(s);
                let mut prefs = key_shared.borrow_mut();
                if (prefs.dark(system_dark) == dark || controls.dirty()) && !controls.busy(&prefs) {
                    if controls.dirty() {
                        if let Some(option) = controls.step_target(&prefs, dark, step) {
                            controls.draft.borrow_mut().pending_discard =
                                Some(PendingDiscard::Palette {
                                    dark,
                                    key: option.key,
                                });
                        }
                    } else {
                        controls.step_palette(&mut prefs, dark, step);
                    }
                }
                true
            })
            .child(chrome::card(chrome::language_row(
                language,
                language_picker,
            )))
            .child(chrome::card(chrome::color_scheme(
                palette_title,
                mode,
                segments,
                contrast::view(
                    &prefs,
                    system_more,
                    self.contrast_help,
                    move |s: &mut S| {
                        let controls = access(s);
                        controls.contrast_help = !controls.contrast_help;
                    },
                    move |_: &mut S, value| contrast_shared.borrow_mut().set_contrast(value),
                ),
                workbench,
                name_editor,
                error,
            )))
            .child(self.font_controls.view(shared, &prefs, move |s: &mut S| {
                &mut access(s).font_controls
            }))
    }
}
