//! Connection-scoped SSE multiplexer: one physical `/api/events` stream per `(Http, base)`
//! shared across all open tabs, `CatalogueWatch`, and `PreferencesWatch`.
#[cfg(test)]
use super::opened;
use super::{
    Backend, Input, Result, Sender, State,
    limits::{FRAME_LIMIT, reread_marked},
    routing::dispatch_marked,
};
use crate::{Receiver, bounded, http::StreamDropGuard, runtime};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    fmt,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering::SeqCst},
    },
};

const MAX_SUBSCRIBER_FRAMES: usize = 4096;
const MAX_SUBSCRIBER_BYTES: usize = 2 * FRAME_LIMIT;
const MAX_REPLAY_STATUSES: usize = 256;

#[derive(Clone, Default)]
enum SubscriberScope {
    #[default]
    All,
    Workspace(String),
    Conversation {
        workspace: String,
        session: String,
    },
    Catalogue,
    Preferences,
}

struct InstanceEventRoute<'a> {
    workspace: Option<std::borrow::Cow<'a, str>>,
    native_kind: Option<std::borrow::Cow<'a, str>>,
    session: Option<std::borrow::Cow<'a, str>>,
    is_streaming_delta: bool,
    is_tool_delta: bool,
}

#[derive(serde::Deserialize)]
struct NativeEventData<'a> {
    #[serde(default, borrow, rename = "sessionID")]
    session_id: Option<std::borrow::Cow<'a, str>>,
}

#[derive(serde::Deserialize)]
struct NativeEventType<'a> {
    #[serde(default, borrow, rename = "type")]
    kind: Option<std::borrow::Cow<'a, str>>,
    #[serde(default, borrow)]
    data: Option<NativeEventData<'a>>,
}

#[derive(serde::Deserialize)]
struct InstanceEventHeader<'a> {
    #[serde(default, borrow, rename = "type")]
    kind: Option<std::borrow::Cow<'a, str>>,
    #[serde(default, borrow, rename = "instanceId")]
    workspace: Option<std::borrow::Cow<'a, str>>,
    #[serde(default, borrow)]
    event: Option<NativeEventType<'a>>,
}

fn route_instance_event<'a>(kind: &str, data: &'a str) -> Option<InstanceEventRoute<'a>> {
    if !(kind.is_empty() || kind == "message") || data.is_empty() {
        return None;
    }
    if !data.contains("\"instance.event\"") && !data.contains("\\u") {
        return None;
    }
    let header = serde_json::from_str::<InstanceEventHeader<'a>>(data.trim()).ok()?;
    if header.kind.as_deref() != Some("instance.event") {
        return None;
    }
    let (native_kind, session) = match header.event {
        Some(event) => (event.kind, event.data.and_then(|data| data.session_id)),
        None => (None, None),
    };
    let is_tool_delta = matches!(
        native_kind.as_deref(),
        Some(
            "session.tool.input.started"
                | "session.tool.input.delta"
                | "session.tool.input.ended"
                | "session.tool.progress"
        )
    );
    let is_streaming_delta = is_tool_delta
        || matches!(
            native_kind.as_deref(),
            Some(
                "session.text.delta"
                    | "session.text.started"
                    | "session.text.ended"
                    | "session.reasoning.delta"
                    | "session.reasoning.started"
                    | "session.reasoning.ended"
            )
        );
    Some(InstanceEventRoute {
        workspace: header.workspace,
        native_kind,
        session,
        is_streaming_delta,
        is_tool_delta,
    })
}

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

enum TerminalScope {
    Session,
    Workspace,
}

#[derive(Default)]
struct SubQueue {
    items: VecDeque<(HubItem, u64)>,
    bytes: usize,
    closed: bool,
    pending_terminal: Option<(TerminalScope, Arc<(String, String)>, u64)>,
}

impl SubQueue {
    fn max_items(&self) -> usize {
        MAX_SUBSCRIBER_FRAMES
            + usize::from(matches!(self.items.front(), Some((HubItem::Opened, _))))
    }
}

struct GuardHook {
    http: crate::http::Http,
    guard: Arc<StreamDropGuard>,
    count_open_stream: bool,
}

impl GuardHook {
    fn mark_open(&self) {
        self.guard.try_mark_open(&self.http, self.count_open_stream);
    }

    fn revoke(&self, record_drop: bool) {
        self.guard
            .close_and_revoke(&self.http, self.count_open_stream, record_drop);
    }
}

#[derive(Default)]
struct SubscriberSignals {
    conversation: Option<(String, String)>,
    session_directory: Option<String>,
    closed: Option<Sender<()>>,
    auth_expired: Arc<AtomicBool>,
    placement: Option<Arc<super::PlacementSignal>>,
    inbox: Option<crate::inbox::InboxWire>,
    session_deleted: Option<super::SessionDeletedHook>,
    history_revision: Option<Arc<std::sync::atomic::AtomicU64>>,
    upstream: Option<Arc<std::sync::atomic::AtomicBool>>,
    disconnect_mark: Option<Arc<std::sync::atomic::AtomicU64>>,
    fence_watch: Option<Arc<super::FenceWatch>>,
}

struct Subscriber {
    id: u64,
    queue: Mutex<SubQueue>,
    wake_tx: Sender<()>,
    wake_rx: Receiver<()>,
    quota: Option<crate::provider_usage::Ingress>,
    guard_hook: Option<GuardHook>,
    signals: SubscriberSignals,
    scope: SubscriberScope,
}

