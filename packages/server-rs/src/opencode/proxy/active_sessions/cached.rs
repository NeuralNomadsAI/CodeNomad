//! Positive-only active pages. Native placement and checkout ownership are separate proofs.
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{Arc, Weak},
    time::{Duration, Instant},
};

use axum::{
    body::{Body, Bytes},
    http::{StatusCode as Status, header},
    response::{IntoResponse, Response},
};
use futures_util::{StreamExt, stream};
use serde_json::{Value, json};
use tokio::sync::Semaphore;
use uuid::Uuid;

use crate::{
    App, Error, Shared, Workspace, error, not_found,
    opencode::{
        Endpoint,
        session_placement::{self, Location},
        upstream_error,
    },
    shared::panic_guard::Lock,
    worktrees::{self, OwnedProof},
};

use super::{ActiveCheckoutGuard, recent_placements};

const PAGE_LIMIT: usize = 128;
const MAX_CHECKOUTS: usize = 128;
const CHECKOUT_CONCURRENCY: usize = 4;
const CHECKOUT_TTL: Duration = Duration::from_secs(30);
const RENEW_AFTER: Duration = Duration::from_secs(15);
const RETRY_AFTER: Duration = Duration::from_secs(2);
const CHECKOUT_BUDGET: Duration = Duration::from_secs(35);

struct CheckedCheckout {
    proof: OwnedProof,
    guard: ActiveCheckoutGuard,
    checked_at: Instant,
}

impl CheckedCheckout {
    fn current(&self, app: &App) -> bool {
        self.checked_at.elapsed() < CHECKOUT_TTL
            && !self.guard.is_tripped()
            && self.proof.authority().is_none_or(|authority| authority.current(app))
    }
}

#[derive(Clone)]
enum Coverage {
    Owned(Arc<CheckedCheckout>),
    Outside,
    Unknown,
}

struct Entry {
    endpoint: Weak<Endpoint>,
    settled: Option<(Instant, (u64, u64), Coverage)>,
    pending: bool,
}

impl Entry {
    fn read(&self, app: &App, endpoint: &Arc<Endpoint>, revision: (u64, u64)) -> Coverage {
        let Some((at, observed, coverage)) = &self.settled else { return Coverage::Unknown };
        if !self.endpoint.ptr_eq(&Arc::downgrade(endpoint)) {
            return Coverage::Unknown;
        }
        match coverage {
            Coverage::Owned(proof) if at.elapsed() < CHECKOUT_TTL && proof.current(app) => coverage.clone(),
            Coverage::Outside if *observed == revision && at.elapsed() < RETRY_AFTER => Coverage::Outside,
            _ => Coverage::Unknown,
        }
    }
}

type CheckoutKey = (Uuid, Arc<str>);

struct CheckoutJob {
    key: CheckoutKey,
    workspace: Workspace,
    endpoint: Arc<Endpoint>,
    previous: Option<OwnedProof>,
    discover: bool,
}

struct CheckoutTurn {
    workspace: Uuid,
    jobs: VecDeque<CheckoutJob>,
}

#[derive(Default)]
struct Checkouts {
    entries: HashMap<CheckoutKey, Entry>,
    waiting: VecDeque<CheckoutTurn>,
    running: usize,
}

pub(crate) struct Proofs {
    checkouts: Lock<Checkouts>,
    placement_slots: Arc<Semaphore>,
    last_placement_attempt: Lock<Option<String>>,
}

impl Default for Proofs {
    fn default() -> Self {
        Self {
            checkouts: Default::default(),
            placement_slots: Arc::new(Semaphore::new(1)),
            last_placement_attempt: Default::default(),
        }
    }
}

impl Proofs {
    #[cfg(test)]
    pub(crate) fn has_checkout(&self, workspace: Uuid, dir: Arc<str>) -> bool {
        self.checkouts.lock().unwrap().entries.contains_key(&(workspace, dir))
    }

    #[cfg(test)]
    pub(crate) fn checkout_ready(&self, workspace: Uuid, dir: Arc<str>) -> bool {
        self.checkouts
            .lock()
            .unwrap()
            .entries
            .get(&(workspace, dir))
            .and_then(|entry| entry.settled.as_ref())
            .is_some_and(|(_, _, coverage)| matches!(coverage, Coverage::Owned(_)))
    }

