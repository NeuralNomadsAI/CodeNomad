//! Connection-scoped SSE multiplexer: one physical `/api/events` stream per `(Http, base)`
//! shared across all open tabs, `CatalogueWatch`, and `PreferencesWatch`.
mod classify;
mod revisions;
mod shared;
mod subscriber;

pub(super) use classify::InstanceEventRoute;
#[cfg(all(test, not(target_arch = "wasm32")))]
use classify::{FrameClass, classify_frame, classify_frame_routed, route_instance_event};
use revisions::LocationRevisions;
#[cfg(all(test, not(target_arch = "wasm32")))]
use revisions::MAX_TRACKED_LOCATIONS;
#[cfg(all(test, not(target_arch = "wasm32")))]
use shared::MAX_REPLAY_STATUSES;
pub(super) use shared::SharedStream;
use shared::{Phase, StreamInner};
#[cfg(all(test, not(target_arch = "wasm32")))]
use subscriber::MAX_SUBSCRIBER_FRAMES;
use subscriber::{GuardHook, Subscriber, SubscriberScope, SubscriberSignals};

#[cfg(test)]
use super::opened;
use super::{
    Backend, Input, Result, Sender, State, limits::reread_marked, routing::dispatch_marked,
};
use crate::{Receiver, bounded, http::StreamDropGuard, runtime};
use std::{
    collections::HashMap,
    fmt,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering::SeqCst},
    },
};

#[derive(Debug)]
pub(crate) struct AuthenticationExpired;

impl fmt::Display for AuthenticationExpired {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("event stream authentication expired")
    }
}

impl std::error::Error for AuthenticationExpired {}

#[derive(Clone)]
pub(super) enum HubItem {
    Opened,
    Frame(Arc<(String, String)>),
    Skipped,
    Closed { auth_expired: bool },
}

struct StreamEntry {
    stream: Arc<SharedStream>,
    active: bool,
}

#[derive(Default)]
pub(crate) struct Hub {
    streams: Mutex<HashMap<String, StreamEntry>>,
    next_id: AtomicU64,
    next_connection: AtomicU64,
    location_revisions: Mutex<LocationRevisions>,
    window_watches: Mutex<Vec<(String, String, crate::Sender<()>)>>,
    fence_watch: super::FenceWatch,
}

