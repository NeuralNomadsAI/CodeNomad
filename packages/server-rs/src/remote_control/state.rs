use std::{
    collections::HashMap,
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};

use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::{Shared, auth::devices, shared::panic_guard::Lock};

use super::{
    Manager, StartError, cli_pair,
    tunnel::{self, TunnelSession},
};

pub(super) struct ActiveTunnel {
    pub(super) id: u64,
    pub(super) generation: u64,
    pub(super) hostname: String,
    pub(super) url: String,
    pub(super) session: Arc<dyn TunnelSession>,
}

pub(super) struct InFlightStart {
    pub(super) generation: u64,
    pub(super) cancel: CancellationToken,
    pub(super) result: watch::Receiver<Option<Result<Arc<ActiveTunnel>, String>>>,
    pub(super) cleanup: watch::Receiver<bool>,
}

#[derive(Default)]
pub(super) struct ManagerState {
    pub(super) generation: u64,
    pub(super) next_tunnel_id: u64,
    pub(super) next_close_id: u64,
    pub(super) active_starts: usize,
    pub(super) shutting_down: bool,
    pub(super) enabled: bool,
    pub(super) error: Option<String>,
    pub(super) last_connected_at: Option<String>,
    pub(super) tunnel: Option<Arc<ActiveTunnel>>,
    pub(super) cli_pairing_enabled: bool,
    pub(super) cli_pairing: Option<cli_pair::Registration>,
    pub(super) cli_direct: Option<cli_pair::DirectRegistration>,
    pub(super) starting: Option<InFlightStart>,
    pub(super) start_request: Option<Uuid>,
    pub(super) pending_start_request: Option<(Uuid, Arc<OnceLock<String>>)>,
    pub(super) cancelled_starts: HashMap<Uuid, Instant>,
    pub(super) closing: Option<(u64, watch::Receiver<bool>)>,
}

impl ManagerState {
    pub(super) fn take_tunnel(&mut self) -> Option<Arc<ActiveTunnel>> {
        self.cli_pairing = None;
        self.tunnel.take()
    }

    pub(super) fn register_closing(&mut self, rx: watch::Receiver<bool>) -> (u64, Option<watch::Receiver<bool>>) {
        self.next_close_id = self.next_close_id.wrapping_add(1);
        let id = self.next_close_id;
        let prev = self.closing.replace((id, rx)).map(|(_, prev_rx)| prev_rx);
        (id, prev)
    }

    pub(super) fn finish_closing(&mut self, close_id: u64) {
        if self.closing.as_ref().is_some_and(|(id, _)| *id == close_id) {
            self.closing = None;
        }
    }

    pub(super) fn prune_cancelled_starts(&mut self) {
        let pending = self.pending_start_request.as_ref().map(|(id, _)| *id);
        self.cancelled_starts.retain(|id, time| Some(*id) == pending || time.elapsed() < tunnel::START_TIMEOUT);
    }
}

pub(super) async fn completed(mut rx: watch::Receiver<bool>, limit: Duration) -> bool {
    matches!(tokio::time::timeout(limit, rx.wait_for(|&done| done)).await, Ok(Ok(_)))
}

pub(super) struct PendingStartGuard {
    pub(super) app: Shared,
    pub(super) request: Option<Uuid>,
}

impl PendingStartGuard {
    pub(super) async fn rollback(&self, devices: &Arc<Lock<devices::Devices>>) -> Result<(), StartError> {
        let result = devices::set_starts_on_launch_async(devices, false).await;
        // The lifecycle gate still belongs to this start. A queued cancellation keeps its
        // own receipt even if another start replaces the manager's error before it runs.
        let mut state = self.app.remote_control.state.lock().unwrap();
        if let Err(err) = result {
            state.error = Some(err.clone());
            state.start_request = self.request;
            if let Some((_, receipt)) = &state.pending_start_request {
                let _ = receipt.set(err.clone());
            }
            return Err(StartError::Failed(err));
        }
        state.start_request = None;
        state.error = None;
        Ok(())
    }
}

impl Drop for PendingStartGuard {
    fn drop(&mut self) {
        if let Some(id) = self.request {
            let mut state = self.app.remote_control.state.lock().unwrap();
            if state.pending_start_request.as_ref().is_some_and(|(pending, _)| *pending == id) {
                state.pending_start_request = None;
            }
        }
    }
}

pub(super) struct CancelOnDrop(pub(super) CancellationToken);
impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

/// Ensures `state.starting`, `active_starts`, `result_tx`, lease, and ingress settle even if the
/// start task panics.
pub(super) struct StartingGuard {
    pub(super) app: Shared,
    pub(super) generation: u64,
    pub(super) result_tx: watch::Sender<Option<Result<Arc<ActiveTunnel>, String>>>,
    pub(super) settled: bool,
    pub(super) cleanup: Option<watch::Sender<bool>>,
}

impl StartingGuard {
    pub(super) async fn finish(mut self, outcome: Result<Arc<ActiveTunnel>, String>) {
        self.settled = true;
        {
            let mut state = self.app.remote_control.state.lock().unwrap();
            state.active_starts = state.active_starts.saturating_sub(1);
            let finished = state.starting.take_if(|s| s.generation == self.generation);
            if let Some(start) = finished
                && self.cleanup.is_none()
                && state.closing.is_none()
            {
                // A failed close before readiness also fences a subsequent Stop or shutdown.
                state.register_closing(start.cleanup);
            }
        }
        Manager::release_lease_if_idle_async(&self.app).await;
        let _ = self.result_tx.send(Some(outcome));
        if let Some(cleanup) = self.cleanup.take() {
            let _ = cleanup.send(true);
        }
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
                handle.spawn(Manager::release(app, generation, close_id, None, [None, prev_closing], close_tx));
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
