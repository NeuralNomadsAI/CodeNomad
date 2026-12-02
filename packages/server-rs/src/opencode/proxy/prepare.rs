//! Relay preparation: query/context reconciliation, mutation guards, and dispatch handoff.
use axum::{
    Json,
    extract::Request,
    http::{Method, StatusCode as Status},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};

use super::admission::{self, AdmittedSession, input_proof_error};
use super::guards::{directory_identity, foreign, same_directory, verify_mutation_at};
use super::request::{self, IntakeOutcome, ParsedRequest, invalid_path};
use super::{defer_media, dispatch, mutation, wait_workspace_closed};
use crate::opencode::{SESSION_PLACEMENT_HEADER, controls, pre_dispatch_unavailable, prompt, upstream_error};
use crate::{Error, Shared, error, not_found, unavailable};

pub(super) enum PreparedRelay {
    Response(Response),
    Dispatch(Box<dispatch::DispatchContext>),
}

pub(super) async fn prepare_relay(
    app: Shared,
    request: Request,
    send_input_hint: bool,
) -> Result<PreparedRelay, Error> {
    let mut req = match Box::pin(request::parse_and_acquire(&app, request, send_input_hint)).await? {
        IntakeOutcome::Ready(req) => req,
        IntakeOutcome::Early(response) => return Ok(PreparedRelay::Response(response)),
    };
    let session_list = req.route == "/api/session" && req.head.method == Method::GET;
    let cursor = if session_list { prepare_session_list_intake(&mut req)? } else { None };
    let has_cursor = cursor.is_some();
    let admitted = Box::pin(admission::admit_location_and_session(&app, &mut req)).await?;
    let ParsedRequest {
        head,
        principal,
        id,
        workspace,
        endpoint,
        route,
        opened,
        command,
        shell,
        send_input,
        body_limit,
        declared,
        mut pending_body,
        mut prompt_input,
        mut prompt_locations,
        prompt_query,
        session,
        is_global_session_path,
        message_list,
        permission_summary,
        account_route,
        resolved_location_route,
        active_deadline,
        list_deadline: _,
        defer_media,
        parsed_location_context,
        global_form,
        global_form_directory,
        requested_dirs,
        requested,
        mut target,
        trace_fence,
        inbox_or_background,
        instruction_entry,
        allow_subfolder: _,
    } = *req;
    let AdmittedSession {
        actual,
        bound_directory,
        directory,
        initial_identity,
        input_checkout,
        verified_placement,
        list_slug,
        verified_media_dirs,
        mut extra_mutation_dirs,
    } = admitted;

    let native_directory = actual.as_ref().and_then(|r| r["location"]["directory"].as_str());
    target.path_segments_mut().map_err(|_| invalid_path())?.clear().extend(route.trim_start_matches('/').split('/'));
    if message_list && !verified_media_dirs.is_empty() {
        let pairs: Vec<(String, String)> = target
            .query_pairs()
            .map(|(k, v)| {
                let translated = if matches!(k.as_ref(), "directory" | "location[directory]") {
                    verified_media_dirs
                        .iter()
                        .find(|(raw, _, _)| raw == v.as_ref())
                        .map(|(_, resolved, _)| {
                            if *resolved == workspace.path {
                                opened.clone()
                            } else {
                                resolved.to_string_lossy().into_owned()
                            }
                        })
                        .unwrap_or_else(|| v.into_owned())
                } else {
                    v.into_owned()
                };
                (k.into_owned(), translated)
            })
            .collect();
        target.query_pairs_mut().clear().extend_pairs(pairs);
    } else if !has_cursor {
        target.set_query(head.uri.query());
    }
    let (active_after, active_paginated) = if route == "/api/session/active" {
        let after = target
            .query_pairs()
            .find(|(k, _)| k == "after")
            .map(|(_, v)| v.into_owned())
            .filter(|v| !v.is_empty() && v.len() <= 256);
        let paginated = after.is_some()
            || target.query_pairs().any(|(k, v)| k == "paginated" && (v == "1" || v.eq_ignore_ascii_case("true")));
        let forwarded: Vec<(String, String)> =
            target.query_pairs().into_owned().filter(|(k, _)| k != "after" && k != "paginated").collect();
        if forwarded.is_empty() {
            target.set_query(None);
        } else {
            target.query_pairs_mut().clear().extend_pairs(forwarded);
        }
        (after, paginated)
    } else {
        (None, false)
    };
    let location_context_dir =
        parsed_location_context.as_ref().and_then(|v| v["directory"].as_str()).map(str::to_owned);
    if let Some(context) = parsed_location_context {
        if send_input {
            let raw = prompt::context(&context)?;
            if let Some((_, existing, _)) = prompt_locations.iter().find(|(seen, _, _)| seen == raw) {
                if prompt_locations.iter().any(|(_, location, _)| location != existing) {
                    return Err(error(Status::BAD_REQUEST, "Conflicting location context"));
                }
            } else {
                let (context, live, observed) = Box::pin(prompt::observe_directory(&app, &workspace, raw)).await?;
                if prompt_locations.iter().any(|(_, location, _)| location != &context) {
                    return Err(error(Status::BAD_REQUEST, "Conflicting location context"));
                }
                prompt_locations.push((raw.to_owned(), context, (live, observed)));
            }
        } else if inbox_or_background {
            let ctx_dir = context["directory"].as_str().ok_or_else(invalid_path)?;
            let Some((resolved, physical, dir_id)) = directory_identity(&app.scope, Some(ctx_dir), false) else {
                return Err(foreign());
            };
            if resolved != physical {
                return Err(foreign());
            }
            let proof = tokio::select! {
                biased;
                _ = principal.0.cancelled() => return Err(crate::auth::unauthorized()),
                _ = app.native.wait_retired(&endpoint) => return Err(upstream_error()),
                _ = wait_workspace_closed(&app, &id, &workspace) => return Err(not_found()),
                proof = crate::worktrees::ownership::capture_directory_with_refresh(&app, &workspace, &physical, true) => {
                    proof.map_err(|err| input_proof_error(send_input, err))?.ok_or_else(foreign)?
                }
            };
            if extra_mutation_dirs.iter().any(|(_, req_phys, _, _)| *req_phys != physical) {
                return Err(error(Status::BAD_REQUEST, "Conflicting location context"));
            }
            extra_mutation_dirs.push((ctx_dir.to_owned(), physical, dir_id, proof));
        } else if !message_list && !resolved_location_route {
            // Match TS `http-server.ts:1224-1269` & `compatibility/location.ts:74-83`: an ambient
            // `x-codenomad-location` only needs to belong to this workspace and agree with any
            // explicit query selector, NOT with the target session's own linked worktree.
            let ctx_dir = context["directory"].as_str().ok_or_else(invalid_path)?;
            let ctx_verified =
                if let Some(verified) = verified_placement.as_ref().filter(|_| native_directory == Some(ctx_dir)) {
                    let verified = verified.clone();
                    let scope = app.scope.clone();
                    let ws = workspace.clone();
                    let dir = ctx_dir.to_owned();
                    tokio::task::spawn_blocking(move || verified.owns_now(&scope, &ws, &dir)).await.unwrap_or(false)
                } else {
                    false
                };
            if !ctx_verified && !crate::worktrees::owns(&app, &workspace, ctx_dir).await {
                return Err(foreign());
            }
            if let Some(req_dir) = requested.as_deref()
                && req_dir != ctx_dir
            {
                return Err(error(Status::BAD_REQUEST, "Conflicting location context"));
            }
        }
        // For `message_list`, shape, ownership, and query conflicts were already verified before
        // session lookup; TS (`location.ts:35-37, 74-84`) strips `x-codenomad-location` and does
        // not inject `x-opencode-directory` on `/api/session/:id/message`.
    }
    let mut explicit = has_cursor;
    let mut project = match &cursor {
        Some(crate::opencode::scope::CursorScope::Project(value)) => Some(value.clone()),
        _ => None,
    };
    let mut subpath = None;
    let mut seen_directory = false;
    let mut seen_literal_directory = false;
    for (key, value) in target.query_pairs() {
        match key.as_ref() {
            "directory" | "location[directory]" => {
                if instruction_entry && !same_directory(&app.scope, &directory, &value) {
                    return Err(foreign());
                }
                if !message_list
                    && !resolved_location_route
                    && !inbox_or_background
                    && (seen_directory
                        || (!instruction_entry && prompt_query.is_none() && value.as_ref() != directory.as_str()))
                {
                    return Err(foreign());
                }
                seen_directory = true;
                seen_literal_directory |= key == "directory";
                explicit = resolved_location_route || (key == "directory") == session_list;
            }
            "project" if session_list => {
                if value.is_empty() || project.replace(value.into_owned()).is_some() {
                    return Err(session_list_invalid());
                }
            }
            "subpath" if session_list => {
                if !crate::opencode::scope::safe_subpath(&value) || subpath.replace(value.into_owned()).is_some() {
                    return Err(session_list_invalid());
                }
            }
            "workspace" | "workspaceID" | "location[workspace]" | "location[workspaceID]" => return Err(foreign()),
            _ => {}
        }
    }
    if let Some(translated) = prompt_query.as_deref().or(instruction_entry.then_some(directory.as_str())) {
        let query: Vec<_> = target
            .query_pairs()
            .into_owned()
            .map(|(key, value)| {
                let value = if matches!(key.as_str(), "directory" | "location[directory]") {
                    translated.to_owned()
                } else {
                    value
                };
                (key, value)
            })
            .collect();
        target.query_pairs_mut().clear().extend_pairs(query);
    }
    if subpath.is_some() && project.is_none() {
        return Err(session_list_invalid());
    }
    if let Some(cursor_scope) = &cursor {
        if cursor_scope.requires_git(&opened) && !host_git_available().await? {
            return Err(session_list_foreign());
        }
        match cursor_scope {
            crate::opencode::scope::CursorScope::Directory { directory: cursor_dir, global: _ } => {
                if !matches_authorized_service_directory(&app, &workspace, &opened, cursor_dir).await? {
                    return Err(session_list_foreign());
                }
                project = None;
                explicit = true;
            }
            crate::opencode::scope::CursorScope::Project(project_id) => {
                if !crate::worktrees::native_project(&app, &workspace, project_id).await? {
                    return Err(session_list_foreign());
                }
                explicit = true;
            }
        }
    } else if let Some(project_id) = &project {
        if allow_global_directory_session_list(project_id, seen_literal_directory, subpath.as_deref(), false) {
            // Directory-scoped legacy V1 global-project listing: literal `directory` query key
            // was verified equal to this workspace's owned directory above, so upstream filters
            // by both `project=global` and `directory=<owned>` (`location[directory]` is never
            // accepted here because upstream does not filter session.list by location[directory]).
            if !is_exact_root_query_dir(&app.scope, &opened, &directory) && !host_git_available().await? {
                return Err(session_list_foreign());
            }
            project = None;
            explicit = true;
        } else if subpath.as_deref().is_some_and(|p| !matches!(p, "" | "."))
            || !crate::worktrees::native_project(&app, &workspace, project_id).await?
        {
            return Err(session_list_foreign());
        } else if !host_git_available().await? {
            if seen_directory && !is_exact_root_query_dir(&app.scope, &opened, &directory) {
                return Err(session_list_foreign());
            }
            // Narrow the initial project query to the exact root directory, preserving native
            // directory-scoped pagination when Git is unavailable (`session-list-proxy.ts`).
            let kept: Vec<(String, String)> = target
                .query_pairs()
                .into_owned()
                .filter(|(k, _)| !matches!(k.as_str(), "project" | "subpath" | "directory" | "location[directory]"))
                .collect();
            target.query_pairs_mut().clear().extend_pairs(kept).append_pair("directory", &opened);
            project = None;
            explicit = true;
        } else {
            explicit = true;
        }
    } else if session_list
        && seen_literal_directory
        && !is_exact_root_query_dir(&app.scope, &opened, &directory)
        && !host_git_available().await?
    {
        return Err(session_list_foreign());
    }
    if is_global_session_path {
        if !global_form {
            return Ok(PreparedRelay::Response(unavailable()));
        }
        if !crate::worktrees::exact_root_supported(&app, &workspace).await? {
            return Ok(PreparedRelay::Response(unavailable()));
        }
    }
    let mut session_cleanup_guard = None;
    if let Some(session_id) = session.as_deref() {
        let record = actual.as_ref().ok_or_else(upstream_error)?;
        if (!message_list && record["location"]["directory"] != directory.as_str())
            || record["location"].get("workspaceID").is_some()
        {
            return Err(error(Status::FORBIDDEN, "Session does not belong to workspace"));
        }
        if head.method != Method::GET {
            let exact_root = tokio::select! {
                biased;
                _ = principal.0.cancelled() => return Err(crate::auth::unauthorized()),
                _ = app.native.wait_retired(&endpoint) => {
                    return Err(if send_input { pre_dispatch_unavailable() } else { upstream_error() });
                }
                _ = wait_workspace_closed(&app, &id, &workspace) => return Err(not_found()),
                result = crate::worktrees::exact_root_supported(&app, &workspace) => result?,
            };
            if !exact_root {
                return Ok(PreparedRelay::Response(unavailable()));
            }
            if head.method != Method::HEAD {
                session_cleanup_guard = Some(
                    app.session_cleanup
                        .enter_mutation(session_id)
                        .ok_or_else(|| error(Status::CONFLICT, "Session cleanup is in progress"))?,
                );
            }
            tokio::select! {
                biased;
                _ = principal.0.cancelled() => return Err(crate::auth::unauthorized()),
                _ = app.native.wait_retired(&endpoint) => {
                    return Err(if send_input { pre_dispatch_unavailable() } else { upstream_error() });
                }
                _ = wait_workspace_closed(&app, &id, &workspace) => return Err(not_found()),
                result = verify_mutation_at(&app, &endpoint, session_id, &directory, record) => result.map_err(|e| {
                    if send_input && e.0 == Status::BAD_GATEWAY { pre_dispatch_unavailable() } else { e }
                })?,
            }
        } else if route.strip_prefix("/api/session/").is_some_and(|rest| !rest.contains('/'))
            && head.headers.get(SESSION_PLACEMENT_HEADER).is_some_and(|v| v == "1")
        {
            let mut data = record.clone();
            if let Some(slug) = &list_slug {
                data["listWorktreeSlug"] = json!(slug);
            }
            app.workspace(&id)?;
            if principal.0.is_cancelled() {
                return Ok(PreparedRelay::Response(crate::auth::unauthorized_before_dispatch()));
            }
            return Ok(PreparedRelay::Response(Json(json!({ "data": data })).into_response()));
        }
    }
    let recheck = mutation::InputRecheck {
        app: &app,
        workspace: &workspace,
        endpoint: &endpoint,
        principal: &principal,
        session: session.as_deref(),
        directory: &directory,
        native_directory,
        bound_directory: bound_directory.as_deref(),
        message_list,
        actual: &actual,
        initial_identity: &initial_identity,
        input_checkout: &input_checkout,
    };
    let control = controls::classify(&route, &head.method);
    let mutation::PreparedMutation {
        fork,
        root_permissions,
        input,
        mut input_authority,
        rules_lock,
        mutation,
        account_manual,
        account_context_dir,
        account_verified_locs,
        receipt,
    } = match Box::pin(mutation::prepare_mutation(mutation::MutationContext {
        recheck: &recheck,
        head: &head,
        route: &route,
        control,
        send_input,
        command,
        shell,
        body_limit,
        declared,
        pending_body: &mut pending_body,
        prompt_input: &mut prompt_input,
        prompt_locations: &prompt_locations,
        extra_mutation_dirs: &extra_mutation_dirs,
        trace_fence,
        explicit: explicit || global_form_directory.is_some(),
        requested_dirs: &requested_dirs,
        location_context_dir: location_context_dir.as_deref(),
        session_list,
        target: &mut target,
    }))
    .await?
    {
        mutation::MutationOutcome::Ready(prepared) => prepared,
        mutation::MutationOutcome::Early(response) => return Ok(PreparedRelay::Response(response)),
    };
    let directory_header = global_form_directory.as_deref().or(account_context_dir.as_deref());
    let (method_str, upstream) =
        request::build_upstream_request(&app, &endpoint, head, target, directory_header, input.as_ref());
    if principal.0.is_cancelled() {
        return Ok(PreparedRelay::Response(crate::auth::unauthorized_before_dispatch()));
    }
    if send_input {
        if command && let Some(Value::Object(input)) = &input {
            input_authority.extend(Box::pin(prompt::validate(&app, &workspace, input)).await?);
        }
        match Box::pin(recheck.verify()).await {
            Ok(_) => {}
            Err(e) if e.0 == Status::UNAUTHORIZED => {
                return Ok(PreparedRelay::Response(crate::auth::unauthorized_before_dispatch()));
            }
            Err(e) => return Err(e),
        }
    }
    if !app.native.current(&endpoint) || !crate::sessions::permission_mode::workspace_current(&app, &workspace) {
        return Err(if send_input { pre_dispatch_unavailable() } else { upstream_error() });
    }
    let mut media_authority = None;
    for (_, _, authority) in verified_media_dirs {
        if let Some(authority) = authority {
            if !authority.current(&app) {
                return Err(upstream_error());
            }
            media_authority = Some(authority);
        }
    }
    if defer_media && let Some(session_id) = session.as_deref() {
        return Box::pin(defer_media::stream_deferred_message_list(defer_media::DeferContext {
            app: &app,
            workspace: &workspace,
            endpoint: &endpoint,
            principal: &principal,
            id: &id,
            route: &route,
            session: session_id,
            native_directory,
            initial_identity: &initial_identity,
            input_checkout: &input_checkout,
            media_authority,
            upstream,
        }))
        .await
        .map(PreparedRelay::Response);
    }
    Ok(PreparedRelay::Dispatch(Box::new(dispatch::DispatchContext {
        app,
        workspace,
        endpoint,
        principal,
        upstream,
        method: method_str,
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
        project,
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
    })))
}

