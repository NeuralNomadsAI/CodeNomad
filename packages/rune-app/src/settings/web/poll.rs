use super::super::{Preferences, host_support::DeferredOutcome, responsive::Section};
#[cfg(target_arch = "wasm32")]
use super::PermissionRequest;
#[cfg(not(target_arch = "wasm32"))]
use super::close::close_panel;
use super::{AfterPaletteSave, Panel, close::request_close_panel, navigation::apply_web_section};
use crate::{State, strings::t};
use rune_theme_codenomad::layout;

impl Panel {
    pub(in crate::settings) fn poll_window_actions(
        &mut self,
        prefs: &Preferences,
        filters_open: bool,
        paired: bool,
        tx: &mut rune::Tx,
    ) -> bool {
        #[cfg(mobile)]
        let apk_changed = paired
            && self.shown
            && !self.is_closing()
            && !self.save_warning
            && self.section == Section::Info
            && self.info.poll_apk_open(prefs, tx, |s: &mut State| {
                let panel = &mut s.settings.web;
                (panel.shown
                    && !panel.is_closing()
                    && !panel.save_warning
                    && panel.section == Section::Info)
                    .then_some(&mut panel.info)
            });
        #[cfg(not(mobile))]
        let apk_changed = false;
        if paired && self.shown && self.section == Section::Info {
            self.info.announce(prefs, tx);
        }
        let transcript_error = ((self.shown && self.section == Section::Conversation)
            || filters_open)
            .then(|| prefs.transcript_connection_error())
            .flatten();
        if transcript_error != self.announced_transcript_error {
            self.announced_transcript_error = transcript_error;
            if let Some(error) = transcript_error {
                let locale = prefs.locale().unwrap_or_else(crate::strings::locale);
                crate::strings::with_locale(locale, || layout::announce_alert(tx, t(error)));
            }
        }
        apk_changed
            | (self.shown
                && self.section == Section::Shortcuts
                && self
                    .shortcut_capture
                    .poll(&mut self.recording_shortcut, prefs, tx))
    }

    pub fn poll_stats(
        &mut self,
        prefs: &mut Preferences,
        wake: &rune::Waker,
        paired: bool,
        now: f64,
        tx: &mut rune::Tx,
    ) -> bool {
        let leave = self.section == Section::Stats && !super::super::stats::supported(prefs);
        if leave {
            self.section = Section::General;
            prefs.show_memory(self.shown && paired);
        }
        self.catalog.observe_visibility(prefs);
        let target = prefs.provider_target.as_ref().filter(|_| prefs.can_retry());
        let stats_changed = self.stats.poll(
            target,
            self.shown && paired && self.section == Section::Stats,
            wake,
            now,
            tx,
        );
        let active = self.shown && paired && !self.is_closing();
        let providers_changed = if active && self.section == Section::Providers {
            let changed = self.catalog.poll(
                target,
                now,
                Some(wake),
                tx,
                document_visible(),
                |s: &mut State| &mut s.settings.web.catalog,
            );
            changed | (!self.websearch_key_allowed(prefs) && self.catalog.cancel_websearch_key())
        } else {
            self.catalog
                .poll_hidden(target.filter(|_| active), Some(wake))
        };
        let leave_servers = self.section == Section::Servers
            && (!prefs.multi_backend() || self.scope.servers_unsupported(prefs));
        if leave_servers {
            self.servers.close();
            self.section = Section::General;
            prefs.show_memory(self.shown && paired);
        }
        let servers_changed = self.servers.poll(
            prefs,
            self.shown && paired && self.section == Section::Servers,
        ) | leave_servers;
        let support = self.servers_support(prefs);
        let sidecars_changed = self.sidecars.poll_target(
            prefs,
            support,
            self.shown && paired && self.section == Section::SideCars,
        );
        stats_changed | providers_changed | servers_changed | sidecars_changed | leave
    }

