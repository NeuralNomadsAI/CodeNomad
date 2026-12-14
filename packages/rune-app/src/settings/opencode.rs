use super::Preferences;
mod executable;
pub(super) mod install;
pub(super) mod logging;
mod login_start;
mod logs;
pub(super) mod remote;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod remote_recovery_tests;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod remote_tests;
mod service;
use crate::{backend::Backend, platform, strings::t};
use codenomad_client::{
    Receiver, Sender, bounded,
    settings::{
        OpenCodeStatus,
        servers::{RemoteAdmissionError, relay_error},
    },
};
pub(super) use remote::ServersSupport;
use rune::{El, col, text};
use rune_theme_codenomad::{
    Space, TextRole,
    layout::{self, Layout},
    settings as chrome,
};
use service::{ConfirmKind, Feedback, ParsedStatus, ServiceAction, SetupExtras};
use std::{cell::RefCell, rc::Rc};

type StatusReply = std::result::Result<ParsedStatus, Option<RemoteAdmissionError>>;

impl remote::ServerPicker for Status {
    const KEY: &'static str = "opencode-server";

    fn picker(&mut self) -> &mut remote::State {
        &mut self.remote
    }

    fn choose(&mut self, prefs: &mut Preferences, target: remote::Target) {
        self.select_target(prefs, target);
    }

    fn retry(&mut self) {
        self.retry_remote();
    }
}

struct ConfirmState {
    kind: ConfirmKind,
    expected_authority: Option<String>,
    expected_binary: Option<String>,
}

struct ServiceFlight {
    action: ServiceAction,
    _cancel: Sender<()>,
    reply: Receiver<StatusReply>,
}

#[derive(Default)]
pub(super) struct Status {
    value: Option<OpenCodeStatus>,
    extras: Option<SetupExtras>,
    flight: Option<(bool, Sender<()>, Receiver<StatusReply>)>,
    service_flight: Option<ServiceFlight>,
    #[cfg(mobile)]
    service_unconfirmed: bool,
    queued_action: Option<ServiceAction>,
    confirm: Option<ConfirmState>,
    action_error: bool,
    feedback: Option<Feedback>,
    authority: Option<String>,
    trailing: Option<bool>,
    failed: bool,
    details_open: bool,
    troubleshooting_open: bool,
    executable: executable::State,
    login_start: login_start::State,
    logs: logs::State,
    remote: remote::State,
}

impl Status {
    #[cfg(mobile)]
    pub(super) fn has_unresolved_writes(&self) -> bool {
        self.login_start.has_unresolved_write()
            || self.remote.has_unresolved_write()
            || self.service_flight.is_some()
            || self.service_unconfirmed
    }

    #[cfg(any(target_arch = "wasm32", mobile, test))]
    pub(super) fn suspend(&mut self) {
        #[cfg(mobile)]
        let login_unconfirmed = self.login_start.has_unresolved_write();
        #[cfg(mobile)]
        let remote_unconfirmed = self.remote.has_unresolved_write();
        #[cfg(mobile)]
        let service_unconfirmed = self.service_flight.is_some() || self.service_unconfirmed;
        *self = Self::default();
        #[cfg(mobile)]
        {
            self.login_start.set_unconfirmed(login_unconfirmed);
            self.remote.set_unconfirmed(remote_unconfirmed);
            self.service_unconfirmed = service_unconfirmed;
        }
    }

    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    pub(super) fn close(&mut self) {
        *self = Self::default();
    }

    pub(super) fn is_local(&self) -> bool {
        self.remote.is_local()
    }

    pub(super) fn remote_ready(&self) -> bool {
        self.remote.ready()
    }

    #[cfg(any(target_arch = "wasm32", mobile, test))]
    pub(super) fn dismiss_logs(&mut self) -> bool {
        self.logs.dismiss()
    }

    pub(super) fn dismiss_overlays(&mut self) -> bool {
        self.remote.dismiss_picker() || self.logs.dismiss()
    }

    fn reset_runtime(&mut self, authority: Option<String>) {
        #[cfg(mobile)]
        let login_unconfirmed = self.login_start.has_unresolved_write();
        #[cfg(mobile)]
        let service_unconfirmed = self.service_flight.is_some() || self.service_unconfirmed;
        self.value = None;
        self.extras = None;
        self.flight = None;
        self.service_flight = None;
        self.queued_action = None;
        self.confirm = None;
        self.action_error = false;
        self.feedback = None;
        self.authority = authority;
        self.trailing = None;
        self.failed = false;
        self.details_open = false;
        self.troubleshooting_open = false;
        self.login_start = login_start::State::default();
        if self.is_local() {
            self.executable = executable::State::default();
            self.logs = logs::State::default();
        } else {
            self.logs.close();
        }
        #[cfg(mobile)]
        {
            self.service_unconfirmed = service_unconfirmed;
            self.login_start.set_unconfirmed(login_unconfirmed);
        }
    }

    fn active_backend<'a>(&'a self, prefs: &'a Preferences) -> Option<&'a Backend> {
        if self.is_local() {
            prefs.backend.as_ref().filter(|_| prefs.can_retry())
        } else {
            self.remote
                .backend()
                .filter(|_| prefs.can_retry() && !prefs.is_transport_lost())
        }
    }

    fn active_transport_generation(&self, prefs: &Preferences) -> Option<(String, u64)> {
        if self.is_local() {
            prefs.opencode_transport_generation()
        } else {
            self.remote
                .backend()
                .filter(|_| prefs.can_retry() && !prefs.is_transport_lost())
                .map(|backend| (backend.client_id.clone(), self.remote.generation()))
        }
    }

    fn active_install<'a>(&'a self, prefs: &'a Preferences) -> &'a install::Install {
        if self.is_local() {
            &prefs.opencode_install
        } else {
            self.remote.install()
        }
    }

    fn expected_binary(&self, prefs: &Preferences) -> Option<String> {
        if self.is_local() {
            prefs.opencode_binary()
        } else {
            self.value
                .as_ref()
                .and_then(|status| status.binary_path.clone())
        }
    }

    fn select_target(&mut self, prefs: &mut Preferences, target: remote::Target) {
        if self.remote.select(target) {
            if !self.is_local() {
                prefs.opencode_install.cancel_check();
            }
            self.reset_runtime(None);
        }
    }

    fn note_remote_failure(&mut self, error: RemoteAdmissionError) {
        if self.remote.note_failure(error) {
            self.reset_runtime(None);
        }
    }