fn session_list_invalid() -> Error {
    error(Status::BAD_REQUEST, "Session list does not belong to workspace")
}

fn session_list_foreign() -> Error {
    error(Status::FORBIDDEN, "Session list does not belong to workspace")
}

fn prepare_session_list_intake(req: &mut ParsedRequest) -> Result<Option<crate::opencode::scope::CursorScope>, Error> {
    if let Some(scope) = crate::opencode::scope::parse_cursor(&mut req.target)? {
        // Cursor continuations carry the complete native scope; discard caller-supplied
        // directory selectors before admission so they cannot override or block the cursor.
        req.requested_dirs.clear();
        req.requested = None;
        return Ok(Some(scope));
    }
    let has_project = req.target.query_pairs().any(|(k, _)| k == "project");
    let has_location_dir = req.target.query_pairs().any(|(k, _)| k == "location[directory]");
    if !has_project && has_location_dir {
        return Err(session_list_invalid());
    }
    Ok(None)
}

fn is_exact_root_query_dir(scope: &std::path::Path, opened: &str, dir: &str) -> bool {
    dir == opened || (dir == dir.trim() && same_directory(scope, opened, dir))
}

async fn matches_authorized_service_directory(
    app: &Shared,
    workspace: &crate::Workspace,
    opened: &str,
    cursor_dir: &str,
) -> Result<bool, Error> {
    if cursor_dir == opened {
        return Ok(true);
    }
    match crate::worktrees::owns_checked(app, workspace, cursor_dir).await {
        Ok(true) => {}
        Ok(false) => return Ok(false),
        Err(()) => return Err(upstream_error()),
    }
    let hit =
        crate::worktrees::linked::http_read(app, workspace, crate::worktrees::linked::ReadMode::Validated).await?;
    let Some(cat) = hit.snapshot.catalogue() else {
        return Ok(false);
    };
    let dir = cursor_dir.to_owned();
    Ok(tokio::task::spawn_blocking(
        move || matches!(cat.classify_directory(&dir), Ok(Some(tree)) if tree.service == dir),
    )
    .await
    .unwrap_or(false))
}

