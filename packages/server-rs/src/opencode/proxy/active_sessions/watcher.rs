//! Shared process-wide OS watcher multiplexed across concurrent `/api/session/active`
//! checkout-revocation guards, with per-path reference counting, RAII `Drop` cleanup, and
//! fail-closed handling for watcher errors and overflow/`Rescan` events.
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc, LazyLock, Mutex, PoisonError,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
};

use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use tokio::sync::Notify;

use crate::shared::panic_guard::Lock;

#[derive(Clone)]
struct Subscriber {
    revoked: Arc<AtomicBool>,
    notify: Arc<Notify>,
}

impl Subscriber {
    fn trip(&self) {
        if !self.revoked.swap(true, Ordering::AcqRel) {
            self.notify.notify_waiters();
        }
    }
}

#[derive(Default)]
struct SubscriptionMap {
    all: HashMap<u64, Subscriber>,
    by_path: HashMap<PathBuf, Vec<u64>>,
}

#[derive(Default)]
struct WatcherState {
    watcher: Option<RecommendedWatcher>,
    refcounts: HashMap<PathBuf, usize>,
}

pub(crate) struct CheckoutWatcherRegistry {
    /// Serializes OS watcher creation, `watch`/`unwatch`, and per-path refcounts.
    /// Never acquired from the `notify` callback thread.
    watcher_op: Mutex<WatcherState>,
    /// Active subscribers by ID and watched directory. Acquired briefly in the `notify` callback
    /// and during registration/unregistration, never held across `watcher.watch`/`unwatch`.
    subscriptions: Arc<Lock<SubscriptionMap>>,
    next_id: AtomicU64,
    watcher_creations: AtomicUsize,
    watcher_errored: Arc<AtomicBool>,
}

static SHARED_WATCHER: LazyLock<Arc<CheckoutWatcherRegistry>> =
    LazyLock::new(|| Arc::new(CheckoutWatcherRegistry::new()));

pub(crate) fn shared_watcher() -> &'static Arc<CheckoutWatcherRegistry> {
    &SHARED_WATCHER
}

fn is_git_or_admin_entry(path: &Path) -> bool {
    path.file_name().and_then(|n| n.to_str()).is_some_and(|name| {
        #[cfg(windows)]
        {
            [".git", "gitdir", "commondir", "HEAD", "config", "config.worktree", "objects", "refs"]
                .iter()
                .any(|marker| name.eq_ignore_ascii_case(marker))
        }
        #[cfg(not(windows))]
        {
            matches!(name, ".git" | "gitdir" | "commondir" | "HEAD" | "config" | "config.worktree" | "objects" | "refs")
        }
    })
}

fn is_worktrees_dir(path: &Path) -> bool {
    path.file_name().and_then(|n| n.to_str()).is_some_and(|name| {
        #[cfg(windows)]
        {
            name.eq_ignore_ascii_case("worktrees")
        }
        #[cfg(not(windows))]
        {
            name == "worktrees"
        }
    })
}

fn collect_ids(map: &SubscriptionMap, ids: &[u64], out: &mut Vec<Subscriber>) {
    for id in ids {
        if let Some(sub) = map.all.get(id) {
            out.push(sub.clone());
        }
    }
}