    #[cfg(test)]
    pub(crate) fn warm_checkout(app: &Shared, workspace: &Workspace, endpoint: &Arc<Endpoint>, dir: Arc<str>) {
        Self::checkout(app, workspace, endpoint, dir, None);
    }

    pub(crate) fn warm_listed_checkouts(
        app: &Shared,
        workspace: &Workspace,
        endpoint: &Arc<Endpoint>,
        proofs: impl Iterator<Item = OwnedProof>,
    ) {
        for proof in proofs.take(CHECKOUT_CONCURRENCY) {
            Self::checkout(app, workspace, endpoint, Arc::from(proof.directory()), Some(proof));
        }
    }

    fn checkouts(
        app: &Shared,
        workspace: &Workspace,
        endpoint: &Arc<Endpoint>,
        dirs: HashSet<Arc<str>>,
    ) -> HashMap<Arc<str>, Coverage> {
        let mut dirs: Vec<_> = dirs.into_iter().collect();
        dirs.sort_unstable();
        dirs.into_iter().map(|dir| (dir.clone(), Self::checkout(app, workspace, endpoint, dir, None))).collect()
    }

    fn checkout(
        app: &Shared,
        workspace: &Workspace,
        endpoint: &Arc<Endpoint>,
        dir: Arc<str>,
        listed: Option<OwnedProof>,
    ) -> Coverage {
        let revision = worktrees::event_inventory_revision(app, workspace.id);
        let key = (workspace.id, dir);
        let mut cache = app.active_checkout_proofs.checkouts.lock().unwrap();
        let coverage = cache.entries.get(&key).map_or(Coverage::Unknown, |entry| entry.read(app, endpoint, revision));
        if cache.entries.get(&key).is_some_and(|entry| {
            entry.endpoint.ptr_eq(&Arc::downgrade(endpoint))
                && (entry.pending
                    || entry.settled.as_ref().is_some_and(|(at, observed, previous)| {
                        if matches!(coverage, Coverage::Owned(_)) {
                            at.elapsed() < RENEW_AFTER
                        } else {
                            !matches!(previous, Coverage::Owned(_))
                                && *observed == revision
                                && at.elapsed() < RETRY_AFTER
                        }
                    }))
        }) {
            return coverage;
        }
        let source = Arc::downgrade(endpoint);
        let entry = cache.entries.entry(key.clone()).or_insert_with(|| Entry {
            endpoint: source.clone(),
            settled: None,
            pending: true,
        });
        let discover = listed.is_none();
        let previous = listed.or_else(|| {
            entry.settled.as_ref().and_then(|(_, _, coverage)| match coverage {
                Coverage::Owned(proof) if entry.endpoint.ptr_eq(&source) => Some(proof.proof.clone()),
                _ => None,
            })
        });
        let replaced = !entry.endpoint.ptr_eq(&source);
        if replaced {
            entry.settled = None;
            entry.endpoint = source.clone();
        }
        entry.pending = true;
        cache.enqueue(
            CheckoutJob { key, workspace: workspace.clone(), endpoint: endpoint.clone(), previous, discover },
            replaced,
        );
        cache.dispatch(app);
        coverage
    }

    fn warm_locations(
        app: &Shared,
        workspace: &Workspace,
        endpoint: &Arc<Endpoint>,
        mut ids: Vec<String>,
        revision: u64,
    ) {
        if ids.is_empty() {
            return;
        }
        let cache = &app.active_checkout_proofs;
        let Ok(slot) = cache.placement_slots.clone().try_acquire_owned() else { return };
        rotate_misses(&mut ids, &mut cache.last_placement_attempt.lock().unwrap());
        let (app, workspace, endpoint) = (app.clone(), workspace.clone(), endpoint.clone());
        tokio::spawn(async move {
            let _slot = slot;
            let checked_at = Instant::now();
            let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
            let locations = recent_placements(&app, &endpoint, ids.len(), deadline).await;
            {
                let mut tracker = app.session_placement.lock().unwrap();
                if !tracker.locations.tracks(&endpoint) || !app.native.current(&endpoint) {
                    return;
                }
                for id in &ids {
                    if let Some(dir) = locations.get(id)
                        && !tracker.changed(revision, id)
                        && tracker.locations.get(&endpoint, id).is_none()
                    {
                        tracker.locations.record(
                            &endpoint,
                            id,
                            Location::Directory(Arc::from(dir.as_str())),
                            checked_at,
                        );
                    }
                }
            }
            let dirs = stream::iter(ids.into_iter().map(|id| {
                let (app, endpoint) = (&app, &endpoint);
                async move { session_placement::lookup(app, endpoint, &id, revision).await }
            }))
            .buffer_unordered(8)
            .filter_map(|location| async {
                match location {
                    Some(Location::Directory(dir)) => Some(dir),
                    _ => None,
                }
            })
            .collect()
            .await;
            Self::checkouts(&app, &workspace, &endpoint, dirs);
        });
    }
}

