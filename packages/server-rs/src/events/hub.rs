//! Per-subscriber event queues bounded in bytes: a slow subscriber's backlog folds the
//! events that supersede or extend each other, then trades a workspace's native events
//! for the resynchronization the UI runs after an upstream reconnect, never silently.
mod frame;
mod queue;
#[cfg(test)]
mod tests;

use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering::Relaxed},
    },
};

use serde_json::Value;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use self::{
    frame::{FoldSource, Frame, FrameText},
    queue::{Item, Queue},
};
use crate::shared::panic_guard::Lock;

/// Backlog one subscriber may hold, and all subscribers together.
const SUBSCRIBER_BYTES: usize = 4 << 20;
const RETAINED_BYTES: usize = 32 << 20;
const BACKLOG: &str = "Event backlog exceeded";
const FOLD_BYTES: usize = 64 << 10;
/// Folded file changes beyond this collapse to one whole-directory change each.
const CHANGES: usize = 256;

#[derive(Default)]
pub struct Sub {
    queue: Lock<Queue>,
    pub ready: Notify,
    reference_files: bool,
}

pub enum Next {
    Frame(FrameText),
    Empty,
    /// The backlog was replaced by a global resync: the stream ends once it is sent.
    Closed,
}

#[derive(Default)]
pub struct Hub {
    subs: Lock<Vec<Arc<Sub>>>,
    pub(super) routes: Arc<super::bridge::Routes>,
    /// Latest `instance.eventStatus` per workspace, replayed to new subscribers and
    /// closing a resync, as the TS bus does.
    statuses: Lock<HashMap<String, (u64, Arc<Frame>)>>,
    /// Latest set of turns waiting for a quota reset, replayed likewise.
    waits: Lock<Option<Arc<Frame>>>,
    retained: AtomicUsize,
    pub shutdown: CancellationToken,
    pub subscriber_change: Notify,
    /// Cleanups this server committed, for the daemon's event pipeline.
    pub committed: crate::sessions::pruned::Committed,
}

impl Hub {
    #[cfg(test)]
    pub fn subscribe(&self) -> Arc<Sub> {
        self.subscribe_to(false)
    }
    pub fn subscribe_to(&self, reference_files: bool) -> Arc<Sub> {
        let sub = Arc::new(Sub { reference_files, ..Default::default() });
        let mut subs = self.subs.lock().unwrap();
        {
            let mut q = sub.queue.lock().unwrap();
            for (_, frame) in self.statuses.lock().unwrap().values() {
                q.push(Item::new(frame.clone()), &self.retained);
            }
            if let Some(frame) = self.waits.lock().unwrap().as_ref() {
                q.push(Item::new(frame.clone()), &self.retained);
            }
        }
        subs.push(sub.clone());
        self.trim_shared(&subs);
        drop(subs);
        self.subscriber_change.notify_waiters();
        sub
    }

    pub fn unsubscribe(&self, sub: &Arc<Sub>) {
        self.subs.lock().unwrap().retain(|s| !Arc::ptr_eq(s, sub));
        let mut q = sub.queue.lock().unwrap();
        self.retained.fetch_sub(std::mem::take(&mut q.bytes), Relaxed);
        q.items.clear();
        drop(q);
        self.subscriber_change.notify_waiters();
    }

    pub fn has_subscribers(&self) -> bool {
        !self.subs.lock().unwrap().is_empty()
    }

    pub fn publish(&self, value: Value) {
        self.publish_frame(value, None);
    }

    pub fn publish_serialized(&self, value: Value, text: String) {
        self.publish_frame(value, Some(text));
    }

    /// Publishes an `instance.event` envelope without cloning `event`.
    /// When `raw_event` is `Some`, it must be valid, single-line trimmed JSON matching `event`.
    pub fn publish_instance_event(&self, workspace_id: Uuid, event: &Value, raw_event: Option<&str>) {
        if let Some(raw) = raw_event {
            debug_assert!(
                !raw.is_empty()
                    && !raw.as_bytes()[0].is_ascii_whitespace()
                    && !raw.as_bytes()[raw.len() - 1].is_ascii_whitespace()
                    && memchr::memchr2(b'\n', b'\r', raw.as_bytes()).is_none(),
                "raw_event must be valid single-line trimmed JSON matching event"
            );
        }
        let subs = self.subs.lock().unwrap();
        if subs.is_empty() {
            return;
        }
        let mut ws_buf = Uuid::encode_buffer();
        let ws = workspace_id.hyphenated().encode_lower(&mut ws_buf);
        let frame = Arc::new(Frame::new_instance_event(ws, event, raw_event));
        let preprojected = crate::sessions::user_files::is_projected_inbox(event);
        let projected = if subs.iter().any(|sub| sub.reference_files) {
            crate::sessions::user_files::projected_inbox_files(event).map(|files| {
                let mut projected_event = event.clone();
                projected_event["data"]["item"]["payload"]["files"] = files;
                Arc::new(Frame::new_instance_event(ws, &projected_event, None))
            })
        } else {
            None
        };
        self.deliver_to_subs(&subs, &frame, projected.as_ref(), preprojected, FoldSource::InstanceEvent(event));
    }

