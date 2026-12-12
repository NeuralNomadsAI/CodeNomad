//! The SideCars a browsed saved server registered, listed through the local host's relay and
//! shown as that server's preview content.
use super::Launcher;
use crate::{backend::Backend, history::Result};
use codenomad_client::{
    Receiver, TryRecvError, bounded,
    runtime::{Instant, until_closed},
    sidecars::SideCar,
};
use std::time::Duration;

pub(crate) fn open_recent_sidecar(s: &mut crate::State, sidecar: SideCar, tx: &mut rune::Tx) {
    if !sidecar.status.is_running() {
        return;
    }
    let Some(l) = s.screen.launcher() else { return };
    if l.saved_server.is_some() {
        if let Some(backend) = browsed_server(l).cloned() {
            open_remote_sidecar(s, sidecar, backend, tx);
        }
    } else {
        crate::workspace::open_sidecar_in_tab(s, sidecar, None, tx);
    }
}

pub(crate) fn open_remote_sidecar(
    s: &mut crate::State,
    sidecar: SideCar,
    backend: Backend,
    tx: &mut rune::Tx,
) -> bool {
    if let Some(key) = crate::workspace::open_tab_for_remote_sidecar(s, &backend, &sidecar.id) {
        let already_active = crate::workspace::active_sidecar_tab_key(s).as_ref() == Some(&key);
        crate::workspace::select(s, &key, tx);
        if crate::workspace::active_sidecar_tab_key(s).as_ref() != Some(&key) {
            return false;
        }
        if already_active {
            crate::preview::refresh_remote_sidecar(s, tx);
        }
        remember(s, backend, &sidecar.id);
        return true;
    }
    crate::workspace::open_remote_sidecar_in_tab(s, sidecar, backend, tx)
}

pub(crate) fn remember(s: &mut crate::State, backend: Backend, id: &str) {
    if backend.client.relayed()
        && let Some(l) = s.screen.launcher_mut()
    {
        super::remote_recents::record(l, backend, id, Some(super::recent::now_epoch_ms()));
    }
}

const REFRESH: Duration = Duration::from_secs(5);

#[derive(Default)]
pub(crate) struct RemoteSideCars {
    /// The connection generation the list belongs to.
    generation: Option<u64>,
    items: Vec<SideCar>,
    refresh: ListRefresh,
}

/// One reader per visible surface. Dropping it cancels the previous selection's read.
#[derive(Clone, Default)]
pub(crate) struct ListRefresh {
    flight: Option<Receiver<Result<Vec<SideCar>>>>,
    next_read: Option<Instant>,
}

impl ListRefresh {
    pub(crate) fn poll(
        &mut self,
        backend: &Backend,
        wake: &codenomad_client::Wake,
        tx: &mut rune::Tx,
    ) -> Option<Result<Vec<SideCar>>> {
        let now = Instant::now();
        if let Some(flight) = &self.flight {
            let result = match flight.try_recv() {
                Err(TryRecvError::Empty) => return None,
                result => result.ok(),
            };
            self.flight = None;
            self.next_read = Some(now + REFRESH);
            tx.wake_after(REFRESH);
            return result;
        }
        if let Some(next) = self.next_read
            && now < next
        {
            tx.wake_after(next.saturating_duration_since(now));
            return None;
        }
        let (out, rx) = bounded(1);
        self.flight = Some(rx);
        let wake = wake.clone();
        let backend = backend.clone();
        crate::platform::spawn(async move {
            let read = async {
                if backend.client.needs_capability_recheck()
                    || backend.client.has_unattested_stream_drop()
                {
                    backend.attest_server().await?;
                }
                codenomad_client::sidecars::list(&backend).await
            };
            if let Some(result) = until_closed(&out, read).await {
                let _ = out.send(result).await;
                wake();
            }
        });
        None
    }
}

/// The browsed saved server's connection, when its SideCars can be listed.
pub(crate) fn browsed_server(l: &Launcher) -> Option<&Backend> {
    l.saved_server.as_ref()?;
    l.connection.as_ref().filter(|backend| {
        !l.authentication_required
            && backend.client.relayed()
            && backend.client.supports("sidecars")
    })
}

/// The browsed saved server's last complete SideCar list.
pub(crate) fn items(l: &Launcher) -> &[SideCar] {
    if browsed_server(l).is_some() && l.remote_sidecars.generation == Some(l.connection_generation)
    {
        &l.remote_sidecars.items
    } else {
        &[]
    }
}

