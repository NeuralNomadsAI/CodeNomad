use std::sync::Arc;

use codenomad_client::panel_scripts::ViewportFramePayload;
use codenomad_panel_script::{Completer, Data, Panel, ViewportBuffer, ViewportSurface, data};

use super::super::viewport_stream;
use super::Lent;
use crate::{backend::Backend, platform};

pub(super) fn backend_is_local_loopback(backend: &Backend) -> bool {
    cfg!(not(target_arch = "wasm32"))
        && !backend.client.relayed()
        && !backend.client.is_paired_device()
        && url::Url::parse(&backend.base).ok().is_some_and(|u| {
            u.scheme() == "http"
                && match u.host() {
                    Some(url::Host::Domain(host)) => host.eq_ignore_ascii_case("localhost"),
                    Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
                    Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
                    None => false,
                }
        })
}

pub(super) fn strip_host_loopback_endpoints(value: &mut serde_json::Value) {
    if let Some(obj) = value.as_object_mut() {
        obj.remove("direct_stream");
        obj.remove("local_rgba");
    }
}

impl Lent {
    pub(super) fn try_direct_viewport_input(
        &self,
        input: &Data,
        session: Option<&str>,
    ) -> Option<Data> {
        let key = input
            .get("integration")
            .as_str()
            .unwrap_or("default")
            .to_owned();
        let payload = input.to_json();
        let outcome = self
            .shared
            .direct_streams
            .lock()
            .unwrap()
            .get(&key)
            .filter(|stream| stream.serves(session))
            .map_or(viewport_stream::SendInput::Fallback, |stream| {
                stream.send_input(&payload)
            });
        match outcome {
            viewport_stream::SendInput::Sent => {
                Some(data(&serde_json::json!({ "status": "ok", "direct": true })))
            }
            viewport_stream::SendInput::Full => {
                // Backpressure: drop excess input without falling through to an HTTP RPC storm.
                Some(data(
                    &serde_json::json!({ "status": "dropped", "direct": true }),
                ))
            }
            viewport_stream::SendInput::Fallback => None,
        }
    }

    pub(super) fn call_viewport_frame(
        &self,
        input: Data,
        session: Option<String>,
        done: Completer,
    ) {
        let (backend, id, digest, shared, wake) = (
            self.backend.clone(),
            self.id.clone(),
            self.digest.clone(),
            self.shared.clone(),
            self.wake.clone(),
        );
        let key = input
            .get("integration")
            .as_str()
            .unwrap_or("default")
            .to_owned();
        // One look under the epoch lock (which a state answer holds while it opens a stream): an RPC fallback
        // keeps the epoch of the moment it found no stream.
        let mut epochs = shared.viewport_epochs.lock().unwrap();
        let has_direct = shared
            .direct_streams
            .lock()
            .unwrap()
            .get(&key)
            .is_some_and(|stream| stream.serves(session.as_deref()));
        if has_direct {
            drop(epochs);
            let (width, height, seq) = shared
                .viewport_rgba
                .lock()
                .unwrap()
                .get(&key)
                .map(|(_, dims, seq)| (dims[0], dims[1], *seq))
                .unwrap_or((0, 0, 0));
            done.complete(data(&serde_json::json!({
                "status": "ok",
                "format": "rgba8",
                "direct": true,
                "width": width,
                "height": height,
                "frame_seq": seq,
            })));
            return;
        }
        let current = epochs.entry(key.clone()).or_default();
        current.requested_frame += 1;
        let (epoch, request) = (current.state, current.requested_frame);
        drop(epochs);
        let prefer_rgba = backend_is_local_loopback(&backend);
        platform::spawn(async move {
            let fetched = backend
                .fetch_panel_viewport_frame(
                    &id,
                    &digest,
                    session.as_deref(),
                    input.to_json(),
                    prefer_rgba,
                )
                .await
                .ok()
                .filter(|frame| !matches!(frame, ViewportFramePayload::Unavailable));
            // Fence both formats by publication, not dispatch: polling can outpace HTTP
            // and the host's frame_seq may be absent or restart.
            let mut epochs = shared.viewport_epochs.lock().unwrap();
            let current = epochs
                .get_mut(&key)
                .filter(|e| e.state == epoch && request > e.published_frame);
            let fetched = fetched.zip(current).map(|(frame, e)| {
                e.published_frame = request;
                frame
            });
            let summary = match fetched {
                Some(ViewportFramePayload::Rgba {
                    width,
                    height,
                    seq,
                    bytes,
                }) => {
                    let mut map = shared.viewport_rgba.lock().unwrap();
                    let entry = map
                        .entry(key)
                        .or_insert_with(|| (ViewportBuffer::new(), [width, height], 0));
                    entry.0.set_rgba(width, height, bytes);
                    entry.1 = [width, height];
                    entry.2 = seq;
                    *shared.arrived.lock().unwrap() = true;
                    serde_json::json!({
                        "status": "ok",
                        "format": "rgba8",
                        "width": width,
                        "height": height,
                        "frame_seq": seq,
                    })
                }
                Some(ViewportFramePayload::Encoded {
                    width,
                    height,
                    seq,
                    bytes,
                }) => {
                    // The raw surface is drawn first: drop any left by a previous host.
                    shared.viewport_rgba.lock().unwrap().remove(&key);
                    shared
                        .viewport_frames
                        .lock()
                        .unwrap()
                        .insert(key, (seq, Arc::from(bytes)));
                    *shared.arrived.lock().unwrap() = true;
                    serde_json::json!({
                        "status": "ok",
                        "format": "encoded",
                        "width": width,
                        "height": height,
                        "frame_seq": seq,
                    })
                }
                _ => serde_json::json!({ "status": "unavailable" }),
            };
            drop(epochs);
            done.complete(data(&summary));
            wake();
        });
    }

