//! `POST /api/workspaces/:id/session-pruning/{preview,prune}` and
//! `POST /api/workspaces/:id/session-history/prune` (batch): cleanup of a session this workspace
//! owns, made by the server in the daemon's database ([`cleanup`]).
#[path = "pruning_contract.rs"]
mod contract;
#[path = "pruning_panel.rs"]
mod panel;

pub(crate) use panel::{location_project, panel_images_conversation, panel_method, panel_session_directory};

use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    time::Duration,
};

use axum::{
    Extension, Json,
    extract::{Path as RoutePath, Request, State},
    http::StatusCode as Status,
    response::{IntoResponse, Response},
};
use serde_json::Value;
use tokio::time::Instant;

use self::contract::{Action, Kind, ParsedInput, parse_request};
use super::history::cleanup;
use crate::{
    App, Error, Shared, Workspace,
    auth::Principal,
    error,
    opencode::{self, Endpoint},
    worktrees::{fence, ownership},
};

const SESSION_BODY_LIMIT: usize = 2 * 1024 * 1024;
pub async fn preview(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    RoutePath(id): RoutePath<String>,
    req: Request,
) -> Result<Response, Error> {
    Ok(handle(app, principal, id, Action::Preview, req).await)
}

pub async fn prune(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    RoutePath(id): RoutePath<String>,
    req: Request,
) -> Result<Response, Error> {
    Ok(handle(app, principal, id, Action::Prune, req).await)
}

pub(super) async fn batch(app: Shared, principal: Principal, id: String, req: Request) -> Result<Response, Error> {
    Ok(handle(app, principal, id, Action::Batch, req).await)
}

async fn handle(app: Shared, principal: Principal, id: String, action: Action, req: Request) -> Response {
    let parsed = match parse_request(&principal, action, req).await {
        Ok(parsed) => parsed,
        Err(response) => return *response,
    };

    let workspace = app.workspace(&id).ok();
    let base_dir = workspace.as_ref().and_then(|w| {
        w.location["directory"].as_str().map(str::to_owned).or_else(|| Some(w.path.to_string_lossy().into_owned()))
    });
    let ws_identity = workspace.as_ref().map(|w| fence::identity(&w.path));
    if base_dir.as_deref().is_some_and(fence::is_blocked) || ws_identity.as_deref().is_some_and(fence::is_blocked) {
        return error(Status::CONFLICT, "Worktree deletion is in progress").into_response();
    }

    let mut initial_displays = Vec::new();
    if let Some(base) = &base_dir {
        initial_displays.push(fence::capture_display(base));
    }
    if let Some(ws_id) = &ws_identity
        && base_dir.as_deref().map(fence::normalize).as_deref() != Some(fence::normalize(ws_id).as_str())
    {
        initial_displays.push(fence::capture_display(ws_id));
    }

    let deadline = Instant::now() + if parsed.trims() { Action::Batch.timeout() } else { action.timeout() };
    let run = async {
        let Some(workspace) = workspace else {
            return parsed.blocked_response();
        };
        let Ok(endpoint) = app.native.acquire(deadline).await else {
            return parsed.blocked_response();
        };
        let work = execute(&app, &principal, &workspace, &endpoint, &parsed, action, initial_displays, deadline);
        let result = tokio::select! {
            biased;
            _ = app.native.wait_retired(&endpoint) => parsed.blocked_response(),
            result = work => result,
        };
        if let Err(err) = principal.live() {
            return err.into_response();
        }
        result
    };

    tokio::select! {
        biased;
        _ = principal.0.cancelled() => crate::auth::unauthorized().into_response(),
        result = tokio::time::timeout_at(deadline, run) => result.unwrap_or_else(|_| parsed.blocked_response()),
    }
}

struct OwnedTarget {
    directory: String,
    path: PathBuf,
    anchor: PathBuf,
    anchor_id: String,
    checkout: ownership::DirectoryProof,
}

impl OwnedTarget {
    fn same_placement(&self, fresh: &Self) -> bool {
        self.path == fresh.path
            && self.anchor == fresh.anchor
            && self.anchor_id == fresh.anchor_id
            && self.checkout.same_checkout(&fresh.checkout)
    }
}

