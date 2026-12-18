use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use tokio::sync::Notify;

use super::{WatcherLease, shared_watcher, state::WatchKey};

pub(in super::super) struct ActiveCheckoutGuard {
    _lease: Option<WatcherLease>,
    pub(in super::super) revoked: Arc<AtomicBool>,
    pub(in super::super) notify: Arc<Notify>,
    pub(in super::super) fences: Vec<Arc<AtomicBool>>,
}

impl ActiveCheckoutGuard {
    pub(in super::super) async fn arm(proofs: Vec<crate::worktrees::OwnedProof>) -> Result<Self, ()> {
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

    pub(in super::super) fn fences_tripped(&self) -> bool {
        self.fences.iter().any(|f| !f.load(Ordering::Acquire))
    }

    pub(in super::super) fn was_revoked(&self) -> bool {
        self.revoked.load(Ordering::Acquire)
    }

    pub(in super::super) fn is_tripped(&self) -> bool {
        self.was_revoked() || self.fences_tripped()
    }
}
