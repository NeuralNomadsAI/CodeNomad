//! Workspace-scoped background shell inventory (`GET /api/workspaces/:id/background-shells`)
//! and native shell proxy relay (`/api/shell*`), matching TS `routes/background-shells.ts`,
//! `opencode/background-shells.ts`, and `server/http-server.ts:1456-1480`.
use std::{collections::HashMap, sync::Arc, time::Duration};

use axum::{
    Extension, Json,
    body::Body,
    extract::{Path as Route, RawQuery, State},
    http::{HeaderValue, Method, StatusCode as Status, header::CACHE_CONTROL},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};

use super::guards::{foreign, is_transport_json_content_type, relayed, valid_segment};
use crate::opencode::{Endpoint, read_json, session_record_at, upstream_error, valid_id};
use crate::{Error, Shared, Workspace, error, not_found};

const SHELL_READ_LIMIT: usize = 8 * 1024 * 1024;
const SHELL_LIST_LIMIT: usize = 4 * 1024 * 1024;
const SHELL_TIMEOUT: Duration = Duration::from_secs(15);
const INVENTORY_TIMEOUT: Duration = Duration::from_secs(10);

fn no_store(mut response: Response) -> Response {
    response.headers_mut().insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn no_store_error(status: Status, message: &str) -> Response {
    no_store((status, Json(json!({ "error": message }))).into_response())
}

fn parse_opencode_directory_header(headers: &axum::http::HeaderMap) -> Result<Option<String>, Error> {
    let invalid = || error(Status::BAD_REQUEST, "Invalid shell directory header");
    let mut values = headers.get_all("x-opencode-directory").iter();
    let Some(value) = values.next() else {
        return Ok(None);
    };
    if values.next().is_some() {
        return Err(invalid());
    }
    let raw = value.to_str().ok().filter(|v| v.len() <= 16_384).ok_or_else(invalid)?;
    let decoded = crate::shared::decode_component(raw).ok_or_else(invalid)?;
    if decoded.trim().is_empty() || decoded.contains('\0') {
        return Err(invalid());
    }
    Ok(Some(decoded))
}

fn shell_id_from_route(route: &str) -> Option<&str> {
    let rest = route.strip_prefix("/api/shell/")?;
    let id = rest.strip_suffix("/output").unwrap_or(rest);
    valid_segment(id).then_some(id)
}

async fn read_bounded(response: reqwest::Response, limit: usize) -> Result<Vec<u8>, Error> {
    use futures_util::StreamExt;
    let mut stream = response.bytes_stream();
    let mut bytes = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| upstream_error())?;
        if bytes.len().saturating_add(chunk.len()) > limit {
            return Err(upstream_error());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

#[derive(Default)]
struct OwnershipCache {
    session_dirs: HashMap<String, Option<String>>,
    owned_dirs: HashMap<String, bool>,
}

fn needs_job_session(shell: &Value) -> bool {
    shell["metadata"]["sessionID"].as_str().is_none_or(|sid| sid.trim().is_empty())
}

fn set_job_session(shell: &mut Value, sid: &str) {
    if !shell["metadata"].is_object() {
        shell["metadata"] = json!({});
    }
    shell["metadata"]["sessionID"] = json!(sid);
}

/// Session placement (from the shell or its job) takes precedence over a tool's temporary cwd.
async fn owned_shell_directory(
    app: &Shared,
    workspace: &Workspace,
    endpoint: &Arc<Endpoint>,
    principal: &crate::auth_types::Principal,
    shell: &Value,
    mut cache: Option<&mut OwnershipCache>,
) -> Result<Option<String>, Error> {
    let directory = match shell["metadata"]["sessionID"].as_str() {
        Some(session_id) => {
            if !valid_id(session_id) {
                return Ok(None);
            }
            let cached = cache.as_deref().and_then(|c| c.session_dirs.get(session_id).cloned());
            let dir = match cached {
                Some(dir) => dir,
                None => {
                    let session = tokio::select! {
                        biased;
                        _ = principal.0.cancelled() => return Err(crate::auth_types::unauthorized()),
                        _ = app.native.wait_retired(endpoint) => return Err(upstream_error()),
                        _ = app.wait_workspace_closed(workspace) => return Err(not_found()),
                        res = session_record_at(app, endpoint, session_id) => res?,
                    };
                    let dir = if session["location"].get("workspaceID").is_some() {
                        None
                    } else {
                        match session["location"]["directory"].as_str() {
                            Some(dir) if !dir.trim().is_empty() && !dir.contains('\0') => Some(dir.to_owned()),
                            _ => None,
                        }
                    };
                    if let Some(c) = cache.as_deref_mut() {
                        c.session_dirs.insert(session_id.to_owned(), dir.clone());
                    }
                    dir
                }
            };
            match dir {
                Some(dir) => dir,
                None => return Ok(None),
            }
        }
        None => match shell["cwd"].as_str() {
            Some(cwd) if !cwd.trim().is_empty() && !cwd.contains('\0') => cwd.to_owned(),
            _ => return Ok(None),
        },
    };
    let owned = match cache.as_deref().and_then(|c| c.owned_dirs.get(&directory).copied()) {
        Some(owned) => owned,
        None => {
            let owned = tokio::select! {
                biased;
                _ = principal.0.cancelled() => return Err(crate::auth_types::unauthorized()),
                _ = app.native.wait_retired(endpoint) => return Err(upstream_error()),
                _ = app.wait_workspace_closed(workspace) => return Err(not_found()),
                res = crate::worktrees::owns(app, workspace, &directory) => res,
            };
            if let Some(c) = cache.as_deref_mut() {
                c.owned_dirs.insert(directory.clone(), owned);
            }
            owned
        }
    };
    Ok(owned.then_some(directory))
}

async fn fetch_background_shell_ids(
    app: &Shared,
    workspace: &Workspace,
    endpoint: &Arc<Endpoint>,
    principal: &crate::auth_types::Principal,
    target: Option<&str>,
) -> Result<HashMap<String, Option<String>>, Error> {
    let mut url = endpoint.url.clone();
    url.path_segments_mut().map_err(|_| upstream_error())?.clear().extend(["api", "experimental", "job"]);
    url.query_pairs_mut().append_pair("kind", "shell");
    // The final output read races job completion. Only the inventory is running-only.
    if target.is_none() {
        url.query_pairs_mut().append_pair("status", "running");
    }
    let response = tokio::select! {
        biased;
        _ = principal.0.cancelled() => return Err(crate::auth_types::unauthorized()),
        _ = app.native.wait_retired(endpoint) => return Err(upstream_error()),
        _ = app.wait_workspace_closed(workspace) => return Err(not_found()),
        res = app.native.client_for(endpoint)
            .get(url)
            .basic_auth("opencode", Some(&endpoint.password))
            .timeout(INVENTORY_TIMEOUT)
            .send() => res.map_err(|_| upstream_error())?,
    };
    if !response.status().is_success() {
        return Err(upstream_error());
    }
    let value = read_json(response, SHELL_LIST_LIMIT).await.map_err(|_| upstream_error())?;
    let jobs =
        value.get("data").and_then(Value::as_array).or_else(|| value.as_array()).ok_or_else(|| upstream_error())?;
    let mut ids = HashMap::new();
    for job in jobs {
        if job["kind"].as_str() == Some("shell")
            && let Some(shell_id) = job["shellID"].as_str()
            && !shell_id.is_empty()
            && target.is_none_or(|id| id == shell_id)
        {
            let session_id = match &job["sessionID"] {
                Value::Null => None,
                Value::String(sid) if valid_id(sid) => Some(sid.clone()),
                _ => return Err(upstream_error()),
            };
            if let Some(previous) = ids.insert(shell_id.to_owned(), session_id.clone())
                && previous != session_id
            {
                return Err(upstream_error());
            }
        }
    }
    Ok(ids)
}

async fn fetch_native_shells(
    app: &Shared,
    workspace: &Workspace,
    endpoint: &Arc<Endpoint>,
    principal: &crate::auth_types::Principal,
    directory: &str,
) -> Result<(String, Vec<Value>), Error> {
    let mut url = endpoint.url.clone();
    url.path_segments_mut().map_err(|_| upstream_error())?.clear().extend(["api", "shell"]);
    url.query_pairs_mut().append_pair("location[directory]", directory);
    let response = tokio::select! {
        biased;
        _ = principal.0.cancelled() => return Err(crate::auth_types::unauthorized()),
        _ = app.native.wait_retired(endpoint) => return Err(upstream_error()),
        _ = app.wait_workspace_closed(workspace) => return Err(not_found()),
        res = app.native.client_for(endpoint)
            .get(url)
            .basic_auth("opencode", Some(&endpoint.password))
            .timeout(INVENTORY_TIMEOUT)
            .send() => res.map_err(|_| upstream_error())?,
    };
    if !response.status().is_success() {
        return Err(upstream_error());
    }
    let mut value = read_json(response, SHELL_LIST_LIMIT).await.map_err(|_| upstream_error())?;
    let location_dir = value["location"]["directory"]
        .as_str()
        .filter(|d| !d.trim().is_empty() && !d.contains('\0'))
        .map(str::to_owned)
        .ok_or_else(|| upstream_error())?;
    let items =
        value.get_mut("data").and_then(Value::as_array_mut).map(std::mem::take).ok_or_else(|| upstream_error())?;
    Ok((location_dir, items))
}

fn parse_inventory_directory(raw_query: Option<&str>) -> Option<String> {
    let raw = raw_query?;
    let parsed = reqwest::Url::parse(&format!("http://localhost/?{raw}")).ok()?;
    let mut found: Option<String> = None;
    for (k, v) in parsed.query_pairs() {
        if k != "directory" || found.is_some() || v.is_empty() || v.contains('\0') {
            return None;
        }
        found = Some(v.into_owned());
    }
    found
}

/// `GET /api/workspaces/:id/background-shells?directory=...`
/// Mirrors TS `packages/server/src/server/routes/background-shells.ts`.
pub(crate) async fn workspace_inventory(
    State(app): State<Shared>,
    Route(id): Route<String>,
    RawQuery(raw_query): RawQuery,
    Extension(principal): Extension<crate::auth_types::Principal>,
) -> Response {
    let Some(directory) = parse_inventory_directory(raw_query.as_deref()) else {
        return no_store_error(Status::BAD_REQUEST, "Invalid shell location");
    };
    let Ok(workspace) = app.workspace(&id) else {
        return no_store_error(Status::NOT_FOUND, "Workspace not found");
    };
    let owned_dir = tokio::select! {
        biased;
        _ = principal.0.cancelled() => return no_store(crate::auth_types::unauthorized().into_response()),
        _ = app.wait_workspace_closed(&workspace) => return no_store_error(Status::NOT_FOUND, "Workspace not found"),
        res = async {
            match crate::worktrees::owns_registered_checkout(&app, &workspace, &directory).await {
                Some(owned) => owned,
                None => crate::worktrees::owns(&app, &workspace, &directory).await,
            }
        } => res,
    };
    if !owned_dir {
        return no_store_error(Status::FORBIDDEN, "Shell location does not belong to workspace");
    }
    let deadline = tokio::time::Instant::now() + INVENTORY_TIMEOUT;
    let endpoint = tokio::select! {
        biased;
        _ = principal.0.cancelled() => return no_store(crate::auth_types::unauthorized().into_response()),
        _ = app.wait_workspace_closed(&workspace) => return no_store_error(Status::NOT_FOUND, "Workspace not found"),
        res = app.native.acquire(deadline) => match res {
            Ok(endpoint) => endpoint,
            Err(_) => return no_store_error(Status::SERVICE_UNAVAILABLE, "OpenCode is unavailable"),
        },
    };
    let result = tokio::try_join!(
        fetch_background_shell_ids(&app, &workspace, &endpoint, &principal, None),
        fetch_native_shells(&app, &workspace, &endpoint, &principal, &directory),
    );
    let (bg_ids, (location_dir, shells)) = match result {
        Ok(ok) => ok,
        Err((Status::UNAUTHORIZED, _)) => return no_store(crate::auth_types::unauthorized().into_response()),
        Err(_) => return no_store_error(Status::BAD_GATEWAY, "Background shell inventory is unavailable"),
    };
    let mut kept = Vec::new();
    let mut cache = OwnershipCache::default();
    for mut shell in shells {
        let Some(shell_id) = shell["id"].as_str() else {
            continue;
        };
        let Some(job_session_id) = bg_ids.get(shell_id) else {
            continue;
        };
        if let Some(sid) = job_session_id
            && needs_job_session(&shell)
        {
            set_job_session(&mut shell, sid);
        }
        match owned_shell_directory(&app, &workspace, &endpoint, &principal, &shell, Some(&mut cache)).await {
            Ok(Some(_)) => kept.push(shell),
            Ok(None) => {}
            Err((Status::UNAUTHORIZED, _)) => return no_store(crate::auth_types::unauthorized().into_response()),
            Err(_) => return no_store_error(Status::BAD_GATEWAY, "Background shell inventory is unavailable"),
        }
    }
    if principal.live().is_err() {
        return no_store(crate::auth_types::unauthorized().into_response());
    }
    if !app.native.current(&endpoint) {
        return no_store_error(Status::BAD_GATEWAY, "Background shell inventory is unavailable");
    }
    if !app.inner.lock().unwrap().workspaces.iter().any(|cur| cur.id == workspace.id && cur.path == workspace.path) {
        return no_store_error(Status::NOT_FOUND, "Workspace not found");
    }
    no_store((Status::OK, Json(json!({ "location": { "directory": location_dir }, "data": kept }))).into_response())
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn handle(
    app: &Shared,
    workspace: &Workspace,
    endpoint: &Arc<Endpoint>,
    principal: &crate::auth_types::Principal,
    head: &axum::http::request::Parts,
    route: &str,
    opened: &str,
    requested_dirs: &[String],
    parsed_location_context: Option<&Value>,
) -> Result<Response, Error> {
    if head.headers.contains_key("x-opencode-workspace") {
        return Err(error(Status::BAD_REQUEST, "Invalid location context"));
    }
    let header_dir = parse_opencode_directory_header(&head.headers)?;
    let ctx_dir = parsed_location_context.and_then(|v| v["directory"].as_str());
    let mut dirs_to_verify: Vec<&str> = requested_dirs.iter().map(String::as_str).collect();
    if let Some(dir) = header_dir.as_deref() {
        dirs_to_verify.push(dir);
    }
    if let Some(dir) = ctx_dir {
        dirs_to_verify.push(dir);
    }
    for dir in &dirs_to_verify {
        let owned = tokio::select! {
            biased;
            _ = principal.0.cancelled() => return Err(crate::auth_types::unauthorized()),
            _ = app.native.wait_retired(endpoint) => return Err(upstream_error()),
            _ = app.wait_workspace_closed(workspace) => return Err(not_found()),
            res = crate::worktrees::owns(app, workspace, dir) => res,
        };
        if !owned {
            return Err(foreign());
        }
    }
    let directory = requested_dirs.first().map(String::as_str).or(header_dir.as_deref()).or(ctx_dir).unwrap_or(opened);
    let owned_dir = tokio::select! {
        biased;
        _ = principal.0.cancelled() => return Err(crate::auth_types::unauthorized()),
        _ = app.native.wait_retired(endpoint) => return Err(upstream_error()),
        _ = app.wait_workspace_closed(workspace) => return Err(not_found()),
        res = crate::worktrees::owns(app, workspace, directory) => res,
    };
    if !owned_dir {
        return Err(foreign());
    }

    if route == "/api/shell" && head.method == Method::GET {
        let mut url = endpoint.url.clone();
        url.path_segments_mut().map_err(|_| upstream_error())?.clear().extend(["api", "shell"]);
        url.query_pairs_mut().append_pair("location[directory]", directory);
        let response = tokio::select! {
            biased;
            _ = principal.0.cancelled() => return Err(crate::auth_types::unauthorized()),
            _ = app.native.wait_retired(endpoint) => return Err(upstream_error()),
            _ = app.wait_workspace_closed(workspace) => return Err(not_found()),
            res = crate::opencode::send_idempotent_with_retry(
                app.native
                    .client_for(endpoint)
                    .get(url)
                    .basic_auth("opencode", Some(&endpoint.password))
                    .timeout(SHELL_TIMEOUT),
            ) => res.map_err(|_| upstream_error())?,
        };
        let status = response.status();
        if !status.is_success() {
            let builder = relayed(&response);
            let bytes = read_bounded(response, SHELL_LIST_LIMIT).await?;
            return builder.body(Body::from(bytes)).map_err(|_| upstream_error());
        }
        let mut value = read_json(response, SHELL_LIST_LIMIT).await.map_err(|_| upstream_error())?;
        let Some(items) = value.get_mut("data").and_then(Value::as_array_mut) else {
            return Err(upstream_error());
        };
        let mut kept = Vec::with_capacity(items.len());
        let mut owned_dirs = HashMap::new();
        for item in std::mem::take(items) {
            let cwd_ok = match item["cwd"].as_str() {
                Some(cwd) if !cwd.trim().is_empty() && !cwd.contains('\0') => {
                    if let Some(&owned) = owned_dirs.get(cwd) {
                        owned
                    } else {
                        let owned = tokio::select! {
                            biased;
                            _ = principal.0.cancelled() => return Err(crate::auth_types::unauthorized()),
                            _ = app.native.wait_retired(endpoint) => return Err(upstream_error()),
                            _ = app.wait_workspace_closed(workspace) => return Err(not_found()),
                            res = crate::worktrees::owns(app, workspace, cwd) => res,
                        };
                        owned_dirs.insert(cwd.to_owned(), owned);
                        owned
                    }
                }
                _ => false,
            };
            if cwd_ok {
                kept.push(item);
            }
        }
        principal.live()?;
        if !app.native.current(endpoint) {
            return Err(upstream_error());
        }
        if !app.inner.lock().unwrap().workspaces.iter().any(|cur| cur.id == workspace.id && cur.path == workspace.path)
        {
            return Err(not_found());
        }
        *items = kept;
        return Ok((Status::OK, Json(value)).into_response());
    }

    let shell_id = shell_id_from_route(route).ok_or_else(|| error(Status::BAD_REQUEST, "Invalid shell ID"))?;
    let mut inspect_url = endpoint.url.clone();
    inspect_url.path_segments_mut().map_err(|_| upstream_error())?.clear().extend(["api", "shell", shell_id]);
    inspect_url.query_pairs_mut().append_pair("location[directory]", directory);
    let inspect = tokio::select! {
        biased;
        _ = principal.0.cancelled() => return Err(crate::auth_types::unauthorized()),
        _ = app.native.wait_retired(endpoint) => return Err(upstream_error()),
        _ = app.wait_workspace_closed(workspace) => return Err(not_found()),
        res = crate::opencode::send_idempotent_with_retry(
            app.native
                .client_for(endpoint)
                .get(inspect_url)
                .basic_auth("opencode", Some(&endpoint.password))
                .timeout(SHELL_TIMEOUT),
        ) => res.map_err(|_| upstream_error())?,
    };
    let inspect_status = inspect.status();
    if inspect_status == Status::NOT_FOUND {
        let body = read_json(inspect, 64 * 1024).await.unwrap_or(Value::Null);
        if body["_tag"].as_str() == Some("ShellNotFoundError") {
            return Err(error(Status::NOT_FOUND, "Shell not found"));
        }
        return Err(upstream_error());
    }
    if !inspect_status.is_success() {
        return Err(upstream_error());
    }
    let mut shell_record = read_json(inspect, 512 * 1024).await.map_err(|_| upstream_error())?;
    let shell_data = if shell_record["data"].is_object() { &mut shell_record["data"] } else { &mut shell_record };
    if shell_data["id"] != shell_id {
        return Err(upstream_error());
    }
    if needs_job_session(shell_data)
        && let Some(Some(sid)) =
            fetch_background_shell_ids(app, workspace, endpoint, principal, Some(shell_id)).await?.get(shell_id)
    {
        set_job_session(shell_data, sid);
    }
    let owner_dir = owned_shell_directory(app, workspace, endpoint, principal, shell_data, None)
        .await?
        .ok_or_else(|| error(Status::FORBIDDEN, "Shell does not belong to workspace"))?;

    let _fence = if head.method == Method::DELETE {
        use crate::worktrees::fence;
        let mut mutation_dirs = Vec::with_capacity(dirs_to_verify.len() + 2);
        mutation_dirs.push(owner_dir.as_str());
        mutation_dirs.push(directory);
        mutation_dirs.extend(dirs_to_verify.iter().copied());
        let mut checkouts = Vec::new();
        for dir in mutation_dirs {
            let physical = match crate::fs_util::paths::canonical_for(&app.scope, &workspace.path, dir) {
                Some(p) => p,
                None => {
                    let target = if crate::fs_util::paths::admits_for(&app.scope, &workspace.path, dir) {
                        crate::worktrees::ownership::resolve_directory(dir)
                            .unwrap_or_else(|| std::path::PathBuf::from(dir))
                    } else {
                        std::path::PathBuf::from(dir)
                    };
                    if fence::is_blocked(&fence::identity(&target)) {
                        return Err(error(Status::CONFLICT, "Worktree deletion is in progress"));
                    }
                    return Err(error(Status::FORBIDDEN, "Shell does not belong to workspace"));
                }
            };
            let identity = fence::identity(&fence::checkout_root(&app.scope, &physical));
            if !checkouts.contains(&identity) {
                checkouts.push(identity);
            }
        }
        Some(fence::admit(&checkouts)?)
    } else {
        None
    };

    principal.live()?;
    if !app.native.current(endpoint) {
        return Err(upstream_error());
    }
    if !app.inner.lock().unwrap().workspaces.iter().any(|cur| cur.id == workspace.id && cur.path == workspace.path) {
        return Err(not_found());
    }

    let mut target = endpoint.url.clone();
    target.path_segments_mut().map_err(|_| upstream_error())?.clear().extend(route.trim_start_matches('/').split('/'));
    if let Some(q) = head.uri.query() {
        target.set_query(Some(q));
    }
    let has_loc = target.query_pairs().any(|(k, _)| matches!(k.as_ref(), "directory" | "location[directory]"));
    if !has_loc {
        target.query_pairs_mut().append_pair("location[directory]", directory);
    }

    let upstream = app
        .native
        .client
        .request(head.method.clone(), target)
        .basic_auth("opencode", Some(&endpoint.password))
        .timeout(SHELL_TIMEOUT);
    let response = tokio::select! {
        biased;
        _ = principal.0.cancelled() => return Err(crate::auth_types::unauthorized()),
        _ = app.native.wait_retired(endpoint) => return Err(upstream_error()),
        _ = app.wait_workspace_closed(workspace) => return Err(not_found()),
        res = crate::opencode::send_idempotent_with_retry(upstream) => res.map_err(|_| upstream_error())?,
    };
    let status = response.status();
    let builder = relayed(&response);
    let is_json = is_transport_json_content_type(response.headers());
    let bytes = read_bounded(response, SHELL_READ_LIMIT).await?;
    if !status.is_success() && !is_json && bytes.is_empty() {
        return Err(error(status, "Shell request failed"));
    }
    builder.body(Body::from(bytes)).map_err(|_| upstream_error())
}