    #[cfg(target_arch = "wasm32")]
    pub(super) fn suspend_in_flight(&mut self, prefs: &mut Preferences) -> bool {
        let mut changed = false;
        prefs.opencode_install.cancel_check();
        if self.flight.take().is_some() {
            changed = true;
        }
        if self.login_start.cancel_read() {
            changed = true;
        }
        if self.remote.cancel_in_flight(prefs.is_transport_lost()) {
            if !self.is_local() && !self.remote.ready() {
                self.reset_runtime(None);
            }
            changed = true;
        }
        changed
    }

    fn retry_remote(&mut self) {
        if self.remote.retry() {
            self.reset_runtime(None);
        }
    }

    fn toggle_login_start(
        &mut self,
        prefs: &Preferences,
        wake: Option<rune::Waker>,
        enabled: bool,
    ) {
        let backend = self.active_backend(prefs).cloned();
        let online = self.active_transport_generation(prefs).is_some();
        self.login_start
            .toggle_target(backend.as_ref(), online, wake, enabled);
    }

    fn reload_login_start(&mut self, prefs: &Preferences, wake: Option<&rune::Waker>) {
        let backend = self.active_backend(prefs).cloned();
        let online = self.active_transport_generation(prefs).is_some();
        self.login_start
            .reload_target(backend.as_ref(), online, wake);
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn fixture(&mut self) {
        self.value = Some(OpenCodeStatus {
            current: Some("2.3.0".into()),
            running: Some("2.2.5".into()),
            minimum: Some("2.2.3".into()),
            recommended: Some("2.2.5".into()),
            latest: None,
            update_available: false,
            check_failed: true,
            state: "connected",
            restart: Some("settings.opencode.setup.restartAvailable"),
            can_upgrade: false,
            legacy_replacement: None,
            needs_shared_installation: false,
            foreign_installation: false,
            has_installation_source: true,
            binary_path: None,
        });
        self.extras = Some(SetupExtras {
            raw_state: "ready".into(),
            service_state: Some("restart_available".into()),
            can_restart: true,
            can_reload: true,
            incompatibility_reason: None,
            install_block: None,
        });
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
        if let Some(reply) = reply {
            #[cfg(mobile)]
            {
                self.service_unconfirmed = false;
            }
            self.value = Some(reply);
            self.extras = None;
        }
    }

    fn set_parsed_status(&mut self, reply: Option<ParsedStatus>, explicit_recheck: bool) {
        self.failed = reply.is_none();
        if let Some(parsed) = reply {
            #[cfg(mobile)]
            {
                self.service_unconfirmed = false;
            }
            let clean = explicit_recheck
                && !parsed.status.check_failed
                && parsed.extras.raw_state != "error"
                && parsed.extras.service_state.as_deref() != Some("error");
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
        let kind_valid = match &confirm.kind {
            ConfirmKind::RestartTroubleshooting => self
                .extras
                .as_ref()
                .is_some_and(|extras| extras.can_restart),
            ConfirmKind::ReloadConfig => {
                self.flight.is_none()
                    && self.extras.as_ref().is_some_and(|extras| extras.can_reload)
            }
            ConfirmKind::LegacyReplacement(legacy) => {
                self.flight.is_none()
                    && self.value.as_ref().is_some_and(|status| {
                        install::Install::offered(status)
                            && status.legacy_replacement.as_ref() == Some(legacy)
                    })
            }
        };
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
        let (sender, receiver) = bounded(1);
        let (cancel, cancelled) = bounded(1);
        self.service_flight = Some(ServiceFlight {
            action,
            _cancel: cancel,
            reply: receiver,
        });
        let backend = backend.clone();
        let relayed = backend.client.relayed();
        let wake = wake.clone();
        #[cfg(mobile)]
        let marker_gen = crate::platform::storage::android_startup_generation();
        platform::spawn(async move {
            #[cfg(mobile)]
            if crate::platform::storage::persist_unconfirmed_preference_writes(marker_gen)
                .await
                .is_err()
            {
                if sender.send(Err(None)).await.is_ok() {
                    wake();
                }
                return;
            }
            if let Some(result) = platform::reads::cancellable(
                &cancelled,
                service::run_service_action(&backend, action),
            )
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
        let remote_install_polled = self.remote.install_mut().poll();
        let active_backend = self.active_backend(prefs).cloned();
        let authority = active_backend
            .as_ref()
            .map(|backend| backend.client_id.as_str());
        let mut changed = remote_synced | remote_install_polled;
        if authority != self.authority.as_deref() {
            self.reset_runtime(authority.map(str::to_owned));
            changed = true;
        }
        let transport = self.active_transport_generation(prefs);
        if self.is_local() && self.executable.binary_will_change(prefs) {
            prefs.opencode_install.cancel_check();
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
        let (busy_changed, exec_changed, binary_changed, logs_changed) = if self.is_local() {
            let busy_changed = self
                .executable
                .set_service_busy(self.service_flight.is_some());
            let (exec_changed, binary_changed) =
                self.executable.poll(prefs, wake, self.value.as_ref());
            let logs_changed = self.logs.poll(prefs, wake);
            (busy_changed, exec_changed, binary_changed, logs_changed)
        } else {
            (false, false, false, false)
        };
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

pub(super) fn view<S: 'static>(
    status: &Status,
    prefs: &Preferences,
    start: impl Fn(&mut S) + 'static,
    check: impl Fn(&mut S) + 'static,
    status_mut: impl Fn(&mut S) -> &mut Status + 'static,
) -> El {
    let status_mut = Rc::new(status_mut);
    let start = Rc::new(start);
    let active_backend = status.active_backend(prefs);
    let target_online = active_backend.is_some() && !prefs.is_transport_lost();
    let install = status.active_install(prefs);
    let action_pending = install.busy() || status.service_flight.is_some();
    let checking = status.flight.is_some();
    let pending = action_pending || checking;
    let extras = status.extras.as_ref();
    let header_status = status.value.as_ref().map(|snapshot| {
        let label = if status.failed {
            "disconnected"
        } else {
            snapshot.state
        };
        t(&format!("settings.opencode.setup.{label}"))
    });
    let mut card = col()
        .full_width()
        .separate(Space::Sm)
        .child(chrome::card_header(
            t("settings.opencode.update.title"),
            None,
        ))
        .children(header_status.map(chrome::setting_status_title));
    if status.failed {
        card = card.child(rune_theme_codenomad::feedback::inline_error(t(
            "settings.opencode.setup.serviceError",
        )));
    }
    if let Some(error) = install.error(active_backend) {
        card = card.child(rune_theme_codenomad::feedback::inline_error(t(error)));
    } else if status.action_error {
        card = card.child(rune_theme_codenomad::feedback::inline_error(t(
            "settings.opencode.setup.actionFailed",
        )));
    }
    let mut primary_actions = Vec::new();
    if let Some(snapshot) = &status.value {
        let mut versions = vec![version(
            "settings.opencode.update.installed",
            snapshot.current.as_deref(),
        )];
        if snapshot.running.is_none() || snapshot.running != snapshot.current {
            versions.push(version(
                "settings.opencode.setup.daemon",
                snapshot.running.as_deref(),
            ));
        }
        card = card.child(chrome::divided_rows(versions));
        if !status.failed
            && snapshot.update_available
            && let Some(latest) = &snapshot.latest
        {
            card = card.child(
                text(rune_theme_codenomad::catalogue::format(
                    crate::strings::locale(),
                    "settings.opencode.update.available",
                    &[("version", latest)],
                ))
                .text_role(TextRole::Small)
                .role("status"),
            );
        }
        if !status.failed {
            if let Some(restart) = snapshot.restart {
                card = card.child(
                    text(t(restart))
                        .text_role(TextRole::Small)
                        .full_width()
                        .wrap()
                        .role("status")
                        .key("opencode-restart-status"),
                );
            }
            if snapshot.check_failed {
                card = card.child(
                    text(t("settings.opencode.update.checkFailed"))
                        .text_role(TextRole::Small)
                        .full_width()
                        .wrap()
                        .role("status")
                        .key("opencode-check-failed"),
                );
            }
            if snapshot.foreign_installation
                && !snapshot.can_upgrade
                && let Some((key, path)) = extras.and_then(|e| e.install_block.as_ref())
            {
                card = card.child(rune_theme_codenomad::feedback::inline_error(
                    rune_theme_codenomad::catalogue::format(
                        crate::strings::locale(),
                        key,
                        &[("path", path.as_str())],
                    ),
                ));
            } else if extras.is_some_and(|e| e.needs_manual(snapshot)) {
                card = card.child(
                    text(t("settings.opencode.setup.manual"))
                        .text_role(TextRole::Small)
                        .full_width()
                        .wrap(),
                );
            }
        }
        if !status.failed && install::Install::offered(snapshot) {
            let label = if let Some(legacy) = &snapshot.legacy_replacement {
                rune_theme_codenomad::catalogue::format(
                    crate::strings::locale(),
                    "settings.opencode.setup.legacy.action",
                    &[("version", legacy.version.as_str())],
                )
            } else if snapshot.foreign_installation {
                t("settings.opencode.setup.foreign.install").into()
            } else if snapshot.needs_shared_installation {
                t("settings.opencode.setup.sharedInstall").into()
            } else if snapshot.state == "missing" {
                t("settings.opencode.setup.install").into()
            } else {
                rune_theme_codenomad::catalogue::format(
                    crate::strings::locale(),
                    "settings.opencode.update.action",
                    &[("version", snapshot.latest.as_deref().unwrap_or(""))],
                )
            };
            let disabled = pending || !target_online;
            if let Some(legacy) = snapshot.legacy_replacement.clone() {
                let open_legacy_confirm = status_mut.clone();
                let expected_authority = status.authority.clone();
                let expected_binary = status.expected_binary(prefs);
                primary_actions.push(
                    chrome::primary_action(&label, disabled, move |s: &mut S| {
                        open_legacy_confirm(s).confirm = Some(ConfirmState {
                            kind: ConfirmKind::LegacyReplacement(legacy.clone()),
                            expected_authority: expected_authority.clone(),
                            expected_binary: expected_binary.clone(),
                        });
                    })
                    .key("opencode-install"),
                );
            } else {
                let start_install = start.clone();
                primary_actions.push(
                    chrome::primary_action(&label, disabled, move |s: &mut S| start_install(s))
                        .key("opencode-install"),
                );
            }
        }
        if !status.failed && extras.is_some_and(SetupExtras::can_connect) {
            let access = status_mut.clone();
            let on_connect = move |s: &mut S| {
                access(s).queued_action = Some(ServiceAction::Connect);
            };
            let button = if primary_actions.is_empty() {
                chrome::primary_action(
                    t("settings.opencode.setup.connect"),
                    pending || !target_online,
                    on_connect,
                )
            } else {
                chrome::secondary_action(
                    t("settings.opencode.setup.connect"),
                    pending || !target_online,
                    on_connect,
                )
            };
            primary_actions.push(button.key("opencode-connect"));
        }
        if !status.failed && extras.is_some_and(SetupExtras::prominent_restart) {
            let access = status_mut.clone();
            primary_actions.push(
                chrome::primary_action(
                    t("settings.opencode.setup.restart"),
                    action_pending || !target_online,
                    move |s: &mut S| {
                        access(s).queued_action = Some(ServiceAction::Restart);
                    },
                )
                .key("opencode-restart"),
            );
        }
    }
    if let Some(flight) = &status.service_flight {
        card = card.child(
            text(t(flight.action.progress_key()))
                .text_role(TextRole::Small)
                .role("status"),
        );
    } else if let Some(progress) = install.label() {
        card = card.child(text(t(progress)).text_role(TextRole::Small).role("status"));
    } else if checking {
        card = card.child(
            text(t("settings.opencode.update.checking"))
                .text_role(TextRole::Small)
                .role("status"),
        );
    } else if let Some(feedback) = status.feedback {
        card = card.child(
            text(t(feedback.key()))
                .text_role(TextRole::Small)
                .role("status"),
        );
    }
    if !primary_actions.is_empty() {
        card = card.child(layout::action_row().children(primary_actions));
    }
    if let Some(ConfirmState {
        kind: ConfirmKind::LegacyReplacement(legacy),
        ..
    }) = &status.confirm
    {
        let loc = crate::strings::locale();
        let title = rune_theme_codenomad::catalogue::format(
            loc,
            "settings.opencode.setup.legacy.title",
            &[("version", legacy.version.as_str())],
        );
        let desc = rune_theme_codenomad::catalogue::format(
            loc,
            "settings.opencode.setup.legacy.confirm",
            &[
                ("version", legacy.version.as_str()),
                ("path", legacy.path.as_str()),
            ],
        );
        let action_label = rune_theme_codenomad::catalogue::format(
            loc,
            "settings.opencode.setup.legacy.action",
            &[("version", legacy.version.as_str())],
        );
        let expected_legacy = legacy.clone();
        let accept = status_mut.clone();
        let start_install = start.clone();
        let cancel = status_mut.clone();
        let dismiss_modal = status_mut.clone();
        card = card.child(
            col()
                .key("opencode-legacy-confirm")
                .role("alertdialog")
                .label(&title)
                .description(&desc)
                .focus_return("opencode-install")
                .modal_tx(true, move |s: &mut S, _| {
                    dismiss_modal(s).confirm = None;
                })
                .full_width()
                .inset_surface()
                .pad(Space::Sm)
                .separate(Space::Sm)
                .child(text(&title).text_role(TextRole::Button).role("heading"))
                .child(text(&desc).text_role(TextRole::Small).wrap())
                .child(rune_theme_codenomad::button::confirm_footer(
                    chrome::secondary_action(
                        t("alertDialog.actions.cancel"),
                        false,
                        move |s: &mut S| {
                            cancel(s).confirm = None;
                        },
                    )
                    .key("opencode-legacy-confirm-cancel")
                    .autofocus(),
                    chrome::primary_action(
                        &action_label,
                        pending || !target_online,
                        move |s: &mut S| {
                            let st = accept(s);
                            let still_matches = st.confirm.as_ref().is_some_and(|c| {
                                c.kind == ConfirmKind::LegacyReplacement(expected_legacy.clone())
                            }) && st.value.as_ref().is_some_and(|v| {
                                v.legacy_replacement.as_ref() == Some(&expected_legacy)
                            });
                            st.confirm = None;
                            if still_matches {
                                start_install(s);
                            }
                        },
                    )
                    .key("opencode-legacy-confirm-proceed"),
                )),
        );
    }
    card = card.child(
        layout::action_row().child(
            chrome::secondary_action(
                t("settings.opencode.setup.check"),
                pending || !target_online,
                check,
            )
            .key("opencode-check"),
        ),
    );
    if let Some(snapshot) = &status.value {
        let mut detail_rows = vec![version(
            "settings.opencode.setup.minimum",
            snapshot.minimum.as_deref(),
        )];
        if snapshot.recommended != snapshot.minimum {
            detail_rows.push(version(
                "settings.opencode.setup.recommended",
                snapshot.recommended.as_deref(),
            ));
        }
        let mut details = col()
            .full_width()
            .separate(Space::Sm)
            .child(chrome::divided_rows(detail_rows));
        if let Some(alert_key) = extras.and_then(SetupExtras::incompatibility_alert_key) {
            details = details.child(rune_theme_codenomad::feedback::inline_error(t(alert_key)));
        }
        let toggle_details = status_mut.clone();
        card = card.child(chrome::disclosure(
            t("settings.opencode.setup.diagnostics"),
            status.details_open,
            details,
            move |s: &mut S| {
                let status = toggle_details(s);
                status.details_open = !status.details_open;
            },
        ));

        let expected_authority = status.authority.clone();
        let expected_binary = status.expected_binary(prefs);
        let can_restart = !status.failed
            && !action_pending
            && target_online
            && extras.is_some_and(|e| e.can_restart);
        let can_reload = extras.is_some_and(|e| e.can_reload);
        let reload_enabled = !status.failed && !pending && target_online && can_reload;

        let mut troubleshooting_body = col().full_width().separate(Space::Sm);
        let open_restart_confirm = status_mut.clone();
        let restart_authority = expected_authority.clone();
        let restart_binary = expected_binary.clone();
        let mut troubleshooting_actions = layout::action_row().child(
            chrome::secondary_action(
                t("settings.opencode.setup.restartTroubleshooting"),
                !can_restart,
                move |s: &mut S| {
                    open_restart_confirm(s).confirm = Some(ConfirmState {
                        kind: ConfirmKind::RestartTroubleshooting,
                        expected_authority: restart_authority.clone(),
                        expected_binary: restart_binary.clone(),
                    });
                },
            )
            .key("opencode-troubleshooting-restart"),
        );
        if can_reload {
            let open_reload_confirm = status_mut.clone();
            let reload_authority = expected_authority;
            let reload_binary = expected_binary;
            troubleshooting_actions = troubleshooting_actions.child(
                chrome::secondary_action(
                    t("settings.opencode.setup.reload"),
                    !reload_enabled,
                    move |s: &mut S| {
                        open_reload_confirm(s).confirm = Some(ConfirmState {
                            kind: ConfirmKind::ReloadConfig,
                            expected_authority: reload_authority.clone(),
                            expected_binary: reload_binary.clone(),
                        });
                    },
                )
                .key("opencode-troubleshooting-reload"),
            );
        }
        troubleshooting_body = troubleshooting_body.child(troubleshooting_actions);

        if let Some(confirm) = &status.confirm
            && let Some((desc_key, confirm_label_key, trigger_key, action)) = match confirm.kind {
                ConfirmKind::RestartTroubleshooting => Some((
                    "settings.opencode.setup.restartDescription",
                    "settings.opencode.setup.restartTroubleshooting",
                    "opencode-troubleshooting-restart",
                    ServiceAction::Restart,
                )),
                ConfirmKind::ReloadConfig => Some((
                    "settings.opencode.setup.reloadDescription",
                    "settings.opencode.setup.reload",
                    "opencode-troubleshooting-reload",
                    ServiceAction::Reload,
                )),
                ConfirmKind::LegacyReplacement(_) => None,
            }
        {
            let accept = status_mut.clone();
            let cancel = status_mut.clone();
            let dismiss_modal = status_mut.clone();
            let desc = t(desc_key);
            troubleshooting_body = troubleshooting_body.child(
                col()
                    .key("opencode-troubleshooting-confirm")
                    .role("alertdialog")
                    .label(t(confirm_label_key))
                    .description(desc)
                    .focus_return(trigger_key)
                    .modal_tx(true, move |s: &mut S, _| {
                        dismiss_modal(s).confirm = None;
                    })
                    .full_width()
                    .inset_surface()
                    .pad(Space::Sm)
                    .separate(Space::Sm)
                    .child(text(desc).text_role(TextRole::Small).wrap())
                    .child(rune_theme_codenomad::button::confirm_footer(
                        chrome::secondary_action(
                            t("alertDialog.actions.cancel"),
                            false,
                            move |s: &mut S| {
                                cancel(s).confirm = None;
                            },
                        )
                        .key("opencode-confirm-cancel")
                        .autofocus(),
                        chrome::primary_action(
                            t(confirm_label_key),
                            action_pending || !target_online,
                            move |s: &mut S| {
                                let st = accept(s);
                                st.confirm = None;
                                st.queued_action = Some(action);
                            },
                        )
                        .key("opencode-confirm-proceed"),
                    )),
            );
        }

        let toggle_troubleshooting = status_mut;
        card = card.child(
            chrome::disclosure(
                t("settings.opencode.setup.troubleshooting"),
                status.troubleshooting_open,
                troubleshooting_body,
                move |s: &mut S| {
                    let status = toggle_troubleshooting(s);
                    status.troubleshooting_open = !status.troubleshooting_open;
                    if !status.troubleshooting_open
                        && matches!(
                            status.confirm.as_ref().map(|c| &c.kind),
                            Some(ConfirmKind::RestartTroubleshooting | ConfirmKind::ReloadConfig)
                        )
                    {
                        status.confirm = None;
                    }
                },
            )
            .key("opencode-troubleshooting"),
        );
    }
    chrome::card(card)
}

fn version(label: &str, value: Option<&str>) -> El {
    chrome::info_row_plain(t(label), value.unwrap_or("—"), value.is_none())
}

pub(super) fn server_selector_view<S: 'static>(
    status: &Status,
    prefs: &Preferences,
    servers_support: ServersSupport,
    shared: &Rc<RefCell<Preferences>>,
    layers: &mut Vec<El>,
    access: fn(&mut S) -> &mut Status,
) -> Option<El> {
    status
        .remote
        .selector_view(prefs, servers_support, shared, layers, access)
}

pub(super) fn remote_status_view<S: 'static>(
    status: &Status,
    prefs: &Preferences,
    access: fn(&mut S) -> &mut Status,
) -> El {
    status.remote.status_card_view(prefs, access)
}

pub(super) fn executable_view<S: 'static>(
    status: &Status,
    prefs: &Preferences,
    shared: &Rc<RefCell<Preferences>>,
    wake: Option<rune::Waker>,
    access: fn(&mut S) -> &mut Status,
) -> El {
    status.executable.view(
        prefs,
        shared,
        status.value.as_ref(),
        status.service_flight.is_some(),
        wake,
        access,
    )
}

pub(super) fn login_start_view<S: 'static>(
    status: &Status,
    prefs: &Preferences,
    shared: &Rc<RefCell<Preferences>>,
    wake: Option<rune::Waker>,
    access: fn(&mut S) -> &mut Status,
) -> El {
    status.login_start.view_target(
        status.active_transport_generation(prefs).is_some(),
        shared,
        wake,
        access,
    )
}

pub(super) fn logs_action_view<S: 'static>(
    status: &Status,
    prefs: &Preferences,
    shared: &Rc<RefCell<Preferences>>,
    wake: Option<rune::Waker>,
    layers: &mut Vec<El>,
    access: fn(&mut S) -> &mut Status,
) -> El {
    status.logs.action_view(prefs, shared, wake, layers, access)
}

#[cfg(test)]
#[test]
fn opencode_status_card_renders_header_and_error_in_both_themes() {
    struct Harness {
        dark: bool,
        status: Status,
        prefs: Preferences,
    }
    fn find_role_name<'a>(
        node: &'a serde_json::Value,
        role: &str,
        name: &str,
    ) -> Option<&'a serde_json::Value> {
        if node["role"].as_str() == Some(role) && node["name"].as_str() == Some(name) {
            return Some(node);
        }
        node["children"]
            .as_array()?
            .iter()
            .find_map(|child| find_role_name(child, role, name))
    }

    for dark in [false, true] {
        let mut prefs = Preferences::default();
        prefs.fixture();
        prefs.fixture_locale("en");
        let mut status = Status::default();
        status.fixture();
        status.failed = true;
        let mut rt = rune::Runtime::new(
            Harness {
                dark,
                status,
                prefs,
            },
            |s, cx| {
                rune_theme_codenomad::settings::render(cx, s.dark, None, |_| {
                    crate::strings::with_locale("en", || {
                        view(
                            &s.status,
                            &s.prefs,
                            |_: &mut Harness| {},
                            |_: &mut Harness| {},
                            |s: &mut Harness| &mut s.status,
                        )
                    })
                })
            },
            (720.0, 560.0),
            rune::Env::new(dark, 1.0),
        );
        rt.frame(0.02);
        let tree_val = rt.accessibility_json();
        let tree = tree_val.to_string();
        assert!(tree.contains("\"role\":\"heading\""), "dark={dark}");
        assert!(tree.contains("\"role\":\"status\""), "dark={dark}");
        assert!(tree.contains("\"role\":\"alert\""), "dark={dark}");
        let (expected_title, expected_status) = crate::strings::with_locale("en", || {
            (
                t("settings.opencode.update.title"),
                t("settings.opencode.setup.disconnected"),
            )
        });
        let heading_bounds = find_role_name(&tree_val, "heading", expected_title)
            .expect("OpenCode card heading")["bounds"]
            .as_array()
            .unwrap();
        let status_bounds = find_role_name(&tree_val, "status", expected_status)
            .expect("OpenCode disconnected status")["bounds"]
            .as_array()
            .unwrap();
        let heading_bottom =
            heading_bounds[1].as_f64().unwrap() + heading_bounds[3].as_f64().unwrap();
        let status_top = status_bounds[1].as_f64().unwrap();
        assert!(
            status_top >= heading_bottom - 0.5,
            "OpenCode status line must render below the heading (dark={dark}): heading={heading_bounds:?} status={status_bounds:?}"
        );
    }
}

