use super::super::responsive::resolve_requested_section;
use super::{AfterPaletteSave, Preferences, Section, Window, opencode};

impl Window {
    pub(super) fn apply_requested_section(
        &mut self,
        requested: Section,
        tx: Option<&mut rune::Tx>,
    ) -> bool {
        if self.config_files.busy()
            || self.memory_editor.busy()
            || self.shared.borrow().memory.has_pending_entry_write()
            || self.confirm_close.is_some()
            || self.closing
        {
            return false;
        }
        self.narrow.close_picker();
        let target = {
            let prefs = self.shared.borrow();
            resolve_requested_section(requested, self.can_open_section(&prefs, requested))
        };
        if target != self.section {
            if self.memory_editor.has_unsaved() {
                return false;
            }
            {
                let prefs = self.shared.borrow();
                if self.general.busy(&prefs) {
                    self.after_palette_save =
                        Some((prefs.binding_epoch(), AfterPaletteSave::Section(target)));
                    return true;
                }
            }
            if self.general.dirty() {
                self.pending_section = Some(target);
                return true;
            }
            self.switch_section(target);
        }
        let _ = tx;
        true
    }

    pub(super) fn select_nav_section(&mut self, key: &'static str, tx: Option<&mut rune::Tx>) {
        let Some(candidate) = Section::from_nav_key(key) else {
            return;
        };
        if candidate == Section::ConfigFiles
            && !self.can_open_section(&self.shared.borrow(), Section::ConfigFiles)
        {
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
        if next != self.section
            && (self.config_files.busy()
                || self.memory_editor.busy()
                || self.memory_editor.has_unsaved()
                || self.shared.borrow().memory.has_pending_entry_write())
        {
            return;
        }
        if next != self.section {
            let prefs = self.shared.borrow();
            if self.general.busy(&prefs) {
                self.after_palette_save =
                    Some((prefs.binding_epoch(), AfterPaletteSave::Section(next)));
                return;
            }
            drop(prefs);
            if self.general.dirty() {
                self.pending_section = Some(next);
                return;
            }
            self.switch_section(next);
        } else if !self.is_narrow() {
            self.switch_section(next);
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
