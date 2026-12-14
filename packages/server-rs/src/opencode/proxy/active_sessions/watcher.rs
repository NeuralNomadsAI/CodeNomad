//! Shared process-wide OS watcher multiplexed across concurrent `/api/session/active`
//! checkout-revocation guards, with per-path reference counting, RAII `Drop` cleanup, and
//! fail-closed handling for watcher errors and overflow/`Rescan` events.
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        Arc, LazyLock, Mutex, PoisonError,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
};

use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use tokio::sync::Notify;

use crate::shared::panic_guard::Lock;

#[cfg(windows)]
fn trim_trailing_win_seps(raw: &str) -> &str {
    let trimmed = raw.trim_end_matches('\\');
    if trimmed.len() == 2 && trimmed.as_bytes()[1] == b':' && raw.len() >= 3 {
        &raw[..3]
    } else if trimmed.is_empty() && !raw.is_empty() {
        "\\"
    } else {
        trimmed
    }
}

/// Platform-normalized lookup key for watched directories. On Windows, strips verbatim prefixes
/// via `dunce::simplified`, normalizes separators and trailing slashes, and folds ASCII case so
/// registration keys, event lookups, and ancestor prefix checks match regardless of spelling.
#[cfg(windows)]
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct WatchKey(String);

#[cfg(not(windows))]
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct WatchKey(PathBuf);

impl WatchKey {
    fn from_path(path: &Path) -> Self {
        let simplified = crate::fs_util::paths::simplify(path);
        #[cfg(windows)]
        {
            let raw = simplified.to_string_lossy().replace('/', "\\");
            Self(trim_trailing_win_seps(&raw).to_ascii_lowercase())
        }
        #[cfg(not(windows))]
        {
            Self(simplified.into_owned())
        }
    }

    fn is_strict_descendant_of(&self, ancestor: &Self) -> bool {
        #[cfg(windows)]
        {
            if self.0.len() <= ancestor.0.len() || !self.0.starts_with(&ancestor.0) {
                return false;
            }
            ancestor.0.ends_with('\\') || self.0.as_bytes().get(ancestor.0.len()) == Some(&b'\\')
        }
        #[cfg(not(windows))]
        {
            self.0 != ancestor.0 && self.0.starts_with(&ancestor.0)
        }
    }
}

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
    by_path: HashMap<WatchKey, Vec<u64>>,
    /// Every path currently watched (or being watched) by the OS watcher, even while `by_path`
    /// is transiently empty during deferred `unsubscribe` or between `watch_in_state` and
    /// `insert_subscriber`.
    watched_paths: HashSet<WatchKey>,
    errored: bool,
    error_epoch: u64,
    stale_paths: HashSet<WatchKey>,
}

struct WatchEntry {
    os_path: PathBuf,
    refcount: usize,
    watched: bool,
    identity: Option<String>,
    /// On macOS, `FsEventWatcher` stops and purges its device event stream on every `watch`/`unwatch`
    /// mutation. Keeping one watcher per watched path prevents mutating path B from creating a
    /// blind window for active guards on path A while still multiplexing concurrent guards on the
    /// same path.
    #[cfg(target_os = "macos")]
    watcher: Option<RecommendedWatcher>,
}

#[derive(Default)]
struct WatcherState {
    #[cfg(not(target_os = "macos"))]
    watcher: Option<RecommendedWatcher>,
    entries: HashMap<WatchKey, WatchEntry>,
}

impl WatcherState {
    fn has_live_watch(&self, key: &WatchKey) -> bool {
        #[cfg(not(target_os = "macos"))]
        {
            self.watcher.is_some() && self.entries.get(key).is_some_and(|e| e.refcount > 0 && e.watched)
        }
        #[cfg(target_os = "macos")]
        {
            self.entries.get(key).is_some_and(|e| e.refcount > 0 && e.watched && e.watcher.is_some())
        }
    }

    fn unwatch_entry(&mut self, key: &WatchKey) {
        #[cfg(not(target_os = "macos"))]
        {
            if let Some(entry) = self.entries.get_mut(key)
                && entry.watched
            {
                if let Some(watcher) = self.watcher.as_mut() {
                    let _ = watcher.unwatch(&entry.os_path);
                }
                entry.watched = false;
            }
        }
        #[cfg(target_os = "macos")]
        {
            if let Some(entry) = self.entries.get_mut(key) {
                entry.watcher = None;
                entry.watched = false;
            }
        }
    }

    fn reset_all_watchers(&mut self) {
        #[cfg(not(target_os = "macos"))]
        {
            self.watcher = None;
        }
        for entry in self.entries.values_mut() {
            #[cfg(target_os = "macos")]
            {
                entry.watcher = None;
            }
            entry.watched = false;
        }
    }
}

