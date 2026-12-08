//! One activity read and one scoped catalogue traversal, with request-local checkout proofs.
use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use axum::{
    body::{Body, Bytes},
    http::header,
    response::{IntoResponse, Response},
};
use futures_util::{StreamExt, stream};
use serde_json::{Value, json};
use tokio::time::{Instant, timeout_at};

use crate::{
    App, Error, Shared, Workspace, not_found,
    opencode::{Endpoint, read_json, upstream_error},
    worktrees::{self, OwnedProof},
};

const PAGE_LIMIT: usize = 128;
const CATALOGUE_LIMIT: usize = 100;

struct Checked {
    proof: OwnedProof,
    fences: Vec<Arc<AtomicBool>>,
}

impl Checked {
    fn current(&self, app: &App) -> bool {
        self.fences.iter().all(|fence| fence.load(Ordering::Acquire))
            && self.proof.authority().is_none_or(|authority| authority.current(app))
    }
}

#[derive(Default)]
struct Scan {
    placements: HashMap<String, Option<String>>,
    checkouts: HashMap<String, Result<Option<Checked>, ()>>,
    exhausted: bool,
}

async fn checkout(app: &Shared, workspace: &Workspace, dir: String) -> (String, Result<Option<Checked>, ()>) {
    let result = async {
        let Some(proof) =
            crate::automation::diagnostics::suppress(worktrees::owns_proof_registered_first(app, workspace, &dir))
                .await?
        else {
            return Ok(None);
        };
        let (app, id) = (app.clone(), workspace.id);
        tokio::task::spawn_blocking(move || {
            let fences = proof.fence_directories().iter().map(|dir| worktrees::fence::capture_display(dir)).collect();
            super::run_proof_hook(id, proof.directory());
            let checked = Checked { proof, fences };
            if checked.proof.live(&app) && checked.current(&app) { Ok(Some(checked)) } else { Err(()) }
        })
        .await
        .map_err(|_| ())?
    }
    .await;
    (dir, result)
}

async fn scan(
    app: &Shared,
    workspace: &Workspace,
    endpoint: &Arc<Endpoint>,
    ids: &[String],
    deadline: Instant,
) -> Scan {
    let mut scan = Scan::default();
    let scope_started = Instant::now();
    let Ok(scope) = super::scoped_catalogue(app, workspace, endpoint, deadline).await else {
        trace("scope", scope_started);
        return scan;
    };
    trace("scope", scope_started);
    let Ok(url) = endpoint.url.join("/api/session") else { return scan };
    let targets: HashSet<_> = ids.iter().map(String::as_str).collect();
    let mut cursors = HashSet::new();
    let mut cursor: Option<String> = None;
    while Instant::now() < deadline {
        let mut req = app.native.client.get(url.clone()).basic_auth("opencode", Some(&endpoint.password));
        if let Some(cursor) = &cursor {
            req = req.query(&[("cursor", cursor)]);
        } else {
            req = req.query(&[scope.query(), ("limit", "100"), ("order", "desc")]);
        }
        let started = Instant::now();
        let page = timeout_at(deadline, async {
            let response = req.send().await.ok()?.error_for_status().ok()?;
            read_json(response, 2 * 1024 * 1024).await.ok()
        })
        .await
        .ok()
        .flatten();
        trace("catalogue", started);
        let Some(page) = page else { break };
        let Some(rows) = page["data"].as_array().filter(|rows| rows.len() <= CATALOGUE_LIMIT) else { break };
        let Some(cursor_fields) = page["cursor"].as_object() else { break };
        // A malformed page establishes neither placement nor absence.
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
                if !scan.checkouts.contains_key(dir) {
                    dirs.insert(dir.to_owned());
                }
                Some(dir.to_owned())
            };
            if scan.placements.get(id).is_some_and(|known| known != &dir) {
                scan.placements.remove(id);
                return false;
            }
            found.insert(id.to_owned(), dir).is_none()
        });
        if !valid {
            break;
        }
        scan.placements.extend(found);
        let started = Instant::now();
        let mut checks = stream::iter(dirs.into_iter().map(|dir| checkout(app, workspace, dir))).buffer_unordered(8);
        while let Ok(Some((dir, proof))) = timeout_at(deadline, checks.next()).await {
            scan.checkouts.insert(dir, proof);
        }
        trace("checkouts", started);
        match cursor_fields.get("next") {
            None | Some(Value::Null) => {
                scan.exhausted = true;
                break;
            }
            Some(Value::String(next))
                if !rows.is_empty() && !next.is_empty() && next.len() <= 8192 && cursors.insert(next.clone()) =>
            {
                cursor = Some(next.clone())
            }
            _ => break,
        }
        if scan.placements.len() == targets.len() {
            break;
        }
    }
    scan
}

pub(super) fn trace(step: &str, started: Instant) {
    if crate::bench::fixture_route_tracing() {
        crate::bench::route_trace(format_args!("active-page step={step} elapsed-ms={}", started.elapsed().as_millis()));
    }
}