#[cfg(test)]
#[test]
fn opencode_connect_and_troubleshooting_confirm_and_dispatch() {
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    platform::block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let requests = std::sync::Arc::new(std::sync::Mutex::new(Vec::<(String, String)>::new()));
        let log = requests.clone();
        let connected = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let connected_srv = connected.clone();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let log = log.clone();
                let connected_srv = connected_srv.clone();
                tokio::spawn(async move {
                    let mut raw = Vec::new();
                    let mut tmp = [0u8; 4096];
                    let header_end = loop {
                        let Ok(n) = stream.read(&mut tmp).await else {
                            return;
                        };
                        if n == 0 {
                            return;
                        }
                        raw.extend_from_slice(&tmp[..n]);
                        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                            break pos + 4;
                        }
                    };
                    let head = String::from_utf8_lossy(&raw[..header_end]).into_owned();
                    let content_len = head
                        .lines()
                        .find_map(|line| {
                            let (k, v) = line.split_once(':')?;
                            k.eq_ignore_ascii_case("content-length")
                                .then(|| v.trim().parse::<usize>().ok())
                                .flatten()
                        })
                        .unwrap_or(0);
                    while raw.len() < header_end + content_len {
                        let Ok(n) = stream.read(&mut tmp).await else {
                            return;
                        };
                        if n == 0 {
                            break;
                        }
                        raw.extend_from_slice(&tmp[..n]);
                    }
                    let first = head.lines().next().unwrap_or_default().to_owned();
                    let body = String::from_utf8_lossy(
                        &raw[header_end..header_end + content_len.min(raw.len() - header_end)],
                    )
                    .into_owned();
                    log.lock().unwrap().push((first.clone(), body.clone()));
                    let reply = if first.starts_with("POST /api/opencode/service") {
                        connected_srv.store(true, std::sync::atomic::Ordering::SeqCst);
                        serde_json::json!({
                            "state": "ready",
                            "serviceState": "ready",
                            "currentVersion": "2.4.2",
                            "daemonVersion": "2.4.2",
                            "minimumVersion": "2.2.3",
                            "recommendedVersion": "2.4.2",
                            "canRestart": true,
                            "canReload": true
                        })
                    } else if connected_srv.load(std::sync::atomic::Ordering::SeqCst) {
                        serde_json::json!({
                            "state": "ready",
                            "serviceState": "ready",
                            "currentVersion": "2.4.2",
                            "daemonVersion": "2.4.2",
                            "minimumVersion": "2.2.3",
                            "recommendedVersion": "2.4.2",
                            "canRestart": true,
                            "canReload": true
                        })
                    } else {
                        serde_json::json!({
                            "state": "ready",
                            "serviceState": "stopped",
                            "currentVersion": "2.4.2",
                            "minimumVersion": "2.2.3",
                            "recommendedVersion": "2.4.2",
                            "canRestart": false,
                            "canReload": false
                        })
                    };
                    let bytes = reply.to_string();
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{bytes}",
                        bytes.len()
                    );
                    let _ = stream.write_all(response.as_bytes()).await;
                });
            }
        });

        let mut prefs = Preferences::default();
        prefs.fixture();
        prefs.fixture_locale("en");
        let backend =
            crate::backend::Backend::unauthenticated(&format!("http://127.0.0.1:{port}")).unwrap();
        prefs.bind(Some(backend));
        let wake: rune::Waker = std::sync::Arc::new(|| {});
        let mut status = Status::default();

        // Initial read observes disconnected ready executable -> offers Connect and continue.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while status.value.is_none() {
            status.step(&mut prefs, &wake);
            assert!(
                std::time::Instant::now() < deadline,
                "timed out reading initial status"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(status.extras.as_ref().unwrap().can_connect());

        struct Harness {
            status: Status,
            prefs: Preferences,
        }
        let mut rt = rune::Runtime::new(
            Harness { status, prefs },
            |s, cx| {
                rune_theme_codenomad::settings::render(cx, true, None, |_| {
                    crate::strings::with_locale("en", || {
                        view(
                            &s.status,
                            &s.prefs,
                            |_: &mut Harness| {},
                            |_: &mut Harness| {},
                            |s: &mut Harness| &mut s.status,
                        )
                    })
                })
            },
            (780.0, 640.0),
            rune::Env::new(true, 1.0),
        );
        rt.frame(0.02);
        let (x, y) = rt.find("opencode-connect").expect("connect button");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        loop {
            let mut connected = false;
            rt.update(|s, _| {
                s.status.step(&mut s.prefs, &wake);
                connected = s
                    .status
                    .extras
                    .as_ref()
                    .is_some_and(SetupExtras::is_connected);
            });
            if connected {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "timed out connecting");
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        rt.frame(0.02);
        assert!(rt.find("opencode-connect").is_none());

        // Open Troubleshooting disclosure, trigger Reload confirmation, verify modal autofocus
        // and Escape dismissal, then reopen, confirm, and observe reloaded feedback.
        rt.update(|s, _| {
            s.status.troubleshooting_open = true;
        });
        rt.frame(0.02);
        let (x, y) = rt
            .find("opencode-troubleshooting-reload")
            .expect("troubleshooting reload button");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);
        assert!(rt.find("opencode-troubleshooting-confirm").is_some());
        let mut focused = None;
        rt.update(|_, tx| focused = tx.focused().map(str::to_owned));
        assert_eq!(focused.as_deref(), Some("opencode-confirm-cancel"));
        rt.key(rune::Key::Escape.into());
        rt.frame(0.02);
        assert!(rt.find("opencode-troubleshooting-confirm").is_none());

        let (x, y) = rt
            .find("opencode-troubleshooting-reload")
            .expect("troubleshooting reload button after escape");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);
        assert!(rt.find("opencode-troubleshooting-confirm").is_some());
        let (x, y) = rt
            .find("opencode-confirm-proceed")
            .expect("confirm proceed");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        loop {
            let mut reloaded = false;
            rt.update(|s, _| {
                s.status.step(&mut s.prefs, &wake);
                reloaded = s.status.feedback == Some(Feedback::Reloaded);
            });
            if reloaded {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "timed out reloading");
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }

        let log = requests.lock().unwrap();
        assert!(log.iter().any(
            |(first, body)| first.starts_with("POST /api/opencode/service")
                && body.contains("\"restart\":false")
        ));
        assert!(log.iter().any(
            |(first, body)| first.starts_with("POST /api/opencode/service")
                && body.contains("\"reload\":true")
        ));
    });
}