fn dispatch_event(
    subscriptions: &Lock<SubscriptionMap>,
    watcher_errored: &AtomicBool,
    res: notify::Result<notify::Event>,
) {
    let to_trip: Vec<Subscriber> = match res {
        Err(_) => {
            watcher_errored.store(true, Ordering::Release);
            subscriptions.lock().unwrap().all.values().cloned().collect()
        }
        Ok(event) => {
            if event.need_rescan() || matches!(event.kind, EventKind::Any | EventKind::Other) || event.paths.is_empty()
            {
                subscriptions.lock().unwrap().all.values().cloned().collect()
            } else if matches!(event.kind, EventKind::Access(_)) {
                return;
            } else {
                let structural =
                    matches!(event.kind, EventKind::Remove(_) | EventKind::Modify(notify::event::ModifyKind::Name(_)));
                let map = subscriptions.lock().unwrap();
                let mut matched = Vec::new();
                for raw_path in &event.paths {
                    let simplified = dunce::simplified(raw_path);
                    let parent = simplified.parent();
                    let child_triggers =
                        is_git_or_admin_entry(simplified) || (structural && parent.is_some_and(is_worktrees_dir));
                    let mut exact_hit = false;
                    let mut parent_hit = false;
                    // Exact match: the watched directory itself changed/was removed/renamed.
                    if let Some(ids) = map.by_path.get(simplified) {
                        collect_ids(&map, ids, &mut matched);
                        exact_hit = true;
                    }
                    // Direct child match: NonRecursive watches report `<dir>/<child>`.
                    if let Some(parent_path) = parent
                        && let Some(ids) = map.by_path.get(parent_path)
                    {
                        if child_triggers {
                            collect_ids(&map, ids, &mut matched);
                        }
                        parent_hit = true;
                    }
                    #[cfg(windows)]
                    if !exact_hit && !parent_hit {
                        let needle = simplified.to_string_lossy();
                        let parent_needle = parent.map(|p| p.to_string_lossy());
                        for (target, ids) in &map.by_path {
                            let candidate = target.to_string_lossy();
                            if candidate.eq_ignore_ascii_case(&needle) {
                                collect_ids(&map, ids, &mut matched);
                                exact_hit = true;
                            } else if parent_needle.as_ref().is_some_and(|p| candidate.eq_ignore_ascii_case(p)) {
                                if child_triggers {
                                    collect_ids(&map, ids, &mut matched);
                                }
                                parent_hit = true;
                            }
                        }
                    }
                    if exact_hit || !parent_hit {
                        // Coalesced directory notifications (e.g. macOS FSEvents) or ancestor
                        // renames/removals report an ancestor directory of a watched target
                        // (including nested watched targets when an outer watched dir changed).
                        for (target, ids) in &map.by_path {
                            if target != simplified && target.starts_with(simplified) {
                                collect_ids(&map, ids, &mut matched);
                            }
                        }
                    }
                }
                matched
            }
        }
    };
    for sub in to_trip {
        sub.trip();
    }
}

pub(crate) struct WatcherLease {
    registry: Arc<CheckoutWatcherRegistry>,
    sub_id: u64,
    watch_paths: Vec<PathBuf>,
    revoked: Arc<AtomicBool>,
    notify: Arc<Notify>,
}

impl Drop for WatcherLease {
    fn drop(&mut self) {
        self.registry.unsubscribe(self.sub_id, &self.watch_paths);
    }
}

impl CheckoutWatcherRegistry {
    pub(crate) fn new() -> Self {
        Self {
            watcher_op: Mutex::new(WatcherState::default()),
            subscriptions: Arc::new(Lock::new(SubscriptionMap::default())),
            next_id: AtomicU64::new(1),
            watcher_creations: AtomicUsize::new(0),
            watcher_errored: Arc::new(AtomicBool::new(false)),
        }
    }

    fn insert_subscriber(&self, watch_paths: &[PathBuf]) -> (u64, Arc<AtomicBool>, Arc<Notify>) {
        let sub_id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let revoked = Arc::new(AtomicBool::new(false));
        let notify = Arc::new(Notify::new());
        let sub = Subscriber { revoked: Arc::clone(&revoked), notify: Arc::clone(&notify) };
        let mut map = self.subscriptions.lock().unwrap();
        map.all.insert(sub_id, sub);
        for path in watch_paths {
            map.by_path.entry(path.clone()).or_default().push(sub_id);
        }
        (sub_id, revoked, notify)
    }

    fn remove_subscriber(&self, sub_id: u64, watch_paths: &[PathBuf]) {
        let mut map = self.subscriptions.lock().unwrap();
        map.all.remove(&sub_id);
        for path in watch_paths {
            let empty = if let Some(ids) = map.by_path.get_mut(path) {
                ids.retain(|id| *id != sub_id);
                ids.is_empty()
            } else {
                false
            };
            if empty {
                map.by_path.remove(path);
            }
        }
    }

