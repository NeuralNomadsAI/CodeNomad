//! Bounded in-memory snapshot store with per-plugin and total byte LRU eviction.

use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

use serde_json::Value;

use super::super::{Failure, INVALID, LIMIT};

pub(super) const MAX_SNAPSHOT_BYTES: usize = 256 * 1024;
pub(super) const MAX_SESSIONS_PER_PLUGIN: usize = 64;
pub(super) const MAX_PLUGINS: usize = 64;
const MAX_TOTAL_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone, Debug)]
pub(super) struct Snapshot {
    bytes: Arc<[u8]>,
    pub(super) revision: u64,
    pub(super) updated_at: u64,
}

impl Snapshot {
    pub(super) fn to_value(&self) -> Value {
        serde_json::from_slice(&self.bytes).unwrap_or(Value::Null)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Scope {
    Global,
    Session(String),
}

impl Scope {
    pub(super) fn label(&self) -> &'static str {
        match self {
            Self::Global => "global",
            Self::Session(_) => "session",
        }
    }
}

fn touch(order: &mut VecDeque<String>, key: &str) {
    let existing = order.iter().position(|item| item == key).and_then(|index| order.remove(index));
    order.push_back(existing.unwrap_or_else(|| key.to_owned()));
}

#[derive(Default)]
struct PluginSlot {
    global: Option<Snapshot>,
    sessions: HashMap<String, Snapshot>,
    session_order: VecDeque<String>,
}

impl PluginSlot {
    fn is_empty(&self) -> bool {
        self.global.is_none() && self.sessions.is_empty()
    }

    fn total_bytes(&self) -> usize {
        self.global.as_ref().map_or(0, |s| s.bytes.len()) + self.sessions.values().map(|s| s.bytes.len()).sum::<usize>()
    }

    fn touch_session(&mut self, session_id: &str) -> usize {
        touch(&mut self.session_order, session_id);
        let mut freed = 0usize;
        while self.session_order.len() > MAX_SESSIONS_PER_PLUGIN {
            if let Some(evicted) = self.session_order.pop_front()
                && let Some(old) = self.sessions.remove(&evicted)
            {
                freed = freed.saturating_add(old.bytes.len());
            }
        }
        freed
    }
}

#[derive(Default)]
struct StoreInner {
    revision: u64,
    total_bytes: usize,
    plugins: HashMap<String, PluginSlot>,
    plugin_order: VecDeque<String>,
}

/// Bounded in-memory store for snapshots pushed by OpenCode plugins for their right-panel scripts.
/// Payloads are stored as compact serialized JSON bytes under a strict total memory cap.
#[derive(Default)]
pub struct PluginDataStore {
    inner: Mutex<StoreInner>,
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

impl PluginDataStore {
    pub(super) fn put(&self, plugin_key: &str, scope: &Scope, data: Value) -> Result<(u64, u64), Failure> {
        let encoded: Option<Arc<[u8]>> = if data.is_null() {
            None
        } else {
            let bytes = serde_json::to_vec(&data).map_err(|_| INVALID)?;
            if bytes.len() > MAX_SNAPSHOT_BYTES {
                return Err(LIMIT);
            }
            Some(Arc::from(bytes))
        };
        let mut inner = self.inner.lock().unwrap();
        let updated_at = now_ms();
        inner.revision = inner.revision.saturating_add(1);
        let revision = inner.revision;

        let Some(bytes) = encoded else {
            // Clearing a key never allocates a slot or evicts live plugins, and prunes emptied slots.
            let mut emptied = false;
            let mut freed = 0usize;
            if let Some(slot) = inner.plugins.get_mut(plugin_key) {
                match scope {
                    Scope::Global => {
                        if let Some(old) = slot.global.take() {
                            freed = old.bytes.len();
                        }
                    }
                    Scope::Session(sid) => {
                        if let Some(old) = slot.sessions.remove(sid) {
                            freed = old.bytes.len();
                        }
                        slot.session_order.retain(|existing| existing != sid);
                    }
                }
                emptied = slot.is_empty();
            }
            inner.total_bytes = inner.total_bytes.saturating_sub(freed);
            if emptied {
                inner.plugins.remove(plugin_key);
                inner.plugin_order.retain(|existing| existing != plugin_key);
            }
            return Ok((revision, updated_at));
        };

        let added_len = bytes.len();
        touch(&mut inner.plugin_order, plugin_key);
        while inner.plugin_order.len() > MAX_PLUGINS {
            if let Some(evicted) = inner.plugin_order.pop_front()
                && let Some(slot) = inner.plugins.remove(&evicted)
            {
                inner.total_bytes = inner.total_bytes.saturating_sub(slot.total_bytes());
            }
        }

        let snap = Snapshot { bytes, revision, updated_at };
        let freed = {
            let slot = inner.plugins.entry(plugin_key.to_owned()).or_default();
            match scope {
                Scope::Global => slot.global.replace(snap).map_or(0, |old| old.bytes.len()),
                Scope::Session(sid) => {
                    let replaced = slot.sessions.insert(sid.clone(), snap).map_or(0, |old| old.bytes.len());
                    replaced.saturating_add(slot.touch_session(sid))
                }
            }
        };
        inner.total_bytes = inner.total_bytes.saturating_sub(freed).saturating_add(added_len);

        // Enforce total heap budget across all stored snapshots by evicting LRU plugins first,
        // then oldest sessions of the current plugin if needed.
        while inner.total_bytes > MAX_TOTAL_BYTES {
            if inner.plugin_order.len() > 1
                && let Some(evicted) = inner.plugin_order.pop_front()
                && let Some(slot) = inner.plugins.remove(&evicted)
            {
                inner.total_bytes = inner.total_bytes.saturating_sub(slot.total_bytes());
                continue;
            }
            let keep_sid = match scope {
                Scope::Session(sid) => Some(sid.as_str()),
                Scope::Global => None,
            };
            let mut evicted_any = false;
            if let Some(slot) = inner.plugins.get_mut(plugin_key)
                && let Some(pos) = slot.session_order.iter().position(|sid| Some(sid.as_str()) != keep_sid)
                && let Some(oldest_sid) = slot.session_order.remove(pos)
                && let Some(old) = slot.sessions.remove(&oldest_sid)
            {
                inner.total_bytes = inner.total_bytes.saturating_sub(old.bytes.len());
                evicted_any = true;
            }
            if !evicted_any {
                break;
            }
        }
        Ok((revision, updated_at))
    }

    pub(super) fn get(&self, plugin_key: &str, scope: &Scope) -> Option<Snapshot> {
        let mut inner = self.inner.lock().unwrap();
        let slot = inner.plugins.get_mut(plugin_key)?;
        let snapshot = match scope {
            Scope::Global => slot.global.clone()?,
            Scope::Session(sid) => {
                let snapshot = slot.sessions.get(sid)?.clone();
                touch(&mut slot.session_order, sid);
                snapshot
            }
        };
        touch(&mut inner.plugin_order, plugin_key);
        Some(snapshot)
    }

    pub(in crate::extensions) fn clear(&self, keys: &[&str]) {
        let mut inner = self.inner.lock().unwrap();
        for key in keys {
            if let Some(slot) = inner.plugins.remove(*key) {
                inner.total_bytes = inner.total_bytes.saturating_sub(slot.total_bytes());
            }
            inner.plugin_order.retain(|existing| existing != key);
        }
    }
}
