//! Batch placement for active-session reads (paginated and non-paginated) via one scoped
//! catalogue traversal with request-local deduplicated checkout proofs. Any active ID not
//! placed here falls back to the per-ID lookup path in `scan.rs`.
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Duration,
};

use futures_util::{FutureExt, StreamExt, stream};
use serde_json::Value;
use tokio::time::{Instant, timeout_at};

use super::{
    budgets::POINT_READ_CONCURRENCY,
    catalogue::{ScopeQuery, scoped_catalogue},
};
use crate::{
    Shared, Workspace,
    opencode::{Endpoint, proof_read::ProofReadBudget, read_json, session_location_at, session_location_before},
    worktrees::{self, OwnedProof},
};

const CATALOGUE_LIMIT: usize = 100;
const CATALOGUE_MAX_PAGES: usize = 2;

pub(super) enum BatchOutcome {
    Owned(OwnedProof),
    Foreign,
    Uncertain,
}

#[derive(Default)]
pub(super) struct BatchPlacement {
    placements: HashMap<String, Option<String>>,
    checkouts: HashMap<String, Result<Option<OwnedProof>, ()>>,
    scope: Option<ScopeQuery>,
    root_local: Option<Arc<worktrees::Physical>>,
    armed_deadline: Option<Instant>,
}

impl BatchPlacement {
    pub(super) fn scope(&self) -> Option<&ScopeQuery> {
        self.scope.as_ref()
    }

    pub(super) fn root_local(&self) -> Option<Arc<worktrees::Physical>> {
        self.root_local.clone()
    }

    pub(super) fn armed_deadline(&self) -> Option<Instant> {
        self.armed_deadline
    }

    pub(super) fn has_placement(&self, sid: &str) -> bool {
        self.placements.contains_key(sid)
    }

    pub(super) fn placed_ids(&self) -> HashSet<String> {
        self.placements.keys().cloned().collect()
    }

    pub(super) fn resolved(&self, sid: &str) -> Option<BatchOutcome> {
        match self.placements.get(sid)? {
            None => Some(BatchOutcome::Foreign),
            Some(dir) => match self.checkouts.get(dir)? {
                Ok(Some(proof)) => Some(BatchOutcome::Owned(proof.clone())),
                Ok(None) => Some(BatchOutcome::Foreign),
                Err(()) => Some(BatchOutcome::Uncertain),
            },
        }
    }
}

#[derive(Default)]
pub(super) struct LocationLookup {
    pub(super) locations: HashMap<String, Option<String>>,
    pub(super) timed_out: bool,
}

async fn checkout(
    app: &Shared,
    workspace: &Workspace,
    dir: String,
    root_local: Option<Arc<worktrees::Physical>>,
) -> (String, Result<Option<OwnedProof>, ()>) {
    let result = crate::diagnostics::suppress(worktrees::owns_proof_registered_first_with_local(
        app, workspace, &dir, root_local,
    ))
    .await;
    (dir, result)
}

