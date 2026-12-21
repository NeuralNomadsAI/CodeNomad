use super::super::{
    host_support::{DeferredOpen, DeferredOutcome},
    responsive::resolve_requested_section,
};
use super::{AfterPaletteSave, Preferences, Section, Window, opencode};

impl Window {
    fn can_defer_open(&self, prefs: &Preferences, section: Section) -> bool {
        prefs.window_wake.is_some() && self.host_support.can_defer(prefs, section)
    }

    fn sync_general_memory(&self, had_deferred: bool) {
        if had_deferred
            && self.deferred_open.is_none()
            && self.section == Section::General
            && !self.closing
        {
            self.shared.borrow_mut().show_memory(true);
        }
    }

    fn clear_deferred_open(&mut self) {
        let had = self.deferred_open.take().is_some();
        self.sync_general_memory(had);
    }

    fn confirmation_or_write_blocked(&self) -> bool {
        self.closing
            || self.confirm_close.is_some()
            || self.pending_section.is_some()
            || matches!(self.after_palette_save, Some((_, AfterPaletteSave::Close)))
            || self.config_files.busy()
            || self.memory_editor.busy()
    }

    fn switch_blocked(&self, target: Section) -> bool {
        self.memory_editor.has_unsaved()
            || (target != self.section
                && ((self.section == Section::Servers
                    && self.servers.has_active_draft_or_confirm())
                    || (self.section == Section::ConfigFiles && self.config_files.has_confirm())))
    }

    fn commit_section_switch(&mut self, target: Section) {
        {
            let prefs = self.shared.borrow();
            if self.general.busy(&prefs) {
                self.after_palette_save =
                    Some((prefs.binding_epoch(), AfterPaletteSave::Section(target)));
                return;
            }
        }
        if self.general.dirty() {
            self.pending_section = Some(target);
            return;
        }
        self.switch_section(target);
    }

    fn transition_to_section(&mut self, target: Section, had_deferred: bool) -> bool {
        if target == self.section {
            self.sync_general_memory(had_deferred);
            return true;
        }
        if self.switch_blocked(target) {
            self.sync_general_memory(had_deferred);
            return false;
        }
        self.commit_section_switch(target);
        true
    }

    pub(super) fn apply_requested_section(&mut self, requested: Section) -> bool {
        let had_deferred = self.deferred_open.take().is_some();
        if self.confirmation_or_write_blocked()
            || self.shared.borrow().memory.has_pending_entry_write()
        {
            self.sync_general_memory(had_deferred);
            return false;
        }
        if matches!(
            self.after_palette_save,
            Some((_, AfterPaletteSave::Section(_)))
        ) {
            self.after_palette_save = None;
        }
        self.narrow.close_picker();
        let (allowed, deferred) = {
            let prefs = self.shared.borrow();
            let allowed = self.can_open_section(&prefs, requested);
            let deferred = (!allowed && self.can_defer_open(&prefs, requested))
                .then(|| DeferredOpen::new(&prefs, requested))
                .flatten();
            (allowed, deferred)
        };
        if let Some(deferred) = deferred {
            if self.switch_blocked(deferred.section()) {
                self.sync_general_memory(had_deferred);
                return false;
            }
            self.deferred_open = Some(deferred);
            return true;
        }
        if !allowed && matches!(requested, Section::Servers | Section::ConfigFiles) {
            self.sync_general_memory(had_deferred);
            return false;
        }
        self.transition_to_section(resolve_requested_section(requested, allowed), had_deferred)
    }

    pub(super) fn settle_deferred_open(&mut self) -> bool {
        let Some(deferred) = self.deferred_open.as_ref() else {
            return false;
        };
        let target = deferred.section();
        if self.confirmation_or_write_blocked() || self.switch_blocked(target) {
            self.clear_deferred_open();
            return true;
        }
        let outcome = {
            let prefs = self.shared.borrow();
            if prefs.memory.has_pending_entry_write() || prefs.window_wake.is_none() {
                DeferredOutcome::Invalid
            } else {
                let can_open = self.can_open_section(&prefs, target);
                deferred.resolve(&self.host_support, &prefs, can_open)
            }
        };
        match outcome {
            DeferredOutcome::Pending => false,
            DeferredOutcome::Invalid => {
                self.clear_deferred_open();
                true
            }
            DeferredOutcome::Ready(requested) => {
                self.deferred_open = None;
                self.narrow.close_picker();
                self.transition_to_section(requested, true);
                true
            }
        }
    }