    pub(super) fn read_viewport_frame(&self, integration: &str) -> Option<ViewportSurface> {
        self.follow_session();
        if let Some((buffer, dims, _)) = self.shared.viewport_rgba.lock().unwrap().get(integration)
        {
            return Some(ViewportSurface::Live(buffer.clone(), *dims));
        }
        let latest = self
            .shared
            .viewport_frames
            .lock()
            .unwrap()
            .get(integration)
            .cloned();
        let (_, bytes) = latest?;
        let mut cache = self.viewport_images.borrow_mut();
        // Keyed by the stored bytes themselves: two hosts can number their frames alike.
        if let Some((cached, image)) = cache.get(integration)
            && Arc::ptr_eq(cached, &bytes)
        {
            return Some(ViewportSurface::Encoded(image.clone()));
        }
        let image = self.cache.load(bytes.clone());
        cache.insert(integration.to_owned(), (bytes, image.clone()));
        Some(ViewportSurface::Encoded(image))
    }

    pub(in crate::panel_scripts) fn deliver_viewports(&self, panel: &Panel) -> bool {
        self.follow_session();
        let updates = std::mem::take(&mut *self.shared.pushed_states.lock().unwrap());
        for (integration, state) in &updates {
            match state {
                Some(value) => panel.viewport_state_pushed(integration, data(value)),
                None => panel.viewport_disconnected(integration),
            }
        }
        !updates.is_empty()
    }

    /// Re-fetches `viewport.state` for `integration` so a docked copy returning from detach
    /// reconnects its direct stream and refreshes its viewport state even when the script only
    /// queries state on startup or context changes.
    pub(super) fn refresh_viewport(&self, integration: &str) {
        self.follow_session();
        let Some(session) = self.session.borrow().clone() else {
            return;
        };
        let key = integration.to_owned();
        let epoch = {
            let mut epochs = self.shared.viewport_epochs.lock().unwrap();
            let entry = &mut epochs.entry(key.clone()).or_default().state;
            *entry += 1;
            *entry
        };
        let (backend, id, digest, shared, wake) = (
            self.backend.clone(),
            self.id.clone(),
            self.digest.clone(),
            self.shared.clone(),
            self.wake.clone(),
        );
        let allow_direct = backend_is_local_loopback(&backend);
        platform::spawn(async move {
            let mut answer = backend
                .call_panel_script(
                    &id,
                    &digest,
                    "viewport.state",
                    Some(session.as_str()),
                    serde_json::json!({ "integration": key }),
                )
                .await
                .ok();
            if !allow_direct && let Some(ref mut value) = answer {
                strip_host_loopback_endpoints(value);
            }
            let mut epochs = shared.viewport_epochs.lock().unwrap();
            if let Some(current) = epochs.get_mut(&key)
                && current.state == epoch
                && !shared.closed.load(std::sync::atomic::Ordering::SeqCst)
            {
                current.state += 1;
                match allow_direct
                    .then_some(())
                    .and_then(|()| answer.as_ref())
                    .and_then(viewport_stream::DirectEndpoint::from_state)
                {
                    Some(endpoint) => viewport_stream::ensure_connected(
                        &shared,
                        &key,
                        endpoint,
                        Some(session),
                        wake.clone(),
                    ),
                    None => viewport_stream::close(
                        &shared,
                        &key,
                        answer
                            .as_ref()
                            .is_some_and(|answer| answer["status"] == "unavailable"),
                    ),
                }
                if let Some(state) = answer.filter(|state| state["status"] != "unavailable") {
                    let mut pushed = shared.pushed_states.lock().unwrap();
                    shared
                        .viewport_states
                        .lock()
                        .unwrap()
                        .insert(key.clone(), state.clone());
                    if let Some(existing) = pushed.iter_mut().find(|(k, _)| k == &key) {
                        existing.1 = Some(state);
                    } else {
                        pushed.push((key, Some(state)));
                    }
                    drop(pushed);
                    *shared.arrived.lock().unwrap() = true;
                }
                wake();
            }
        });
    }
}
