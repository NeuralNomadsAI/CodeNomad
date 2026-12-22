use std::sync::Arc;

use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use crate::{Shared, auth::devices};

use super::{
    Manager,
    state::{ActiveTunnel, InFlightStart, StartingGuard, completed},
    tunnel::OpenRequest,
};

impl Manager {
    /// Runs teardown to true completion in a dedicated task: `close_tx` becomes `true` and the
    /// launch lease is released ONLY after prior cleanup, prior closing, bridge close, and ingress
    /// shutdown have all actually finished (never on a caller timeout).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn spawn_release(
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
        tokio::spawn(Self::release(app.clone(), stop_gen, close_id, tunnel, [prev_cleanup, prev_closing], close_tx));
    }

    pub(super) async fn release(
        app: Shared,
        stop_gen: u64,
        close_id: u64,
        tunnel: Option<Arc<ActiveTunnel>>,
        previous: [Option<watch::Receiver<bool>>; 2],
        close_tx: watch::Sender<bool>,
    ) {
        let mut complete = true;
        for mut task in previous.into_iter().flatten() {
            complete &= task.wait_for(|&done| done).await.is_ok();
        }
        let close_tunnel = async {
            match tunnel {
                Some(tunnel) => tunnel.session.close().await,
                None => true,
            }
        };
        let (closed, ()) = tokio::join!(close_tunnel, app.remote_control.ingress.stop_up_to(stop_gen));
        if complete && closed {
            app.remote_control.state.lock().unwrap().finish_closing(close_id);
            Self::release_lease_if_idle_async(&app).await;
            let _ = close_tx.send(true);
        }
    }

    pub(super) fn begin_ensure_tunnel(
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
            let mut guard =
                StartingGuard { app: app.clone(), generation, result_tx, settled: false, cleanup: Some(cleanup_tx) };
            if let Some(prev) = prev_cleanup
                && !completed(prev, wait_prior).await
            {
                let msg = "Previous Remote Control start is still stopping".to_owned();
                app.remote_control.record_start_failure(generation, &msg).await;
                guard.finish(Err(msg)).await;
                return;
            }
            if let Some(closing) = prev_closing
                && !completed(closing, wait_prior).await
            {
                let msg = "Previous Remote Control tunnel is still closing".to_owned();
                app.remote_control.record_start_failure(generation, &msg).await;
                guard.finish(Err(msg)).await;
                return;
            }
            let outcome = app.remote_control.open_for_generation(&app, &mut guard, cancel).await;
            guard.finish(outcome).await;
        });
        Ok(Err(result_rx))
    }

    pub(super) async fn finish_ensure_tunnel(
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
        guard: &mut StartingGuard,
        cancel: CancellationToken,
    ) -> Result<Arc<ActiveTunnel>, String> {
        let generation = guard.generation;
        {
            let state = self.state.lock().unwrap();
            if state.shutting_down || state.generation != generation || cancel.is_cancelled() {
                return Err("Remote Control was stopped".to_owned());
            }
        }
        let route = match &app.devices {
            Some(devices) => devices::route_async(devices).await,
            None => Err("Remote Control registry unavailable".to_owned()),
        };
        let route = match route {
            Ok(route) => route,
            Err(err) => {
                self.record_start_failure(generation, &err).await;
                return Err(err);
            }
        };
        let target = match self.ingress.start(generation).await {
            Ok(target) => target,
            Err(err) => {
                let msg = err.to_string();
                self.record_start_failure(generation, &msg).await;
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
        let session = match opener(OpenRequest { route, target, api, on_origin, cancel }).await {
            Ok(session) => session,
            Err(err) => {
                if !err.close_confirmed {
                    guard.cleanup = None;
                }
                self.record_start_failure(generation, &err.message).await;
                return Err(err.message);
            }
        };
        let hostname = session.hostname().to_owned();
        let url = session.url().to_owned();
        let installed = {
            let mut state = self.state.lock().unwrap();
            if state.shutting_down || state.generation != generation {
                None
            } else {
                state.next_tunnel_id = state.next_tunnel_id.wrapping_add(1);
                let active = Arc::new(ActiveTunnel {
                    id: state.next_tunnel_id,
                    generation,
                    hostname,
                    url: url.clone(),
                    session: session.clone(),
                });
                self.ingress.set_origin(generation, Some(url));
                state.tunnel = Some(active.clone());
                self.sync_cli_pairing(app, &mut state);
                state.last_connected_at = Some(crate::now());
                Some(active)
            }
        };
        let Some(active) = installed else {
            if !session.close().await {
                // Stop is waiting for this late tunnel through the start's cleanup channel.
                guard.cleanup = None;
            }
            return Err("Remote Control was stopped".to_owned());
        };
        if let Some(closed_rx) = active.session.take_closed() {
            let app = app.clone();
            let active_id = active.id;
            tokio::spawn(async move {
                let err = closed_rx.await.ok().flatten();
                app.remote_control.handle_tunnel_stopped(&app, active_id, err).await;
            });
        }
        Ok(active)
    }

    async fn record_start_failure(&self, generation: u64, err: &str) {
        let still_current = {
            let mut state = self.state.lock().unwrap();
            if state.generation != generation {
                false
            } else {
                if state.enabled {
                    state.enabled = false;
                    state.error = Some(err.to_owned());
                }
                true
            }
        };
        if still_current {
            self.ingress.stop_up_to(generation).await;
        }
    }

    async fn handle_tunnel_stopped(&self, app: &Shared, active_id: u64, err: Option<String>) {
        let (close_tx, close_rx) = watch::channel(false);
        let stopped = {
            let mut state = self.state.lock().unwrap();
            if let Some(active) = state.tunnel.as_ref().filter(|t| t.id == active_id) {
                let gen_id = active.generation;
                let tunnel = state.take_tunnel();
                state.enabled = false;
                state.error = Some(err.unwrap_or_else(|| "Remote Control tunnel stopped".to_owned()));
                self.sync_cli_pairing(app, &mut state);
                let (close_id, prev_closing) = state.register_closing(close_rx);
                Some((gen_id, close_id, prev_closing, tunnel))
            } else {
                None
            }
        };
        let Some((stopped_gen, close_id, prev_closing, tunnel)) = stopped else {
            return;
        };
        if let Some(devices) = &app.devices {
            let mut d = devices.lock().unwrap();
            d.cancel_tunnel_pairing();
            d.drop_tunnel_principals();
        }
        app.previews.revoke_tunnel_devices();
        Self::release(app.clone(), stopped_gen, close_id, tunnel, [None, prev_closing], close_tx).await;
    }
}