impl Checkouts {
    fn enqueue(&mut self, job: CheckoutJob, replaced: bool) {
        let workspace = job.key.0;
        if let Some(turn) = self.waiting.iter_mut().find(|turn| turn.workspace == workspace) {
            if replaced {
                turn.jobs.retain(|queued| queued.key != job.key);
            }
            turn.jobs.push_back(job);
        } else {
            self.waiting.push_back(CheckoutTurn { workspace, jobs: VecDeque::from([job]) });
        }
    }

    fn dispatch(&mut self, app: &Shared) {
        while self.running < CHECKOUT_CONCURRENCY {
            let Some(mut turn) = self.waiting.pop_front() else { break };
            let Some(job) = turn.jobs.pop_front() else { continue };
            if !turn.jobs.is_empty() {
                self.waiting.push_back(turn);
            }
            self.running += 1;
            tokio::spawn(verify_checkout(app.clone(), job));
        }
    }
}

async fn verify_checkout(app: Shared, job: CheckoutJob) {
    let CheckoutJob { key, workspace, endpoint, previous, discover } = job;
    let started = Instant::now();
    let read = tokio::select! {
        biased;
        _ = app.native.wait_retired(&endpoint) => None,
        _ = super::workspace_closed_guard(app.clone(), workspace.id.to_string(), workspace.id, workspace.path.clone()) => None,
        proof = tokio::time::timeout(CHECKOUT_BUDGET, prove(&app, &workspace, &key.1, previous, discover)) => proof.ok(),
    };
    if crate::bench::fixture_route_tracing() {
        let result = match &read {
            Some((_, Coverage::Owned(_))) => "owned",
            Some((_, Coverage::Outside)) => "outside",
            Some((_, Coverage::Unknown)) => "unverified",
            None => "interrupted",
        };
        crate::bench::route_trace(format_args!(
            "active-cache checkout={result} elapsed-ms={}",
            started.elapsed().as_millis(),
        ));
    }
    let mut cache = app.active_checkout_proofs.checkouts.lock().unwrap();
    cache.running -= 1;
    if let Some(entry) = cache.entries.get_mut(&key).filter(|entry| entry.endpoint.ptr_eq(&Arc::downgrade(&endpoint))) {
        if let Some((revision, coverage)) = read {
            entry.pending = false;
            if !matches!(coverage, Coverage::Unknown)
                || !matches!(entry.read(&app, &endpoint, revision), Coverage::Owned(_))
            {
                entry.settled = Some((Instant::now(), revision, coverage));
            }
            if cache.entries.len() > MAX_CHECKOUTS
                && cache.entries.values().filter(|entry| !entry.pending).count() > MAX_CHECKOUTS
                && let Some(oldest) = cache
                    .entries
                    .iter()
                    .filter(|(_, entry)| !entry.pending)
                    .min_by_key(|(_, entry)| entry.settled.as_ref().map(|(at, ..)| *at))
                    .map(|(key, _)| key.clone())
            {
                cache.entries.remove(&oldest);
            }
        } else {
            cache.entries.remove(&key);
        }
    }
    cache.dispatch(&app);
}

fn rotate_misses(ids: &mut Vec<String>, last_attempt: &mut Option<String>) {
    if let Some(last) = last_attempt.as_ref() {
        let next = ids.partition_point(|id| id <= last);
        ids.rotate_left(next);
    }
    ids.truncate(PAGE_LIMIT);
    *last_attempt = ids.last().cloned();
}

#[cfg(test)]
#[test]
fn active_sessions_rotate_past_persistent_placement_misses() {
    let missing: Vec<_> = (0..=PAGE_LIMIT).map(|id| format!("ses_{id:03}")).collect();
    let mut last_attempt = None;
    let mut first = missing.clone();
    rotate_misses(&mut first, &mut last_attempt);
    assert_eq!(first, missing[..PAGE_LIMIT]);
    let mut next = missing.clone();
    rotate_misses(&mut next, &mut last_attempt);
    assert_eq!(next[0], missing[PAGE_LIMIT]);
    assert_eq!(next.len(), PAGE_LIMIT);
}

