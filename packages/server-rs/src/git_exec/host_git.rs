//! Process-wide host Git binary availability cache shared across `git_exec`, `worktrees`,
//! and `opencode` session-list authorization.
use std::{
    sync::{Arc, LazyLock, Mutex},
    time::Duration,
};
use tokio::sync::Semaphore;

pub(crate) const HOST_GIT_CACHE_TTL: Duration = Duration::from_secs(10);
pub(crate) static HOST_GIT_PROBE_SLOTS: LazyLock<Arc<Semaphore>> = LazyLock::new(|| Arc::new(Semaphore::new(2)));
pub(crate) static HOST_GIT_CACHE: LazyLock<Arc<HostGitCache>> =
    LazyLock::new(|| Arc::new(HostGitCache::new(HOST_GIT_CACHE_TTL)));

pub(crate) type HostGitProbeFlight =
    futures_util::future::Shared<futures_util::future::BoxFuture<'static, Option<Result<bool, ()>>>>;

#[derive(Clone, Copy)]
struct HostGitCacheEntry {
    available: bool,
    at: std::time::Instant,
}

struct HostGitCacheState {
    generation: u64,
    next_flight_id: u64,
    entry: Option<HostGitCacheEntry>,
    inflight: Option<(u64, HostGitProbeFlight)>,
}

impl HostGitCacheState {
    fn fresh(&self, ttl: Duration) -> Option<bool> {
        self.entry.filter(|e| e.at.elapsed() < ttl).map(|e| e.available)
    }
}

pub(crate) struct HostGitCache {
    ttl: Duration,
    state: Mutex<HostGitCacheState>,
}

pub(crate) enum HostGitLookup {
    Hit(bool),
    InFlight(HostGitProbeFlight),
}

impl HostGitCache {
    pub(crate) fn new(ttl: Duration) -> Self {
        Self {
            ttl,
            state: Mutex::new(HostGitCacheState { generation: 0, next_flight_id: 0, entry: None, inflight: None }),
        }
    }

    pub(crate) fn generation(&self) -> u64 {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).generation
    }

    pub(crate) fn peek(&self) -> Option<bool> {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).fresh(self.ttl)
    }

    pub(crate) fn record_available_if_current(&self, expected_gen: u64) {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if guard.generation == expected_gen {
            // A successful rev-parse supersedes any pending git --version probe.
            guard.inflight = None;
            guard.entry = Some(HostGitCacheEntry { available: true, at: std::time::Instant::now() });
        }
    }

    pub(crate) fn invalidate(&self) {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.generation = guard.generation.wrapping_add(1);
        guard.entry = None;
        guard.inflight = None;
    }

    #[cfg(test)]
    pub(crate) fn cached(&self) -> Option<bool> {
        self.peek()
    }

    pub(crate) fn get_or_start<F, Fut>(self: &Arc<Self>, probe: F) -> HostGitLookup
    where
        F: FnOnce() -> Fut + Send + 'static,
        Fut: std::future::Future<Output = Result<bool, ()>> + Send + 'static,
    {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(available) = guard.fresh(self.ttl) {
            return HostGitLookup::Hit(available);
        }
        if let Some((_, existing)) = guard.inflight.as_ref() {
            return HostGitLookup::InFlight(existing.clone());
        }
        use futures_util::FutureExt;
        guard.next_flight_id = guard.next_flight_id.wrapping_add(1);
        let flight_id = guard.next_flight_id;
        let start_gen = guard.generation;
        let cache = Arc::clone(self);
        let (tx, rx) = tokio::sync::oneshot::channel();
        let shared: HostGitProbeFlight = async move { rx.await.unwrap_or(Some(Err(()))) }.boxed().shared();
        struct FlightGuard {
            cache: Arc<HostGitCache>,
            flight_id: u64,
        }
        impl Drop for FlightGuard {
            fn drop(&mut self) {
                let mut guard = self.cache.state.lock().unwrap_or_else(|e| e.into_inner());
                if guard.inflight.as_ref().is_some_and(|(id, _)| *id == self.flight_id) {
                    guard.inflight = None;
                }
            }
        }
        guard.inflight = Some((flight_id, shared.clone()));
        drop(guard);
        let flight_guard = FlightGuard { cache: Arc::clone(&cache), flight_id };

        tokio::spawn(async move {
            let _flight_guard = flight_guard;
            let outcome = probe().await;
            let published = {
                let mut guard = cache.state.lock().unwrap_or_else(|e| e.into_inner());
                if guard.generation != start_gen {
                    None
                } else if guard.inflight.as_ref().is_some_and(|(id, _)| *id == flight_id) {
                    guard.inflight = None;
                    if let Ok(available) = outcome {
                        guard.entry = Some(HostGitCacheEntry { available, at: std::time::Instant::now() });
                    }
                    Some(outcome)
                } else {
                    guard.fresh(cache.ttl).map(Ok)
                }
            };
            let _ = tx.send(published);
        });
        HostGitLookup::InFlight(shared)
    }
}

/// Immediately clears the cached `host_git_available` probe result (for example when any Git
/// invocation observes `ErrorKind::NotFound`).
pub(crate) fn invalidate_host_git_cache() {
    HOST_GIT_CACHE.invalidate();
}

/// Snapshot the current `HOST_GIT_CACHE` generation before running a Git probe so its completion
/// can populate the cache only if no invalidation occurred in the meantime.
pub(crate) fn host_git_cache_generation() -> u64 {
    HOST_GIT_CACHE.generation()
}

/// Populate `HOST_GIT_CACHE` as available when a Git probe in `worktrees/inventory` succeeded
/// without an intervening invalidation, avoiding a redundant `git --version` spawn.
pub(crate) fn record_host_git_available_if_current(expected_gen: u64) {
    HOST_GIT_CACHE.record_available_if_current(expected_gen);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn missing_git_invalidates_host_git_cache_and_fences_prior_generation() {
        let _serial = crate::git_exec::test_git_serial().await;
        invalidate_host_git_cache();
        let gen_before = host_git_cache_generation();
        record_host_git_available_if_current(gen_before);
        assert_eq!(HOST_GIT_CACHE.cached(), Some(true));

        let err = super::super::missing_git();
        assert!(super::super::is_missing_git(&err));
        assert_eq!(HOST_GIT_CACHE.cached(), None, "missing_git must clear HOST_GIT_CACHE");

        record_host_git_available_if_current(gen_before);
        assert_eq!(HOST_GIT_CACHE.cached(), None, "stale generation must not repopulate HOST_GIT_CACHE");
    }
}
