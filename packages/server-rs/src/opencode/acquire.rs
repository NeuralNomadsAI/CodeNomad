//! Coalesced OpenCode daemon discovery, startup, admission and endpoint attachment.
use std::{
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

use futures_util::FutureExt;
use tokio::time::Instant;

use super::{
    admission::{self, Refusal},
    connection::{Native, NativeInner},
    daemon::{self, Endpoint},
    launch, read_json,
};

/// `Ok(None)` signals that a reconnect or binary change superseded this flight; callers rejoin `acquire()`.
pub(super) type AcquireFlight =
    futures_util::future::Shared<futures_util::future::BoxFuture<'static, Result<Option<Arc<Endpoint>>, Refusal>>>;

impl Native {
    fn start_or_join_acquire_flight(&self, deadline: Instant) -> AcquireFlight {
        let mut slot = self.inner.inflight.lock().unwrap();
        if let Some((_, existing)) = slot.as_ref() {
            existing.clone()
        } else {
            let id = self.inner.next_flight_id.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
            let inner = self.inner.clone();
            let shared_deadline = deadline.max(Instant::now() + daemon::TIMEOUT);
            let (tx, rx) = tokio::sync::oneshot::channel();
            let shared: AcquireFlight =
                async move { rx.await.unwrap_or_else(|_| Err(Refusal::Failed("OpenCode acquisition stopped".into()))) }
                    .boxed()
                    .shared();
            struct AcquireFlightGuard {
                inner: Arc<NativeInner>,
                id: u64,
            }
            impl Drop for AcquireFlightGuard {
                fn drop(&mut self) {
                    let mut slot = self.inner.inflight.lock().unwrap_or_else(|e| e.into_inner());
                    if slot.as_ref().is_some_and(|(current_id, _)| *current_id == self.id) {
                        *slot = None;
                    }
                }
            }
            *slot = Some((id, shared.clone()));
            drop(slot);
            let flight_guard = AcquireFlightGuard { inner: Arc::clone(&inner), id };
            tokio::spawn(async move {
                let _flight_guard = flight_guard;
                let result = run_acquire(&inner, id, shared_deadline).await;
                let mut slot = inner.inflight.lock().unwrap_or_else(|e| e.into_inner());
                if slot.as_ref().is_some_and(|(current_id, _)| *current_id == id) {
                    *slot = None;
                }
                drop(slot);
                let _ = tx.send(result);
            });
            shared
        }
    }

    /// `OpenCodeSharedService.connect`: returns a validated connection immediately, triggering a
    /// single coalesced background rediscovery once `RECHECK` (30 s) has elapsed (stale-while-
    /// revalidate) so healthy traffic is never blocked by periodic CLI probes. Cold starts and
    /// explicitly invalidated connections block on discovery, startup when nothing runs, and
    /// admission. A recheck that fails or finds nothing keeps a working connection; a different
    /// daemon replaces it. Runs in a detached shared flight so cancelling one waiter never aborts
    /// another's acquisition.
    pub async fn acquire(&self, deadline: Instant) -> Result<Arc<Endpoint>, Refusal> {
        if self.inner.lifecycle.read().unwrap().is_none() {
            return self.endpoint().ok_or_else(|| Refusal::Failed("OpenCode fixture endpoint is missing".into()));
        }
        for _ in 0..8 {
            let stale_current = {
                let current = self.inner.endpoint.read().unwrap();
                let validated = *self.inner.validated.lock().unwrap();
                match (current.as_ref(), validated) {
                    (Some(current), Some(at)) if self.inner.validation_fresh(at) => return Ok(current.clone()),
                    (Some(current), Some(_)) => Some(current.clone()),
                    _ => None,
                }
            };
            if let Some(current) = stale_current {
                drop(self.start_or_join_acquire_flight(deadline));
                return Ok(current);
            }
            let flight = self.start_or_join_acquire_flight(deadline);
            match tokio::time::timeout_at(deadline, flight)
                .await
                .map_err(|_| Refusal::Failed("Timed out waiting for OpenCode".into()))??
            {
                Some(endpoint) => return Ok(endpoint),
                None => continue,
            }
        }
        Err(Refusal::Failed("OpenCode connection was invalidated during discovery".into()))
    }

    /// `lifecycle.discover()`: the running daemon, never started. The bench's fixture endpoint
    /// reports the version its `/api/info` declares, as the reference remembers it.
    pub async fn discover(&self, binary: &str, deadline: Instant) -> Result<Option<Endpoint>, String> {
        if let Some(lifecycle) = self.lifecycle_for(binary) {
            return lifecycle.discover(deadline).await;
        }
        let Some(mut endpoint) = self.endpoint().map(|e| (*e).clone()) else { return Ok(None) };
        let info = self.get("/api/info").timeout(Duration::from_secs(5)).send().await.map_err(|e| e.to_string())?;
        endpoint.version = read_json(info, 64 * 1024)
            .await
            .ok()
            .and_then(|v| v["version"].as_str().map(str::to_owned))
            .unwrap_or_default();
        Ok(Some(endpoint))
    }

    /// Validate and attach an already running daemon without starting one.
    pub(crate) async fn attach_running(&self, deadline: Instant) -> Result<Option<Arc<Endpoint>>, Refusal> {
        if let Some(endpoint) = self.endpoint().filter(|endpoint| self.current(endpoint)) {
            return Ok(Some(endpoint));
        }
        let generation = self.inner.generation.load(Ordering::SeqCst);
        let Some(lifecycle) = self.inner.lifecycle.read().unwrap().clone() else { return Ok(None) };
        let Some(found) = lifecycle.discover(deadline).await? else { return Ok(None) };
        let capabilities = tokio::time::timeout_at(deadline, admission::inspect(self.client_for(&found), &found))
            .await
            .map_err(|_| Refusal::Failed("Timed out validating the running OpenCode daemon".into()))??;
        self.attach_discovered(generation, found, capabilities).map(Some)
    }

    pub(super) fn attach_discovered(
        &self,
        generation: u64,
        found: Endpoint,
        capabilities: admission::Capabilities,
    ) -> Result<Arc<Endpoint>, Refusal> {
        let mut endpoint = self.inner.endpoint.write().unwrap();
        let mut validated = self.inner.validated.lock().unwrap();
        if self.inner.generation.load(Ordering::SeqCst) != generation {
            return Err(Refusal::Failed("OpenCode connection changed during discovery".into()));
        }
        if validated.is_some()
            && let Some(current) = endpoint.as_ref()
        {
            return Ok(current.clone());
        }
        let found = Arc::new(found);
        self.inner.set_endpoint(&mut endpoint, Some(found.clone()));
        *self.inner.capabilities.write().unwrap() = capabilities;
        self.inner.record_validated(&mut validated);
        self.inner.retired.notify_waiters();
        Ok(found)
    }
}

fn is_active_flight(inner: &NativeInner, flight_id: u64) -> bool {
    inner.inflight.lock().unwrap().as_ref().is_some_and(|(id, _)| *id == flight_id)
}

async fn run_acquire(inner: &NativeInner, flight_id: u64, deadline: Instant) -> Result<Option<Arc<Endpoint>>, Refusal> {
    for _attempt in 0..6 {
        if !is_active_flight(inner, flight_id) {
            return Ok(None);
        }
        let generation = inner.generation.load(Ordering::SeqCst);
        let Some(lifecycle) = inner.lifecycle.read().unwrap().clone() else {
            return inner
                .endpoint
                .read()
                .unwrap()
                .clone()
                .map(Some)
                .ok_or_else(|| Refusal::Failed("OpenCode fixture endpoint is missing".into()));
        };
        let validated = *inner.validated.lock().unwrap();
        let current = inner.endpoint.read().unwrap().clone();
        let found = match (&current, validated) {
            (Some(current), Some(at)) if inner.validation_fresh(at) => return Ok(Some(current.clone())),
            (Some(current), Some(_)) => match lifecycle.discover(deadline).await {
                Ok(Some(found)) if found != **current => found,
                _ => {
                    let mut validated = inner.validated.lock().unwrap();
                    if !is_active_flight(inner, flight_id) {
                        return Ok(None);
                    }
                    if validated.is_none() || inner.generation.load(Ordering::SeqCst) != generation {
                        // Connection was invalidated or binary changed while discovery ran;
                        // retry acquisition within the same request deadline (TS `opencode-service.ts:196-204`).
                        continue;
                    }
                    inner.record_validated(&mut validated);
                    return Ok(Some(current.clone()));
                }
            },
            _ => match lifecycle.discover(deadline).await {
                Ok(Some(found)) => found,
                Ok(None) => {
                    if !is_active_flight(inner, flight_id) {
                        return Ok(None);
                    }
                    if inner.generation.load(Ordering::SeqCst) != generation {
                        continue;
                    }
                    // Match TS `ensure()`: validate profile startup env and run a final discovery
                    // before launching `service start`, checking generation right before spawn.
                    let environment = match launch::daemon_environment_from_config(lifecycle.config_path.as_deref()) {
                        Ok(env) => env,
                        Err(err) => {
                            return if is_active_flight(inner, flight_id) {
                                Err(Refusal::Failed(err))
                            } else {
                                Ok(None)
                            };
                        }
                    };
                    match lifecycle.discover(deadline).await {
                        Ok(Some(found)) => found,
                        Ok(None) => {
                            if !is_active_flight(inner, flight_id) {
                                return Ok(None);
                            }
                            if inner.generation.load(Ordering::SeqCst) != generation {
                                continue;
                            }
                            // A dead login unit is revived here: two discoveries found no daemon, so
                            // starting it cannot race a live one, and the binary the unit names is the
                            // one acquisition is about to use.
                            match revive_login_unit(inner, flight_id, generation, &lifecycle, &environment, deadline)
                                .await
                            {
                                Some(found) => found,
                                None => {
                                    // The revival can spend tens of seconds in systemctl and sleeps; a flight
                                    // superseded or a binary switched during that window must not spawn the
                                    // old binary.
                                    if !is_active_flight(inner, flight_id) {
                                        return Ok(None);
                                    }
                                    if inner.generation.load(Ordering::SeqCst) != generation {
                                        continue;
                                    }
                                    match lifecycle.start_with_env(&environment, deadline).await {
                                        Ok(found) => found,
                                        Err(err) => {
                                            return if is_active_flight(inner, flight_id) {
                                                Err(Refusal::Failed(err))
                                            } else {
                                                Ok(None)
                                            };
                                        }
                                    }
                                }
                            }
                        }
                        Err(err) => {
                            return if is_active_flight(inner, flight_id) { Err(err.into()) } else { Ok(None) };
                        }
                    }
                }
                Err(err) => {
                    return if is_active_flight(inner, flight_id) { Err(err.into()) } else { Ok(None) };
                }
            },
        };
        if !is_active_flight(inner, flight_id) {
            return Ok(None);
        }
        if inner.generation.load(Ordering::SeqCst) != generation {
            continue;
        }
        if current.as_ref().is_some_and(|old| **old != found) {
            // Retire the replaced daemon immediately upon discovering a different endpoint
            // (TS `opencode-service.ts:196-200, 333-343`), even if admitting the replacement fails.
            {
                let mut endpoint = inner.endpoint.write().unwrap();
                let mut validated = inner.validated.lock().unwrap();
                if !is_active_flight(inner, flight_id) {
                    return Ok(None);
                }
                if inner.generation.load(Ordering::SeqCst) != generation {
                    continue;
                }
                inner.set_endpoint(&mut endpoint, None);
                *inner.capabilities.write().unwrap() = admission::Capabilities::default();
                *validated = None;
            }
            inner.retired.notify_waiters();
        }
        let capabilities = match admission::inspect(inner.client_for(&found), &found).await {
            Ok(capabilities) => capabilities,
            Err(err) => return if is_active_flight(inner, flight_id) { Err(err) } else { Ok(None) },
        };
        let found = Arc::new(found);
        {
            let mut endpoint = inner.endpoint.write().unwrap();
            let mut validated = inner.validated.lock().unwrap();
            if !is_active_flight(inner, flight_id) {
                return Ok(None);
            }
            if inner.generation.load(Ordering::SeqCst) != generation {
                continue;
            }
            inner.set_endpoint(&mut endpoint, Some(found.clone()));
            *inner.capabilities.write().unwrap() = capabilities;
            inner.record_validated(&mut validated);
        }
        inner.retired.notify_waiters();
        return Ok(Some(found));
    }
    Err(Refusal::Failed("OpenCode connection was invalidated during discovery".into()))
}

/// The revival may not consume the whole acquisition window: slow systemctl calls and
/// the settling wait must leave the lazy spawn time to start a daemon of its own.
const REVIVE_BUDGET: Duration = Duration::from_secs(20);

/// The lazy spawn is the moment the server would start OpenCode itself; just before
/// it, revive a failed login unit (a systemd start-limit lock-out) and adopt the
/// daemon systemd started — a unit this call started (`Started`) or one already
/// active but possibly not yet registered (`Registering`). The whole revival — the
/// systemctl calls, the settling wait and the discoveries — is bounded by `deadline`
/// and by `REVIVE_BUDGET` within it (an already-expired one skips it entirely) and
/// abandoned (`None`) when the acquisition flight is superseded or the binary
/// switched — before anything starts and at every wait — as well as on timeout (a
/// dropped `systemctl` child dies via `kill_on_drop`).
async fn revive_login_unit(
    inner: &NativeInner,
    flight_id: u64,
    generation: u64,
    lifecycle: &daemon::Lifecycle,
    environment: &[(String, String)],
    deadline: Instant,
) -> Option<Endpoint> {
    if Instant::now() >= deadline {
        return None;
    }
    // Never the whole window: the lazy spawn that follows keeps time to register a
    // daemon of its own.
    let revive_by = deadline.min(Instant::now() + REVIVE_BUDGET);
    let still_current = || is_active_flight(inner, flight_id) && inner.generation.load(Ordering::SeqCst) == generation;
    tokio::time::timeout_at(revive_by, async {
        match super::login_start::revive_opencode_login(lifecycle, environment, &still_current).await {
            super::login_start::LoginUnitRevival::Idle => return None,
            // `systemctl start` returns when systemd forks the unit's daemon, before it
            // registers; give it a bounded head start so acquisition adopts it instead of
            // racing a lazy spawn that would start a second daemon.
            _ => {
                for attempt in 0..3 {
                    if attempt > 0 {
                        tokio::time::sleep(Duration::from_secs(1)).await;
                    }
                    // A superseded flight stops waiting for the daemon systemd started for it.
                    if !still_current() {
                        return None;
                    }
                    if let Some(found) = lifecycle.discover(deadline).await.ok().flatten() {
                        return Some(found);
                    }
                }
                None
            }
        }
    })
    .await
    .unwrap_or(None)
}
