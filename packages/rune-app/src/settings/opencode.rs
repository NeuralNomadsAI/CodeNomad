use super::Preferences;
mod executable;
pub(super) mod install;
pub(super) mod logging;
mod login_start;
mod logs;
mod poll;
pub(super) mod remote;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod remote_recovery_tests;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod remote_tests;
mod service;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
mod view;
use crate::backend::Backend;
#[cfg(all(test, not(target_arch = "wasm32")))]
use crate::platform;
#[cfg(all(test, not(target_arch = "wasm32")))]
use codenomad_client::bounded;
use codenomad_client::{
    Receiver, Sender,
    settings::{OpenCodeStatus, servers::RemoteAdmissionError},
};
pub(super) use remote::ServersSupport;
use rune::El;
#[cfg(all(test, not(target_arch = "wasm32")))]
use rune::col;
#[cfg(all(test, not(target_arch = "wasm32")))]
use rune_theme_codenomad::layout::Layout;
use service::{ConfirmKind, Feedback, ParsedStatus, ServiceAction, SetupExtras};
pub(crate) use service::{Restart, Restarted, Service, read_service};
use std::{cell::RefCell, rc::Rc};
pub(super) use view::view;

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

/// The admitted server's preferences, left again once the page drops them.
struct Bound {
    profile: String,
    prefs: Rc<RefCell<Preferences>>,
}

impl Drop for Bound {
    fn drop(&mut self) {
        self.prefs.borrow_mut().leave_server();
    }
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
    /// A service action or an install was out at the last step.
    acting: bool,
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
    bound: Option<Bound>,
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

    /// Whose executable and log level the page shows: this computer's, or the selected server's.
    /// `None` until that server's preferences are bound.
    pub(super) fn owner<'a>(
        &'a self,
        home: &'a Rc<RefCell<Preferences>>,
    ) -> Option<&'a Rc<RefCell<Preferences>>> {
        if self.is_local() {
            return Some(home);
        }
        let profile = self.remote.profile().filter(|_| self.remote.ready())?;
        self.bound
            .as_ref()
            .filter(|bound| bound.profile == profile.id)
            .map(|bound| &bound.prefs)
    }

    /// Changes when the page moves to another server's preferences.
    pub(super) fn destination(&self) -> Option<*const RefCell<Preferences>> {
        self.bound.as_ref().map(|bound| Rc::as_ptr(&bound.prefs))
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
        // No draft, validation or log ever crosses from one server to another.
        self.executable = executable::State::default();
        self.logs = logs::State::default();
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
            self.bound = None;
            self.reset_runtime(None);
        }
    }

    fn note_remote_failure(&mut self, error: RemoteAdmissionError) {
        if self.remote.note_failure(error) {
            self.bound = None;
            self.reset_runtime(None);
        }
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
        .map(|card| card.key("opencode-server-card"))
}

pub(super) fn remote_status_view<S: 'static>(
    status: &Status,
    prefs: &Preferences,
    access: fn(&mut S) -> &mut Status,
) -> El {
    status
        .remote
        .status_card_view(prefs, access)
        .key("opencode-remote-status-card")
}

pub(super) fn executable_view<S: 'static>(
    status: &Status,
    prefs: &Preferences,
    shared: &Rc<RefCell<Preferences>>,
    wake: Option<rune::Waker>,
    access: fn(&mut S) -> &mut Status,
) -> El {
    status
        .executable
        .view(
            prefs,
            shared,
            status.value.as_ref(),
            status.service_flight.is_some() || status.active_install(prefs).busy(),
            wake,
            access,
        )
        .key("opencode-executable-card")
}

pub(super) fn login_start_view<S: 'static>(
    status: &Status,
    prefs: &Preferences,
    shared: &Rc<RefCell<Preferences>>,
    wake: Option<rune::Waker>,
    access: fn(&mut S) -> &mut Status,
) -> El {
    status
        .login_start
        .view_target(
            status.active_transport_generation(prefs).is_some(),
            shared,
            wake,
            access,
        )
        .key("opencode-login-start-card")
}

pub(super) fn logs_action_view<S: 'static>(
    status: &Status,
    prefs: &Preferences,
    shared: &Rc<RefCell<Preferences>>,
    wake: Option<rune::Waker>,
    layers: &mut Vec<El>,
    access: fn(&mut S) -> &mut Status,
) -> El {
    let target_enabled = if status.is_local() {
        prefs.opencode_binary_available()
    } else {
        status.remote_ready() && status.active_backend(prefs).is_some()
    };
    status
        .logs
        .action_view(prefs, target_enabled, shared, wake, layers, access)
}
