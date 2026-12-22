use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use axum::{Json, http::StatusCode as Status};
use serde_json::{Value, json};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::{Shared, auth::devices};

use super::{
    Manager, REMOTE_CONTROL_DISABLED, StartError,
    state::{CancelOnDrop, ManagerState, PendingStartGuard, completed},
};

const MAX_CANCELLED_STARTS: usize = 128;

impl Manager {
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
            if state.enabled && d.starts_on_launch() && d.is_persisted() {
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
                    let (pending, owns_launch) = {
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
                        state.pending_start_request = request.map(|id| (id, Arc::default()));
                        (PendingStartGuard { app: app_task.clone(), request }, !state.enabled)
                    };
                    devices::set_starts_on_launch_async(&devices_task, true).await.map_err(StartError::Failed)?;
                    let lease_guard = app_task.remote_control.lease_io.clone().lock_owned().await;
                    // Shutdown preserves resume unless an explicit Stop already cancelled this start.
                    let cancelled = |state: &ManagerState| {
                        request.is_some_and(|id| state.cancelled_starts.contains_key(&id))
                            || (!state.shutting_down && caller_gone.is_cancelled())
                    };
                    let skip_lease = {
                        let state = app_task.remote_control.state.lock().unwrap();
                        state.shutting_down || cancelled(&state)
                    };
                    // Explicit Start proceeds even if another backend holds the launch lease; acquire
                    // while `lease_guard` lives inside `spawn_blocking` so it stays serialized with release.
                    let lease = app_task.remote_control.lease.read().unwrap().clone();
                    let (lease_guard, acquired) = if skip_lease {
                        (lease_guard, false)
                    } else {
                        lease
                            .try_acquire_guarded(lease_guard)
                            .await
                            .ok_or_else(|| StartError::Failed("Remote Control lease task failed".into()))?
                    };
                    let transition = {
                        let mut state = app_task.remote_control.state.lock().unwrap();
                        let stopped = cancelled(&state);
                        if stopped || state.shutting_down {
                            Err((stopped, acquired && Self::is_idle(&state)))
                        } else {
                            if !state.enabled {
                                state.generation = state.generation.wrapping_add(1);
                                state.enabled = true;
                                state.start_request = request;
                            }
                            state.error = None;
                            if acquired {
                                app_task.remote_control.sync_cli_pairing(&app_task, &mut state);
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
                        Err((stopped, should_release)) => {
                            if should_release {
                                lease.release_guarded(lease_guard).await;
                            } else {
                                drop(lease_guard);
                            }
                            // Stop can arrive during release. End admission under the same lock
                            // as the final decision, keeping the receipt live through rollback.
                            let stopped = {
                                let mut state = app_task.remote_control.state.lock().unwrap();
                                let stopped = stopped || cancelled(&state);
                                if !stopped {
                                    state.pending_start_request = None;
                                }
                                stopped
                            };
                            if stopped && owns_launch {
                                pending.rollback(&devices_task).await?;
                            }
                            Err(StartError::Failed(if stopped {
                                "Remote Control was stopped".into()
                            } else {
                                "Remote Control is shutting down".into()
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

    pub(super) async fn start_at_launch(&self, app: &Shared) -> Result<(), String> {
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

    pub(super) async fn stop_requested(&self, app: &Shared, request: Option<Uuid>) -> Result<Value, crate::Error> {
        // Record targeted start cancellations immediately before awaiting `lifecycle_gate` so
        // cancelling a non-owning request never blocks on another start's I/O, while cancelling an
        // in-flight slow-path `start(Some(id))` still waits for rollback on `lifecycle_gate`.
        let mut rollback = None;
        if let Some(id) = request {
            let mut state = self.state.lock().unwrap();
            state.prune_cancelled_starts();
            if !state.cancelled_starts.contains_key(&id) && state.cancelled_starts.len() >= MAX_CANCELLED_STARTS {
                return Err((Status::TOO_MANY_REQUESTS, Json(json!({"code": "remote_control_cancel_limit"}))));
            }
            state.cancelled_starts.insert(id, Instant::now());
            if state.start_request != request {
                let Some((_, receipt)) = state.pending_start_request.as_ref().filter(|(pending, _)| *pending == id)
                else {
                    drop(state);
                    return Ok(self.status(app, true));
                };
                rollback = Some(receipt.clone());
            }
        }
        if let Some(receipt) = rollback {
            let _lifecycle = self.lifecycle_gate.lock().await;
            if let Some(err) = receipt.get() {
                return Err(crate::error(Status::SERVICE_UNAVAILABLE, err));
            }
            return Ok(self.status(app, true));
        }
        let (close_tx, close_rx) = watch::channel(false);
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
                let tunnel = state.take_tunnel();
                app_task.remote_control.sync_cli_pairing(&app_task, &mut state);
                (state.generation, close_id, tunnel, prev_cleanup, prev_closing)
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
                    state.start_request = request;
                }
            }
            Some(persist_err)
        })
        .await
        .map_err(|_| crate::error(Status::SERVICE_UNAVAILABLE, "Remote Control stop failed"))?;
        let Some(persist_err) = outcome else {
            return Ok(self.status(app, true));
        };
        let closed = completed(close_rx, Duration::from_secs(15)).await;
        if let Some(err) = persist_err {
            return Err(crate::error(Status::SERVICE_UNAVAILABLE, &err));
        }
        if !closed {
            return Err(crate::error(Status::SERVICE_UNAVAILABLE, "Remote Control tunnel is still closing"));
        }
        Ok(self.status(app, true))
    }

    /// Stops the tunnel and ingress on server exit without clearing `startsOnLaunch`.
    pub async fn shutdown(&self, app: &Shared) -> bool {
        let (close_tx, mut close_rx) = watch::channel(false);
        let (stop_gen, close_id, tunnel, prev_cleanup, prev_closing, rollback) = {
            let mut state = self.state.lock().unwrap();
            state.shutting_down = true;
            state.enabled = false;
            state.generation = state.generation.wrapping_add(1);
            let prev_cleanup = state.starting.as_ref().map(|s| {
                s.cancel.cancel();
                s.cleanup.clone()
            });
            // Stop can still arrive while this start is waiting for the lease.
            let rollback = state.pending_start_request.as_ref().map(|(_, receipt)| receipt.clone());
            let (close_id, prev_closing) = state.register_closing(close_rx.clone());
            let tunnel = state.take_tunnel();
            self.sync_cli_pairing(app, &mut state);
            (state.generation, close_id, tunnel, prev_cleanup, prev_closing, rollback)
        };
        app.previews.revoke_devices();
        if let Some(devices) = &app.devices {
            devices.lock().unwrap().drop_all_principals();
        }
        self.spawn_release(app, stop_gen, close_id, tunnel, prev_cleanup, prev_closing, close_tx);
        // The detached start may still be writing the launch choice after releasing lease_io.
        tokio::time::timeout(Duration::from_secs(15), async {
            let closed = close_rx.wait_for(|&done| done).await.is_ok();
            if let Some(receipt) = rollback {
                let _lifecycle = self.lifecycle_gate.lock().await;
                return closed && receipt.get().is_none();
            }
            closed
        })
        .await
        .unwrap_or(false)
    }
}
