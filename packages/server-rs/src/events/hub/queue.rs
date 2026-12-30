use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering::Relaxed},
    },
};

use serde_json::{Value, json};

use super::{
    BACKLOG, CHANGES, FOLD_BYTES, RETAINED_BYTES, SUBSCRIBER_BYTES,
    frame::{Fold, FoldSource, Frame, json_string_content_len},
};

pub(super) struct Item {
    pub(super) frame: Arc<Frame>,
    /// This subscriber's fold of several frames, serialized when sent.
    pub(super) folded: Option<Value>,
    pub(super) bytes: usize,
    /// The resync of this workspace is delivered once this item is sent.
    pub(super) settles: Option<String>,
}

#[derive(Default)]
pub(super) struct Queue {
    pub(super) items: VecDeque<Item>,
    pub(super) bytes: usize,
    /// Absolute index of `items[0]`; `tails` holds absolute indices.
    pub(super) base: u64,
    pub(super) tails: HashMap<Arc<str>, u64>,
    pub(super) owed: HashSet<String>,
    pub(super) closing: bool,
}

impl Item {
    pub(super) fn new(frame: Arc<Frame>) -> Self {
        Item { bytes: frame.text.len(), frame, folded: None, settles: None }
    }
}

impl Queue {
    pub(super) fn push(&mut self, item: Item, retained: &AtomicUsize) {
        let at = self.base + self.items.len() as u64;
        match &item.frame.scope {
            Some(scope) => {
                if let Some(slot) = self.tails.get_mut(scope) {
                    *slot = at;
                } else {
                    self.tails.insert(Arc::clone(scope), at);
                }
            }
            None => self.tails.clear(),
        }
        self.bytes += item.bytes;
        retained.fetch_add(item.bytes, Relaxed);
        self.items.push_back(item);
    }

    /// Folds `frame` into the latest queued frame of its scope when that one has the same fold key.
    pub(super) fn fold(&mut self, frame: &Arc<Frame>, source: &FoldSource<'_>, retained: &AtomicUsize) -> bool {
        let (Some(scope), Some((key, how))) = (&frame.scope, &frame.fold) else { return false };
        let Some(item) =
            self.tails.get(scope).and_then(|at| at.checked_sub(self.base)).and_then(|i| self.items.get_mut(i as usize))
        else {
            return false;
        };
        if item.frame.fold.as_ref().map(|f| &f.0) != Some(key) {
            return false;
        }
        let before = item.bytes;
        match *how {
            Fold::Replace => *item = Item::new(frame.clone()),
            Fold::Append(field) => {
                let Some(next) = source.append_delta(field) else { return false };
                if item.bytes + frame.text.len() > FOLD_BYTES {
                    return false;
                }
                let was_unfolded = item.folded.is_none();
                let folded =
                    item.folded.get_or_insert_with(|| serde_json::from_str(&item.frame.text).unwrap_or_default());
                let Some(Value::String(text)) =
                    folded.get_mut("event").and_then(|e| e.get_mut("data")).and_then(|d| d.get_mut(field))
                else {
                    return false;
                };
                text.push_str(next);
                if was_unfolded {
                    let bytes = item.frame.text.len() + folded.to_string().len();
                    if bytes > FOLD_BYTES {
                        item.folded = None;
                        return false;
                    }
                    item.bytes = bytes;
                } else {
                    item.bytes += json_string_content_len(next);
                }
            }
            Fold::Changes => {
                let Some(next) = source.changes() else { return false };
                let folded =
                    item.folded.get_or_insert_with(|| serde_json::from_str(&item.frame.text).unwrap_or_default());
                let Some(changes) = folded["changes"].as_array_mut() else { return false };
                for change in next {
                    if !changes.contains(change) {
                        changes.push(change.clone());
                    }
                }
                if changes.len() > CHANGES {
                    let mut dirs = Vec::<Value>::new();
                    for change in changes.iter() {
                        let whole = json!({"directory": change["directory"], "path": "."});
                        if !dirs.contains(&whole) {
                            dirs.push(whole);
                        }
                    }
                    *changes = dirs;
                }
                item.bytes = item.frame.text.len() + folded.to_string().len();
            }
        }
        self.bytes = self.bytes + item.bytes - before;
        retained.fetch_add(item.bytes, Relaxed);
        retained.fetch_sub(before, Relaxed);
        true
    }

    /// One legal large frame may pass even when it exceeds the subscriber's backlog limit.
    pub(super) fn over(&self) -> bool {
        self.bytes > SUBSCRIBER_BYTES
            && self.bytes - self.items.iter().map(|i| i.bytes).max().unwrap_or(0) > SUBSCRIBER_BYTES
    }

    /// Drops the native frames of the workspace holding the most bytes, owing it a resync,
    /// until the backlog fits; what still overflows is replaced by a global resync.
    pub(super) fn shed(&mut self, statuses: &HashMap<String, (u64, Arc<Frame>)>, retained: &AtomicUsize, shared: bool) {
        self.tails.clear();
        while self.over() || (shared && retained.load(Relaxed) > RETAINED_BYTES) {
            let mut native = HashMap::<&str, usize>::new();
            for item in &self.items {
                if let Some(ws) = &item.frame.workspace {
                    *native.entry(ws).or_default() += item.bytes;
                }
            }
            let Some(ws) = native.into_iter().max_by_key(|(_, bytes)| *bytes).map(|(ws, _)| ws.to_owned()) else {
                break;
            };
            let mut freed = 0;
            self.items.retain(|i| {
                let keep = i.frame.workspace.as_ref() != Some(&ws);
                if !keep {
                    freed += i.bytes;
                }
                keep
            });
            self.bytes -= freed;
            retained.fetch_sub(freed, Relaxed);
            self.resync(&ws, statuses, retained);
        }
        if self.over() || (shared && retained.load(Relaxed) > RETAINED_BYTES) {
            retained.fetch_sub(std::mem::take(&mut self.bytes), Relaxed);
            self.items.clear();
            self.owed.clear();
            for ws in statuses.keys() {
                self.resync(ws, statuses, retained);
            }
            self.closing = true;
        }
    }

    /// `error` then the workspace's current status: the UI's `ConnectionResyncGate`
    /// re-reads this workspace once it is connected.
    pub(super) fn resync(&mut self, ws: &str, statuses: &HashMap<String, (u64, Arc<Frame>)>, retained: &AtomicUsize) {
        if !self.owed.insert(ws.to_owned()) {
            return;
        }
        let status = statuses.get(ws);
        let error = json!({"type":"instance.eventStatus","instanceId":ws,"status":"error",
            "generation":status.map_or(0, |s| s.0),"reason":BACKLOG});
        let settles = |frame| Item { settles: Some(ws.to_owned()), ..Item::new(frame) };
        match status {
            Some((_, current)) => {
                self.push(Item::new(Arc::new(Frame::new(&error))), retained);
                self.push(settles(current.clone()), retained);
            }
            None => self.push(settles(Arc::new(Frame::new(&error))), retained),
        }
    }
}