impl Hub {
    async fn subscribe(
        self: &Arc<Self>,
        backend: &Backend,
        quota: Option<crate::provider_usage::Ingress>,
        guard_hook: Option<GuardHook>,
        signals: SubscriberSignals,
        scope: SubscriberScope,
    ) -> Subscription {
        let id = self.next_id.fetch_add(1, SeqCst) + 1;
        let sub = Subscriber::with_scope(id, quota, guard_hook, signals, scope);
        loop {
            let wait_done = {
                let mut streams = self.streams.lock().unwrap();
                if let Some(entry) = streams.get(&backend.base) {
                    if !entry.active {
                        Some(entry.stream.done.clone())
                    } else {
                        let existing = entry.stream.clone();
                        let mut inner = existing.inner.lock().unwrap();
                        if matches!(inner.phase, Phase::Connecting | Phase::Open)
                            && !inner.subscribers.is_empty()
                        {
                            let mut wake_quota = None;
                            let mut seeded_open = false;
                            if inner.phase == Phase::Open {
                                if let Some(hook) = &sub.guard_hook {
                                    hook.mark_open();
                                }
                                let replays: Vec<_> = inner.replays.values().cloned().collect();
                                let missing_replay = inner.replays_overflowed
                                    && !backend.workspace.is_empty()
                                    && !inner.replays.contains_key(&backend.workspace);
                                let skipped = sub.seed_opened(&replays, missing_replay);
                                seeded_open =
                                    !skipped && self.workspace_upstream_healthy(&backend.workspace);
                                #[cfg(not(target_arch = "wasm32"))]
                                let chunk_active = inner.chunk_active;
                                #[cfg(target_arch = "wasm32")]
                                let chunk_active = false;
                                #[cfg(not(target_arch = "wasm32"))]
                                if chunk_active {
                                    sub.begin_inbox_chunk();
                                }
                                if let Some(quota) = &sub.quota
                                    && quota.attach_open_quiet(&replays, skipped, chunk_active)
                                {
                                    wake_quota = Some(quota.clone());
                                }
                            }
                            inner.subscribers.push(sub.clone());
                            drop(inner);
                            drop(streams);
                            if let Some(quota) = wake_quota {
                                quota.wake();
                            }
                            return Subscription {
                                hub: self.clone(),
                                shared: existing,
                                sub,
                                closed: false,
                                seeded_open,
                            };
                        }
                        Some(existing.done.clone())
                    }
                } else {
                    let seq = self.next_connection.fetch_add(1, SeqCst) + 1;
                    let connection = format!("hub-{seq}");
                    let (stop_tx, stop_rx) = bounded(1);
                    let (done_tx, done_rx) = bounded(1);
                    let shared = Arc::new(SharedStream {
                        base: backend.base.clone(),
                        inner: Mutex::new(StreamInner {
                            phase: Phase::Connecting,
                            subscribers: vec![sub.clone()],
                            replays: HashMap::new(),
                            replays_overflowed: false,
                            #[cfg(not(target_arch = "wasm32"))]
                            chunk_active: false,
                            stop: Some(stop_tx),
                        }),
                        done: done_rx,
                    });
                    streams.insert(
                        backend.base.clone(),
                        StreamEntry {
                            stream: shared.clone(),
                            active: true,
                        },
                    );
                    drop(streams);

                    let hub = self.clone();
                    let backend = backend.clone();
                    let pump_shared = shared.clone();
                    runtime::spawn(async move {
                        let _done = done_tx;
                        #[cfg(not(target_arch = "wasm32"))]
                        super::native::pump_shared(hub, pump_shared, backend, connection, stop_rx)
                            .await;
                        #[cfg(target_arch = "wasm32")]
                        super::browser::pump_shared(hub, pump_shared, backend, connection, stop_rx)
                            .await;
                    });

                    return Subscription {
                        hub: self.clone(),
                        shared,
                        sub,
                        closed: false,
                        seeded_open: false,
                    };
                }
            };
            if let Some(done) = wait_done {
                let _ = done.recv().await;
            }
        }
    }
}

struct Subscription {
    hub: Arc<Hub>,
    shared: Arc<SharedStream>,
    sub: Arc<Subscriber>,
    closed: bool,
    seeded_open: bool,
}

impl Subscription {
    fn detach(&mut self) -> Option<Receiver<()>> {
        if self.closed {
            return None;
        }
        self.closed = true;
        let (last, wake_quota) = {
            let mut streams = self.hub.streams.lock().unwrap();
            let mut inner = self.shared.inner.lock().unwrap();
            if let Some(hook) = &self.sub.guard_hook {
                hook.revoke(false);
            }
            let wake_quota = self
                .sub
                .quota
                .as_ref()
                .filter(|quota| quota.transport_quiet(false))
                .cloned();
            inner.subscribers.retain(|s| s.id != self.sub.id);
            let last = if inner.subscribers.is_empty() {
                if let Some(entry) = streams.get_mut(&self.shared.base)
                    && Arc::ptr_eq(&entry.stream, &self.shared)
                {
                    self.hub.window_watches.lock().unwrap().clear();
                    entry.active = false;
                }
                inner.stop.take();
                true
            } else {
                false
            };
            (last, wake_quota)
        };
        if let Some(quota) = wake_quota {
            quota.wake();
        }
        last.then(|| self.shared.done.clone())
    }

    async fn close(mut self) {
        if let Some(done) = self.detach() {
            let _ = done.recv().await;
        }
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        let _ = self.detach();
    }
}

