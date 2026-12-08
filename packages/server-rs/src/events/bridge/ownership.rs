//! Share event placement checks across session lanes for the same recipient and location.
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use tokio::{
    sync::{Semaphore, watch},
    task::JoinHandle,
};
use uuid::Uuid;

use crate::{
    Shared, Workspace,
    opencode::Endpoint,
    shared::panic_guard::Lock,
    worktrees::{self, EventOwnership, ownership::DirectoryProof},
};

const PROOF_TTL: Duration = Duration::from_secs(2);
const MAX_LOCATIONS: usize = 1024;
const PATH_CHECK_LIMIT: usize = 128;
type Revision = (u64, u64);

fn proof_is_fresh(settled: Instant) -> bool {
    settled.elapsed() < PROOF_TTL
}

async fn check_path<T: Send + 'static>(
    permits: &Arc<Semaphore>,
    check: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    let permit = permits.clone().try_acquire_owned().ok()?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        check()
    })
    .await
    .ok()
}

#[derive(Clone)]
pub(super) enum Placement {
    Owned(Arc<EventPath>),
    Inbox(Arc<InboxProof>),
    NotOwned(Option<Arc<EventPath>>),
    Unavailable,
}

#[derive(PartialEq, Eq)]
pub(super) struct EventPath {
    physical: PathBuf,
    anchor: PathBuf,
    identity: String,
}

impl EventPath {
    fn resolve(scope: &std::path::Path, directory: &str) -> Result<Option<Self>, ()> {
        let Some((physical, anchor)) = worktrees::ownership::resolve_media_path_checked(scope, directory)? else {
            return Ok(None);
        };
        let identity = crate::files::directory_identity(&anchor).map_err(|_| ())?;
        Ok(Some(Self { physical, anchor, identity }))
    }
}

pub(super) struct InboxProof {
    path: Arc<EventPath>,
    proof: DirectoryProof,
    settled: Instant,
}

