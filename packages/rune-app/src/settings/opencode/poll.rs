use super::{
    Bound, ConfirmKind, Feedback, ParsedStatus, Preferences, ServersSupport, ServiceAction,
    ServiceFlight, Status, install, service,
};
use crate::{platform, settings::tab_server::follow_server};
use codenomad_client::{
    bounded,
    settings::{
        OpenCodeStatus,
        servers::{RemoteAdmissionError, relay_error},
    },
};

impl Status {
    /// The admitted server's preferences follow its connection; `None` once its sign-in expired.
    fn follow_destination(&mut self, home: &mut Preferences, wake: &rune::Waker) -> Option<bool> {
        let Some((backend, profile)) = self
            .remote
            .backend()
            .cloned()
            .zip(self.remote.profile().map(|profile| profile.id.clone()))
        else {
            return Some(self.bound.take().is_some());
        };
        if self
            .bound
            .as_ref()
            .is_none_or(|bound| bound.profile != profile)
        {
            self.bound = Some(Bound {
                prefs: home.destination(&profile),
                profile,
            });
        }
        let Some(bound) = &self.bound else {
            return Some(false);
        };
        let mut shown = false;
        let followed = follow_server(
            home,
            &mut bound.prefs.borrow_mut(),
            backend,
            wake,
            |prefs| shown = prefs.show_opencode(),
        )?;
        Some(shown | followed)
    }

    /// Runs on the preferences of the server the page is about: never this computer's for another.
    fn with_owner<R>(
        &mut self,
        home: &mut Preferences,
        run: impl FnOnce(&mut Self, &mut Preferences) -> R,
    ) -> Option<R> {
        if self.is_local() {
            return Some(run(self, home));
        }
        let prefs = self.bound.as_ref()?.prefs.clone();
        let result = run(self, &mut prefs.borrow_mut());
        Some(result)
    }