pub(super) fn poll(
    l: &mut Launcher,
    visible: bool,
    wake: &codenomad_client::Wake,
    tx: &mut rune::Tx,
) -> bool {
    let generation = l.connection_generation;
    let backend = browsed_server(l).filter(|_| visible).cloned();
    let list = &mut l.remote_sidecars;
    let scope = backend.as_ref().map(|_| generation);
    let mut changed = false;
    if list.generation != scope {
        changed = !list.items.is_empty();
        *list = RemoteSideCars {
            generation: scope,
            ..Default::default()
        };
    }
    let Some(backend) = backend else {
        return changed;
    };
    if let Some(Ok(items)) = list.refresh.poll(&backend, wake, tx)
        && list.items != items
    {
        list.items = items;
        changed = true;
    }
    changed
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::{
        files::test_http::{Http, wait},
        launcher::saved_server::Selection,
    };
    use codenomad_client::settings::servers::{RemoteServerProfile, admit_profile};
    use serde_json::json;
    use std::sync::Arc;

    #[test]
    fn browse_wakes_to_refresh_sidecars_without_reselecting_the_server() {
        crate::platform::block_on(async {
            let http = Http::new().await;
            let profile = RemoteServerProfile {
                id: "saved-docs".into(),
                name: "Docs server".into(),
                base_url: "http://127.0.0.1:8000".into(),
                skip_tls_verify: false,
                tls_pin: None,
                ssh: None,
                extra: Default::default(),
            };
            let host = http.backend.clone();
            let admission = tokio::spawn(async move {
                let request = http.accept().await;
                let body =
                    br#"{"apiContract":1,"serverId":"remote-docs","capabilities":["sidecars"]}"#;
                let headers = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nX-CodeNomad-Backend-Authority: {}\r\nConnection: close\r\n\r\n",
                    body.len(),
                    "a".repeat(43)
                );
                request.send(&headers, body).await;
                http
            });
            let backend = admit_profile(&host, &profile).await.unwrap();
            let http = admission.await.unwrap();
            let client_id = backend.client_id.clone();
            let (wake_out, woke) = bounded(1);
            let mut launcher = Launcher::fixture();
            launcher.wake = Arc::new(move || {
                let _ = wake_out.try_send(());
            });
            launcher.saved_server = Some(Selection::fixture_connected(
                profile,
                backend.clone(),
                "remote-docs".into(),
            ));
            launcher.connection = Some(backend);
            let generation = launcher.connection_generation;
            let mut rt = rune::Runtime::new(
                launcher,
                |_, _| rune::col(),
                (100.0, 100.0),
                rune::Env::default(),
            );
            rt.poll = Some(|l, _, tx| {
                let wake = l.wake.clone();
                poll(l, true, &wake, tx)
            });

            rt.frame(0.0);
            for (code, status) in [(200, "stopped"), (503, "stopped"), (200, "running")] {
                let request = http.accept().await;
                assert!(
                    request
                        .header
                        .starts_with("GET /api/backends/saved-docs/api/sidecars ")
                );
                let body = if code == 200 {
                    json!({"sidecars": [{
                        "id":"docs", "kind":"port", "name":"Docs", "port":8765, "insecure":true, "prefixMode":"strip", "status":status
                    }]})
                } else {
                    json!({"error":"temporarily unavailable"})
                };
                request.reply(code, body).await;
                wait(woke.recv()).await.unwrap();
                rt.frame(0.02);
                let sidecars = items(&rt.state);
                assert_eq!(sidecars.len(), 1);
                assert_eq!(sidecars[0].id, "docs");
                assert_eq!(sidecars[0].status.as_str(), status);
                assert_eq!(rt.state.connection_generation, generation);
                assert_eq!(rt.state.connection.as_ref().unwrap().client_id, client_id);
                if status == "stopped" {
                    let due = rt
                        .wake_deadline()
                        .expect("Browse must schedule its next SideCar refresh");
                    let delay = due - rt.clock;
                    assert!((4.9..5.2).contains(&delay), "wake delay {delay}");
                    tokio::time::sleep(REFRESH).await;
                    rt.frame(delay + 0.01);
                }
            }
        });
    }
}