#[cfg(test)]
tokio::task_local! {
    pub(super) static TEST_GIT_AVAILABLE: Option<bool>;
}

async fn host_git_available() -> Result<bool, Error> {
    #[cfg(test)]
    if let Ok(Some(available)) = TEST_GIT_AVAILABLE.try_with(|v| *v) {
        return Ok(available);
    }
    let unavailable =
        || error(Status::SERVICE_UNAVAILABLE, "Git availability could not be checked. Retry the operation.");
    let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    let mut cmd = tokio::process::Command::new("git");
    cmd.arg("-C")
        .arg(cwd)
        .arg("--version")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);
    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(_) => return Err(unavailable()),
    };
    let out = child.stdout.take().ok_or_else(unavailable)?;
    let err = child.stderr.take().ok_or_else(unavailable)?;
    let (stdout, _stderr, status) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        tokio::try_join!(crate::shared::read_capped(out, 4096), crate::shared::read_capped(err, 4096), child.wait())
    })
    .await
    .map_err(|_| unavailable())?
    .map_err(|_| unavailable())?;
    if !status.success() {
        return Err(unavailable());
    }
    let text = String::from_utf8_lossy(&stdout);
    let first = text.strip_suffix('\n').unwrap_or(&text).trim_end_matches('\r');
    let valid =
        first.strip_prefix("git version ").is_some_and(|rest| rest.chars().next().is_some_and(|c| !c.is_whitespace()));
    if valid { Ok(true) } else { Err(unavailable()) }
}

pub(super) fn allow_global_directory_session_list(
    project_id: &str,
    seen_literal_directory: bool,
    subpath: Option<&str>,
    has_cursor: bool,
) -> bool {
    project_id == "global" && seen_literal_directory && subpath.is_none() && !has_cursor
}

#[cfg(test)]
#[path = "session_list_tests.rs"]
mod session_list_tests;
