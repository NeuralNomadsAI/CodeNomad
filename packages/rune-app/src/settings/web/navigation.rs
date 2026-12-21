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
    s.settings.web.deferred_open = None;
    open_panel(s);
}

fn open_panel(s: &mut State) {
    s.shell.leave_project();
    let target = Target::capture(s);
    let opener = super::super::missions::opener_directory(s);
    #[cfg(mobile)]
    let seen_store = s.workspace.as_ref().and_then(|ui| ui.native_window_store());
    let mut prefs = s.settings.shared.borrow_mut();
    prefs.missions.capture_opener(opener, target.as_ref());
    prefs.provider_target = target;
    #[cfg(mobile)]
    {
        prefs.memory.bind_seen(seen_store);
        if !s.settings.web.shown && prefs.backend.is_some() {
            prefs.refresh();
        }
    }
    s.settings.web.narrow.seed_width(s.window_size[0]);
    s.settings
        .web
        .narrow
        .seed_touch(compact_touch(s.shell.touch()));
    s.settings.web.narrow.close_picker();
    s.settings.web.save_warning = false;
    #[cfg(not(target_arch = "wasm32"))]
    {
        s.settings.web.closing_drain = None;
    }
    let deferring_on_general = s.settings.web.deferred_open.is_some() && !prefs.memory.visible;
    prefs.show_memory(s.settings.web.section == Section::General && !deferring_on_general);
    prefs.show_sidecars(s.settings.web.section == Section::SideCars);
    if s.settings.web.section == Section::Notifications {
        s.settings.web.push.mark_dirty();
    }
    s.settings.web.shown = true;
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

    fn sync_general_memory(&self, prefs: &mut Preferences, restore: bool) {
        if restore && self.deferred_open.is_none() && self.section == Section::General {
            prefs.show_memory(true);
        }
    }

    pub(super) fn clear_deferred_open(
        &mut self,
        prefs: &mut Preferences,
        restore_memory: bool,
    ) -> bool {
        let had = self.deferred_open.take().is_some();
        self.sync_general_memory(prefs, had && restore_memory);
        had
    }

    pub(super) fn transition_to_section(
        &mut self,
        prefs: &mut Preferences,
        target: Section,
        restore_general_memory: bool,
    ) {
        if target == self.section {
            self.sync_general_memory(prefs, restore_general_memory);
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
                    panel.transition_to_section(&mut prefs, target, false);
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
    let had_deferred = panel.deferred_open.take().is_some();
    if (section == Section::Stats && !super::super::stats::supported(&prefs))
        || (matches!(
            section,
            Section::OpenCode | Section::Remote | Section::Servers
        ) && !panel.can_open_section(&prefs, section))
        || (section == Section::ConfigFiles
            && !panel.can_open_section(&prefs, Section::ConfigFiles))
    {
        panel.sync_general_memory(&mut prefs, had_deferred);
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
        panel.sync_general_memory(&mut prefs, had_deferred);
        return;
    }
    if section != panel.section {
        panel.transition_to_section(&mut prefs, section, false);
    } else if !panel.narrow.is_narrow() {
        apply_web_section(panel, &mut prefs, section);
    } else {
        panel.sync_general_memory(&mut prefs, had_deferred);
    }
}

pub(super) fn apply_web_section(panel: &mut Panel, prefs: &mut Preferences, section: Section) {
    panel.notification_sweep = Default::default();
    panel.section = section;
    panel.transcript_picker = None;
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
    if panel.section != Section::Remote {
        panel.remote.close();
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
