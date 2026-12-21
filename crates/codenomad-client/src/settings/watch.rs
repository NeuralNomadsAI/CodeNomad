use super::Owner;
use crate::{Wake, backend::Backend, recovery::Input, runtime, stream};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicU16, Ordering::SeqCst},
    },
    time::Duration,
};

const MAX_MISSION_NOTICES: usize = 128;

fn preferences_watch_backoff(consecutive_failures: u32) -> Duration {
    Duration::from_millis(250 * (1u64 << consecutive_failures.min(5)))
}

fn has_generic_mission_activity(
    batch: &[crate::transport::WorkspaceEvent],
    workspace_id: &str,
) -> bool {
    batch.iter().any(|item| {
        matches!(
            item,
            crate::transport::WorkspaceEvent::MissionActivityChanged {
                workspace_id: w,
                session_id: None,
                settled_request: None,
            } if w == workspace_id
        )
    })
}

/// Collapses unsettled `MissionActivityChanged` notices for `workspace_id` into at most one
/// workspace-wide notice without dropping `settled_request: Some(...)`.
/// Returns `true` when the workspace-wide notice is present in `batch` afterwards.
fn collapse_mission_activity(
    batch: &mut Vec<crate::transport::WorkspaceEvent>,
    workspace_id: &str,
    ensure_generic: bool,
) -> bool {
    use crate::transport::WorkspaceEvent::MissionActivityChanged;
    let before = batch.len();
    batch.retain(|item| {
        !matches!(
            item,
            MissionActivityChanged {
                workspace_id: w,
                settled_request: None,
                ..
            } if w == workspace_id
        )
    });
    let removed = batch.len() < before;
    if !(ensure_generic || removed) {
        return has_generic_mission_activity(batch, workspace_id);
    }
    if has_generic_mission_activity(batch, workspace_id) {
        return true;
    }
    if batch.len() < MAX_MISSION_NOTICES {
        batch.push(MissionActivityChanged {
            workspace_id: workspace_id.to_owned(),
            session_id: None,
            settled_request: None,
        });
        return true;
    }
    false
}