    pub fn poll(&mut self, prefs: &mut Preferences, wake: &rune::Waker, paired: bool) -> bool {
        let mut picker_closed = false;
        #[cfg(not(target_arch = "wasm32"))]
        let mut drain_settled = false;
        #[cfg(target_arch = "wasm32")]
        let drain_settled = if self.closing_visibility {
            let changed = prefs.poll_closing_visibility();
            if !prefs.visibility_draining() {
                self.closing_visibility = false;
                request_close_panel(self, prefs);
                true
            } else {
                changed
            }
        } else {
            false
        };
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(mut drain) = self.closing_drain.take() {
            let (still_draining, drain_changed) = prefs.step_close_drain(&mut drain);
            drain_settled |= drain_changed;
            if still_draining {
                self.closing_drain = Some(drain);
            } else if self.config_files.busy()
                || self.memory_editor.busy()
                || self.sidecars.busy()
                || self.general.busy(prefs)
                || prefs.memory.has_pending_entry_write()
                || self.config_files.dirty()
                || self.general.dirty()
                || self.memory_editor.has_unsaved()
            {
                // Recheck dirty/busy guards before clearing drafts.
                request_close_panel(self, prefs);
            } else if prefs.has_unconfirmed_writes()
                || prefs.sidecar_warning_pending()
                || self.config_files.has_unconfirmed_write()
            {
                self.save_warning = true;
            } else {
                close_panel(self, prefs);
            }
        }
        if !paired {
            self.general.close();
            self.behavior.close();
            if self.section == Section::OpenCode {
                prefs.hide_opencode();
                self.opencode.suspend();
            }
            picker_closed = self.transcript_picker.take().is_some();
        } else if !prefs.transcript_ready() {
            picker_closed = self.transcript_picker.take().is_some();
        }
        let scope_changed = self.poll_scope(prefs, wake, paired);
        let environment = self.environment.poll(
            prefs,
            self.shown && paired && self.section == Section::Advanced,
        );
        let opencode = if self.shown && paired && self.section == Section::OpenCode {
            if self.opencode_ready(prefs) {
                let servers_support = self.servers_support(prefs);
                prefs.show_opencode()
                    | self
                        .opencode
                        .step_with_servers(prefs, servers_support, wake)
            } else {
                #[cfg(target_arch = "wasm32")]
                {
                    self.opencode.suspend_in_flight(prefs)
                }
                #[cfg(not(target_arch = "wasm32"))]
                {
                    false
                }
            }
        } else {
            false
        };
        let editor = prefs
            .memory
            .poll_editor(prefs.backend.as_ref(), &mut self.memory_editor);
        let missions = self.missions.poll(
            prefs,
            wake,
            self.shown && paired && self.section == Section::Missions,
        );
        let speech = if paired {
            self.speech
                .poll(prefs, wake, self.shown && self.section == Section::Voice)
        } else {
            self.speech.suspend_for_auth();
            false
        };
        let mut palette_settled = self.general.settle_save(prefs) | self.general.sync_fonts(prefs);
        if !self.general.dirty() {
            if self.confirm_palette_close || self.pending_section.is_some() {
                self.confirm_palette_close = false;
                self.pending_section = None;
                palette_settled = true;
            }
        } else if self
            .pending_section
            .is_some_and(|next| !self.can_open_section(prefs, next))
        {
            self.pending_section = None;
            palette_settled = true;
        }
        if self.confirm_config_close && !self.config_files.dirty() {
            self.confirm_config_close = false;
            palette_settled = true;
        }
        if self.confirm_memory_close && !self.memory_editor.has_unsaved() {
            self.confirm_memory_close = false;
            palette_settled = true;
        }
        if let Some((epoch, _)) = self.after_palette_save
            && epoch != prefs.binding_epoch()
        {
            self.after_palette_save = None;
            palette_settled = true;
        }
        if !self.general.busy(prefs)
            && let Some((epoch, after)) = self.after_palette_save.take()
            && epoch == prefs.binding_epoch()
            && !self.general.dirty()
            && !prefs.palette_save_failed()
        {
            match after {
                AfterPaletteSave::Close => {
                    request_close_panel(self, prefs);
                    palette_settled = true;
                }
                AfterPaletteSave::Section(section) => {
                    if self.can_open_section(prefs, section) {
                        apply_web_section(self, prefs, section);
                        self.narrow.close_picker();
                        palette_settled = true;
                    }
                }
            }
        }
        let memory_restored = paired && self.sync_general_memory(prefs);
        if memory_restored {
            wake();
        }
        picker_closed
            | drain_settled
            | editor
            | palette_settled
            | scope_changed
            | memory_restored
            | environment
            | opencode
            | missions
            | speech
            | self.poll_notification_permission()
            | self.push.poll(
                prefs,
                wake,
                paired,
                self.shown && paired && self.section == Section::Notifications,
            )
            | (self.shown && paired && self.section == Section::Info && self.info.poll(prefs, wake))
            | (self.shown
                && paired
                && self.section == Section::Remote
                && self.remote_ready(prefs)
                && self.remote.poll(prefs, wake))
    }

