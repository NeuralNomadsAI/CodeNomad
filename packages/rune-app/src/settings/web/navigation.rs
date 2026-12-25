use super::super::{
    Preferences,
    host_support::DeferredOpen,
    providers::Target,
    responsive::{Section, resolve_requested_section},
};
use super::{AfterPaletteSave, Panel, close::request_close_panel};
use crate::{State, strings::t};
use rune::El;

pub(in crate::settings) fn entry(s: &State, touch: bool, skip_tab: bool) -> El {
    rune_theme_codenomad::tabs::BarAction::Settings
        .disclosure(touch, t("settings.title"), s.settings.web.shown(), toggle)
        .tab_index(if skip_tab { -1 } else { 0 })
        .key("open-preferences")
}

fn toggle(s: &mut State) {
    if s.settings.web.shown() {
        let mut prefs = s.settings.shared.borrow_mut();
        request_close_panel(&mut s.settings.web, &mut prefs);
    } else {
        s.settings.web.deferred_open = None;
        open_panel(s);
    }
}

pub(in crate::settings) fn open(s: &mut State) {
    if s.settings.web.is_closing() {
        return;
    }
    s.settings.web.deferred_open = None;
    if s.settings.web.shown && s.settings.web.confirmation_or_close_blocked() {
        (s.wake)();
        return;
    }
    open_panel(s);
}

fn open_panel(s: &mut State) {
    s.shell.leave_project();
    super::super::tab_server::opened(s);
    let target = Target::capture(s);
    let opener = super::super::missions::opener_directory(s);
    #[cfg(mobile)]
    let seen_store = s.workspace.as_ref().and_then(|ui| ui.native_window_store());
    let mut prefs = s.settings.shared.borrow_mut();
    prefs.missions.capture_opener(opener, target.as_ref());
    prefs.provider_target = target;
    let was_shown = s.settings.web.shown;
    #[cfg(mobile)]
    {
        prefs.memory.bind_seen(seen_store);
        if !was_shown && prefs.backend.is_some() {
            prefs.refresh();
        }
    }
    s.settings.web.narrow.seed_width(s.window_size[0]);
    s.settings
        .web
        .narrow
        .seed_touch(compact_touch(s.shell.touch()));
    s.settings.web.narrow.close_picker();
    if !was_shown {
        s.settings.web.save_warning = false;
        #[cfg(not(target_arch = "wasm32"))]
        {
            s.settings.web.closing_drain = None;
        }
    }
    s.settings.web.shown = true;
    if s.settings.web.section != Section::General {
        s.settings.web.memory_deferred = false;
        prefs.show_memory(false);
    } else if s.settings.web.should_show_general_memory() {
        s.settings.web.memory_deferred = false;
        prefs.show_memory(true);
    } else if !was_shown {
        s.settings.web.memory_deferred = true;
    }
    prefs.show_sidecars(s.settings.web.section == Section::SideCars);
    if s.settings.web.section == Section::Notifications {
        s.settings.web.push.mark_dirty();
    }
    (s.wake)();
}

pub(super) fn compact_touch(touch: bool) -> bool {
    touch && cfg!(any(mobile, test))
}

impl Panel {
    pub(super) fn confirmation_or_close_blocked(&self) -> bool {
        self.is_closing()
            || self.confirm_config_close
            || self.confirm_palette_close
            || self.confirm_memory_close
            || self.save_warning
            || self.pending_section.is_some()
            || matches!(self.after_palette_save, Some((_, AfterPaletteSave::Close)))
    }

    pub(super) fn editor_or_section_blocked(&self, prefs: &Preferences, target: Section) -> bool {
        self.config_files.busy()
            || self.memory_editor.busy()
            || self.memory_editor.has_unsaved()
            || prefs.memory.has_pending_entry_write()
            || (target != self.section
                && ((self.section == Section::Servers
                    && self.servers.has_active_draft_or_confirm())
                    || (self.section == Section::ConfigFiles && self.config_files.has_confirm())))
    }

    pub(super) fn should_show_general_memory(&self) -> bool {
        self.shown
            && self.section == Section::General
            && self.deferred_open.is_none()
            && !self.confirmation_or_close_blocked()
            && self.after_palette_save.is_none()
    }

    pub(super) fn sync_general_memory(&mut self, prefs: &mut Preferences) -> bool {
        if !self.memory_deferred || !self.should_show_general_memory() {
            return false;
        }
        self.memory_deferred = false;
        prefs.restore_general_memory()
    }

    pub(super) fn transition_to_section(&mut self, prefs: &mut Preferences, target: Section) {
        if target == self.section {
            self.sync_general_memory(prefs);
            return;
        }
        if self.general.busy(prefs) {
            self.after_palette_save =
                Some((prefs.binding_epoch(), AfterPaletteSave::Section(target)));
        } else if self.general.dirty() {
            self.pending_section = Some(target);
        } else {
            apply_web_section(self, prefs, target);
        }
    }
}