/// Coalesces Mission notices into `batch`. Returns `(changed, overflowed)` where `overflowed`
/// is only set when notices cannot fit within `MAX_MISSION_NOTICES` after collapsing unsettled
/// activity notices.
fn push_mission_notice(
    batch: &mut Vec<crate::transport::WorkspaceEvent>,
    event: crate::transport::WorkspaceEvent,
) -> (bool, bool) {
    use crate::transport::WorkspaceEvent::{
        MissionActivityChanged, MissionChanged, MissionsReconnected, SessionGoalChanged,
    };
    match event {
        MissionChanged {
            workspace_id,
            mission_id,
            revision,
        } => {
            if let Some(MissionChanged { revision: prev, .. }) = batch.iter_mut().find(|item| {
                matches!(
                    item,
                    MissionChanged {
                        workspace_id: w,
                        mission_id: m,
                        ..
                    } if w == &workspace_id && m == &mission_id
                )
            }) {
                let next = (*prev).max(revision);
                let changed = next != *prev;
                *prev = next;
                return (changed, false);
            }
            if batch.len() >= MAX_MISSION_NOTICES {
                collapse_mission_activity(batch, &workspace_id, false);
            }
            if batch.len() >= MAX_MISSION_NOTICES {
                batch.clear();
                batch.push(MissionChanged {
                    workspace_id,
                    mission_id,
                    revision,
                });
                return (true, true);
            }
            batch.push(MissionChanged {
                workspace_id,
                mission_id,
                revision,
            });
            (true, false)
        }
        MissionActivityChanged {
            workspace_id,
            session_id,
            settled_request,
        } => {
            if settled_request.is_none() {
                if has_generic_mission_activity(batch, &workspace_id) {
                    return (false, false);
                }
                if session_id.is_none() {
                    batch.retain(|item| {
                        !matches!(
                            item,
                            MissionActivityChanged {
                                workspace_id: w,
                                settled_request: None,
                                ..
                            } if w == &workspace_id
                        )
                    });
                } else if batch.iter().any(|item| {
                    matches!(
                        item,
                        MissionActivityChanged {
                            workspace_id: w,
                            session_id: s,
                            ..
                        } if w == &workspace_id && s == &session_id
                    )
                }) {
                    return (false, false);
                }
            } else if batch.iter().any(|item| {
                matches!(
                    item,
                    MissionActivityChanged {
                        workspace_id: w,
                        session_id: s,
                        settled_request: r,
                    } if w == &workspace_id && s == &session_id && r == &settled_request
                )
            }) {
                return (false, false);
            }
            if batch.len() >= MAX_MISSION_NOTICES {
                let collapsed =
                    collapse_mission_activity(batch, &workspace_id, settled_request.is_none());
                if settled_request.is_none() {
                    if collapsed {
                        return (true, false);
                    }
                    batch.clear();
                    batch.push(MissionActivityChanged {
                        workspace_id,
                        session_id: None,
                        settled_request: None,
                    });
                    return (true, true);
                }
                if batch.len() >= MAX_MISSION_NOTICES {
                    batch.clear();
                    batch.push(MissionActivityChanged {
                        workspace_id,
                        session_id,
                        settled_request,
                    });
                    return (true, true);
                }
            }
            batch.push(MissionActivityChanged {
                workspace_id,
                session_id,
                settled_request,
            });
            (true, false)
        }
        SessionGoalChanged {
            workspace_id,
            session_id,
            snapshot,
        } => {
            if let Some(SessionGoalChanged { snapshot: prev, .. }) = batch.iter_mut().find(|item| {
                matches!(
                    item,
                    SessionGoalChanged {
                        workspace_id: w,
                        session_id: s,
                        ..
                    } if w == &workspace_id && s == &session_id
                )
            }) {
                let changed = *prev != snapshot;
                *prev = snapshot;
                return (changed, false);
            }
            if batch.len() >= MAX_MISSION_NOTICES {
                collapse_mission_activity(batch, &workspace_id, false);
            }
            if batch.len() >= MAX_MISSION_NOTICES {
                batch.clear();
                batch.push(SessionGoalChanged {
                    workspace_id,
                    session_id,
                    snapshot,
                });
                return (true, true);
            }
            batch.push(SessionGoalChanged {
                workspace_id,
                session_id,
                snapshot,
            });
            (true, false)
        }
        MissionsReconnected { workspace_id } => {
            if batch
                .iter()
                .any(|item| matches!(item, MissionsReconnected { workspace_id: w } if w == &workspace_id))
            {
                return (false, false);
            }
            if batch.len() >= MAX_MISSION_NOTICES {
                batch.clear();
                batch.push(MissionsReconnected { workspace_id });
                return (true, true);
            }
            batch.push(MissionsReconnected { workspace_id });
            (true, false)
        }
        other => {
            let overflow = if batch.len() >= MAX_MISSION_NOTICES {
                batch.clear();
                true
            } else {
                false
            };
            batch.push(other);
            (true, overflow)
        }
    }
}

/// Host preferences subscription with an optional workspace filter for Mission events.
pub struct PreferencesWatch {
    _cancel: crate::Sender<()>,
    closed: crate::Receiver<()>,
    dirty: Arc<AtomicU16>,
    connected: Arc<std::sync::atomic::AtomicBool>,
    missions: Arc<Mutex<Vec<crate::transport::WorkspaceEvent>>>,
    sidecars: Arc<Mutex<Vec<crate::transport::WorkspaceEvent>>>,
    direct_threads: Arc<Mutex<Vec<String>>>,
    client_id: String,
    project: Option<String>,
}