pub(super) async fn project(
    app: Shared,
    workspace: Workspace,
    endpoint: Arc<Endpoint>,
    principal: crate::auth::Principal,
    mut native: Value,
    after: Option<String>,
    deadline: Instant,
) -> Result<Response, Error> {
    let wid = workspace.id.to_string();
    let after = after
        .map(|token| {
            app.resolve_active_cursor(workspace.id, &token)
                .ok_or_else(|| crate::error(axum::http::StatusCode::BAD_REQUEST, "Invalid active session cursor"))
        })
        .transpose()?;
    let active = native["data"].as_object_mut().ok_or_else(upstream_error)?;
    let mut ids: Vec<_> =
        active.keys().filter(|id| after.as_ref().is_none_or(|(after, _)| *id > after)).cloned().collect();
    ids.sort_unstable();
    let observed = app.session_placement_snapshot();
    let inventory_revision = worktrees::inventory_revision(&app);
    let mut scan = if ids.is_empty() {
        Scan::default()
    } else {
        tokio::select! {
            biased;
            _ = principal.0.cancelled() => return Err(crate::auth::unauthorized()),
            _ = app.native.wait_retired(&endpoint) => return Err(upstream_error()),
            _ = super::workspace_closed_guard(app.clone(), wid.clone(), workspace.id, workspace.path.clone()) => return Err(not_found()),
            scan = scan(&app, &workspace, &endpoint, &ids, deadline) => scan,
        }
    };
    // Recheck the distinct physical proofs together after the catalogue traversal. If
    // there is no time left, keep the already checked proofs subject to the live fences.
    if Instant::now() < deadline && !scan.checkouts.is_empty() {
        let checks: Vec<_> =
            scan.checkouts.values().filter_map(|r| r.as_ref().ok()?.as_ref().map(|c| c.proof.clone())).collect();
        let verify_app = app.clone();
        if let Ok(Ok(revoked)) = timeout_at(
            deadline,
            tokio::task::spawn_blocking(move || {
                checks
                    .into_iter()
                    .filter(|proof| !proof.live(&verify_app))
                    .map(|proof| proof.directory().to_owned())
                    .collect::<Vec<_>>()
            }),
        )
        .await
        {
            for dir in revoked {
                scan.checkouts.insert(dir, Err(()));
            }
        }
    }
    principal.live()?;
    if !app.native.current(&endpoint) {
        return Err(upstream_error());
    }
    if !app.workspace(&wid).is_ok_and(|current| current.path == workspace.path) {
        return Err(not_found());
    }
    let moved: HashSet<_> = app.session_placement_changed_ids(observed, &ids).into_iter().collect();
    let mut incomplete = after.as_ref().is_some_and(|(sid, rev)| app.session_placement_changed_at_or_before(*rev, sid))
        || (!ids.is_empty() && worktrees::inventory_revision(&app) != inventory_revision)
        || Instant::now() >= deadline;
    let mut included = HashSet::new();
    let mut examined = Vec::new();
    let mut directories = HashSet::new();
    let mut next = None;
    for (index, id) in ids.iter().enumerate() {
        examined.push(id.clone());
        if moved.contains(id) {
            incomplete = true;
            continue;
        }
        match scan.placements.get(id) {
            Some(Some(dir)) => match scan.checkouts.get(dir) {
                Some(Ok(Some(proof))) if proof.current(&app) => {
                    included.insert(id.clone());
                    directories.insert(dir.clone());
                }
                Some(Ok(None)) => {}
                _ => incomplete = true,
            },
            Some(None) => {}
            None if scan.exhausted => {}
            None => incomplete = true,
        }
        if included.len() == PAGE_LIMIT && index + 1 < ids.len() {
            next = Some(id.clone());
            break;
        }
    }
    active.retain(|id, _| included.contains(id));
    native["paginated"] = json!(true);
    if incomplete {
        native["incomplete"] = json!(true);
    }
    if let Some(next) = next {
        native["nextCursor"] =
            json!(app.issue_active_cursor(workspace.id, next, after.map_or(observed, |(_, rev)| rev.min(observed))));
    }
    let guarded_ids = if incomplete { included.into_iter().collect() } else { examined };
    let checks: Vec<_> =
        directories.into_iter().filter_map(|dir| scan.checkouts.remove(&dir)?.ok().flatten()).collect();
    let payload = Bytes::from(serde_json::to_vec(&native).map_err(|_| upstream_error())?);
    let length = axum::http::HeaderValue::from(payload.len());
    let base_abort =
        crate::shared::stream_abort(app.clone(), wid.clone(), workspace.clone(), endpoint.clone(), principal.0.clone());
    let live_app = app.clone();
    let fence = Arc::new(move || {
        principal.live().is_err()
            || !live_app.native.current(&endpoint)
            || !live_app.workspace(&wid).is_ok_and(|current| current.path == workspace.path)
            || (!guarded_ids.is_empty() && live_app.session_placement_changed_since(observed, &guarded_ids))
            || checks.iter().any(|check| !check.current(&live_app))
    });
    if fence() {
        return Err(upstream_error());
    }
    let body_fence = fence.clone();
    let body = Body::from_stream(async_stream::stream! {
        if body_fence() { yield Err(std::io::Error::other("active session placement revoked")); }
        else { yield Ok(payload); }
    });
    let abort = Box::pin(async move {
        let invalidated = async {
            while !fence() {
                tokio::select! {
                    _ = app.session_placement_changed.notified() => {}
                    _ = app.linked_authority_changed.notified() => {}
                    _ = tokio::time::sleep(std::time::Duration::from_millis(50)) => {}
                }
            }
        };
        tokio::select! { _ = base_abort => {}, _ = invalidated => {} }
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
