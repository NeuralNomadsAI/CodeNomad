//! Pruning Location preparation v1, backend side, after the reference
//! `opencode/desktop-plugin-readiness.ts` (`ownReadiness`): a fresh challenge
//! `<lease>.prepare/<nonce>.json` = `{version:1,nonce,lease,directory,expires}`
//! is answered by the daemon-loaded follower with `<nonce>.ack` (the same fields
//! plus `incarnation`) once it registered for that exact Location, and an owned
//! `<incarnation>.scope` record `{version:1,directory,incarnation}` beside the
//! lease. Missing proof fails closed within the five-second budget.

use crate::extensions::artifact;
use notify::{RecursiveMode, Watcher as _};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, SystemTime},
};
use tokio::sync::Notify;

pub const WAIT: Duration = Duration::from_secs(5);
const MAX_BYTES: u64 = 8_192;
const MAX_PENDING: usize = 32;
const MAX_CACHED_LOCATIONS: usize = 64;
const EXPIRY: Duration = Duration::from_secs(15);
const UNSUPPORTED: &str = "Pruning Location readiness timed out or unsupported";

fn now_ms() -> i64 {
    crate::shared::now_ms() as i64
}
pub fn uuid(value: &str) -> bool {
    let groups: Vec<_> = value.split('-').collect();
    groups.len() == 5
        && groups
            .iter()
            .zip([8, 4, 4, 4, 12])
            .all(|(g, n)| g.len() == n && g.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
}
fn lease_name(name: &str) -> bool {
    name.strip_suffix(".lease").is_some_and(uuid)
}
/// `isReadinessDirectory`: non-empty, at most 4,096 UTF-8 bytes, no NUL, POSIX or Win32 absolute.
pub fn readiness_directory(directory: &str) -> bool {
    let bytes = directory.as_bytes();
    let win32 =
        bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && matches!(bytes[2], b'\\' | b'/')
            || directory.starts_with("\\\\")
            || directory.starts_with("//");
    !directory.is_empty()
        && bytes.len() <= 4096
        && !directory.contains('\0')
        && (directory.starts_with('/') || directory.starts_with('\\') || win32)
}
fn keys(value: &Value) -> Vec<String> {
    let mut k: Vec<_> = value.as_object().map(|o| o.keys().cloned().collect()).unwrap_or_default();
    k.sort();
    k
}
/// `request(value)`: version 1, UUID nonce, lease name, Location and a live integer deadline.
fn request(value: &Value) -> bool {
    let now = now_ms();
    value.is_object()
        && value["version"] == 1
        && value["nonce"].as_str().is_some_and(uuid)
        && value["lease"].as_str().is_some_and(lease_name)
        && value["directory"].as_str().is_some_and(readiness_directory)
        && value["expires"]
            .as_i64()
            .is_some_and(|e| e.abs() < (1 << 53) && e > now && e <= now + WAIT.as_millis() as i64)
}

fn plain_directory(path: &Path) -> Result<(), String> {
    artifact::directory_identity(path).map(|_| ()).ok_or_else(|| "Invalid readiness directory".into())
}
fn live_lease(lease: &Path) -> bool {
    let Ok(Some(meta)) = artifact::single_regular(lease) else { return false };
    let Ok(modified) = meta.modified() else { return false };
    let now = SystemTime::now();
    match now.duration_since(modified) {
        Ok(age) => age < EXPIRY,
        // Tolerates a filesystem timestamp up to one second ahead.
        Err(ahead) => ahead.duration() <= Duration::from_secs(1),
    }
}
fn read(path: &Path) -> Option<Value> {
    serde_json::from_slice(&artifact::read_bounded(path, MAX_BYTES).ok()??).ok()
}
fn read_with_identity(path: &Path) -> Option<(Value, artifact::Identity)> {
    let (bytes, identity) = artifact::read_bounded_identity(path, MAX_BYTES).ok()??;
    Some((serde_json::from_slice(&bytes).ok()?, identity))
}

/// Exclusive creation acquires cleanup ownership through the retained handle.
struct Owned(PathBuf, File);
impl Owned {
    fn create(path: PathBuf, content: &str) -> io::Result<Self> {
        let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&path)?;
        let owned = Owned(path, file.try_clone()?);
        file.write_all(content.as_bytes())?;
        Ok(owned)
    }
}
impl Drop for Owned {
    fn drop(&mut self) {
        // A replacement at the same name keeps its own owner.
        if artifact::names(&self.1, &self.0) {
            let _ = fs::remove_file(&self.0);
        }
    }
}