impl PreferencesWatch {
    pub fn task(
        mut backend: Backend,
        project: Option<&str>,
        wake: Wake,
    ) -> (Self, impl std::future::Future<Output = ()> + 'static) {
        let (hold, cancel) = crate::bounded(1);
        let (close, closed) = crate::bounded(1);
        let dirty = Arc::new(AtomicU16::new(0));
        let notices = dirty.clone();
        let connected = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let connected_state = connected.clone();
        let missions = Arc::new(Mutex::new(Vec::new()));
        let mission_notices = missions.clone();
        let sidecars = Arc::new(Mutex::new(Vec::new()));
        let sidecar_notices = sidecars.clone();
        let direct_threads = Arc::new(Mutex::new(Vec::new()));
        let direct_notices = direct_threads.clone();
        let project = project.map(str::to_owned);
        backend.workspace = project.clone().unwrap_or_default();
        backend.session.clear();
        backend.client_id.push_str("-preferences");
        let client_id = backend.client_id.clone();
        let run = async move {
            let mut disconnected = false;
            let mut consecutive_failures: u32 = 0;
            for epoch in 1u64.. {
                if cancel.is_closed() {
                    break;
                }
                if backend.client.tracks_server_attestation()
                    || (epoch > 1 && backend.client.needs_capability_recheck())
                {
                    enum Attest {
                        Done(crate::history::Result<()>),
                        Cancelled,
                    }
                    let outcome = futures_lite::future::or(
                        async {
                            let _ = cancel.recv().await;
                            Attest::Cancelled
                        },
                        async { Attest::Done(backend.attest_server().await.map(|_| ())) },
                    )
                    .await;
                    match outcome {
                        Attest::Cancelled => break,
                        Attest::Done(Ok(())) => {}
                        Attest::Done(Err(err)) => {
                            if crate::http::authentication_expired(&err) {
                                notices.fetch_or(4, SeqCst);
                                break;
                            }
                            if !disconnected {
                                disconnected = true;
                                if notices.fetch_or(64, SeqCst) & 64 == 0 {
                                    wake();
                                }
                            }
                            let delay = preferences_watch_backoff(consecutive_failures);
                            consecutive_failures = consecutive_failures.saturating_add(1);
                            futures_lite::future::or(
                                async {
                                    let _ = cancel.recv().await;
                                },
                                runtime::sleep(delay),
                            )
                            .await;
                            continue;
                        }
                    }
                }
                let (output, events) = crate::bounded(16);
                let state = Arc::new(stream::State::default());
                let cancel_state = state.clone();
                let cancel_watch = cancel.clone();
                let (done_watch_tx, done_watch_rx) = crate::bounded::<()>(1);
                let mut opened = false;
                let (result, ((), ())) = futures_lite::future::zip(
                    async {
                        let output = output;
                        let res = stream::read(&backend, epoch, &output, &state).await;
                        drop(done_watch_tx);
                        res
                    },
                    futures_lite::future::zip(
                        async {
                            while let Ok(event) = events.recv().await {
                                let flag = match event {
                                    Input::Opened(e) => {
                                        opened = true;
                                        connected_state.store(true, SeqCst);
                                        if e > 1 {
                                            11 | 16 | 32 | 128 | 256 | 512 | 1024
                                        } else {
                                            11 | 32 | 256 | 512 | 1024
                                        }
                                    }
                                    Input::Hint(_, _, _) => 11 | 16 | 32 | 128 | 256 | 512 | 1024,
                                    Input::Preferences(Owner::Config) => 1,
                                    Input::Preferences(Owner::State) => 2,
                                    Input::Preferences(Owner::Server) => 32,
                                    Input::Workspace(
                                        _,
                                        crate::transport::WorkspaceEvent::MemoryChanged,
                                    ) => 8,
                                    Input::Workspace(
                                        _,
                                        crate::transport::WorkspaceEvent::DirectThreadUpdated {
                                            thread_id,
                                            ..
                                        },
                                    ) => {
                                        if thread_id.is_empty() {
                                            let mut batch = direct_notices.lock().unwrap();
                                            let prev = notices.fetch_or(512, SeqCst);
                                            batch.clear();
                                            drop(batch);
                                            if prev & 512 == 0 {
                                                wake();
                                            }
                                            0
                                        } else {
                                            let mut batch = direct_notices.lock().unwrap();
                                            let should_wake = if notices.load(SeqCst) & 512 != 0 {
                                                false
                                            } else if batch.iter().any(|id| id == &thread_id) {
                                                false
                                            } else if batch.len() == 128 {
                                                let prev = notices.fetch_or(512, SeqCst);
                                                batch.clear();
                                                prev & 512 == 0
                                            } else {
                                                batch.push(thread_id);
                                                true
                                            };
                                            drop(batch);
                                            if should_wake {
                                                wake();
                                            }
                                            0
                                        }
                                    }
                                    Input::Workspace(
                                        _,
                                        crate::transport::WorkspaceEvent::DeviceRequestsChanged,
                                    ) => 256,
                                    Input::Workspace(
                                        _,
                                        crate::transport::WorkspaceEvent::TelegramStatusUpdated,
                                    ) => 1024,
                                    Input::Workspace(
                                        _,
                                        event @ (crate::transport::WorkspaceEvent::SidecarUpdated(_)
                                        | crate::transport::WorkspaceEvent::SidecarRemoved { .. }),
                                    ) => {
                                        let mut batch = sidecar_notices.lock().unwrap();
                                        let overflow = if batch.len() == 128 {
                                            batch.clear();
                                            true
                                        } else {
                                            false
                                        };
                                        batch.push(event);
                                        drop(batch);
                                        wake();
                                        if overflow { 128 } else { 0 }
                                    }
                                    Input::Workspace(
                                        _,
                                        event @ (crate::transport::WorkspaceEvent::MissionChanged { .. }
                                        | crate::transport::WorkspaceEvent::MissionsReconnected { .. }
                                        | crate::transport::WorkspaceEvent::MissionActivityChanged {
                                            ..
                                        }
                                        | crate::transport::WorkspaceEvent::SessionGoalChanged {
                                            ..
                                        }),
                                    ) => {
                                        let mut batch = mission_notices.lock().unwrap();
                                        let (changed, overflow) =
                                            push_mission_notice(&mut batch, event);
                                        drop(batch);
                                        if changed {
                                            wake();
                                        }
                                        if overflow { 16 } else { 0 }
                                    }
                                    _ => 0,
                                };
                                if flag != 0 && notices.fetch_or(flag, SeqCst) & flag != flag {
                                    wake();
                                }
                            }
                        },
                        async {
                            futures_lite::future::or(
                                async {
                                    let _ = cancel_watch.recv().await;
                                    cancel_state.cancel();
                                },
                                async {
                                    let _ = done_watch_rx.recv().await;
                                },
                            )
                            .await;
                        },
                    ),
                )
                .await;
                connected_state.store(false, SeqCst);
                if cancel.is_closed() || state.is_cancelled() {
                    break;
                }
                if opened {
                    disconnected = false;
                    consecutive_failures = 0;
                }
                if result
                    .as_ref()
                    .is_err_and(crate::http::authentication_expired)
                {
                    notices.fetch_or(4, SeqCst);
                    break;
                }
                if !disconnected {
                    disconnected = true;
                    if notices.fetch_or(64, SeqCst) & 64 == 0 {
                        wake();
                    }
                }
                let delay = preferences_watch_backoff(consecutive_failures);
                consecutive_failures = consecutive_failures.saturating_add(1);
                futures_lite::future::or(
                    async {
                        let _ = cancel.recv().await;
                    },
                    runtime::sleep(delay),
                )
                .await;
            }
            // The EventSource/HTTP response has been dropped before releasing the next reader.
            connected_state.store(false, SeqCst);
            drop(close);
            wake();
        };
        (
            Self {
                _cancel: hold,
                closed,
                dirty,
                connected,
                missions,
                sidecars,
                direct_threads,
                client_id,
                project,
            },
            run,
        )
    }