impl Subscriber {
    #[cfg(all(test, not(target_arch = "wasm32")))]
    fn new(
        id: u64,
        quota: Option<crate::provider_usage::Ingress>,
        guard_hook: Option<GuardHook>,
    ) -> Arc<Self> {
        Self::with_signals(id, quota, guard_hook, SubscriberSignals::default())
    }

    #[cfg(all(test, not(target_arch = "wasm32")))]
    fn with_signals(
        id: u64,
        quota: Option<crate::provider_usage::Ingress>,
        guard_hook: Option<GuardHook>,
        signals: SubscriberSignals,
    ) -> Arc<Self> {
        Self::with_scope(id, quota, guard_hook, signals, SubscriberScope::All)
    }

    fn with_scope(
        id: u64,
        quota: Option<crate::provider_usage::Ingress>,
        guard_hook: Option<GuardHook>,
        signals: SubscriberSignals,
        scope: SubscriberScope,
    ) -> Arc<Self> {
        let (wake_tx, wake_rx) = bounded(1);
        Arc::new(Self {
            id,
            queue: Mutex::new(SubQueue::default()),
            wake_tx,
            wake_rx,
            quota,
            guard_hook,
            signals,
            scope,
        })
    }

    fn skips_frame(&self, route: Option<&InstanceEventRoute<'_>>) -> bool {
        let Some(route) = route else {
            return false;
        };
        match &self.scope {
            SubscriberScope::All => false,
            SubscriberScope::Preferences => true,
            SubscriberScope::Catalogue => route.is_streaming_delta,
            SubscriberScope::Workspace(ws) => route
                .workspace
                .as_deref()
                .is_some_and(|event_ws| event_ws != ws.as_str()),
            SubscriberScope::Conversation { workspace, session } => {
                if route
                    .workspace
                    .as_deref()
                    .is_some_and(|event_ws| event_ws != workspace.as_str())
                {
                    return true;
                }
                if !route.is_streaming_delta {
                    return false;
                }
                let Some(event_ses) = route.session.as_deref() else {
                    return false;
                };
                if event_ses == session.as_str() {
                    return false;
                }
                if route.is_tool_delta
                    && self.guard_hook.as_ref().is_some_and(|hook| {
                        hook.http
                            .children()
                            .watches_child(workspace, session, event_ses)
                    })
                {
                    return false;
                }
                true
            }
        }
    }

    fn matches_conversation(&self, workspace: &str, session: &str) -> bool {
        self.signals
            .conversation
            .as_ref()
            .is_some_and(|(w, s)| w == workspace && s == session)
    }

    fn matches_session_moved_away(
        &self,
        workspace: &str,
        session: &str,
        destination: Option<&str>,
        foreign_workspace: bool,
    ) -> bool {
        if !self.matches_conversation(workspace, session) {
            return false;
        }
        if foreign_workspace {
            return true;
        }
        match (self.signals.session_directory.as_deref(), destination) {
            (Some(bound_dir), Some(dest_dir)) => !crate::server_path::same(bound_dir, dest_dir),
            _ => true,
        }
    }

