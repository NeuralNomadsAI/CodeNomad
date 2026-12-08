//! `POST /api/workspaces/:id/session-pruning/{preview,prune}` and
//! `POST /api/workspaces/:id/session-history/prune` (batch): narrow brokers to the
//! bundled `codenomad.session-pruning` plugin, matching `routes/session-pruning.ts`
//! and `routes/session-history.ts`.
#[path = "pruning_contract.rs"]
mod contract;

use std::{
    path::{Path, PathBuf},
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
use serde_json::{Value, json};
use tokio::time::Instant;

use self::contract::{Action, ParsedInput, parse_request, validate_output};
use crate::{
    App, Error, Shared, Workspace,
    auth::Principal,
    error,
    opencode::{self, Endpoint},
    worktrees::{fence, ownership},
};

const READY_CAP: Duration = Duration::from_secs(5);
const DETACHED_RPC_DRAIN: Duration = Duration::from_secs(60);
const SESSION_BODY_LIMIT: usize = 2 * 1024 * 1024;
const PLUGIN_LIST_LIMIT: usize = 1024 * 1024;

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

    let deadline = Instant::now() + action.timeout();
    let run = async {
        let Some(workspace) = workspace else {
            return parsed.blocked_response();
        };
        let Ok(endpoint) = app.native.acquire(deadline).await else {
            return parsed.blocked_response();
        };
        let _ = tokio::time::timeout_at(deadline, crate::extensions::lifecycle::prepare(&app, &endpoint)).await;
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
        app.native.current(endpoint)
            && super::permission_mode::workspace_current(app, workspace)
            && displays.iter().all(|d| d.load(Relaxed))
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
    let ready_deadline = deadline.min(Instant::now() + READY_CAP);
    if prepare_pruning(app, endpoint, &target.directory, ready_deadline, || is_current(&displays)).await.is_err() {
        return parsed.blocked_response();
    }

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

    let (body, _entered) = if action.mutating() {
        // Re-check detachment, cancellation, retirement, and deadline inside the spawned task
        // right before sending the POST so nothing is dispatched after abort; once dispatched,
        // keep `entered` alive until the full native response finishes (up to `DETACHED_RPC_DRAIN`
        // after caller detachment), matching `opencode::proxy_write::forward`.
        let detached = tokio_util::sync::CancellationToken::new();
        let _observer = detached.clone().drop_guard();
        let (tx, rx) = tokio::sync::oneshot::channel();
        let app_rpc = app.clone();
        let principal_cancel = principal.0.clone();
        let ws_rpc = workspace.clone();
        let endpoint_rpc = endpoint.clone();
        let displays_rpc = displays.clone();
        let dir_rpc = target.directory.clone();
        let input_rpc = parsed.rpc_input.clone();
        tokio::spawn(async move {
            if detached.is_cancelled()
                || principal_cancel.is_cancelled()
                || !app_rpc.native.current(&endpoint_rpc)
                || !super::permission_mode::workspace_current(&app_rpc, &ws_rpc)
                || !displays_rpc.iter().all(|d| d.load(Relaxed))
                || Instant::now() >= deadline
            {
                let _ = tx.send((Err(()), entered));
                return;
            }
            let rpc = call_pruning_rpc(&app_rpc, &endpoint_rpc, &dir_rpc, action, &input_rpc);
            tokio::pin!(rpc);
            let res = tokio::select! {
                biased;
                res = &mut rpc => res,
                _ = detached.cancelled() => {
                    let _ = tokio::time::timeout(DETACHED_RPC_DRAIN, rpc).await;
                    return;
                }
            };
            let _ = tx.send((res, entered));
        });
        let Ok((Ok(body), entered)) = rx.await else {
            return parsed.blocked_response();
        };
        (body, entered)
    } else {
        // Read-only preview has no mutation to protect on disconnect or timeout; run inline so
        // `entered` releases immediately instead of blocking worktree deletion for the drain window.
        let Ok(Ok(body)) = tokio::time::timeout_at(
            deadline,
            call_pruning_rpc(app, endpoint, &target.directory, action, &parsed.rpc_input),
        )
        .await
        else {
            return parsed.blocked_response();
        };
        (body, entered)
    };

    if revalidate(app, workspace, endpoint, &parsed.session_id, action, &target, &displays, remaining).await.is_err() {
        return parsed.blocked_response();
    }
    if !is_current(&displays) {
        return parsed.blocked_response();
    }

    let node_limit = action.rpc_node_limit();
    let parsed_output = if body.len() > 32 * 1024 {
        let parsed_owned = parsed.clone();
        tokio::task::spawn_blocking(move || {
            parse_rpc_output(&body, node_limit).and_then(|raw_output| validate_output(&parsed_owned, &raw_output))
        })
        .await
        .ok()
        .flatten()
    } else {
        parse_rpc_output(&body, node_limit).and_then(|raw_output| validate_output(parsed, &raw_output))
    };

    if !is_current(&displays) || principal.0.is_cancelled() {
        return parsed.blocked_response();
    }

    match parsed_output {
        Some(output) => Json(output).into_response(),
        None => parsed.blocked_response(),
    }
}

fn parse_rpc_output(body: &[u8], node_limit: usize) -> Option<Value> {
    if !super::media_stream::json_node_count_within(body, node_limit) {
        return None;
    }
    let mut envelope = serde_json::from_slice::<Value>(body).ok()?;
    envelope.as_object_mut()?.remove("output")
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

async fn prepare_pruning(
    app: &Shared,
    endpoint: &Arc<Endpoint>,
    directory: &str,
    deadline: Instant,
    still_valid: impl Fn() -> bool,
) -> Result<(), ()> {
    if !still_valid()
        || !crate::extensions::readiness::readiness_directory(directory)
        || !crate::extensions::lifecycle::has_strict_ready_lease(app, endpoint)
    {
        return Err(());
    }
    let url = endpoint.url.join("/api/plugin").map_err(|_| ())?;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() || !app.native.current(endpoint) || !still_valid() {
            return Err(());
        }
        let response = app
            .native
            .client
            .get(url.clone())
            .basic_auth("opencode", Some(&endpoint.password))
            .query(&[("location[directory]", directory)])
            .timeout(left)
            .send()
            .await
            .map_err(|_| ())?;
        if response.status() != Status::OK || !is_json_content_type(response.headers()) {
            return Err(());
        }
        let catalogue = opencode::read_json(response, PLUGIN_LIST_LIMIT).await?;
        let loc = catalogue.get("location").and_then(Value::as_object).ok_or(())?;
        if loc.get("directory").and_then(Value::as_str) != Some(directory) || loc.contains_key("workspaceID") {
            return Err(());
        }
        let rows = catalogue["data"].as_array().ok_or(())?;
        let status = rows
            .iter()
            .find(|p| p["id"] == super::pending::SESSION_PRUNING_PLUGIN)
            .and_then(|p| p["state"]["status"].as_str());
        match status {
            Some("active") => break,
            Some("failed" | "disabled" | "inactive" | "unloaded") => return Err(()),
            _ => {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err(());
                }
                tokio::time::sleep(Duration::from_millis(50).min(remaining)).await;
            }
        }
    }
    crate::extensions::lifecycle::ready_strict_at(app, endpoint, directory, deadline, still_valid).await.map_err(|_| ())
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
    if !crate::files::paths::local_absolute(directory) || !crate::files::paths::under(&app.scope, Path::new(directory))
    {
        return Ok(None);
    }
    let scope = app.scope.clone();
    let dir_owned = directory.to_owned();
    let resolved = tokio::task::spawn_blocking(move || -> Result<Option<(PathBuf, PathBuf, String)>, ()> {
        let Some((path, anchor)) = ownership::resolve_media_path_checked(&scope, &dir_owned).map_err(|_| ())? else {
            return Ok(None);
        };
        let anchor_id = crate::files::directory_identity(&anchor).map_err(|_| ())?;
        Ok(Some((path, anchor, anchor_id)))
    })
    .await
    .map_err(|_| ())??;
    let Some((path, anchor, anchor_id)) = resolved else {
        return Ok(None);
    };
    let proof = ownership::media_directory(app, workspace, endpoint, &path, &anchor, false).await.map_err(|_| ())?;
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
    let check_fast = || {
        app.native.current(endpoint)
            && super::permission_mode::workspace_current(app, workspace)
            && displays.iter().all(|d| d.load(Relaxed))
    };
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

enum RpcCallError {
    InvalidInput,
    Failed,
}

async fn call_pruning_rpc_once(
    app: &App,
    endpoint: &Endpoint,
    directory: &str,
    action: Action,
    input: &Value,
) -> Result<Vec<u8>, RpcCallError> {
    let url = endpoint
        .url
        .join(&format!("/api/rpc/codenomad.session-pruning/{}", action.rpc_method()))
        .map_err(|_| RpcCallError::Failed)?;
    let response = app
        .native
        .client
        .post(url)
        .basic_auth("opencode", Some(&endpoint.password))
        .query(&[("location[directory]", directory)])
        .json(&json!({ "input": input }))
        .send()
        .await
        .map_err(|_| RpcCallError::Failed)?;
    let status = response.status();
    let json_ct = is_json_content_type(response.headers());
    let body = opencode::read_bytes(response, action.rpc_body_limit()).await.map_err(|_| RpcCallError::Failed)?;
    if status == Status::OK && json_ct {
        return Ok(body);
    }
    if status == Status::BAD_REQUEST
        && json_ct
        && serde_json::from_slice::<Value>(&body).ok().is_some_and(|v| {
            v.get("_tag").and_then(Value::as_str) == Some("RpcError")
                && v.get("type").and_then(Value::as_str) == Some("rpc.invalid_input")
        })
    {
        return Err(RpcCallError::InvalidInput);
    }
    Err(RpcCallError::Failed)
}

async fn call_pruning_rpc(
    app: &App,
    endpoint: &Endpoint,
    directory: &str,
    action: Action,
    input: &Value,
) -> Result<Vec<u8>, ()> {
    match call_pruning_rpc_once(app, endpoint, directory, action, input).await {
        Ok(body) => Ok(body),
        Err(RpcCallError::InvalidInput) if action == Action::Batch => {
            // An already-loaded plugin instance with the 16-candidate cap rejects larger batches
            // before any write runs; fall back to bounded 16-candidate chunks.
            let session_id = input.get("sessionID").and_then(Value::as_str).ok_or(())?;
            let candidates = input.get("candidates").and_then(Value::as_array).ok_or(())?;
            if candidates.len() <= contract::LEGACY_BATCH_CANDIDATES {
                return Err(());
            }
            let mut merged = Vec::with_capacity(candidates.len());
            for chunk in candidates.chunks(contract::LEGACY_BATCH_CANDIDATES) {
                let chunk_input = json!({ "sessionID": session_id, "candidates": chunk });
                let chunk_body = call_pruning_rpc_once(app, endpoint, directory, action, &chunk_input)
                    .await
                    .map_err(|_| ())?;
                let mut output = parse_rpc_output(&chunk_body, action.rpc_node_limit()).ok_or(())?;
                let results = output.as_object_mut().and_then(|o| o.remove("results"));
                let Some(Value::Array(items)) = results else {
                    return Err(());
                };
                if items.len() != chunk.len() {
                    return Err(());
                }
                merged.extend(items);
            }
            serde_json::to_vec(&json!({ "output": { "results": merged } })).map_err(|_| ())
        }
        Err(_) => Err(()),
    }
}

/// One fixed method of the bundled pruning plugin for a panel script: at the directory of a
/// session this workspace owns when `session_id` names one, else at the workspace's own.
pub(crate) async fn panel_method(
    app: &App,
    workspace: &Workspace,
    endpoint: &Arc<Endpoint>,
    session_id: Option<&str>,
    method: &str,
    input: &Value,
    limit: usize,
    timeout: Duration,
) -> Result<Value, ()> {
    let (directory, _) = panel_target(app, workspace, endpoint, session_id, timeout).await?;
    let mut payload = input.clone();
    let mut root_permissions = None;
    if method == "imagesConversation" && matches!(payload.get("mode").and_then(Value::as_str), Some("open" | "new")) {
        root_permissions =
            crate::sessions::permission_mode::new_root(app, endpoint, &directory, true).await.map_err(|_| ())?;
        if let Some(block) = &root_permissions
            && let Some(obj) = payload.as_object_mut()
        {
            obj.insert("permissions".into(), block.clone());
        }
    }
    let output =
        panel_output(send_panel_rpc(app, endpoint, &directory, method, &payload, timeout).await?, limit).await?;
    if let Some(block) = root_permissions
        && output["created"] == true
    {
        let created_id = output["sessionID"].as_str().filter(|id| opencode::valid_id(id)).ok_or(())?;
        let project = panel_location_project(app, endpoint, &directory, timeout).await?;
        crate::sessions::permission_mode::confirm_root(
            app,
            endpoint,
            &directory,
            &project,
            created_id,
            &block,
            false,
            || super::permission_mode::workspace_current(app, workspace),
        )
        .await
        .map_err(|_| ())?;
    }
    Ok(output)
}

async fn panel_location_project(
    app: &App,
    endpoint: &Endpoint,
    directory: &str,
    timeout: Duration,
) -> Result<String, ()> {
    let url = endpoint.url.join("/api/location").map_err(|_| ())?;
    let response = app
        .native
        .client
        .get(url)
        .basic_auth("opencode", Some(&endpoint.password))
        .query(&[("location[directory]", directory)])
        .timeout(timeout)
        .send()
        .await
        .map_err(|_| ())?;
    if response.status() != Status::OK || !is_json_content_type(response.headers()) {
        return Err(());
    }
    let body: Value = serde_json::from_slice(&opencode::read_bytes(response, 128 * 1024).await?).map_err(|_| ())?;
    if body["directory"].as_str() != Some(directory) {
        return Err(());
    }
    body["project"]["id"].as_str().filter(|s| !s.is_empty()).map(str::to_owned).ok_or(())
}

/// A cold Location can lack the RPC registration on the first, ordinary dispatch.
pub(crate) async fn panel_images_lookup(
    app: &Shared,
    workspace: &Workspace,
    endpoint: &Arc<Endpoint>,
    session_id: Option<&str>,
    deadline: Instant,
    retry_granted: impl FnOnce() -> bool,
) -> Result<Value, ()> {
    const METHOD: &str = "imagesConversation";
    const LIMIT: usize = 64 * 1024;
    let remaining = || deadline.saturating_duration_since(Instant::now());
    let timeout = remaining();
    let (directory, target) = panel_target(app, workspace, endpoint, session_id, timeout).await?;
    let input = json!({"mode":"lookup"});
    let first = send_panel_rpc(app, endpoint, &directory, METHOD, &input, timeout).await?;
    if first.status() != Status::BAD_REQUEST {
        return panel_output(first, LIMIT).await;
    }
    if !crate::extensions::lifecycle::has_strict_ready_lease(app, endpoint) {
        return Err(());
    }
    let body_deadline = deadline.min(Instant::now() + Duration::from_millis(250));
    let body = tokio::time::timeout_at(body_deadline, opencode::read_json(first, 8 * 1024)).await.map_err(|_| ())??;
    if !opencode::native_rpc_absent(&body, Status::BAD_REQUEST) || body["type"] != "rpc.unavailable" {
        return Err(());
    }

    tokio::time::timeout_at(deadline, async {
        let mut displays = vec![fence::capture_display(&fence::identity(&workspace.path))];
        let is_current = |displays: &[Arc<AtomicBool>]| {
            app.native.current(endpoint)
                && super::permission_mode::workspace_current(app, workspace)
                && displays.iter().all(|d| d.load(Relaxed))
        };
        let target = match target {
            Some(target) => target,
            None => prove_ownership(app, workspace, endpoint, &directory).await?.ok_or(())?,
        };
        let _entered = enter_checkout(app, &target, None, &mut displays, is_current).await.map_err(|_| ())?;
        let recheck_location = || async {
            if let Some(id) = session_id {
                revalidate(app, workspace, endpoint, id, Action::Preview, &target, &displays, remaining).await?;
            } else {
                let fresh = prove_ownership(app, workspace, endpoint, &directory).await?.ok_or(())?;
                if !target.same_placement(&fresh) {
                    return Err(());
                }
            }
            Ok(())
        };
        recheck_location().await?;
        let ready_deadline = deadline.min(Instant::now() + READY_CAP);
        prepare_pruning(app, endpoint, &target.directory, ready_deadline, || is_current(&displays)).await?;
        recheck_location().await?;
        if !retry_granted() || !is_current(&displays) || remaining().is_zero() {
            return Err(());
        }
        let result =
            panel_output(send_panel_rpc(app, endpoint, &directory, METHOD, &input, remaining()).await?, LIMIT).await?;
        is_current(&displays).then_some(result).ok_or(())
    })
    .await
    .map_err(|_| ())?
}

pub(crate) async fn panel_session_directory(
    app: &App,
    workspace: &Workspace,
    endpoint: &Arc<Endpoint>,
    session_id: &str,
    deadline: Instant,
) -> Result<String, ()> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    let (directory, _) =
        tokio::time::timeout_at(deadline, panel_target(app, workspace, endpoint, Some(session_id), remaining))
            .await
            .map_err(|_| ())??;
    (app.native.current(endpoint) && super::permission_mode::workspace_current(app, workspace))
        .then_some(directory)
        .ok_or(())
}