enum WatcherState {
    Idle,
    Active { _watcher: notify::RecommendedWatcher },
    FailedUntil(tokio::time::Instant),
}

struct CachedLocation {
    endpoint: Weak<crate::opencode::Endpoint>,
    incarnation: String,
    scope_identity: artifact::Identity,
    last_used: tokio::time::Instant,
}

/// One owner per backend pruning lease; `close` drains requests before the lease goes.
pub struct Owner {
    lease: PathBuf,
    created: Mutex<Option<artifact::Identity>>,
    pending: AtomicUsize,
    closed: AtomicBool,
    ack_notify: Arc<Notify>,
    watcher: Mutex<WatcherState>,
    cached: Mutex<HashMap<String, CachedLocation>>,
    #[cfg(test)]
    fallback_delay: Option<Duration>,
}

struct Pending<'a>(&'a AtomicUsize);
impl Drop for Pending<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Owner {
    pub fn new(lease: PathBuf) -> Self {
        Owner {
            lease,
            created: Mutex::new(None),
            pending: AtomicUsize::new(0),
            closed: AtomicBool::new(false),
            ack_notify: Arc::new(Notify::new()),
            watcher: Mutex::new(WatcherState::Idle),
            cached: Mutex::new(HashMap::new()),
            #[cfg(test)]
            fallback_delay: None,
        }
    }
    #[cfg(test)]
    pub(super) fn with_fallback_delay(mut self, delay: Duration) -> Self {
        self.fallback_delay = Some(delay);
        self
    }
    #[cfg(test)]
    pub(super) fn watcher_active(&self) -> bool {
        matches!(*self.watcher.lock().unwrap(), WatcherState::Active { .. })
    }
    fn folder(&self) -> PathBuf {
        let mut name = self.lease.as_os_str().to_owned();
        name.push(".prepare");
        name.into()
    }

    fn ensure_watcher(&self, parent: &Path, folder: &Path) {
        let mut guard = self.watcher.lock().unwrap();
        if self.closed.load(Ordering::SeqCst) {
            return;
        }
        match &*guard {
            WatcherState::Active { .. } => return,
            WatcherState::FailedUntil(until) if tokio::time::Instant::now() < *until => return,
            WatcherState::Idle | WatcherState::FailedUntil(_) => {}
        }
        let notify = self.ack_notify.clone();
        let backoff = || WatcherState::FailedUntil(tokio::time::Instant::now() + Duration::from_secs(5));
        let Ok(mut watcher) = notify::recommended_watcher(move |res: notify::Result<notify::Event>| match res {
            Ok(event) => {
                let relevant = event.paths.is_empty()
                    || event
                        .paths
                        .iter()
                        .any(|p| p.extension().and_then(|e| e.to_str()).is_some_and(|e| matches!(e, "ack" | "scope")));
                if relevant {
                    notify.notify_waiters();
                }
            }
            // Rescan/overflow errors may have dropped an `.ack`/`.scope` event; wake waiters to re-read.
            Err(_) => notify.notify_waiters(),
        }) else {
            *guard = backoff();
            return;
        };
        if watcher.watch(parent, RecursiveMode::NonRecursive).is_ok()
            && watcher.watch(folder, RecursiveMode::NonRecursive).is_ok()
        {
            *guard = WatcherState::Active { _watcher: watcher };
        } else {
            *guard = backoff();
        }
    }

    /// A fresh challenge for one caller-authorized Location; returns the echoed ACK.
    #[cfg(test)]
    pub async fn prepare(&self, location: &str, deadline: tokio::time::Instant) -> Result<Value, String> {
        self.prepare_while(None, location, deadline, || true).await
    }

    fn record_cached(
        &self,
        endpoint: &Arc<crate::opencode::Endpoint>,
        location: &str,
        incarnation: &str,
        scope_identity: artifact::Identity,
    ) {
        if self.closed.load(Ordering::SeqCst) {
            return;
        }
        let mut cached = self.cached.lock().unwrap();
        if self.closed.load(Ordering::SeqCst) {
            cached.clear();
            return;
        }
        cached.retain(|_, entry| entry.endpoint.strong_count() > 0);
        if !cached.contains_key(location)
            && cached.len() >= MAX_CACHED_LOCATIONS
            && let Some(oldest) = cached.iter().min_by_key(|(_, entry)| entry.last_used).map(|(dir, _)| dir.clone())
        {
            cached.remove(&oldest);
        }
        cached.insert(
            location.to_owned(),
            CachedLocation {
                endpoint: Arc::downgrade(endpoint),
                incarnation: incarnation.to_owned(),
                scope_identity,
                last_used: tokio::time::Instant::now(),
            },
        );
    }

