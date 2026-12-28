//! SSE connection and observer lifetime.
use crate::transport::WorkspaceEvent;
use crate::{Sender, backend::Backend, history::Result, recovery::Input, runtime};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering::SeqCst},
    },
    time::Duration,
};
mod catalogue;
mod children;
#[cfg(any(not(target_arch = "wasm32"), test))]
mod frames;
pub(crate) mod hub;
mod limits;
mod mission_events;
#[cfg(not(target_arch = "wasm32"))]
mod native;
mod notifications;
mod routing;
mod sessions;
mod staleness;
pub use catalogue::{
    AttentionHint, CatalogueChanges, CatalogueWatch, ProviderMoves, QuotaWait, RetryDetails,
    SessionActivityHint, SessionActivityKind, SessionCatalogueChanges, pending_observation,
};
pub use children::ChildSettlement;
pub(crate) use children::Children;
pub(crate) use hub::Hub;
pub(crate) use notifications::session_attention;
#[cfg(test)]
use routing::dispatch;
pub(crate) use sessions::session_moved_away;
pub use staleness::probe_stale;
#[cfg(target_arch = "wasm32")]
#[path = "stream_browser.rs"]
mod browser;

/// How long a read waits for the hello which follows a reconnection's `connected`.
const HELLO_WAIT: Duration = Duration::from_millis(250);

pub(super) type SessionDeletedHook = Arc<(Arc<dyn Fn() + Send + Sync>, AtomicBool)>;

struct PlacementSignal {
    cancel: Sender<()>,
    workspace_stopped: AtomicBool,
}

#[derive(Default)]
pub(crate) struct FenceWatch(std::sync::Mutex<Vec<Sender<()>>>);

impl FenceWatch {
    /// Register a one-shot wakeup receiver before checking fence predicates so concurrent
    /// invalidations cannot be missed.
    pub(crate) fn subscribe(&self) -> crate::Receiver<()> {
        let (tx, rx) = crate::bounded(1);
        let mut waiters = self.0.lock().unwrap_or_else(|e| e.into_inner());
        waiters.retain(|waiter| !waiter.is_closed());
        waiters.push(tx);
        rx
    }

    pub(crate) fn notify(&self) {
        let waiters = {
            let mut guard = self.0.lock().unwrap_or_else(|e| e.into_inner());
            if guard.is_empty() {
                return;
            }
            std::mem::take(&mut *guard)
        };
        drop(waiters);
    }
}

pub struct State {
    cancelled: AtomicBool,
    pub version: AtomicU64,
    pub alive: AtomicBool,
    pub running: AtomicBool,
    pub upstream: Arc<AtomicBool>,
    pub(crate) disconnect_mark: Arc<AtomicU64>,
    /// OpenCode was lost, and no `connected` status said since that it is back.
    lost: AtomicBool,
    hello_by: std::sync::Mutex<Option<runtime::Instant>>,
    pub(crate) auth_expired: Arc<AtomicBool>,
    pub(crate) history_revision: Arc<AtomicU64>,
    pub(crate) interruption_revision: AtomicU64,
    pub(crate) execution_revision: AtomicU64,
    pub(crate) fence_watch: Arc<FenceWatch>,
    pub(crate) inbox: crate::inbox::InboxWire,
    preferences: Option<(Sender<crate::transport::Event>, crate::Wake)>,
    preferences_notices: std::sync::OnceLock<Arc<[AtomicU64; 3]>>,
    catalogue: Option<Arc<catalogue::Signals>>,
    placement: Option<(Arc<PlacementSignal>, crate::Receiver<()>)>,
    closed: (Sender<()>, crate::Receiver<()>),
    cancel_signal: (Sender<()>, crate::Receiver<()>),
    stopped: (Sender<()>, crate::Receiver<()>),
    provider_usage: Option<crate::provider_usage::Watch>,
    on_session_deleted: Option<SessionDeletedHook>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            cancelled: AtomicBool::new(false),
            version: AtomicU64::new(0),
            alive: AtomicBool::new(false),
            running: AtomicBool::new(false),
            upstream: Arc::new(AtomicBool::new(false)),
            disconnect_mark: Arc::new(AtomicU64::new(0)),
            lost: AtomicBool::new(false),
            hello_by: Default::default(),
            auth_expired: Arc::new(AtomicBool::new(false)),
            history_revision: Arc::new(AtomicU64::new(0)),
            interruption_revision: AtomicU64::new(0),
            execution_revision: AtomicU64::new(0),
            fence_watch: Arc::new(FenceWatch::default()),
            inbox: crate::inbox::InboxWire::default(),
            preferences: None,
            preferences_notices: std::sync::OnceLock::new(),
            catalogue: None,
            placement: None,
            closed: crate::bounded(1),
            cancel_signal: crate::bounded(1),
            stopped: crate::bounded(1),
            provider_usage: None,
            on_session_deleted: None,
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
fn observe_session_deleted_frame(workspace: &str, session: &str, kind: &str, data: &str) -> bool {
    if (!kind.is_empty() && kind != "message") || !data.contains("\"session.deleted\"") {
        return false;
    }
    let Ok(value) = serde_json::from_str::<serde_json::Value>(data.trim()) else {
        return false;
    };
    value["type"] == "instance.event"
        && value["instanceId"] == workspace
        && value["event"]["type"] == "session.deleted"
        && value["event"]["data"]["sessionID"] == session
}

impl State {
    pub(crate) fn with_provider_usage(
        mut self,
        watch: Option<crate::provider_usage::Watch>,
    ) -> Self {
        self.provider_usage = watch;
        self
    }