    pub fn client_id(&self) -> &str {
        &self.client_id
    }

    pub fn is_connected(&self) -> bool {
        self.connected.load(SeqCst)
    }

    pub fn take(&self) -> (bool, bool) {
        let bits = self.dirty.fetch_and(!3, SeqCst);
        (bits & 1 != 0, bits & 2 != 0)
    }

    pub fn take_authentication_required(&self) -> bool {
        self.dirty.fetch_and(!4, SeqCst) & 4 != 0
    }

    pub fn take_memory_changed(&self) -> bool {
        self.dirty.fetch_and(!8, SeqCst) & 8 != 0
    }

    pub fn take_device_requests_changed(&self) -> bool {
        self.dirty.fetch_and(!256, SeqCst) & 256 != 0
    }

    pub fn take_telegram_status_updated(&self) -> bool {
        self.dirty.fetch_and(!1024, SeqCst) & 1024 != 0
    }

    pub fn take_direct_updates(&self) -> (bool, Vec<String>) {
        let mut batch = self.direct_threads.lock().unwrap();
        let threads = std::mem::take(&mut *batch);
        let full = self.dirty.fetch_and(!512, SeqCst) & 512 != 0;
        drop(batch);
        (full, if full { Vec::new() } else { threads })
    }

    pub fn take_missions(&self) -> (bool, Vec<crate::transport::WorkspaceEvent>) {
        let reconnect = self.dirty.fetch_and(!16, SeqCst) & 16 != 0;
        (
            reconnect,
            std::mem::take(&mut *self.missions.lock().unwrap()),
        )
    }

    pub fn take_sidecars(&self) -> (bool, Vec<crate::transport::WorkspaceEvent>) {
        let reconnect = self.dirty.fetch_and(!128, SeqCst) & 128 != 0;
        (
            reconnect,
            std::mem::take(&mut *self.sidecars.lock().unwrap()),
        )
    }

    pub fn project(&self) -> Option<&str> {
        self.project.as_deref()
    }

    pub fn take_server_changed(&self) -> bool {
        self.dirty.fetch_and(!32, SeqCst) & 32 != 0
    }

    pub fn take_disconnected(&self) -> bool {
        self.dirty.fetch_and(!64, SeqCst) & 64 != 0
    }

