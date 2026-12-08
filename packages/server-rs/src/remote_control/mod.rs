//! Remote Control tunnel lifecycle, launch resume, owner lease and local control routes.
pub mod cli_pair;
pub mod ingress;
pub mod lease;
pub mod tunnel;

#[cfg(test)]
mod tests;

use std::{
    collections::HashMap,
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

use axum::{
    Json,
    extract::State,
    http::{HeaderMap, StatusCode as Status},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::{
    Shared,
    auth::devices::{self, direct_origin},
    shared::panic_guard::{Lock, Rw},
};
use ingress::RemoteIngress;
use lease::OwnerLease;
use tunnel::{OpenRequest, TunnelOpener, TunnelSession, TunnelState};

pub const REMOTE_CONTROL_DISABLED: &str = "Remote Control is disabled by the administrator";
const START_REQUEST_HEADER: &str = "x-codenomad-remote-start";
const MAX_CANCELLED_STARTS: usize = 128;

struct ActiveTunnel {
    id: u64,
    generation: u64,
    hostname: String,
    url: String,
    session: Arc<dyn TunnelSession>,
    watch_cancel: CancellationToken,
}

struct InFlightStart {
    generation: u64,
    cancel: CancellationToken,
    result: watch::Receiver<Option<Result<Arc<ActiveTunnel>, String>>>,
    cleanup: watch::Receiver<bool>,
}

#[derive(Default)]
struct ManagerState {
    generation: u64,
    next_tunnel_id: u64,
    next_close_id: u64,
    active_starts: usize,
    shutting_down: bool,
    enabled: bool,
    error: Option<String>,
    last_connected_at: Option<String>,
    tunnel: Option<Arc<ActiveTunnel>>,
    cli_pairing_enabled: bool,
    cli_pairing: Option<cli_pair::Registration>,
    starting: Option<InFlightStart>,
    start_request: Option<Uuid>,
    pending_start_request: Option<Uuid>,
    cancelled_starts: HashMap<Uuid, Instant>,
    closing: Option<(u64, watch::Receiver<bool>)>,
}

impl ManagerState {
    fn take_tunnel(&mut self) -> Option<Arc<ActiveTunnel>> {
        self.cli_pairing = None;
        let tunnel = self.tunnel.take();
        if let Some(active) = &tunnel {
            active.watch_cancel.cancel();
        }
        tunnel
    }

    fn register_closing(&mut self, rx: watch::Receiver<bool>) -> (u64, Option<watch::Receiver<bool>>) {
        self.next_close_id = self.next_close_id.wrapping_add(1);
        let id = self.next_close_id;
        let prev = self.closing.replace((id, rx)).map(|(_, prev_rx)| prev_rx);
        (id, prev)
    }

    fn finish_closing(&mut self, close_id: u64) {
        if self.closing.as_ref().is_some_and(|(id, _)| *id == close_id) {
            self.closing = None;
        }
    }

    fn prune_cancelled_starts(&mut self) {
        self.cancelled_starts.retain(|_, time| time.elapsed() < tunnel::START_TIMEOUT);
    }
}

struct CleanupGuard(watch::Sender<bool>);
impl Drop for CleanupGuard {
    fn drop(&mut self) {
        let _ = self.0.send(true);
    }
}

struct PendingStartGuard {
    app: Shared,
    request: Option<Uuid>,
}
impl Drop for PendingStartGuard {
    fn drop(&mut self) {
        if let Some(id) = self.request {
            let mut state = self.app.remote_control.state.lock().unwrap();
            if state.pending_start_request == Some(id) {
                state.pending_start_request = None;
            }
        }
    }
}

struct CancelOnDrop(CancellationToken);
impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

/// Ensures `state.starting`, `active_starts`, `result_tx`, lease, and ingress settle even if the
/// start task panics.
struct StartingGuard {
    app: Shared,
    generation: u64,
    result_tx: watch::Sender<Option<Result<Arc<ActiveTunnel>, String>>>,
    settled: bool,
    _cleanup: CleanupGuard,
}

impl StartingGuard {
    async fn finish(mut self, outcome: Result<Arc<ActiveTunnel>, String>) {
        self.settled = true;
        {
            let mut state = self.app.remote_control.state.lock().unwrap();
            state.active_starts = state.active_starts.saturating_sub(1);
            if state.starting.as_ref().is_some_and(|s| s.generation == self.generation) {
                state.starting = None;
            }
        }
        Manager::release_lease_if_idle_async(&self.app).await;
        let _ = self.result_tx.send(Some(outcome));
    }
}

impl Drop for StartingGuard {
    fn drop(&mut self) {
        if self.settled {
            return;
        }
        let msg = "Remote Control start aborted".to_owned();
        let _ = self.result_tx.send(Some(Err(msg.clone())));
        let (cleanup_info, check_idle) = {
            let mut state = self.app.remote_control.state.lock().unwrap();
            state.active_starts = state.active_starts.saturating_sub(1);
            if state.starting.as_ref().is_some_and(|s| s.generation == self.generation) {
                state.starting = None;
            }
            if state.generation == self.generation {
                if state.enabled {
                    state.enabled = false;
                    state.cli_pairing = None;
                    state.error = Some(msg);
                }
                let (close_tx, close_rx) = watch::channel(false);
                let (close_id, prev_closing) = state.register_closing(close_rx);
                (Some((close_id, close_tx, prev_closing)), false)
            } else {
                (None, Manager::is_idle(&state))
            }
        };
        if let Some((close_id, close_tx, prev_closing)) = cleanup_info {
            let app = self.app.clone();
            let generation = self.generation;
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                handle.spawn(async move {
                    let _done = CleanupGuard(close_tx);
                    if let Some(mut prev) = prev_closing {
                        let _ = prev.wait_for(|&done| done).await;
                    }
                    app.remote_control.ingress.stop_up_to(generation).await;
                    app.remote_control.state.lock().unwrap().finish_closing(close_id);
                    Manager::release_lease_if_idle_async(&app).await;
                });
            } else {
                let mut state = self.app.remote_control.state.lock().unwrap();
                state.finish_closing(close_id);
                self.app.remote_control.release_lease_if_idle_sync(&state);
                let _ = close_tx.send(true);
            }
        } else if check_idle {
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                let app = self.app.clone();
                handle.spawn(async move {
                    Manager::release_lease_if_idle_async(&app).await;
                });
            } else {
                let state = self.app.remote_control.state.lock().unwrap();
                self.app.remote_control.release_lease_if_idle_sync(&state);
            }
        }
    }
}

