//! Upstream HTTP dispatch, streaming response forwarding, and response-side workspace filtering.
use std::{path::PathBuf, sync::Arc};

use axum::{
    Json,
    body::Body,
    http::StatusCode as Status,
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};

use super::guards::{foreign, is_transport_json_content_type, relayed};
use super::mutation::InputRecheck;
use super::request::session_action;
use crate::opencode::{
    Endpoint, NativeBody, pre_dispatch_unavailable, proof_read::ProofReadBudget, proxy_write::WriteKind, read_json,
    upstream_error,
};
use crate::{Error, Shared, Workspace, error, not_found};

pub(super) struct DispatchContext {
    pub app: Shared,
    pub workspace: Workspace,
    pub endpoint: Arc<Endpoint>,
    pub principal: crate::auth_types::Principal,
    pub upstream: reqwest::RequestBuilder,
    pub method: String,
    pub route: String,
    pub opened: String,
    pub directory: String,
    pub id: String,
    pub send_input: bool,
    pub session: Option<String>,
    pub bound_directory: Option<String>,
    pub initial_identity: Option<(PathBuf, PathBuf, String)>,
    pub input_checkout: Option<crate::worktrees::ownership::DirectoryProof>,
    pub input_authority: Vec<crate::worktrees::ownership::DirectoryAuthority>,
    pub media_authority: Option<crate::worktrees::ownership::DirectoryAuthority>,
    pub message_list: bool,
    pub permission_summary: bool,
    pub account_route: bool,
    pub fork: bool,
    pub actual: Option<Value>,
    pub session_list_filter: Option<super::session_list::SessionListFilter>,
    pub root_permissions: Option<Value>,
    pub receipt: Option<crate::sessions::receipts::Prepared>,
    pub mutation: Option<crate::worktrees::fence::Entered>,
    pub account_manual: Option<crate::provider_usage::selection::ManualGuard>,
    pub account_verified_locs: Vec<super::mutation::VerifiedAccountLocation>,
    pub rules_lock: Option<tokio::sync::OwnedMutexGuard<()>>,
    pub session_cleanup_guard: Option<crate::sessions::cleanup::MutationGuard>,
    pub active_after: Option<String>,
    pub active_paginated: bool,
    pub active_deadline: Option<super::active_sessions::ActiveDeadline>,
    pub enforce_proof_budget: bool,
    pub proof_budget: ProofReadBudget,
    pub project_instructions: bool,
    pub guard_memory_mutation: bool,
    pub permission_refreshed: bool,
}