    pub fn read(
        &mut self,
        prefs: &mut Preferences,
        wake: Option<&rune::Waker>,
        refresh: Option<bool>,
    ) -> bool {
        let backend = self.active_backend(prefs).cloned();
        let authority = backend.as_ref().map(|backend| backend.client_id.as_str());
        let mut changed = authority != self.authority.as_deref();
        if changed {
            self.reset_runtime(authority.map(str::to_owned));
        }
        if let Some(recheck) = refresh {
            if recheck {
                self.feedback = None;
            }
            self.trailing = Some(self.trailing == Some(true) || recheck);
        }
        let install_busy = self.active_install(prefs).busy();
        if install_busy || self.service_flight.is_some() {
            return changed;
        }
        let taken = if self.is_local() {
            prefs.opencode_install.take_status(backend.as_ref())
        } else {
            self.remote.install_mut().take_status(backend.as_ref())
        };
        if let Some(install::Diagnostic(status)) = taken {
            self.flight = None;
            self.trailing = Some(false);
            self.set_legacy_status(status);
            changed = true;
        }
        let (Some(backend), Some(wake)) = (backend, wake.cloned()) else {
            return changed;
        };
        if self.flight.is_some() {
            return changed;
        }
        let refresh = self.trailing.take();
        if refresh.is_none() && (self.value.is_some() || self.failed) {
            return changed;
        }
        let recheck = refresh == Some(true);
        let (sender, receiver) = bounded(1);
        let (cancel, cancelled) = bounded(1);
        self.flight = Some((recheck, cancel, receiver));
        let relayed = backend.client.relayed();
        platform::spawn(async move {
            if let Some(result) =
                platform::reads::cancellable(&cancelled, service::fetch_status(&backend, recheck))
                    .await
            {
                let mapped = result.map_err(|err| relayed.then(|| relay_error(&err)).flatten());
                if sender.send(mapped).await.is_ok() {
                    wake();
                }
            }
        });
        true
    }

    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        if let Some((recheck, _, reply)) = &self.flight
            && let Ok(result) = reply.try_recv()
        {
            let recheck = *recheck;
            self.flight = None;
            match result {
                Ok(parsed) => self.set_parsed_status(Some(parsed), recheck),
                Err(Some(admission)) => {
                    self.note_remote_failure(admission);
                    return true;
                }
                Err(None) => self.set_parsed_status(None, recheck),
            }
            changed = true;
        }
        if let Some(flight) = &self.service_flight
            && let Ok(result) = flight.reply.try_recv()
        {
            let action = flight.action;
            self.service_flight = None;
            match result {
                Ok(parsed) => {
                    self.action_error = false;
                    let reloaded = action == ServiceAction::Reload && parsed.extras.is_connected();
                    self.set_parsed_status(Some(parsed), false);
                    if reloaded {
                        self.feedback = Some(Feedback::Reloaded);
                    }
                }
                Err(Some(admission)) => {
                    self.note_remote_failure(admission);
                    return true;
                }
                Err(None) => {
                    #[cfg(mobile)]
                    {
                        self.service_unconfirmed = true;
                    }
                    self.action_error = true;
                    self.feedback = None;
                    self.trailing = Some(false);
                }
            }
            changed = true;
        }
        changed
    }

    fn set_legacy_status(&mut self, reply: Option<OpenCodeStatus>) {
        self.failed = reply.is_none();
        if let Some(mut reply) = reply {
            #[cfg(mobile)]
            {
                self.service_unconfirmed = false;
            }
            self.keep_offer(&mut reply);
            self.value = Some(reply);
            self.extras = None;
        }
    }

    /// A release lookup that fails says nothing about the update already offered: its button stays.
    fn keep_offer(&self, next: &mut OpenCodeStatus) {
        let Some(offered) = self.value.as_ref().filter(|offered| {
            next.check_failed
                && offered.can_upgrade
                && offered.binary_path == next.binary_path
                && offered.current == next.current
        }) else {
            return;
        };
        next.can_upgrade = true;
        next.latest.clone_from(&offered.latest);
        next.legacy_replacement
            .clone_from(&offered.legacy_replacement);
        next.needs_shared_installation = offered.needs_shared_installation;
        next.foreign_installation = offered.foreign_installation;
    }

    pub(super) fn set_parsed_status(
        &mut self,
        reply: Option<ParsedStatus>,
        explicit_recheck: bool,
    ) {
        self.failed = reply.is_none();
        if let Some(mut parsed) = reply {
            #[cfg(mobile)]
            {
                self.service_unconfirmed = false;
            }
            let clean = explicit_recheck
                && !parsed.status.check_failed
                && parsed.extras.raw_state != "error"
                && parsed.extras.service_state.as_deref() != Some("error");
            if parsed.status.check_failed {
                self.feedback = None;
            }
            self.keep_offer(&mut parsed.status);
            self.value = Some(parsed.status);
            self.extras = Some(parsed.extras);
            if clean {
                self.feedback = Some(Feedback::Checked);
            }
        }
    }

    fn fence_confirm(&mut self, prefs: &Preferences) -> bool {
        let Some(confirm) = &self.confirm else {
            return false;
        };
        let ConfirmKind::LegacyReplacement(legacy) = &confirm.kind;
        let kind_valid = self.flight.is_none()
            && self.value.as_ref().is_some_and(|status| {
                install::Install::offered(status)
                    && status.legacy_replacement.as_ref() == Some(legacy)
            });
        let still_valid = !self.failed
            && self.active_backend(prefs).is_some()
            && !self.active_install(prefs).busy()
            && self.service_flight.is_none()
            && confirm.expected_authority == self.authority
            && confirm.expected_binary == self.expected_binary(prefs)
            && kind_valid;
        if !still_valid {
            self.confirm = None;
            return true;
        }
        false
    }

    fn dispatch_queued_action(&mut self, prefs: &Preferences, wake: &rune::Waker) -> bool {
        let Some(action) = self.queued_action.take() else {
            return false;
        };
        if prefs.is_transport_lost()
            || self.service_flight.is_some()
            || self.active_install(prefs).busy()
            || self.failed
        {
            return false;
        }
        let Some(backend) = self.active_backend(prefs).cloned() else {
            return false;
        };
        if self.authority.as_deref() != Some(backend.client_id.as_str()) {
            return false;
        }
        let allowed = self.extras.as_ref().is_some_and(|extras| match action {
            ServiceAction::Connect => extras.can_connect() && self.flight.is_none(),
            ServiceAction::Restart => extras.can_restart,
            ServiceAction::Reload => extras.can_reload && self.flight.is_none(),
        });
        if !allowed {
            return false;
        }
        self.confirm = None;
        self.action_error = false;
        self.feedback = None;
        self.flight = None;
        self.trailing = None;
        let (cancel, reply) = service::spawn_action(backend, action, wake.clone());
        self.service_flight = Some(ServiceFlight {
            action,
            _cancel: cancel,
            reply,
        });
        true
    }

    #[cfg(test)]
    pub fn step(&mut self, prefs: &mut Preferences, wake: &rune::Waker) -> bool {
        self.step_with_servers(prefs, ServersSupport::Unsupported, wake)
    }

    pub fn step_with_servers(
        &mut self,
        prefs: &mut Preferences,
        servers_support: ServersSupport,
        wake: &rune::Waker,
    ) -> bool {
        let remote_synced = self.remote.sync(prefs, servers_support, wake);
        let Some(followed) = self.follow_destination(prefs, wake) else {
            self.bound = None;
            self.note_remote_failure(RemoteAdmissionError::Unauthorized);
            return true;
        };
        let remote_install_polled = self.remote.install_mut().poll();
        let active_backend = self.active_backend(prefs).cloned();
        let authority = active_backend
            .as_ref()
            .map(|backend| backend.client_id.as_str());
        let mut changed = remote_synced | followed | remote_install_polled;
        if authority != self.authority.as_deref() {
            self.reset_runtime(authority.map(str::to_owned));
            changed = true;
        }
        let transport = self.active_transport_generation(prefs);
        let binary_will_change = self.with_owner(prefs, |status, owner| {
            status.executable.binary_will_change(owner)
        });
        if binary_will_change == Some(true) {
            if self.is_local() {
                prefs.opencode_install.cancel_check();
            } else {
                self.remote.install_mut().cancel_check();
            }
            self.value = None;
            self.extras = None;
            self.confirm = None;
            self.service_flight = None;
            self.queued_action = None;
            self.flight = None;
            self.action_error = false;
            self.feedback = None;
            changed = true;
        }
        let admitted = if self.is_local() {
            prefs.opencode_install.admit(
                active_backend.as_ref().filter(|_| transport.is_some()),
                prefs.main_wake.clone(),
                wake.clone(),
            )
        } else {
            prefs.opencode_install.cancel_check();
            self.remote
                .install_mut()
                .admit(active_backend.as_ref(), None, wake.clone())
        };
        if !self.is_local()
            && let Some(admission) = self
                .remote
                .install_mut()
                .take_relay_failure(active_backend.as_ref())
        {
            self.note_remote_failure(admission);
            return true;
        }
        changed |= self.poll();
        if !self.is_local() && !self.remote.ready() {
            return changed | admitted;
        }
        let confirm_fenced = self.fence_confirm(prefs);
        let action_started = self.dispatch_queued_action(prefs, wake);
        let busy = self.service_flight.is_some() || self.active_install(prefs).busy();
        let (busy_changed, exec_changed, binary_changed, logs_changed) = self
            .with_owner(prefs, |status, owner| {
                let busy_changed = status.executable.set_service_busy(busy);
                let (exec_changed, binary_changed) =
                    status.executable.poll(owner, wake, status.value.as_ref());
                let logs_changed =
                    status
                        .logs
                        .poll_target(active_backend.as_ref(), owner.opencode_binary(), wake);
                (busy_changed, exec_changed, binary_changed, logs_changed)
            })
            .unwrap_or_default();
        let login_changed = self
            .login_start
            .poll_target(active_backend.as_ref(), transport, wake);
        if !self.is_local()
            && let Some(admission) = self.login_start.take_relay_failure()
        {
            self.note_remote_failure(admission);
            return true;
        }
        let refresh = binary_changed.then_some(false);
        let changed = changed
            | admitted
            | busy_changed
            | exec_changed
            | login_changed
            | logs_changed
            | confirm_fenced
            | action_started
            | self.read(prefs, Some(wake), refresh);
        if self.is_local()
            && self.authority.as_deref()
                == prefs
                    .backend
                    .as_ref()
                    .map(|backend| backend.client_id.as_str())
            && !self.failed
            && let Some(version) = self
                .value
                .as_ref()
                .filter(|status| status.update_available)
                .and_then(|status| status.latest.as_ref())
            && prefs.announced_update.as_ref() != Some(version)
        {
            prefs.announced_update = Some(version.clone());
            prefs.notification_update = Some(version.clone());
            if let Some(wake) = &prefs.main_wake {
                wake();
            }
        }
        let acting = self.service_flight.is_some() || self.active_install(prefs).busy();
        if std::mem::replace(&mut self.acting, acting) && !acting {
            prefs.opencode_actions += 1;
            if let Some(wake) = &prefs.main_wake {
                wake();
            }
        }
        changed
    }

    pub fn start(&mut self, prefs: &mut Preferences, wake: Option<rune::Waker>) {
        let Some(backend) = self.active_backend(prefs).cloned() else {
            return;
        };
        if let (Some(snapshot), Some(wake)) = (&self.value, wake)
            && !self.failed
            && !prefs.is_transport_lost()
            && self.flight.is_none()
            && self.service_flight.is_none()
            && self.authority.as_deref() == Some(backend.client_id.as_str())
        {
            let authority = prefs.authority_handle();
            let install = if self.is_local() {
                &mut prefs.opencode_install
            } else {
                self.remote.install_mut()
            };
            install.start(&backend, snapshot, authority, wake);
        }
    }
}
