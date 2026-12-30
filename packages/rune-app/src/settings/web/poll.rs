use super::super::{
    Preferences, host_support::DeferredOutcome, opencode::remote::ServerPicker, responsive::Section,
};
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
        let transcript_error = filters_open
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
                && (crate::platform::keyboard::poll(true, tx)
                    | self
                        .shortcut_capture
                        .poll(&mut self.recording_shortcut, prefs, tx)))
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
                || prefs.memory_entry_writing()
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
            self.remote.close();
            if self.section == Section::OpenCode {
                prefs.hide_opencode();
                self.opencode.suspend();
            }
        }
        let scope_changed = self.poll_scope(prefs, wake, paired);
        let server_page = matches!(
            self.section,
            Section::General
                | Section::Advanced
                | Section::Voice
                | Section::Providers
                | Section::Missions
        );
        let support = self.servers_support(prefs);
        let before = self.server_settings.destination().map(std::rc::Rc::as_ptr);
        let server_changed =
            self.server_settings
                .poll(prefs, support, server_page && self.shown && paired, wake);
        // A list or a confirmation opened for one server does not carry to another.
        if self.server_settings.destination().map(std::rc::Rc::as_ptr) != before {
            self.missions.close();
        }
        self.server_settings
            .sync_memory(prefs, &mut self.memory_editor);
        let visible = self.shown && paired && self.section == Section::Advanced;
        let environment = self
            .server_settings
            .with_prefs(prefs, |prefs| self.environment.poll(prefs, visible))
            .unwrap_or(false);
        let opencode = if self.shown && paired && self.section == Section::OpenCode {
            let servers_support = self.servers_support(prefs);
            let destination = self.opencode.destination();
            self.opencode.follow(prefs, servers_support);
            let changed = prefs.show_opencode()
                | self
                    .opencode
                    .step_with_servers(prefs, servers_support, wake);
            // An open log level list never carries to another server.
            if self.opencode.destination() != destination {
                self.logging.close();
            }
            changed
        } else {
            false
        };
        let editor = prefs.poll_memory_editor(&mut self.memory_editor);
        let visible = self.shown && paired && self.section == Section::Missions;
        let missions = self
            .server_settings
            .with_prefs(prefs, |prefs| self.missions.poll(prefs, wake, visible))
            .unwrap_or(false);
        self.speech.sound.shown = self.shown && self.section == Section::Providers;
        let speech = if paired {
            let visible = self.shown && self.section == Section::Voice;
            // Playback mode and format stay this device's, also under another server.
            if visible && self.server_settings.destination().is_some() {
                prefs.show_speech(true);
            }
            self.server_settings
                .with_prefs(prefs, |prefs| self.speech.poll(prefs, wake, visible))
                .unwrap_or_else(|| self.speech.poll_without_server(wake, visible))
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
        drain_settled
            | server_changed
            | editor
            | palette_settled
            | scope_changed
            | memory_restored
            | environment
            | opencode
            | missions
            | speech
            | self.poll_notification_permission(wake)
            | self.push.poll(
                prefs,
                wake,
                paired,
                self.shown && paired && self.section == Section::Notifications,
            )
            | (self.shown && paired && self.section == Section::Info && {
                self.info.follow(prefs, support) | self.info.poll_with_servers(prefs, support, wake)
            })
            | (self.shown
                && paired
                && match self.section {
                    Section::Remote => {
                        self.remote.follow(prefs, support)
                            | self.remote.poll_with_servers(prefs, support, wake)
                    }
                    Section::Conversation => {
                        self.remote.follow(prefs, support)
                            | self.remote.poll_bridges(prefs, support, wake)
                    }
                    _ => false,
                })
    }

    fn poll_notification_permission(&mut self, _wake: &rune::Waker) -> bool {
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
        #[cfg(mobile)]
        {
            let visible = self.shown && self.section == Section::Notifications;
            self.notification_permission.poll(visible, Some(_wake))
        }
        #[cfg(not(any(target_arch = "wasm32", mobile)))]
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
