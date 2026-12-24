//! The last known Git catalogue, for reads that answer without awaiting a scan.
use super::super::Catalogue;
use super::{HttpLane, HttpSnapshot, MAX_AGE};
use crate::{App, Workspace};
use std::{sync::Arc, time::Instant};
use uuid::Uuid;

/// The claim of a proof that runs after a read. Dropped without `succeeded`, it backs off.
pub(in crate::worktrees) struct ReadProof {
    cache: super::EventCache,
    id: Uuid,
    failed: bool,
}

impl ReadProof {
    pub(in crate::worktrees) fn claim(app: &App, id: Uuid) -> Option<Self> {
        let mut cache = app.linked_events.lock().unwrap();
        if cache.read_proofs.get(&id).is_some_and(|next| next.is_none_or(|at| at > Instant::now())) {
            return None;
        }
        cache.read_proofs.insert(id, None);
        Some(Self { cache: Arc::clone(&app.linked_events), id, failed: true })
    }

    pub(in crate::worktrees) fn succeeded(mut self) {
        self.failed = false;
    }
}

impl Drop for ReadProof {
    fn drop(&mut self) {
        let mut cache = self.cache.lock().unwrap();
        if !self.failed {
            cache.read_proofs.remove(&self.id);
        } else if let Some(next) = cache.read_proofs.get_mut(&self.id) {
            *next = Some(Instant::now() + MAX_AGE);
        }
    }
}

pub(in crate::worktrees) enum LastKnownLookup {
    Git(Arc<Catalogue>),
    MissingGit,
    None,
}

/// The inventory currently finds no usable Git in the opened folder (not a repository, refused
/// by Git, or no Git at all): the filesystem alone may then only refuse an event.
pub(in crate::worktrees) fn git_unusable(app: &App, id: Uuid) -> bool {
    let cache = app.linked_events.lock().unwrap();
    [HttpLane::Discovery, HttpLane::Registered].into_iter().any(|lane| {
        cache.http_entries.get(&(id, lane)).is_some_and(|entry| {
            matches!(entry.value, Some(HttpSnapshot::NonGit | HttpSnapshot::MissingGit))
                && !entry.expired
                && !entry.require_validation
                && entry.at.elapsed() < MAX_AGE
                && entry.endpoint.as_ref().is_none_or(|ep| app.native.current(ep))
        })
    })
}

/// Returns the last known Git catalogue from any lane (`Discovery`, `Registered`, or `SSE`),
/// even if expired or invalidated: the caller verifies it on disk.
pub(in crate::worktrees) fn last_known_catalogue(
    app: &App,
    w: &Workspace,
    pinned_endpoint: Option<&Arc<crate::opencode_wire::Endpoint>>,
) -> LastKnownLookup {
    let workspaces = app.inner.lock().unwrap();
    if !workspaces.workspaces.iter().any(|item| item.id == w.id) {
        return LastKnownLookup::None;
    }
    if pinned_endpoint.is_some_and(|ep| !app.native.current(ep)) {
        return LastKnownLookup::None;
    }
    let cache = app.linked_events.lock().unwrap();
    // Refuses only while the last probe is younger than `MAX_AGE` (10 s); after that, reads are no longer held back.
    let missing_git = [HttpLane::Discovery, HttpLane::Registered].into_iter().any(|lane| {
        cache.http_entries.get(&(w.id, lane)).is_some_and(|entry| {
            matches!(entry.value, Some(HttpSnapshot::MissingGit))
                && !entry.expired
                && !entry.require_validation
                && entry.at.elapsed() < MAX_AGE
                && entry.endpoint.as_ref().is_none_or(|ep| app.native.current(ep))
        })
    });
    if missing_git {
        return LastKnownLookup::MissingGit;
    }
    let Some((ep, cat)) = cache.last_known.get(&w.id) else {
        return LastKnownLookup::None;
    };
    let endpoint_ok = match (ep, pinned_endpoint) {
        (Some(cached), Some(pinned)) => Arc::ptr_eq(cached, pinned),
        (Some(cached), None) => app.native.current(cached),
        (None, _) => true,
    };
    if !endpoint_ok {
        return LastKnownLookup::None;
    }
    LastKnownLookup::Git(Arc::clone(cat))
}
