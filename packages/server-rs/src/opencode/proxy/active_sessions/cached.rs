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

pub(crate) struct Proofs {
    entries: Lock<HashMap<(Uuid, Arc<str>), Entry>>,
    checkout_slots: Arc<Semaphore>,
    checkout_attempts: Lock<VecDeque<(Uuid, Arc<str>)>>,
    placement_slots: Arc<Semaphore>,
    last_placement_attempt: Lock<Option<String>>,
}

impl Default for Proofs {
    fn default() -> Self {
        Self {
            entries: Default::default(),
            checkout_slots: Arc::new(Semaphore::new(CHECKOUT_CONCURRENCY)),
            checkout_attempts: Default::default(),
            placement_slots: Arc::new(Semaphore::new(1)),
            last_placement_attempt: Default::default(),
        }
    }
}

impl Proofs {
    #[cfg(test)]
    pub(crate) fn has_checkout(&self, workspace: Uuid, dir: Arc<str>) -> bool {
        self.entries.lock().unwrap().contains_key(&(workspace, dir))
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
        order_checkouts(&mut dirs, workspace.id, &app.active_checkout_proofs.checkout_attempts.lock().unwrap());
        dirs.into_iter().map(|dir| (dir.clone(), Self::checkout(app, workspace, endpoint, dir, None))).collect()
    }