pub(in crate::settings) fn open_section(s: &mut State, requested: Section) {
    if s.settings.web.is_closing() {
        return;
    }
    if s.settings.web.shown && s.settings.web.confirmation_or_close_blocked() {
        s.settings.web.deferred_open = None;
        (s.wake)();
        return;
    }
    let pairing = super::pairing_required(s);
    let (allowed, deferred) = {
        let prefs = s.settings.shared.borrow();
        let allowed = if requested == Section::Stats {
            super::super::stats::supported_in_state(s, &prefs)
        } else {
            s.settings.web.can_open_section(&prefs, requested)
        };
        let deferred = (!allowed && !pairing && s.settings.web.scope.can_defer(&prefs, requested))
            .then(|| DeferredOpen::new(&prefs, requested))
            .flatten();
        (allowed, deferred)
    };
    {
        let panel = &mut s.settings.web;
        let mut prefs = s.settings.shared.borrow_mut();
        panel.deferred_open = None;
        if !panel.confirmation_or_close_blocked() {
            if matches!(
                panel.after_palette_save,
                Some((_, AfterPaletteSave::Section(_)))
            ) {
                panel.after_palette_save = None;
            }
            if let Some(deferred) = deferred {
                if !panel.editor_or_section_blocked(&prefs, deferred.section()) {
                    panel.deferred_open = Some(deferred);
                }
            } else if allowed || !matches!(requested, Section::Servers | Section::ConfigFiles) {
                let target = resolve_requested_section(requested, allowed);
                if target != panel.section && !panel.editor_or_section_blocked(&prefs, target) {
                    panel.transition_to_section(&mut prefs, target);
                }
            }
        }
    }
    open_panel(s);
}

pub(super) fn select_web_section(s: &mut State, section: Section, tx: Option<&mut rune::Tx>) {
    let panel = &mut s.settings.web;
    if panel.is_closing() {
        return;
    }
    if let Some(tx) = tx {
        panel.narrow.close_picker_focus(tx);
    } else {
        panel.narrow.close_picker();
    }
    let mut prefs = s.settings.shared.borrow_mut();
    if !panel.shown {
        return;
    }
    panel.deferred_open = None;
    if (section == Section::Stats && !super::super::stats::supported(&prefs))
        || (matches!(
            section,
            Section::OpenCode | Section::Remote | Section::Servers
        ) && !panel.can_open_section(&prefs, section))
        || (section == Section::ConfigFiles
            && !panel.can_open_section(&prefs, Section::ConfigFiles))
    {
        panel.sync_general_memory(&mut prefs);
        return;
    }
    if matches!(
        panel.after_palette_save,
        Some((_, AfterPaletteSave::Section(_)))
    ) {
        panel.after_palette_save = None;
    }
    if section != panel.section
        && (panel.config_files.busy()
            || panel.memory_editor.busy()
            || panel.memory_editor.has_unsaved()
            || prefs.memory.has_pending_entry_write())
    {
        panel.sync_general_memory(&mut prefs);
        return;
    }
    if section != panel.section {
        panel.transition_to_section(&mut prefs, section);
    } else if !panel.narrow.is_narrow() {
        apply_web_section(panel, &mut prefs, section);
    } else {
        panel.sync_general_memory(&mut prefs);
    }
}

pub(super) fn apply_web_section(panel: &mut Panel, prefs: &mut Preferences, section: Section) {
    panel.notification_sweep = Default::default();
    // Remote Access and Chat share this state: leaving either drops what was typed there.
    if panel.section != section {
        panel.remote.close();
    }
    panel.section = section;
    panel.recording_shortcut = false;
    panel.shortcut_capture = Default::default();
    if section != Section::OpenCode {
        prefs.hide_opencode();
        panel.logging.close();
        panel.opencode.suspend();
    }
    if panel.section != Section::Providers {
        panel.catalog.suspend();
    }
    if panel.section != Section::Missions {
        panel.missions.close();
    }
    if panel.section != Section::Voice {
        panel.speech.close();
        prefs.show_speech(false);
    }
    if panel.section != Section::Servers {
        panel.servers.close();
    }
    prefs.show_sidecars(panel.section == Section::SideCars);
    if panel.section != Section::SideCars {
        panel.sidecars.close();
    }
    if panel.section != Section::Info {
        panel.info.close();
    }
    if panel.section == Section::Notifications {
        panel.push.mark_dirty();
    }
    panel.general.close();
    panel.advanced_help = None;
    panel.notification_info = None;
    panel.behavior.close();
    if panel.section != Section::General && !panel.memory_editor.has_unsaved() {
        panel.memory_editor.close();
    }
    panel.memory_help.clear();
    panel.memory_deferred = false;
    prefs.show_memory(panel.section == Section::General);
}

pub(super) fn open_remote_from_info(s: &mut State) {
    let prefs = s.settings.shared.borrow();
    let panel = &mut s.settings.web;
    if panel.shown
        && !panel.is_closing()
        && panel.section == Section::Info
        && panel.remote_ready(&prefs)
    {
        panel.deferred_open = None;
        panel.info.close();
        panel.section = Section::Remote;
        panel.narrow.close_picker();
    }
}
