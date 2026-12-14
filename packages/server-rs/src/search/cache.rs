//! Port of `filesystem/search-cache.ts`: one candidate list per root for a
//! single scope (`type\0lowercased query`), 30 s TTL, scans coalesced per
//! `root\0scope`, at most two scans at once (busy otherwise), and an
//! invalidation that keeps a running scan from filling the cache.
//!
//! The reference clears a root when a workspace on it is reserved or removed
//! (`manager.ts`). Here each scan and cache entry records the workspaces open
//! on its root (`owners`); a different set when it is read or filled means a
//! workspace was opened or closed there since, which clears it the same way.
use futures_util::future::{BoxFuture, FutureExt, Shared};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use uuid::Uuid;

pub const TTL_MS: u64 = 30_000;
const MAX_ACTIVE_SCANS: usize = 2;

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub name: String,
    pub path: String,
    pub absolute_path: String,
    #[serde(rename = "type")]
    pub kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    pub modified_at: String,
}

pub type Entries = Arc<Vec<Entry>>;
type Scan = Shared<BoxFuture<'static, Result<Entries, String>>>;

#[derive(Debug, PartialEq)]
pub enum Failure {
    /// `WorkspaceSearchBusyError`.
    Busy,
    /// Any other scan failure; the root's cache is cleared.
    Failed(String),
}
pub const BUSY_MESSAGE: &str = "File search is busy; retry after the current scans finish";

struct Cached {
    scope: String,
    expires_at: u64,
    owners: Vec<Uuid>,
    candidates: Entries,
    links: LinkedRoots,
}
struct Pending {
    root: PathBuf,
    scope: String,
    valid: bool,
    owners: Vec<Uuid>,
    scan: Scan,
    links: LinkedRoots,
}

// Register a link before reading its target, so a save racing the scan
// invalidates the same dependencies as a save after publication.
#[derive(Clone, Default)]
pub(super) struct LinkedRoots(Arc<Mutex<HashSet<PathBuf>>>);

impl LinkedRoots {
    const LIMIT: usize = 1024;

    pub fn record(&self, path: &Path) {
        let mut roots = self.0.lock().unwrap();
        if roots.len() < Self::LIMIT {
            roots.insert(path.to_owned());
        }
    }

    fn affected(&self, changed: &impl Fn(&Path) -> bool) -> bool {
        let roots = self.0.lock().unwrap();
        // Saturated scans cannot rule out a dependency on the changed path.
        roots.len() == Self::LIMIT || roots.iter().any(|root| changed(root))
    }
}
#[derive(Default)]
struct State {
    cache: HashMap<PathBuf, Cached>,
    pending: HashMap<Uuid, Pending>,
}

#[derive(Clone, Default)]
pub struct Cache(Arc<Mutex<State>>);

pub use crate::shared::now_ms;

impl Cache {
    /// `getWorkspaceCandidates`.
    pub fn get(&self, root: &Path, scope: &str, owners: &[Uuid], now: u64) -> Option<Entries> {
        let mut state = self.0.lock().unwrap();
        let cached = state.cache.get(root).filter(|c| c.scope == scope)?;
        if cached.expires_at <= now || cached.owners != owners {
            state.cache.remove(root);
            return None;
        }
        Some(cached.candidates.clone())
    }

    /// `refreshWorkspaceCandidates`: the builder runs detached from the caller,
    /// so a disconnected client neither cancels the scan nor leaks its slot.
    pub(super) async fn refresh<F>(
        &self,
        root: &Path,
        scope: &str,
        owners: Vec<Uuid>,
        now: Option<u64>,
        builder: impl FnOnce(LinkedRoots) -> F + Send + 'static,
    ) -> Result<Entries, Failure>
    where
        F: std::future::Future<Output = Result<Vec<Entry>, String>> + Send + 'static,
    {
        let scan = {
            let mut state = self.0.lock().unwrap();
            if let Some(pending) =
                state.pending.values().find(|p| p.valid && p.root == root && p.scope == scope && p.owners == owners)
            {
                pending.scan.clone()
            } else {
                if state.pending.len() >= MAX_ACTIVE_SCANS {
                    return Err(Failure::Busy);
                }
                let this = self.clone();
                // A stale scan still occupies a slot, but its replacement owns a distinct result.
                let id = Uuid::new_v4();
                let links = LinkedRoots::default();
                let scan_links = links.clone();
                let task = tokio::spawn(async move {
                    let result = builder(scan_links).await.map(Arc::new);
                    let mut state = this.0.lock().unwrap();
                    if let Some(pending) = state.pending.remove(&id).filter(|p| p.valid) {
                        if let Ok(candidates) = &result {
                            state.cache.insert(
                                pending.root,
                                Cached {
                                    scope: pending.scope,
                                    expires_at: now.unwrap_or_else(now_ms) + TTL_MS,
                                    owners: pending.owners,
                                    candidates: candidates.clone(),
                                    links: pending.links,
                                },
                            );
                        } else {
                            state.cache.remove(&pending.root);
                        }
                    }
                    result
                });
                let scan = async move { task.await.unwrap_or_else(|e| Err(format!("File search failed: {e}"))) }
                    .boxed()
                    .shared();
                state.pending.insert(
                    id,
                    Pending {
                        root: root.to_path_buf(),
                        scope: scope.to_owned(),
                        valid: true,
                        owners,
                        scan: scan.clone(),
                        links,
                    },
                );
                scan
            }
        };
        scan.await.map_err(Failure::Failed)
    }