    /// Fast hot-path check: returns true when `(endpoint, location)` already completed a presence
    /// challenge on this lease AND the parent directory, live lease, and exact `<incarnation>.scope`
    /// file identity still hold on disk. Stale entries are evicted immediately.
    pub async fn check_cached(&self, endpoint: &Arc<crate::opencode::Endpoint>, location: &str) -> bool {
        if self.closed.load(Ordering::SeqCst) {
            return false;
        }
        let (incarnation, scope_identity) = {
            let mut cached = self.cached.lock().unwrap();
            let Some(entry) = cached.get_mut(location) else {
                return false;
            };
            match entry.endpoint.upgrade() {
                Some(ep) if Arc::ptr_eq(&ep, endpoint) => {
                    entry.last_used = tokio::time::Instant::now();
                    (entry.incarnation.clone(), entry.scope_identity)
                }
                Some(_) => return false,
                None => {
                    cached.remove(location);
                    return false;
                }
            }
        };
        let lease = self.lease.clone();
        let scope_path = lease.with_file_name(format!("{incarnation}.scope"));
        let valid = tokio::task::spawn_blocking(move || {
            let Some(parent) = lease.parent() else {
                return false;
            };
            plain_directory(parent).is_ok()
                && live_lease(&lease)
                && artifact::single_regular_identity(&scope_path).ok().flatten() == Some(scope_identity)
        })
        .await
        .unwrap_or(false);
        if !valid {
            let mut cached = self.cached.lock().unwrap();
            if cached.get(location).is_some_and(|entry| {
                entry.incarnation == incarnation && entry.endpoint.upgrade().is_none_or(|ep| Arc::ptr_eq(&ep, endpoint))
            }) {
                cached.remove(location);
            }
            return false;
        }
        !self.closed.load(Ordering::SeqCst)
    }

    /// Evicts any cached readiness entry for `(endpoint, location)` so the next caller runs a fresh
    /// catalogue poll and presence challenge.
    pub fn invalidate_cached(&self, endpoint: &Arc<crate::opencode::Endpoint>, location: &str) {
        let mut cached = self.cached.lock().unwrap();
        if cached
            .get(location)
            .is_some_and(|entry| entry.endpoint.upgrade().is_none_or(|ep| Arc::ptr_eq(&ep, endpoint)))
        {
            cached.remove(location);
        }
    }