async fn prove(
    app: &Shared,
    workspace: &Workspace,
    dir: &str,
    previous: Option<OwnedProof>,
    discover: bool,
) -> ((u64, u64), Coverage) {
    let before = worktrees::event_inventory_revision(app, workspace.id);
    if let Some(proof) = previous
        && proof.authority().is_none_or(|authority| authority.current(app))
        && let Some(proof) = watch(app, proof).await
    {
        return (before, Coverage::Owned(proof));
    }
    if !discover {
        return (before, Coverage::Unknown);
    }
    let coverage = match worktrees::active_checkout_proof(app, workspace, dir).await {
        Ok(Some(proof)) => watch(app, proof).await.map_or(Coverage::Unknown, Coverage::Owned),
        Ok(None) => Coverage::Outside,
        Err(()) => Coverage::Unknown,
    };
    (before, coverage)
}

async fn watch(app: &Shared, proof: OwnedProof) -> Option<Arc<CheckedCheckout>> {
    let app = app.clone();
    tokio::task::spawn_blocking(move || {
        let guard = ActiveCheckoutGuard::arm(std::slice::from_ref(&proof)).ok()?;
        (proof.live(&app) && !guard.is_tripped())
            .then(|| Arc::new(CheckedCheckout { proof, guard, checked_at: Instant::now() }))
    })
    .await
    .ok()
    .flatten()
}