pub(super) async fn read_shared(
    backend: &Backend,
    epoch: u64,
    out: &Sender<Input>,
    state: &State,
    stream_guard: Arc<StreamDropGuard>,
    count_open_stream: bool,
) -> Result<()> {
    let hub = backend.client.sse_hub();
    let quota = state.quota_ingress(backend);
    let guard_hook = Some(GuardHook {
        http: backend.client.clone(),
        guard: stream_guard,
        count_open_stream,
    });
    let signals = SubscriberSignals {
        conversation: (!backend.workspace.is_empty() && !backend.session.is_empty())
            .then(|| (backend.workspace.clone(), backend.session.clone())),
        session_directory: backend.session_directory.clone(),
        closed: Some(state.closed_signal()),
        auth_expired: state.auth_expired.clone(),
        placement: state.placement_signal(),
        inbox: state.catalogue.is_none().then(|| state.inbox.clone()),
        session_deleted: state.session_deleted_hook(),
        history_revision: state
            .catalogue
            .is_none()
            .then(|| state.history_revision.clone()),
        upstream: state.catalogue.is_none().then(|| state.upstream.clone()),
        disconnect_mark: state
            .catalogue
            .is_none()
            .then(|| state.disconnect_mark.clone()),
        fence_watch: state.catalogue.is_none().then(|| state.fence_watch.clone()),
    };
    enum SubscribeStep {
        Ready(Subscription),
        Cancelled,
    }
    let scope = if state.catalogue.is_some() {
        SubscriberScope::Catalogue
    } else if !backend.workspace.is_empty() && !backend.session.is_empty() {
        SubscriberScope::Conversation {
            workspace: backend.workspace.clone(),
            session: backend.session.clone(),
        }
    } else if !backend.workspace.is_empty() {
        SubscriberScope::Workspace(backend.workspace.clone())
    } else if state.preferences.is_some() {
        SubscriberScope::Preferences
    } else {
        SubscriberScope::All
    };
    let sub = match futures_lite::future::or(
        async {
            state.wait_cancelled(out).await;
            SubscribeStep::Cancelled
        },
        async {
            SubscribeStep::Ready(
                hub.subscribe(backend, quota, guard_hook, signals, scope)
                    .await,
            )
        },
    )
    .await
    {
        SubscribeStep::Ready(sub) => sub,
        SubscribeStep::Cancelled => return Ok(()),
    };
    let connection = format!("stream-{epoch}");
    let cancelled = AtomicBool::new(false);
    let result: Result<()> = futures_lite::future::or(
        async {
            state.wait_cancelled(out).await;
            cancelled.store(true, SeqCst);
            Ok(())
        },
        async {
            let mut seeded_open = sub.seeded_open;
            loop {
                match sub.sub.recv_marked().await {
                    (HubItem::Opened, mark) => {
                        backend.client.children().invalidate_all(backend);
                        super::opened_at_with_preferences(
                            epoch,
                            out,
                            state,
                            mark,
                            !std::mem::take(&mut seeded_open),
                        )
                        .await?;
                    }
                    (HubItem::Frame(frame), mark) => {
                        dispatch_marked(
                            backend,
                            epoch,
                            out,
                            state,
                            &connection,
                            &frame.0,
                            &frame.1,
                            mark,
                        )
                        .await?;
                    }
                    (HubItem::Skipped, mark) => {
                        backend.client.children().invalidate_all(backend);
                        reread_marked(epoch, out, state, mark).await?;
                    }
                    (HubItem::Closed { auth_expired }, _) => {
                        if auth_expired {
                            return Err(Box::new(AuthenticationExpired) as crate::history::Error);
                        }
                        return Err("event stream ended".into());
                    }
                }
            }
        },
    )
    .await;
    sub.close().await;
    if cancelled.load(SeqCst) {
        Ok(())
    } else {
        result
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "hub_tests.rs"]
mod tests;