    pub fn stop(self) -> crate::Receiver<()> {
        self.closed
    }
}

#[cfg(test)]
#[test]
fn preferences_watch_backoff_progression_and_reset_after_opened() {
    assert_eq!(preferences_watch_backoff(0), Duration::from_millis(250));
    assert_eq!(preferences_watch_backoff(1), Duration::from_millis(500));
    assert_eq!(preferences_watch_backoff(2), Duration::from_secs(1));
    assert_eq!(preferences_watch_backoff(3), Duration::from_secs(2));
    assert_eq!(preferences_watch_backoff(4), Duration::from_secs(4));
    assert_eq!(preferences_watch_backoff(5), Duration::from_secs(8));
    assert_eq!(preferences_watch_backoff(9), Duration::from_secs(8));

    #[cfg(not(target_arch = "wasm32"))]
    {
        use std::sync::atomic::AtomicUsize;
        use tokio::{
            io::{AsyncReadExt, AsyncWriteExt},
            net::TcpListener,
        };

        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
                let addr = format!("http://{}/", listener.local_addr().unwrap());
                let opens = Arc::new(AtomicUsize::new(0));
                let (done_tx, done_rx) = crate::bounded::<()>(1);
                let opens_srv = opens.clone();
                let server = tokio::spawn(async move {
                    while let Ok((mut sock, _)) = listener.accept().await {
                        let mut buf = [0u8; 4096];
                        let n = sock.read(&mut buf).await.unwrap_or(0);
                        let req = String::from_utf8_lossy(&buf[..n]);
                        if req.starts_with("GET /api/events?") {
                            let count = opens_srv.fetch_add(1, SeqCst) + 1;
                            let _ = sock
                                .write_all(
                                    b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n",
                                )
                                .await;
                            let _ = sock.flush().await;
                            if count >= 6 {
                                let _ = done_tx.try_send(());
                                // Keep open until watch stops.
                                let _ = sock.read(&mut buf).await;
                                break;
                            }
                            tokio::time::sleep(Duration::from_millis(15)).await;
                        }
                    }
                });

                let backend = Backend::unauthenticated(&addr).unwrap();
                let (watch, task) = PreferencesWatch::task(backend, None, Arc::new(|| {}));
                let runner = tokio::spawn(task);
                // Without resetting backoff after `Input::Opened`, 6 opens take >15s.
                // With reset to 250ms, 5 reconnects take ~1.25s.
                tokio::time::timeout(Duration::from_secs(4), done_rx.recv())
                    .await
                    .expect("PreferencesWatch must reset backoff to 250ms after Input::Opened")
                    .unwrap();
                let closed = watch.stop();
                let _ = tokio::time::timeout(Duration::from_secs(2), closed.recv()).await;
                runner.abort();
                server.abort();
            });
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn preferences_watch_preserves_direct_thread_ids_and_signals_full_on_connect() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = format!("http://{}/", listener.local_addr().unwrap());
            let (send_events_tx, send_events_rx) = crate::bounded::<()>(1);
            let (release_tx, release_rx) = crate::bounded::<()>(1);
            let (woke_tx, woke_rx) = crate::bounded::<()>(16);

            let server = tokio::spawn(async move {
                if let Ok((mut sock, _)) = listener.accept().await {
                    let mut buf = [0u8; 4096];
                    let _ = sock.read(&mut buf).await;
                    let _ = sock
                        .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n")
                        .await;
                    let _ = sock.flush().await;
                    if send_events_rx.recv().await.is_ok() {
                        let events = concat!(
                            "data: {\"type\":\"direct.threadUpdated\",\"threadId\":\"dth_b\"}\n\n",
                            "data: {\"type\":\"direct.threadUpdated\",\"threadId\":\"dth_b\"}\n\n",
                            "data: {\"type\":\"direct.threadUpdated\",\"threadId\":\"dth_c\"}\n\n",
                            "data: {\"type\":\"telegram.statusUpdated\",\"configured\":true,\"enabled\":true,\"running\":true,\"pairedCount\":1}\n\n",
                        );
                        let _ = sock.write_all(events.as_bytes()).await;
                        let _ = sock.flush().await;
                    }
                    let _ = release_rx.recv().await;
                }
            });

            let backend = Backend::unauthenticated(&addr).unwrap();
            let wake_out = woke_tx.clone();
            let (watch, task) = PreferencesWatch::task(
                backend,
                None,
                Arc::new(move || {
                    let _ = wake_out.try_send(());
                }),
            );
            let runner = tokio::spawn(task);

            // 1. Wait for initial connect and consume its full-invalidation signal.
            let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
            let mut connected_full = false;
            while tokio::time::Instant::now() < deadline && !connected_full {
                let (full, _) = watch.take_direct_updates();
                if full && watch.is_connected() {
                    connected_full = true;
                    break;
                }
                let _ = tokio::time::timeout(Duration::from_millis(100), woke_rx.recv()).await;
            }
            assert!(
                connected_full,
                "initial SSE connect must signal full direct invalidation"
            );
            assert!(
                watch.take_telegram_status_updated(),
                "initial SSE connect must signal telegram refresh"
            );

            // 2. Emit targeted direct.thread.updated and telegram.statusUpdated events.
            let _ = send_events_tx.try_send(());
            let mut seen_threads = Vec::new();
            let mut seen_telegram = false;
            let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
            while tokio::time::Instant::now() < deadline
                && (seen_threads.len() < 2 || !seen_telegram)
            {
                let (full, threads) = watch.take_direct_updates();
                assert!(
                    !full,
                    "targeted direct.thread.updated must not set full invalidation"
                );
                for tid in threads {
                    if !seen_threads.contains(&tid) {
                        seen_threads.push(tid);
                    }
                }
                if watch.take_telegram_status_updated() {
                    seen_telegram = true;
                }
                if seen_threads.len() >= 2 && seen_telegram {
                    break;
                }
                let _ = tokio::time::timeout(Duration::from_millis(100), woke_rx.recv()).await;
            }
            assert_eq!(seen_threads, vec!["dth_b".to_string(), "dth_c".to_string()]);
            assert!(seen_telegram, "telegram.statusUpdated SSE event must mark watch dirty");

            let _ = release_tx.try_send(());
            let closed = watch.stop();
            let _ = tokio::time::timeout(Duration::from_secs(2), closed.recv()).await;
            runner.abort();
            server.abort();
        });
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn preferences_watch_overflows_direct_thread_batch_to_full_invalidation() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = format!("http://{}/", listener.local_addr().unwrap());
            let (send_burst_tx, send_burst_rx) = crate::bounded::<()>(1);
            let (release_tx, release_rx) = crate::bounded::<()>(1);
            let (woke_tx, woke_rx) = crate::bounded::<()>(256);

            let server = tokio::spawn(async move {
                if let Ok((mut sock, _)) = listener.accept().await {
                    let mut buf = [0u8; 4096];
                    let _ = sock.read(&mut buf).await;
                    let _ = sock
                        .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n")
                        .await;
                    let _ = sock.flush().await;
                    if send_burst_rx.recv().await.is_ok() {
                        let mut burst = String::new();
                        for i in 0..130 {
                            burst.push_str(&format!(
                                "data: {{\"type\":\"direct.threadUpdated\",\"threadId\":\"dth_{i}\"}}\n\n"
                            ));
                        }
                        let _ = sock.write_all(burst.as_bytes()).await;
                        let _ = sock.flush().await;
                    }
                    let _ = release_rx.recv().await;
                }
            });

            let backend = Backend::unauthenticated(&addr).unwrap();
            let wake_out = woke_tx.clone();
            let (watch, task) = PreferencesWatch::task(
                backend,
                None,
                Arc::new(move || {
                    let _ = wake_out.try_send(());
                }),
            );
            let runner = tokio::spawn(task);

            let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
            let mut connected_full = false;
            while tokio::time::Instant::now() < deadline && !connected_full {
                let (full, _) = watch.take_direct_updates();
                if full && watch.is_connected() {
                    connected_full = true;
                    break;
                }
                let _ = tokio::time::timeout(Duration::from_millis(100), woke_rx.recv()).await;
            }
            assert!(connected_full);

            while woke_rx.try_recv().is_ok() {}
            let _ = send_burst_tx.try_send(());
            // Wait deterministically for all 129 wake transitions (128 buffered IDs + 1 overflow)
            // before draining so the batch reliably crosses the cap without fixed sleeps.
            let mut wakes = 0usize;
            let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
            while wakes < 129 && tokio::time::Instant::now() < deadline {
                if tokio::time::timeout(Duration::from_millis(200), woke_rx.recv())
                    .await
                    .is_ok_and(|res| res.is_ok())
                {
                    wakes += 1;
                }
            }
            assert_eq!(
                wakes, 129,
                "expected 129 wakes (128 buffered thread IDs + 1 overflow escalation)"
            );
            let (full, threads) = watch.take_direct_updates();
            assert!(
                full,
                "exceeding 128 distinct direct thread updates must escalate to full invalidation"
            );
            assert!(
                threads.is_empty(),
                "full invalidation should drain thread list"
            );

            let _ = release_tx.try_send(());
            let closed = watch.stop();
            let _ = tokio::time::timeout(Duration::from_secs(2), closed.recv()).await;
            runner.abort();
            server.abort();
        });
}