#[allow(clippy::too_many_arguments)]
async fn execute(
    app: &Shared,
    principal: &Principal,
    workspace: &Workspace,
    endpoint: &Arc<Endpoint>,
    parsed: &ParsedInput,
    action: Action,
    mut displays: Vec<Arc<AtomicBool>>,
    deadline: Instant,
) -> Response {
    let is_current = |displays: &[Arc<AtomicBool>]| {
        app.native.current(endpoint) && app.workspace_current(workspace) && displays.iter().all(|d| d.load(Relaxed))
    };
    let remaining = || deadline.saturating_duration_since(Instant::now());
    let forbidden = || error(Status::FORBIDDEN, "Session does not belong to workspace").into_response();

    if !is_current(&displays) {
        return parsed.blocked_response();
    }

    let Ok(session) = fetch_session(app, endpoint, &parsed.session_id, remaining()).await else {
        return parsed.blocked_response();
    };
    if !is_current(&displays) {
        return parsed.blocked_response();
    }

    let directory = match read_session_directory(&session, action) {
        Ok(dir) => dir,
        Err(Some(err)) => return err.into_response(),
        Err(None) => return parsed.blocked_response(),
    };

    let target = match prove_ownership(app, workspace, endpoint, &directory).await {
        Ok(Some(target)) => target,
        Ok(None) => {
            if !is_current(&displays) {
                return parsed.blocked_response();
            }
            return forbidden();
        }
        Err(()) => return parsed.blocked_response(),
    };
    if !is_current(&displays) {
        return parsed.blocked_response();
    }

    let entered = match enter_checkout(
        app,
        &target,
        action.mutating().then_some(parsed.session_id.as_str()),
        &mut displays,
        is_current,
    )
    .await
    {
        Ok(entered) => entered,
        Err(Some(error)) => return error.into_response(),
        Err(None) => return parsed.blocked_response(),
    };
    let Ok(latest) =
        revalidate(app, workspace, endpoint, &parsed.session_id, action, &target, &displays, remaining).await
    else {
        return parsed.blocked_response();
    };

    if action.mutating() {
        if !is_ordinary_session(&parsed.session_id, &latest) {
            return parsed.blocked_response();
        }
        let Ok(post_carrier) =
            revalidate(app, workspace, endpoint, &parsed.session_id, action, &target, &displays, remaining).await
        else {
            return parsed.blocked_response();
        };
        if !is_ordinary_session(&parsed.session_id, &post_carrier) {
            return parsed.blocked_response();
        }
    }

    if !is_current(&displays) || principal.0.is_cancelled() || Instant::now() >= deadline {
        return parsed.blocked_response();
    }

    // A session is cleaned at the project OpenCode gives its folder, and no other.
    match location_project(app, endpoint, &target.directory, remaining()).await {
        Ok(project) if latest["projectID"] == project.as_str() => {}
        Ok(_) => return Json(parsed.refused("not_deletable")).into_response(),
        Err(()) => return parsed.blocked_response(),
    }

    let write = match &parsed.kind {
        Kind::Write(write) => Arc::clone(write),
        Kind::Preview(message) => {
            // Read inline, so that `entered` releases at once when the caller leaves.
            let Some(reply) = cleanup::read(app, endpoint, &latest, message.clone(), deadline).await else {
                return parsed.blocked_response();
            };
            let unchanged =
                revalidate(app, workspace, endpoint, &parsed.session_id, action, &target, &displays, remaining).await;
            drop(entered);
            if unchanged.is_err() || !is_current(&displays) || principal.0.is_cancelled() {
                return parsed.blocked_response();
            }
            return Json(reply).into_response();
        }
    };
    let owner = cleanup::Owner {
        session: parsed.session_id.clone(),
        directory: target.directory.clone(),
        project: latest["projectID"].as_str().unwrap_or_default().to_owned(),
    };
    // Its own task: a write started keeps `entered` until it ends, whether or not the caller stays.
    let detached = tokio_util::sync::CancellationToken::new();
    let _observer = detached.clone().drop_guard();
    let (tx, rx) = tokio::sync::oneshot::channel();
    let (app_write, endpoint_write) = (app.clone(), endpoint.clone());
    let (workspace_write, principal_write) = (workspace.clone(), principal.0.clone());
    tokio::spawn(async move {
        let _entered = entered;
        // Nothing starts after the caller left or was told it failed, or once its place changed,
        // however long it waited for another write.
        let (app_wanted, endpoint_wanted) = (app_write.clone(), endpoint_write.clone());
        let wanted = move || {
            !detached.is_cancelled()
                && !principal_write.is_cancelled()
                && app_wanted.native.current(&endpoint_wanted)
                && app_wanted.workspace_current(&workspace_write)
                && displays.iter().all(|d| d.load(Relaxed))
                && Instant::now() < deadline
        };
        let _ = tx.send(cleanup::write(&app_write, &endpoint_write, owner, write, wanted).await);
    });
    match rx.await {
        Ok(reply) => Json(reply).into_response(),
        Err(_) => parsed.blocked_response(),
    }
}
fn is_json_content_type(headers: &reqwest::header::HeaderMap) -> bool {
    headers.get(reqwest::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).is_some_and(|ct| {
        let essence = ct.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
        essence == "application/json" || essence.ends_with("+json")
    })
}

