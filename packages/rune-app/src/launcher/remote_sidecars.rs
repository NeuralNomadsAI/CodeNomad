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

const REFRESH: Duration = Duration::from_secs(5);

#[derive(Default)]
pub(crate) struct RemoteSideCars {
    /// The connection generation the list belongs to.
    generation: Option<u64>,
    items: Vec<SideCar>,
    flight: Option<Receiver<Result<Vec<SideCar>>>>,
    next_read: Option<Instant>,
    trailing_refresh: bool,
}

impl RemoteSideCars {
    fn finish(&mut self, now: Instant) -> bool {
        let Some(flight) = &self.flight else {
            return false;
        };
        let result = flight.try_recv();
        if matches!(result, Err(TryRecvError::Empty)) {
            return false;
        }
        self.flight = None;
        self.next_read = if std::mem::take(&mut self.trailing_refresh) {
            None
        } else {
            Some(now + REFRESH)
        };
        if let Ok(Ok(items)) = result
            && self.items != items
        {
            self.items = items;
            return true;
        }
        false
    }

    fn due(&self, now: Instant) -> bool {
        self.flight.is_none() && self.next_read.is_none_or(|next| now >= next)
    }
}

/// Immediately schedules a fresh remote SideCars fetch (coalescing a trailing fetch if one is already in flight).
pub(crate) fn refresh_now(l: &mut Launcher) {
    if browsed_server(l).is_none() {
        return;
    }
    l.remote_sidecars.next_read = None;
    if l.remote_sidecars.flight.is_some() {
        l.remote_sidecars.trailing_refresh = true;
    }
}

pub(crate) fn apply_saved(l: &mut Launcher, generation: u64, sidecar: SideCar) {
    if browsed_server(l).is_none() || l.connection_generation != generation {
        return;
    }
    if l.remote_sidecars.generation != Some(generation) {
        l.remote_sidecars.generation = Some(generation);
        l.remote_sidecars.items.clear();
    }
    if let Some(slot) = l
        .remote_sidecars
        .items
        .iter_mut()
        .find(|item| item.id == sidecar.id)
    {
        *slot = sidecar;
    } else {
        l.remote_sidecars.items.push(sidecar);
    }
    l.remote_sidecars
        .items
        .sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    refresh_now(l);
}

pub(crate) fn apply_deleted(l: &mut Launcher, generation: u64, id: &str) {
    if browsed_server(l).is_none() || l.connection_generation != generation {
        return;
    }
    if l.remote_sidecars.generation == Some(generation) {
        l.remote_sidecars.items.retain(|item| item.id != id);
    }
    refresh_now(l);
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
    let now = Instant::now();
    changed |= list.finish(now);
    if list.due(now) {
        let (out, rx) = bounded(1);
        list.flight = Some(rx);
        let wake = wake.clone();
        crate::platform::spawn(async move {
            if let Some(result) =
                until_closed(&out, codenomad_client::sidecars::list(&backend)).await
            {
                let _ = out.send(result).await;
                wake();
            }
        });
    } else if list.flight.is_none()
        && let Some(next) = list.next_read
    {
        tx.wake_after(next.saturating_duration_since(now));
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