    pub fn invalidate(&self, affected: impl Fn(&Path) -> bool) {
        let mut state = self.0.lock().unwrap();
        for pending in state.pending.values_mut() {
            if affected(&pending.root) || pending.links.affected(&affected) {
                pending.valid = false;
            }
        }
        state.cache.retain(|root, cached| !affected(root) && !cached.links.affected(&affected));
    }

    /// Marks a root's running scans stale when its open workspaces changed.
    pub fn observe(&self, root: &Path, owners: &[Uuid]) {
        let mut state = self.0.lock().unwrap();
        for pending in state.pending.values_mut() {
            if pending.root == root && pending.owners != owners {
                pending.valid = false;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::oneshot;

    fn entry(name: &str) -> Entry {
        Entry {
            name: name.into(),
            path: name.into(),
            absolute_path: format!("/tmp/{name}"),
            kind: "file",
            size: Some(1),
            modified_at: "2026-01-01T00:00:00.000Z".into(),
        }
    }
    fn gated()
    -> (oneshot::Sender<Vec<Entry>>, impl std::future::Future<Output = Result<Vec<Entry>, String>> + Send + 'static)
    {
        let (tx, rx) = oneshot::channel();
        (tx, async move { Ok(rx.await.unwrap()) })
    }
    fn root(name: &str) -> PathBuf {
        PathBuf::from(name)
    }

    #[tokio::test]
    async fn coalesces_scans_bounds_parallel_io_and_does_not_refill_an_invalidated_cache() {
        let cache = Cache::default();
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (release, gate) = gated();
        let gate = gate.shared();
        let build = |calls: Arc<std::sync::atomic::AtomicUsize>, gate: Shared<_>| async move {
            calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            gate.await
        };
        let (c1, c2, c3) = (cache.clone(), cache.clone(), cache.clone());
        let (b1, b2, b3) = (
            build(calls.clone(), gate.clone()),
            build(calls.clone(), gate.clone()),
            build(calls.clone(), gate.clone()),
        );
        let first = tokio::spawn(async move { c1.refresh(&root("/workspace-one"), "a", vec![], None, |_| b1).await });
        tokio::task::yield_now().await;
        let duplicate =
            tokio::spawn(async move { c2.refresh(&root("/workspace-one"), "a", vec![], None, |_| b2).await });
        let second = tokio::spawn(async move { c3.refresh(&root("/workspace-two"), "b", vec![], None, |_| b3).await });
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }
        assert_eq!(cache.0.lock().unwrap().pending.len(), 2);
        assert_eq!(
            cache.refresh(&root("/workspace-three"), "c", vec![], None, |_| async { Ok(vec![]) }).await,
            Err(Failure::Busy)
        );
        cache.invalidate(|r| r == Path::new("/workspace-one"));
        release.send(vec![entry("needle")]).unwrap();
        let (a, b, c) =
            (first.await.unwrap().unwrap(), duplicate.await.unwrap().unwrap(), second.await.unwrap().unwrap());
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2, "the duplicate shares the scan");
        assert_eq!((a[0].name.as_str(), b[0].name.as_str(), c[0].name.as_str()), ("needle", "needle", "needle"));
        assert!(cache.get(&root("/workspace-one"), "a", &[], now_ms()).is_none());
        assert_eq!(cache.get(&root("/workspace-two"), "b", &[], now_ms()).unwrap()[0].name, "needle");
        let failed =
            cache.refresh(&root("/workspace-three"), "c", vec![], None, |_| async { Err("disk".to_owned()) }).await;
        assert_eq!(failed, Err(Failure::Failed("disk".into())));
        let recovered = cache
            .refresh(&root("/workspace-three"), "c", vec![], None, |_| async { Ok(vec![entry("recovered")]) })
            .await;
        assert_eq!(recovered.unwrap()[0].name, "recovered");
    }

    #[tokio::test]
    async fn file_search_sees_a_confirmed_save_even_during_an_identical_scan() {
        let cache = Cache::default();
        let w = root("/workspace");
        let (release, before) = gated();
        let old = cache.refresh(&w, "needle", vec![], None, |_| before);
        tokio::pin!(old);
        assert!(futures_util::poll!(&mut old).is_pending());
        cache.invalidate(|r| r == w);

        let fresh = cache.refresh(&w, "needle", vec![], None, |_| async { Ok(vec![entry("needle")]) });
        let fresh = tokio::time::timeout(std::time::Duration::from_secs(2), fresh).await.unwrap().unwrap();
        assert_eq!(fresh[0].name, "needle");
        release.send(vec![]).unwrap();
        assert!(old.await.unwrap().is_empty());
        assert_eq!(cache.get(&w, "needle", &[], now_ms()).unwrap()[0].name, "needle");
    }

    #[tokio::test]
    async fn review_files_linked_scan_rejects_late_results_only_for_its_dependencies() {
        let cache = Cache::default();
        let (w, other) = (root("/reader"), root("/other"));
        cache
            .refresh(&other, "s", vec![], None, |links| async move {
                links.record(Path::new("/unrelated"));
                Ok(vec![entry("cached")])
            })
            .await
            .unwrap();
        let (release, before) = gated();
        let (ready, linked) = oneshot::channel();
        let old = cache.refresh(&w, "s", vec![], None, move |links| {
            links.record(Path::new("/writer"));
            ready.send(()).unwrap();
            before
        });
        tokio::pin!(old);
        assert!(futures_util::poll!(&mut old).is_pending());
        linked.await.unwrap();
        cache.invalidate(|r| Path::new("/writer/needle.txt").starts_with(r));
        release.send(vec![]).unwrap();
        old.await.unwrap();
        assert!(cache.get(&w, "s", &[], now_ms()).is_none());
        assert_eq!(cache.get(&other, "s", &[], now_ms()).unwrap()[0].name, "cached");
    }

    #[tokio::test]
    async fn a_rejected_extra_query_does_not_invalidate_the_successful_in_flight_scans() {
        let cache = Cache::default();
        let (release, gate) = gated();
        let gate = gate.shared();
        let (c1, c2, g1, g2) = (cache.clone(), cache.clone(), gate.clone(), gate.clone());
        let first =
            tokio::spawn(async move { c1.refresh(&root("/busy-root"), "file\0first", vec![], None, |_| g1).await });
        let second =
            tokio::spawn(async move { c2.refresh(&root("/another-root"), "file\0second", vec![], None, |_| g2).await });
        while cache.0.lock().unwrap().pending.len() < 2 {
            tokio::task::yield_now().await;
        }
        assert_eq!(
            cache.refresh(&root("/busy-root"), "all\0third", vec![], None, |_| async { Ok(vec![]) }).await,
            Err(Failure::Busy)
        );
        release.send(vec![entry("needle")]).unwrap();
        first.await.unwrap().unwrap();
        second.await.unwrap().unwrap();
        assert_eq!(cache.get(&root("/busy-root"), "file\0first", &[], now_ms()).unwrap()[0].name, "needle");
    }

    #[tokio::test]
    async fn expires_after_the_ttl_replaces_on_refresh_and_keeps_one_scope() {
        let cache = Cache::default();
        let w = root("/tmp/workspace");
        cache.refresh(&w, "query-a", vec![], Some(1_000), |_| async { Ok(vec![entry("file-a")]) }).await.unwrap();
        assert_eq!(cache.get(&w, "query-a", &[], 1_000 + TTL_MS - 1).unwrap()[0].name, "file-a");
        assert!(cache.get(&w, "query-a", &[], 1_000 + TTL_MS + 1).is_none());
        cache.refresh(&w, "query-a", vec![], Some(5_000), |_| async { Ok(vec![entry("file-a")]) }).await.unwrap();
        cache.refresh(&w, "query-a", vec![], Some(6_000), |_| async { Ok(vec![entry("file-b")]) }).await.unwrap();
        assert_eq!(cache.get(&w, "query-a", &[], 6_001).unwrap()[0].name, "file-b");
        cache.refresh(&w, "query-b", vec![], Some(5_000), |_| async { Ok(vec![entry("file-b")]) }).await.unwrap();
        assert!(cache.get(&w, "query-a", &[], 5_001).is_none(), "one scope per root");
        assert_eq!(cache.get(&w, "query-b", &[], 5_001).unwrap()[0].name, "file-b");
        cache.invalidate(|r| r == w);
        assert!(cache.get(&w, "query-b", &[], 5_001).is_none());
    }

    #[tokio::test]
    async fn a_workspace_opened_or_closed_on_the_root_clears_it() {
        let cache = Cache::default();
        let (w, one, two) = (root("/tmp/owned"), Uuid::new_v4(), Uuid::new_v4());
        cache.refresh(&w, "s", vec![one], None, |_| async { Ok(vec![entry("a")]) }).await.unwrap();
        assert!(cache.get(&w, "s", &[one], now_ms()).is_some());
        assert!(cache.get(&w, "s", &[one, two], now_ms()).is_none(), "reserved on the same root");
        let (release, gate) = gated();
        let (c, w2) = (cache.clone(), w.clone());
        let scan = tokio::spawn(async move { c.refresh(&w2, "s", vec![one], None, |_| gate).await });
        while cache.0.lock().unwrap().pending.is_empty() {
            tokio::task::yield_now().await;
        }
        cache.observe(&w, &[]);
        release.send(vec![entry("late")]).unwrap();
        assert_eq!(scan.await.unwrap().unwrap()[0].name, "late");
        assert!(cache.get(&w, "s", &[one], now_ms()).is_none(), "a removal during the scan keeps it out");
    }
}