pub(crate) struct CheckoutWatcherRegistry {
    /// Serializes OS watcher creation, `watch`/`unwatch`, and per-path refcounts.
    /// Never acquired from the `notify` callback thread.
    watcher_op: Mutex<WatcherState>,
    /// Active subscribers, watcher error state, and stale-path flags. Acquired briefly in the
    /// `notify` callback and during registration/unregistration, never held across
    /// `watcher.watch`/`unwatch`.
    subscriptions: Arc<Lock<SubscriptionMap>>,
    next_id: AtomicU64,
    watcher_creations: AtomicUsize,
    pending_unwatches: AtomicUsize,
    unwatch_done: Notify,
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

fn normalize_paths(raw_paths: Vec<PathBuf>) -> Vec<(WatchKey, PathBuf)> {
    let mut out: Vec<(WatchKey, PathBuf)> = Vec::with_capacity(raw_paths.len());
    for path in raw_paths {
        let os_path = crate::fs_util::paths::simplify(&path).into_owned();
        let key = WatchKey::from_path(&os_path);
        if !out.iter().any(|(existing, _)| existing == &key) {
            out.push((key, os_path));
        }
    }
    out
}

fn dispatch_event(subscriptions: &Lock<SubscriptionMap>, watcher_epoch: u64, res: notify::Result<notify::Event>) {
    let to_trip: Vec<Subscriber> = match res {
        Err(_) => {
            let mut map = subscriptions.lock().unwrap();
            if watcher_epoch == map.error_epoch {
                map.errored = true;
            }
            map.all.values().cloned().collect()
        }
        Ok(event) => {
            if event.need_rescan() || matches!(event.kind, EventKind::Any | EventKind::Other) || event.paths.is_empty()
            {
                let mut map = subscriptions.lock().unwrap();
                let keys: Vec<WatchKey> = map.watched_paths.iter().cloned().collect();
                map.stale_paths.extend(keys);
                map.all.values().cloned().collect()
            } else if matches!(event.kind, EventKind::Access(_)) {
                return;
            } else {
                let structural =
                    matches!(event.kind, EventKind::Remove(_) | EventKind::Modify(notify::event::ModifyKind::Name(_)));
                // Pure folder creation or metadata-only notifications on an already-watched
                // directory (such as macOS FSEvents delivering a delayed `mkdir` event after
                // `watch()` starts) do not revoke checkout ownership; delete/rename+recreate also
                // emits a `structural` event, while `.git`/admin children still trigger via
                // `child_triggers`.
                let directory_revoking = !matches!(
                    event.kind,
                    EventKind::Create(notify::event::CreateKind::Folder)
                        | EventKind::Modify(notify::event::ModifyKind::Metadata(_))
                );
                let mut map = subscriptions.lock().unwrap();
                let mut matched = Vec::new();
                let mut newly_stale = Vec::new();
                for raw_path in &event.paths {
                    let simplified = crate::fs_util::paths::simplify(raw_path);
                    let path_key = WatchKey::from_path(&simplified);
                    let parent = simplified.parent();
                    let child_triggers =
                        is_git_or_admin_entry(&simplified) || (structural && parent.is_some_and(is_worktrees_dir));

                    // Exact match: the watched directory itself changed/was removed/renamed.
                    if directory_revoking && let Some(ids) = map.by_path.get(&path_key) {
                        collect_ids(&map, ids, &mut matched);
                    }
                    if structural && map.watched_paths.contains(&path_key) {
                        newly_stale.push(path_key.clone());
                    }

                    // Direct child match: NonRecursive watches report `<dir>/<child>`.
                    if child_triggers
                        && let Some(parent_path) = parent
                        && let Some(ids) = map.by_path.get(&WatchKey::from_path(parent_path))
                    {
                        collect_ids(&map, ids, &mut matched);
                    }

                    // Ancestor match (unconditional so renaming/removing `<repo>/.codenomad` still
                    // revokes `<repo>/.codenomad/worktrees/<wt>` even when `<repo>` is also watched,
                    // and marks watched paths stale even if `by_path` is transiently empty).
                    if directory_revoking {
                        for target in &map.watched_paths {
                            if target.is_strict_descendant_of(&path_key) {
                                if let Some(ids) = map.by_path.get(target) {
                                    collect_ids(&map, ids, &mut matched);
                                }
                                if structural {
                                    newly_stale.push(target.clone());
                                }
                            }
                        }
                    }
                }
                map.stale_paths.extend(newly_stale);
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
    watch_keys: Vec<WatchKey>,
    revoked: Arc<AtomicBool>,
    notify: Arc<Notify>,
}

impl Drop for WatcherLease {
    fn drop(&mut self) {
        let keys = std::mem::take(&mut self.watch_keys);
        self.registry.unsubscribe(self.sub_id, keys);
    }
}

impl CheckoutWatcherRegistry {
    pub(crate) fn new() -> Self {
        Self {
            watcher_op: Mutex::new(WatcherState::default()),
            subscriptions: Arc::new(Lock::new(SubscriptionMap::default())),
            next_id: AtomicU64::new(1),
            watcher_creations: AtomicUsize::new(0),
            pending_unwatches: AtomicUsize::new(0),
            unwatch_done: Notify::new(),
        }
    }

    fn remove_subscriber(&self, sub_id: u64, watch_keys: &[WatchKey]) {
        let mut map = self.subscriptions.lock().unwrap();
        map.all.remove(&sub_id);
        for key in watch_keys {
            let empty = if let Some(ids) = map.by_path.get_mut(key) {
                ids.retain(|id| *id != sub_id);
                ids.is_empty()
            } else {
                false
            };
            if empty {
                map.by_path.remove(key);
            }
        }
    }

    fn watch_in_state(&self, state: &mut WatcherState, key: &WatchKey, os_path: &Path, epoch: u64) -> Result<(), ()> {
        #[cfg(not(target_os = "macos"))]
        {
            let _ = key;
            if state.watcher.is_none() {
                let subs = Arc::clone(&self.subscriptions);
                let watcher =
                    notify::recommended_watcher(move |res| dispatch_event(&subs, epoch, res)).map_err(|_| ())?;
                self.watcher_creations.fetch_add(1, Ordering::Relaxed);
                state.watcher = Some(watcher);
            }
            state.watcher.as_mut().unwrap().watch(os_path, RecursiveMode::NonRecursive).map_err(|_| ())
        }
        #[cfg(target_os = "macos")]
        {
            let subs = Arc::clone(&self.subscriptions);
            let mut watcher =
                notify::recommended_watcher(move |res| dispatch_event(&subs, epoch, res)).map_err(|_| ())?;
            watcher.watch(os_path, RecursiveMode::NonRecursive).map_err(|_| ())?;
            self.watcher_creations.fetch_add(1, Ordering::Relaxed);
            if let Some(entry) = state.entries.get_mut(key) {
                entry.watcher = Some(watcher);
            }
            Ok(())
        }
    }

    /// Non-blocking, syscall-free fast path when the shared watcher is already alive, every
    /// required path is watched and clean, and every known in-memory directory identity matches.
    pub(crate) fn try_subscribe_fast(
        self: &Arc<Self>,
        raw_watch_targets: &[(PathBuf, Option<String>)],
    ) -> Option<WatcherLease> {
        let mut targets: Vec<(WatchKey, Option<&str>)> = Vec::with_capacity(raw_watch_targets.len());
        for (path, identity) in raw_watch_targets {
            let key = WatchKey::from_path(path);
            if let Some((_, existing_id)) = targets.iter_mut().find(|(existing, _)| existing == &key) {
                if let Some(id) = identity.as_deref() {
                    match *existing_id {
                        Some(prev) if prev != id => return None,
                        None => *existing_id = Some(id),
                        Some(_) => {}
                    }
                }
            } else {
                targets.push((key, identity.as_deref()));
            }
        }
        let mut state = match self.watcher_op.try_lock() {
            Ok(guard) => guard,
            Err(std::sync::TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => return None,
        };
        if !targets.iter().all(|(key, expected_id)| {
            state.has_live_watch(key)
                && state.entries.get(key).is_some_and(|e| {
                    e.identity.is_some() && expected_id.is_none_or(|expected| e.identity.as_deref() == Some(expected))
                })
        }) {
            return None;
        }
        let watch_keys: Vec<WatchKey> = targets.into_iter().map(|(key, _)| key).collect();
        let sub_id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let revoked = Arc::new(AtomicBool::new(false));
        let notify = Arc::new(Notify::new());
        {
            let mut map = self.subscriptions.lock().unwrap();
            if map.errored || watch_keys.iter().any(|key| map.stale_paths.contains(key)) {
                return None;
            }
            map.all.insert(sub_id, Subscriber { revoked: Arc::clone(&revoked), notify: Arc::clone(&notify) });
            for key in &watch_keys {
                map.by_path.entry(key.clone()).or_default().push(sub_id);
            }
        }
        for key in &watch_keys {
            if let Some(entry) = state.entries.get_mut(key) {
                entry.refcount += 1;
            }
        }
        Some(WatcherLease { registry: Arc::clone(self), sub_id, watch_keys, revoked, notify })
    }

    pub(crate) fn subscribe_blocking(self: &Arc<Self>, raw_watch_paths: Vec<PathBuf>) -> Result<WatcherLease, ()> {
        let watch_paths = normalize_paths(raw_watch_paths);
        let watch_keys: Vec<WatchKey> = watch_paths.iter().map(|(k, _)| k.clone()).collect();
        let mut state = self.watcher_op.lock().unwrap_or_else(PoisonError::into_inner);

        // If the OS watcher reported an error, replace it immediately and re-arm any still-active
        // paths under `watcher_op` before admitting new subscribers.
        let (was_errored, mut epoch) = {
            let map = self.subscriptions.lock().unwrap();
            (map.errored, map.error_epoch)
        };
        if was_errored {
            state.reset_all_watchers();
            {
                let mut map = self.subscriptions.lock().unwrap();
                map.error_epoch = map.error_epoch.wrapping_add(1);
                map.errored = false;
                epoch = map.error_epoch;
            }
            let existing: Vec<(WatchKey, PathBuf)> =
                state.entries.iter().map(|(k, e)| (k.clone(), e.os_path.clone())).collect();
            for (key, os_path) in existing {
                {
                    let mut map = self.subscriptions.lock().unwrap();
                    map.stale_paths.remove(&key);
                    map.watched_paths.insert(key.clone());
                }
                if self.watch_in_state(&mut state, &key, &os_path, epoch).is_ok() {
                    if let Some(entry) = state.entries.get_mut(&key) {
                        entry.watched = true;
                        entry.identity = crate::fs_util::directory_identity(&os_path).ok();
                    }
                } else {
                    // Existing subscribers were already tripped by the error; mark the path stale
                    // so a future request targeting it will re-attempt or fail closed.
                    self.subscriptions.lock().unwrap().stale_paths.insert(key);
                }
            }
        }

        let mut newly_added: Vec<WatchKey> = Vec::new();
        for (key, os_path) in &watch_paths {
            let is_stale = self.subscriptions.lock().unwrap().stale_paths.contains(key);
            let current_identity = crate::fs_util::directory_identity(os_path).ok();
            let needs_watch = match state.entries.get(key) {
                None => true,
                Some(entry) => {
                    !state.has_live_watch(key)
                        || is_stale
                        || current_identity.is_none()
                        || entry.identity != current_identity
                }
            };
            if needs_watch {
                let existed = state.entries.contains_key(key);
                if existed {
                    // Trip any prior subscribers still holding this path before re-arming the OS
                    // watch so a lease armed on an older directory identity cannot stay attached to
                    // a recreated directory without noticing the replacement.
                    let prior_subs: Vec<Subscriber> = {
                        let map = self.subscriptions.lock().unwrap();
                        map.by_path
                            .get(key)
                            .map(|ids| ids.iter().filter_map(|id| map.all.get(id).cloned()).collect())
                            .unwrap_or_default()
                    };
                    for sub in prior_subs {
                        sub.trip();
                    }
                    state.unwatch_entry(key);
                } else {
                    state.entries.insert(
                        key.clone(),
                        WatchEntry {
                            os_path: os_path.clone(),
                            refcount: 0,
                            watched: false,
                            identity: None,
                            #[cfg(target_os = "macos")]
                            watcher: None,
                        },
                    );
                    newly_added.push(key.clone());
                }
                // Register `watched_paths` and clear `stale_paths` BEFORE calling `watch()` so any
                // concurrent remove/rename/rescan during registration marks `key` stale and causes
                // the atomic admission check below to fail closed.
                {
                    let mut map = self.subscriptions.lock().unwrap();
                    map.watched_paths.insert(key.clone());
                    map.stale_paths.remove(key);
                }
                if self.watch_in_state(&mut state, key, os_path, epoch).is_err() {
                    for added in &newly_added {
                        state.unwatch_entry(added);
                        state.entries.remove(added);
                    }
                    let mut map = self.subscriptions.lock().unwrap();
                    if existed {
                        map.stale_paths.insert(key.clone());
                    }
                    for added in &newly_added {
                        map.watched_paths.remove(added);
                        map.stale_paths.remove(added);
                    }
                    return Err(());
                }
                if let Some(entry) = state.entries.get_mut(key) {
                    entry.os_path = os_path.clone();
                    entry.watched = true;
                    entry.identity = crate::fs_util::directory_identity(os_path).ok();
                }
            }
        }

        let sub_id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let revoked = Arc::new(AtomicBool::new(false));
        let notify = Arc::new(Notify::new());
        {
            let mut map = self.subscriptions.lock().unwrap();
            if map.errored || watch_keys.iter().any(|key| map.stale_paths.contains(key)) {
                drop(map);
                for added in &newly_added {
                    state.unwatch_entry(added);
                    state.entries.remove(added);
                }
                if !newly_added.is_empty() {
                    let mut map = self.subscriptions.lock().unwrap();
                    for added in &newly_added {
                        map.watched_paths.remove(added);
                        map.stale_paths.remove(added);
                    }
                }
                return Err(());
            }
            map.all.insert(sub_id, Subscriber { revoked: Arc::clone(&revoked), notify: Arc::clone(&notify) });
            for key in &watch_keys {
                map.by_path.entry(key.clone()).or_default().push(sub_id);
            }
        }
        for key in &watch_keys {
            if let Some(entry) = state.entries.get_mut(key) {
                entry.refcount += 1;
            }
        }
        Ok(WatcherLease { registry: Arc::clone(self), sub_id, watch_keys, revoked, notify })
    }

    fn release_blocking(&self, watch_keys: &[WatchKey]) {
        let mut state = self.watcher_op.lock().unwrap_or_else(PoisonError::into_inner);
        let mut to_remove: Vec<WatchKey> = Vec::new();
        for key in watch_keys {
            if let Some(entry) = state.entries.get_mut(key) {
                entry.refcount = entry.refcount.saturating_sub(1);
                if entry.refcount == 0 {
                    to_remove.push(key.clone());
                }
            }
        }
        for key in &to_remove {
            state.unwatch_entry(key);
            state.entries.remove(key);
        }
        if !to_remove.is_empty() {
            let should_reset = {
                let mut map = self.subscriptions.lock().unwrap();
                for key in &to_remove {
                    map.watched_paths.remove(key);
                    map.stale_paths.remove(key);
                }
                state.entries.is_empty() && map.errored
            };
            // Drop `subscriptions` lock BEFORE calling `reset_all_watchers()` to strictly preserve
            // the documented lock ordering (never hold `subscriptions` across OS watcher teardown).
            if should_reset {
                state.reset_all_watchers();
                let mut map = self.subscriptions.lock().unwrap();
                map.error_epoch = map.error_epoch.wrapping_add(1);
                map.errored = false;
            }
        }
    }

    fn unsubscribe(self: &Arc<Self>, sub_id: u64, watch_keys: Vec<WatchKey>) {
        // Always detach subscriber synchronously so callbacks stop immediately.
        self.remove_subscriber(sub_id, &watch_keys);
        if watch_keys.is_empty() {
            return;
        }
        // Non-blocking fast path when another guard still holds every path (no OS unwatch needed).
        if let Ok(mut state) = self.watcher_op.try_lock()
            && watch_keys.iter().all(|key| state.entries.get(key).is_some_and(|e| e.refcount > 1))
        {
            for key in &watch_keys {
                if let Some(entry) = state.entries.get_mut(key) {
                    entry.refcount -= 1;
                }
            }
            return;
        }
        // Offload blocking `watcher.unwatch` / `watcher_op` lock off Tokio async worker threads.
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let registry = Arc::clone(self);
            registry.pending_unwatches.fetch_add(1, Ordering::AcqRel);
            handle.spawn_blocking(move || {
                struct DoneGuard(Arc<CheckoutWatcherRegistry>);
                impl Drop for DoneGuard {
                    fn drop(&mut self) {
                        if self.0.pending_unwatches.fetch_sub(1, Ordering::AcqRel) == 1 {
                            self.0.unwatch_done.notify_waiters();
                        }
                    }
                }
                let _done = DoneGuard(Arc::clone(&registry));
                registry.release_blocking(&watch_keys);
            });
        } else {
            self.release_blocking(&watch_keys);
        }
    }

    #[cfg(test)]
    pub(crate) async fn wait_pending_unwatches(&self) {
        loop {
            let notified = self.unwatch_done.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.pending_unwatches.load(Ordering::Acquire) == 0 {
                return;
            }
            notified.await;
        }
    }

    #[cfg(test)]
    pub(crate) fn watcher_creations(&self) -> usize {
        self.watcher_creations.load(Ordering::Relaxed)
    }

    #[cfg(test)]
    pub(crate) fn watched_path_count(&self) -> usize {
        self.watcher_op.lock().unwrap_or_else(PoisonError::into_inner).entries.len()
    }

    #[cfg(test)]
    pub(crate) fn path_refcount(&self, path: &Path) -> usize {
        let key = WatchKey::from_path(path);
        self.watcher_op.lock().unwrap_or_else(PoisonError::into_inner).entries.get(&key).map_or(0, |e| e.refcount)
    }

    #[cfg(test)]
    pub(crate) fn subscriber_count(&self) -> usize {
        self.subscriptions.lock().unwrap().all.len()
    }

    #[cfg(test)]
    pub(crate) fn inject_event(&self, res: notify::Result<notify::Event>) {
        let epoch = self.subscriptions.lock().unwrap().error_epoch;
        dispatch_event(&self.subscriptions, epoch, res);
    }

    #[cfg(test)]
    fn simulate_os_watch_drop(&self, path: &Path) {
        let key = WatchKey::from_path(path);
        let mut state = self.watcher_op.lock().unwrap_or_else(PoisonError::into_inner);
        // Simulate notify internally dropping a watch (Linux IN_DELETE_SELF / Windows
        // ERROR_ACCESS_DENIED) while leaving `entry.refcount > 0` and `entry.watched = true`.
        #[cfg(not(target_os = "macos"))]
        if let Some(os_path) = state.entries.get(&key).map(|e| e.os_path.clone())
            && let Some(watcher) = state.watcher.as_mut()
        {
            let _ = watcher.unwatch(&os_path);
        }
        #[cfg(target_os = "macos")]
        if let Some(entry) = state.entries.get_mut(&key) {
            entry.watcher = None;
        }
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
        let mut watch_targets: Vec<(PathBuf, Option<String>)> = Vec::new();
        for proof in &proofs {
            for dir in proof.fence_directories() {
                fences.push(crate::worktrees::fence::capture_display(&dir));
            }
            for (path, identity) in proof.watch_targets() {
                let simplified = crate::fs_util::paths::simplify(&path).into_owned();
                let key = WatchKey::from_path(&simplified);
                if let Some((_, existing_id)) = watch_targets.iter_mut().find(|(p, _)| WatchKey::from_path(p) == key) {
                    if let Some(new_id) = identity {
                        match existing_id {
                            Some(prev) if prev != &new_id => return Err(()),
                            None => *existing_id = Some(new_id),
                            Some(_) => {}
                        }
                    }
                } else {
                    watch_targets.push((simplified, identity));
                }
            }
        }
        if watch_targets.is_empty() {
            return Ok(Self {
                _lease: None,
                revoked: Arc::new(AtomicBool::new(false)),
                notify: Arc::new(Notify::new()),
                fences,
            });
        }
        let registry = shared_watcher();
        let lease = if let Some(lease) = registry.try_subscribe_fast(&watch_targets) {
            lease
        } else {
            let registry = Arc::clone(registry);
            let watch_paths: Vec<PathBuf> = watch_targets.into_iter().map(|(path, _)| path).collect();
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

    async fn wait_revoked(lease: &WatcherLease) {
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
        .expect("subscriber must receive checkout revocation");
    }

    #[tokio::test]
    async fn registry_multiplexes_one_watcher_with_raii_cleanup_and_targeted_delivery() {
        let registry = Arc::new(CheckoutWatcherRegistry::new());
        let dir_a = crate::shared::test_dir("watch-mux-a");
        let dir_b = crate::shared::test_dir("watch-mux-b");

        let mut leases_a = Vec::new();
        for _ in 0..16 {
            let target = [(dir_a.clone(), None)];
            let lease = registry
                .try_subscribe_fast(&target)
                .unwrap_or_else(|| registry.subscribe_blocking(vec![dir_a.clone()]).unwrap());
            leases_a.push(lease);
        }
        let lease_b = registry.subscribe_blocking(vec![dir_b.clone()]).unwrap();

        #[cfg(not(target_os = "macos"))]
        assert_eq!(registry.watcher_creations(), 1, "16 concurrent subscriptions must share 1 OS watcher");
        #[cfg(target_os = "macos")]
        assert_eq!(
            registry.watcher_creations(),
            2,
            "macOS keeps one watcher per distinct path without cross-path purge"
        );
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
            wait_revoked(lease).await;
        }
        assert!(!lease_b.revoked.load(Ordering::Acquire), "dir_b subscriber must remain unaffected");

        // Drop half of leases_a: refcount drops from 16 to 8 synchronously via fast path.
        leases_a.truncate(8);
        assert_eq!(registry.path_refcount(&dir_a), 8);
        assert_eq!(registry.subscriber_count(), 9);

        // Drop all leases: subscribers drop synchronously and RAII cleanup removes all watched paths.
        drop(leases_a);
        drop(lease_b);
        assert_eq!(registry.subscriber_count(), 0);
        registry.wait_pending_unwatches().await;
        assert_eq!(registry.watched_path_count(), 0);

        let _ = std::fs::remove_dir_all(&dir_a);
        let _ = std::fs::remove_dir_all(&dir_b);
    }

    #[tokio::test]
    async fn registry_fails_closed_on_rescan_error_and_recovers_while_prior_lease_is_still_alive() {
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
        registry.wait_pending_unwatches().await;

        // Notify error trips all active subscribers, refuses try_subscribe_fast, and immediately
        // replaces the watcher when a new subscriber arrives while the prior lease is STILL ALIVE.
        let prior_lease = registry.subscribe_blocking(vec![dir_a.clone()]).unwrap();
        let creations_before_err = registry.watcher_creations();
        registry.inject_event(Err(notify::Error::generic("simulated buffer overflow")));
        assert!(prior_lease.revoked.load(Ordering::Acquire));
        assert!(
            registry.try_subscribe_fast(&[(dir_a.clone(), None)]).is_none(),
            "fast path must refuse admission while watcher is errored"
        );
        // Prior lease is still alive; subscribe_blocking replaces the errored watcher immediately.
        let fresh_lease = registry.subscribe_blocking(vec![dir_a.clone()]).unwrap();
        assert!(
            registry.watcher_creations() > creations_before_err,
            "subscribe_blocking must replace an errored watcher even while an old lease is still held"
        );
        assert!(!fresh_lease.revoked.load(Ordering::Acquire));
        assert_eq!(registry.path_refcount(&dir_a), 2);
        // Fresh watcher actively detects real `.git` revocation for fresh_lease.
        std::fs::write(dir_a.join(".git"), b"gitdir: /tmp/fake\n").unwrap();
        std::fs::remove_file(dir_a.join(".git")).unwrap();
        wait_revoked(&fresh_lease).await;

        drop(prior_lease);
        drop(fresh_lease);
        registry.wait_pending_unwatches().await;
        assert_eq!(registry.watched_path_count(), 0);

        let _ = std::fs::remove_dir_all(&dir_a);
        let _ = std::fs::remove_dir_all(&dir_b);
    }

    #[tokio::test]
    async fn registry_rewatches_recreated_directory_while_prior_lease_is_still_alive() {
        let registry = Arc::new(CheckoutWatcherRegistry::new());
        let parent = crate::shared::test_dir("watch-recreate-parent");
        let dir = parent.join("checkout");
        std::fs::create_dir_all(&dir).unwrap();

        let lease1 = registry.subscribe_blocking(vec![dir.clone()]).unwrap();
        // Simulate notify dropping its OS watch when the directory is deleted/moved while
        // `lease1` still holds `refcount == 1`, then physically remove and recreate `dir`.
        registry.simulate_os_watch_drop(&dir);
        let mut rm_ev = notify::Event::new(EventKind::Remove(notify::event::RemoveKind::Folder));
        rm_ev.paths.push(dir.clone());
        registry.inject_event(Ok(rm_ev));
        assert!(lease1.revoked.load(Ordering::Acquire));
        assert!(
            registry.try_subscribe_fast(&[(dir.clone(), None)]).is_none(),
            "stale path must bypass try_subscribe_fast"
        );

        let moved_aside = parent.join("checkout-old");
        std::fs::rename(&dir, &moved_aside).unwrap();
        std::fs::create_dir_all(&dir).unwrap();

        // While lease1 is still alive, lease2 must re-watch the recreated directory cleanly.
        // Without re-watching, the real `.git` revocation below would never fire because the
        // previous OS watch was dropped above.
        let lease2 = registry.subscribe_blocking(vec![dir.clone()]).unwrap();
        assert!(!lease2.revoked.load(Ordering::Acquire));
        assert_eq!(registry.path_refcount(&dir), 2);
        std::fs::write(dir.join(".git"), b"gitdir: /tmp/recreated\n").unwrap();
        std::fs::remove_file(dir.join(".git")).unwrap();
        wait_revoked(&lease2).await;

        drop(lease1);
        drop(lease2);
        registry.wait_pending_unwatches().await;
        assert_eq!(registry.watched_path_count(), 0);
        let _ = std::fs::remove_dir_all(&parent);
    }

    #[tokio::test]
    async fn registry_routes_ancestor_rename_under_watched_repo_and_windows_case_variants() {
        let registry = Arc::new(CheckoutWatcherRegistry::new());
        let repo = crate::shared::test_dir("watch-ancestor-repo");
        let dot_cn = repo.join(".codenomad");
        let wt = dot_cn.join("worktrees").join("wt1");
        std::fs::create_dir_all(&wt).unwrap();

        let lease_repo = registry.subscribe_blocking(vec![repo.clone()]).unwrap();
        let lease_wt = registry.subscribe_blocking(vec![wt.clone()]).unwrap();

        // Renaming `<repo>/.codenomad` has parent `<repo>` (which IS in `by_path`), yet must STILL
        // revoke `<repo>/.codenomad/worktrees/wt1` via the unconditional ancestor check.
        let mut rename_ev =
            notify::Event::new(EventKind::Modify(notify::event::ModifyKind::Name(notify::event::RenameMode::From)));
        rename_ev.paths.push(dot_cn.clone());
        registry.inject_event(Ok(rename_ev));
        assert!(
            lease_wt.revoked.load(Ordering::Acquire),
            "renaming <repo>/.codenomad must revoke nested worktree even when <repo> is also watched"
        );
        assert!(!lease_repo.revoked.load(Ordering::Acquire), "unrelated repo subdir rename must not trip repo itself");

        #[cfg(windows)]
        {
            // Windows case-insensitive + verbatim prefix + forward-slash normalization.
            let upper_verbatim = PathBuf::from(format!("\\\\?\\{}", wt.to_string_lossy().to_ascii_uppercase()));
            assert_eq!(WatchKey::from_path(&wt), WatchKey::from_path(&upper_verbatim));
            let forward_slashes = PathBuf::from(wt.to_string_lossy().replace('\\', "/").to_ascii_lowercase());
            assert_eq!(WatchKey::from_path(&wt), WatchKey::from_path(&forward_slashes));

            let lease_case = registry.subscribe_blocking(vec![upper_verbatim]).unwrap();
            assert_eq!(registry.path_refcount(&wt), 2, "case variants must share the same refcounted entry");
            let mut mixed_git_ev = notify::Event::new(EventKind::Remove(notify::event::RemoveKind::File));
            mixed_git_ev.paths.push(PathBuf::from(format!("{}/.GIT", wt.to_string_lossy().to_ascii_lowercase())));
            registry.inject_event(Ok(mixed_git_ev));
            assert!(lease_case.revoked.load(Ordering::Acquire), "mixed-case Windows event must trip subscriber");
            drop(lease_case);
        }

        drop(lease_repo);
        drop(lease_wt);
        registry.wait_pending_unwatches().await;
        assert_eq!(registry.watched_path_count(), 0);
        let _ = std::fs::remove_dir_all(&repo);
    }

    #[tokio::test]
    async fn registry_detects_silent_directory_identity_change_without_remove_event() {
        let registry = Arc::new(CheckoutWatcherRegistry::new());
        let parent = crate::shared::test_dir("watch-silent-identity-parent");
        let dir = parent.join("checkout");
        std::fs::create_dir_all(&dir).unwrap();
        let old_id = crate::fs_util::directory_identity(&dir).unwrap();

        let lease1 = registry.subscribe_blocking(vec![dir.clone()]).unwrap();
        // Matching in-memory identity succeeds on the syscall-free fast path.
        let fast_same = registry.try_subscribe_fast(&[(dir.clone(), Some(old_id.clone()))]);
        assert!(fast_same.is_some(), "matching directory identity should take the fast path");
        drop(fast_same);

        // Simulate Windows ReadDirectoryChangesW silently dropping its watch WITHOUT delivering
        // any Remove event, then physically replace the directory on disk with a new identity.
        registry.simulate_os_watch_drop(&dir);
        let moved_aside = parent.join("checkout-old");
        std::fs::rename(&dir, &moved_aside).unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        let new_id = crate::fs_util::directory_identity(&dir).unwrap();
        assert_ne!(old_id, new_id, "recreated directory must have a fresh directory identity");

        // No Remove event was injected; `try_subscribe_fast` must still reject the stale entry
        // because the new OwnedProof in-memory identity differs from `entry.identity`.
        assert!(
            registry.try_subscribe_fast(&[(dir.clone(), Some(new_id.clone()))]).is_none(),
            "mismatched OwnedProof identity must bypass try_subscribe_fast even without a Remove event"
        );

        // Fallback to `subscribe_blocking` detects the identity change, trips the prior `lease1`
        // armed on the old directory identity, and re-arms the OS watch on the recreated directory
        // so real `.git` revocation fires immediately for `lease2`.
        assert!(!lease1.revoked.load(Ordering::Acquire), "no Remove event was injected before re-subscribe");
        let lease2 = registry.subscribe_blocking(vec![dir.clone()]).unwrap();
        assert!(
            lease1.revoked.load(Ordering::Acquire),
            "re-arming a watch after directory identity replacement must immediately trip prior leases"
        );
        assert!(!lease2.revoked.load(Ordering::Acquire));
        assert_eq!(registry.path_refcount(&dir), 2);
        std::fs::write(dir.join(".git"), b"gitdir: /tmp/silent-recreated\n").unwrap();
        std::fs::remove_file(dir.join(".git")).unwrap();
        wait_revoked(&lease2).await;

        drop(lease1);
        drop(lease2);
        registry.wait_pending_unwatches().await;
        assert_eq!(registry.watched_path_count(), 0);
        let _ = std::fs::remove_dir_all(&parent);
    }

    #[tokio::test]
    async fn registry_marks_watched_paths_stale_when_by_path_is_empty() {
        let registry = Arc::new(CheckoutWatcherRegistry::new());
        let parent = crate::shared::test_dir("watch-watched-paths-gap");
        let dir = parent.join("checkout");
        std::fs::create_dir_all(&dir).unwrap();

        let lease1 = registry.subscribe_blocking(vec![dir.clone()]).unwrap();
        // Simulate the transient window where subscriber removal has emptied `by_path` while
        // `watched_paths` still tracks the OS watch (before deferred `release_blocking` runs).
        registry.remove_subscriber(lease1.sub_id, &lease1.watch_keys);
        assert_eq!(registry.subscriber_count(), 0);

        let mut rm_ev = notify::Event::new(EventKind::Remove(notify::event::RemoveKind::Folder));
        rm_ev.paths.push(dir.clone());
        registry.inject_event(Ok(rm_ev));

        assert!(
            registry.try_subscribe_fast(&[(dir.clone(), None)]).is_none(),
            "structural event during empty by_path window must mark watched_paths entry stale"
        );

        drop(lease1);
        registry.wait_pending_unwatches().await;
        assert_eq!(registry.watched_path_count(), 0);
        assert!(registry.subscriptions.lock().unwrap().watched_paths.is_empty());
        let _ = std::fs::remove_dir_all(&parent);
    }

    #[tokio::test]
    async fn registry_ignores_folder_create_and_metadata_on_watched_dirs_but_revokes_git_folder() {
        let registry = Arc::new(CheckoutWatcherRegistry::new());
        let parent = crate::shared::test_dir("watch-dir-revoke-filter");
        let dir = parent.join("checkout");
        std::fs::create_dir_all(&dir).unwrap();

        let lease = registry.subscribe_blocking(vec![dir.clone()]).unwrap();

        for path in [&dir, &parent] {
            let mut mkdir_ev = notify::Event::new(EventKind::Create(notify::event::CreateKind::Folder));
            mkdir_ev.paths.push(path.clone());
            registry.inject_event(Ok(mkdir_ev));

            let mut meta_ev = notify::Event::new(EventKind::Modify(notify::event::ModifyKind::Metadata(
                notify::event::MetadataKind::Any,
            )));
            meta_ev.paths.push(path.clone());
            registry.inject_event(Ok(meta_ev));
        }

        assert!(
            !lease.revoked.load(Ordering::Acquire),
            "folder create and metadata events on watched dir or ancestor must not revoke lease"
        );

        let mut git_dir_ev = notify::Event::new(EventKind::Create(notify::event::CreateKind::Folder));
        git_dir_ev.paths.push(dir.join(".git"));
        registry.inject_event(Ok(git_dir_ev));

        assert!(
            lease.revoked.load(Ordering::Acquire),
            "creating a .git directory inside a watched checkout must still revoke lease"
        );

        drop(lease);
        registry.wait_pending_unwatches().await;
        assert_eq!(registry.watched_path_count(), 0);
        let _ = std::fs::remove_dir_all(&parent);
    }
}
