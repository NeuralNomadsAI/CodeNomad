//! Remote Control tunnel lifecycle, launch resume, owner lease and local control routes.
pub mod cli_pair;
pub mod ingress;
pub mod lease;
mod lifecycle;
mod runtime;
mod state;
pub mod tunnel;

#[cfg(test)]
mod tests;

use std::{path::Path, sync::Arc, time::Duration};

use axum::{
    Json,
    extract::State,
    http::{HeaderMap, StatusCode as Status},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{
    Shared,
    auth::devices::direct_origin,
    shared::panic_guard::{Lock, Rw},
};
use ingress::RemoteIngress;
use lease::OwnerLease;
use state::ManagerState;
use tunnel::{TunnelOpener, TunnelState};

pub use crate::auth_types::REMOTE_CONTROL_DISABLED;
const START_REQUEST_HEADER: &str = "x-codenomad-remote-start";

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

    pub fn attach_router(&self, router: axum::Router) {
        self.ingress.attach_router(router);
    }

    pub fn enable_cli_pairing(&self, app: &Shared) {
        let mut state = self.state.lock().unwrap();
        state.cli_pairing_enabled = true;
        if app.devices.as_ref().is_some_and(|devices| !devices.lock().unwrap().direct_origins().is_empty()) {
            match cli_pair::DirectRegistration::publish(&app.data, app.port) {
                Ok(registration) => state.cli_direct = registration,
                Err(err) => eprintln!("Local pair command unavailable: {err}"),
            }
        }
    }

    fn register_cli_pairing(&self, app: &Shared, state: &mut ManagerState) {
        if state.cli_pairing_enabled
            && state.enabled
            && state.tunnel.is_some()
            && state.cli_pairing.is_none()
            && self.lease.read().unwrap().is_owner()
        {
            // The state lock keeps publication ordered with Stop and lease release.
            match cli_pair::Registration::publish(&app.data, app.port) {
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

    pub fn is_tunnel_active(&self) -> bool {
        let state = self.state.lock().unwrap();
        state.enabled && state.tunnel.is_some()
    }

    pub fn tunnel_url(&self) -> Option<String> {
        let state = self.state.lock().unwrap();
        (state.enabled).then(|| state.tunnel.as_ref().map(|t| t.url.clone())).flatten()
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
        let devices = app.devices.as_ref().ok_or("Remote Control registry unavailable")?;
        let mut devices = devices.lock().unwrap();
        if devices.disabled_by_admin {
            return Err(REMOTE_CONTROL_DISABLED);
        }
        devices.issue_tunnel(Self::cli_tunnel_url(state)?).map_err(|_| "Pairing unavailable")
    }

    fn issue_cli_direct(app: &Shared, address: Option<&str>) -> Result<Value, String> {
        let devices = app.devices.as_ref().ok_or("Remote Control registry unavailable")?;
        let mut devices = devices.lock().unwrap();
        if devices.disabled_by_admin {
            return Err(REMOTE_CONTROL_DISABLED.into());
        }
        let origins = devices.direct_origins();
        let origin = match address {
            Some(address) => cli_pair::select_direct_origin(&origins, address)?,
            None => origins.first().cloned().ok_or(cli_pair::NO_PAIR_SERVER)?,
        };
        let mut pairing = devices.issue_direct(&origin).map_err(|_| "Pairing unavailable")?;
        if let Some(url) = pairing["url"].as_str() {
            pairing["url"] = json!(codenomad_tls_pin::keyed_link(url, pairing["tlsKey"].as_str()));
        }
        pairing["channel"] = json!("direct");
        if address.is_none() {
            pairing["otherOrigins"] = json!(&origins[1..]);
        }
        Ok(pairing)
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

    pub fn status(&self, app: &crate::App) -> Value {
        let state = self.state.lock().unwrap();
        let (disabled_by_admin, starts_on_launch, previews, paired, origins, tunnel_id, direct_id) = match &app.devices
        {
            Some(devices) => {
                let d = devices.lock().unwrap();
                let origins = d.direct_origins();

                (
                    d.disabled_by_admin,
                    d.starts_on_launch(),
                    d.previews_allowed(),
                    d.paired_count(),
                    origins,
                    d.tunnel_pairing_id(),
                    d.direct_pairing_id(),
                )
            }
            None => (
                crate::config::remote_control().trim().eq_ignore_ascii_case("disabled"),
                false,
                false,
                0,
                Vec::new(),
                None,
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
            "manageable": true,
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
        if let Some(server) = app.meta.get("serverId") {
            out["serverId"] = server.clone();
        }
        out["directPairingId"] = json!(direct_id);
        if !origins.is_empty() {
            out["directOrigins"] = json!(origins);
        }
        if !disabled_by_admin
            && enabled
            && let Some(id) = tunnel_id
        {
            out["tunnelPairingId"] = json!(id);
        }
        out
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