    pub(super) fn select_nav_section(&mut self, key: &'static str, tx: Option<&mut rune::Tx>) {
        let Some(candidate) = Section::from_nav_key(key) else {
            return;
        };
        let had_deferred = self.deferred_open.take().is_some();
        if matches!(candidate, Section::Servers | Section::ConfigFiles)
            && !self.can_open_section(&self.shared.borrow(), candidate)
        {
            self.sync_general_memory(had_deferred);
            return;
        }
        let next = if candidate == Section::Stats
            && !super::super::stats::supported(&self.shared.borrow())
        {
            Section::General
        } else {
            candidate
        };
        if let Some(tx) = tx {
            self.narrow.close_picker_focus(tx);
        } else {
            self.narrow.close_picker();
        }
        if matches!(
            self.after_palette_save,
            Some((_, AfterPaletteSave::Section(_)))
        ) {
            self.after_palette_save = None;
        }
        if next != self.section
            && (self.config_files.busy()
                || self.memory_editor.busy()
                || self.memory_editor.has_unsaved()
                || self.shared.borrow().memory.has_pending_entry_write())
        {
            self.sync_general_memory(had_deferred);
            return;
        }
        if next != self.section {
            self.commit_section_switch(next);
        } else if !self.is_narrow() {
            self.switch_section(next);
        } else {
            self.sync_general_memory(had_deferred);
        }
    }

    pub(super) fn switch_section(&mut self, next: Section) {
        self.general.close();
        self.transcript_picker.set(None);
        self.advanced_help = None;
        self.notification_info = None;
        self.notification_sweep = Default::default();
        self.recording_shortcut = false;
        self.shortcut_capture = Default::default();
        self.behavior.close();
        self.section = next;
        let mut prefs = self.shared.borrow_mut();
        if self.section != Section::OpenCode {
            *self.opencode = opencode::Status::default();
            self.logging.close();
            prefs.hide_opencode();
        }
        if self.section != Section::General && !self.memory_editor.has_unsaved() {
            self.memory_editor.close();
        }
        prefs.show_memory(self.section == Section::General);
        self.memory_help.clear();
        if self.section != Section::Providers {
            self.providers.suspend();
        }
        if self.section != Section::Missions {
            self.missions.close();
        }
        if self.section != Section::Voice {
            self.speech.close();
            prefs.show_speech(false);
        }
        if self.section != Section::Servers {
            self.servers.close();
        }
        prefs.show_sidecars(self.section == Section::SideCars);
        if self.section != Section::SideCars {
            self.sidecars.close();
        }
        if self.section != Section::Remote {
            self.remote.close();
        }
        if self.section != Section::Info {
            self.info.close();
        }
    }

    pub(super) fn servers_support(&self, prefs: &Preferences) -> opencode::ServersSupport {
        if !prefs.multi_backend() {
            return opencode::ServersSupport::Unsupported;
        }
        #[cfg(any(test, feature = "test-support"))]
        if self.servers.fixture_enabled() {
            return opencode::ServersSupport::Usable;
        }
        if self.host_support.servers_usable(prefs) {
            opencode::ServersSupport::Usable
        } else if self.host_support.servers_unsupported(prefs) {
            opencode::ServersSupport::Unsupported
        } else {
            opencode::ServersSupport::Pending
        }
    }

    pub(super) fn servers_usable(&self, prefs: &Preferences) -> bool {
        self.servers_support(prefs) == opencode::ServersSupport::Usable
    }

    pub(super) fn can_open_section(&self, prefs: &Preferences, section: Section) -> bool {
        match section {
            Section::Servers => self.servers_usable(prefs),
            Section::Stats => super::super::stats::supported(prefs),
            Section::ConfigFiles => {
                self.host_support.config_files(prefs)
                    || self.config_files.dirty()
                    || (self.section == Section::ConfigFiles
                        && prefs.backend.is_some()
                        && !self.host_support.config_files_unsupported(prefs))
            }
            _ => true,
        }
    }
}
