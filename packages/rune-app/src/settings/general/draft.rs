//! Palette draft state machine, preview synchronization, and persistence actions for Settings -> General.
use super::{Controls, PendingDiscard, SavedTarget, clamp_preset_name, wake_all};
use crate::settings::{
    Preferences,
    palettes::{self, PaletteOption},
};
use rune::TextEdit;
use rune_theme_codenomad::palettes::{ColorField, ColorSchemeColors};
use std::cell::RefCell;

impl Controls {
    pub(in crate::settings) fn commit_palette(
        &self,
        shared: &RefCell<Preferences>,
        system_dark: bool,
    ) {
        let mut prefs = shared.borrow_mut();
        let dark = prefs.dark(system_dark);
        self.settle_and_sync(&mut prefs, dark);
        if self.draft.borrow().dirty && !prefs.has_palette_preview() {
            let (draft_dark, creating, editing_key, colors) = {
                let draft = self.draft.borrow();
                (
                    draft.dark,
                    draft.creating,
                    draft.editing_key.clone(),
                    draft.colors.clone(),
                )
            };
            let builtin_id = (!creating)
                .then(|| {
                    if editing_key == "builtin:custom" {
                        Some("custom")
                    } else {
                        prefs
                            .palette_options(draft_dark)
                            .into_iter()
                            .find(|candidate| candidate.key == editing_key)
                            .and_then(|candidate| candidate.builtin_id)
                    }
                })
                .flatten();
            prefs.set_palette_preview(Some((draft_dark, builtin_id, colors)));
            wake_all(&prefs);
        }
        let Some(key) = self.palette_choice.take() else {
            return;
        };
        let active_dark = {
            let draft = self.draft.borrow();
            if draft.dirty || draft.awaiting_save.is_some() {
                draft.dark
            } else {
                dark
            }
        };
        let options = prefs.palette_options(active_dark);
        let Some(option) = options.iter().find(|candidate| candidate.key == key) else {
            return;
        };
        if self.draft.borrow().dirty {
            if self.draft.borrow().editing_key != option.key {
                self.draft.borrow_mut().pending_discard = Some(PendingDiscard::Palette {
                    dark: active_dark,
                    key,
                });
            }
            return;
        }
        if self.draft.borrow().editing_key == option.key {
            return;
        }
        self.apply_option_selection(&mut prefs, option);
    }

    pub(in crate::settings) fn settle_save(&self, prefs: &mut Preferences) -> bool {
        let mut draft = self.draft.borrow_mut();
        let mut settled = false;
        let epoch = prefs.binding_epoch();
        if draft.binding_epoch != epoch {
            draft.binding_epoch = epoch;
            draft.dirty = false;
            draft.edited_fields.clear();
            draft.creating = false;
            draft.pending_create_id = None;
            draft.active_swatch = None;
            draft.local_error = false;
            draft.pending_delete = None;
            draft.pending_discard = None;
            draft.awaiting_save = None;
            prefs.set_palette_preview(None);
            settled = true;
        }
        if let Some(target) = draft.awaiting_save.clone()
            && !prefs.palette_saving()
        {
            draft.awaiting_save = None;
            settled = true;
            if !prefs.palette_save_failed() {
                draft.dirty = false;
                draft.edited_fields.clear();
                draft.creating = false;
                draft.pending_create_id = None;
                draft.active_swatch = None;
                draft.local_error = false;
                prefs.set_palette_preview(None);
                match target {
                    SavedTarget::Preset { key, name } => {
                        draft.editing_key = key;
                        draft.source_name = name;
                    }
                    SavedTarget::Reset {
                        key,
                        default_colors,
                    } => {
                        draft.editing_key = key;
                        draft.colors = *default_colors;
                    }
                    SavedTarget::Select {
                        key,
                        name,
                        dark,
                        colors,
                    } => {
                        draft.editing_key = key;
                        draft.source_name = name;
                        draft.dark = dark;
                        draft.colors = *colors;
                    }
                    SavedTarget::BuiltInOrCustom | SavedTarget::Mode | SavedTarget::Delete => {}
                }
            }
        }
        if let Some(PendingDiscard::Palette { dark, ref key }) = draft.pending_discard
            && (!draft.dirty
                || draft.dark != dark
                || !prefs.palette_options(dark).iter().any(|o| &o.key == key))
        {
            draft.pending_discard = None;
            settled = true;
        } else if let Some(PendingDiscard::Mode(mode)) = draft.pending_discard
            && (!draft.dirty || !prefs.mode_ready() || prefs.mode_display() == mode)
        {
            draft.pending_discard = None;
            settled = true;
        }
        settled
    }

