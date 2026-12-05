//! Cross-request display-only cache for Mission activity observations
//! (reference `MissionActivityCache` in `missions/activity-cache.ts`).
//! Keeps bounded family trees (60 s TTL), deleted session IDs, and pending-request
//! session ancestry keyed by live OpenCode `Endpoint` (`Weak<Endpoint>`), so a new
//! connection starts empty and dropped endpoints are reclaimed automatically.
//! Never authority.
use super::native::{Session, Tree, same};
use crate::opencode::Endpoint;
use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex, OnceLock, Weak},
    time::Duration,
};
use tokio::time::Instant;

/// A kept family tree is read again after this long, whatever the events say.
pub const FAMILY_TREE_TTL: Duration = Duration::from_secs(60);
const MAX_TREES: usize = 512;
const MAX_MISSING: usize = 4096;
const MAX_ENDPOINTS: usize = 16;

/// Native events that can change a family's membership, parents, locations or titles.
/// Ordinary `session.updated` ticks do not alter parent/child topology and must not
/// flush every mission's cached tree on every model turn.
fn is_structure_event(kind: &str) -> bool {
    matches!(
        kind,
        "session.created" | "session.forked" | "session.moved" | "session.deleted" | "session.archived" | "session.renamed"
    )
}

struct BoundedMap<V> {
    cap: usize,
    seq: u64,
    entries: HashMap<String, (u64, V)>,
    order: VecDeque<(u64, String)>,
}

impl<V> BoundedMap<V> {
    fn new(cap: usize) -> Self {
        Self { cap, seq: 0, entries: HashMap::new(), order: VecDeque::new() }
    }

    fn get(&self, key: &str) -> Option<&V> {
        self.entries.get(key).map(|(_, v)| v)
    }

    fn remove(&mut self, key: &str) {
        self.entries.remove(key);
    }

    fn insert(&mut self, key: String, value: V) {
        self.entries.remove(&key);
        while self.entries.len() >= self.cap {
            let Some((stamp, oldest)) = self.order.pop_front() else {
                self.entries.clear();
                break;
            };
            if self.entries.get(&oldest).is_some_and(|(cur, _)| *cur == stamp) {
                self.entries.remove(&oldest);
            }
        }
        self.seq = self.seq.wrapping_add(1);
        let stamp = self.seq;
        self.entries.insert(key.clone(), (stamp, value));
        self.order.push_back((stamp, key));
        // Compact stale order markers if churn exceeds twice capacity.
        if self.order.len() > self.cap.saturating_mul(2) {
            self.order.retain(|(stamp, k)| self.entries.get(k).is_some_and(|(cur, _)| cur == stamp));
        }
    }
}

struct KeptTree {
    root: Session,
    tree: Tree,
    at: Instant,
    epoch: u64,
}

struct KeptParent {
    parent: Option<String>,
    epoch: u64,
}

struct EndpointCache {
    endpoint: Weak<Endpoint>,
    epoch: u64,
    disconnected: bool,
    trees: BoundedMap<KeptTree>,
    missing: BoundedMap<()>,
    parents: BoundedMap<KeptParent>,
}

impl EndpointCache {
    fn new(endpoint: &Arc<Endpoint>) -> Self {
        Self {
            endpoint: Arc::downgrade(endpoint),
            epoch: 0,
            disconnected: false,
            trees: BoundedMap::new(MAX_TREES),
            missing: BoundedMap::new(MAX_MISSING),
            parents: BoundedMap::new(MAX_MISSING),
        }
    }

    fn matches(&self, endpoint: &Arc<Endpoint>) -> bool {
        self.endpoint.upgrade().is_some_and(|alive| Arc::ptr_eq(&alive, endpoint))
    }
}

pub struct ActivityCache {
    buckets: Mutex<Vec<EndpointCache>>,
}

impl Default for ActivityCache {
    fn default() -> Self {
        Self::new()
    }
}

impl ActivityCache {
    pub fn new() -> Self {
        Self { buckets: Mutex::new(Vec::new()) }
    }