    fn checkout(
        app: &Shared,
        workspace: &Workspace,
        endpoint: &Arc<Endpoint>,
        dir: Arc<str>,
        listed: Option<OwnedProof>,
    ) -> Coverage {
        let cache = &app.active_checkout_proofs;
        let revision = worktrees::event_inventory_revision(app, workspace.id);
        let key = (workspace.id, dir.clone());
        let mut entries = cache.entries.lock().unwrap();
        let coverage = entries.get(&key).map_or(Coverage::Unknown, |entry| entry.read(app, endpoint, revision));
        if entries.get(&key).is_some_and(|entry| {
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
        let Ok(slot) = cache.checkout_slots.clone().try_acquire_owned() else { return coverage };
        if entries.len() >= MAX_CHECKOUTS && !entries.contains_key(&key) {
            if let Some(oldest) = entries
                .iter()
                .filter(|(_, entry)| !entry.pending)
                .map(|(key, entry)| (key.clone(), entry.settled.as_ref().map(|(at, ..)| *at)))
                .min_by_key(|(_, at)| *at)
                .map(|(key, _)| key)
            {
                entries.remove(&oldest);
            } else {
                return coverage;
            }
        }
        let source = Arc::downgrade(endpoint);
        let entry = entries.entry(key.clone()).or_insert_with(|| Entry {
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
        if !entry.endpoint.ptr_eq(&source) {
            entry.settled = None;
            entry.endpoint = source.clone();
        }
        entry.pending = true;
        drop(entries);
        {
            let mut attempts = cache.checkout_attempts.lock().unwrap();
            attempts.retain(|attempt| attempt != &key);
            if attempts.len() == MAX_CHECKOUTS {
                attempts.pop_front();
            }
            attempts.push_back(key.clone());
        }
        let (app, workspace, endpoint) = (app.clone(), workspace.clone(), endpoint.clone());
        tokio::spawn(async move {
            let _slot = slot;
            let started = Instant::now();
            let read = tokio::select! {
                _ = app.native.wait_retired(&endpoint) => None,
                _ = super::workspace_closed_guard(app.clone(), workspace.id.to_string(), workspace.id, workspace.path.clone()) => None,
                proof = tokio::time::timeout(CHECKOUT_BUDGET, prove(&app, &workspace, &dir, previous, discover)) => proof.ok(),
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
            let mut entries = app.active_checkout_proofs.entries.lock().unwrap();
            let Some(entry) = entries.get_mut(&key).filter(|entry| entry.endpoint.ptr_eq(&source)) else { return };
            let Some((revision, coverage)) = read else {
                entries.remove(&key);
                return;
            };
            entry.pending = false;
            if !matches!(coverage, Coverage::Unknown)
                || !matches!(entry.read(&app, &endpoint, revision), Coverage::Owned(_))
            {
                entry.settled = Some((Instant::now(), revision, coverage));
            }
        });
        coverage
    }

    pub(super) fn warm_activity(app: &Shared, workspace: &Workspace, endpoint: &Arc<Endpoint>, mut ids: Vec<String>) {
        let revision = {
            let mut tracker = app.session_placement.lock().unwrap();
            if !app.native.current(endpoint) {
                return;
            }
            tracker.track_display(endpoint, app.active_stream());
            ids.retain(|id| crate::opencode::valid_id(id) && tracker.locations.get(endpoint, id).is_none());
            tracker.revision()
        };
        ids.sort_unstable();
        Self::warm_locations(app, workspace, endpoint, ids, revision);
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

fn order_checkouts(dirs: &mut [Arc<str>], workspace: Uuid, attempts: &VecDeque<(Uuid, Arc<str>)>) {
    dirs.sort_by_cached_key(|dir| {
        (attempts.iter().position(|(id, attempted)| *id == workspace && attempted == dir), dir.clone())
    });
}

#[cfg(test)]
#[test]
fn active_sessions_checkout_slots_favor_untried_then_oldest() {
    let workspace = Uuid::new_v4();
    let mut dirs: Vec<Arc<str>> = ["a", "b", "c", "d", "healthy"].map(Arc::from).into();
    let attempts = [1, 3, 0, 2].map(|index| (workspace, dirs[index].clone())).into();
    order_checkouts(&mut dirs, workspace, &attempts);
    assert_eq!(dirs.iter().map(AsRef::as_ref).collect::<Vec<&str>>(), ["healthy", "b", "d", "a", "c"]);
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
    let (revision, observed) = {
        let mut tracker = app.session_placement.lock().unwrap();
        let current = app.active_stream();
        tracker.track_display(&endpoint, current);
        (tracker.revision(), current)
    };
    let activity_incomplete = native["incomplete"].as_bool() == Some(true);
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
    let mut unresolved = activity_incomplete;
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
            "active-cache candidates={total} placement-misses={} checkouts={} verified={} activity-incomplete={activity_incomplete}",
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
    let fence_placement = !guarded_ids.is_empty();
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
                || (fence_placement && app.active_stream() != observed)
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
                    // Deletion fences, stream transitions and expiry can revoke without notifying.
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

pub(in crate::opencode::proxy) fn display(
    app: Shared,
    workspace: Workspace,
    principal: crate::auth::Principal,
    after: Option<&str>,
) -> Result<Response, Error> {
    principal.live()?;
    if let Some(endpoint) = app.native.endpoint().filter(|endpoint| app.native.current(endpoint)) {
        let snapshot = super::activity::Activity::snapshot(&app, &workspace, &endpoint);
        project(app, workspace, endpoint, principal, snapshot, after)
    } else {
        if let Some(token) = after
            && app.resolve_active_cursor(workspace.id, token).is_none()
        {
            return Err(error(Status::BAD_REQUEST, "Invalid active session cursor"));
        }
        Ok(([(header::CACHE_CONTROL, "no-store")], axum::Json(json!({"data":{}, "paginated":true, "incomplete":true})))
            .into_response())
    }
}

pub(in crate::opencode::proxy) fn display_query(query: Option<&str>) -> Option<Option<String>> {
    let mut after = None;
    let mut paginated = false;
    for (name, value) in url::form_urlencoded::parse(query?.as_bytes()) {
        match name.as_ref() {
            "paginated" if value == "1" || value.eq_ignore_ascii_case("true") => paginated = true,
            "after" if !value.is_empty() && value.len() <= 256 && after.is_none() => after = Some(value.into_owned()),
            _ => return None,
        }
    }
    (paginated || after.is_some()).then_some(after)
}