    fn settle_and_sync(&self, prefs: &mut Preferences, dark: bool) {
        self.settle_save(prefs);
        let mut draft = self.draft.borrow_mut();
        if draft.dirty || draft.awaiting_save.is_some() || prefs.palette_saving() {
            return;
        }
        let Some(active) = prefs.palette_slot(dark) else {
            return;
        };
        let options = prefs.palette_options(dark);
        let Some(option) = options.iter().find(|candidate| candidate.key == active.key) else {
            return;
        };
        let target_changed = draft.editing_key != option.key || draft.dark != option.dark;
        if target_changed || draft.colors != option.colors || draft.source_name != option.name {
            draft.editing_key = option.key.clone();
            draft.source_name = option.name.clone();
            draft.dark = option.dark;
            draft.colors = option.colors.clone();
            if target_changed {
                draft.active_swatch = None;
            }
        }
    }

    pub(super) fn apply_option_selection(&self, prefs: &mut Preferences, option: &PaletteOption) {
        let was_dirty = self.draft.borrow().dirty;
        if !prefs.select_palette_option(option, was_dirty) {
            return;
        }
        if prefs.palette_saving() {
            let mut draft = self.draft.borrow_mut();
            draft.binding_epoch = prefs.binding_epoch();
            draft.local_error = false;
            draft.awaiting_save = Some(SavedTarget::Select {
                key: option.key.clone(),
                name: option.name.clone(),
                dark: option.dark,
                colors: Box::new(option.colors.clone()),
            });
            wake_all(prefs);
            return;
        }
        let mut draft = self.draft.borrow_mut();
        draft.editing_key = option.key.clone();
        draft.source_name = option.name.clone();
        draft.dark = option.dark;
        draft.colors = option.colors.clone();
        draft.creating = false;
        draft.dirty = false;
        draft.edited_fields.clear();
        draft.pending_create_id = None;
        draft.active_swatch = None;
        draft.local_error = false;
        draft.awaiting_save = None;
        prefs.set_palette_preview(None);
        prefs.clear_palette_save_failed();
        wake_all(prefs);
    }

    fn sync_preview(&self, prefs: &mut Preferences, option: Option<&PaletteOption>) {
        let draft = self.draft.borrow();
        if draft.dirty {
            let builtin_id = (!draft.creating)
                .then(|| option.and_then(|opt| opt.builtin_id))
                .flatten();
            prefs.set_palette_preview(Some((draft.dark, builtin_id, draft.colors.clone())));
        } else {
            prefs.set_palette_preview(None);
        }
        wake_all(prefs);
    }

    pub(super) fn update_swatch_color(
        &self,
        prefs: &mut Preferences,
        option: &PaletteOption,
        field: ColorField,
        hex: &str,
    ) {
        let Some(next_colors) = self.draft.borrow().colors.with(field, hex) else {
            return;
        };
        {
            let mut draft = self.draft.borrow_mut();
            draft.editing_key = option.key.clone();
            draft.source_name = option.name.clone();
            draft.dark = option.dark;
            draft.colors = next_colors;
            if !draft.edited_fields.contains(&field) {
                draft.edited_fields.push(field);
            }
            draft.dirty = true;
            draft.local_error = false;
        }
        prefs.clear_palette_save_failed();
        self.sync_preview(prefs, Some(option));
    }

    pub(super) fn start_new_preset(&mut self, prefs: &mut Preferences) {
        let existing = prefs.preset_names();
        let suggested = {
            let mut draft = self.draft.borrow_mut();
            let suggested = palettes::next_preset_name(&draft.source_name, &existing);
            draft.creating = true;
            draft.dirty = true;
            draft.pending_create_id = None;
            draft.local_error = false;
            suggested
        };
        self.name_input = TextEdit::new(&suggested);
        prefs.clear_palette_save_failed();
    }