#[cfg(test)]
#[test]
fn mission_activity_burst_collapses_without_signalling_reconnect() {
    use crate::transport::WorkspaceEvent::{MissionActivityChanged, MissionChanged};

    let mut batch = Vec::new();
    assert_eq!(
        push_mission_notice(
            &mut batch,
            MissionChanged {
                workspace_id: "ws_1".into(),
                mission_id: "m-2".into(),
                revision: 3,
            }
        ),
        (true, false)
    );
    assert_eq!(
        push_mission_notice(
            &mut batch,
            MissionChanged {
                workspace_id: "ws_1".into(),
                mission_id: "m-2".into(),
                revision: 5,
            }
        ),
        (true, false)
    );
    assert_eq!(
        push_mission_notice(
            &mut batch,
            MissionChanged {
                workspace_id: "ws_1".into(),
                mission_id: "m-2".into(),
                revision: 4,
            }
        ),
        (false, false)
    );
    assert_eq!(
        batch,
        vec![MissionChanged {
            workspace_id: "ws_1".into(),
            mission_id: "m-2".into(),
            revision: 5,
        }]
    );

    for i in 0..160 {
        let (_, overflow) = push_mission_notice(
            &mut batch,
            MissionActivityChanged {
                workspace_id: "ws_1".into(),
                session_id: Some(format!("ses_{i}")),
                settled_request: None,
            },
        );
        assert!(
            !overflow,
            "MissionActivityChanged burst must never escalate to reconnect (i={i})"
        );
    }
    assert_eq!(
        batch,
        vec![
            MissionChanged {
                workspace_id: "ws_1".into(),
                mission_id: "m-2".into(),
                revision: 5,
            },
            MissionActivityChanged {
                workspace_id: "ws_1".into(),
                session_id: None,
                settled_request: None,
            },
        ]
    );
    assert_eq!(
        push_mission_notice(
            &mut batch,
            MissionActivityChanged {
                workspace_id: "ws_1".into(),
                session_id: Some("ses_later".into()),
                settled_request: None,
            }
        ),
        (false, false)
    );
}

