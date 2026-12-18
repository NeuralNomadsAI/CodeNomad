use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use notify::RecommendedWatcher;
#[cfg(not(target_os = "macos"))]
use notify::Watcher;
use tokio::sync::Notify;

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
pub(super) struct WatchKey(String);

#[cfg(not(windows))]
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct WatchKey(PathBuf);

impl WatchKey {
    pub(super) fn from_path(path: &Path) -> Self {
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

    pub(super) fn is_strict_descendant_of(&self, ancestor: &Self) -> bool {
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
pub(super) struct Subscriber {
    pub(super) revoked: Arc<AtomicBool>,
    pub(super) notify: Arc<Notify>,
}

impl Subscriber {
    pub(super) fn trip(&self) {
        if !self.revoked.swap(true, Ordering::AcqRel) {
            self.notify.notify_waiters();
        }
    }
}

#[derive(Default)]
pub(super) struct SubscriptionMap {
    pub(super) all: HashMap<u64, Subscriber>,
    pub(super) by_path: HashMap<WatchKey, Vec<u64>>,
    /// Every path currently watched (or being watched) by the OS watcher, even while `by_path`
    /// is transiently empty during deferred `unsubscribe` or between `watch_in_state` and
    /// `insert_subscriber`.
    pub(super) watched_paths: HashSet<WatchKey>,
    pub(super) errored: bool,
    pub(super) error_epoch: u64,
    pub(super) stale_paths: HashSet<WatchKey>,
}

pub(super) struct WatchEntry {
    pub(super) os_path: PathBuf,
    pub(super) refcount: usize,
    pub(super) watched: bool,
    pub(super) identity: Option<String>,
    /// On macOS, `FsEventWatcher` stops and purges its device event stream on every `watch`/`unwatch`
    /// mutation. Keeping one watcher per watched path prevents mutating path B from creating a
    /// blind window for active guards on path A while still multiplexing concurrent guards on the
    /// same path.
    #[cfg(target_os = "macos")]
    pub(super) watcher: Option<RecommendedWatcher>,
}

#[derive(Default)]
pub(super) struct WatcherState {
    #[cfg(not(target_os = "macos"))]
    pub(super) watcher: Option<RecommendedWatcher>,
    pub(super) entries: HashMap<WatchKey, WatchEntry>,
}

impl WatcherState {
    pub(super) fn has_live_watch(&self, key: &WatchKey) -> bool {
        #[cfg(not(target_os = "macos"))]
        {
            self.watcher.is_some() && self.entries.get(key).is_some_and(|e| e.refcount > 0 && e.watched)
        }
        #[cfg(target_os = "macos")]
        {
            self.entries.get(key).is_some_and(|e| e.refcount > 0 && e.watched && e.watcher.is_some())
        }
    }

    pub(super) fn unwatch_entry(&mut self, key: &WatchKey) {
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

    pub(super) fn reset_all_watchers(&mut self) {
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