    fn find<'a>(buckets: &'a mut Vec<EndpointCache>, endpoint: &Arc<Endpoint>) -> Option<&'a mut EndpointCache> {
        buckets.retain(|b| b.endpoint.strong_count() > 0);
        buckets.iter_mut().find(|b| b.matches(endpoint))
    }

    fn get_or_create<'a>(buckets: &'a mut Vec<EndpointCache>, endpoint: &Arc<Endpoint>) -> &'a mut EndpointCache {
        buckets.retain(|b| b.endpoint.strong_count() > 0);
        if let Some(pos) = buckets.iter().position(|b| b.matches(endpoint)) {
            return &mut buckets[pos];
        }
        while buckets.len() >= MAX_ENDPOINTS {
            buckets.remove(0);
        }
        buckets.push(EndpointCache::new(endpoint));
        buckets.last_mut().expect("pushed bucket")
    }

    /// Feed from the backend's native event bridge.
    pub fn observe_event(&self, endpoint: &Arc<Endpoint>, kind: &str) {
        if !is_structure_event(kind) {
            return;
        }
        let mut buckets = self.buckets.lock().unwrap();
        if let Some(bucket) = Self::find(&mut buckets, endpoint) {
            bucket.epoch = bucket.epoch.wrapping_add(1);
        }
    }

    /// Feed from the backend's native event bridge connection status.
    pub fn observe_status(&self, endpoint: &Arc<Endpoint>, connected: bool) {
        let mut buckets = self.buckets.lock().unwrap();
        let bucket = Self::get_or_create(&mut buckets, endpoint);
        bucket.epoch = bucket.epoch.wrapping_add(1);
        bucket.disconnected = !connected;
    }

    pub fn current_epoch(&self, endpoint: &Arc<Endpoint>) -> u64 {
        let mut buckets = self.buckets.lock().unwrap();
        Self::find(&mut buckets, endpoint).map_or(0, |b| b.epoch)
    }

    pub fn is_missing(&self, endpoint: &Arc<Endpoint>, session_id: &str) -> bool {
        let mut buckets = self.buckets.lock().unwrap();
        Self::find(&mut buckets, endpoint).is_some_and(|b| b.missing.get(session_id).is_some())
    }

    pub fn mark_missing(&self, endpoint: &Arc<Endpoint>, session_id: &str) {
        let mut buckets = self.buckets.lock().unwrap();
        let bucket = Self::get_or_create(&mut buckets, endpoint);
        bucket.missing.insert(session_id.to_owned(), ());
        // A deleted session leaves every family it belonged to.
        bucket.epoch = bucket.epoch.wrapping_add(1);
    }

    /// The kept parent of a session, while nothing structural happened since it was read.
    pub fn parent(&self, endpoint: &Arc<Endpoint>, session_id: &str) -> Option<Option<String>> {
        let mut buckets = self.buckets.lock().unwrap();
        let bucket = Self::find(&mut buckets, endpoint)?;
        if bucket.disconnected {
            return None;
        }
        let kept = bucket.parents.get(session_id)?;
        (kept.epoch == bucket.epoch).then(|| kept.parent.clone())
    }

    pub fn keep_parent(&self, endpoint: &Arc<Endpoint>, session_id: &str, parent: Option<String>, epoch: u64) {
        let mut buckets = self.buckets.lock().unwrap();
        let bucket = Self::get_or_create(&mut buckets, endpoint);
        if bucket.disconnected || epoch != bucket.epoch {
            return;
        }
        bucket.parents.insert(session_id.to_owned(), KeptParent { parent, epoch });
    }

    /// The kept tree of `root`, when its root still reads the same and nothing structural happened since.
    pub fn tree(&self, endpoint: &Arc<Endpoint>, root: &Session, now: Instant) -> Option<Tree> {
        let mut buckets = self.buckets.lock().unwrap();
        let bucket = Self::find(&mut buckets, endpoint)?;
        let kept = bucket.trees.get(&root.id)?;
        if bucket.disconnected
            || kept.epoch != bucket.epoch
            || now.saturating_duration_since(kept.at) >= FAMILY_TREE_TTL
            || kept.root.parent != root.parent
            || kept.root.project != root.project
            || !same(kept.root.location.as_ref(), root.location.as_ref())
        {
            bucket.trees.remove(&root.id);
            return None;
        }
        // The root was just read: its fresh record replaces the kept one.
        let mut tree = kept.tree.clone();
        tree.map.insert(root.id.clone(), root.clone());
        Some(tree)
    }

    /// Keep a tree read at `epoch` (`current_epoch()` before its reads began).
    pub fn keep_tree(&self, endpoint: &Arc<Endpoint>, root: Session, tree: Tree, epoch: u64, now: Instant) {
        let mut buckets = self.buckets.lock().unwrap();
        let bucket = Self::get_or_create(&mut buckets, endpoint);
        if bucket.disconnected || epoch != bucket.epoch {
            return;
        }
        let id = root.id.clone();
        bucket.trees.insert(id, KeptTree { root, tree, at: now, epoch });
    }
}

static GLOBAL: OnceLock<ActivityCache> = OnceLock::new();

pub fn global() -> &'static ActivityCache {
    GLOBAL.get_or_init(ActivityCache::new)
}

pub fn observe_event(endpoint: &Arc<Endpoint>, kind: &str) {
    global().observe_event(endpoint, kind);
}

pub fn observe_status(endpoint: &Arc<Endpoint>, connected: bool) {
    global().observe_status(endpoint, connected);
}