    /// Lock-free / syscall-free fast path when the shared watcher is already alive and every
    /// required path already has a positive refcount.
    pub(crate) fn try_subscribe_fast(self: &Arc<Self>, watch_paths: &[PathBuf]) -> Option<WatcherLease> {
        let mut state = match self.watcher_op.try_lock() {
            Ok(guard) => guard,
            Err(std::sync::TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => return None,
        };
        if state.watcher.is_none() || self.watcher_errored.load(Ordering::Acquire) {
            return None;
        }
        if !watch_paths.iter().all(|path| state.refcounts.get(path).copied().unwrap_or(0) > 0) {
            return None;
        }
        let (sub_id, revoked, notify) = self.insert_subscriber(watch_paths);
        for path in watch_paths {
            *state.refcounts.entry(path.clone()).or_insert(0) += 1;
        }
        Some(WatcherLease { registry: Arc::clone(self), sub_id, watch_paths: watch_paths.to_vec(), revoked, notify })
    }

    pub(crate) fn subscribe_blocking(self: &Arc<Self>, raw_watch_paths: Vec<PathBuf>) -> Result<WatcherLease, ()> {
        let mut watch_paths: Vec<PathBuf> = Vec::with_capacity(raw_watch_paths.len());
        for path in raw_watch_paths {
            let simplified = dunce::simplified(&path).to_path_buf();
            if !watch_paths.iter().any(|existing| existing == &simplified) {
                watch_paths.push(simplified);
            }
        }
        let mut state = self.watcher_op.lock().unwrap_or_else(PoisonError::into_inner);
        if state.refcounts.is_empty() && self.watcher_errored.swap(false, Ordering::AcqRel) {
            state.watcher = None;
        }
        if state.watcher.is_none() {
            let subs = Arc::clone(&self.subscriptions);
            let errored = Arc::clone(&self.watcher_errored);
            let watcher =
                notify::recommended_watcher(move |res| dispatch_event(&subs, &errored, res)).map_err(|_| ())?;
            self.watcher_creations.fetch_add(1, Ordering::Relaxed);
            state.watcher = Some(watcher);
        }
        let (sub_id, revoked, notify) = self.insert_subscriber(&watch_paths);
        let mut newly_watched: Vec<PathBuf> = Vec::new();
        for path in &watch_paths {
            if state.refcounts.get(path).copied().unwrap_or(0) == 0 {
                if state.watcher.as_mut().unwrap().watch(path, RecursiveMode::NonRecursive).is_err() {
                    if let Some(watcher) = state.watcher.as_mut() {
                        for added in &newly_watched {
                            let _ = watcher.unwatch(added);
                        }
                    }
                    self.remove_subscriber(sub_id, &watch_paths);
                    return Err(());
                }
                newly_watched.push(path.clone());
            }
        }
        for path in &watch_paths {
            *state.refcounts.entry(path.clone()).or_insert(0) += 1;
        }
        Ok(WatcherLease { registry: Arc::clone(self), sub_id, watch_paths, revoked, notify })
    }

    fn unsubscribe(&self, sub_id: u64, watch_paths: &[PathBuf]) {
        self.remove_subscriber(sub_id, watch_paths);
        let mut state = self.watcher_op.lock().unwrap_or_else(PoisonError::into_inner);
        let mut to_unwatch: Vec<PathBuf> = Vec::new();
        for path in watch_paths {
            if let Some(count) = state.refcounts.get_mut(path) {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    state.refcounts.remove(path);
                    to_unwatch.push(path.clone());
                }
            }
        }
        if let Some(watcher) = state.watcher.as_mut() {
            for path in &to_unwatch {
                let _ = watcher.unwatch(path);
            }
        }
        if state.refcounts.is_empty() && self.watcher_errored.swap(false, Ordering::AcqRel) {
            state.watcher = None;
        }
    }

    #[cfg(test)]
    pub(crate) fn watcher_creations(&self) -> usize {
        self.watcher_creations.load(Ordering::Relaxed)
    }

    #[cfg(test)]
    pub(crate) fn watched_path_count(&self) -> usize {
        self.watcher_op.lock().unwrap_or_else(PoisonError::into_inner).refcounts.len()
    }