pub(super) async fn dispatch_upstream(ctx: DispatchContext) -> Result<Response, Error> {
    let DispatchContext {
        app,
        workspace,
        endpoint,
        principal,
        upstream,
        method,
        route,
        opened,
        directory,
        id,
        send_input,
        session,
        bound_directory,
        initial_identity,
        input_checkout,
        input_authority,
        media_authority,
        message_list,
        permission_summary,
        account_route,
        fork,
        actual,
        session_list_filter,
        root_permissions,
        receipt,
        mutation,
        account_manual,
        account_verified_locs,
        rules_lock,
        session_cleanup_guard,
        active_after,
        active_paginated,
        active_deadline,
        enforce_proof_budget,
        proof_budget,
        project_instructions,
        guard_memory_mutation,
        permission_refreshed,
    } = ctx;
    let kind = if send_input {
        WriteKind::Input
    } else if method == "POST" && session_action(&route) == Some("generate") {
        WriteKind::Generation
    } else {
        WriteKind::Mutation
    };
    let dispatched_mutation = mutation.is_some();
    let observer = principal.0.clone();
    let self_invalidated = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let self_invalidated_dispatch = Arc::clone(&self_invalidated);
    let observer_app = app.clone();
    let observer_endpoint = endpoint.clone();
    let observer_id = id.clone();
    let observer_workspace = workspace.clone();
    let dispatch = move |detached: tokio_util::sync::CancellationToken,
                         gate: crate::opencode::proxy_write::DispatchGate| {
        Box::pin(async move {
            if principal.0.is_cancelled() {
                return Ok(crate::auth_types::unauthorized_before_dispatch());
            }
            if !account_verified_locs.is_empty() {
                let pre_dispatch = async {
                    for loc in &account_verified_locs {
                        if !super::mutation::verify_account_location_live(&app, &workspace, loc).await {
                            return Err(foreign());
                        }
                    }
                    Ok(())
                };
                tokio::select! {
                    biased;
                    _ = detached.cancelled() => return Err(upstream_error()),
                    _ = principal.0.cancelled() => return Ok(crate::auth_types::unauthorized_before_dispatch()),
                    _ = app.native.wait_retired(&endpoint) => return Err(upstream_error()),
                    res = pre_dispatch => res?,
                }
            }
            if principal.0.is_cancelled() {
                return Ok(crate::auth_types::unauthorized_before_dispatch());
            }
            if detached.is_cancelled()
                || !app.native.current(&endpoint)
                || !crate::sessions::permission_mode::workspace_current(&app, &workspace)
            {
                return if send_input {
                    Ok(super::before_dispatch_error(pre_dispatch_unavailable()))
                } else {
                    Err(upstream_error())
                };
            }
            let pending_list =
                method == "GET" && !permission_summary && matches!(session_action(&route), Some("form" | "permission"));
            if send_input || pending_list {
                let recheck = InputRecheck {
                    app: &app,
                    workspace: &workspace,
                    endpoint: &endpoint,
                    principal: &principal,
                    session: session.as_deref(),
                    directory: &directory,
                    native_directory: actual.as_ref().and_then(|r| r["location"]["directory"].as_str()),
                    bound_directory: bound_directory.as_deref(),
                    message_list: false,
                    actual: &actual,
                    initial_identity: &initial_identity,
                    input_checkout: &input_checkout,
                    proof_budget: &proof_budget,
                };
                let result = tokio::select! {
                    biased;
                    _ = detached.cancelled() => return Ok(super::before_dispatch_error(pre_dispatch_unavailable())),
                    _ = principal.0.cancelled() => return Ok(crate::auth_types::unauthorized_before_dispatch()),
                    _ = app.native.wait_retired(&endpoint) => return Ok(super::before_dispatch_error(pre_dispatch_unavailable())),
                    _ = super::wait_workspace_closed(&app, &id, &workspace) => return Ok(super::before_dispatch_error(not_found())),
                    result = Box::pin(recheck.verify()) => result,
                };
                let (fresh, mut proof) = match result {
                    Ok(verified) => verified,
                    Err(e) if e.0 == Status::UNAUTHORIZED => {
                        return Ok(crate::auth_types::unauthorized_before_dispatch());
                    }
                    Err(e) => return Ok(super::before_dispatch_error(e)),
                };
                if !permission_refreshed && crate::sessions::permission_mode::needs_refresh(&fresh) {
                    let permission_proof = proof;
                    let refresh = tokio::select! {
                        biased;
                        _ = detached.cancelled() => return Ok(super::before_dispatch_error(pre_dispatch_unavailable())),
                        _ = principal.0.cancelled() => return Ok(crate::auth_types::unauthorized_before_dispatch()),
                        _ = app.native.wait_retired(&endpoint) => return Ok(super::before_dispatch_error(pre_dispatch_unavailable())),
                        _ = super::wait_workspace_closed(&app, &id, &workspace) => return Ok(super::before_dispatch_error(not_found())),
                        result = Box::pin(crate::sessions::permission_mode::refresh_before_send_with_budget(
                            &app,
                            &endpoint,
                            &fresh,
                            &proof_budget,
                            || {
                                !detached.is_cancelled()
                                    && principal.live().is_ok()
                                    && app.native.current(&endpoint)
                                    && recheck.location_live()
                                    && permission_proof.current(&app)
                            },
                        )) => result,
                    };
                    match refresh {
                        Ok(()) => {}
                        Err(_) if principal.0.is_cancelled() => {
                            return Ok(crate::auth_types::unauthorized_before_dispatch());
                        }
                        Err(e) => {
                            eprintln!(
                                "Session input refused before dispatch: permission refresh HTTP {}",
                                e.0.as_u16()
                            );
                            let err = if e.0 == Status::BAD_GATEWAY { pre_dispatch_unavailable() } else { e };
                            return Ok(super::before_dispatch_error(err));
                        }
                    }
                    let result = tokio::select! {
                        biased;
                        _ = detached.cancelled() => return Ok(super::before_dispatch_error(pre_dispatch_unavailable())),
                        _ = principal.0.cancelled() => return Ok(crate::auth_types::unauthorized_before_dispatch()),
                        _ = app.native.wait_retired(&endpoint) => return Ok(super::before_dispatch_error(pre_dispatch_unavailable())),
                        _ = super::wait_workspace_closed(&app, &id, &workspace) => return Ok(super::before_dispatch_error(not_found())),
                        result = Box::pin(recheck.verify()) => result,
                    };
                    proof = match result {
                        Ok((_, verified_proof)) => verified_proof,
                        Err(e) if e.0 == Status::UNAUTHORIZED => {
                            return Ok(crate::auth_types::unauthorized_before_dispatch());
                        }
                        Err(e) => return Ok(super::before_dispatch_error(e)),
                    };
                }
                if principal.0.is_cancelled() {
                    return Ok(crate::auth_types::unauthorized_before_dispatch());
                }
                if detached.is_cancelled()
                    || !app.native.current(&endpoint)
                    || !proof.current(&app)
                    || input_authority.iter().any(|authority| !authority.current(&app))
                {
                    return Ok(super::before_dispatch_error(pre_dispatch_unavailable()));
                }
            }
            if message_list
                && (!input_checkout.as_ref().is_some_and(|proof| proof.current(&app))
                    || media_authority.is_some_and(|authority| !authority.current(&app)))
            {
                return Err(upstream_error());
            }
            if guard_memory_mutation && !crate::previews::backend::explicitly_enabled(&app) {
                return Ok(crate::unavailable());
            }
            if dispatched_mutation && enforce_proof_budget && tokio::time::Instant::now() >= proof_budget.deadline {
                return if send_input {
                    Ok(super::before_dispatch_error(pre_dispatch_unavailable()))
                } else {
                    Err(upstream_error())
                };
            }
            if !gate.try_dispatch() {
                return Ok(crate::auth_types::unauthorized_before_dispatch());
            }
            let ws_closed_headers = async {
                loop {
                    let notified = app.workspace_closed.notified();
                    if !app
                        .workspace(&id)
                        .is_ok_and(|current| current.id == workspace.id && current.path == workspace.path)
                    {
                        return;
                    }
                    notified.await;
                }
            };
            let active_deadline = active_deadline.or_else(|| {
                (route == "/api/session/active").then(|| super::active_sessions::start_deadline(workspace.id))
            });
            let headers_deadline = active_deadline
                .map(|d| d.filter)
                .unwrap_or_else(|| tokio::time::Instant::now() + crate::opencode::PROXY_IDLE);
            // Fence brokered session moves (global because OpenCode cascades to descendants) and
            // deletes across `/api/session/active` publication from before dispatch until settled.
            let _placement_mutation_guard = if method == "POST"
                && session.as_deref().is_some_and(|s| route == format!("/api/session/{s}/move"))
            {
                Some(app.begin_session_placement_mutation(None))
            } else if method == "DELETE" && session.as_deref().is_some_and(|s| route == format!("/api/session/{s}")) {
                Some(app.begin_session_placement_mutation(session.as_deref()))
            } else {
                None
            };
            let _memory_write_guard =
                if method == "PUT" && super::memory_instruction_mutation(&route, &axum::http::Method::PUT) {
                    session.as_deref().map(|sid| app.memory_sync.begin_session_write(sid))
                } else {
                    None
                };
            // Undici's default headers deadline for the TypeScript runtime transport;
            // `/api/session/active` shares one end-to-end deadline across acquisition, headers, filtering, and publication.
            let response = tokio::select! {
                biased;
                _ = principal.0.cancelled(), if !dispatched_mutation => return Err(crate::auth_types::unauthorized()),
                _ = app.native.wait_retired(&endpoint), if !dispatched_mutation => return Err(upstream_error()),
                _ = ws_closed_headers, if !dispatched_mutation && !message_list => return Err(not_found()),
                response = tokio::time::timeout_at(headers_deadline, upstream.send()) => match response {
                    Ok(Ok(response)) => response,
                    Ok(Err(err)) => {
                        app.native.handle_transport_error(&endpoint, &err);
                        return Err(upstream_error());
                    }
                    Err(_) => return Err(upstream_error()),
                },
            };
            drop(_memory_write_guard);
            if project_instructions
                && response.status().is_success()
                && !crate::previews::backend::explicitly_enabled(&app)
            {
                let listing = tokio::select! {
                    biased;
                    _ = principal.0.cancelled() => return Err(crate::auth_types::unauthorized()),
                    _ = app.native.wait_retired(&endpoint) => return Err(upstream_error()),
                    _ = super::wait_workspace_closed(&app, &id, &workspace) => return Err(not_found()),
                    result = tokio::time::timeout_at(headers_deadline, response.json::<Value>()) => {
                        result.map_err(|_| upstream_error())?.map_err(|_| upstream_error())?
                    }
                };
                principal.live()?;
                if !app.native.current(&endpoint) {
                    return Err(upstream_error());
                }
                if !crate::sessions::permission_mode::workspace_current(&app, &workspace) {
                    return Err(not_found());
                }
                let listing = super::without_memory_instruction(listing).ok_or_else(upstream_error)?;
                let mut out = ([(axum::http::header::CACHE_CONTROL, "no-store")], Json(listing)).into_response();
                out.extensions_mut().insert(crate::shared::CancelWrite::new(crate::opencode::proxy::stream_abort(
                    app.clone(),
                    id,
                    workspace,
                    endpoint,
                    principal.0,
                )));
                return Ok(out);
            }
            let permission_source =
                if method == "GET" { route.split_once("/permission/").map(|(_, id)| id) } else { None };
            if let Some(session) = session.as_deref()
                && (permission_summary || permission_source.is_some())
            {
                if !response.status().is_success() {
                    return Err(error(response.status(), "Unable to read pending permission"));
                }
                let pending = async {
                    if let Some(request) = permission_source {
                        let source = crate::opencode::controls::permission_source(response, session, request).await?;
                        Ok(([("content-type", "application/json")], source).into_response())
                    } else {
                        let summary =
                            crate::opencode::controls::summarize_pending_permissions(response, session).await?;
                        Ok::<_, Error>(Json(summary).into_response())
                    }
                };
                let summary = tokio::select! {
                    biased;
                    _ = principal.0.cancelled() => return Err(crate::auth_types::unauthorized()),
                    _ = app.native.wait_retired(&endpoint) => return Err(upstream_error()),
                    summary = tokio::time::timeout(crate::opencode::PROXY_IDLE, pending) => {
                        summary.map_err(|_| upstream_error())??
                    }
                };
                let placement = InputRecheck {
                    app: &app,
                    workspace: &workspace,
                    endpoint: &endpoint,
                    principal: &principal,
                    session: Some(session),
                    directory: &directory,
                    native_directory: actual.as_ref().and_then(|row| row["location"]["directory"].as_str()),
                    bound_directory: bound_directory.as_deref(),
                    message_list: false,
                    actual: &actual,
                    initial_identity: &initial_identity,
                    input_checkout: &input_checkout,
                    proof_budget: &ProofReadBudget::new(),
                };
                Box::pin(placement.verify()).await?;
                return Ok(summary);
            }
            if (message_list || account_route) && matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
                drop(response);
                app.native.invalidate(&endpoint);
                return Err((
                    Status::INTERNAL_SERVER_ERROR,
                    Json(json!({"statusCode": 500, "error": "Internal Server Error", "message": "fetch failed"})),
                ));
            }
            if account_route && !response.status().is_success() {
                let status = response.status();
                let unauthorized = status == Status::UNAUTHORIZED;
                drop(response);
                if status == Status::NOT_MODIFIED {
                    app.native.invalidate(&endpoint);
                    return Err(upstream_error());
                }
                if unauthorized {
                    app.native.invalidate_if_current_with(&endpoint, || {
                        self_invalidated_dispatch.store(true, std::sync::atomic::Ordering::Release);
                    });
                }
                return Ok((
                    status,
                    Json(json!({
                        "_tag": "OpenCodeContractError",
                        "error": status.canonical_reason().unwrap_or("Upstream Error"),
                        "message": format!("OpenCode account request returned HTTP {}", status.as_u16()),
                        "status": status.as_u16(),
                        "profile": "modern",
                        "method": method,
                    })),
                )
                    .into_response());
            }
            if message_list && !response.status().is_success() && !is_transport_json_content_type(response.headers()) {
                let status = response.status();
                let unauthorized = status == Status::UNAUTHORIZED;
                drop(response);
                if status == Status::NOT_MODIFIED {
                    app.native.invalidate(&endpoint);
                    return Err(upstream_error());
                }
                if unauthorized {
                    app.native.invalidate(&endpoint);
                }
                let version = if endpoint.version.is_empty() { "v2" } else { endpoint.version.as_str() };
                return Ok((
                    status,
                    Json(json!({
                        "_tag": "OpenCodeContractError",
                        "message": format!("OpenCode {version}: {method} {route} returned HTTP {}", status.as_u16()),
                        "status": status.as_u16(),
                        "profile": "modern",
                        "method": method,
                        "path": route,
                    })),
                )
                    .into_response());
            }
            if message_list && response.status().is_success() {
                if !app.native.current(&endpoint) {
                    return Err(upstream_error());
                }
                principal.live()?;
            }
            if response.status().is_success() {
                if let Some(receipt) = receipt {
                    let location =
                        actual.as_ref().and_then(|s| s["location"]["directory"].as_str()).unwrap_or(&directory);
                    if let Err(error) = receipt.confirm(&app, &endpoint, &workspace, location).await {
                        eprintln!("Permission confirmed; receipt persistence failed: {}", error.0);
                    }
                }
            }
            if fork && response.status().is_success() {
                let builder = relayed(&response);
                let native = read_json(response, 2 * 1024 * 1024).await.map_err(|_| upstream_error())?;
                let row = native.get("data").unwrap_or(&native);
                let source = actual.as_ref().ok_or_else(|| upstream_error())?;
                if row["projectID"] != source["projectID"]
                    || row["fork"]["sessionID"] != source["id"]
                    || row["location"] != source["location"]
                {
                    return Err(foreign());
                }
                let _ = crate::sessions::permission_mode::observe_fork(&app, &endpoint, &workspace, row, source).await;
                return builder
                    .extension(NativeBody)
                    .body(Body::from(native.to_string()))
                    .map_err(|_| upstream_error());
            }
            if let Some(block) = root_permissions.filter(|_| response.status().is_success()) {
                let builder = relayed(&response);
                let native = read_json(response, 2 * 1024 * 1024).await.map_err(|_| upstream_error())?;
                let row = native.get("data").unwrap_or(&native);
                let session = row["id"].as_str().ok_or_else(|| upstream_error())?;
                let project = row["projectID"].as_str().filter(|s| !s.is_empty()).ok_or_else(|| upstream_error())?;
                crate::sessions::permission_mode::confirm_root(
                    &app,
                    &endpoint,
                    &directory,
                    project,
                    session,
                    &block,
                    false,
                    || crate::sessions::permission_mode::workspace_current(&app, &workspace),
                )
                .await?;
                return builder
                    .extension(NativeBody)
                    .body(Body::from(native.to_string()))
                    .map_err(|_| upstream_error());
            }
            if let Some(filter) = session_list_filter {
                return super::session_list::read_filtered_session_list(
                    &app, &id, &workspace, &endpoint, &principal, response, filter,
                )
                .await;
            }
            if response.status().is_success() && route == "/api/session/active" {
                let deadlines = active_deadline.unwrap_or_else(|| super::active_sessions::start_deadline(workspace.id));
                return Box::pin(super::active_sessions::handle_active_sessions(
                    app.clone(),
                    id,
                    workspace,
                    endpoint,
                    principal,
                    response,
                    active_after,
                    active_paginated,
                    deadlines,
                ))
                .await;
            }
            if response.status().is_success() && route == "/api/project" {
                const MAX_PROXY_JSON_BYTES: usize = 8 * 1024 * 1024;
                let ws_closed_guard = || {
                    let app = app.clone();
                    let id = id.clone();
                    let ws_id = workspace.id;
                    let ws_path = workspace.path.clone();
                    async move {
                        loop {
                            let notified = app.workspace_closed.notified();
                            if !app.workspace(&id).is_ok_and(|current| current.id == ws_id && current.path == ws_path) {
                                return;
                            }
                            notified.await;
                        }
                    }
                };
                let native: Value = tokio::select! {
                    biased;
                    _ = principal.0.cancelled() => return Err(crate::auth_types::unauthorized()),
                    _ = app.native.wait_retired(&endpoint) => return Err(upstream_error()),
                    _ = ws_closed_guard() => return Err(not_found()),
                    body = tokio::time::timeout(crate::opencode::PROXY_IDLE, read_json(response, MAX_PROXY_JSON_BYTES)) => {
                        body.map_err(|_| upstream_error())?.map_err(|_| upstream_error())?
                    }
                };
                let mut projects = native.as_array().cloned().ok_or_else(|| upstream_error())?;
                let catalogue = match crate::worktrees::linked::http_read(
                    &app,
                    &workspace,
                    crate::worktrees::linked::ReadMode::Validated,
                )
                .await
                {
                    Ok(hit) => match hit.snapshot.catalogue() {
                        Some(cat) if hit.from_cache => {
                            let c = std::sync::Arc::clone(&cat);
                            let opened = workspace.path.clone();
                            if tokio::task::spawn_blocking(move || c.root_live_for(&opened)).await.unwrap_or(false) {
                                Some(cat)
                            } else {
                                crate::worktrees::linked::http_read(
                                    &app,
                                    &workspace,
                                    crate::worktrees::linked::ReadMode::Fresh,
                                )
                                .await
                                .ok()
                                .and_then(|fresh| fresh.snapshot.catalogue())
                            }
                        }
                        other => other,
                    },
                    Err(_) => None,
                };
                let ws_path = workspace.path.clone();
                let opened_dir = opened.clone();
                let projects = tokio::task::spawn_blocking(move || {
                    let expected_main = catalogue.as_ref().map_or(ws_path.as_path(), |c| c.main.as_path());
                    let mut canonical_ok: std::collections::HashMap<String, bool> = std::collections::HashMap::new();
                    projects.retain(|project| {
                        catalogue.as_ref().is_none_or(|c| project["id"] == c.project)
                            && project["canonical"].as_str().is_some_and(|s| {
                                if let Some(&matched) = canonical_ok.get(s) {
                                    matched
                                } else {
                                    let normalized = crate::fs_util::paths::normalize_git_output(s);
                                    let matched =
                                        crate::fs_util::paths::admits_for(
                                            std::path::Path::new(""),
                                            expected_main,
                                            &normalized,
                                        ) && crate::fs_util::paths::canonicalize(normalized.as_ref()).ok().as_deref()
                                            == Some(expected_main);
                                    canonical_ok.insert(s.to_owned(), matched);
                                    matched
                                }
                            })
                    });
                    let mut sandbox_ok: std::collections::HashMap<String, bool> = std::collections::HashMap::new();
                    for project in &mut projects {
                        if let Some(paths) = project["sandboxes"].as_array_mut() {
                            paths.retain(|path| {
                                path.as_str().is_some_and(|p| {
                                    if p == opened_dir {
                                        return true;
                                    }
                                    if let Some(&allowed) = sandbox_ok.get(p) {
                                        return allowed;
                                    }
                                    let allowed = catalogue.as_ref().is_some_and(|c| c.by_registered(p).is_some());
                                    sandbox_ok.insert(p.to_owned(), allowed);
                                    allowed
                                })
                            });
                        }
                    }
                    projects
                })
                .await
                .map_err(|_| upstream_error())?;
                principal.live()?;
                if !app.native.current(&endpoint) {
                    return Err(upstream_error());
                }
                if !app.workspace(&id).is_ok_and(|current| current.id == workspace.id && current.path == workspace.path)
                {
                    return Err(not_found());
                }
                let mut out = Json(projects).into_response();
                out.extensions_mut().insert(crate::shared::CancelWrite::new(crate::opencode::proxy::stream_abort(
                    app.clone(),
                    id.clone(),
                    workspace.clone(),
                    endpoint.clone(),
                    principal.0.clone(),
                )));
                return Ok(out);
            }
            let status = response.status();
            let unauthorized = status == Status::UNAUTHORIZED;
            let builder = relayed(&response);
            let builder = if dispatched_mutation {
                builder
            } else if unauthorized {
                builder.extension(crate::shared::CancelWrite::token(principal.0.clone()))
            } else if message_list {
                builder.extension(crate::shared::CancelWrite::new(crate::opencode::proxy::proxy_stream_abort(
                    app.clone(),
                    endpoint.clone(),
                    principal.0.clone(),
                    None,
                )))
            } else {
                builder.extension(crate::shared::CancelWrite::new(crate::opencode::proxy::stream_abort(
                    app.clone(),
                    id.clone(),
                    workspace.clone(),
                    endpoint.clone(),
                    principal.0.clone(),
                )))
            };
            use futures_util::StreamExt;
            let cancelled = Box::pin(principal.0.clone().cancelled_owned());
            let app_retire = app.clone();
            let endpoint_retire = endpoint.clone();
            let ws_key = id.clone();
            let ws_snapshot = workspace.clone();
            let ws_app = app.clone();
            let ws_closed = Box::pin(async move {
                if dispatched_mutation || message_list {
                    std::future::pending::<()>().await;
                }
                loop {
                    let notified = ws_app.workspace_closed.notified();
                    if !ws_app
                        .workspace(&ws_key)
                        .is_ok_and(|current| current.id == ws_snapshot.id && current.path == ws_snapshot.path)
                    {
                        return;
                    }
                    notified.await;
                }
            });
            struct InvalidateOnDrop {
                app: Shared,
                endpoint: std::sync::Arc<Endpoint>,
                self_invalidated: Arc<std::sync::atomic::AtomicBool>,
            }
            impl Drop for InvalidateOnDrop {
                fn drop(&mut self) {
                    let flag = &self.self_invalidated;
                    self.app.native.invalidate_if_current_with(&self.endpoint, || {
                        flag.store(true, std::sync::atomic::Ordering::Release);
                    });
                }
            }
            let invalidate = unauthorized.then(|| InvalidateOnDrop {
                app: app.clone(),
                endpoint: endpoint.clone(),
                self_invalidated: Arc::clone(&self_invalidated_dispatch),
            });
            let bytes = futures_util::stream::unfold(
                (
                    response.bytes_stream(),
                    cancelled,
                    ws_closed,
                    app_retire,
                    endpoint_retire,
                    dispatched_mutation,
                    unauthorized,
                    invalidate,
                    account_manual,
                    false,
                ),
                |(
                    mut inner,
                    mut cancelled,
                    mut ws_closed,
                    app_retire,
                    endpoint_retire,
                    dispatched_mutation,
                    unauthorized,
                    invalidate,
                    account_manual,
                    done,
                )| async move {
                    if done {
                        return None;
                    }
                    let next = tokio::select! {
                        biased;
                        _ = &mut cancelled, if !dispatched_mutation => {
                            return Some((
                                Err(std::io::Error::new(std::io::ErrorKind::ConnectionAborted, "upstream stream aborted")),
                                (
                                    inner,
                                    cancelled,
                                    ws_closed,
                                    app_retire,
                                    endpoint_retire,
                                    dispatched_mutation,
                                    unauthorized,
                                    invalidate,
                                    account_manual,
                                    true,
                                ),
                            ));
                        }
                        _ = &mut ws_closed, if !dispatched_mutation => {
                            return Some((
                                Err(std::io::Error::new(std::io::ErrorKind::ConnectionAborted, "workspace closed")),
                                (
                                    inner,
                                    cancelled,
                                    ws_closed,
                                    app_retire,
                                    endpoint_retire,
                                    dispatched_mutation,
                                    unauthorized,
                                    invalidate,
                                    account_manual,
                                    true,
                                ),
                            ));
                        }
                        _ = app_retire.native.wait_retired(&endpoint_retire), if !dispatched_mutation && !unauthorized => {
                            return Some((
                                Err(std::io::Error::new(std::io::ErrorKind::ConnectionAborted, "upstream stream aborted")),
                                (
                                    inner,
                                    cancelled,
                                    ws_closed,
                                    app_retire,
                                    endpoint_retire,
                                    dispatched_mutation,
                                    unauthorized,
                                    invalidate,
                                    account_manual,
                                    true,
                                ),
                            ));
                        }
                        item = inner.next() => item,
                    };
                    next.map(|chunk| {
                        (
                            chunk.map_err(std::io::Error::other),
                            (
                                inner,
                                cancelled,
                                ws_closed,
                                app_retire,
                                endpoint_retire,
                                dispatched_mutation,
                                unauthorized,
                                invalidate,
                                account_manual,
                                false,
                            ),
                        )
                    })
                },
            );
            builder.extension(NativeBody).body(Body::from_stream(bytes)).map_err(|_| upstream_error())
        })
    };
    if let Some(permit) = mutation {
        let retire_app = observer_app.clone();
        let retire_ep = observer_endpoint.clone();
        let guards = crate::opencode::proxy_write::ObserverGuards {
            principal: observer,
            retired: Box::pin(async move {
                retire_app.native.wait_retired(&retire_ep).await;
                if self_invalidated.load(std::sync::atomic::Ordering::Acquire) {
                    std::future::pending::<()>().await;
                }
            }),
            closed: Box::pin(async move {
                loop {
                    let notified = observer_app.workspace_closed.notified();
                    if !observer_app.workspace(&observer_id).is_ok_and(|current| {
                        current.id == observer_workspace.id && current.path == observer_workspace.path
                    }) {
                        return;
                    }
                    notified.await;
                }
            }),
            kind,
        };
        crate::opencode::proxy_write::forward(permit, rules_lock, session_cleanup_guard, guards, dispatch).await
    } else {
        let _cleanup_guard = session_cleanup_guard;
        dispatch(tokio_util::sync::CancellationToken::new(), crate::opencode::proxy_write::DispatchGate::new()).await
    }
}