#[derive(Debug)]
pub enum StartError {
    Disabled,
    Failed(String),
}

pub struct Manager {
    state: Lock<ManagerState>,
    lifecycle_gate: Arc<tokio::sync::Mutex<()>>,
    lease_io: Arc<tokio::sync::Mutex<()>>,
    ingress: Arc<RemoteIngress>,
    lease: Rw<OwnerLease>,
    opener: Rw<TunnelOpener>,
    api: Rw<Option<String>>,
    #[cfg(test)]
    prior_wait: Rw<Duration>,
    #[cfg(test)]
    lease_poll: Rw<Duration>,
}

impl Manager {
    pub fn new(data: &Path) -> Self {
        Self {
            state: Lock::new(ManagerState::default()),
            lifecycle_gate: Arc::new(tokio::sync::Mutex::new(())),
            lease_io: Arc::new(tokio::sync::Mutex::new(())),
            ingress: Arc::new(RemoteIngress::default()),
            lease: Rw::new(OwnerLease::new(data)),
            opener: Rw::new(tunnel::default_opener()),
            api: Rw::new(crate::config::remote_control_api()),
            #[cfg(test)]
            prior_wait: Rw::new(Duration::from_secs(15)),
            #[cfg(test)]
            lease_poll: Rw::new(Duration::from_millis(250)),
        }
    }

    fn is_idle(state: &ManagerState) -> bool {
        let closing_active = state.closing.as_ref().is_some_and(|(_, rx)| !*rx.borrow());
        !state.enabled && state.tunnel.is_none() && state.active_starts == 0 && !closing_active
    }

    /// Releases the owner lease only when no tunnel is desired, live, starting, or closing.
    /// Runs in a detached task holding an owned `lease_io` guard across `spawn_blocking` so
    /// caller cancellation can never drop `lease_io` while disk I/O is still executing.
    async fn release_lease_if_idle_async(app: &Shared) {
        let app = app.clone();
        let _ = tokio::spawn(async move {
            let guard = app.remote_control.lease_io.clone().lock_owned().await;
            let lease = {
                let state = app.remote_control.state.lock().unwrap();
                if !Self::is_idle(&state) {
                    return;
                }
                app.remote_control.lease.read().unwrap().clone()
            };
            lease.release_guarded(guard).await;
        })
        .await;
    }

    fn release_lease_if_idle_sync(&self, state: &ManagerState) {
        if Self::is_idle(state) {
            self.lease.read().unwrap().release();
        }
    }

    fn prior_wait(&self) -> Duration {
        #[cfg(test)]
        {
            *self.prior_wait.read().unwrap()
        }
        #[cfg(not(test))]
        {
            Duration::from_secs(15)
        }
    }

    fn lease_poll(&self) -> Duration {
        #[cfg(test)]
        {
            *self.lease_poll.read().unwrap()
        }
        #[cfg(not(test))]
        {
            Duration::from_millis(250)
        }
    }

    pub fn attach_router(&self, router: axum::Router) {
        self.ingress.attach_router(router);
    }

    pub fn enable_cli_pairing(&self) {
        self.state.lock().unwrap().cli_pairing_enabled = true;
    }

    fn register_cli_pairing(&self, app: &Shared, state: &mut ManagerState) {
        let lease = self.lease.read().unwrap().clone();
        if state.cli_pairing_enabled
            && state.enabled
            && state.tunnel.is_some()
            && state.cli_pairing.is_none()
            && lease.is_owner()
        {
            // The state lock keeps publication ordered with Stop and lease release.
            match cli_pair::Registration::publish(&lease, &app.data, app.port) {
                Ok(registration) => state.cli_pairing = Some(registration),
                Err(err) => eprintln!("Local pair command unavailable: {err}"),
            }
        }
    }

    pub fn ingress_port(&self) -> Option<u16> {
        self.ingress.port()
    }

    #[cfg(test)]
    pub(crate) fn set_opener(&self, opener: TunnelOpener) {
        *self.opener.write().unwrap() = opener;
    }

    #[cfg(test)]
    pub(crate) fn set_lease(&self, lease: OwnerLease) {
        *self.lease.write().unwrap() = lease;
    }

    #[cfg(test)]
    pub(crate) fn set_prior_wait(&self, timeout: Duration) {
        *self.prior_wait.write().unwrap() = timeout;
    }