pub(super) async fn batch_place(
    app: &Shared,
    workspace: &Workspace,
    endpoint: &Arc<Endpoint>,
    ids: &[String],
    filter_deadline: Instant,
    page_budget: Option<Duration>,
) -> BatchPlacement {
    let mut batch = BatchPlacement::default();
    let mut deadline = filter_deadline;
    let mut budget_armed = false;
    let scope_started = Instant::now();
    let Ok((scope, root_local)) = scoped_catalogue(app, workspace, endpoint, deadline).await else {
        trace("scope", scope_started);
        return batch;
    };
    batch.root_local = root_local;
    batch.scope = Some(scope.clone());
    trace("scope", scope_started);
    let Ok(url) = endpoint.url.join("/api/session") else { return batch };
    let targets: HashSet<_> = ids.iter().map(String::as_str).collect();
    let mut cursors = HashSet::new();
    let mut cursor: Option<String> = None;
    for _ in 0..CATALOGUE_MAX_PAGES {
        if Instant::now() >= deadline {
            break;
        }
        let mut req = app.native.client_for(endpoint).get(url.clone()).basic_auth("opencode", Some(&endpoint.password));
        if let Some(cursor) = &cursor {
            req = req.query(&[("cursor", cursor)]);
        } else {
            req = req.query(&[scope.query(), ("limit", "100"), ("order", "desc")]);
        }
        let started = Instant::now();
        let page = match timeout_at(deadline, async {
            let response = req.send().await.ok()?.error_for_status().ok()?;
            read_json(response, 2 * 1024 * 1024).await.ok()
        })
        .await
        {
            Ok(Some(page)) => {
                trace("catalogue", started);
                page
            }
            Ok(None) | Err(_) => {
                trace("catalogue", started);
                break;
            }
        };
        let Some(rows) = page["data"].as_array().filter(|rows| rows.len() <= CATALOGUE_LIMIT) else { break };
        let Some(cursor_fields) = page["cursor"].as_object() else { break };
        let mut dirs = HashSet::new();
        let mut found = HashMap::new();
        let valid = rows.iter().all(|row| {
            let Some(id) = row["id"].as_str().filter(|id| crate::opencode::valid_id(id)) else { return false };
            if !scope.matches(row) {
                return false;
            }
            if !targets.contains(id) {
                return true;
            }
            let dir = if row["location"].get("workspaceID").is_some() {
                None
            } else {
                let Some(dir) = row["location"]["directory"].as_str().filter(|d| !d.is_empty()) else { return false };
                if !batch.checkouts.contains_key(dir) {
                    dirs.insert(dir.to_owned());
                }
                Some(dir.to_owned())
            };
            if batch.placements.get(id).is_some_and(|known| known != &dir) {
                batch.placements.remove(id);
                return false;
            }
            found.insert(id.to_owned(), dir).is_none()
        });
        if !valid {
            break;
        }
        batch.placements.extend(found);
        if !dirs.is_empty() {
            let started = Instant::now();
            let root_local = batch.root_local();
            let mut checks =
                stream::iter(dirs.into_iter().map(|dir| checkout(app, workspace, dir, root_local.clone())))
                    .buffer_unordered(8);
            let mut checkout_timed_out = false;
            loop {
                match timeout_at(deadline, checks.next()).await {
                    Ok(Some((dir, proof))) => {
                        batch.checkouts.insert(dir, proof);
                    }
                    Ok(None) => break,
                    Err(_) => {
                        checkout_timed_out = true;
                        break;
                    }
                }
            }
            trace("checkouts", started);
            if checkout_timed_out {
                break;
            }
        }
        if let Some(page_budget) = page_budget
            && !budget_armed
            && ids.first().is_some_and(|first| batch.resolved(first).is_some())
            && worktrees::is_inventory_warm(app, workspace)
        {
            budget_armed = true;
            deadline = filter_deadline.min(Instant::now() + page_budget);
            batch.armed_deadline = Some(deadline);
        }
        if batch.placements.len() == targets.len() {
            break;
        }
        match cursor_fields.get("next") {
            None | Some(Value::Null) => break,
            Some(Value::String(next))
                if !rows.is_empty() && !next.is_empty() && next.len() <= 8192 && cursors.insert(next.clone()) =>
            {
                cursor = Some(next.clone())
            }
            _ => break,
        }
    }
    batch
}

/// Reads current native session locations for `targets` via a bounded scoped catalogue traversal
/// (at most `CATALOGUE_MAX_PAGES` pages). Any ID not returned by the catalogue is omitted from
/// `locations` so callers fall back to per-ID lookup (`session_location_before` / `session_location_at`).
pub(super) async fn lookup_locations(
    app: &Shared,
    endpoint: &Arc<Endpoint>,
    scope: &ScopeQuery,
    targets: &HashSet<&str>,
    deadline: Instant,
    stage: &str,
) -> LocationLookup {
    let mut out = LocationLookup::default();
    if targets.is_empty() {
        return out;
    }
    let Ok(url) = endpoint.url.join("/api/session") else { return out };
    let mut cursors = HashSet::new();
    let mut cursor: Option<String> = None;
    for _ in 0..CATALOGUE_MAX_PAGES {
        if Instant::now() >= deadline {
            out.timed_out = true;
            break;
        }
        let mut req = app.native.client_for(endpoint).get(url.clone()).basic_auth("opencode", Some(&endpoint.password));
        if let Some(cursor) = &cursor {
            req = req.query(&[("cursor", cursor)]);
        } else {
            req = req.query(&[scope.query(), ("limit", "100"), ("order", "desc")]);
        }
        let started = Instant::now();
        let page = match timeout_at(deadline, async {
            let response = req.send().await.ok()?.error_for_status().ok()?;
            read_json(response, 2 * 1024 * 1024).await.ok()
        })
        .await
        {
            Ok(Some(page)) => {
                trace(stage, started);
                page
            }
            Ok(None) => {
                trace(stage, started);
                break;
            }
            Err(_) => {
                trace(stage, started);
                out.timed_out = true;
                break;
            }
        };
        let Some(rows) = page["data"].as_array().filter(|rows| rows.len() <= CATALOGUE_LIMIT) else { break };
        let Some(cursor_fields) = page["cursor"].as_object() else { break };
        let mut found = HashMap::new();
        let valid = rows.iter().all(|row| {
            let Some(id) = row["id"].as_str().filter(|id| crate::opencode::valid_id(id)) else { return false };
            if !scope.matches(row) {
                return false;
            }
            if !targets.contains(id) {
                return true;
            }
            let dir = if row["location"].get("workspaceID").is_some() {
                None
            } else {
                let Some(dir) = row["location"]["directory"].as_str().filter(|d| !d.is_empty()) else { return false };
                Some(dir.to_owned())
            };
            if out.locations.get(id).is_some_and(|known| known != &dir) {
                out.locations.remove(id);
                return false;
            }
            found.insert(id.to_owned(), dir).is_none()
        });
        if !valid {
            break;
        }
        out.locations.extend(found);
        if out.locations.len() == targets.len() {
            break;
        }
        match cursor_fields.get("next") {
            None | Some(Value::Null) => break,
            Some(Value::String(next))
                if !rows.is_empty() && !next.is_empty() && next.len() <= 8192 && cursors.insert(next.clone()) =>
            {
                cursor = Some(next.clone())
            }
            _ => break,
        }
    }
    out
}

