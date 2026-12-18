use std::{
    path::PathBuf,
    sync::{
        Arc, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
};

use tokio::sync::Notify;

use super::{
    CheckoutWatcherRegistry, WatcherLease,
    state::{Subscriber, WatchEntry, WatchKey},
};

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

impl CheckoutWatcherRegistry {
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
            let needs_watch = match state.entries.get(key) {
                None => true,
                Some(entry) => {
                    !state.has_live_watch(key)
                        || is_stale
                        || crate::fs_util::directory_identity(os_path)
                            .ok()
                            .is_none_or(|id| entry.identity.as_deref() != Some(id.as_str()))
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
}