    pub(crate) fn with_session_deleted(
        mut self,
        hook: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Self {
        self.on_session_deleted = hook.map(|f| Arc::new((f, AtomicBool::new(false))));
        self
    }

    pub(super) fn notify_session_deleted(&self) {
        if let Some(hook) = &self.on_session_deleted
            && !hook.1.swap(true, SeqCst)
        {
            (hook.0)();
        }
    }

    pub(super) fn session_deleted_hook(&self) -> Option<SessionDeletedHook> {
        self.on_session_deleted.clone()
    }

    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(super) fn observe_frame(&self, b: &Backend, kind: &str, data: &str) {
        if self.on_session_deleted.is_some()
            && observe_session_deleted_frame(&b.workspace, &b.session, kind, data)
        {
            self.notify_session_deleted();
        }
    }

    fn quota_ingress(&self, backend: &Backend) -> Option<crate::provider_usage::Ingress> {
        Some(crate::provider_usage::Ingress::new(
            self.provider_usage.clone()?,
            self.preferences.as_ref()?.1.clone(),
            backend.workspace.clone(),
            backend.session.clone(),
        ))
    }

    pub(crate) fn observing_preferences(
        out: Sender<crate::transport::Event>,
        wake: crate::Wake,
    ) -> Self {
        let (cancel, changed) = crate::bounded(1);
        let placement = Arc::new(PlacementSignal {
            cancel,
            workspace_stopped: AtomicBool::new(false),
        });
        Self {
            inbox: crate::inbox::InboxWire::with_wake(wake.clone()),
            preferences: Some((out, wake)),
            placement: Some((placement, changed)),
            ..Self::default()
        }
    }

    // A detached send can outlive its SSE connection. All epochs of this
    // conversation share terminal revocations, but each has its own read fences.
    pub(crate) fn reconnect(&self) -> Self {
        Self {
            auth_expired: self.auth_expired.clone(),
            placement: self.placement.clone(),
            provider_usage: self.provider_usage.clone(),
            on_session_deleted: self.on_session_deleted.clone(),
            preferences: self.preferences.clone(),
            inbox: self
                .preferences
                .as_ref()
                .map(|(_, wake)| crate::inbox::InboxWire::with_wake(wake.clone()))
                .unwrap_or_default(),
            ..Self::default()
        }
    }

    pub(crate) async fn placement_changed(&self) {
        if let Some((_, changed)) = &self.placement {
            let _ = changed.recv().await;
        } else {
            std::future::pending::<()>().await;
        }
    }

    pub(crate) fn subscribe_fence(&self) -> crate::Receiver<()> {
        self.fence_watch.subscribe()
    }

    pub(crate) fn bump_version(&self) -> u64 {
        let next = self.version.fetch_add(1, SeqCst) + 1;
        self.fence_watch.notify();
        next
    }

    /// The server follows the `connected` of a reconnection with OpenCode's hello at once: a read
    /// started between the two would only be sent again. A subscriber's first `connected` may have
    /// no hello behind it, and waits for none.
    fn opencode_status(&self, connected: bool) {
        let mut hello_by = self.hello_by.lock().unwrap_or_else(|e| e.into_inner());
        if !connected {
            self.lost.store(true, SeqCst);
            *hello_by = None;
        } else if self.lost.swap(false, SeqCst) {
            *hello_by = Some(runtime::Instant::now() + HELLO_WAIT);
        }
    }

    fn greeted(&self) {
        *self.hello_by.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    /// Until when reading waits for OpenCode's hello. Past once it no longer matters.
    pub(crate) fn hello_by(&self) -> Option<runtime::Instant> {
        *self.hello_by.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn bump_history_revision(&self) {
        self.history_revision.fetch_add(1, SeqCst);
        self.fence_watch.notify();
    }

    pub(crate) fn bump_interruption_revision(&self) {
        self.interruption_revision.fetch_add(1, SeqCst);
        self.fence_watch.notify();
    }

    pub(crate) fn close_placement(&self) {
        self.inbox.invalidate_closed();
        if let Some((placement, _)) = &self.placement {
            placement.cancel.close();
        }
        self.fence_watch.notify();
    }

    pub(crate) fn placement_closed(&self) -> bool {
        self.placement
            .as_ref()
            .is_some_and(|(placement, _)| placement.cancel.is_closed())
    }

    pub(crate) fn workspace_stopped(&self) -> bool {
        self.placement
            .as_ref()
            .is_some_and(|(placement, _)| placement.workspace_stopped.load(SeqCst))
    }

    pub(crate) fn is_placement_changed(&self) -> bool {
        self.placement
            .as_ref()
            .is_some_and(|(_, changed)| changed.is_closed())
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, SeqCst);
        self.inbox.invalidate_closed();
        self.cancel_signal.0.close();
        self.fence_watch.notify();
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(SeqCst)
    }

    pub(crate) async fn wait_cancelled(&self, out: &Sender<Input>) {
        if self.cancelled.load(SeqCst) || out.is_closed() {
            return;
        }
        futures_lite::future::or(
            async {
                let _ = self.cancel_signal.1.recv().await;
            },
            out.closed(),
        )
        .await;
    }

    pub(crate) async fn wait_stopped(&self) {
        if !self.running.load(SeqCst) {
            return;
        }
        let _ = self.stopped.1.recv().await;
    }

    pub(crate) async fn stream_closed(&self) {
        let _ = self.closed.1.recv().await;
    }

    pub(crate) fn is_stream_closed(&self) -> bool {
        self.closed.1.is_closed()
    }

    pub(super) fn closed_signal(&self) -> Sender<()> {
        self.closed.0.clone()
    }

    fn placement_signal(&self) -> Option<Arc<PlacementSignal>> {
        self.placement.as_ref().map(|(signal, _)| signal.clone())
    }

    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn close_stream(&self) {
        self.inbox.invalidate_closed();
        self.closed.0.close();
        self.fence_watch.notify();
    }

    async fn notify_preferences(
        &self,
        owner: crate::settings::Owner,
        out: &Sender<Input>,
    ) -> Result<()> {
        if let Some(notices) = self.preferences_notices.get() {
            notices[owner.index()].fetch_add(1, SeqCst);
            if owner == crate::settings::Owner::Config {
                notices[crate::settings::Owner::Server.index()].fetch_add(1, SeqCst);
            }
        }
        if let Some((events, wake)) = &self.preferences {
            crate::transport::publish(events, wake, crate::transport::Event::Preferences(owner))
                .await;
        } else {
            out.send(Input::Preferences(owner)).await?;
        }
        Ok(())
    }

    async fn storage_changed(
        &self,
        epoch: u64,
        owner: crate::settings::Owner,
        out: &Sender<Input>,
    ) -> Result<()> {
        self.notify_preferences(owner, out).await?;
        if owner == crate::settings::Owner::Config {
            let event = WorkspaceEvent::UiPreferencesChanged;
            if let Some((events, wake)) = &self.preferences {
                crate::transport::publish(events, wake, crate::transport::Event::Workspace(event))
                    .await;
            } else {
                out.send(Input::Workspace(epoch, event)).await?;
            }
        }
        Ok(())
    }
    pub fn valid(&self, version: u64) -> bool {
        self.version.load(SeqCst) == version
            && self.alive.load(SeqCst)
            && !self.is_stream_closed()
            && !self.is_placement_changed()
            && self.upstream.load(SeqCst)
            && !self.cancelled.load(SeqCst)
            && !self.placement_closed()
    }
    pub(crate) fn history_current(&self, revision: u64) -> bool {
        self.history_revision.load(SeqCst) == revision
            && self.alive.load(SeqCst)
            && !self.is_stream_closed()
            && !self.is_placement_changed()
            && self.upstream.load(SeqCst)
            && !self.cancelled.load(SeqCst)
            && !self.placement_closed()
    }
}

struct RunGuard(Arc<State>);

impl Drop for RunGuard {
    fn drop(&mut self) {
        self.0.alive.store(false, SeqCst);
        self.0.closed.0.close();
        self.0.version.fetch_add(1, SeqCst);
        self.0.inbox.invalidate_closed();
        self.0.running.store(false, SeqCst);
        self.0.stopped.0.close();
        self.0.fence_watch.notify();
    }
}

fn terminal_auth_failure(backend: &Backend, error: &crate::history::Error) -> bool {
    terminal_admission_failure(backend, error) || crate::http::authentication_expired(error)
}

fn terminal_admission_failure(backend: &Backend, error: &crate::history::Error) -> bool {
    use crate::settings::servers::{RemoteAdmissionError, relay_error};

    // Only direct HTTPS has browser pairing. Native HTTP errors are also checked by authentication_expired.
    let admission = if backend.client.relayed() || !backend.base.starts_with("https://") {
        relay_error(error)
    } else {
        error.downcast_ref::<RemoteAdmissionError>().copied()
    };
    if admission == Some(RemoteAdmissionError::Unauthorized) {
        return true;
    }
    #[cfg(not(target_arch = "wasm32"))]
    let direct = crate::pairing::is_pin_mismatch(error.as_ref());
    #[cfg(target_arch = "wasm32")]
    let direct = false;
    if direct || admission == Some(RemoteAdmissionError::PinMismatch) {
        backend.client.record_tls_pin_mismatch();
        return true;
    }
    false
}

pub fn start(backend: Backend, epoch: u64, out: Sender<Input>, state: Arc<State>) {
    state.running.store(true, SeqCst);
    let guard = RunGuard(state.clone());
    runtime::spawn(async move {
        let result = {
            let _guard = guard;
            if backend.client.tls_pin_mismatch() {
                Err(crate::settings::servers::RemoteAdmissionError::PinMismatch.into())
            } else if backend.client.tracks_server_attestation() {
                if epoch > 1 {
                    backend.client.note_reconnect_attempt(&backend.client_id);
                }
                match futures_lite::future::or(
                    async {
                        state.wait_cancelled(&out).await;
                        Ok(())
                    },
                    async {
                        backend.attest_server().await?;
                        Ok(())
                    },
                )
                .await
                {
                    Ok(()) if !state.cancelled.load(SeqCst) && !out.is_closed() => {
                        read(&backend, epoch, &out, &state).await
                    }
                    Err(err) => {
                        if !state.cancelled.load(SeqCst) && !out.is_closed() {
                            backend
                                .client
                                .record_transport_drop(&backend.client_id, false);
                        }
                        Err(err)
                    }
                    other => other,
                }
            } else {
                read(&backend, epoch, &out, &state).await
            }
        };
        if let Some(quota) = state.quota_ingress(&backend) {
            quota.transport(false);
        }
        let expired = result
            .as_ref()
            .is_err_and(|error| terminal_auth_failure(&backend, error));
        if expired {
            state.auth_expired.store(true, SeqCst);
        }
        if result.is_err() {
            eprintln!("Rune event stream unavailable");
        }
        let _ = out
            .send(if expired {
                Input::AuthenticationRequired(epoch)
            } else {
                Input::Closed(epoch)
            })
            .await;
        if let Some(wake) = state.preferences.as_ref().map(|(_, wake)| wake.clone()) {
            drop(state);
            wake();
        }
    });
}

pub(crate) async fn read(
    backend: &Backend,
    epoch: u64,
    out: &Sender<Input>,
    state: &State,
) -> Result<()> {
    let stream_guard = Arc::new(backend.client.track_stream(&backend.client_id));
    let count_open_stream = state.catalogue.is_none();
    let notices = backend.client.preferences_notices();
    let _ = state.preferences_notices.set(notices.clone());
    let result = hub::read_shared(
        backend,
        epoch,
        out,
        state,
        stream_guard.clone(),
        count_open_stream,
    )
    .await;
    let record_drop = !state.cancelled.load(SeqCst) && !out.is_closed();
    stream_guard.close_and_revoke(&backend.client, count_open_stream, record_drop);
    result
}

#[cfg(test)]
pub(super) async fn opened(epoch: u64, out: &Sender<Input>, state: &State) -> Result<()> {
    opened_at(epoch, out, state, state.inbox.current_ingress()).await
}

#[cfg(test)]
pub(super) async fn opened_at(
    epoch: u64,
    out: &Sender<Input>,
    state: &State,
    mark: u64,
) -> Result<()> {
    opened_at_with_preferences(epoch, out, state, mark, true).await
}

pub(super) async fn opened_at_with_preferences(
    epoch: u64,
    out: &Sender<Input>,
    state: &State,
    mark: u64,
    refresh_workspace_preferences: bool,
) -> Result<()> {
    if let Some(signals) = &state.catalogue {
        signals.reconnected();
    }
    state.alive.store(true, SeqCst);
    if mark >= state.disconnect_mark.load(SeqCst) {
        state.upstream.store(true, SeqCst);
    }
    out.send(Input::Opened(epoch)).await?;
    if state.preferences.is_some() && refresh_workspace_preferences {
        state
            .notify_preferences(crate::settings::Owner::Config, out)
            .await?;
        state
            .notify_preferences(crate::settings::Owner::State, out)
            .await?;
    } else if state.preferences.is_none()
        && state.catalogue.is_none()
        && let Some(notices) = state.preferences_notices.get()
    {
        for owner in [
            crate::settings::Owner::Config,
            crate::settings::Owner::State,
            crate::settings::Owner::Server,
        ] {
            notices[owner.index()].fetch_add(1, SeqCst);
        }
    }
    Ok(())
}
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "stream_workspace_tests.rs"]
mod workspace_tests;