    #[cfg(test)]
    pub(crate) fn set_lease_poll(&self, interval: Duration) {
        *self.lease_poll.write().unwrap() = interval;
    }

    pub fn is_tunnel_active(&self) -> bool {
        let state = self.state.lock().unwrap();
        state.enabled && state.tunnel.is_some()
    }

    pub(crate) fn with_active_tunnel<T>(&self, origin: &str, action: impl FnOnce() -> T) -> Option<T> {
        let state = self.state.lock().unwrap();
        (Self::cli_tunnel_url(&state) == Ok(origin)).then(action)
    }

    fn cli_tunnel_url(state: &ManagerState) -> Result<&str, &'static str> {
        state
            .tunnel
            .as_ref()
            .filter(|t| state.enabled && !state.shutting_down && t.session.state() == TunnelState::Connected)
            .map(|t| t.url.as_str())
            .ok_or("Remote Control is not connected")
    }

    fn issue_cli_pairing(app: &Shared, state: &ManagerState) -> Result<Value, &'static str> {
        if !app.remote_control.lease.read().unwrap().is_owner() {
            return Err(cli_pair::NO_SERVER);
        }
        let devices = app.devices.as_ref().ok_or("Remote Control registry unavailable")?;
        let mut devices = devices.lock().unwrap();
        if devices.disabled_by_admin {
            return Err(REMOTE_CONTROL_DISABLED);
        }
        devices.issue_tunnel(Self::cli_tunnel_url(state)?).map_err(|_| "Pairing unavailable")
    }

    pub(crate) fn issue_tunnel_pairing(&self, app: &Shared) -> Result<Value, (Status, Value)> {
        let Some(devices) = &app.devices else {
            return Err((Status::SERVICE_UNAVAILABLE, json!({"error": "Service unavailable"})));
        };
        let state = self.state.lock().unwrap();
        let owns = self.lease.read().unwrap().is_owner();
        let tunnel_url = (state.enabled && !state.shutting_down && owns)
            .then(|| state.tunnel.as_ref().map(|t| t.url.clone()))
            .flatten();
        let mut d = devices.lock().unwrap();
        if d.disabled_by_admin {
            return Err((
                Status::FORBIDDEN,
                json!({"error": REMOTE_CONTROL_DISABLED, "code": "remote_control_disabled"}),
            ));
        }
        let base = if let Some(url) = tunnel_url {
            url
        } else if d.ingress {
            d.origin.clone()
        } else {
            return Err((Status::CONFLICT, json!({"error": "Remote Control is not connected"})));
        };
        d.issue_tunnel(&base).map_err(|_| (Status::SERVICE_UNAVAILABLE, json!({"error": "Pairing unavailable"})))
    }

    pub fn tunnel_hostname(&self) -> Option<String> {
        let state = self.state.lock().unwrap();
        (state.enabled).then(|| state.tunnel.as_ref().map(|t| t.hostname.clone())).flatten()
    }

    pub fn is_preview_device_authorized(&self, app: &crate::App, id: Uuid, host: &str, ingress: bool) -> bool {
        let Some(devices) = &app.devices else {
            return false;
        };
        // Read `state` before locking `devices` to preserve the global `state -> devices` lock order.
        let tunnel_host = ingress.then(|| self.tunnel_hostname()).flatten();
        let d = devices.lock().unwrap();
        if !d.previews_allowed_for_remote() {
            return false;
        }
        if ingress {
            if let Some(tunnel_host) = tunnel_host {
                return tunnel_host == host && d.is_paired(id, None);
            }
            // Preserves bench fixture ingress mode (`CNRS_FIXTURE_INGRESS=1`).
            return d.ingress && d.is_paired(id, None);
        }
        let origin = format!("https://{host}");
        d.origins.iter().any(|o| o == &origin) && direct_origin(&origin) && d.is_paired(id, Some(&origin))
    }

    pub fn status(&self, app: &crate::App, local: bool) -> Value {
        let state = self.state.lock().unwrap();
        let (disabled_by_admin, starts_on_launch, previews, paired, origins, pairing) = match &app.devices {
            Some(devices) => {
                let d = devices.lock().unwrap();
                let origins: Vec<String> = if d.ingress {
                    Vec::new()
                } else {
                    d.origins.iter().filter(|o| direct_origin(o)).cloned().collect()
                };
                (
                    d.disabled_by_admin,
                    d.starts_on_launch(),
                    d.previews_allowed(),
                    d.paired_count(),
                    origins,
                    d.tunnel_pairing_id(),
                )
            }
            None => (
                crate::config::remote_control().trim().eq_ignore_ascii_case("disabled"),
                false,
                false,
                0,
                Vec::new(),
                None,
            ),
        };
        let (enabled, remote_url, last_connected_at, error, state_str) = {
            let tunnel_state = state.tunnel.as_ref().map(|t| t.session.state());
            let state_str = if !state.enabled {
                if state.error.is_some() { "error" } else { "stopped" }
            } else if let Some(ts) = tunnel_state {
                match ts {
                    TunnelState::Connecting => "connecting",
                    TunnelState::Connected => "connected",
                    TunnelState::Reconnecting => "reconnecting",
                    TunnelState::Stopped => "error",
                }
            } else {
                "connecting"
            };
            (
                state.enabled,
                state.tunnel.as_ref().map(|t| t.url.clone()),
                state.last_connected_at.clone(),
                state.error.clone(),
                state_str,
            )
        };
        let mut out = json!({
            "manageable": local,
            "enabled": enabled,
            "startsOnLaunch": !disabled_by_admin && starts_on_launch,
            "previews": previews,
            "state": state_str,
            "pairedDevices": paired,
        });
        if disabled_by_admin {
            out["disabledByAdministrator"] = json!(true);
        }
        if let Some(url) = remote_url {
            out["remoteUrl"] = json!(url);
        }
        if let Some(ts) = last_connected_at {
            out["lastConnectedAt"] = json!(ts);
        }
        if let Some(err) = error {
            out["error"] = json!(err);
        }
        if local && !origins.is_empty() {
            out["directOrigins"] = json!(origins);
        }
        if local
            && !disabled_by_admin
            && enabled
            && let Some(id) = pairing
        {
            out["tunnelPairingId"] = json!(id);
            if let Some(server) = app.meta.get("serverId") {
                out["serverId"] = server.clone();
            }
        }
        out
    }

    pub async fn start(&self, app: &Shared, request: Option<Uuid>) -> Result<Value, StartError> {
        let Some(devices) = &app.devices else {
            return Err(StartError::Failed("Remote Control registry unavailable".into()));
        };
        // Fast path: joining an already-enabled tunnel whose `startsOnLaunch` is persisted
        // needs no blocking disk I/O and never holds `lifecycle_gate`.
        let fast_generation = {
            let mut state = self.state.lock().unwrap();
            if state.shutting_down {
                return Err(StartError::Failed("Remote Control is shutting down".into()));
            }
            state.prune_cancelled_starts();
            if request.is_some_and(|id| state.cancelled_starts.contains_key(&id)) {
                return Err(StartError::Failed("Remote Control was stopped".into()));
            }
            let d = devices.lock().unwrap();
            if d.disabled_by_admin {
                return Err(StartError::Disabled);
            }
            if state.enabled && d.starts_on_launch() && d.is_persisted() && self.lease.read().unwrap().is_owner() {
                state.error = None;
                Some(state.generation)
            } else {
                None
            }
        };
        // Serialize `startsOnLaunch` persistence and lease acquisition with `state` transitions
        // inside a detached task holding owned `lifecycle_gate` and `lease_io` guards so caller
        // cancellation can never release locks during blocking I/O or leak the owner lease.
        let tunnel_handle = match fast_generation {
            Some(generation) => self.begin_ensure_tunnel(app, generation).map_err(StartError::Failed)?,
            None => {
                let caller_gone = CancellationToken::new();
                let disarm = CancelOnDrop(caller_gone.clone());
                let app_task = app.clone();
                let devices_task = devices.clone();
                let handle = tokio::spawn(async move {
                    let _lifecycle = app_task.remote_control.lifecycle_gate.clone().lock_owned().await;
                    let _pending_guard = {
                        let mut state = app_task.remote_control.state.lock().unwrap();
                        if state.shutting_down {
                            return Err(StartError::Failed("Remote Control is shutting down".into()));
                        }
                        state.prune_cancelled_starts();
                        if caller_gone.is_cancelled()
                            || request.is_some_and(|id| state.cancelled_starts.contains_key(&id))
                        {
                            return Err(StartError::Failed("Remote Control was stopped".into()));
                        }
                        if devices_task.lock().unwrap().disabled_by_admin {
                            return Err(StartError::Disabled);
                        }
                        state.pending_start_request = request;
                        PendingStartGuard { app: app_task.clone(), request }
                    };
                    devices::set_starts_on_launch_async(&devices_task, true).await.map_err(StartError::Failed)?;
                    let lease_guard = app_task.remote_control.lease_io.clone().lock_owned().await;
                    let pre_lease = {
                        let state = app_task.remote_control.state.lock().unwrap();
                        if state.shutting_down {
                            Err((true, false))
                        } else if caller_gone.is_cancelled()
                            || request.is_some_and(|id| state.cancelled_starts.contains_key(&id))
                        {
                            Err((false, !state.enabled))
                        } else {
                            Ok(())
                        }
                    };
                    if let Err((shutting_down, revert)) = pre_lease {
                        drop(lease_guard);
                        if revert {
                            let _ = devices::set_starts_on_launch_async(&devices_task, false).await;
                        }
                        return Err(StartError::Failed(if shutting_down {
                            "Remote Control is shutting down".into()
                        } else {
                            "Remote Control was stopped".into()
                        }));
                    }
                    // Explicit Start takes over the lease so only one backend bridges the route;
                    // acquire while `lease_guard` lives inside `spawn_blocking` so it stays
                    // serialized with release.
                    let lease = app_task.remote_control.lease.read().unwrap().clone();
                    let (lease_guard, acquired) = lease
                        .acquire_takeover_guarded(lease_guard)
                        .await
                        .ok_or_else(|| StartError::Failed("Remote Control lease task failed".into()))?;
                    if !acquired {
                        drop(lease_guard);
                        let revert = !app_task.remote_control.state.lock().unwrap().enabled;
                        if revert {
                            let _ = devices::set_starts_on_launch_async(&devices_task, false).await;
                        }
                        return Err(StartError::Failed("Could not acquire the Remote Control launch lease".into()));
                    }
                    let transition = {
                        let mut state = app_task.remote_control.state.lock().unwrap();
                        if state.shutting_down {
                            Err((true, Self::is_idle(&state), false))
                        } else if caller_gone.is_cancelled()
                            || request.is_some_and(|id| state.cancelled_starts.contains_key(&id))
                        {
                            Err((false, Self::is_idle(&state), !state.enabled))
                        } else {
                            if !state.enabled {
                                state.generation = state.generation.wrapping_add(1);
                                state.enabled = true;
                                state.start_request = request;
                            }
                            state.error = None;
                            if state.tunnel.is_some() {
                                state.cli_pairing = None;
                                app_task.remote_control.register_cli_pairing(&app_task, &mut state);
                            }
                            Ok(state.generation)
                        }
                    };
                    match transition {
                        Ok(generation) => {
                            drop(lease_guard);
                            app_task
                                .remote_control
                                .begin_ensure_tunnel(&app_task, generation)
                                .map_err(StartError::Failed)
                        }
                        Err((shutting_down, should_release, revert_launch)) => {
                            if should_release {
                                lease.release_guarded(lease_guard).await;
                            } else {
                                drop(lease_guard);
                            }
                            if revert_launch {
                                let _ = devices::set_starts_on_launch_async(&devices_task, false).await;
                            }
                            Err(StartError::Failed(if shutting_down {
                                "Remote Control is shutting down".into()
                            } else {
                                "Remote Control was stopped".into()
                            }))
                        }
                    }
                });
                let tunnel_handle =
                    handle.await.map_err(|_| StartError::Failed("Remote Control start aborted".into()))??;
                std::mem::forget(disarm);
                tunnel_handle
            }
        };
        let tunnel = Self::finish_ensure_tunnel(tunnel_handle).await.map_err(StartError::Failed)?;
        let pairing = {
            let state = self.state.lock().unwrap();
            if state.shutting_down
                || !state.enabled
                || !self.lease.read().unwrap().is_owner()
                || state.tunnel.as_ref().is_none_or(|t| t.id != tunnel.id)
                || request.is_some_and(|id| state.cancelled_starts.contains_key(&id))
            {
                return Err(StartError::Failed("Remote Control was stopped".into()));
            }
            let mut d = devices.lock().unwrap();
            d.issue_tunnel(&tunnel.url).map_err(|e| StartError::Failed(e.to_string()))?
        };
        Ok(json!({ "status": self.status(app, true), "pairing": pairing }))
    }

    /// Reconnects at launch when the user left Remote Control on. Issues no pairing code.
    pub async fn resume(&self, app: &Shared) {
        let _ = self.ensure_at_launch(app, false).await;
    }

    async fn start_at_launch(&self, app: &Shared) -> Result<(), String> {
        self.ensure_at_launch(app, true).await
    }

    async fn ensure_at_launch(&self, app: &Shared, requested: bool) -> Result<(), String> {
        let devices = app.devices.clone().ok_or("Remote Control registry unavailable")?;
        let app_task = app.clone();
        let started = tokio::spawn(async move {
            let _lifecycle = app_task.remote_control.lifecycle_gate.clone().lock_owned().await;
            {
                let state = app_task.remote_control.state.lock().unwrap();
                if state.shutting_down {
                    return Err("Remote Control is shutting down".to_owned());
                }
                if state.enabled {
                    return Ok(None);
                }
                let d = devices.lock().unwrap();
                if d.disabled_by_admin {
                    return Err(REMOTE_CONTROL_DISABLED.to_owned());
                }
                if !requested && !d.starts_on_launch() {
                    return Ok(None);
                }
            }
            let lease_guard = app_task.remote_control.lease_io.clone().lock_owned().await;
            let lease = app_task.remote_control.lease.read().unwrap().clone();
            let (lease_guard, acquired) =
                lease.try_acquire_guarded(lease_guard).await.ok_or("Remote Control lease task failed")?;
            if !acquired {
                return Err("Could not acquire the Remote Control launch lease; another backend may own it".into());
            }
            if requested && let Err(err) = devices::set_starts_on_launch_async(&devices, true).await {
                lease.release_guarded(lease_guard).await;
                return Err(err);
            }
            let transition = {
                let mut state = app_task.remote_control.state.lock().unwrap();
                if state.shutting_down || state.enabled {
                    Err(Self::is_idle(&state))
                } else {
                    state.generation = state.generation.wrapping_add(1);
                    state.enabled = true;
                    state.start_request = None;
                    state.error = None;
                    Ok(state.generation)
                }
            };
            match transition {
                Ok(generation) => {
                    drop(lease_guard);
                    app_task.remote_control.begin_ensure_tunnel(&app_task, generation).map(Some)
                }
                Err(should_release) => {
                    if should_release {
                        lease.release_guarded(lease_guard).await;
                    } else {
                        drop(lease_guard);
                    }
                    Err("Remote Control was stopped".into())
                }
            }
        })
        .await
        .map_err(|_| "Remote Control launch aborted")??;
        // Failure is surfaced through `status()`; `startsOnLaunch` stays true until explicit Stop.
        if let Some(handle) = started {
            Self::finish_ensure_tunnel(handle).await?;
        }
        Ok(())
    }

    pub async fn stop(&self, app: &Shared) -> Result<Value, crate::Error> {
        self.stop_requested(app, None).await
    }

    async fn stop_requested(&self, app: &Shared, request: Option<Uuid>) -> Result<Value, crate::Error> {
        // Record targeted start cancellations immediately before awaiting `lifecycle_gate` so
        // cancelling a non-owning request never blocks on another start's I/O, while cancelling an
        // in-flight slow-path `start(Some(id))` still waits for rollback on `lifecycle_gate`.
        if let Some(id) = request {
            let mut state = self.state.lock().unwrap();
            state.prune_cancelled_starts();
            if !state.cancelled_starts.contains_key(&id) && state.cancelled_starts.len() >= MAX_CANCELLED_STARTS {
                return Err((Status::TOO_MANY_REQUESTS, Json(json!({"code": "remote_control_cancel_limit"}))));
            }
            state.cancelled_starts.insert(id, Instant::now());
            if state.start_request != request && state.pending_start_request != request {
                drop(state);
                return Ok(self.status(app, true));
            }
        }
        let (close_tx, mut close_rx) = watch::channel(false);
        let app_task = app.clone();
        let close_rx_for_task = close_rx.clone();
        let outcome = tokio::spawn(async move {
            let _lifecycle = app_task.remote_control.lifecycle_gate.clone().lock_owned().await;
            let (stop_gen, close_id, tunnel, prev_cleanup, prev_closing) = {
                let mut state = app_task.remote_control.state.lock().unwrap();
                if request.is_some() && state.start_request != request {
                    return None;
                }
                state.enabled = false;
                state.start_request = None;
                state.error = None;
                state.generation = state.generation.wrapping_add(1);
                let prev_cleanup = state.starting.as_ref().map(|s| {
                    s.cancel.cancel();
                    s.cleanup.clone()
                });
                let (close_id, prev_closing) = state.register_closing(close_rx_for_task);
                (state.generation, close_id, state.take_tunnel(), prev_cleanup, prev_closing)
            };
            app_task.remote_control.spawn_release(
                &app_task,
                stop_gen,
                close_id,
                tunnel,
                prev_cleanup,
                prev_closing,
                close_tx,
            );
            let persist_err = match &app_task.devices {
                Some(devices) => devices::set_starts_on_launch_async(devices, false).await.err(),
                None => None,
            };
            if let Some(err) = &persist_err {
                let mut state = app_task.remote_control.state.lock().unwrap();
                if state.generation == stop_gen {
                    state.error = Some(err.clone());
                }
            }
            Some(persist_err)
        })
        .await
        .map_err(|_| crate::error(Status::SERVICE_UNAVAILABLE, "Remote Control stop failed"))?;
        let Some(persist_err) = outcome else {
            return Ok(self.status(app, true));
        };
        let closed = tokio::time::timeout(Duration::from_secs(15), close_rx.wait_for(|&done| done)).await.is_ok();
        if let Some(err) = persist_err {
            return Err(crate::error(Status::SERVICE_UNAVAILABLE, &err));
        }
        if !closed {
            return Err(crate::error(Status::SERVICE_UNAVAILABLE, "Remote Control tunnel is still closing"));
        }
        Ok(self.status(app, true))
    }

    /// Stops the tunnel and ingress on server exit without clearing `startsOnLaunch`.
    pub async fn shutdown(&self, app: &Shared) {
        let (close_tx, mut close_rx) = watch::channel(false);
        let (stop_gen, close_id, tunnel, prev_cleanup, prev_closing) = {
            let mut state = self.state.lock().unwrap();
            state.shutting_down = true;
            state.enabled = false;
            state.generation = state.generation.wrapping_add(1);
            let prev_cleanup = state.starting.as_ref().map(|s| {
                s.cancel.cancel();
                s.cleanup.clone()
            });
            let (close_id, prev_closing) = state.register_closing(close_rx.clone());
            (state.generation, close_id, state.take_tunnel(), prev_cleanup, prev_closing)
        };
        app.previews.revoke_devices();
        if let Some(devices) = &app.devices {
            devices.lock().unwrap().drop_all_principals();
        }
        self.spawn_release(app, stop_gen, close_id, tunnel, prev_cleanup, prev_closing, close_tx);
        // Bound server exit wait while leaving `close_rx` false (and the lease unreleased) if
        // teardown has not actually completed yet.
        let _ = tokio::time::timeout(Duration::from_secs(15), close_rx.wait_for(|&done| done)).await;
    }

    /// Runs teardown to true completion in a dedicated task: `close_tx` becomes `true` and the
    /// launch lease is released ONLY after prior cleanup, prior closing, bridge close, and ingress
    /// shutdown have all actually finished (never on a caller timeout).
    #[allow(clippy::too_many_arguments)]
    fn spawn_release(
        &self,
        app: &Shared,
        stop_gen: u64,
        close_id: u64,
        tunnel: Option<Arc<ActiveTunnel>>,
        prev_cleanup: Option<watch::Receiver<bool>>,
        prev_closing: Option<watch::Receiver<bool>>,
        close_tx: watch::Sender<bool>,
    ) {
        if let Some(devices) = &app.devices {
            let mut d = devices.lock().unwrap();
            d.cancel_tunnel_pairing();
            d.drop_tunnel_principals();
        }
        app.previews.revoke_tunnel_devices();
        let app = app.clone();
        tokio::spawn(async move {
            let _done = CleanupGuard(close_tx);
            if let Some(mut cleanup) = prev_cleanup {
                let _ = cleanup.wait_for(|&done| done).await;
            }
            if let Some(mut closing) = prev_closing {
                let _ = closing.wait_for(|&done| done).await;
            }
            let close_tunnel = async {
                if let Some(tunnel) = tunnel {
                    tunnel.session.close().await;
                }
            };
            tokio::join!(close_tunnel, app.remote_control.ingress.stop_up_to(stop_gen));
            app.remote_control.state.lock().unwrap().finish_closing(close_id);
            Manager::release_lease_if_idle_async(&app).await;
        });
    }

    fn begin_ensure_tunnel(
        &self,
        app: &Shared,
        generation: u64,
    ) -> Result<Result<Arc<ActiveTunnel>, watch::Receiver<Option<Result<Arc<ActiveTunnel>, String>>>>, String> {
        let mut state = self.state.lock().unwrap();
        if state.shutting_down {
            return Err("Remote Control is shutting down".to_owned());
        }
        if !state.enabled || state.generation != generation {
            return Err("Remote Control was stopped".to_owned());
        }
        if let Some(tunnel) = state.tunnel.clone() {
            return Ok(Ok(tunnel));
        }
        if let Some(starting) = &state.starting
            && starting.generation == state.generation
        {
            return Ok(Err(starting.result.clone()));
        }
        let prev_cleanup = state.starting.as_ref().map(|s| s.cleanup.clone());
        let prev_closing = state.closing.as_ref().map(|(_, rx)| rx.clone());
        let cancel = CancellationToken::new();
        let (result_tx, result_rx) = watch::channel(None);
        let (cleanup_tx, cleanup_rx) = watch::channel(false);
        state.active_starts += 1;
        state.starting =
            Some(InFlightStart { generation, cancel: cancel.clone(), result: result_rx.clone(), cleanup: cleanup_rx });
        let app = app.clone();
        let wait_prior = self.prior_wait();
        tokio::spawn(async move {
            let guard = StartingGuard {
                app: app.clone(),
                generation,
                result_tx,
                settled: false,
                _cleanup: CleanupGuard(cleanup_tx),
            };
            if let Some(mut prev) = prev_cleanup
                && tokio::time::timeout(wait_prior, prev.wait_for(|&done| done)).await.is_err()
            {
                let msg = "Previous Remote Control start is still stopping".to_owned();
                app.remote_control.record_start_failure(generation, Some(&msg)).await;
                guard.finish(Err(msg)).await;
                return;
            }
            if let Some(mut closing) = prev_closing
                && tokio::time::timeout(wait_prior, closing.wait_for(|&done| done)).await.is_err()
            {
                let msg = "Previous Remote Control tunnel is still closing".to_owned();
                app.remote_control.record_start_failure(generation, Some(&msg)).await;
                guard.finish(Err(msg)).await;
                return;
            }
            let outcome = app.remote_control.open_for_generation(&app, generation, cancel).await;
            guard.finish(outcome).await;
        });
        Ok(Err(result_rx))
    }

    async fn finish_ensure_tunnel(
        handle: Result<Arc<ActiveTunnel>, watch::Receiver<Option<Result<Arc<ActiveTunnel>, String>>>>,
    ) -> Result<Arc<ActiveTunnel>, String> {
        let mut result_rx = match handle {
            Ok(tunnel) => return Ok(tunnel),
            Err(rx) => rx,
        };
        let outcome =
            result_rx.wait_for(|val| val.is_some()).await.map_err(|_| "Remote Control start cancelled".to_owned())?;
        outcome.as_ref().cloned().unwrap_or_else(|| Err("Remote Control start cancelled".to_owned()))
    }

    async fn open_for_generation(
        &self,
        app: &Shared,
        generation: u64,
        cancel: CancellationToken,
    ) -> Result<Arc<ActiveTunnel>, String> {
        {
            let state = self.state.lock().unwrap();
            if state.shutting_down || state.generation != generation || cancel.is_cancelled() {
                return Err("Remote Control was stopped".to_owned());
            }
        }
        if !self.lease.read().unwrap().is_owner() {
            let msg = "Remote Control was started in another process";
            self.record_start_failure(generation, None).await;
            return Err(msg.to_owned());
        }
        let route = match &app.devices {
            Some(devices) => devices::route_async(devices).await,
            None => Err("Remote Control registry unavailable".to_owned()),
        };
        let route = match route {
            Ok(route) => route,
            Err(err) => {
                self.record_start_failure(generation, Some(&err)).await;
                return Err(err);
            }
        };
        let target = match self.ingress.start(generation).await {
            Ok(target) => target,
            Err(err) => {
                let msg = err.to_string();
                self.record_start_failure(generation, Some(&msg)).await;
                return Err(msg);
            }
        };
        let opener = self.opener.read().unwrap().clone();
        let api = self.api.read().unwrap().clone();
        let ingress_for_origin = self.ingress.clone();
        let cancel_for_origin = cancel.clone();
        let on_origin: Arc<dyn Fn(String) + Send + Sync> = Arc::new(move |url: String| {
            if !cancel_for_origin.is_cancelled() {
                ingress_for_origin.set_origin(generation, Some(url));
            }
        });
        let lease_for_open = self.lease.read().unwrap().clone();
        let owns_lease: Arc<dyn Fn() -> bool + Send + Sync> = Arc::new(move || lease_for_open.is_owner());
        let session = match opener(OpenRequest { route, target, api, on_origin, owns_lease, cancel }).await {
            Ok(session) => session,
            Err(err) => {
                let err_for_state = self.lease.read().unwrap().is_owner().then_some(err.as_str());
                self.record_start_failure(generation, err_for_state).await;
                return Err(err);
            }
        };
        let hostname = session.hostname().to_owned();
        let url = session.url().to_owned();
        let installed = {
            let mut state = self.state.lock().unwrap();
            let owns = self.lease.read().unwrap().is_owner();
            if state.shutting_down || state.generation != generation || !owns {
                None
            } else {
                state.next_tunnel_id = state.next_tunnel_id.wrapping_add(1);
                let active = Arc::new(ActiveTunnel {
                    id: state.next_tunnel_id,
                    generation,
                    hostname,
                    url: url.clone(),
                    session: session.clone(),
                    watch_cancel: CancellationToken::new(),
                });
                self.ingress.set_origin(generation, Some(url));
                state.tunnel = Some(active.clone());
                self.register_cli_pairing(app, &mut state);
                state.last_connected_at = Some(crate::now());
                Some(active)
            }
        };
        let Some(active) = installed else {
            session.close().await;
            if !self.lease.read().unwrap().is_owner() {
                self.record_start_failure(generation, None).await;
                return Err("Remote Control was started in another process".to_owned());
            }
            return Err("Remote Control was stopped".to_owned());
        };
        let closed_rx = active.session.take_closed();
        let app = app.clone();
        let active_id = active.id;
        let lease = self.lease.read().unwrap().clone();
        let poll = self.lease_poll();
        let watch_stop = active.watch_cancel.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(poll);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            tick.tick().await;
            let mut closed = closed_rx;
            loop {
                tokio::select! {
                    biased;
                    _ = watch_stop.cancelled() => return,
                    result = async { closed.as_mut().unwrap().await }, if closed.is_some() => {
                        let err = result.ok().flatten();
                        app.remote_control.handle_tunnel_stopped(&app, active_id, err, false).await;
                        return;
                    }
                    _ = tick.tick() => {
                        if !lease.is_owner() {
                            app.remote_control.handle_tunnel_stopped(&app, active_id, None, true).await;
                            return;
                        }
                    }
                }
            }
        });
        Ok(active)
    }

    async fn record_start_failure(&self, generation: u64, err: Option<&str>) {
        let still_current = {
            let mut state = self.state.lock().unwrap();
            if state.generation != generation {
                false
            } else {
                if state.enabled {
                    state.enabled = false;
                    state.error = err.map(str::to_owned);
                }
                true
            }
        };
        if still_current {
            self.ingress.stop_up_to(generation).await;
        }
    }

    async fn handle_tunnel_stopped(&self, app: &Shared, active_id: u64, err: Option<String>, lease_lost: bool) {
        let _lifecycle = if lease_lost { Some(self.lifecycle_gate.clone().lock_owned().await) } else { None };
        let (close_tx, close_rx) = watch::channel(false);
        let _close_guard = CleanupGuard(close_tx);
        let stopped = {
            let mut state = self.state.lock().unwrap();
            let owns = self.lease.read().unwrap().is_owner();
            if lease_lost && owns {
                return;
            }
            if let Some(active) = state.tunnel.as_ref().filter(|t| t.id == active_id) {
                let gen_id = active.generation;
                let tunnel = state.take_tunnel();
                state.enabled = false;
                state.start_request = None;
                state.generation = state.generation.wrapping_add(1);
                state.error = if lease_lost || !owns {
                    None
                } else {
                    Some(err.unwrap_or_else(|| "Remote Control tunnel stopped".to_owned()))
                };
                let (close_id, prev_closing) = state.register_closing(close_rx);
                Some((gen_id, close_id, tunnel, prev_closing))
            } else {
                None
            }
        };
        drop(_lifecycle);
        let Some((stopped_gen, close_id, tunnel, prev_closing)) = stopped else {
            return;
        };
        if let Some(devices) = &app.devices {
            let mut d = devices.lock().unwrap();
            d.cancel_tunnel_pairing();
            d.drop_tunnel_principals();
        }
        app.previews.revoke_tunnel_devices();
        if let Some(mut prev) = prev_closing {
            let _ = prev.wait_for(|&done| done).await;
        }
        let close_tunnel = async {
            if lease_lost && let Some(tunnel) = tunnel {
                tunnel.session.close().await;
            }
        };
        tokio::join!(close_tunnel, self.ingress.stop_up_to(stopped_gen));
        self.state.lock().unwrap().finish_closing(close_id);
        Manager::release_lease_if_idle_async(app).await;
    }
}

