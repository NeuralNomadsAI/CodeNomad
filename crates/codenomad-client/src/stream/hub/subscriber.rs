//! Per-subscriber queue, scope filtering, guard hooks, and terminal signals.

use super::super::limits::FRAME_LIMIT;
use super::{HubItem, classify::InstanceEventRoute};
use crate::{Receiver, Sender, bounded, http::StreamDropGuard};
use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering::SeqCst},
    },
};

pub(super) const MAX_SUBSCRIBER_FRAMES: usize = 4096;
const MAX_SUBSCRIBER_BYTES: usize = 2 * FRAME_LIMIT;

#[derive(Clone, Default)]
pub(super) enum SubscriberScope {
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

pub(super) enum TerminalScope {
    Session,
    Workspace,
}

#[derive(Default)]
pub(super) struct SubQueue {
    items: VecDeque<(HubItem, u64)>,
    bytes: usize,
    pub(super) closed: bool,
    pending_terminal: Option<(TerminalScope, Arc<(String, String)>, u64)>,
}

impl SubQueue {
    fn max_items(&self) -> usize {
        MAX_SUBSCRIBER_FRAMES
            + usize::from(matches!(self.items.front(), Some((HubItem::Opened, _))))
    }
}

pub(super) struct GuardHook {
    pub(super) http: crate::http::Http,
    pub(super) guard: Arc<StreamDropGuard>,
    pub(super) count_open_stream: bool,
}

impl GuardHook {
    pub(super) fn mark_open(&self) {
        self.guard.try_mark_open(&self.http, self.count_open_stream);
    }

    pub(super) fn revoke(&self, record_drop: bool) {
        self.guard
            .close_and_revoke(&self.http, self.count_open_stream, record_drop);
    }
}

#[derive(Default)]
pub(super) struct SubscriberSignals {
    pub(super) conversation: Option<(String, String)>,
    pub(super) session_directory: Option<String>,
    pub(super) closed: Option<Sender<()>>,
    pub(super) auth_expired: Arc<AtomicBool>,
    pub(super) placement: Option<Arc<super::super::PlacementSignal>>,
    pub(super) inbox: Option<crate::inbox::InboxWire>,
    pub(super) session_deleted: Option<super::super::SessionDeletedHook>,
    pub(super) history_revision: Option<Arc<std::sync::atomic::AtomicU64>>,
    pub(super) upstream: Option<Arc<std::sync::atomic::AtomicBool>>,
    pub(super) disconnect_mark: Option<Arc<std::sync::atomic::AtomicU64>>,
    pub(super) fence_watch: Option<Arc<super::super::FenceWatch>>,
}

pub(super) struct Subscriber {
    pub(super) id: u64,
    pub(super) queue: Mutex<SubQueue>,
    wake_tx: Sender<()>,
    wake_rx: Receiver<()>,
    pub(super) quota: Option<crate::provider_usage::Ingress>,
    pub(super) guard_hook: Option<GuardHook>,
    pub(super) signals: SubscriberSignals,
    pub(super) scope: SubscriberScope,
}

impl Subscriber {
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(super) fn new(
        id: u64,
        quota: Option<crate::provider_usage::Ingress>,
        guard_hook: Option<GuardHook>,
    ) -> Arc<Self> {
        Self::with_signals(id, quota, guard_hook, SubscriberSignals::default())
    }

    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(super) fn with_signals(
        id: u64,
        quota: Option<crate::provider_usage::Ingress>,
        guard_hook: Option<GuardHook>,
        signals: SubscriberSignals,
    ) -> Arc<Self> {
        Self::with_scope(id, quota, guard_hook, signals, SubscriberScope::All)
    }

    pub(super) fn with_scope(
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

    pub(super) fn skips_frame(&self, route: Option<&InstanceEventRoute<'_>>) -> bool {
        let Some(route) = route else {
            return false;
        };
        match &self.scope {
            SubscriberScope::All => false,
            SubscriberScope::Preferences => true,
            SubscriberScope::Catalogue => route.is_streaming_delta,
            SubscriberScope::Workspace(ws) => {
                route.is_streaming_delta
                    || route
                        .workspace
                        .as_deref()
                        .is_some_and(|event_ws| event_ws != ws.as_str())
            }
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

    pub(super) fn matches_conversation(&self, workspace: &str, session: &str) -> bool {
        self.signals
            .conversation
            .as_ref()
            .is_some_and(|(w, s)| w == workspace && s == session)
    }

    pub(super) fn matches_session_moved_away(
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

    pub(super) fn signal_closed(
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

    pub(super) fn signal_placement(&self, scope: TerminalScope, callbacks: &mut Vec<crate::Wake>) {
        callbacks.extend(self.invalidate_inbox_quiet());
        if let Some(placement) = &self.signals.placement {
            if matches!(scope, TerminalScope::Workspace) {
                placement.workspace_stopped.store(true, SeqCst);
            }
            placement.cancel.close();
        }
    }

    pub(super) fn take_session_deleted_hook(&self) -> Option<Arc<dyn Fn() + Send + Sync>> {
        let hook = self.signals.session_deleted.as_ref()?;
        (!hook.1.swap(true, SeqCst)).then(|| hook.0.clone())
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn begin_inbox_chunk(&self) {
        if let Some(inbox) = &self.signals.inbox {
            inbox.begin_chunk();
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn end_inbox_chunk_quiet(&self, clean: bool) -> Option<crate::Wake> {
        self.signals
            .inbox
            .as_ref()
            .and_then(|inbox| inbox.end_chunk_quiet(clean))
    }

    pub(super) fn note_inbox_frame_routed(
        &self,
        kind: &str,
        data: &str,
        route: Option<&InstanceEventRoute<'_>>,
    ) -> u64 {
        if kind != "codenomad.client.ping"
            && let Some((workspace, session)) = &self.signals.conversation
            && let Some(inbox) = &self.signals.inbox
        {
            super::super::sessions::note_inbox_frame_routed(
                workspace,
                session,
                self.signals.session_directory.as_deref(),
                inbox,
                self.signals.history_revision.as_deref(),
                self.signals.upstream.as_deref(),
                self.signals.disconnect_mark.as_deref(),
                self.signals.fence_watch.as_deref(),
                route,
                data,
            )
        } else {
            0
        }
    }

    pub(super) fn note_inbox_skipped(&self) -> u64 {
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

    pub(super) fn seed_opened(
        &self,
        replays: &[Arc<(String, String)>],
        force_skipped: bool,
    ) -> bool {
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
            let mark = self.note_inbox_frame_routed(&frame.0, &frame.1, None);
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

    pub(super) fn push_opened(&self) {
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
    pub(super) fn try_push_frame(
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

    pub(super) fn close_overflow(&self) {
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

    pub(super) fn push_skipped(&self, mark: u64) {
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

    pub(super) fn push_closed(&self) {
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
    pub(super) fn pop(&self) -> Option<HubItem> {
        self.pop_marked().map(|(item, _)| item)
    }

    pub(super) fn pop_marked(&self) -> Option<(HubItem, u64)> {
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
    pub(super) async fn recv(&self) -> HubItem {
        self.recv_marked().await.0
    }

    pub(super) async fn recv_marked(&self) -> (HubItem, u64) {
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