    /// Runs a fresh presence challenge while `still_valid()` holds, aborting and deleting the
    /// challenge file immediately if caller authority (workspace, endpoint, or deletion fences)
    /// is lost (TS `desktop-plugin-readiness.ts:118-164`).
    pub async fn prepare_while(
        &self,
        endpoint: Option<&Arc<crate::opencode::Endpoint>>,
        location: &str,
        deadline: tokio::time::Instant,
        still_valid: impl Fn() -> bool,
    ) -> Result<Value, String> {
        let expires_at = deadline.min(tokio::time::Instant::now() + WAIT);
        let check = || {
            if self.closed.load(Ordering::SeqCst) {
                return Err("Readiness lease closed".to_owned());
            }
            if !still_valid() {
                return Err("Readiness caller authority lost".to_owned());
            }
            if tokio::time::Instant::now() >= expires_at { Err(UNSUPPORTED.to_owned()) } else { Ok(()) }
        };
        check()?;
        if self.pending.fetch_add(1, Ordering::SeqCst) >= MAX_PENDING {
            self.pending.fetch_sub(1, Ordering::SeqCst);
            return Err("Too many readiness requests".into());
        }
        let _pending = Pending(&self.pending);
        let nonce = uuid::Uuid::new_v4().to_string();
        let lease = self.lease.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_owned();
        let expires = now_ms() + expires_at.saturating_duration_since(tokio::time::Instant::now()).as_millis() as i64;
        let value = json!({"version":1,"nonce":nonce,"lease":lease,"directory":location,"expires":expires});
        if !request(&value) {
            return Err("Invalid readiness Location".into());
        }
        // The reference's JSON.stringify field order.
        let content = format!(
            "{{\"version\":1,\"nonce\":{},\"lease\":{},\"directory\":{},\"expires\":{expires}}}",
            json!(nonce),
            json!(lease),
            json!(location)
        );
        if content.len() as u64 > MAX_BYTES {
            return Err("Readiness Location exceeds limit".into());
        }
        let folder = self.folder();
        let parent = self.lease.parent().ok_or("Invalid readiness directory")?;
        plain_directory(parent)?;
        match fs::create_dir(&folder) {
            Ok(()) => *self.created.lock().unwrap() = artifact::directory_identity(&folder),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.to_string()),
        }
        plain_directory(&folder)?;
        if !live_lease(&self.lease) {
            return Err("Readiness lease expired".into());
        }
        check()?;
        self.ensure_watcher(parent, &folder);
        let _owned = Owned::create(folder.join(format!("{nonce}.json")), &content).map_err(|e| e.to_string())?;
        let ack_file = folder.join(format!("{nonce}.ack"));
        let mut attempt = 0u32;
        loop {
            check()?;
            if !live_lease(&self.lease) {
                return Err("Readiness lease expired".into());
            }
            let notified = self.ack_notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if let Some(ack) = read(&ack_file)
                && keys(&ack) == ["directory", "expires", "incarnation", "lease", "nonce", "version"]
                && request(&ack)
                && ack["incarnation"].as_str().is_some_and(uuid)
                && ["version", "nonce", "lease", "directory", "expires"].iter().all(|k| ack[k] == value[k])
            {
                let incarnation = ack["incarnation"].as_str().unwrap();
                let scope_path = self.lease.with_file_name(format!("{incarnation}.scope"));
                if let Some((scope, scope_identity)) = read_with_identity(&scope_path)
                    && keys(&scope) == ["directory", "incarnation", "version"]
                    && scope["version"] == 1
                    && scope["incarnation"] == incarnation
                    && scope["directory"] == location
                {
                    if let Some(endpoint) = endpoint {
                        self.record_cached(endpoint, location, incarnation, scope_identity);
                    }
                    return Ok(ack);
                }
            }
            let remaining = expires_at.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() || now_ms() >= expires {
                return Err(UNSUPPORTED.into());
            }
            let delay = match attempt {
                0..=3 => Duration::from_millis(10),
                4..=7 => Duration::from_millis(25),
                _ => Duration::from_millis(50),
            };
            #[cfg(test)]
            let delay = self.fallback_delay.unwrap_or(delay);
            tokio::select! {
                biased;
                _ = &mut notified => {}
                _ = tokio::time::sleep(delay.min(remaining)) => {
                    attempt = attempt.saturating_add(1);
                }
            }
        }
    }

    /// Stops admission, joins pending requests, then removes our own empty folder.
    pub async fn close(&self) -> Result<(), String> {
        self.closed.store(true, Ordering::SeqCst);
        self.cached.lock().unwrap().clear();
        self.ack_notify.notify_waiters();
        let mut drained = false;
        for _ in 0..120 {
            if self.pending.load(Ordering::SeqCst) == 0 {
                drained = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        *self.watcher.lock().unwrap() = WatcherState::Idle;
        let folder = self.folder();
        let created = *self.created.lock().unwrap();
        let mut remove_err = None;
        if created.is_some() {
            match tokio::task::spawn_blocking(move || -> Result<(), String> {
                if artifact::directory_identity(&folder) == created {
                    match fs::remove_dir(&folder) {
                        Ok(()) => Ok(()),
                        Err(e)
                            if matches!(
                                e.kind(),
                                std::io::ErrorKind::NotFound
                                    | std::io::ErrorKind::DirectoryNotEmpty
                                    | std::io::ErrorKind::AlreadyExists
                            ) =>
                        {
                            Ok(())
                        }
                        Err(e) => Err(e.to_string()),
                    }
                } else {
                    Ok(())
                }
            })
            .await
            {
                Ok(Ok(())) => {}
                Ok(Err(e)) => remove_err = Some(e),
                Err(e) => remove_err = Some(e.to_string()),
            }
        }
        if let Some(err) = remove_err {
            return Err(err);
        }
        if !drained {
            return Err("Timed out waiting for pending plugin readiness requests".into());
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "readiness_tests.rs"]
mod tests;
