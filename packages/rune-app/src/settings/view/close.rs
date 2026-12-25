use super::{AfterPaletteSave, CloseConfirm, CloseRequest, Preferences, Section, Window};
use std::rc::Rc;

impl Window {
    pub(in crate::settings) fn with_close_request(
        mut self,
        request: Rc<CloseRequest>,
        editor: Option<super::super::memory::editor::Editor>,
    ) -> Self {
        if let Some(providers) = request.visibility_reopen.borrow_mut().take() {
            self.providers = providers;
        }
        if let Some(sidecars) = request.sidecars_reopen.borrow_mut().take() {
            self.sidecars = sidecars;
            self.section = Section::SideCars;
        }
        self.close_request = Some(request);
        if let Some(editor) = editor {
            self.memory_editor = Box::new(editor);
            self.narrow.close_picker();
            self.confirm_close = (self.memory_editor.has_unsaved() && !self.memory_editor.busy())
                .then_some(CloseConfirm::Memory);
        }
        if let Some(editor) = self
            .close_request
            .as_ref()
            .and_then(|request| request.config_reopen.borrow_mut().take())
        {
            self.config_files = Box::new(editor);
            self.section = Section::ConfigFiles;
            self.narrow.close_picker();
            self.confirm_close = (self.config_files.dirty() && !self.config_files.busy())
                .then_some(CloseConfirm::ConfigFiles);
        }
        if let Some(general) = self
            .close_request
            .as_ref()
            .and_then(|request| request.palette_reopen.borrow_mut().take())
        {
            self.general = Box::new(general);
            self.section = Section::General;
            self.narrow.close_picker();
            let prefs = self.shared.borrow();
            let saving = self.general.busy(&prefs);
            if saving {
                self.after_palette_save = Some((prefs.binding_epoch(), AfterPaletteSave::Close));
            } else {
                self.confirm_close = self.general.dirty().then_some(CloseConfirm::Palette);
            }
        }
        self
    }

    pub(super) fn request_close(&mut self, tx: &mut rune::Tx) {
        self.deferred_open = None;
        if self.config_files.busy()
            || self.memory_editor.busy()
            || self.sidecars.busy()
            || self.shared.borrow().memory.has_pending_entry_write()
        {
            if self
                .close_request
                .as_ref()
                .is_some_and(|request| request.close_main_after.get().is_some())
            {
                self.cancel_close_main();
            }
            self.sync_general_memory();
            return;
        }
        {
            let mut prefs = self.shared.borrow_mut();
            self.general.settle_save(&mut prefs);
            if self.general.busy(&prefs) {
                self.after_palette_save = Some((prefs.binding_epoch(), AfterPaletteSave::Close));
                return;
            }
        }
        self.info.close();
        {
            let mut prefs = self.shared.borrow_mut();
            prefs.open_section = None;
            prefs.hide_opencode();
            prefs.show_environment(false);
            prefs.show_speech(false);
        }
        self.logging.close();
        self.remote.close();
        self.missions.close();
        self.speech.close();
        self.providers.suspend();
        self.servers.close();
        self.sidecars.close();
        self.server_settings = Default::default();
        self.shared.borrow().leave_destinations();
        if self.config_files.dirty() {
            self.confirm_close = Some(CloseConfirm::ConfigFiles);
        } else if self.general.dirty() {
            self.confirm_close = Some(CloseConfirm::Palette);
        } else if self.memory_editor.has_unsaved() {
            self.confirm_close = Some(CloseConfirm::Memory);
        } else {
            self.closing = true;
            self.memory_deferred = false;
            self.opencode.close();
            use crate::platform::automation::{SETTINGS_WINDOW_ID, close_secondary};
            close_secondary(SETTINGS_WINDOW_ID);
            tx.close_window();
        }
    }

    pub(in crate::settings) fn cancel_close_main(&self) {
        if let Some(request) = &self.close_request {
            request.close_main_after.take();
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            crate::platform::close_reason::clear();
            crate::platform::updater::cancel_pending_install();
        }
    }

    pub(in crate::settings) fn sync_close_guard(&self, prefs: &Preferences) {
        if let Some(request) = &self.close_request {
            let guarded = !self.closing
                && (self.memory_editor.has_unsaved()
                    || self.memory_editor.busy()
                    || prefs.memory.has_pending_entry_write()
                    || self.config_files.dirty()
                    || self.config_files.has_unconfirmed_write()
                    || self.providers.visibility_pending()
                    || self.sidecars.busy()
                    || self.general.dirty()
                    || self.general.busy(prefs));
            request.guard_close.set(guarded);
        }
    }

    pub(super) fn retain_editor_on_native_close(&mut self) -> bool {
        let palette_saving = {
            let mut prefs = self.shared.borrow_mut();
            self.general.settle_save(&mut prefs);
            self.general.busy(&prefs)
        };
        if (!self.memory_editor.has_unsaved()
            && !self.memory_editor.busy()
            && !self.config_files.dirty()
            && !self.config_files.busy()
            && !self.sidecars.busy()
            && !self.general.dirty()
            && !palette_saving)
            || self.token.as_ref().is_some_and(|token| token.get())
        {
            return false;
        }
        let Some(request) = &self.close_request else {
            return false;
        };
        if self.memory_editor.has_unsaved() || self.memory_editor.busy() {
            *request.reopen.borrow_mut() = Some(std::mem::take(self.memory_editor.as_mut()));
        }
        if self.sidecars.busy() {
            *request.sidecars_reopen.borrow_mut() = Some(std::mem::take(&mut self.sidecars));
        }
        if self.providers.visibility_pending() {
            self.providers.suspend();
            *request.visibility_reopen.borrow_mut() = Some(std::mem::take(&mut self.providers));
        }
        if self.config_files.dirty() || self.config_files.has_unconfirmed_write() {
            self.config_files.suspend();
            *request.config_reopen.borrow_mut() = Some(std::mem::take(self.config_files.as_mut()));
        }
        if self.general.dirty() || palette_saving {
            *request.palette_reopen.borrow_mut() = Some(std::mem::take(self.general.as_mut()));
        }
        self.deferred_open = None;
        let mut prefs = self.shared.borrow_mut();
        prefs.open_section = None;
        prefs.window_wake = None;
        prefs.leave_destinations();
        if let Some(wake) = &prefs.main_wake {
            wake();
        }
        true
    }

    pub(in crate::settings) fn close(&mut self, warn: impl FnOnce(&'static str)) {
        self.deferred_open = None;
        self.missions.close();
        self.speech.close();
        self.providers.suspend();
        self.servers.close();
        self.sidecars.close();
        {
            let mut prefs = self.shared.borrow_mut();
            prefs.set_palette_preview(None);
            prefs.window_wake = None;
            prefs.hide_opencode();
            prefs.show_environment(false);
            prefs.show_speech(false);
            prefs.show_sidecars(false);
            prefs.leave_destinations();
            prefs.memory.show(false);
            self.providers.prepare_visibility_close(&mut prefs);
            prefs.open_section = None;
        }
        if !self.token.take().is_some_and(|token| token.get())
            || self.shared.borrow().closing_visibility.is_some()
        {
            super::super::settle_close(
                &self.shared,
                self.config_files.has_unconfirmed_write(),
                warn,
            );
        }
        let mut prefs = self.shared.borrow_mut();
        prefs.closing_visibility = None;
        prefs.provider_target = None;
    }
}