#[cfg(test)]
#[test]
fn mission_notice_batch_preserves_settled_requests_and_never_exceeds_cap() {
    use crate::missions::RequestIdentity;
    use crate::transport::WorkspaceEvent::{MissionActivityChanged, MissionChanged};

    let settled = |i: usize| MissionActivityChanged {
        workspace_id: "ws_1".into(),
        session_id: Some(format!("ses_w_{i}")),
        settled_request: Some(RequestIdentity {
            session_id: format!("ses_w_{i}"),
            id: format!("req_{i}"),
            form: true,
        }),
    };

    // 1. Mixed batch with unsettled activity + settled requests: collapsing keeps settled
    //    requests intact and never overflows while slots remain.
    let mut mixed = Vec::new();
    mixed.push(settled(0));
    for i in 0..(MAX_MISSION_NOTICES - 1) {
        assert_eq!(
            push_mission_notice(
                &mut mixed,
                MissionActivityChanged {
                    workspace_id: "ws_1".into(),
                    session_id: Some(format!("ses_u_{i}")),
                    settled_request: None,
                }
            ),
            (true, false)
        );
    }
    assert_eq!(mixed.len(), MAX_MISSION_NOTICES);
    assert_eq!(push_mission_notice(&mut mixed, settled(1)), (true, false));
    assert!(mixed.len() <= MAX_MISSION_NOTICES);
    assert!(mixed.contains(&settled(0)));
    assert!(mixed.contains(&settled(1)));
    assert!(mixed.contains(&MissionActivityChanged {
        workspace_id: "ws_1".into(),
        session_id: None,
        settled_request: None,
    }));

    // 2. Saturated with 128 distinct settled_requests: incoming activity or settled_request
    //    cannot silently drop settled_requests — it escalates to overflow and stays <= cap.
    let mut full_settled = Vec::new();
    for i in 0..MAX_MISSION_NOTICES {
        assert_eq!(
            push_mission_notice(&mut full_settled, settled(i)),
            (true, false)
        );
    }
    assert_eq!(full_settled.len(), MAX_MISSION_NOTICES);
    assert_eq!(
        push_mission_notice(&mut full_settled, settled(MAX_MISSION_NOTICES)),
        (true, true)
    );
    assert_eq!(full_settled, vec![settled(MAX_MISSION_NOTICES)]);

    // 3. Saturated with 128 distinct MissionChanged notices: incoming unsettled activity must
    //    not exceed MAX_MISSION_NOTICES; it escalates to overflow with the collapsed notice.
    let mut full_changes = Vec::new();
    for i in 0..MAX_MISSION_NOTICES {
        assert_eq!(
            push_mission_notice(
                &mut full_changes,
                MissionChanged {
                    workspace_id: "ws_1".into(),
                    mission_id: format!("m-{i}"),
                    revision: 1,
                }
            ),
            (true, false)
        );
    }
    assert_eq!(full_changes.len(), MAX_MISSION_NOTICES);
    assert_eq!(
        push_mission_notice(
            &mut full_changes,
            MissionActivityChanged {
                workspace_id: "ws_1".into(),
                session_id: Some("ses_extra".into()),
                settled_request: None,
            }
        ),
        (true, true)
    );
    assert!(full_changes.len() <= MAX_MISSION_NOTICES);
    assert_eq!(
        full_changes,
        vec![MissionActivityChanged {
            workspace_id: "ws_1".into(),
            session_id: None,
            settled_request: None,
        }]
    );
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn preferences_watch_mission_activity_burst_does_not_raise_reconnected() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = format!("http://{}/", listener.local_addr().unwrap());
            let (send_burst_tx, send_burst_rx) = crate::bounded::<()>(1);
            let (release_tx, release_rx) = crate::bounded::<()>(1);
            let (woke_tx, woke_rx) = crate::bounded::<()>(256);

            let server = tokio::spawn(async move {
                if let Ok((mut sock, _)) = listener.accept().await {
                    let mut buf = [0u8; 4096];
                    let _ = sock.read(&mut buf).await;
                    let _ = sock
                        .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n")
                        .await;
                    let _ = sock.flush().await;
                    if send_burst_rx.recv().await.is_ok() {
                        let mut burst = String::new();
                        for i in 0..140 {
                            burst.push_str(&format!(
                                "data: {{\"type\":\"instance.event\",\"instanceId\":\"ws_1\",\"event\":{{\"type\":\"session.execution.started\",\"data\":{{\"sessionID\":\"ses_{i}\"}}}}}}\n\n"
                            ));
                        }
                        let _ = sock.write_all(burst.as_bytes()).await;
                        let _ = sock.flush().await;
                    }
                    let _ = release_rx.recv().await;
                }
            });

            let backend = Backend::unauthenticated(&addr).unwrap();
            let wake_out = woke_tx.clone();
            let (watch, task) = PreferencesWatch::task(
                backend,
                Some("ws_1"),
                Arc::new(move || {
                    let _ = wake_out.try_send(());
                }),
            );
            let runner = tokio::spawn(task);

            let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
            while tokio::time::Instant::now() < deadline && !watch.is_connected() {
                let _ = tokio::time::timeout(Duration::from_millis(50), woke_rx.recv()).await;
            }
            assert!(watch.is_connected());
            let (initial_reconnect, _) = watch.take_missions();
            assert!(!initial_reconnect);

            while woke_rx.try_recv().is_ok() {}
            let _ = send_burst_tx.try_send(());
            let mut wakes = 0usize;
            let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
            while wakes < 129 && tokio::time::Instant::now() < deadline {
                if tokio::time::timeout(Duration::from_millis(200), woke_rx.recv())
                    .await
                    .is_ok_and(|res| res.is_ok())
                {
                    wakes += 1;
                }
            }
            assert_eq!(
                wakes, 129,
                "expected 129 wakes (128 distinct activity notices + 1 collapse)"
            );
            let (reconnected, events) = watch.take_missions();
            assert!(
                !reconnected,
                "MissionActivityChanged burst must not raise reconnected"
            );
            assert_eq!(
                events,
                vec![crate::transport::WorkspaceEvent::MissionActivityChanged {
                    workspace_id: "ws_1".into(),
                    session_id: None,
                    settled_request: None,
                }]
            );

            let _ = release_tx.try_send(());
            let closed = watch.stop();
            let _ = tokio::time::timeout(Duration::from_secs(2), closed.recv()).await;
            runner.abort();
            server.abort();
        });
}
