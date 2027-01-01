//! Relay preparation: query/context reconciliation, mutation guards, and dispatch handoff.
use axum::{
    Json,
    extract::Request,
    http::{Method, StatusCode as Status},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};

use super::admission::{self, AdmittedSession, input_proof_error};
use super::guards::{
    check_ordinary_session, directory_identity, foreign, is_session_row, same_directory, same_directory_off_thread,
    verify_ordinary_session_before,
};
use super::request::{self, IntakeOutcome, ParsedRequest, invalid_path};
#[cfg(test)]
pub(super) use super::session_list::allow_global_directory_session_list;
use super::{defer_media, dispatch, mutation, session_list};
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
    let (mut req, proof_budget) = match Box::pin(request::parse_and_acquire(&app, request, send_input_hint)).await? {
        IntakeOutcome::Ready(req, budget) => (req, budget),
        IntakeOutcome::Early(response) => return Ok(PreparedRelay::Response(response)),
    };
    let session_list = req.route == "/api/session" && req.head.method == Method::GET;
    let (cursor, session_list_git_available) = if session_list {
        let intake = session_list::prepare_intake(&app, &mut req).await?;
        (intake.cursor, intake.git_available)
    } else {
        (None, None)
    };
    let has_cursor = cursor.is_some();
    let enforce_proof_budget = req.global_form || (req.session.is_some() && !req.message_list);
    let placement_read = req.head.method == Method::GET
        && is_session_row(&req.route)
        && req.head.headers.get(SESSION_PLACEMENT_HEADER).is_some_and(|v| v == "1");
    // The client looks up the conversation by ID to attach it. A probe of a
    // particular directory can still fail its context checks below.
    let binding = placement_read && req.head.uri.query().is_none() && req.parsed_location_context.is_none();
    let admitted = loop {
        let since = binding.then(|| app.session_placement_snapshot());
        let admission = Box::pin(admission::admit_location_and_session(&app, &mut req, &proof_budget));
        let admitted = if enforce_proof_budget {
            tokio::time::timeout_at(proof_budget.deadline, admission)
                .await
                .map_err(|_| if send_input_hint { pre_dispatch_unavailable() } else { upstream_error() })?
        } else {
            admission.await
        };
        if let (Some(since), Some(session)) = (since, &req.session)
            && !req.principal.0.is_cancelled()
            && !app.finish_placement_read(&req.workspace, &req.endpoint, session, since, admitted.is_ok())
        {
            continue;
        }
        break admitted?;
    };
    let ParsedRequest {
        head,
        principal,
        id,
        workspace,
        endpoint,
        route,
        route_segments,
        opened,
        command,
        shell,
        send_input,
        body_limit,
        declared,
        mut pending_body,
        mut prompt_input,
        prompt_raw_body,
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
        row_only,
    } = *req;
    let AdmittedSession {
        actual,
        bound_directory,
        directory,
        initial_identity,
        initial_checkout_root,
        input_checkout,
        verified_placement,
        list_slug,
        verified_media_dirs,
        mut extra_mutation_dirs,
        mut pending_env,
    } = admitted;

    let native_directory = actual.as_ref().and_then(|r| r["location"]["directory"].as_str());
    let is_read = matches!(head.method, Method::GET | Method::HEAD);
    target.path_segments_mut().map_err(|_| invalid_path())?.clear().extend(route_segments.iter().map(String::as_str));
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
        let (after, paginated) = super::active_sessions::page_query(target.query());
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
                let (context, live, observed) = tokio::time::timeout_at(
                    proof_budget.deadline,
                    Box::pin(prompt::observe_directory(&app, &workspace, raw)),
                )
                .await
                .map_err(|_| pre_dispatch_unavailable())??;
                if prompt_locations.iter().any(|(_, location, _)| location != &context) {
                    return Err(error(Status::BAD_REQUEST, "Conflicting location context"));
                }
                prompt_locations.push((raw.to_owned(), context, (live, observed)));
            }
        } else if inbox_or_background {
            let ctx_dir = context["directory"].as_str().ok_or_else(invalid_path)?;
            let Some((resolved, physical, dir_id)) =
                directory_identity(&app.scope, &workspace.path, Some(ctx_dir), false)
            else {
                return Err(foreign());
            };
            if resolved != physical {
                return Err(foreign());
            }
            let proof = tokio::select! {
                biased;
                _ = principal.0.cancelled() => return Err(crate::auth_types::unauthorized()),
                _ = app.native.wait_retired(&endpoint) => return Err(upstream_error()),
                _ = app.wait_workspace_closed(&workspace) => return Err(not_found()),
                _ = tokio::time::sleep_until(proof_budget.deadline) => return Err(upstream_error()),
                proof = Box::pin(crate::worktrees::ownership::capture_directory_with_refresh(
                    &app, &workspace, &physical, true,
                )) => {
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
            let check = async {
                let ctx_verified = if let Some(verified) = verified_placement.as_ref()
                    && let Some(native) = native_directory
                    && (native == ctx_dir
                        || (is_read && same_directory_off_thread(&app.scope, &workspace.path, native, ctx_dir).await))
                {
                    let verified = verified.clone();
                    let scope = app.scope.clone();
                    let ws = workspace.clone();
                    let dir = ctx_dir.to_owned();
                    tokio::task::spawn_blocking(move || verified.owns_now(&scope, &ws, &dir)).await.unwrap_or(false)
                } else {
                    false
                };
                if ctx_verified {
                    return true;
                }
                if is_read && session_list {
                    if let Some(owned) = crate::worktrees::owns_registered_checkout(&app, &workspace, ctx_dir).await {
                        return owned;
                    }
                }
                crate::worktrees::owns_location(&app, &workspace, ctx_dir, is_read && !session_list).await
            };
            let owned = if enforce_proof_budget {
                tokio::time::timeout_at(proof_budget.deadline, check).await.map_err(|_| upstream_error())?
            } else {
                check.await
            };
            if !owned {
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
    let mut project = None;
    let mut subpath = None;
    let mut seen_directory = false;
    let mut seen_literal_directory = false;
    for (key, value) in target.query_pairs() {
        match key.as_ref() {
            "directory" | "location[directory]" => {
                if instruction_entry && !same_directory(&app.scope, &workspace.path, &directory, &value) {
                    return Err(foreign());
                }
                let other_directory = !instruction_entry
                    && prompt_query.is_none()
                    && value.as_ref() != directory.as_str()
                    && !(is_read && same_directory_off_thread(&app.scope, &workspace.path, &directory, &value).await);
                if !message_list
                    && !resolved_location_route
                    && !inbox_or_background
                    && (seen_directory || other_directory)
                {
                    return Err(foreign());
                }
                seen_directory = true;
                seen_literal_directory |= key == "directory";
                explicit = resolved_location_route || (key == "directory") == session_list;
            }
            "project" if session_list => {
                if value.is_empty() || project.replace(value.into_owned()).is_some() {
                    return Err(session_list::invalid());
                }
            }
            "subpath" if session_list => {
                if !crate::opencode::scope::safe_subpath(&value) || subpath.replace(value.into_owned()).is_some() {
                    return Err(session_list::invalid());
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
        return Err(session_list::invalid());
    }
    let session_list_filter = if session_list {
        let auth = Box::pin(session_list::authorize(session_list::AuthorizeArgs {
            app: &app,
            endpoint: &endpoint,
            principal: &principal,
            id: &id,
            workspace: &workspace,
            opened: &opened,
            directory: &directory,
            cursor: cursor.as_ref(),
            git_available: session_list_git_available,
            project: project.as_deref(),
            subpath: subpath.as_deref(),
            seen_directory,
            seen_literal_directory,
            explicit,
            target: &mut target,
        }))
        .await?;
        explicit = auth.explicit;
        auth.filter
    } else {
        None
    };
    if is_global_session_path {
        if !global_form {
            return Ok(PreparedRelay::Response(unavailable()));
        }
        if !tokio::time::timeout_at(
            proof_budget.deadline,
            Box::pin(crate::worktrees::exact_root_supported(&app, &workspace)),
        )
        .await
        .map_err(|_| upstream_error())??
        {
            return Ok(PreparedRelay::Response(unavailable()));
        }
    }
    let mut session_cleanup_guard = None;
    if let Some(session_id) = session.as_deref() {
        let record = actual.as_ref().ok_or_else(|| upstream_error())?;
        let dir_matches = record["location"]["directory"] == directory.as_str()
            || (is_read
                && match record["location"]["directory"].as_str() {
                    Some(native) => same_directory_off_thread(&app.scope, &workspace.path, native, &directory).await,
                    None => false,
                });
        if (!message_list && !dir_matches) || record["location"].get("workspaceID").is_some() {
            return Err(error(Status::FORBIDDEN, "Session does not belong to workspace"));
        }
        if head.method != Method::GET {
            // Git's proof of the opened folder guards writes into it; a row's own folder is proved above.
            let exact_root = row_only
                || tokio::select! {
                    biased;
                    _ = principal.0.cancelled() => return Err(crate::auth_types::unauthorized()),
                    _ = app.native.wait_retired(&endpoint) => {
                        return Err(if send_input { pre_dispatch_unavailable() } else { upstream_error() });
                    }
                    _ = app.wait_workspace_closed(&workspace) => return Err(not_found()),
                    result = tokio::time::timeout_at(
                        proof_budget.deadline,
                        Box::pin(crate::worktrees::exact_root_supported(&app, &workspace)),
                    ) => {
                        result.map_err(|_| if send_input { pre_dispatch_unavailable() } else { upstream_error() })??
                    },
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
            if send_input {
                check_ordinary_session(session_id, &directory, None, record)?;
            } else {
                tokio::select! {
                    biased;
                    _ = principal.0.cancelled() => return Err(crate::auth_types::unauthorized()),
                    _ = app.native.wait_retired(&endpoint) => {
                        return Err(upstream_error());
                    }
                    _ = app.wait_workspace_closed(&workspace) => return Err(not_found()),
                    result = verify_ordinary_session_before(&app, &endpoint, session_id, &directory, None, record, &proof_budget) => result?,
                }
            }
        } else if placement_read {
            let mut data = record.clone();
            if let Some(slug) = &list_slug {
                data["listWorktreeSlug"] = json!(slug);
            }
            app.workspace(&id)?;
            if principal.0.is_cancelled() {
                return Ok(PreparedRelay::Response(crate::auth_types::unauthorized_before_dispatch()));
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
        proof_budget: &proof_budget,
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
        permission_refreshed,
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
        pending_env: &mut pending_env,
        trace_fence,
        explicit: explicit || global_form_directory.is_some(),
        requested_dirs: &requested_dirs,
        location_context_dir: location_context_dir.as_deref(),
        session_list,
        target: &mut target,
        initial_checkout_root: initial_checkout_root.as_deref(),
        row_only,
    }))
    .await?
    {
        mutation::MutationOutcome::Ready(prepared) => prepared,
        mutation::MutationOutcome::Early(response) => return Ok(PreparedRelay::Response(response)),
    };
    let directory_header = global_form_directory.as_deref().or(account_context_dir.as_deref());
    let (method_str, upstream) = request::build_upstream_request(
        &app,
        &endpoint,
        head,
        target,
        directory_header,
        input.as_ref(),
        prompt_raw_body,
    );
    if principal.0.is_cancelled() {
        return Ok(PreparedRelay::Response(crate::auth_types::unauthorized_before_dispatch()));
    }
    if send_input
        && command
        && let Some(Value::Object(input)) = &input
    {
        input_authority.extend(recheck.prompt_proof(Box::pin(prompt::validate(&app, &workspace, input))).await?);
    }
    if !app.native.current(&endpoint) || !app.workspace_current(&workspace) {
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
        permission_refreshed,
    })))
}