impl InboxProof {
    pub(super) async fn live(self: Arc<Self>, placements: &Placements, app: &Shared, dir: Arc<str>) -> bool {
        let scope = app.scope.clone();
        let settled = self.settled;
        check_path(&placements.path_checks, move || {
            EventPath::resolve(&scope, &dir).is_ok_and(|path| path.as_ref() == Some(&*self.path))
                && self.proof.live(&self.path.physical)
        })
        .await
        .unwrap_or(false)
            && proof_is_fresh(settled)
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct Key {
    workspace: Uuid,
    directory: Arc<str>,
    inbox: bool,
}

struct Entry {
    generation: u64,
    revision: Revision,
    read: watch::Receiver<Option<(Instant, Placement)>>,
    task: JoinHandle<()>,
}

impl Entry {
    fn start(generation: u64, revision: Revision, lookup: impl Future<Output = Placement> + Send + 'static) -> Self {
        // A lane deadline cancels its wait, leaving the shared check free to release its I/O permits.
        let (send, read) = watch::channel(None);
        let task = tokio::spawn(async move {
            let result = lookup.await;
            let _ = send.send(Some((Instant::now(), result)));
        });
        Self { generation, revision, read, task }
    }

    fn fresh(&self) -> bool {
        match self.read.borrow().as_ref() {
            Some((settled, _)) => proof_is_fresh(*settled),
            None => !self.task.is_finished(),
        }
    }
}

impl Drop for Entry {
    fn drop(&mut self) {
        self.task.abort();
    }
}

pub(super) struct Placements {
    entries: Lock<HashMap<Key, Entry>>,
    path_checks: Arc<Semaphore>,
}

impl Default for Placements {
    fn default() -> Self {
        Self { entries: Lock::default(), path_checks: Arc::new(Semaphore::new(PATH_CHECK_LIMIT)) }
    }
}

impl Placements {
    async fn recheck(
        &self,
        scope: PathBuf,
        directory: Arc<str>,
        path: Option<Arc<EventPath>>,
        settled: Instant,
    ) -> Option<bool> {
        match check_path(&self.path_checks, move || {
            EventPath::resolve(&scope, &directory).map(|resolved| resolved.as_ref() == path.as_deref())
        })
        .await
        {
            Some(Ok(same)) if proof_is_fresh(settled) => Some(same),
            _ => None,
        }
    }

    pub(super) fn clear(&self) {
        self.entries.lock().unwrap().clear();
    }

    pub(super) fn retain_workspaces(&self, live: &std::collections::HashSet<Uuid>) {
        self.entries.lock().unwrap().retain(|key, _| live.contains(&key.workspace));
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn get(
        &self,
        app: &Shared,
        workspace: &Workspace,
        endpoint: &Arc<Endpoint>,
        directory: Arc<str>,
        inbox: bool,
        generation: u64,
        revision: Revision,
    ) -> Placement {
        let key = Key { workspace: workspace.id, directory: directory.clone(), inbox };
        let mut read = {
            let mut entries = self.entries.lock().unwrap();
            if let Some(entry) = entries.get(&key)
                && entry.generation == generation
                && entry.revision == revision
                && entry.fresh()
            {
                Some(entry.read.clone())
            } else {
                if entries.len() >= MAX_LOCATIONS {
                    entries.retain(|_, entry| entry.generation == generation && entry.fresh());
                }
                if entries.len() < MAX_LOCATIONS || entries.contains_key(&key) {
                    let (app, workspace, endpoint, dir) =
                        (app.clone(), workspace.clone(), endpoint.clone(), directory.clone());
                    let path_checks = self.path_checks.clone();
                    let entry = Entry::start(generation, revision, async move {
                        lookup(&path_checks, &app, &workspace, &endpoint, dir, inbox).await
                    });
                    let read = entry.read.clone();
                    entries.insert(key.clone(), entry);
                    Some(read)
                } else {
                    None
                }
            }
        };
        let (settled, placement) = match read.as_mut() {
            Some(read) => read
                .wait_for(Option::is_some)
                .await
                .ok()
                .and_then(|result| result.as_ref().cloned())
                .unwrap_or_else(|| (Instant::now(), Placement::Unavailable)),
            None => {
                let placement = lookup(&self.path_checks, app, workspace, endpoint, directory.clone(), inbox).await;
                (Instant::now(), placement)
            }
        };
        let path = match &placement {
            Placement::Owned(path) => Some(path.clone()),
            Placement::NotOwned(path) => path.clone(),
            _ => return if proof_is_fresh(settled) { placement } else { Placement::Unavailable },
        };
        match self.recheck(app.scope.clone(), directory, path, settled).await {
            Some(true) => placement,
            Some(false) => {
                let mut entries = self.entries.lock().unwrap();
                if let Some(read) = read
                    && entries.get(&key).is_some_and(|entry| entry.read.same_channel(&read))
                {
                    entries.remove(&key);
                }
                Placement::Unavailable
            }
            None => Placement::Unavailable,
        }
    }
}

async fn lookup(
    path_checks: &Arc<Semaphore>,
    app: &Shared,
    workspace: &Workspace,
    endpoint: &Arc<Endpoint>,
    directory: Arc<str>,
    inbox: bool,
) -> Placement {
    let scope = app.scope.clone();
    let path = match check_path(path_checks, move || EventPath::resolve(&scope, &directory)).await {
        Some(Ok(Some(path))) => Arc::new(path),
        Some(Ok(None)) => return Placement::NotOwned(None),
        _ => return Placement::Unavailable,
    };
    if inbox {
        return inbox_placement(app, workspace, endpoint, path).await;
    }
    match check_ownership(app, workspace, endpoint, &path.physical).await {
        EventOwnership::Owned => Placement::Owned(path),
        EventOwnership::NotOwned => Placement::NotOwned(Some(path)),
        EventOwnership::Unavailable => Placement::Unavailable,
    }
}

async fn check_ownership(
    app: &Shared,
    workspace: &Workspace,
    endpoint: &Arc<Endpoint>,
    physical: &std::path::Path,
) -> EventOwnership {
    let first = worktrees::event_path_ownership(app, workspace, endpoint, physical.to_path_buf()).await;
    if first != EventOwnership::Unavailable
        || !app.native.current(endpoint)
        || app.workspace(&workspace.id.to_string()).is_err()
    {
        return first;
    }
    worktrees::event_path_ownership(app, workspace, endpoint, physical.to_path_buf()).await
}

async fn inbox_placement(
    app: &Shared,
    workspace: &Workspace,
    endpoint: &Arc<Endpoint>,
    path: Arc<EventPath>,
) -> Placement {
    // Inbox payloads require an existing directory, not just an owned ancestor.
    if path.physical != path.anchor {
        return Placement::NotOwned(Some(path));
    }
    let physical = &path.physical;
    let mut proof = worktrees::ownership::capture_event_directory(app, workspace, endpoint, physical).await;
    if proof.is_none() && app.native.current(endpoint) {
        match check_ownership(app, workspace, endpoint, physical).await {
            EventOwnership::Owned => {
                proof = worktrees::ownership::capture_event_directory(app, workspace, endpoint, physical).await;
            }
            EventOwnership::Unavailable => return Placement::Unavailable,
            EventOwnership::NotOwned => {}
        }
    }
    match proof {
        Some(proof) => Placement::Inbox(Arc::new(InboxProof { path, proof, settled: Instant::now() })),
        None => Placement::NotOwned(Some(path)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::{Notify, Semaphore};

    #[tokio::test]
    async fn a_check_releases_its_permit_after_its_only_waiter_leaves() {
        let semaphore = Arc::new(Semaphore::new(1));
        let (entered, finish) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
        let entry = Entry::start(1, (0, 0), {
            let (semaphore, entered, finish) = (semaphore.clone(), entered.clone(), finish.clone());
            async move {
                let _permit = semaphore.acquire_owned().await.unwrap();
                entered.notify_one();
                finish.notified().await;
                Placement::NotOwned(None)
            }
        });
        let waiter = tokio::spawn({
            let mut read = entry.read.clone();
            async move {
                let _ = read.wait_for(Option::is_some).await;
            }
        });
        entered.notified().await;
        waiter.abort();
        let _ = waiter.await;
        finish.notify_one();
        let _permit = tokio::time::timeout(Duration::from_secs(2), semaphore.acquire()).await.unwrap().unwrap();
        assert!(entry.read.borrow().is_some(), "the bounded cache retains the finished result");
    }

    #[tokio::test]
    async fn an_owned_cache_hit_checks_the_same_physical_directory() {
        let dir = crate::shared::test_dir("bridge-proof-target");
        let dir = dunce::canonicalize(dir).unwrap();
        let owned = dir.join("owned");
        let other = dir.join("other");
        std::fs::create_dir(&owned).unwrap();
        let (app, workspace) = super::super::tests::build_bridge_test_app(&dir, &owned, "127.0.0.1:1".parse().unwrap());
        let endpoint = app.native.endpoint().unwrap();
        let placements = Placements::default();
        #[cfg(unix)]
        let location = {
            let alias = dir.join("alias");
            std::os::unix::fs::symlink(&owned, &alias).unwrap();
            alias
        };
        #[cfg(not(unix))]
        let location = owned.clone();
        let location_text = Arc::<str>::from(location.to_str().unwrap());
        let get = || placements.get(&app, &workspace, &endpoint, location_text.clone(), false, 1, (0, 0));
        assert!(matches!(get().await, Placement::Owned(_)));

        #[cfg(unix)]
        {
            std::fs::create_dir(&other).unwrap();
            std::fs::remove_file(&location).unwrap();
            std::os::unix::fs::symlink(&other, &location).unwrap();
        }
        #[cfg(not(unix))]
        {
            std::fs::rename(&owned, &other).unwrap();
            std::fs::create_dir(&owned).unwrap();
        }
        assert!(matches!(get().await, Placement::Unavailable));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_not_owned_cache_hit_rechecks_and_releases_a_changed_target() {
        let _serial = crate::git::test_git_serial().await;
        let dir = crate::shared::test_dir("bridge-negative-target");
        let owned = dir.join("owned");
        let other = dir.join("other");
        std::fs::create_dir(&owned).unwrap();
        std::fs::create_dir(&other).unwrap();
        let (app, workspace) = super::super::tests::build_bridge_test_app(&dir, &owned, "127.0.0.1:1".parse().unwrap());
        let endpoint = app.native.endpoint().unwrap();
        let placements = Placements::default();
        #[cfg(unix)]
        let location = {
            let alias = dir.join("alias");
            std::os::unix::fs::symlink(&other, &alias).unwrap();
            alias
        };
        #[cfg(not(unix))]
        let location = other.clone();
        let location_text = Arc::<str>::from(location.to_str().unwrap());
        let get = || placements.get(&app, &workspace, &endpoint, location_text.clone(), false, 1, (0, 0));
        assert!(matches!(get().await, Placement::NotOwned(Some(_))));

        #[cfg(unix)]
        {
            std::fs::remove_file(&location).unwrap();
            std::os::unix::fs::symlink(&owned, &location).unwrap();
        }
        #[cfg(not(unix))]
        {
            std::fs::rename(&other, dir.join("retired")).unwrap();
            std::fs::create_dir(&other).unwrap();
        }
        assert!(matches!(get().await, Placement::Unavailable));
        assert!(placements.entries.lock().unwrap().is_empty());
        #[cfg(unix)]
        assert!(matches!(get().await, Placement::Owned(_)));
        #[cfg(not(unix))]
        assert!(matches!(get().await, Placement::NotOwned(Some(_))));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn saturated_path_rechecks_refuse_instead_of_waiting_for_a_worker() {
        let dir = crate::shared::test_dir("bridge-path-check-limit");
        let (app, workspace) = super::super::tests::build_bridge_test_app(&dir, &dir, "127.0.0.1:1".parse().unwrap());
        let endpoint = app.native.endpoint().unwrap();
        let placements = Placements::default();
        let location = Arc::<str>::from(dir.to_str().unwrap());
        let get = || placements.get(&app, &workspace, &endpoint, location.clone(), false, 1, (0, 0));
        let inbox = placements.get(&app, &workspace, &endpoint, location.clone(), true, 1, (0, 0)).await;
        let Placement::Inbox(proof) = inbox else { panic!("expected an inbox proof") };
        assert!(matches!(get().await, Placement::Owned(_)));
        let slots = placements.path_checks.try_acquire_many(PATH_CHECK_LIMIT as u32).unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            assert!(matches!(get().await, Placement::Unavailable));
            assert!(!proof.live(&placements, &app, location.clone()).await);
            assert!(matches!(
                lookup(&placements.path_checks, &app, &workspace, &endpoint, location.clone(), false).await,
                Placement::Unavailable
            ));
        })
        .await
        .expect("a saturated pool must refuse both rechecks");
        drop(slots);
        assert!(matches!(get().await, Placement::Owned(_)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_path_recheck_cannot_extend_the_proof_lifetime() {
        let dir = crate::shared::test_dir("bridge-recheck-age");
        let location = Arc::<str>::from(dir.to_str().unwrap());
        let path = EventPath::resolve(&dir, &location).unwrap().map(Arc::new);
        assert!(path.is_some());
        let placements = Placements::default();
        assert_eq!(placements.recheck(dir.clone(), location.clone(), path.clone(), Instant::now()).await, Some(true));
        // Model a proof claimed before expiry whose unchanged path finishes validation afterwards.
        assert_eq!(placements.recheck(dir.clone(), location, path, Instant::now() - PROOF_TTL).await, None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