async fn confirm_per_id(
    app: &Shared,
    endpoint: &Arc<Endpoint>,
    targets: Vec<(String, String)>,
    proof_budget: Option<&ProofReadBudget>,
) -> bool {
    if targets.is_empty() {
        return true;
    }
    let mut checks = stream::iter(targets.into_iter().map(|(sid, expected_dir)| async move {
        let res = match proof_budget {
            Some(budget) => session_location_before(app, endpoint, &sid, budget).await,
            None => session_location_at(app, endpoint, &sid).await,
        };
        matches!(res, Ok(Some(ref dir)) if dir == &expected_dir)
    }))
    .buffered(POINT_READ_CONCURRENCY);
    while let Some(ok) = checks.next().await {
        if !ok {
            return false;
        }
    }
    true
}

/// Confirms every `(sid, expected_dir)` in `targets`. IDs placed by the first catalogue pass are
/// checked with a bounded scoped catalogue re-read (falling back per-ID if absent); all other IDs
/// go directly to per-ID lookups. When `reverse_order` is true, verification runs in the reverse
/// order of the forward pass (`direct` per-ID targets reversed, then catalogue batch and reversed
/// fallback) covering every surviving target.
#[allow(clippy::too_many_arguments)]
pub(super) async fn confirm_placements_batched(
    app: &Shared,
    endpoint: &Arc<Endpoint>,
    scope: Option<&ScopeQuery>,
    catalogue_placed: &HashSet<String>,
    targets: &[(String, String)],
    reverse_order: bool,
    deadline: Instant,
    proof_budget: Option<&ProofReadBudget>,
    stage: &str,
) -> bool {
    if targets.is_empty() {
        return true;
    }
    let mut batch_targets = Vec::new();
    let mut direct_targets = Vec::new();
    for item in targets {
        if scope.is_some() && catalogue_placed.contains(&item.0) {
            batch_targets.push(item.clone());
        } else {
            direct_targets.push(item.clone());
        }
    }
    if reverse_order {
        direct_targets.reverse();
        if !confirm_per_id(app, endpoint, std::mem::take(&mut direct_targets), proof_budget).await {
            return false;
        }
    }
    if let Some(scope) = scope
        && !batch_targets.is_empty()
    {
        let target_set: HashSet<&str> = batch_targets.iter().map(|(sid, _)| sid.as_str()).collect();
        let lookup = lookup_locations(app, endpoint, scope, &target_set, deadline, stage).await;
        if lookup.timed_out {
            return false;
        }
        let mut missing = Vec::new();
        for (sid, expected_dir) in &batch_targets {
            match lookup.locations.get(sid) {
                Some(Some(dir)) if dir == expected_dir => {}
                Some(_) => return false,
                None => missing.push((sid.clone(), expected_dir.clone())),
            }
        }
        if reverse_order {
            missing.reverse();
        }
        if !confirm_per_id(app, endpoint, missing, proof_budget).await {
            return false;
        }
    }
    if !reverse_order {
        return confirm_per_id(app, endpoint, direct_targets, proof_budget).await;
    }
    true
}

type DirProofFlight =
    futures_util::future::Shared<futures_util::future::BoxFuture<'static, Result<Option<OwnedProof>, ()>>>;

/// Request-local coalescer for `worktrees::owns_proof` so concurrent per-ID checks in Step 2
/// sharing the same checkout directory run one proof instead of N.
#[derive(Default)]
pub(super) struct DirProofCache {
    flights: std::sync::Mutex<HashMap<String, DirProofFlight>>,
}

impl DirProofCache {
    pub(super) async fn resolve(
        &self,
        app: &Shared,
        workspace: &Workspace,
        dir: String,
    ) -> Result<Option<OwnedProof>, ()> {
        let flight = {
            let mut map = self.flights.lock().unwrap();
            map.entry(dir.clone())
                .or_insert_with(|| {
                    let app = Arc::clone(app);
                    let workspace = workspace.clone();
                    async move { worktrees::owns_proof(&app, &workspace, &dir).await }.boxed().shared()
                })
                .clone()
        };
        flight.await
    }
}

pub(super) fn trace(step: &str, started: Instant) {
    if crate::bench::fixture_route_tracing() {
        crate::bench::route_trace(format_args!("active-page step={step} elapsed-ms={}", started.elapsed().as_millis()));
    }
}