async fn enter_checkout(
    app: &App,
    target: &OwnedTarget,
    mutating_session: Option<&str>,
    displays: &mut Vec<Arc<AtomicBool>>,
    is_current: impl Fn(&[Arc<AtomicBool>]) -> bool,
) -> Result<fence::Entered, Option<Error>> {
    let target_display = fence::capture_display(&target.directory);
    let scope = app.scope.clone();
    let path = target.path.clone();
    let checkout_path =
        tokio::task::spawn_blocking(move || fence::checkout_root(&scope, &path)).await.map_err(|_| None)?;
    if !is_current(displays) {
        return Err(None);
    }
    let identity = fence::identity(&checkout_path);
    let mut enter_keys = vec![identity.clone(), target.directory.clone()];
    if let Some(session_id) = mutating_session {
        enter_keys.push(fence::session(session_id));
    }
    let entered =
        fence::enter(&enter_keys).ok_or_else(|| Some(error(Status::CONFLICT, "Worktree deletion is in progress")))?;
    if !target_display.load(Relaxed) {
        return Err(None);
    }
    displays.push(target_display);
    displays.push(fence::capture_display(&identity));

    Ok(entered)
}

/// Validates `session.location` with exact per-route TS order:
/// - `preview`/`prune` (`session-pruning.ts:36-37`): `readLocationRef` first (malformed/NUL/blank
///   `workspaceID` -> `None`/blocked), then `ownsLocation` (valid `workspaceID` -> `403`).
/// - `pruneBatch` (`session-history.ts:138-140`): `ownsLocation` first (any present `workspaceID`,
///   including `null`/blank/NUL -> `403`), then `readLocationRef`.
fn valid_location_str(v: &Value) -> Option<&str> {
    v.as_str().filter(|s| !s.trim().is_empty() && !s.contains('\0'))
}

fn read_session_directory(session: &Value, action: Action) -> Result<String, Option<Error>> {
    let loc = session.get("location").and_then(Value::as_object).ok_or(None)?;
    let forbidden = || error(Status::FORBIDDEN, "Session does not belong to workspace");
    match action {
        Action::Batch => {
            if loc.contains_key("workspaceID") {
                return Err(Some(forbidden()));
            }
            let dir = loc.get("directory").and_then(valid_location_str).ok_or(None)?;
            Ok(dir.to_owned())
        }
        Action::Preview | Action::Prune => {
            let dir = loc.get("directory").and_then(valid_location_str).ok_or(None)?;
            if let Some(ws) = loc.get("workspaceID") {
                return if valid_location_str(ws).is_some() { Err(Some(forbidden())) } else { Err(None) };
            }
            Ok(dir.to_owned())
        }
    }
}