#[cfg(test)]
#[test]
fn opencode_binary_change_cancels_in_flight_service_action_and_disables_selector_while_busy() {
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    platform::block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (service_hold_tx, service_hold_rx) = bounded::<()>(1);
        let (service_seen_tx, service_seen_rx) = bounded::<()>(1);
        let update_count = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let update_count_srv = update_count.clone();
        let server_binary = std::sync::Arc::new(std::sync::Mutex::new("opencode2".to_owned()));
        let server_binary_srv = server_binary.clone();

        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let hold_rx = service_hold_rx.clone();
                let seen_tx = service_seen_tx.clone();
                let updates = update_count_srv.clone();
                let bin = server_binary_srv.clone();
                tokio::spawn(async move {
                    let mut raw = Vec::new();
                    let mut tmp = [0u8; 4096];
                    let header_end = loop {
                        let Ok(n) = stream.read(&mut tmp).await else {
                            return;
                        };
                        if n == 0 {
                            return;
                        }
                        raw.extend_from_slice(&tmp[..n]);
                        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                            break pos + 4;
                        }
                    };
                    let head = String::from_utf8_lossy(&raw[..header_end]).into_owned();
                    let content_len = head
                        .lines()
                        .find_map(|line| {
                            let (k, v) = line.split_once(':')?;
                            k.eq_ignore_ascii_case("content-length")
                                .then(|| v.trim().parse::<usize>().ok())
                                .flatten()
                        })
                        .unwrap_or(0);
                    while raw.len() < header_end + content_len {
                        let Ok(n) = stream.read(&mut tmp).await else {
                            return;
                        };
                        if n == 0 {
                            break;
                        }
                        raw.extend_from_slice(&tmp[..n]);
                    }
                    let first = head.lines().next().unwrap_or_default().to_owned();
                    let body: serde_json::Value = if content_len > 0 {
                        serde_json::from_slice(
                            &raw[header_end..header_end + content_len.min(raw.len() - header_end)],
                        )
                        .unwrap_or(serde_json::Value::Null)
                    } else {
                        serde_json::Value::Null
                    };

                    let (status_code, reply) = if first.starts_with("GET /api/meta") {
                        (200, serde_json::json!({"version": "1.0.0"}))
                    } else if first.starts_with("GET /api/storage/config/ui") {
                        (200, serde_json::json!({}))
                    } else if first.starts_with("GET /api/storage/config/server") {
                        let current = bin.lock().unwrap().clone();
                        (
                            200,
                            serde_json::json!({"logLevel": "INFO", "opencodeBinary": current}),
                        )
                    } else if first.starts_with("PATCH /api/storage/config/server") {
                        if let Some(next) = body["opencodeBinary"].as_str() {
                            *bin.lock().unwrap() = next.to_owned();
                        }
                        let current = bin.lock().unwrap().clone();
                        (
                            200,
                            serde_json::json!({"logLevel": "INFO", "opencodeBinary": current}),
                        )
                    } else if first.starts_with("GET /api/storage/state/ui")
                        || first.starts_with("PATCH /api/storage/state/ui")
                    {
                        (
                            200,
                            serde_json::json!({
                                "opencodeBinaries": [
                                    {"path": "/alt/opencode2", "version": "2.4.3", "lastUsed": 10}
                                ]
                            }),
                        )
                    } else if first.starts_with("POST /api/storage/binaries/validate") {
                        (200, serde_json::json!({"valid": true, "version": "2.4.3"}))
                    } else if first.starts_with("POST /api/opencode/service") {
                        let _ = seen_tx.try_send(());
                        let _ = hold_rx.recv().await;
                        (
                            502,
                            serde_json::json!({"error": "OpenCode selection changed during activation"}),
                        )
                    } else if first.starts_with("GET /api/opencode/update") {
                        updates.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        (
                            200,
                            serde_json::json!({
                                "state": "ready",
                                "serviceState": "stopped",
                                "currentVersion": "2.4.2",
                                "minimumVersion": "2.2.3",
                                "recommendedVersion": "2.4.2",
                                "canRestart": false,
                                "canReload": false
                            }),
                        )
                    } else if first.starts_with("GET /api/opencode/login-start") {
                        (200, serde_json::json!({"state": "disabled"}))
                    } else {
                        (200, serde_json::json!({}))
                    };
                    let bytes = reply.to_string();
                    let reason = if status_code == 200 { "OK" } else { "ERR" };
                    let response = format!(
                        "HTTP/1.1 {status_code} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{bytes}",
                        bytes.len()
                    );
                    let _ = stream.write_all(response.as_bytes()).await;
                });
            }
        });

        let wake: rune::Waker = std::sync::Arc::new(|| {});
        let backend = crate::backend::Backend::connect(&format!("http://127.0.0.1:{port}"), "")
            .await
            .unwrap();
        let mut prefs = Preferences::default();
        prefs.bind(Some(backend));
        prefs.show_opencode();

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while !prefs.opencode_binary_available() {
            prefs.poll();
            assert!(
                std::time::Instant::now() < deadline,
                "timed out hydrating preferences"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }

        let mut status = Status::default();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while status.value.is_none() {
            prefs.poll();
            status.step(&mut prefs, &wake);
            assert!(
                std::time::Instant::now() < deadline,
                "timed out reading initial opencode status"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        let updates_before = update_count.load(std::sync::atomic::Ordering::SeqCst);

        // Start a Connect action and verify the executable selector is disabled while busy.
        status.queued_action = Some(ServiceAction::Connect);
        status.step(&mut prefs, &wake);
        assert!(status.service_flight.is_some());
        tokio::time::timeout(std::time::Duration::from_secs(2), service_seen_rx.recv())
            .await
            .expect("service POST seen")
            .unwrap();
        assert!(
            !status.executable.select_saved(&mut prefs, "/alt/opencode2"),
            "saved selection must be blocked while a service action is in flight"
        );

        let shared_prefs = Rc::new(RefCell::new(prefs));
        struct ExecHarness {
            status: Status,
            shared: Rc<RefCell<Preferences>>,
        }
        let mut rt = rune::Runtime::new(
            ExecHarness {
                status,
                shared: shared_prefs.clone(),
            },
            |s, cx| {
                let prefs = s.shared.borrow();
                rune_theme_codenomad::settings::render(cx, true, None, |_| {
                    crate::strings::with_locale("en", || {
                        executable_view(
                            &s.status,
                            &prefs,
                            &s.shared,
                            None,
                            |h: &mut ExecHarness| &mut h.status,
                        )
                    })
                })
            },
            (780.0, 480.0),
            rune::Env::new(true, 1.0),
        );
        rt.frame(0.02);
        let tree = rt.accessibility_json().to_string();
        assert!(
            tree.contains("\"disabled\""),
            "executable selector controls must be disabled during in-flight service action"
        );

        // Simulate the selected binary changing concurrently while the in-flight service POST
        // fails with 502; stepping must drop the stale flight without surfacing action_error
        // or stale feedback, and schedule a fresh status read.
        let mut status = Status::default();
        rt.update(|s, _| {
            status = std::mem::take(&mut s.status);
        });
        drop(rt);
        let mut prefs = Rc::try_unwrap(shared_prefs)
            .ok()
            .expect("single owner")
            .into_inner();
        assert!(prefs.select_opencode_binary("/alt/opencode2", None, 20));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while prefs.opencode_binary().as_deref() != Some("/alt/opencode2") {
            prefs.poll();
            assert!(
                std::time::Instant::now() < deadline,
                "timed out switching binary"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        status.feedback = Some(Feedback::Reloaded);
        status.queued_action = Some(ServiceAction::Restart);
        let _ = service_hold_tx.try_send(());
        tokio::time::sleep(std::time::Duration::from_millis(40)).await;

        status.step(&mut prefs, &wake);
        assert!(status.service_flight.is_none());
        assert!(status.queued_action.is_none());
        assert!(!status.action_error);
        assert!(status.feedback.is_none());

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while update_count.load(std::sync::atomic::Ordering::SeqCst) <= updates_before {
            prefs.poll();
            status.step(&mut prefs, &wake);
            assert!(
                std::time::Instant::now() < deadline,
                "timed out refreshing status after binary change"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(!status.action_error);
        assert!(status.feedback.is_none());
    });
}

#[cfg(test)]
#[test]
fn opencode_legacy_replacement_confirms_and_submits_replace_legacy_payload() {
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    platform::block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let requests = std::sync::Arc::new(std::sync::Mutex::new(Vec::<(String, String)>::new()));
        let log_srv = requests.clone();
        let replaced = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let replaced_srv = replaced.clone();

        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let log = log_srv.clone();
                let replaced = replaced_srv.clone();
                tokio::spawn(async move {
                    let mut raw = Vec::new();
                    let mut tmp = [0u8; 4096];
                    let header_end = loop {
                        let Ok(n) = stream.read(&mut tmp).await else {
                            return;
                        };
                        if n == 0 {
                            return;
                        }
                        raw.extend_from_slice(&tmp[..n]);
                        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                            break pos + 4;
                        }
                    };
                    let head = String::from_utf8_lossy(&raw[..header_end]).into_owned();
                    let content_len = head
                        .lines()
                        .find_map(|line| {
                            let (k, v) = line.split_once(':')?;
                            k.eq_ignore_ascii_case("content-length")
                                .then(|| v.trim().parse::<usize>().ok())
                                .flatten()
                        })
                        .unwrap_or(0);
                    while raw.len() < header_end + content_len {
                        let Ok(n) = stream.read(&mut tmp).await else {
                            return;
                        };
                        if n == 0 {
                            break;
                        }
                        raw.extend_from_slice(&tmp[..n]);
                    }
                    let first = head.lines().next().unwrap_or_default().to_owned();
                    let body = String::from_utf8_lossy(
                        &raw[header_end..header_end + content_len.min(raw.len() - header_end)],
                    )
                    .into_owned();
                    log.lock().unwrap().push((first.clone(), body.clone()));
                    let reply = if first.starts_with("GET /api/meta") {
                        serde_json::json!({"localRequest": true})
                    } else if first.starts_with("POST /api/opencode/update") {
                        replaced.store(true, std::sync::atomic::Ordering::SeqCst);
                        serde_json::json!({"success": true, "version": "2.4.2"})
                    } else if replaced.load(std::sync::atomic::Ordering::SeqCst) {
                        serde_json::json!({
                            "state": "ready",
                            "serviceState": "ready",
                            "currentVersion": "2.4.2",
                            "daemonVersion": "2.4.2",
                            "minimumVersion": "2.2.3",
                            "recommendedVersion": "2.4.2",
                            "latestVersion": "2.4.2",
                            "updateAvailable": false,
                            "canUpgrade": false,
                            "binaryPath": "/usr/local/bin/opencode"
                        })
                    } else {
                        serde_json::json!({
                            "state": "update_required",
                            "currentVersion": "1.15.1",
                            "minimumVersion": "2.2.3",
                            "recommendedVersion": "2.4.2",
                            "latestVersion": "2.4.2",
                            "updateAvailable": true,
                            "canUpgrade": true,
                            "binaryPath": "/usr/local/bin/opencode",
                            "legacyReplacement": {
                                "path": "/usr/local/bin/opencode",
                                "version": "1.15.1"
                            }
                        })
                    };
                    let bytes = reply.to_string();
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{bytes}",
                        bytes.len()
                    );
                    let _ = stream.write_all(response.as_bytes()).await;
                });
            }
        });

        let mut prefs = Preferences::default();
        prefs.fixture();
        prefs.fixture_locale("en");
        let backend =
            crate::backend::Backend::unauthenticated(&format!("http://127.0.0.1:{port}")).unwrap();
        prefs.bind(Some(backend));
        let wake: rune::Waker = std::sync::Arc::new(|| {});
        let mut status = Status::default();

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while status.value.is_none() {
            status.step(&mut prefs, &wake);
            assert!(
                std::time::Instant::now() < deadline,
                "timed out reading initial legacy status"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(status.value.as_ref().unwrap().can_upgrade);
        assert!(status.value.as_ref().unwrap().legacy_replacement.is_some());

        struct Harness {
            status: Status,
            prefs: Preferences,
            wake: rune::Waker,
        }
        let mut rt = rune::Runtime::new(
            Harness {
                status,
                prefs,
                wake: wake.clone(),
            },
            |s, cx| {
                rune_theme_codenomad::settings::render(cx, true, None, |_| {
                    crate::strings::with_locale("en", || {
                        view(
                            &s.status,
                            &s.prefs,
                            |h: &mut Harness| h.status.start(&mut h.prefs, Some(h.wake.clone())),
                            |_: &mut Harness| {},
                            |h: &mut Harness| &mut h.status,
                        )
                    })
                })
            },
            (780.0, 640.0),
            rune::Env::new(true, 1.0),
        );
        rt.frame(0.02);

        let (x, y) = rt.find("opencode-install").expect("legacy replace button");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);

        // Confirmation alertdialog appears using settings.opencode.setup.legacy.confirm, no POST yet.
        assert!(rt.find("opencode-legacy-confirm").is_some());
        let expected_confirm = rune_theme_codenomad::catalogue::format(
            "en",
            "settings.opencode.setup.legacy.confirm",
            &[("version", "1.15.1"), ("path", "/usr/local/bin/opencode")],
        );
        let tree = rt.accessibility_json().to_string();
        assert!(
            tree.contains(&expected_confirm),
            "confirmation dialog must display settings.opencode.setup.legacy.confirm"
        );
        assert!(
            !requests
                .lock()
                .unwrap()
                .iter()
                .any(|(first, _)| first.starts_with("POST /api/opencode/update")),
            "must not POST before user confirms"
        );

        // Cancel button autofocuses; Escape dismisses without posting.
        let mut focused = None;
        rt.update(|_, tx| focused = tx.focused().map(str::to_owned));
        assert_eq!(focused.as_deref(), Some("opencode-legacy-confirm-cancel"));
        rt.key(rune::Key::Escape.into());
        rt.frame(0.02);
        assert!(rt.find("opencode-legacy-confirm").is_none());

        // Reopen and confirm -> verifies local offer and POSTs replaceLegacy payload.
        let (x, y) = rt
            .find("opencode-install")
            .expect("legacy replace button after cancel");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);
        let (x, y) = rt
            .find("opencode-legacy-confirm-proceed")
            .expect("legacy confirm proceed");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);
        assert!(rt.find("opencode-legacy-confirm").is_none());

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        loop {
            let mut done = false;
            rt.update(|s, _| {
                s.prefs.poll();
                s.status.step(&mut s.prefs, &wake);
                done = !s.prefs.opencode_install.busy()
                    && s.status.value.as_ref().and_then(|v| v.current.as_deref()) == Some("2.4.2");
            });
            if done {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "timed out completing legacy replacement install"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }

        let log = requests.lock().unwrap();
        let (_, post_body) = log
            .iter()
            .find(|(first, _)| first.starts_with("POST /api/opencode/update"))
            .expect("POST /api/opencode/update");
        let parsed: serde_json::Value = serde_json::from_str(post_body).unwrap();
        assert_eq!(
            parsed,
            serde_json::json!({
                "replaceLegacy": {
                    "path": "/usr/local/bin/opencode",
                    "version": "1.15.1"
                }
            })
        );
    });
}