    #[cfg(test)]
    pub(crate) fn path_refcount(&self, path: &Path) -> usize {
        let key = dunce::simplified(path).to_path_buf();
        self.watcher_op.lock().unwrap_or_else(PoisonError::into_inner).refcounts.get(&key).copied().unwrap_or(0)
    }

    #[cfg(test)]
    pub(crate) fn subscriber_count(&self) -> usize {
        self.subscriptions.lock().unwrap().all.len()
    }

    #[cfg(test)]
    pub(crate) fn inject_event(&self, res: notify::Result<notify::Event>) {
        dispatch_event(&self.subscriptions, &self.watcher_errored, res);
    }
}

pub(super) struct ActiveCheckoutGuard {
    _lease: Option<WatcherLease>,
    pub(super) revoked: Arc<AtomicBool>,
    pub(super) notify: Arc<Notify>,
    pub(super) fences: Vec<Arc<AtomicBool>>,
}

impl ActiveCheckoutGuard {
    pub(super) async fn arm(proofs: Vec<crate::worktrees::OwnedProof>) -> Result<Self, ()> {
        let mut fences = Vec::new();
        let mut watch_paths: Vec<PathBuf> = Vec::new();
        for proof in &proofs {
            for dir in proof.fence_directories() {
                fences.push(crate::worktrees::fence::capture_display(&dir));
            }
            for path in proof.watch_paths() {
                let simplified = dunce::simplified(&path).to_path_buf();
                if !watch_paths.iter().any(|existing| existing == &simplified) {
                    watch_paths.push(simplified);
                }
            }
        }
        if watch_paths.is_empty() {
            return Ok(Self {
                _lease: None,
                revoked: Arc::new(AtomicBool::new(false)),
                notify: Arc::new(Notify::new()),
                fences,
            });
        }
        let registry = shared_watcher();
        let lease = if let Some(lease) = registry.try_subscribe_fast(&watch_paths) {
            lease
        } else {
            let registry = Arc::clone(registry);
            tokio::task::spawn_blocking(move || registry.subscribe_blocking(watch_paths)).await.map_err(|_| ())??
        };
        let revoked = Arc::clone(&lease.revoked);
        let notify = Arc::clone(&lease.notify);
        Ok(Self { _lease: Some(lease), revoked, notify, fences })
    }

    pub(super) fn fences_tripped(&self) -> bool {
        self.fences.iter().any(|f| !f.load(Ordering::Acquire))
    }

    pub(super) fn was_revoked(&self) -> bool {
        self.revoked.load(Ordering::Acquire)
    }

    pub(super) fn is_tripped(&self) -> bool {
        self.was_revoked() || self.fences_tripped()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test]
    async fn registry_multiplexes_one_watcher_with_raii_cleanup_and_targeted_delivery() {
        let registry = Arc::new(CheckoutWatcherRegistry::new());
        let dir_a = crate::shared::test_dir("watch-mux-a");
        let dir_b = crate::shared::test_dir("watch-mux-b");

        let mut leases_a = Vec::new();
        for _ in 0..16 {
            let paths = vec![dir_a.clone()];
            let lease =
                registry.try_subscribe_fast(&paths).unwrap_or_else(|| registry.subscribe_blocking(paths).unwrap());
            leases_a.push(lease);
        }
        let lease_b = registry.subscribe_blocking(vec![dir_b.clone()]).unwrap();

        assert_eq!(registry.watcher_creations(), 1, "16 concurrent subscriptions must share 1 OS watcher");
        assert_eq!(registry.path_refcount(&dir_a), 16);
        assert_eq!(registry.path_refcount(&dir_b), 1);
        assert_eq!(registry.subscriber_count(), 17);

        // Unrelated non-git file modification in dir_a must NOT spuriously trip leases.
        let mut normal_file_ev =
            notify::Event::new(EventKind::Modify(notify::event::ModifyKind::Data(notify::event::DataChange::Content)));
        normal_file_ev.paths.push(dir_a.join("README.md"));
        registry.inject_event(Ok(normal_file_ev));
        assert!(leases_a.iter().all(|l| !l.revoked.load(Ordering::Acquire)));
        assert!(!lease_b.revoked.load(Ordering::Acquire));

        // Real filesystem `.git` creation/removal in dir_a must trip ALL 16 leases on dir_a,
        // without tripping lease_b on dir_b.
        std::fs::write(dir_a.join(".git"), b"gitdir: /tmp/fake\n").unwrap();
        std::fs::remove_file(dir_a.join(".git")).unwrap();
        for lease in &leases_a {
            tokio::time::timeout(Duration::from_secs(3), async {
                loop {
                    let notified = lease.notify.notified();
                    tokio::pin!(notified);
                    notified.as_mut().enable();
                    if lease.revoked.load(Ordering::Acquire) {
                        return;
                    }
                    notified.await;
                }
            })
            .await
            .expect("every concurrent subscriber on dir_a must receive checkout revocation");
        }
        assert!(!lease_b.revoked.load(Ordering::Acquire), "dir_b subscriber must remain unaffected");

        // Drop half of leases_a: refcount drops from 16 to 8, path remains watched.
        leases_a.truncate(8);
        assert_eq!(registry.path_refcount(&dir_a), 8);
        assert_eq!(registry.subscriber_count(), 9);

        // Drop all leases: refcounts and subscribers return to 0 with no leaks.
        drop(leases_a);
        drop(lease_b);
        assert_eq!(registry.watched_path_count(), 0);
        assert_eq!(registry.subscriber_count(), 0);
        assert_eq!(registry.watcher_creations(), 1);

        let _ = std::fs::remove_dir_all(&dir_a);
        let _ = std::fs::remove_dir_all(&dir_b);
    }

