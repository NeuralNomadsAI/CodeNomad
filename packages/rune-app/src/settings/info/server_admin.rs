//! Updates and process controls for the computer selected in Settings → Info.
use super::super::{
    Preferences,
    opencode::remote::{ServerPicker, ServersSupport, State as RemotePicker, Target},
};
use crate::{backend::Backend, platform, strings::t};
use codenomad_client::{
    Receiver, Sender, TryRecvError, bounded,
    settings::server_admin::{self, UpdateApply, UpdateCheck, UpdateTarget},
};
use rune::{El, Waker, col, text};
use rune_theme_codenomad::{
    Space, TextRole,
    layout::{self, Layout},
    settings as chrome,
};
use serde_json::Value;
use std::{cell::RefCell, rc::Rc};

enum AdminFlight {
    Update(Receiver<server_admin::Result<UpdateReply>>),
    Restart(Receiver<server_admin::Result<()>>),
    Shutdown(Receiver<server_admin::Result<()>>),
}

enum UpdateReply {
    Check(UpdateTarget, UpdateCheck),
    Apply(UpdateApply),
}

fn capable(meta: &Value, name: &str) -> bool {
    meta["capabilities"]
        .as_array()
        .is_some_and(|caps| caps.iter().any(|c| c == name))
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum AdminNotice {
    Checking,
    Updating,
    Restarting,
    Stopped,
    UpToDate,
    Available { next: String },
    Unavailable,
    Error(String),
}

#[derive(Default)]
pub(super) struct ServerAdmin {
    pub(super) picker: RemotePicker,
    remote_owner: Option<String>,
    remote_meta: Option<Value>,
    remote_meta_flight: Option<(Sender<()>, Receiver<Option<Value>>)>,
    remote_meta_failed: bool,
    remote_meta_refresh: bool,
    local_meta_refresh: bool,
    restart_wait: Option<Receiver<()>>,
    pub(super) awaiting_restart: bool,
    pub(super) expected_version: Option<String>,
    admin_owner: Option<String>,
    update_check: Option<(UpdateTarget, UpdateCheck)>,
    flight: Option<AdminFlight>,
    notice: Option<AdminNotice>,
    confirm_stop: bool,
    /// The stopped server was asked again: its answer means it is back.
    stop_probe: bool,
}

#[cfg(all(test, not(any(target_arch = "wasm32", mobile))))]
mod tests;

impl ServerAdmin {
    pub(super) fn is_local(&self) -> bool {
        self.picker.is_local()
    }

    fn update_target(&self, meta: &Value) -> Option<UpdateTarget> {
        // A desktop's own update is already in its Updates card. The same
        // selector position in a paired app names the computer it connects to.
        if capable(meta, "desktop-update")
            && (!self.is_local()
                || cfg!(any(mobile, target_arch = "wasm32"))
                || meta["localRequest"] == false)
        {
            Some(UpdateTarget::Desktop)
        } else {
            (meta["serverSelfUpdate"]["supported"] == true).then_some(UpdateTarget::Server)
        }
    }

    pub(super) fn reset_target(&mut self) {
        self.remote_owner = None;
        self.remote_meta = None;
        self.remote_meta_flight = None;
        self.remote_meta_failed = false;
        self.remote_meta_refresh = true;
        self.restart_wait = None;
        self.awaiting_restart = false;
        self.expected_version = None;
        self.stop_probe = false;
        self.local_meta_refresh = false;
        self.admin_owner = None;
        self.update_check = None;
        self.flight = None;
        self.notice = None;
        self.confirm_stop = false;
    }

    pub(super) fn metadata_finished(&mut self, success: bool) {
        if std::mem::take(&mut self.awaiting_restart) {
            self.expected_version = None;
            self.notice = (!success)
                .then(|| AdminNotice::Error(t("settings.info.connectivity.loadFailed").into()));
        } else if success
            && std::mem::take(&mut self.stop_probe)
            && self.notice == Some(AdminNotice::Stopped)
        {
            self.notice = None;
            self.restart_wait = None;
        }
    }

    pub(super) fn take_local_refresh(&mut self) -> bool {
        std::mem::take(&mut self.local_meta_refresh)
    }

    pub(super) fn active_backend<'a>(&'a self, prefs: &'a Preferences) -> Option<&'a Backend> {
        let ready = prefs.can_retry() && !prefs.transport_lost();
        if self.is_local() {
            prefs.backend.as_ref().filter(|_| ready)
        } else {
            self.picker.backend().filter(|_| ready)
        }
    }

    pub(super) fn poll(
        &mut self,
        prefs: &Preferences,
        servers_support: ServersSupport,
        wake: &Waker,
        local_meta: Option<&Value>,
    ) -> bool {
        let mut changed = self.picker.sync(prefs, servers_support, wake);
        let target_backend = self.active_backend(prefs).cloned();
        let target_id = target_backend.as_ref().map(|b| b.client_id.as_str());

        if let Some(rx) = &self.restart_wait
            && !matches!(rx.try_recv(), Err(TryRecvError::Empty))
        {
            self.restart_wait = None;
            if self.notice == Some(AdminNotice::Stopped) {
                // Still connected: the server is back, or its loss is not noticed yet.
                if target_id.is_some() {
                    self.stop_probe = true;
                    self.local_meta_refresh = true;
                    self.schedule_post_restart_refresh(wake);
                }
            } else {
                self.awaiting_restart = true;
                self.update_check = None;
                if self.is_local() {
                    self.local_meta_refresh = true;
                } else {
                    self.remote_meta = None;
                    self.remote_meta_flight = None;
                    self.remote_meta_refresh = true;
                }
            }
            changed = true;
        }

        if !self.is_local() {
            if target_id != self.remote_owner.as_deref() {
                self.remote_owner = target_id.map(str::to_owned);
                self.remote_meta = None;
                self.remote_meta_flight = None;
                self.remote_meta_failed = false;
                self.remote_meta_refresh = true;
                self.restart_wait = None;
                changed = true;
            }
            if let Some((_, rx)) = &self.remote_meta_flight
                && let result @ (Ok(_) | Err(TryRecvError::Closed)) = rx.try_recv()
            {
                self.remote_meta_flight = None;
                let value = result.ok().flatten();
                self.remote_meta_failed = value.is_none();
                self.metadata_finished(value.is_some());
                if let Some(value) = value {
                    self.remote_meta = Some(value);
                }
                changed = true;
            }
            if let Some(backend) = target_backend.as_ref()
                && self.remote_meta_flight.is_none()
                && std::mem::take(&mut self.remote_meta_refresh)
            {
                self.remote_meta_flight = Some(super::read_meta(
                    backend,
                    wake,
                    self.awaiting_restart,
                    self.expected_version.clone(),
                ));
                changed = true;
            }
        }

        if target_id != self.admin_owner.as_deref() {
            if target_id.is_none() && self.is_local() && self.notice == Some(AdminNotice::Updating)
            {
                // The event stream can disconnect before the install reply.
                self.notice = Some(AdminNotice::Checking);
                self.schedule_post_restart_refresh(wake);
            }
            self.admin_owner = target_id.map(str::to_owned);
            self.update_check = None;
            self.confirm_stop = false;
            // A stop drops the connection, sometimes before its reply is read: keep both
            // until a connection returns.
            let stopping = matches!(self.flight, Some(AdminFlight::Shutdown(_)))
                || self.notice == Some(AdminNotice::Stopped);
            if target_id.is_some() || !stopping {
                self.flight = None;
                if stopping || (!self.awaiting_restart && self.restart_wait.is_none()) {
                    self.notice = None;
                }
            }
            changed = true;
        }

        if let Some(flight) = &self.flight {
            let done = match flight {
                AdminFlight::Update(rx) => match rx.try_recv() {
                    Ok(res) => {
                        match res {
                            Ok(UpdateReply::Check(target, check)) => {
                                self.notice = if !check.supported {
                                    Some(AdminNotice::Unavailable)
                                } else if check.status.as_deref() == Some("available")
                                    && let Some(next) = check.next_version.clone()
                                {
                                    Some(AdminNotice::Available { next })
                                } else {
                                    Some(AdminNotice::UpToDate)
                                };
                                self.update_check = Some((target, check));
                            }
                            Ok(UpdateReply::Apply(outcome)) => {
                                if outcome.restarting {
                                    self.expected_version =
                                        outcome.to.or(self.expected_version.take());
                                    self.notice = Some(AdminNotice::Restarting);
                                    if !self.is_local() {
                                        self.remote_meta = None;
                                    }
                                    self.schedule_post_restart_refresh(wake);
                                } else if outcome.outcome == "up_to_date" {
                                    self.notice = Some(AdminNotice::UpToDate);
                                } else if let Some(next) = outcome.to {
                                    self.notice = Some(AdminNotice::Available { next });
                                } else {
                                    self.notice = None;
                                }
                            }
                            Err(server_admin::Error::InProgress) => {
                                self.notice =
                                    Some(AdminNotice::Error(t("releases.desktop.busy").into()));
                            }
                            Err(server_admin::Error::Unavailable(Some(code)))
                                if code == "offer_changed" =>
                            {
                                self.notice = None;
                            }
                            Err(server_admin::Error::Transport)
                                if self.notice == Some(AdminNotice::Updating) =>
                            {
                                self.notice = Some(AdminNotice::Checking);
                                self.schedule_post_restart_refresh(wake);
                            }
                            Err(server_admin::Error::Unavailable(_)) => {
                                self.notice = Some(AdminNotice::Unavailable);
                            }
                            Err(server_admin::Error::Server(msg)) => {
                                self.notice = Some(AdminNotice::Error(msg));
                            }
                            Err(_) => {
                                self.notice = Some(AdminNotice::Error(
                                    t("settings.info.actions.failed").to_owned(),
                                ));
                            }
                        }
                        true
                    }
                    Err(TryRecvError::Closed) => {
                        self.notice = Some(AdminNotice::Error(
                            t("settings.info.actions.failed").to_owned(),
                        ));
                        true
                    }
                    Err(TryRecvError::Empty) => false,
                },
                AdminFlight::Restart(rx) | AdminFlight::Shutdown(rx) => match rx.try_recv() {
                    Ok(res) => {
                        match res {
                            Ok(()) => {
                                self.notice = Some(match flight {
                                    AdminFlight::Shutdown(_) => AdminNotice::Stopped,
                                    _ => AdminNotice::Restarting,
                                });
                                if !self.is_local() {
                                    self.remote_meta = None;
                                }
                                // A stopped remote server offers Retry instead.
                                if self.is_local() || self.notice == Some(AdminNotice::Restarting) {
                                    self.schedule_post_restart_refresh(wake);
                                }
                            }
                            Err(server_admin::Error::Server(msg)) => {
                                self.notice = Some(AdminNotice::Error(msg));
                            }
                            Err(_) => {
                                self.notice = Some(AdminNotice::Error(
                                    t("settings.info.actions.failed").to_owned(),
                                ));
                            }
                        }
                        true
                    }
                    Err(TryRecvError::Closed) => {
                        self.notice = Some(AdminNotice::Error(
                            t("settings.info.actions.failed").to_owned(),
                        ));
                        true
                    }
                    Err(TryRecvError::Empty) => false,
                },
            };
            if done {
                self.flight = None;
                if self.restart_wait.is_none() {
                    self.expected_version = None;
                }
                changed = true;
            }
        }

        let active_meta = if self.is_local() {
            local_meta
        } else {
            self.remote_meta.as_ref()
        };
        if self.flight.is_none()
            && self.restart_wait.is_none()
            && !self.awaiting_restart
            && self.update_check.is_none()
            && self.notice.is_none()
            && let Some(meta) = active_meta
            && let Some(target) = self.update_target(meta)
            && let Some(backend) = target_backend
        {
            self.start_check(backend, target, wake.clone());
            changed = true;
        }
        changed
    }

    fn schedule_post_restart_refresh(&mut self, wake: &Waker) {
        let (out, rx) = bounded(1);
        self.restart_wait = Some(rx);
        let wake = wake.clone();
        platform::spawn(async move {
            platform::sleep(std::time::Duration::from_secs(3)).await;
            if out.send(()).await.is_ok() {
                wake();
            }
        });
    }

    fn start_check(&mut self, backend: Backend, target: UpdateTarget, wake: Waker) {
        if self.flight.is_some() {
            return;
        }
        let (out, rx) = bounded(1);
        self.update_check = None;
        self.flight = Some(AdminFlight::Update(rx));
        self.notice = Some(AdminNotice::Checking);
        platform::spawn(async move {
            let res = server_admin::check_update(&backend, target)
                .await
                .map(|check| UpdateReply::Check(target, check));
            if out.send(res).await.is_ok() {
                wake();
            }
        });
    }

    fn start_apply(&mut self, backend: Backend, target: UpdateTarget, wake: Waker) {
        if self.flight.is_some() || self.admin_owner.as_deref() != Some(&backend.client_id) {
            return;
        }
        let offer = self
            .update_check
            .take()
            .filter(|(checked, _)| *checked == target)
            .map(|(_, check)| check);
        self.expected_version = offer.as_ref().and_then(|check| check.next_version.clone());
        let (out, rx) = bounded(1);
        self.flight = Some(AdminFlight::Update(rx));
        self.notice = Some(AdminNotice::Updating);
        platform::spawn(async move {
            let res = server_admin::apply_update(&backend, target, offer.as_ref())
                .await
                .map(UpdateReply::Apply);
            if out.send(res).await.is_ok() {
                wake();
            }
        });
    }

    fn start_restart(&mut self, backend: Backend, wake: Waker) {
        if self.flight.is_some() {
            return;
        }
        let (out, rx) = bounded(1);
        self.flight = Some(AdminFlight::Restart(rx));
        self.notice = Some(AdminNotice::Restarting);
        platform::spawn(async move {
            let res = server_admin::restart(&backend).await;
            if out.send(res).await.is_ok() {
                wake();
            }
        });
    }

    fn start_shutdown(&mut self, backend: Backend, wake: Waker) {
        if self.flight.is_some() {
            return;
        }
        let (out, rx) = bounded(1);
        self.flight = Some(AdminFlight::Shutdown(rx));
        self.notice = None;
        self.confirm_stop = false;
        platform::spawn(async move {
            let res = server_admin::shutdown(&backend).await;
            if out.send(res).await.is_ok() {
                wake();
            }
        });
    }

    pub(super) fn controls_card<S: 'static>(
        &self,
        meta: &Value,
        shared: &Rc<RefCell<Preferences>>,
        layers: &mut Vec<El>,
        access: fn(&mut S) -> Option<&mut super::Info>,
    ) -> Option<El> {
        let update = self.update_target(meta);
        let desktop = update == Some(UpdateTarget::Desktop);
        let can_restart = capable(meta, "server-restart");
        let can_stop = capable(meta, "server-shutdown");
        if update.is_none() && !can_restart && !can_stop && self.is_local() {
            return None;
        }
        let busy = self.flight.is_some()
            || self.restart_wait.is_some()
            || self.awaiting_restart
            || matches!(
                self.notice,
                Some(AdminNotice::Restarting | AdminNotice::Stopped)
            );
        let mut rows = col().full_width().separate(Space::Sm);
        if !self.is_local() {
            if let Some(version) = super::value_text(&meta["serverVersion"]) {
                rows = rows.child(chrome::info_row(
                    t("settings.info.version.server"),
                    version,
                    false,
                ));
            }
            if let Some(os) = super::connectivity::server_os(meta) {
                rows = rows.child(chrome::info_row(t("settings.info.server.os"), os, false));
            }
            if let Some(arch) = super::value_text(&meta["system"]["arch"]) {
                rows = rows.child(chrome::info_row(
                    t("settings.info.server.arch"),
                    arch,
                    false,
                ));
            }
            if let Some(root) = super::value_text(&meta["workspaceRoot"]) {
                rows = rows.child(chrome::info_row(
                    t("settings.info.server.root"),
                    root,
                    false,
                ));
            }
        }
        if (!self.is_local() || desktop)
            && let Some(host) = super::value_text(&meta["system"]["hostname"])
        {
            rows = rows.child(chrome::info_row(
                t("settings.info.server.hostname"),
                host,
                false,
            ));
        }
        if let Some(notice) = &self.notice {
            let line = match notice {
                AdminNotice::Checking => text(t("releases.desktop.checking"))
                    .text_role(TextRole::Small)
                    .role("status"),
                AdminNotice::Updating => text(t("releases.desktop.downloading"))
                    .text_role(TextRole::Small)
                    .role("status"),
                AdminNotice::Restarting => text(t("settings.info.server.restarting"))
                    .text_role(TextRole::Small)
                    .role("status"),
                AdminNotice::Stopped => text(t("loadingScreen.status.stopped"))
                    .text_role(TextRole::Small)
                    .role("status"),
                AdminNotice::UpToDate => text(t("releases.desktop.current"))
                    .text_role(TextRole::Small)
                    .role("status"),
                AdminNotice::Available { next } if desktop => {
                    text(t("releases.desktop.available").replace("{version}", next))
                        .text_role(TextRole::Small)
                        .wrap()
                        .role("status")
                }
                AdminNotice::Available { next } => {
                    text(format!("{}: {next}", t("settings.info.updates.latest")))
                        .text_role(TextRole::Small)
                        .role("status")
                }
                AdminNotice::Unavailable => text(t("settings.info.server.updateUnavailable"))
                    .text_role(TextRole::Small)
                    .role("status"),
                AdminNotice::Error(msg) => rune_theme_codenomad::feedback::inline_error(msg),
            };
            rows = rows.child(line);
        } else if update.is_none() && !self.is_local() {
            rows = rows.child(
                text(t("settings.info.server.updateUnavailable"))
                    .text_role(TextRole::Small)
                    .role("status"),
            );
        }

        let mut actions = layout::action_row();
        if let Some(target) = update {
            let update_shared = shared.clone();
            let owner = self.admin_owner.clone();
            let shown = self.update_check.clone();
            let update_disabled = busy
                || matches!(self.notice, Some(AdminNotice::UpToDate))
                || desktop && !matches!(self.notice, Some(AdminNotice::Available { .. }));
            actions = actions.child(
                chrome::primary_action(
                    t(if desktop {
                        "settings.info.server.updateApp"
                    } else {
                        "settings.info.server.update"
                    }),
                    update_disabled,
                    move |s: &mut S| {
                        let Some(info) = access(s) else { return };
                        let prefs = update_shared.borrow();
                        if info.server_admin.admin_owner == owner
                            && info.server_admin.update_check == shown
                            && let Some(backend) = info.server_admin.active_backend(&prefs).cloned()
                            && let Some(wake) =
                                prefs.window_wake.clone().or(prefs.main_wake.clone())
                        {
                            info.server_admin.start_apply(backend, target, wake);
                        }
                    },
                )
                .key("info-server-update"),
            );
            let check_shared = shared.clone();
            actions = actions.child(
                chrome::secondary_action(
                    t("settings.info.updates.refresh"),
                    busy,
                    move |s: &mut S| {
                        let Some(info) = access(s) else { return };
                        let prefs = check_shared.borrow();
                        if let Some(backend) = info.server_admin.active_backend(&prefs).cloned()
                            && let Some(wake) =
                                prefs.window_wake.clone().or(prefs.main_wake.clone())
                        {
                            info.server_admin.start_check(backend, target, wake);
                        }
                    },
                )
                .key("info-server-update-check"),
            );
        }
        if can_restart {
            let restart_shared = shared.clone();
            actions = actions.child(
                chrome::secondary_action(
                    t("settings.info.server.restart"),
                    busy,
                    move |s: &mut S| {
                        let Some(info) = access(s) else { return };
                        let prefs = restart_shared.borrow();
                        if let Some(backend) = info.server_admin.active_backend(&prefs).cloned()
                            && let Some(wake) =
                                prefs.window_wake.clone().or(prefs.main_wake.clone())
                        {
                            info.server_admin.start_restart(backend, wake);
                        }
                    },
                )
                .key("info-server-restart"),
            );
        }
        if can_stop {
            actions = actions.child(
                layout::danger_button(t("settings.info.server.stop"), busy, move |s: &mut S| {
                    if let Some(info) = access(s) {
                        info.server_admin.confirm_stop = true;
                    }
                })
                .key("info-server-stop"),
            );
        }
        if update.is_some() || can_restart || can_stop {
            rows = rows.child(actions);
        }
        if can_stop && self.confirm_stop {
            let stop_shared = shared.clone();
            layers.push(layout::confirmation_danger(
                t("settings.info.server.stop.confirm"),
                t("alertDialog.actions.cancel"),
                t("settings.info.server.stop"),
                move |s: &mut S, accept, _| {
                    let Some(info) = access(s) else { return };
                    info.server_admin.confirm_stop = false;
                    let prefs = stop_shared.borrow();
                    if accept
                        && let Some(backend) = info.server_admin.active_backend(&prefs).cloned()
                        && let Some(wake) = prefs.window_wake.clone().or(prefs.main_wake.clone())
                    {
                        info.server_admin.start_shutdown(backend, wake);
                    }
                },
            ));
        }
        Some(chrome::card(rows))
    }

    pub(super) fn remote_view<S: 'static>(
        &self,
        prefs: &Preferences,
        shared: &Rc<RefCell<Preferences>>,
        layers: &mut Vec<El>,
        access: fn(&mut S) -> Option<&mut super::Info>,
        edit: fn(&mut S) -> &mut super::Info,
    ) -> El {
        if !self.picker.ready() {
            return self.picker.status_card_view(prefs, edit);
        }
        if let Some(meta) = &self.remote_meta {
            return self
                .controls_card(meta, shared, layers, access)
                .unwrap_or_else(rune::el);
        }
        if matches!(self.notice, Some(AdminNotice::Restarting)) {
            return chrome::card(
                text(t("settings.info.server.restarting"))
                    .text_role(TextRole::Small)
                    .role("status"),
            );
        }
        let stopped = self.notice == Some(AdminNotice::Stopped);
        if stopped || self.remote_meta_failed {
            let retry_shared = shared.clone();
            return chrome::card(
                layout::action_row()
                    .child(if stopped {
                        text(t("loadingScreen.status.stopped"))
                            .text_role(TextRole::Small)
                            .role("status")
                    } else {
                        rune_theme_codenomad::feedback::inline_error(t(
                            "settings.info.connectivity.loadFailed",
                        ))
                    })
                    .child(chrome::secondary_action(
                        t("sessionList.loadError.retry"),
                        false,
                        move |s: &mut S| {
                            let Some(info) = access(s) else { return };
                            info.server_admin.notice = None;
                            info.server_admin.remote_meta_failed = false;
                            info.server_admin.remote_meta_refresh = true;
                            if let Some(wake) = retry_shared
                                .borrow()
                                .window_wake
                                .as_ref()
                                .or(retry_shared.borrow().main_wake.as_ref())
                            {
                                wake();
                            }
                        },
                    )),
            );
        }
        chrome::card(rune_theme_codenomad::loading::status(t("rune.loading")))
    }
}

