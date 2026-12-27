//! The desktop windows attached to this server: its own PC's and those of connected computers.
use std::{
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use futures_util::future::join_all;
use serde_json::Value;
use uuid::Uuid;

use super::channel::{Channel, Reply};
use crate::host::native_parent;

#[derive(Default)]
pub(in crate::automation) struct Windows(Mutex<State>);

#[derive(Default)]
struct State {
    closed: bool,
    windows: Vec<Arc<Attachment>>,
}

pub(super) struct Attachment {
    /// The `runId` its commands carry; an older window names none.
    run: Option<String>,
    /// Its computer's name, for a window that is not on this PC.
    computer: Option<String>,
    pub(super) channel: Channel,
}

impl Attachment {
    /// A remote window's answer also names its `computer`.
    async fn request(&self, method: &str, params: Value, timeout: Duration) -> Result<Value, String> {
        let mut answer = self.channel.request(method, params, timeout).await?;
        if let (Some(answer), Some(computer)) = (answer.as_object_mut(), &self.computer) {
            answer.insert("computer".into(), computer.as_str().into());
        }
        Ok(answer)
    }
}

impl super::Pins {
    // A connected tablet can request an update, but only the installation on this
    // computer can perform it. The usual window fallback would update the tablet.
    fn updater(&self) -> Option<Arc<Attachment>> {
        self.windows.lock().windows.iter().find(|w| w.channel.updates_desktop()).cloned()
    }

    /// Every attached window's answer, this PC's own first; a window that cannot answer is left out.
    pub(crate) async fn ask_windows(&self, method: &str, params: Value, timeout: Duration) -> Vec<Value> {
        self.windows.request_all(method, &params, timeout).await.into_iter().filter_map(Result::ok).collect()
    }

    /// The answer of the window named by `params.runId`, never of one that names none.
    pub(crate) async fn ask_window(&self, method: &str, params: Value, timeout: Duration) -> Result<Value, String> {
        let run = params["runId"].as_str();
        let window = self.windows.attached().into_iter().find(|window| window.run.as_deref() == run);
        match window {
            Some(window) => window.request(method, params, timeout).await,
            None => native_parent::request(method, params, timeout).await,
        }
    }

    pub(crate) fn desktop_update_available(&self) -> bool {
        self.updater().is_some()
    }

    pub(crate) async fn desktop_update(&self, params: Value, timeout: Duration) -> Result<Value, String> {
        let window = self.updater().ok_or(super::channel::DETACHED_ERROR)?;
        window.channel.request("desktop.update", params, timeout).await
    }
}

impl Windows {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The polling window's channel; `None` once the server is stopping.
    pub(super) fn join(&self, run: Option<String>, computer: Option<String>) -> Option<Arc<Attachment>> {
        let mut state = self.lock();
        if state.closed {
            return None;
        }
        if let Some(window) = state.windows.iter().find(|window| window.run == run) {
            return Some(window.clone());
        }
        // A poll or a pending command holds its own reference.
        state.windows.retain(|window| Arc::strong_count(window) > 1 || window.channel.attached());
        let window = Arc::new(Attachment { run, computer, channel: Channel::default() });
        state.windows.push(window.clone());
        // A server without its own window offers the desktop tools from its first attached one.
        Some(window)
    }

    pub(super) fn detach(&self, run: Option<&str>) {
        if let Some(window) = self.lock().windows.iter().find(|window| window.run.as_deref() == run) {
            window.channel.detach();
        }
    }

    pub(in crate::automation) fn close(&self) {
        let mut state = self.lock();
        state.closed = true;
        for window in state.windows.drain(..) {
            window.channel.close();
        }
    }

    pub(super) fn deliver(&self, id: Uuid, reply: Reply) -> bool {
        let window = self.lock().windows.iter().find(|window| window.channel.awaits(id)).cloned();
        window.is_some_and(|window| window.channel.deliver(id, reply))
    }

    /// Whether a window has attached since the server started.
    pub(super) fn seen(&self) -> bool {
        !self.lock().windows.is_empty()
    }

    /// Attached windows, this PC's own first.
    fn attached(&self) -> Vec<Arc<Attachment>> {
        let mut windows: Vec<_> =
            self.lock().windows.iter().filter(|window| window.channel.attached()).cloned().collect();
        windows.sort_by_key(|window| window.computer.is_some());
        windows
    }

    /// Asks the window named by `params.runId`. Without one, this PC's window wins over a remote one.
    pub(super) async fn request(&self, method: &str, params: Value, timeout: Duration) -> Result<Value, String> {
        let windows = self.attached();
        let window = match params["runId"].as_str() {
            Some(run) => windows
                .iter()
                .find(|window| window.run.as_deref() == Some(run))
                .or_else(|| windows.iter().find(|window| window.run.is_none())),
            None => windows.first().filter(|window| window.computer.is_none() || !native_parent::available()),
        };
        match window {
            Some(window) => window.request(method, params, timeout).await,
            None => native_parent::request(method, params, timeout).await,
        }
    }

    /// Asks every window, this PC's own first.
    pub(super) async fn request_all(
        &self,
        method: &str,
        params: &Value,
        timeout: Duration,
    ) -> Vec<Result<Value, String>> {
        let mut windows: Vec<_> = self.attached().into_iter().map(Some).collect();
        if !matches!(windows.first(), Some(Some(window)) if window.computer.is_none()) {
            windows.insert(0, None);
        }
        join_all(windows.into_iter().map(|window| async move {
            let params = params.clone();
            match window {
                Some(window) => window.request(method, params, timeout).await,
                None => native_parent::request(method, params, timeout).await,
            }
        }))
        .await
    }

    #[cfg(test)]
    pub(super) fn count(&self) -> usize {
        self.attached().len()
    }

    #[cfg(test)]
    pub(super) fn is_attached(&self) -> bool {
        self.count() > 0
    }
}