async fn prove_ownership(
    app: &App,
    workspace: &Workspace,
    endpoint: &Arc<Endpoint>,
    directory: &str,
) -> Result<Option<OwnedTarget>, ()> {
    if !crate::fs_util::paths::admits_scoped_for(&app.scope, &workspace.path, directory) {
        return Ok(None);
    }
    let scope = app.scope.clone();
    let anchor = workspace.path.clone();
    let dir_owned = directory.to_owned();
    let resolved = tokio::task::spawn_blocking(move || -> Result<Option<(PathBuf, PathBuf, String)>, ()> {
        let Some((path, anchor)) =
            ownership::resolve_media_path_checked(&scope, Some(&anchor), &dir_owned).map_err(|_| ())?
        else {
            return Ok(None);
        };
        let anchor_id = crate::fs_util::directory_identity(&anchor).map_err(|_| ())?;
        Ok(Some((path, anchor, anchor_id)))
    })
    .await
    .map_err(|_| ())??;
    let Some((path, anchor, anchor_id)) = resolved else {
        return Ok(None);
    };
    let proof = ownership::awaited_media_directory(app, workspace, endpoint, &path, &anchor).await.map_err(|_| ())?;
    Ok(proof.map(|checkout| OwnedTarget { directory: directory.to_owned(), path, anchor, anchor_id, checkout }))
}

#[allow(clippy::too_many_arguments)]
async fn revalidate(
    app: &App,
    workspace: &Workspace,
    endpoint: &Arc<Endpoint>,
    session_id: &str,
    action: Action,
    target: &OwnedTarget,
    displays: &[Arc<AtomicBool>],
    remaining: impl Fn() -> Duration,
) -> Result<Value, ()> {
    let check_fast =
        || app.native.current(endpoint) && app.workspace_current(workspace) && displays.iter().all(|d| d.load(Relaxed));
    if !check_fast() {
        return Err(());
    }
    let latest = fetch_session(app, endpoint, session_id, remaining()).await?;
    if !check_fast() {
        return Err(());
    }
    let latest_dir = read_session_directory(&latest, action).map_err(|_| ())?;
    if latest_dir != target.directory {
        return Err(());
    }
    let fresh = prove_ownership(app, workspace, endpoint, &latest_dir).await?.ok_or(())?;
    if !target.same_placement(&fresh) || !check_fast() {
        return Err(());
    }
    Ok(latest)
}

async fn fetch_session(app: &App, endpoint: &Endpoint, session_id: &str, timeout: Duration) -> Result<Value, ()> {
    if timeout.is_zero()
        || session_id.is_empty()
        || session_id.encode_utf16().nth(256).is_some()
        || matches!(session_id, "." | "..")
        || session_id.bytes().any(|b| b.is_ascii_control())
    {
        return Err(());
    }
    let mut url = endpoint.url.clone();
    url.path_segments_mut().map_err(|_| ())?.clear().extend(["api", "session", session_id]);
    let response = app
        .native
        .client
        .get(url)
        .basic_auth("opencode", Some(&endpoint.password))
        .timeout(timeout)
        .send()
        .await
        .map_err(|_| ())?;
    if response.status() != Status::OK || !is_json_content_type(response.headers()) {
        return Err(());
    }
    let raw = opencode::read_bytes(response, SESSION_BODY_LIMIT).await?;
    if !super::media_stream::json_node_count_within(&raw, 100_000) {
        return Err(());
    }
    let body: Value = serde_json::from_slice(&raw).map_err(|_| ())?;
    let data = body.get("data").filter(|d| d.is_object() && d["id"].as_str() == Some(session_id)).ok_or(())?;
    Ok(data.clone())
}

fn is_ordinary_session(session_id: &str, record: &Value) -> bool {
    !session_id.starts_with("ses_cn_schedule_")
        && record["metadata"].get("codenomad.schedule-carrier").is_none()
        && record["model"]["providerID"] != "codenomad-missions-local"
        && record["title"] != "Mission schedule carrier"
}

#[cfg(test)]
#[path = "pruning_tests.rs"]
pub(crate) mod tests;
