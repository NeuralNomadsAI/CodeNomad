use super::{Preferences, palettes::MAX_PRESET_NAME_LEN};
use rune::TextEdit;
use rune_theme_codenomad::palettes::{ColorField, ColorSchemeColors};
use std::cell::{Cell, RefCell};

mod draft;
mod overlays;
mod view;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Picker {
    Locale,
    Palette(bool),
}

impl Picker {
    fn key(self) -> &'static str {
        match self {
            Self::Locale => "locale",
            Self::Palette(_) => "palette",
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
enum PendingDiscard {
    Mode(&'static str),
    Palette { dark: bool, key: String },
}

#[derive(Clone, PartialEq, Eq)]
enum SavedTarget {
    BuiltInOrCustom,
    Preset {
        key: String,
        name: String,
    },
    Reset {
        key: String,
        default_colors: Box<ColorSchemeColors>,
    },
    Select {
        key: String,
        name: String,
        dark: bool,
        colors: Box<ColorSchemeColors>,
    },
    Mode,
    Delete,
}

#[derive(Clone, PartialEq, Eq)]
struct ActiveSwatch {
    field: ColorField,
    dark: bool,
    key: String,
}

#[derive(Default)]
struct Draft {
    binding_epoch: u64,
    editing_key: String,
    source_name: String,
    dark: bool,
    colors: ColorSchemeColors,
    edited_fields: Vec<ColorField>,
    creating: bool,
    dirty: bool,
    pending_create_id: Option<String>,
    active_swatch: Option<ActiveSwatch>,
    local_error: bool,
    pending_delete: Option<(String, String)>,
    pending_discard: Option<PendingDiscard>,
    awaiting_save: Option<SavedTarget>,
}

#[derive(Default)]
pub(super) struct Controls {
    picker: Cell<Option<Picker>>,
    palette_choice: Cell<Option<String>>,
    contrast_help: bool,
    pub(super) startup_help: bool,
    font_controls: super::fonts::Controls,
    name_input: TextEdit,
    hex_input: TextEdit,
    draft: RefCell<Draft>,
}

fn wake_all(prefs: &Preferences) {
    for wake in [&prefs.main_wake, &prefs.window_wake].into_iter().flatten() {
        wake();
    }
}

fn clamp_preset_name(mut edit: TextEdit) -> TextEdit {
    if edit.text.chars().count() > MAX_PRESET_NAME_LEN {
        let clamped: String = edit.text.chars().take(MAX_PRESET_NAME_LEN).collect();
        edit = TextEdit::new(&clamped);
    }
    edit
}

impl Controls {
    pub(super) fn close(&mut self) {
        self.picker.set(None);
        self.palette_choice.set(None);
        self.contrast_help = false;
        self.startup_help = false;
        self.font_controls.close();
        let draft = self.draft.get_mut();
        draft.active_swatch = None;
        draft.pending_delete = None;
        draft.pending_discard = None;
    }

    pub(in crate::settings) fn sync_fonts(&mut self, prefs: &Preferences) -> bool {
        self.font_controls.sync(prefs)
    }

    pub(super) fn dirty(&self) -> bool {
        self.draft.borrow().dirty
    }

    pub(super) fn busy(&self, prefs: &Preferences) -> bool {
        prefs.palette_saving() || self.draft.borrow().awaiting_save.is_some()
    }

    pub(super) fn discard_draft(&mut self, prefs: &mut Preferences) {
        let draft = self.draft.get_mut();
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
        prefs.clear_palette_save_failed();
    }

    pub(super) fn dismiss_overlay(&mut self) -> bool {
        let draft = self.draft.get_mut();
        if draft.pending_delete.take().is_some() {
            return true;
        }
        if draft.pending_discard.take().is_some() {
            return true;
        }
        if draft.active_swatch.take().is_some() {
            return true;
        }
        if self.picker.take().is_some() {
            return true;
        }
        false
    }

    pub(super) fn close_palette_on_slot_change(&self, dark: bool) {
        let mut draft = self.draft.borrow_mut();
        let active_dark = if draft.dirty || draft.awaiting_save.is_some() {
            draft.dark
        } else {
            dark
        };
        // Removing the kit modal returns focus to its trigger.
        if self.picker.get() == Some(Picker::Palette(!active_dark)) {
            self.picker.set(None);
        }
        if !draft.dirty
            && draft.awaiting_save.is_none()
            && draft
                .active_swatch
                .as_ref()
                .is_some_and(|swatch| swatch.dark != dark)
        {
            draft.active_swatch = None;
        }
    }

    #[cfg(any(target_arch = "wasm32", mobile, test))]
    pub(super) fn discard_palette(&self) {
        self.palette_choice.set(None);
    }

    fn toggle_picker(&self, picker: Picker) {
        self.picker
            .set((self.picker.get() != Some(picker)).then_some(picker));
    }
}