    #[test]
    fn registry_fails_closed_on_rescan_error_and_rolls_back_partial_watch_failure() {
        let registry = Arc::new(CheckoutWatcherRegistry::new());
        let dir_a = crate::shared::test_dir("watch-fail-a");
        let dir_b = crate::shared::test_dir("watch-fail-b");
        let missing = dir_a.join("does-not-exist-checkout");

        // Partial failure: watching [dir_a, missing] fails on `missing` and rolls back `dir_a`.
        assert!(registry.subscribe_blocking(vec![dir_a.clone(), missing]).is_err());
        assert_eq!(registry.watched_path_count(), 0, "failed watch must roll back previously added paths");
        assert_eq!(registry.subscriber_count(), 0, "failed watch must remove subscriber entry");

        // Rescan / overflow flag fails closed across ALL active subscribers, even on Access kind.
        let lease_a = registry.subscribe_blocking(vec![dir_a.clone()]).unwrap();
        let lease_b = registry.subscribe_blocking(vec![dir_b.clone()]).unwrap();
        let rescan =
            notify::Event::new(EventKind::Access(notify::event::AccessKind::Any)).set_flag(notify::event::Flag::Rescan);
        registry.inject_event(Ok(rescan));
        assert!(lease_a.revoked.load(Ordering::Acquire), "Rescan must fail closed for all subscribers");
        assert!(lease_b.revoked.load(Ordering::Acquire), "Rescan must fail closed for all subscribers");
        drop(lease_a);
        drop(lease_b);

        // Notify error fails closed across ALL active subscribers and resets watcher once drained.
        let lease_a2 = registry.subscribe_blocking(vec![dir_a.clone()]).unwrap();
        let lease_b2 = registry.subscribe_blocking(vec![dir_b.clone()]).unwrap();
        registry.inject_event(Err(notify::Error::generic("simulated buffer overflow")));
        assert!(lease_a2.revoked.load(Ordering::Acquire));
        assert!(lease_b2.revoked.load(Ordering::Acquire));
        drop(lease_a2);
        drop(lease_b2);
        assert_eq!(registry.watched_path_count(), 0);
        // After draining from a watcher error, next subscription recreates a healthy watcher.
        let lease_fresh = registry.subscribe_blocking(vec![dir_a.clone()]).unwrap();
        assert_eq!(registry.watcher_creations(), 2, "errored watcher should recreate once drained");
        drop(lease_fresh);
        assert_eq!(registry.watched_path_count(), 0);

        let _ = std::fs::remove_dir_all(&dir_a);
        let _ = std::fs::remove_dir_all(&dir_b);
    }
}