    fn invalidate_inbox_quiet(&self) -> Option<crate::Wake> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.end_inbox_chunk_quiet(false)
        }
        #[cfg(target_arch = "wasm32")]
        {
            // EventSource delivers complete frames, so no publication waits on a chunk.
            self.signals.inbox.as_ref()?.record_ingress();
            None
        }
    }

    fn signal_closed(
        &self,
        wakes: &mut Vec<crate::provider_usage::Ingress>,
        callbacks: &mut Vec<crate::Wake>,
    ) {
        if let Some(hook) = &self.guard_hook {
            hook.revoke(true);
        }
        if let Some(quota) = &self.quota
            && quota.transport_quiet(false)
        {
            wakes.push(quota.clone());
        }
        callbacks.extend(self.invalidate_inbox_quiet());
        if let Some(tx) = &self.signals.closed {
            tx.close();
        }
    }

    fn signal_placement(&self, scope: TerminalScope, callbacks: &mut Vec<crate::Wake>) {
        callbacks.extend(self.invalidate_inbox_quiet());
        if let Some(placement) = &self.signals.placement {
            if matches!(scope, TerminalScope::Workspace) {
                placement.workspace_stopped.store(true, SeqCst);
            }
            placement.cancel.close();
        }
    }

    fn take_session_deleted_hook(&self) -> Option<Arc<dyn Fn() + Send + Sync>> {
        let hook = self.signals.session_deleted.as_ref()?;
        (!hook.1.swap(true, SeqCst)).then(|| hook.0.clone())
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn begin_inbox_chunk(&self) {
        if let Some(inbox) = &self.signals.inbox {
            inbox.begin_chunk();
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn end_inbox_chunk_quiet(&self, clean: bool) -> Option<crate::Wake> {
        self.signals
            .inbox
            .as_ref()
            .and_then(|inbox| inbox.end_chunk_quiet(clean))
    }

    fn note_inbox_frame(&self, kind: &str, data: &str) -> u64 {
        if kind != "codenomad.client.ping"
            && let Some((workspace, session)) = &self.signals.conversation
            && let Some(inbox) = &self.signals.inbox
        {
            super::sessions::note_inbox_frame(
                workspace,
                session,
                self.signals.session_directory.as_deref(),
                inbox,
                self.signals.history_revision.as_deref(),
                self.signals.upstream.as_deref(),
                self.signals.disconnect_mark.as_deref(),
                self.signals.fence_watch.as_deref(),
                data,
            )
        } else {
            0
        }
    }

    fn note_inbox_skipped(&self) -> u64 {
        if let Some(rev) = &self.signals.history_revision {
            rev.fetch_add(1, SeqCst);
            if let Some(watch) = &self.signals.fence_watch {
                watch.notify();
            }
        }
        self.signals
            .inbox
            .as_ref()
            .map_or(0, crate::inbox::InboxWire::record_ingress)
    }

    fn seed_opened(&self, replays: &[Arc<(String, String)>], force_skipped: bool) -> bool {
        let mut queue = self.queue.lock().unwrap();
        if queue.closed {
            return false;
        }
        let opened_mark = self
            .signals
            .inbox
            .as_ref()
            .map_or(0, crate::inbox::InboxWire::current_ingress);
        queue.items.push_back((HubItem::Opened, opened_mark));
        let mut skipped = false;
        for frame in replays {
            let size = frame.0.len().saturating_add(frame.1.len());
            if queue.items.len() >= queue.max_items()
                || queue.bytes.saturating_add(size) > MAX_SUBSCRIBER_BYTES
            {
                queue.items.clear();
                queue.bytes = 0;
                queue.items.push_back((HubItem::Opened, opened_mark));
                let mark = self.note_inbox_skipped();
                queue.items.push_back((HubItem::Skipped, mark));
                skipped = true;
                break;
            }
            let mark = self.note_inbox_frame(&frame.0, &frame.1);
            queue.bytes = queue.bytes.saturating_add(size);
            queue.items.push_back((HubItem::Frame(frame.clone()), mark));
        }
        if !skipped && force_skipped {
            let mark = self.note_inbox_skipped();
            queue.items.push_back((HubItem::Skipped, mark));
            skipped = true;
        }
        let _ = self.wake_tx.try_send(());
        skipped
    }

    fn push_opened(&self) {
        let mut queue = self.queue.lock().unwrap();
        if queue.closed {
            return;
        }
        let opened_mark = self
            .signals
            .inbox
            .as_ref()
            .map_or(0, crate::inbox::InboxWire::current_ingress);
        queue.items.push_back((HubItem::Opened, opened_mark));
        let _ = self.wake_tx.try_send(());
    }

    /// Returns `false` if this subscriber exceeded its local queue budget.
    /// Caller revokes guard and quota before calling `close_overflow()`.
    fn try_push_frame(
        &self,
        frame: Arc<(String, String)>,
        terminal_scope_change: Option<TerminalScope>,
        mark: u64,
    ) -> bool {
        let size = frame.0.len().saturating_add(frame.1.len());
        let mut queue = self.queue.lock().unwrap();
        if queue.closed {
            return false;
        }
        // A later session event cannot replace the occurrence's stop and retention details.
        if let Some(scope) = terminal_scope_change
            && !matches!(queue.pending_terminal, Some((TerminalScope::Workspace, ..)))
        {
            queue.pending_terminal = Some((scope, frame.clone(), mark));
        }
        if queue.items.len() >= queue.max_items()
            || queue.bytes.saturating_add(size) > MAX_SUBSCRIBER_BYTES
        {
            false
        } else {
            queue.bytes = queue.bytes.saturating_add(size);
            queue.items.push_back((HubItem::Frame(frame), mark));
            let _ = self.wake_tx.try_send(());
            true
        }
    }

    fn close_overflow(&self) {
        let mut queue = self.queue.lock().unwrap();
        if queue.closed {
            return;
        }
        queue.closed = true;
        queue.items.clear();
        queue.bytes = 0;
        if let Some((_, terminal, mark)) = queue.pending_terminal.take() {
            queue.items.push_back((HubItem::Frame(terminal), mark));
        }
        let auth_expired = self.signals.auth_expired.load(SeqCst);
        queue.items.push_back((HubItem::Closed { auth_expired }, 0));
        let _ = self.wake_tx.try_send(());
    }

    fn push_skipped(&self, mark: u64) {
        let mut queue = self.queue.lock().unwrap();
        if queue.closed {
            return;
        }
        if let Some((HubItem::Skipped, existing)) = queue.items.back_mut() {
            *existing = (*existing).max(mark);
        } else {
            queue.items.push_back((HubItem::Skipped, mark));
        }
        let _ = self.wake_tx.try_send(());
    }

    fn push_closed(&self) {
        let mut queue = self.queue.lock().unwrap();
        if queue.closed {
            return;
        }
        queue.closed = true;
        let auth_expired = self.signals.auth_expired.load(SeqCst);
        queue.items.push_back((HubItem::Closed { auth_expired }, 0));
        let _ = self.wake_tx.try_send(());
    }

    #[cfg(all(test, not(target_arch = "wasm32")))]
    fn pop(&self) -> Option<HubItem> {
        self.pop_marked().map(|(item, _)| item)
    }

    fn pop_marked(&self) -> Option<(HubItem, u64)> {
        let mut queue = self.queue.lock().unwrap();
        let (item, mark) = queue.items.pop_front()?;
        if let HubItem::Frame(frame) = &item {
            let size = frame.0.len().saturating_add(frame.1.len());
            queue.bytes = queue.bytes.saturating_sub(size);
            if queue
                .pending_terminal
                .as_ref()
                .is_some_and(|(_, terminal, _)| Arc::ptr_eq(terminal, frame))
            {
                queue.pending_terminal = None;
            }
        }
        Some((item, mark))
    }

    #[cfg(all(test, not(target_arch = "wasm32")))]
    async fn recv(&self) -> HubItem {
        self.recv_marked().await.0
    }

    async fn recv_marked(&self) -> (HubItem, u64) {
        loop {
            if let Some(item) = self.pop_marked() {
                return item;
            }
            if self.wake_rx.recv().await.is_err() {
                return self.pop_marked().unwrap_or((
                    HubItem::Closed {
                        auth_expired: false,
                    },
                    0,
                ));
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Connecting,
    Open,
    // Finish classifying the received chunk without accepting another subscriber.
    Refused,
    Closing,
    Closed,
}

struct StreamInner {
    phase: Phase,
    subscribers: Vec<Arc<Subscriber>>,
    replays: HashMap<String, Arc<(String, String)>>,
    replays_overflowed: bool,
    #[cfg(not(target_arch = "wasm32"))]
    chunk_active: bool,
    stop: Option<Sender<()>>,
}

impl StreamInner {
    fn refuse_auth(&mut self) {
        if matches!(self.phase, Phase::Connecting | Phase::Open) {
            self.phase = Phase::Refused;
        }
        // EOF may already be closing the stream while the last pong settles.
        for sub in &self.subscribers {
            sub.signals.auth_expired.store(true, SeqCst);
        }
    }
}

pub(super) struct SharedStream {
    base: String,
    inner: Mutex<StreamInner>,
    done: Receiver<()>,
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) struct ChunkGuard<'a> {
    shared: Option<&'a SharedStream>,
}

#[cfg(not(target_arch = "wasm32"))]
impl ChunkGuard<'_> {
    pub(super) fn finish(mut self) {
        if let Some(shared) = self.shared.take() {
            shared.end_chunk(true);
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for ChunkGuard<'_> {
    fn drop(&mut self) {
        if let Some(shared) = self.shared.take() {
            shared.end_chunk(false);
        }
    }
}

impl SharedStream {
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn abort_read(&self, auth_expired: bool) {
        let mut inner = self.inner.lock().unwrap();
        if auth_expired {
            inner.refuse_auth();
        }
        inner.stop.take();
    }

    pub(super) fn mark_open(&self) -> bool {
        let mut wakes = Vec::new();
        {
            let mut inner = self.inner.lock().unwrap();
            if inner.subscribers.is_empty()
                || !matches!(inner.phase, Phase::Connecting | Phase::Open)
            {
                return false;
            }
            inner.phase = Phase::Open;
            for sub in &inner.subscribers {
                if let Some(hook) = &sub.guard_hook {
                    hook.mark_open();
                }
                if let Some(quota) = &sub.quota
                    && quota.transport_quiet(true)
                {
                    wakes.push(quota.clone());
                }
                sub.push_opened();
            }
        }
        for quota in wakes {
            quota.wake();
        }
        true
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn begin_chunk(&self) -> ChunkGuard<'_> {
        let mut inner = self.inner.lock().unwrap();
        if !matches!(inner.phase, Phase::Closing | Phase::Closed) {
            inner.chunk_active = true;
            for sub in &inner.subscribers {
                sub.begin_inbox_chunk();
                if let Some(quota) = &sub.quota {
                    quota.begin_chunk();
                }
            }
        }
        ChunkGuard { shared: Some(self) }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn end_chunk(&self, clean: bool) {
        let mut wakes = Vec::new();
        let mut inbox_wakes = Vec::new();
        {
            let mut inner = self.inner.lock().unwrap();
            inner.chunk_active = false;
            for sub in &inner.subscribers {
                if let Some(wake) = sub.end_inbox_chunk_quiet(clean) {
                    inbox_wakes.push(wake);
                }
                if let Some(quota) = &sub.quota {
                    let wake = if clean {
                        quota.finish_chunk_quiet()
                    } else {
                        quota.transport_quiet(false)
                    };
                    if wake {
                        wakes.push(quota.clone());
                    }
                }
            }
        }
        for wake in inbox_wakes {
            wake();
        }
        for quota in wakes {
            quota.wake();
        }
    }

    pub(super) fn broadcast_frame(&self, hub: &Hub, kind: String, data: String) {
        let frame = Arc::new((kind, data));
        let route = route_instance_event(&frame.0, &frame.1);
        let class = if route.as_ref().is_some_and(|route| route.is_streaming_delta) {
            FrameClass::None
        } else {
            classify_frame(&frame.0, &frame.1)
        };
        let notify_quota = frame.0.is_empty() || frame.0 == "message";
        let mut wakes = Vec::new();
        let mut callbacks = Vec::new();
        let became_empty = {
            let mut inner = self.inner.lock().unwrap();
            if matches!(inner.phase, Phase::Closing | Phase::Closed) {
                return;
            }
            if notify_quota {
                hub.note_window_change_routed(&frame.1, route.as_ref());
            }
            match &class {
                FrameClass::ReplayStatus { id, connected } => {
                    if inner.replays.len() < MAX_REPLAY_STATUSES || inner.replays.contains_key(id) {
                        inner.replays.insert(id.clone(), frame.clone());
                    } else {
                        inner.replays_overflowed = true;
                    }
                    hub.note_workspace_upstream_status(id, *connected);
                }
                FrameClass::ReplayStopped { id, error: true } => {
                    inner.replays.remove(id);
                    hub.note_workspace_upstream_status(id, false);
                }
                FrameClass::ReplayStopped { id, error: false }
                | FrameClass::WorkspaceStopped(id) => {
                    inner.replays.remove(id);
                    hub.note_workspace_stopped(id);
                }
                FrameClass::WorkspaceLocationChanged(id) => {
                    hub.note_workspace_location_change(id);
                }
                FrameClass::SessionMoved {
                    workspace, session, ..
                } => {
                    hub.note_session_location_change(workspace, session);
                }
                FrameClass::SessionDeleted { workspace, session } => {
                    hub.note_session_location_change(workspace, session);
                    hub.note_history_change(workspace, session);
                }
                FrameClass::HistoryChanged { workspace, session } => {
                    hub.note_history_change(workspace, session)
                }
                FrameClass::None => {}
            }
            inner.subscribers.retain(|sub| {
                if sub.skips_frame(route.as_ref()) {
                    return true;
                }
                let session_moved = matches!(
                    &class,
                    FrameClass::SessionMoved {
                        workspace,
                        session,
                        destination,
                        foreign_workspace,
                    } if sub.matches_session_moved_away(
                        workspace,
                        session,
                        destination.as_deref(),
                        *foreign_workspace,
                    )
                );
                let session_deleted = matches!(
                    &class,
                    FrameClass::SessionDeleted { workspace, session }
                        if sub.matches_conversation(workspace, session)
                );
                let terminal_scope_change = match (&class, &sub.scope) {
                    (
                        FrameClass::WorkspaceStopped(id)
                        | FrameClass::ReplayStopped { id, error: false },
                        SubscriberScope::Workspace(workspace)
                        | SubscriberScope::Conversation { workspace, .. },
                    ) => {
                        if id != workspace {
                            return true;
                        }
                        sub.signal_placement(TerminalScope::Workspace, &mut callbacks);
                        // Only the final frame carries deletion and retention details.
                        matches!(class, FrameClass::WorkspaceStopped(_))
                            .then_some(TerminalScope::Workspace)
                    }
                    _ if session_moved || session_deleted => {
                        sub.signal_placement(TerminalScope::Session, &mut callbacks);
                        Some(TerminalScope::Session)
                    }
                    _ => None,
                };
                if session_deleted && let Some(hook) = sub.take_session_deleted_hook() {
                    callbacks.push(hook);
                }
                let mark = sub.note_inbox_frame(&frame.0, &frame.1);
                let kept = sub.try_push_frame(frame.clone(), terminal_scope_change, mark);
                if !kept {
                    sub.signal_closed(&mut wakes, &mut callbacks);
                    sub.close_overflow();
                    return false;
                }
                if notify_quota
                    && let Some(quota) = &sub.quota
                    && quota.frame_quiet(&frame.1)
                {
                    wakes.push(quota.clone());
                }
                true
            });
            inner.subscribers.is_empty()
        };
        if became_empty {
            let mut streams = hub.streams.lock().unwrap();
            let mut inner = self.inner.lock().unwrap();
            if inner.subscribers.is_empty() {
                hub.window_watches.lock().unwrap().clear();
                if let Some(entry) = streams.get_mut(&self.base)
                    && std::ptr::eq(Arc::as_ptr(&entry.stream), self)
                {
                    entry.active = false;
                }
                inner.stop.take();
            }
        }
        for callback in callbacks {
            callback();
        }
        for quota in wakes {
            quota.wake();
        }
    }

    pub(super) fn broadcast_skipped(&self, hub: &Hub) {
        let mut wakes = Vec::new();
        {
            let inner = self.inner.lock().unwrap();
            if matches!(inner.phase, Phase::Closing | Phase::Closed) {
                return;
            }
            hub.note_history_gap();
            for sub in &inner.subscribers {
                let mark = sub.note_inbox_skipped();
                sub.push_skipped(mark);
                if let Some(quota) = &sub.quota
                    && quota.skipped_quiet()
                {
                    wakes.push(quota.clone());
                }
            }
        }
        for quota in wakes {
            quota.wake();
        }
    }

    /// Immediately deactivates the hub entry and revokes all subscriber guards/quotas upon
    /// EOF/disconnect, before awaiting pong teardown and publishing `Closed` behind pre-EOF frames.
    pub(super) fn begin_close(&self, hub: &Hub) {
        let mut wakes = Vec::new();
        let mut inbox_wakes = Vec::new();
        {
            let mut streams = hub.streams.lock().unwrap();
            let mut inner = self.inner.lock().unwrap();
            if matches!(inner.phase, Phase::Closing | Phase::Closed) {
                return;
            }
            inner.phase = Phase::Closing;
            hub.window_watches.lock().unwrap().clear();
            inner.replays.clear();
            inner.replays_overflowed = false;
            #[cfg(not(target_arch = "wasm32"))]
            {
                inner.chunk_active = false;
            }
            inner.stop.take();
            if let Some(entry) = streams.get_mut(&self.base)
                && std::ptr::eq(Arc::as_ptr(&entry.stream), self)
            {
                entry.active = false;
            }
            for sub in &inner.subscribers {
                sub.signal_closed(&mut wakes, &mut inbox_wakes);
            }
        }
        for wake in inbox_wakes {
            wake();
        }
        for quota in wakes {
            quota.wake();
        }
    }

    pub(super) fn finish(&self, hub: &Hub, auth_expired: bool) {
        let mut wakes = Vec::new();
        let mut inbox_wakes = Vec::new();
        {
            let mut streams = hub.streams.lock().unwrap();
            let mut inner = self.inner.lock().unwrap();
            if inner.phase == Phase::Closed {
                return;
            }
            if auth_expired {
                inner.refuse_auth();
            }
            inner.phase = Phase::Closed;
            inner.replays.clear();
            inner.replays_overflowed = false;
            #[cfg(not(target_arch = "wasm32"))]
            {
                inner.chunk_active = false;
            }
            inner.stop.take();
            for sub in std::mem::take(&mut inner.subscribers) {
                sub.signal_closed(&mut wakes, &mut inbox_wakes);
                sub.push_closed();
            }
            if streams
                .get(&self.base)
                .is_some_and(|entry| std::ptr::eq(Arc::as_ptr(&entry.stream), self))
            {
                streams.remove(&self.base);
            }
        }
        for wake in inbox_wakes {
            wake();
        }
        for quota in wakes {
            quota.wake();
        }
    }
}

enum FrameClass {
    None,
    ReplayStatus {
        id: String,
        connected: bool,
    },
    ReplayStopped {
        id: String,
        error: bool,
    },
    WorkspaceStopped(String),
    WorkspaceLocationChanged(String),
    SessionMoved {
        workspace: String,
        session: String,
        destination: Option<String>,
        foreign_workspace: bool,
    },
    SessionDeleted {
        workspace: String,
        session: String,
    },
    HistoryChanged {
        workspace: String,
        session: String,
    },
}

fn classify_frame(kind: &str, data: &str) -> FrameClass {
    if !(kind.is_empty() || kind == "message") {
        return FrameClass::None;
    }
    if !data.contains("\"instance.eventStatus\"")
        && !data.contains("\"workspace.stopped\"")
        && !data.contains("\"workspace.worktreesChanged\"")
        && !data.contains("\"worktree.updated\"")
        && !data.contains("\"session.moved\"")
        && !data.contains("\"session.deleted\"")
        && !data.contains("\"session.revert.")
        && !data.contains("\"session.compaction.")
        && !data.contains("\"session.inbox.")
        && !data.contains("\"rpc.codenomad.session-pruning.pruned\"")
        && !data.contains("\\u")
    {
        return FrameClass::None;
    }
    let Ok(value) = serde_json::from_str::<serde_json::Value>(data.trim()) else {
        return FrameClass::None;
    };
    if value["type"] == "instance.eventStatus"
        && let Some(id) = value["instanceId"].as_str()
        && crate::history::valid_id(id)
    {
        if value["status"] == "disconnected"
            && matches!(
                value["reason"].as_str(),
                Some("workspace stopped" | "workspace error")
            )
        {
            return FrameClass::ReplayStopped {
                id: id.to_owned(),
                error: value["reason"] == "workspace error",
            };
        }
        return FrameClass::ReplayStatus {
            id: id.to_owned(),
            connected: value["status"] == "connected",
        };
    }
    if value["type"] == "workspace.stopped"
        && let Some(id) = value["workspaceId"].as_str()
        && crate::history::valid_id(id)
    {
        return FrameClass::WorkspaceStopped(id.to_owned());
    }
    if value["type"] == "workspace.worktreesChanged"
        && let Some(id) = value["workspaceId"].as_str()
        && crate::history::valid_id(id)
    {
        return FrameClass::WorkspaceLocationChanged(id.to_owned());
    }
    if value["type"] == "instance.event"
        && value["event"]["type"] == "worktree.updated"
        && let Some(id) = value["instanceId"].as_str()
        && crate::history::valid_id(id)
    {
        return FrameClass::WorkspaceLocationChanged(id.to_owned());
    }
    if value["type"] == "instance.event"
        && let Some(workspace) = value["instanceId"].as_str()
        && crate::history::valid_id(workspace)
    {
        if value["event"]["type"] == "session.moved" {
            let session = value["event"]["data"]["sessionID"]
                .as_str()
                .or_else(|| value["event"]["data"]["id"].as_str())
                .filter(|value| crate::history::valid_id(value))
                .unwrap_or("");
            let dest = &value["event"]["data"]["location"];
            let foreign_workspace = dest.get("workspaceID").is_some();
            let destination = (!foreign_workspace)
                .then(|| dest["directory"].as_str().map(str::to_owned))
                .flatten();
            return FrameClass::SessionMoved {
                workspace: workspace.to_owned(),
                session: session.to_owned(),
                destination,
                foreign_workspace,
            };
        }
        if value["event"]["type"] == "session.deleted"
            && let Some(session) = value["event"]["data"]["sessionID"].as_str()
            && crate::history::valid_id(session)
        {
            return FrameClass::SessionDeleted {
                workspace: workspace.to_owned(),
                session: session.to_owned(),
            };
        }
        if value["event"]["type"]
            .as_str()
            .is_some_and(super::sessions::is_history_mutation)
            && let Some(session) = value["event"]["data"]["sessionID"].as_str()
            && crate::history::valid_id(session)
        {
            return FrameClass::HistoryChanged {
                workspace: workspace.into(),
                session: session.into(),
            };
        }
    }
    FrameClass::None
}

struct StreamEntry {
    stream: Arc<SharedStream>,
    active: bool,
}

const MAX_TRACKED_LOCATIONS: usize = 1024;

#[derive(Default)]
struct LocationRevisions {
    workspace: HashMap<String, u64>,
    session: HashMap<(String, String), u64>,
    history: HashMap<(String, String), u64>,
    history_overflow: u64,
    placement_workspace: HashMap<String, u64>,
    placement_gap: u64,
    overflow: u64,
    upstream_unhealthy: HashSet<String>,
    upstream_verified_healthy: HashSet<String>,
    overflow_unhealthy: bool,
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
    pub(crate) fn subscribe_fence(&self) -> crate::Receiver<()> {
        self.fence_watch.subscribe()
    }

    pub(crate) fn notify_fence(&self) {
        self.fence_watch.notify();
    }

    pub(crate) fn watch_window(&self, workspace: &str, session: &str) -> crate::Receiver<()> {
        let (send, receive) = crate::bounded(1);
        let mut watches = self.window_watches.lock().unwrap();
        watches.retain(|(_, _, watch)| !watch.is_closed());
        watches.push((workspace.to_owned(), session.to_owned(), send));
        receive
    }

    pub(crate) fn watch_live_window(&self, backend: &Backend) -> Option<crate::Receiver<()>> {
        let streams = self.streams.lock().unwrap();
        let entry = streams.get(&backend.base).filter(|entry| entry.active)?;
        let inner = entry.stream.inner.lock().unwrap();
        if inner.phase != Phase::Open
            || !inner.replays.contains_key(&backend.workspace)
            || !self.workspace_upstream_healthy(&backend.workspace)
        {
            return None;
        }
        Some(self.watch_window(&backend.workspace, &backend.session))
    }

    #[cfg(all(test, not(target_arch = "wasm32")))]
    fn note_window_change(&self, data: &str) {
        self.note_window_change_routed(data, route_instance_event("message", data).as_ref());
    }

    fn note_window_change_routed(&self, data: &str, route: Option<&InstanceEventRoute<'_>>) {
        let mut watches = self.window_watches.lock().unwrap();
        watches.retain(|(_, _, watch)| !watch.is_closed());
        if watches.is_empty() {
            return;
        }
        if let Some(route) = route {
            if matches!(
                route.native_kind.as_deref(),
                Some(
                    "session.renamed"
                        | "session.archived"
                        | "session.unarchived"
                        | "session.usage.updated"
                        | "session.permissions"
                        | "session.model.selected"
                        | "session.agent.selected"
                )
            ) {
                return;
            }
            let is_connected = route.native_kind.as_deref() == Some("server.connected");
            watches.retain(|(workspace, session, watch)| {
                !watch.is_closed()
                    && !(route.workspace.as_deref() == Some(workspace.as_str())
                        && (is_connected || route.session.as_deref() == Some(session.as_str())))
            });
            return;
        }
        if !data.contains("\"session.")
            && !data.contains("\"server.connected\"")
            && !data.contains("\"message.")
            && !data.contains("\\u")
        {
            return;
        }
        if !watches.iter().any(|(_, session, _)| data.contains(session))
            && !data.contains("\"server.connected\"")
            && !data.contains("\\u")
        {
            return;
        }
        let Ok(value) = serde_json::from_str::<serde_json::Value>(data) else {
            return;
        };
        let native = &value["event"];
        if value["type"] != "instance.event"
            || matches!(
                native["type"].as_str(),
                Some(
                    "session.renamed"
                        | "session.archived"
                        | "session.unarchived"
                        | "session.usage.updated"
                        | "session.permissions"
                        | "session.model.selected"
                        | "session.agent.selected"
                )
            )
        {
            return;
        }
        watches.retain(|(workspace, session, watch)| {
            !watch.is_closed()
                && !(value["instanceId"] == workspace.as_str()
                    && (native["type"] == "server.connected"
                        || native["data"]["sessionID"] == session.as_str()))
        });
    }

    fn note_history_gap(&self) {
        let mut rev = self.location_revisions.lock().unwrap();
        // A skipped frame can carry a session move as well as a history change.
        rev.overflow = rev.overflow.wrapping_add(1);
        rev.placement_gap = rev.placement_gap.wrapping_add(1);
        drop(rev);
        self.window_watches.lock().unwrap().clear();
        self.fence_watch.notify();
    }

    fn note_history_change(&self, workspace: &str, session: &str) {
        let mut rev = self.location_revisions.lock().unwrap();
        let key = (workspace.to_owned(), session.to_owned());
        if let Some(mark) = rev.history.get_mut(&key) {
            *mark = mark.wrapping_add(1);
        } else if rev.history.len() < MAX_TRACKED_LOCATIONS {
            rev.history.insert(key, 1);
        } else {
            rev.history_overflow = rev.history_overflow.wrapping_add(1);
        }
        drop(rev);
        self.revoke_windows(workspace, Some(session));
    }

    fn revoke_windows(&self, workspace: &str, session: Option<&str>) {
        self.window_watches
            .lock()
            .unwrap()
            .retain(|(ws, id, _)| ws != workspace || session.is_some_and(|session| id != session));
        self.fence_watch.notify();
    }

    pub(crate) fn history_revision(&self, workspace: &str, session: &str) -> u64 {
        let rev = self.location_revisions.lock().unwrap();
        rev.history_overflow.wrapping_add(
            rev.history
                .get(&(workspace.into(), session.into()))
                .copied()
                .unwrap_or(0),
        )
    }

    pub(crate) fn placement_revision(&self, workspace: &str, session: &str) -> u64 {
        let rev = self.location_revisions.lock().unwrap();
        rev.placement_gap
            .wrapping_add(rev.placement_workspace.get(workspace).copied().unwrap_or(0))
            .wrapping_add(
                rev.session
                    .get(&(workspace.into(), session.into()))
                    .copied()
                    .unwrap_or(0),
            )
    }

    fn bump_workspace_placement(rev: &mut LocationRevisions, workspace: &str) {
        if let Some(entry) = rev.placement_workspace.get_mut(workspace) {
            *entry = entry.wrapping_add(1);
        } else if rev.placement_workspace.len() < MAX_TRACKED_LOCATIONS {
            rev.placement_workspace.insert(workspace.into(), 1);
        } else {
            rev.placement_gap = rev.placement_gap.wrapping_add(1);
        }
    }

    fn bump_workspace_revision(rev: &mut LocationRevisions, workspace: &str) {
        if let Some(entry) = rev.workspace.get_mut(workspace) {
            *entry = entry.wrapping_add(1);
        } else if rev.workspace.len() < MAX_TRACKED_LOCATIONS {
            rev.workspace.insert(workspace.to_owned(), 1);
        } else {
            rev.overflow = rev.overflow.wrapping_add(1);
        }
    }

    pub(crate) fn note_workspace_location_change(&self, workspace: &str) {
        let mut rev = self.location_revisions.lock().unwrap();
        Self::bump_workspace_revision(&mut rev, workspace);
        Self::bump_workspace_placement(&mut rev, workspace);
        drop(rev);
        self.revoke_windows(workspace, None);
    }

    pub(crate) fn note_workspace_stopped(&self, workspace: &str) {
        let mut rev = self.location_revisions.lock().unwrap();
        Self::bump_workspace_revision(&mut rev, workspace);
        Self::bump_workspace_placement(&mut rev, workspace);
        rev.upstream_unhealthy.remove(workspace);
        rev.upstream_verified_healthy.remove(workspace);
        drop(rev);
        self.revoke_windows(workspace, None);
    }

    pub(crate) fn note_workspace_upstream_status(&self, workspace: &str, connected: bool) {
        let mut rev = self.location_revisions.lock().unwrap();
        Self::bump_workspace_revision(&mut rev, workspace);
        if connected {
            rev.upstream_unhealthy.remove(workspace);
            if rev.overflow_unhealthy {
                if rev.upstream_verified_healthy.len() >= MAX_TRACKED_LOCATIONS
                    && !rev.upstream_verified_healthy.contains(workspace)
                {
                    rev.upstream_verified_healthy.clear();
                }
                rev.upstream_verified_healthy.insert(workspace.to_owned());
            }
        } else {
            Self::bump_workspace_placement(&mut rev, workspace);
            rev.upstream_verified_healthy.remove(workspace);
            if rev.upstream_unhealthy.len() < MAX_TRACKED_LOCATIONS {
                rev.upstream_unhealthy.insert(workspace.to_owned());
            } else if !rev.upstream_unhealthy.contains(workspace) {
                rev.overflow_unhealthy = true;
            }
            drop(rev);
            self.revoke_windows(workspace, None);
        }
    }

    fn workspace_healthy_locked(rev: &LocationRevisions, workspace: &str) -> bool {
        if rev.upstream_unhealthy.contains(workspace) {
            return false;
        }
        if rev.overflow_unhealthy {
            return rev.upstream_verified_healthy.contains(workspace);
        }
        true
    }

    fn location_revision_locked(
        rev: &LocationRevisions,
        workspace: &str,
        session: Option<&str>,
    ) -> u64 {
        let ws = rev.workspace.get(workspace).copied().unwrap_or(0);
        let ses = session
            .and_then(|s| {
                rev.session
                    .get(&(workspace.to_owned(), s.to_owned()))
                    .copied()
            })
            .unwrap_or(0);
        rev.overflow.wrapping_add(ws).wrapping_add(ses)
    }

    pub(crate) fn workspace_upstream_healthy(&self, workspace: &str) -> bool {
        let rev = self.location_revisions.lock().unwrap();
        Self::workspace_healthy_locked(&rev, workspace)
    }

    pub(crate) fn note_session_location_change(&self, workspace: &str, session: &str) {
        if session.is_empty() {
            self.note_workspace_location_change(workspace);
            return;
        }
        let mut rev = self.location_revisions.lock().unwrap();
        let key = (workspace.to_owned(), session.to_owned());
        if let Some(entry) = rev.session.get_mut(&key) {
            *entry = entry.wrapping_add(1);
        } else if rev.session.len() < MAX_TRACKED_LOCATIONS {
            rev.session.insert(key, 1);
        } else {
            rev.overflow = rev.overflow.wrapping_add(1);
            rev.placement_gap = rev.placement_gap.wrapping_add(1);
        }
        drop(rev);
        self.revoke_windows(workspace, Some(session));
    }

    pub(crate) fn location_revision(&self, workspace: &str, session: Option<&str>) -> u64 {
        let rev = self.location_revisions.lock().unwrap();
        Self::location_revision_locked(&rev, workspace, session)
    }

    pub(crate) fn location_state(&self, workspace: &str, session: Option<&str>) -> (u64, bool) {
        let rev = self.location_revisions.lock().unwrap();
        (
            Self::location_revision_locked(&rev, workspace, session),
            Self::workspace_healthy_locked(&rev, workspace),
        )
    }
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
