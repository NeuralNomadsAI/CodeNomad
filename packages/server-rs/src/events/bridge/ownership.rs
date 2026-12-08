//! Share event placement checks across session lanes for the same recipient and location.
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use futures_util::future::{BoxFuture, FutureExt, Shared as Flight};
use uuid::Uuid;

use crate::{
    Shared, Workspace,
    opencode::Endpoint,
    shared::panic_guard::Lock,
    worktrees::{self, EventOwnership, ownership::DirectoryProof},
};

const PROOF_TTL: Duration = Duration::from_secs(2);
const MAX_LOCATIONS: usize = 1024;
type Revision = (u64, u64);

#[derive(Clone)]
pub(super) enum Placement {
    Owned,
    Inbox(Arc<InboxProof>),
    NotOwned,
    Unavailable,
}

pub(super) struct InboxProof {
    physical: PathBuf,
    identity: String,
    proof: DirectoryProof,
}

impl InboxProof {
    pub(super) async fn live(self: Arc<Self>, app: &Shared, dir: Arc<str>) -> bool {
        let scope = app.scope.clone();
        tokio::task::spawn_blocking(move || {
            crate::files::paths::canonical(&scope, &*dir).as_ref() == Some(&self.physical)
                && crate::files::directory_identity(&self.physical).ok().as_ref() == Some(&self.identity)
                && self.proof.live(&self.physical)
        })
        .await
        .unwrap_or(false)
    }
}

#[derive(PartialEq, Eq, Hash)]
struct Key {
    workspace: Uuid,
    directory: Arc<str>,
    inbox: bool,
}

struct Entry {
    generation: u64,
    revision: Revision,
    read: Flight<BoxFuture<'static, (Instant, Placement)>>,
}

impl Entry {
    fn fresh(&self) -> bool {
        self.read.peek().is_none_or(|(settled, _)| settled.elapsed() < PROOF_TTL)
    }
}

#[derive(Default)]
pub(super) struct Placements {
    entries: Lock<HashMap<Key, Entry>>,
}

impl Placements {
    pub(super) fn clear(&self) {
        self.entries.lock().unwrap().clear();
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
        let read = {
            let mut entries = self.entries.lock().unwrap();
            let key = Key { workspace: workspace.id, directory: directory.clone(), inbox };
            if let Some(entry) = entries.get(&key)
                && entry.generation == generation
                && entry.revision == revision
                && entry.fresh()
            {
                entry.read.clone()
            } else {
                let (app, workspace, endpoint) = (app.clone(), workspace.clone(), endpoint.clone());
                let read = async move {
                    let result = if inbox {
                        inbox_placement(&app, &workspace, &endpoint, directory).await
                    } else {
                        match check_ownership(&app, &workspace, &endpoint, &directory).await {
                            EventOwnership::Owned => Placement::Owned,
                            EventOwnership::NotOwned => Placement::NotOwned,
                            EventOwnership::Unavailable => Placement::Unavailable,
                        }
                    };
                    (Instant::now(), result)
                }
                .boxed()
                .shared();
                if entries.len() >= MAX_LOCATIONS {
                    entries.retain(|_, entry| entry.generation == generation && entry.fresh());
                }
                if entries.len() < MAX_LOCATIONS || entries.contains_key(&key) {
                    entries.insert(key, Entry { generation, revision, read: read.clone() });
                }
                read
            }
        };
        read.await.1
    }
}

async fn check_ownership(
    app: &Shared,
    workspace: &Workspace,
    endpoint: &Arc<Endpoint>,
    directory: &str,
) -> EventOwnership {
    let first = worktrees::event_ownership(app, workspace, endpoint, directory).await;
    if first != EventOwnership::Unavailable
        || !app.native.current(endpoint)
        || app.workspace(&workspace.id.to_string()).is_err()
    {
        return first;
    }
    worktrees::event_ownership(app, workspace, endpoint, directory).await
}

async fn inbox_placement(
    app: &Shared,
    workspace: &Workspace,
    endpoint: &Arc<Endpoint>,
    directory: Arc<str>,
) -> Placement {
    let resolved = {
        let scope = app.scope.clone();
        let directory = directory.clone();
        tokio::task::spawn_blocking(move || {
            let physical = crate::files::paths::canonical(&scope, &*directory)?;
            // `directory_identity` is stat-only on Unix; a replaced FIFO cannot block on open.
            let identity = crate::files::directory_identity(&physical).ok()?;
            Some((physical, identity))
        })
        .await
        .ok()
        .flatten()
    };
    let Some((physical, identity)) = resolved else { return Placement::NotOwned };
    let mut proof = worktrees::ownership::capture_event_directory(app, workspace, endpoint, &physical).await;
    if proof.is_none() && app.native.current(endpoint) {
        match check_ownership(app, workspace, endpoint, &directory).await {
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