pub(super) fn project(
    app: Shared,
    workspace: Workspace,
    endpoint: Arc<Endpoint>,
    principal: crate::auth::Principal,
    mut native: Value,
    after: Option<&str>,
) -> Result<Response, Error> {
    let revision = {
        let mut tracker = app.session_placement.lock().unwrap();
        if !app.native.current(&endpoint) {
            return Err(upstream_error());
        }
        tracker.track_display(&endpoint);
        tracker.revision()
    };
    let active = native["data"].as_object_mut().ok_or_else(upstream_error)?;
    let after = after
        .map(|token| {
            app.resolve_active_cursor(workspace.id, token)
                .ok_or_else(|| error(Status::BAD_REQUEST, "Invalid active session cursor"))
        })
        .transpose()?;
    let mut ids: Vec<_> =
        active.keys().filter(|sid| after.as_ref().is_none_or(|(after, _)| *sid > after)).cloned().collect();
    ids.sort_unstable();
    let placements = {
        let tracker = app.session_placement.lock().unwrap();
        ids.iter()
            .map(|id| (!tracker.changed(revision, id)).then(|| tracker.locations.get(&endpoint, id)).flatten())
            .collect::<Vec<_>>()
    };
    let dirs = placements
        .iter()
        .filter_map(|placement| match &placement.as_ref()?.location {
            Location::Directory(dir) => Some(dir.clone()),
            _ => None,
        })
        .collect();
    let ownership = Proofs::checkouts(&app, &workspace, &endpoint, dirs);
    let mut verified = HashMap::new();
    let mut unresolved = false;
    let mut missing = Vec::new();
    let mut examined = Vec::new();
    let mut next = None;
    let mut coverage_expires = None;
    let total = ids.len();
    let worktree_revision = worktrees::inventory_revision(&app);
    for (index, (id, placement)) in ids.into_iter().zip(placements).enumerate() {
        examined.push(id.clone());
        if let Some(placement) = &placement {
            coverage_expires =
                Some(coverage_expires.map_or(placement.expires, |at: Instant| at.min(placement.expires)));
        }
        match placement {
            Some(session_placement::Placement { location: Location::Directory(dir), expires }) => {
                match &ownership[&dir] {
                    Coverage::Owned(proof) => {
                        verified.insert(id.clone(), (proof.clone(), expires));
                    }
                    Coverage::Outside => {}
                    Coverage::Unknown => unresolved = true,
                }
            }
            Some(_) => {}
            None => {
                unresolved = true;
                if crate::opencode::valid_id(&id) {
                    missing.push(id.clone());
                }
            }
        }
        if verified.len() >= PAGE_LIMIT && index + 1 < total {
            next = Some(id);
            break;
        }
    }
    if crate::bench::fixture_route_tracing() {
        crate::bench::route_trace(format_args!(
            "active-cache candidates={total} placement-misses={} checkouts={} verified={}",
            missing.len(),
            ownership.len(),
            verified.len(),
        ));
    }
    Proofs::warm_locations(&app, &workspace, &endpoint, missing, revision);
    principal.live()?;
    let wid = workspace.id.to_string();
    if !app.workspace(&wid).is_ok_and(|current| current.path == workspace.path) {
        return Err(not_found());
    }
    if !app.native.current(&endpoint) {
        return Err(upstream_error());
    }
    let changed: HashSet<_> = app.session_placement_changed_ids(revision, &examined).into_iter().collect();
    let before = verified.len();
    let now = Instant::now();
    verified.retain(|id, (proof, expires)| !changed.contains(id) && *expires > now && proof.current(&app));
    active.retain(|id, _| verified.contains_key(id));
    unresolved |= verified.len() != before
        || !changed.is_empty()
        || coverage_expires.is_some_and(|at| at <= now)
        || worktree_revision != worktrees::inventory_revision(&app)
        || after.as_ref().is_some_and(|(after, rev)| app.session_placement_changed_at_or_before(*rev, after));

    native["paginated"] = json!(true);
    if unresolved {
        native["incomplete"] = json!(true);
    } else if let Some(fields) = native.as_object_mut() {
        fields.remove("incomplete");
    }
    if let Some(next) = next {
        let prefix_revision = after.as_ref().map_or(revision, |(_, rev)| (*rev).min(revision));
        native["nextCursor"] = json!(app.issue_active_cursor(workspace.id, next, prefix_revision));
    }
    let guarded_ids: Vec<_> = if unresolved { verified.keys().cloned().collect() } else { examined };
    if unresolved {
        coverage_expires = verified.values().map(|(_, expires)| *expires).min();
    }
    let mut checkouts = Vec::new();
    for (proof, _) in verified.into_values() {
        if !checkouts.iter().any(|other| Arc::ptr_eq(other, &proof)) {
            checkouts.push(proof);
        }
    }
    let proofs = Arc::new(checkouts);
    let payload = Bytes::from(serde_json::to_vec(&native).map_err(|_| upstream_error())?);
    let length = axum::http::HeaderValue::from(payload.len());
    let base_abort =
        crate::shared::stream_abort(app.clone(), wid.clone(), workspace.clone(), endpoint.clone(), principal.0.clone());
    let fence = {
        let (app, proofs) = (app.clone(), proofs.clone());
        move || {
            principal.live().is_err()
                || !app.native.current(&endpoint)
                || coverage_expires.is_some_and(|at| at <= Instant::now())
                || !app.workspace(&wid).is_ok_and(|current| current.path == workspace.path)
                || (!unresolved && worktree_revision != worktrees::inventory_revision(&app))
                || ((!guarded_ids.is_empty() || !unresolved)
                    && app.session_placement_changed_since(revision, &guarded_ids))
                || proofs.iter().any(|proof| !proof.current(&app))
        }
    };
    let write_fence = fence.clone();
    let body = Body::from_stream(async_stream::stream! {
        if fence() {
            yield Err(std::io::Error::other("active session placement revoked"));
        } else {
            yield Ok(payload);
        }
    });
    let abort = Box::pin(async move {
        let revoked = async {
            while !write_fence() {
                let mut signals: Vec<_> = proofs.iter().map(|proof| Box::pin(proof.guard.notify.notified())).collect();
                signals.push(Box::pin(app.session_placement_changed.notified()));
                signals.push(Box::pin(app.linked_authority_changed.notified()));
                if write_fence() {
                    return;
                }
                tokio::select! {
                    _ = futures_util::future::select_all(signals) => {}
                    // Deletion fences and expiry can revoke without notifying.
                    _ = tokio::time::sleep(Duration::from_millis(50)) => {}
                }
            }
        };
        tokio::select! { _ = base_abort => {}, _ = revoked => {} }
    });
    let mut response = (
        [
            (header::CONTENT_TYPE, axum::http::HeaderValue::from_static("application/json")),
            (header::CACHE_CONTROL, axum::http::HeaderValue::from_static("no-store")),
            (header::CONTENT_LENGTH, length),
        ],
        body,
    )
        .into_response();
    response.extensions_mut().insert(crate::shared::CancelWrite::new(abort));
    Ok(response)
}