    pub(super) fn save_draft(&mut self, prefs: &mut Preferences, _dark: bool) {
        let (
            editing_key,
            creating,
            dirty,
            draft_dark,
            colors,
            edited_fields,
            source_name,
            pending_create_id,
        ) = {
            let draft = self.draft.borrow();
            (
                draft.editing_key.clone(),
                draft.creating,
                draft.dirty,
                draft.dark,
                draft.colors.clone(),
                draft.edited_fields.clone(),
                draft.source_name.clone(),
                draft.pending_create_id.clone(),
            )
        };
        let name_text = self.name_input.text.clone();
        if !dirty {
            return;
        }
        if creating {
            let name = name_text.trim().to_owned();
            if name.is_empty() {
                return;
            }
            if let Some(saved_id) =
                prefs.save_palette_preset(&name, draft_dark, colors, pending_create_id, true)
            {
                let mut draft = self.draft.borrow_mut();
                draft.local_error = false;
                draft.pending_create_id = Some(saved_id.clone());
                draft.awaiting_save = Some(SavedTarget::Preset {
                    key: format!("preset:{saved_id}"),
                    name,
                });
                wake_all(prefs);
            } else {
                self.draft.borrow_mut().local_error = true;
            }
            return;
        }
        let options = prefs.palette_options(draft_dark);
        let Some(option) = options
            .iter()
            .find(|candidate| candidate.key == editing_key)
        else {
            if editing_key == "builtin:custom" {
                if prefs.save_palette_override("custom", draft_dark, colors) {
                    let mut draft = self.draft.borrow_mut();
                    draft.local_error = false;
                    draft.awaiting_save = Some(SavedTarget::BuiltInOrCustom);
                    wake_all(prefs);
                } else {
                    self.draft.borrow_mut().local_error = true;
                }
                return;
            }
            if editing_key.starts_with("preset:") {
                // The preset disappeared externally; offer explicit creation as a new preset.
                let suggested = clamp_preset_name(TextEdit::new(&source_name));
                self.name_input = suggested;
                let mut draft = self.draft.borrow_mut();
                draft.creating = true;
                draft.pending_create_id = None;
                draft.local_error = true;
                wake_all(prefs);
            }
            return;
        };
        if let Some(id) = option.builtin_id {
            let saved = if id == "custom" {
                let colors = palettes::merge_edited_colors(&option.colors, &colors, &edited_fields);
                prefs.save_palette_override(id, option.dark, colors)
            } else {
                prefs.save_palette_override_fields(id, option.dark, colors, Some(edited_fields))
            };
            if saved {
                let mut draft = self.draft.borrow_mut();
                draft.local_error = false;
                draft.awaiting_save = Some(SavedTarget::BuiltInOrCustom);
                wake_all(prefs);
            } else {
                self.draft.borrow_mut().local_error = true;
            }
            return;
        }
        let name = if option.preset_id.is_some() {
            option.name.clone()
        } else {
            palettes::next_preset_name(&source_name, &prefs.preset_names())
        };
        if name.is_empty() {
            return;
        }
        if let Some(saved_id) = prefs.save_palette_preset_fields(
            &name,
            draft_dark,
            colors,
            option.preset_id.clone(),
            false,
            Some(edited_fields),
        ) {
            let mut draft = self.draft.borrow_mut();
            draft.local_error = false;
            draft.awaiting_save = Some(SavedTarget::Preset {
                key: format!("preset:{saved_id}"),
                name,
            });
            wake_all(prefs);
        } else {
            self.draft.borrow_mut().local_error = true;
        }
    }

    pub(super) fn reset_builtin(&self, prefs: &mut Preferences, _dark: bool) {
        let (editing_key, draft_dark) = {
            let draft = self.draft.borrow();
            (draft.editing_key.clone(), draft.dark)
        };
        let options = prefs.palette_options(draft_dark);
        let Some(option) = options
            .iter()
            .find(|candidate| candidate.key == editing_key)
        else {
            if editing_key == "builtin:custom" {
                if prefs.reset_palette_override("custom", draft_dark) {
                    let mut draft = self.draft.borrow_mut();
                    draft.local_error = false;
                    draft.awaiting_save = Some(SavedTarget::Reset {
                        key: editing_key,
                        default_colors: Box::new(ColorSchemeColors::default_custom()),
                    });
                    wake_all(prefs);
                } else {
                    self.draft.borrow_mut().local_error = true;
                }
            }
            return;
        };
        let Some(id) = option.builtin_id else {
            return;
        };
        if prefs.reset_palette_override(id, option.dark) {
            let mut draft = self.draft.borrow_mut();
            draft.local_error = false;
            draft.awaiting_save = Some(SavedTarget::Reset {
                key: option.key.clone(),
                default_colors: Box::new(option.original_colors.clone()),
            });
            wake_all(prefs);
        } else {
            self.draft.borrow_mut().local_error = true;
        }
    }

    pub(super) fn confirm_delete_preset(&self, prefs: &mut Preferences) {
        let Some((preset_id, _)) = self.draft.borrow_mut().pending_delete.take() else {
            return;
        };
        if prefs.delete_palette_preset(&preset_id) {
            let mut draft = self.draft.borrow_mut();
            draft.local_error = false;
            draft.awaiting_save = Some(SavedTarget::Delete);
            wake_all(prefs);
        } else {
            self.draft.borrow_mut().local_error = true;
        }
    }

    pub(super) fn step_target(
        &self,
        prefs: &Preferences,
        dark: bool,
        step: isize,
    ) -> Option<PaletteOption> {
        let options = prefs.palette_options(dark);
        let current_key = self.draft.borrow().editing_key.clone();
        options
            .iter()
            .position(|option| option.key == current_key)
            .and_then(|index| index.checked_add_signed(step))
            .and_then(|index| options.get(index))
            .cloned()
    }

    pub(super) fn step_palette(&self, prefs: &mut Preferences, dark: bool, step: isize) {
        if let Some(option) = self.step_target(prefs, dark, step) {
            self.apply_option_selection(prefs, &option);
        }
    }
}