    fn publish_frame(&self, value: Value, text: Option<String>) {
        let status = value["type"] == "instance.eventStatus";
        let waits = value["type"] == "storage.stateChanged" && value["owner"] == "quotaWaits";
        let subs = self.subs.lock().unwrap();
        if !status && !waits && subs.is_empty() {
            return;
        }
        let frame = Arc::new(Frame::new_with_text(&value, text));
        if waits {
            *self.waits.lock().unwrap() = Some(frame.clone());
        }
        let preprojected =
            value["type"] == "instance.event" && crate::sessions::user_files::is_projected_inbox(&value["event"]);
        let projected = if subs.iter().any(|sub| sub.reference_files) {
            crate::sessions::user_files::projected_event(&value).map(|value| Arc::new(Frame::new(&value)))
        } else {
            None
        };
        if status && let Some(id) = value["instanceId"].as_str() {
            let mut statuses = self.statuses.lock().unwrap();
            let reason = value["reason"].as_str().unwrap_or_default();
            if value["status"] == "disconnected" && matches!(reason, "workspace stopped" | "workspace error") {
                statuses.remove(id);
            } else {
                statuses.insert(id.to_owned(), (value["generation"].as_u64().unwrap_or(0), frame.clone()));
            }
        }
        self.deliver_to_subs(&subs, &frame, projected.as_ref(), preprojected, FoldSource::Envelope(&value));
    }

    fn deliver_to_subs(
        &self,
        subs: &[Arc<Sub>],
        frame: &Arc<Frame>,
        projected: Option<&Arc<Frame>>,
        preprojected: bool,
        source: FoldSource<'_>,
    ) {
        for sub in subs.iter() {
            let frame = if sub.reference_files { projected.unwrap_or(frame) } else { frame };
            let mut q = sub.queue.lock().unwrap();
            if q.closing {
                continue;
            }
            if preprojected && !sub.reference_files {
                if let Some(workspace) = frame.workspace.as_deref() {
                    q.resync(workspace, &self.statuses.lock().unwrap(), &self.retained);
                }
                q.closing = true;
                sub.ready.notify_one();
                continue;
            }
            if !q.fold(frame, &source, &self.retained) {
                q.push(Item::new(frame.clone()), &self.retained);
            }
            if q.over() {
                q.shed(&self.statuses.lock().unwrap(), &self.retained, false);
            }
            drop(q);
            sub.ready.notify_one();
        }
        self.trim_shared(subs);
    }

    fn trim_shared(&self, subs: &[Arc<Sub>]) {
        while self.retained.load(Relaxed) > RETAINED_BYTES {
            let worst = subs
                .iter()
                .filter_map(|sub| {
                    let q = sub.queue.lock().unwrap();
                    (!q.closing && q.bytes > 0).then_some((q.bytes, sub))
                })
                .max_by_key(|(bytes, _)| *bytes);
            let Some((_, sub)) = worst else { break };
            sub.queue.lock().unwrap().shed(&self.statuses.lock().unwrap(), &self.retained, true);
            sub.ready.notify_one();
        }
    }

    pub fn pop(&self, sub: &Sub) -> Next {
        let mut q = sub.queue.lock().unwrap();
        let Some(item) = q.items.pop_front() else { return if q.closing { Next::Closed } else { Next::Empty } };
        if let Some(scope) = &item.frame.scope
            && q.tails.get(scope) == Some(&q.base)
        {
            q.tails.remove(scope);
        }
        q.base += 1;
        q.bytes -= item.bytes;
        self.retained.fetch_sub(item.bytes, Relaxed);
        if let Some(ws) = &item.settles {
            q.owed.remove(ws);
        }
        if q.items.is_empty() {
            q.tails.clear();
        }
        Next::Frame(
            item.folded
                .map_or_else(|| FrameText::from(Arc::clone(&item.frame.text)), |v| FrameText::from(v.to_string())),
        )
    }
}