impl super::Info {
    #[cfg(test)]
    pub fn poll(&mut self, prefs: &Preferences, wake: &Waker) -> bool {
        self.poll_with_servers(prefs, ServersSupport::Unsupported, wake)
    }

    pub fn dismiss_picker(&mut self) -> bool {
        self.server_admin.picker.dismiss_picker()
    }

    #[cfg(test)]
    pub fn view<S: 'static>(
        &self,
        shared: &Rc<RefCell<Preferences>>,
        layers: &mut Vec<El>,
        access: fn(&mut S) -> Option<&mut super::Info>,
        remote: Option<fn(&mut S)>,
    ) -> El {
        self.local_view(shared, layers, access, remote)
    }

    pub(in crate::settings) fn view_with_servers<S: 'static>(
        &self,
        shared: &Rc<RefCell<Preferences>>,
        servers_support: ServersSupport,
        layers: &mut Vec<El>,
        access: fn(&mut S) -> Option<&mut super::Info>,
        edit: fn(&mut S) -> &mut super::Info,
        remote: Option<fn(&mut S)>,
    ) -> El {
        let prefs = shared.borrow();
        let selector =
            self.server_admin
                .picker
                .selector_view(&prefs, servers_support, shared, layers, edit);
        let body = if self.server_admin.is_local() {
            drop(prefs);
            self.local_view(shared, layers, access, remote)
        } else {
            self.server_admin
                .remote_view(&prefs, shared, layers, access, edit)
        };
        if let Some(selector) = selector {
            col()
                .full_width()
                .separate(Space::Md)
                .child(selector)
                .child(body)
        } else {
            body
        }
    }
}

impl ServerPicker for super::Info {
    const KEY: &'static str = "info-server";

    fn picker(&mut self) -> &mut RemotePicker {
        &mut self.server_admin.picker
    }

    fn choose(&mut self, prefs: &mut Preferences, target: Target) {
        if self.server_admin.flight.is_some() {
            self.server_admin.picker.dismiss_picker();
            return;
        }
        if self.server_admin.picker.preselect(prefs, target) {
            self.server_admin.reset_target();
        }
    }

    fn retry(&mut self) {
        self.server_admin.reset_target();
        self.server_admin.picker.retry();
    }
}
