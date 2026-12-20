mod actions;
mod cache;
mod lifecycle;
mod services;
#[cfg(test)]
mod tests;
mod viewport;

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
    sync::{Arc, Mutex},
};

use codenomad_panel_script::ViewportBuffer;
use rune::ImageCache;

use self::cache::{DecodedImageCache, ImageBytesCache};
use crate::backend::Backend;

pub(super) type Modules = std::result::Result<Vec<(String, String)>, ()>;

pub(super) use actions::{LinkTarget, Request, copy_text, open_panel_link, open_work_item};
#[cfg(any(test, not(target_arch = "wasm32")))]
pub(super) use lifecycle::build_panel;
pub(crate) use lifecycle::view;
pub(super) use lifecycle::{Running, pause_panels, poll_panels};

pub(super) struct Lent {
    backend: Backend,
    id: String,
    digest: String,
    pub(super) shared: Arc<Shared>,
    session: Rc<RefCell<Option<String>>>,
    cache: ImageCache,
    images: RefCell<DecodedImageCache>,
    viewport_images: RefCell<HashMap<String, (Arc<[u8]>, rune::Image)>>,
    ready: Cell<usize>,
    wake: codenomad_client::Wake,
}

#[derive(Default)]
pub(super) struct ViewportEpoch {
    state: u64,
    requested_frame: u64,
    published_frame: u64,
}

/// What one panel shares with the futures that answer it.
#[derive(Default)]
pub(super) struct Shared {
    /// An image's bytes by target digest; `None` while they are read or when they cannot be.
    bytes: Mutex<ImageBytesCache>,
    /// Persistent streaming RGBA surfaces for integration viewports (zero decode, atlas reuse).
    pub(super) viewport_rgba: Mutex<HashMap<String, (ViewportBuffer, [u32; 2], u64)>>,
    /// Fallback encoded frame bytes for integration viewports when raw RGBA is unavailable.
    pub(super) viewport_frames: Mutex<HashMap<String, (u64, Arc<[u8]>)>>,
    /// Active direct local binary loopback TCP streams keyed by integration name (zero HTTP on desktop).
    pub(super) direct_streams: Mutex<HashMap<String, super::viewport_stream::DirectStream>>,
    /// Latest state snapshots pushed directly by local streams.
    pub(super) viewport_states: Mutex<HashMap<String, serde_json::Value>>,
    pub(super) viewport_epochs: Mutex<HashMap<String, ViewportEpoch>>,
    /// Conversation the viewport streams, pictures and states above belong to.
    viewport_session: Mutex<Option<String>>,
    /// Set when the panel goes away: no late answer may open a stream any more.
    pub(super) closed: std::sync::atomic::AtomicBool,
    /// State updates waiting to be delivered to the panel script via `viewport.changed`.
    pub(super) pushed_states: Mutex<Vec<(String, Option<serde_json::Value>)>>,
    /// Timestamp (ms since epoch) of the most recent `links.open({ url })` call for rate limiting.
    last_external_link_ms: Mutex<Option<u64>>,
    requests: Mutex<Vec<Request>>,
    pub(super) arrived: Mutex<bool>,
}

impl Shared {
    /// Stores and queues a viewport state snapshot for delivery to the panel script,
    /// coalescing unpolled updates per integration in the shared lock order
    /// (`pushed_states` -> `viewport_states` -> `arrived`).
    pub(in crate::panel_scripts) fn publish_viewport_state(
        &self,
        integration: &str,
        state: serde_json::Value,
    ) {
        let mut pushed = self.pushed_states.lock().unwrap();
        self.viewport_states
            .lock()
            .unwrap()
            .insert(integration.to_owned(), state.clone());
        if let Some(existing) = pushed.iter_mut().find(|(k, _)| k == integration) {
            existing.1 = Some(state);
        } else {
            pushed.push((integration.to_owned(), Some(state)));
        }
        drop(pushed);
        *self.arrived.lock().unwrap() = true;
    }

    /// Seeds a viewport state snapshot only when no live state is cached yet for `integration`,
    /// so a redundant HTTP snapshot never overwrites a fresher state already pushed by a live
    /// direct stream.
    #[cfg(not(target_arch = "wasm32"))]
    pub(in crate::panel_scripts) fn publish_viewport_state_if_absent(
        &self,
        integration: &str,
        state: serde_json::Value,
    ) {
        let mut pushed = self.pushed_states.lock().unwrap();
        let mut states = self.viewport_states.lock().unwrap();
        if states.contains_key(integration) {
            return;
        }
        states.insert(integration.to_owned(), state.clone());
        if let Some(existing) = pushed.iter_mut().find(|(k, _)| k == integration) {
            existing.1 = Some(state);
        } else {
            pushed.push((integration.to_owned(), Some(state)));
        }
        drop(states);
        drop(pushed);
        *self.arrived.lock().unwrap() = true;
    }
}

impl Lent {
    /// Whether a picture arrived or finished decoding since the last look.
    pub(super) fn changed(&self) -> bool {
        let arrived = std::mem::take(&mut *self.shared.arrived.lock().unwrap());
        let ready = self.images.borrow().ready_count()
            + self
                .viewport_images
                .borrow()
                .values()
                .filter(|(_, image)| image.is_ready())
                .count();
        arrived || self.ready.replace(ready) != ready
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn drain_requests(&self) -> Vec<Request> {
        std::mem::take(&mut *self.shared.requests.lock().unwrap())
    }

    /// On a conversation switch, drops the previous conversation's viewport streams, pictures and states and
    /// supersedes its in-flight state requests, so nothing of its host shows or acts in the new one.
    fn follow_session(&self) {
        let session = self.session.borrow().clone();
        let mut current = self.shared.viewport_session.lock().unwrap();
        if *current == session {
            return;
        }
        *current = session;
        drop(current);
        // Held across the reset: an answer from the previous conversation either finished opening its stream
        // before (and is dropped here) or sees its request superseded.
        let mut epochs = self.shared.viewport_epochs.lock().unwrap();
        for epoch in epochs.values_mut() {
            epoch.state += 1;
        }
        super::viewport_stream::reset(&self.shared);
        drop(epochs);
        self.shared.bytes.lock().unwrap().clear();
        self.images.borrow_mut().clear();
        self.viewport_images.borrow_mut().clear();
    }
}

impl Drop for Lent {
    /// Stream tasks hold `Shared`, which holds the streams and cached image bytes: release them
    /// when the panel goes away.
    fn drop(&mut self) {
        self.shared
            .closed
            .store(true, std::sync::atomic::Ordering::SeqCst);
        super::viewport_stream::reset(&self.shared);
        let _session = self.shared.viewport_session.lock().unwrap();
        self.shared.bytes.lock().unwrap().clear();
    }
}