fn start_request(headers: &HeaderMap) -> Result<Option<Uuid>, Status> {
    headers
        .get(START_REQUEST_HEADER)
        .map(|id| id.to_str().ok().and_then(|id| Uuid::parse_str(id).ok()).ok_or(Status::BAD_REQUEST))
        .transpose()
}

pub async fn start_route(State(app): State<Shared>, headers: HeaderMap) -> Response {
    let request = match start_request(&headers) {
        Ok(request) => request,
        Err(status) => return status.into_response(),
    };
    match app.remote_control.start(&app, request).await {
        Ok(payload) => Json(payload).into_response(),
        Err(StartError::Disabled) => {
            (Status::FORBIDDEN, Json(json!({ "error": REMOTE_CONTROL_DISABLED, "code": "remote_control_disabled" })))
                .into_response()
        }
        Err(StartError::Failed(message)) => (Status::BAD_GATEWAY, Json(json!({ "error": message }))).into_response(),
    }
}

pub async fn stop_route(State(app): State<Shared>) -> Response {
    app.remote_control.stop(&app).await.map(Json).into_response()
}

pub async fn cancel_route(State(app): State<Shared>, headers: HeaderMap) -> Response {
    let request = match start_request(&headers) {
        Ok(request) => request,
        Err(status) => return status.into_response(),
    };
    app.remote_control.stop_requested(&app, request).await.map(Json).into_response()
}