async fn panel_target(
    app: &App,
    workspace: &Workspace,
    endpoint: &Arc<Endpoint>,
    session_id: Option<&str>,
    timeout: Duration,
) -> Result<(String, Option<OwnedTarget>), ()> {
    if let Some(id) = session_id {
        let session = fetch_session(app, endpoint, id, timeout).await?;
        let directory = read_session_directory(&session, Action::Preview).map_err(|_| ())?;
        let target = prove_ownership(app, workspace, endpoint, &directory).await?.ok_or(())?;
        return Ok((directory, Some(target)));
    }
    let directory = workspace.location["directory"]
        .as_str()
        .map_or_else(|| workspace.path.to_string_lossy().into_owned(), str::to_owned);
    Ok((directory, None))
}

async fn send_panel_rpc(
    app: &App,
    endpoint: &Endpoint,
    directory: &str,
    method: &str,
    payload: &Value,
    timeout: Duration,
) -> Result<reqwest::Response, ()> {
    let url = endpoint.url.join(&format!("/api/rpc/codenomad.session-pruning/{method}")).map_err(|_| ())?;
    app.native
        .client
        .post(url)
        .basic_auth("opencode", Some(&endpoint.password))
        .query(&[("location[directory]", directory)])
        .json(&json!({ "input": payload }))
        .timeout(timeout)
        .send()
        .await
        .map_err(|_| ())
}

async fn panel_output(response: reqwest::Response, limit: usize) -> Result<Value, ()> {
    if response.status() != Status::OK {
        return Err(());
    }
    let body: Value = serde_json::from_slice(&opencode::read_bytes(response, limit).await?).map_err(|_| ())?;
    body.get("output").cloned().ok_or(())
}

#[cfg(test)]
#[path = "pruning_tests.rs"]
mod tests;
