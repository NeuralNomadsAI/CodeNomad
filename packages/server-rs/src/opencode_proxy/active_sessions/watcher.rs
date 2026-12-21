//! Shared process-wide OS watcher multiplexed across concurrent `/api/session/active`
//! checkout-revocation guards, with per-path reference counting, RAII `Drop` cleanup, and
//! fail-closed handling for watcher errors and overflow/`Rescan` events.
mod dispatch;
mod guard;
mod state;
mod subscribe;
#[cfg(test)]
mod tests;

use std::{
    path::Path,
    sync::{
        Arc, LazyLock, Mutex, PoisonError,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
};

use notify::{RecursiveMode, Watcher};
use tokio::sync::Notify;

use crate::shared::panic_guard::Lock;

use dispatch::dispatch_event;
pub(super) use guard::ActiveCheckoutGuard;
use state::{SubscriptionMap, WatchKey, WatcherState};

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

// Tokio may discard a blocking task before it starts during runtime shutdown.
// The queued closure must already own both the path release and its completion.
struct PendingUnwatch {
    registry: Arc<CheckoutWatcherRegistry>,
    keys: Vec<WatchKey>,
}

impl Drop for PendingUnwatch {
    fn drop(&mut self) {
        struct Done<'a>(&'a CheckoutWatcherRegistry);
        impl Drop for Done<'_> {
            fn drop(&mut self) {
                if self.0.pending_unwatches.fetch_sub(1, Ordering::AcqRel) == 1 {
                    self.0.unwatch_done.notify_waiters();
                }
            }
        }
        let _done = Done(&self.registry);
        self.registry.release_blocking(&self.keys);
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
            self.pending_unwatches.fetch_add(1, Ordering::AcqRel);
            let pending = PendingUnwatch { registry: Arc::clone(self), keys: watch_keys };
            handle.spawn_blocking(move || drop(pending));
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