    fn poll_notification_permission(&self) -> bool {
        #[cfg(target_arch = "wasm32")]
        {
            let PermissionRequest::Finished(granted) = self.notification_permission.get() else {
                return false;
            };
            self.notification_permission.set(if granted {
                PermissionRequest::Idle
            } else {
                PermissionRequest::Refused
            });
            self.shown && self.section == Section::Notifications
        }
        #[cfg(not(target_arch = "wasm32"))]
        false
    }

    fn poll_scope(&mut self, prefs: &mut Preferences, wake: &rune::Waker, paired: bool) -> bool {
        let shown = self.shown && paired;
        let mut changed = self.scope.poll(prefs, wake, shown);
        if !shown {
            if !paired && self.deferred_open.take().is_some() {
                changed = true;
            }
        } else if let Some(deferred) = self.deferred_open.as_ref() {
            let target = deferred.section();
            let outcome = if self.confirmation_or_close_blocked()
                || self.editor_or_section_blocked(prefs, target)
            {
                DeferredOutcome::Invalid
            } else {
                let can_open = self.can_open_section(prefs, target);
                deferred.resolve(&self.scope, prefs, can_open)
            };
            match outcome {
                DeferredOutcome::Pending => {}
                DeferredOutcome::Invalid => {
                    self.deferred_open = None;
                    changed = true;
                }
                DeferredOutcome::Ready(requested) => {
                    self.deferred_open = None;
                    self.transition_to_section(prefs, requested);
                    self.narrow.close_picker();
                    changed = true;
                }
            }
        }
        #[cfg(target_arch = "wasm32")]
        if (self.section == Section::OpenCode
            && (self.scope.local_unsupported(prefs) || prefs.backend.is_none()))
            || (self.section == Section::Remote && !self.can_open_section(prefs, Section::Remote))
        {
            prefs.hide_opencode();
            self.logging.close();
            self.remote.close();
            self.opencode = super::super::opencode::Status::default();
            self.section = Section::General;
            prefs.show_memory(true);
            changed = true;
        }
        let capable = self.scope.config_files(prefs);
        changed |= self.config_files.poll(
            prefs,
            wake,
            shown && capable && self.section == Section::ConfigFiles,
        );
        if self.section == Section::ConfigFiles
            && (self.scope.config_files_unsupported(prefs) || prefs.backend.is_none())
            && !self.config_files.dirty()
        {
            self.section = Section::General;
            prefs.show_memory(true);
            changed = true;
        }
        changed
    }
}

fn document_visible() -> bool {
    #[cfg(target_arch = "wasm32")]
    {
        web_sys::window()
            .and_then(|window| window.document())
            .is_none_or(|doc| doc.visibility_state() == web_sys::VisibilityState::Visible)
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        true
    }
}
