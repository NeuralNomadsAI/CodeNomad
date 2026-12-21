use super::Owner;
use crate::{Wake, backend::Backend, recovery::Input, runtime, stream};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicU16, Ordering::SeqCst},
    },
    time::Duration,
};

fn preferences_watch_backoff(consecutive_failures: u32) -> Duration {
    Duration::from_millis(250 * (1u64 << consecutive_failures.min(5)))
}

/// Host preferences subscription with an optional workspace filter for Mission events.
pub struct PreferencesWatch {
    _cancel: crate::Sender<()>,
    closed: crate::Receiver<()>,
    dirty: Arc<AtomicU16>,
    connected: Arc<std::sync::atomic::AtomicBool>,
    missions: Arc<Mutex<Vec<crate::transport::WorkspaceEvent>>>,
    sidecars: Arc<Mutex<Vec<crate::transport::WorkspaceEvent>>>,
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
                                            11 | 16 | 32 | 128 | 256 | 512
                                        } else {
                                            11 | 32 | 256 | 512
                                        }
                                    }
                                    Input::Hint(_, _, _) => 11 | 16 | 32 | 128 | 256 | 512,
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
                                            ..
                                        },
                                    ) => 512,
                                    Input::Workspace(
                                        _,
                                        crate::transport::WorkspaceEvent::DeviceRequestsChanged,
                                    ) => 256,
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
                                        let overflow = if batch.len() == 128 {
                                            batch.clear();
                                            true
                                        } else {
                                            false
                                        };
                                        batch.push(event);
                                        drop(batch);
                                        wake();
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

    pub fn take_direct_changed(&self) -> bool {
        self.dirty.fetch_and(!512, SeqCst) & 512 != 0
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
