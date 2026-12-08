//! Share concurrent ownership checks for the same resolved directory. A flight leaves the table
//! before publishing its result to existing waiters.
use std::{collections::HashMap, path::PathBuf, sync::Arc, time::Duration};

use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore, watch},
    time::{Instant, timeout, timeout_at},
};
use uuid::Uuid;

use crate::{
    Shared, Workspace,
    opencode::Endpoint,
    shared::panic_guard::Lock,
    worktrees::{self, EventOwnership, ownership::DirectoryProof},
};

const LOOKUP_TIMEOUT: Duration = Duration::from_secs(30);
const LOOKUP_LIMIT: usize = 128;

async fn blocking<T: Send + 'static>(
    permit: Arc<OwnedSemaphorePermit>,
    check: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        check()
    })
    .await
    .ok()
}

#[derive(Clone)]
pub(super) enum Placement {
    Owned,
    Inbox(Arc<InboxProof>),
    NotOwned,
    Unavailable,
}

pub(super) struct InboxProof {
    physical: Arc<PathBuf>,
    identity: String,
    proof: DirectoryProof,
}

impl InboxProof {
    pub(super) async fn live(self: Arc<Self>, placements: &Placements, app: &Shared, dir: Arc<str>) -> bool {
        let Some(permit) = placements.permit() else { return false };
        let scope = app.scope.clone();
        timeout(
            LOOKUP_TIMEOUT,
            blocking(permit, move || {
                worktrees::ownership::resolve_media_path_checked(&scope, &dir)
                    .is_ok_and(|target| target.is_some_and(|(path, _)| path == *self.physical))
                    && crate::files::directory_identity(&self.physical).ok().as_ref() == Some(&self.identity)
                    && self.proof.live(&self.physical)
            }),
        )
        .await
        .ok()
        .flatten()
        .unwrap_or(false)
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct Key {
    workspace: Uuid,
    generation: u64,
    revision: (u64, u64),
    physical: Arc<PathBuf>,
    inbox_identity: Option<String>,
}

type Pending = Lock<HashMap<Key, watch::Receiver<Option<Placement>>>>;

struct Flight {
    pending: Arc<Pending>,
    key: Key,
}

impl Drop for Flight {
    fn drop(&mut self) {
        self.pending.lock().unwrap().remove(&self.key);
    }
}

pub(super) struct Placements {
    pending: Arc<Pending>,
    permits: Arc<Semaphore>,
}

impl Default for Placements {
    fn default() -> Self {
        Self { pending: Arc::default(), permits: Arc::new(Semaphore::new(LOOKUP_LIMIT)) }
    }
}

impl Placements {
    fn permit(&self) -> Option<Arc<OwnedSemaphorePermit>> {
        self.permits.clone().try_acquire_owned().ok().map(Arc::new)
    }

    fn share(
        &self,
        key: Key,
        deadline: Instant,
        lookup: impl Future<Output = Placement> + Send + 'static,
    ) -> watch::Receiver<Option<Placement>> {
        let mut pending = self.pending.lock().unwrap();
        if let Some(read) = pending.get(&key) {
            return read.clone();
        }
        let (send, read) = watch::channel(None);
        pending.insert(key.clone(), read.clone());
        let flight = Flight { pending: self.pending.clone(), key };
        tokio::spawn(async move {
            let result = timeout_at(deadline, lookup).await.ok();
            drop(flight);
            let _ = send.send(result);
        });
        read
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
        revision: (u64, u64),
    ) -> Option<Placement> {
        let deadline = Instant::now() + LOOKUP_TIMEOUT;
        let permit = self.permit()?;
        let scope = app.scope.clone();
        // Resolve each event's spelling first. A retargeted alias cannot join its old target's flight.
        let target = timeout_at(
            deadline,
            blocking(permit.clone(), move || {
                let Some((physical, anchor)) = worktrees::ownership::resolve_media_path_checked(&scope, &directory)?
                else {
                    return Ok(None);
                };
                let inbox_identity = if inbox {
                    if physical != anchor {
                        return Ok(None);
                    }
                    Some(crate::files::directory_identity(&physical).map_err(|_| ())?)
                } else {
                    None
                };
                Ok(Some((Arc::new(physical), inbox_identity)))
            }),
        )
        .await
        .ok()??;
        let (physical, inbox_identity) = match target {
            Ok(Some(target)) => target,
            Ok(None) => return Some(Placement::NotOwned),
            Err(()) => return Some(Placement::Unavailable),
        };
        let key = Key {
            workspace: workspace.id,
            generation,
            revision,
            physical: physical.clone(),
            inbox_identity: inbox_identity.clone(),
        };
        let (app, workspace, endpoint) = (app.clone(), workspace.clone(), endpoint.clone());
        let mut read = self.share(key, deadline, async move {
            let _permit = permit;
            lookup(&app, &workspace, &endpoint, physical, inbox_identity).await
        });
        timeout_at(deadline, read.wait_for(Option::is_some)).await.ok()?.ok()?.as_ref().cloned()
    }

    pub(super) async fn owns_loaded(
        &self,
        app: &Shared,
        workspace: &Workspace,
        endpoint: &Arc<Endpoint>,
        directory: &str,
    ) -> Option<bool> {
        let _permit = self.permit()?;
        timeout(LOOKUP_TIMEOUT, worktrees::ownership::owns_loaded(app, workspace, endpoint, directory)).await.ok()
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

async fn lookup(
    app: &Shared,
    workspace: &Workspace,
    endpoint: &Arc<Endpoint>,
    physical: Arc<PathBuf>,
    inbox_identity: Option<String>,
) -> Placement {
    let Some(identity) = inbox_identity else {
        return match check_ownership(app, workspace, endpoint, &physical).await {
            EventOwnership::Owned => Placement::Owned,
            EventOwnership::NotOwned => Placement::NotOwned,
            EventOwnership::Unavailable => Placement::Unavailable,
        };
    };
    let mut proof = worktrees::ownership::capture_event_directory(app, workspace, endpoint, &physical).await;
    if proof.is_none() && app.native.current(endpoint) {
        match check_ownership(app, workspace, endpoint, &physical).await {
            EventOwnership::Owned => {
                proof = worktrees::ownership::capture_event_directory(app, workspace, endpoint, &physical).await;
            }
            EventOwnership::Unavailable => return Placement::Unavailable,
            EventOwnership::NotOwned => {}
        }
    }
    match proof {
        Some(proof) => Placement::Inbox(Arc::new(InboxProof { physical, identity, proof })),
        None => Placement::NotOwned,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::Notify;

    fn key() -> Key {
        Key {
            workspace: Uuid::new_v4(),
            generation: 1,
            revision: (0, 0),
            physical: Arc::new("fixture".into()),
            inbox_identity: None,
        }
    }

    #[tokio::test]
    async fn concurrent_callers_share_the_lookup_but_later_callers_start_over() {
        let placements = Placements::default();
        let key = key();
        let done = Arc::new(Notify::new());
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut one = placements.share(key.clone(), deadline, {
            let done = done.clone();
            async move {
                done.notified().await;
                Placement::Owned
            }
        });
        let mut two = placements.share(key.clone(), deadline, async { Placement::NotOwned });
        done.notify_one();
        assert!(matches!(one.wait_for(Option::is_some).await.unwrap().as_ref(), Some(Placement::Owned)));
        assert!(matches!(two.wait_for(Option::is_some).await.unwrap().as_ref(), Some(Placement::Owned)));
        assert!(placements.pending.lock().unwrap().is_empty());
        let mut next = placements.share(key, deadline, async { Placement::NotOwned });
        assert!(matches!(next.wait_for(Option::is_some).await.unwrap().as_ref(), Some(Placement::NotOwned)));
    }

    #[tokio::test]
    async fn a_lookup_deadline_removes_an_unsettled_flight() {
        let placements = Placements::default();
        let deadline = Instant::now();
        let mut read = placements.share(key(), deadline, std::future::pending());
        assert!(read.wait_for(Option::is_some).await.is_err());
        assert!(placements.pending.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn saturated_ownership_budget_refuses_without_starting_a_flight() {
        let dir = crate::shared::test_dir("bridge-proof-limit");
        let (app, workspace) = super::super::tests::build_bridge_test_app(&dir, &dir, "127.0.0.1:1".parse().unwrap());
        let endpoint = app.native.endpoint().unwrap();
        let placements = Placements::default();
        let permits = placements.permits.try_acquire_many(LOOKUP_LIMIT as u32).unwrap();
        let directory = Arc::<str>::from(dir.to_str().unwrap());
        let result = placements.get(&app, &workspace, &endpoint, directory, false, 1, (0, 0)).await;
        assert!(result.is_none());
        assert!(placements.pending.lock().unwrap().is_empty());
        drop(permits);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
