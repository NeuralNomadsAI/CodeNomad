//! Shared physical SSE stream state, chunk guards, and frame broadcast.

use super::{
    Hub,
    classify::{FrameClass, classify_frame_routed, route_instance_event},
    subscriber::{Subscriber, SubscriberScope, TerminalScope},
};
use crate::{Receiver, Sender};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, atomic::Ordering::SeqCst},
};

pub(super) const MAX_REPLAY_STATUSES: usize = 256;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Phase {
    Connecting,
    Open,
    // Finish classifying the received chunk without accepting another subscriber.
    Refused,
    Closing,
    Closed,
}

pub(super) struct StreamInner {
    pub(super) phase: Phase,
    pub(super) subscribers: Vec<Arc<Subscriber>>,
    pub(super) replays: HashMap<String, Arc<(String, String)>>,
    pub(super) replays_overflowed: bool,
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) chunk_active: bool,
    pub(super) stop: Option<Sender<()>>,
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

pub(in crate::stream) struct SharedStream {
    pub(super) base: String,
    pub(super) inner: Mutex<StreamInner>,
    pub(super) done: Receiver<()>,
}

#[cfg(not(target_arch = "wasm32"))]
pub(in crate::stream) struct ChunkGuard<'a> {
    shared: Option<&'a SharedStream>,
}

#[cfg(not(target_arch = "wasm32"))]
impl ChunkGuard<'_> {
    pub(in crate::stream) fn finish(mut self) {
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
    pub(in crate::stream) fn abort_read(&self, auth_expired: bool) {
        let mut inner = self.inner.lock().unwrap();
        if auth_expired {
            inner.refuse_auth();
        }
        inner.stop.take();
    }

    pub(in crate::stream) fn mark_open(&self) -> bool {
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
    pub(in crate::stream) fn begin_chunk(&self) -> ChunkGuard<'_> {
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

    pub(in crate::stream) fn broadcast_frame(&self, hub: &Hub, kind: String, data: String) {
        let frame = Arc::new((kind, data));
        let route = route_instance_event(&frame.0, &frame.1);
        let class = classify_frame_routed(&frame.0, &frame.1, route.as_ref());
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
                hub.note_undo_event_routed(&frame.1, route.as_ref());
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
                let mark = sub.note_inbox_frame_routed(&frame.0, &frame.1, route.as_ref());
                let kept = sub.try_push_frame(frame.clone(), terminal_scope_change, mark);
                if !kept {
                    sub.signal_closed(&mut wakes, &mut callbacks);
                    sub.close_overflow();
                    return false;
                }
                if notify_quota
                    && let Some(quota) = &sub.quota
                    && quota.frame_quiet_routed(
                        &frame.1,
                        route.as_ref().map(|r| {
                            (
                                r.workspace.as_deref(),
                                r.native_kind.as_deref(),
                                r.session.as_deref(),
                            )
                        }),
                    )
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

    pub(in crate::stream) fn broadcast_skipped(&self, hub: &Hub) {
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
    pub(in crate::stream) fn begin_close(&self, hub: &Hub) {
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

    pub(in crate::stream) fn finish(&self, hub: &Hub, auth_expired: bool) {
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
