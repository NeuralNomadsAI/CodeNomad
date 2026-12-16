//! Directory and session ownership admission before upstream relay dispatch.
use std::{
    path::PathBuf,
    sync::{Arc, OnceLock, atomic::AtomicBool},
};

use axum::{Json, http::StatusCode as Status};
use serde_json::{Value, json};
use tokio::sync::Semaphore;

use super::guards::{directory_identity, foreign, resolve_media_path_async, same_directory};
use super::request::ParsedRequest;
use crate::opencode::{
    SESSION_LOCATED_ELSEWHERE, pre_dispatch_unavailable, proof_read::ProofReadBudget, session_record_before,
    session_record_list_at, upstream_error,
};
use crate::worktrees::VerifiedPlacement;
use crate::worktrees::ownership::{DirectoryAuthority, DirectoryProof};
use crate::{Error, Shared, error, not_found};

pub(super) type AdmissionFenceLive = (Arc<AtomicBool>, Arc<AtomicBool>, Option<Arc<AtomicBool>>);

pub(super) struct AdmittedSession {
    pub actual: Option<Value>,
    pub bound_directory: Option<String>,
    pub directory: String,
    pub initial_identity: Option<(PathBuf, PathBuf, String)>,
    pub initial_checkout_root: Option<PathBuf>,
    pub input_checkout: Option<DirectoryProof>,
    pub verified_placement: Option<VerifiedPlacement>,
    pub list_slug: Option<String>,
    pub verified_media_dirs: Vec<(String, PathBuf, Option<DirectoryAuthority>)>,
    pub extra_mutation_dirs: Vec<(String, PathBuf, String, DirectoryProof)>,
    pub pending_env: Option<crate::opencode::session_environment::PendingSnapshot>,
    pub admission_placement_rev: Option<u64>,
    pub admission_fence_live: Option<AdmissionFenceLive>,
}

pub(super) fn input_proof_error(send_input: bool, err: Error) -> Error {
    if send_input && err.0.is_server_error() { pre_dispatch_unavailable() } else { err }
}

pub(super) async fn admit_location_and_session(
    app: &Shared,
    req: &mut ParsedRequest,
    proof_budget: &ProofReadBudget,
) -> Result<AdmittedSession, Error> {
    let ParsedRequest {
        head,
        principal,
        workspace,
        endpoint,
        opened,
        send_input,
        session,
        message_list,
        resolved_location_route,
        list_deadline,
        parsed_location_context,
        global_form_directory,
        requested_dirs,
        requested,
        trace_fence,
        inbox_or_background,
        instruction_entry,
        allow_subfolder,
        ..
    } = req;
    let send_input = *send_input;
    let message_list = *message_list;
    let resolved_location_route = *resolved_location_route;
    let list_deadline = *list_deadline;
    let trace_fence = *trace_fence;
    let inbox_or_background = *inbox_or_background;
    let instruction_entry = *instruction_entry;
    let allow_subfolder = *allow_subfolder;
    let session = session.as_deref();

    // TS checks every client-supplied directory and ambient context before session lookup or relay
    // (`http-server.ts:1248-1269`).
    let mut requested_checkout = None;
    let mut requested_identity: Option<(PathBuf, PathBuf, String)> = None;
    let mut requested_fence_live: Option<Arc<AtomicBool>> = None;
    let mut verified_media_dirs: Vec<(String, PathBuf, Option<DirectoryAuthority>)> = Vec::new();
    let mut extra_mutation_dirs: Vec<(String, PathBuf, String, DirectoryProof)> = Vec::new();
    // Hold the admission slot across the entire `message.list` admission phase (query/header
    // checks, `session.get`, session location identity, and `media_directory`/placement inventory),
    // moving the owned permit into `spawn_blocking` probes so cancellation never frees a slot
    // while a detached filesystem worker is still executing.
    static LIST_ADMISSION_SLOTS: OnceLock<Arc<Semaphore>> = OnceLock::new();
    let list_admission_slots = || Arc::clone(LIST_ADMISSION_SLOTS.get_or_init(|| Arc::new(Semaphore::new(4))));
    let list_admission_slot = if message_list {
        Some(Arc::new(match list_admission_slots().try_acquire_owned() {
            Ok(permit) => permit,
            Err(_) => tokio::select! {
                biased;
                _ = principal.0.cancelled() => return Err(crate::auth_types::unauthorized()),
                _ = app.native.wait_retired(endpoint) => return Err(upstream_error()),
                _ = app.wait_workspace_closed(workspace) => return Err(not_found()),
                permit = tokio::time::timeout_at(list_deadline, list_admission_slots().acquire_owned()) => {
                    permit.map_err(|_| upstream_error())?.map_err(|_| upstream_error())?
                }
            },
        }))
    } else {
        None
    };
    let admission_work = Box::pin(async {
        for req_dir in requested_dirs.iter() {
            if message_list {
                let Some((resolved, anchor)) = resolve_media_path_async(
                    app.scope.clone(),
                    workspace.path.clone(),
                    req_dir.clone(),
                    list_admission_slot.clone(),
                )
                .await
                else {
                    return Err(foreign());
                };
                let proof = Box::pin(crate::worktrees::ownership::media_directory_with_slot(
                    app,
                    workspace,
                    endpoint,
                    &resolved,
                    &anchor,
                    false,
                    list_admission_slot.clone(),
                ))
                .await?
                .ok_or_else(foreign)?;
                verified_media_dirs.push((req_dir.clone(), resolved, proof.authority));
            } else if send_input || inbox_or_background {
                let (scope, ws_anchor, req_owned) = (app.scope.clone(), workspace.path.clone(), req_dir.clone());
                let Some((resolved, physical, dir_id)) = tokio::task::spawn_blocking(move || {
                    directory_identity(&scope, &ws_anchor, Some(&req_owned), false)
                })
                .await
                .map_err(|_| input_proof_error(send_input, upstream_error()))?
                else {
                    return Err(foreign());
                };
                if resolved != physical {
                    return Err(foreign());
                }
                let fence_live = (send_input && requested_checkout.is_none() && physical != workspace.path)
                    .then(|| crate::worktrees::fence::capture_display(&crate::worktrees::fence::identity(&physical)));
                let proof = Box::pin(crate::worktrees::ownership::capture_directory_with_refresh(
                    app, workspace, &physical, true,
                ))
                .await
                .map_err(|err| input_proof_error(send_input, err))?
                .ok_or_else(foreign)?;
                if inbox_or_background {
                    extra_mutation_dirs.push((req_dir.clone(), physical, dir_id, proof));
                } else if requested_checkout.is_none() {
                    requested_identity = Some((resolved, physical, dir_id));
                    requested_fence_live = fence_live;
                    requested_checkout = Some(proof);
                }
            } else if !instruction_entry && !resolved_location_route {
                match Box::pin(crate::worktrees::owns_checked(app, workspace, req_dir)).await {
                    Ok(true) => {}
                    Ok(false) => return Err(foreign()),
                    Err(()) => return Err(upstream_error()),
                }
            }
        }
        if message_list && let Some(ctx_dir) = parsed_location_context.as_ref().and_then(|v| v["directory"].as_str()) {
            let ctx_resolved =
                if let Some((_, resolved, _)) = verified_media_dirs.iter().find(|(raw, _, _)| raw == ctx_dir) {
                    resolved.clone()
                } else {
                    let Some((resolved, anchor)) = resolve_media_path_async(
                        app.scope.clone(),
                        workspace.path.clone(),
                        ctx_dir.to_owned(),
                        list_admission_slot.clone(),
                    )
                    .await
                    else {
                        return Err(foreign());
                    };
                    let proof = Box::pin(crate::worktrees::ownership::media_directory_with_slot(
                        app,
                        workspace,
                        endpoint,
                        &resolved,
                        &anchor,
                        false,
                        list_admission_slot.clone(),
                    ))
                    .await?
                    .ok_or_else(foreign)?;
                    verified_media_dirs.push((ctx_dir.to_owned(), resolved.clone(), proof.authority));
                    resolved
                };
            if requested_dirs.iter().any(|req_dir| {
                verified_media_dirs
                    .iter()
                    .find(|(raw, _, _)| raw == req_dir)
                    .is_none_or(|(_, resolved, _)| *resolved != ctx_resolved)
            }) {
                return Err(error(Status::BAD_REQUEST, "Conflicting location context"));
            }
        }
        let (actual, pending_env, admission_placement_rev, admission_fence_base) = if let Some(session) = session {
            if message_list {
                // Drop the full up-to-16 MiB session record before releasing the admission slot;
                // `message.list` only inspects `id` and `location.{directory,workspaceID}`.
                let record = session_record_list_at(app, endpoint, session).await?;
                let mut location = serde_json::Map::new();
                if let Some(dir) = record["location"]["directory"].as_str() {
                    location.insert("directory".into(), Value::String(dir.to_owned()));
                }
                if let Some(ws) = record["location"].get("workspaceID") {
                    // Preserve any present `workspaceID` (including `null`) so TS ownership
                    // refusal (`"workspaceID" in location`, `manager.ts:337-343`) stays exact
                    // without retaining oversized non-string values.
                    let kept = match ws {
                        Value::String(s) if s.len() <= 514 => Value::String(s.clone()),
                        _ => Value::Null,
                    };
                    location.insert("workspaceID".into(), kept);
                }
                (
                    Some(json!({
                        "id": record["id"].as_str().unwrap_or_default(),
                        "location": Value::Object(location),
                    })),
                    None,
                    None,
                    None,
                )
            } else {
                if trace_fence {
                    eprintln!("mutation-fence prompt {session}: read native session before admission");
                }
                let placement_rev = send_input.then(|| app.session_placement_snapshot());
                let fence_base = send_input.then(|| {
                    (
                        crate::worktrees::fence::capture_display(&crate::worktrees::fence::identity(&workspace.path)),
                        crate::worktrees::fence::capture_display(&crate::worktrees::fence::session(session)),
                    )
                });
                let pending_env = send_input.then(|| {
                    crate::opencode::session_environment::start_snapshot(app.settings.location.config.clone())
                });
                let record = session_record_before(app, endpoint, session, proof_budget).await.map_err(|e| {
                    if send_input && e.0 == Status::BAD_GATEWAY { pre_dispatch_unavailable() } else { e }
                })?;
                (Some(record), pending_env, placement_rev, fence_base)
            }
        } else {
            (None, None, None, None)
        };
        Ok((actual, pending_env, admission_placement_rev, admission_fence_base))
    });
    let (actual, pending_env, admission_placement_rev, admission_fence_base) = if message_list {
        tokio::select! {
            biased;
            _ = principal.0.cancelled() => return Err(crate::auth_types::unauthorized()),
            _ = app.native.wait_retired(endpoint) => return Err(upstream_error()),
            _ = app.wait_workspace_closed(workspace) => return Err(not_found()),
            result = tokio::time::timeout_at(list_deadline, admission_work) => {
                result.map_err(|_| upstream_error())??
            }
        }
    } else {
        tokio::select! {
            biased;
            _ = principal.0.cancelled() => return Err(crate::auth_types::unauthorized()),
            _ = app.native.wait_retired(endpoint) => return Err(upstream_error()),
            _ = app.wait_workspace_closed(workspace) => return Err(not_found()),
            result = admission_work => result?,
        }
    };
    let native_directory = actual.as_ref().and_then(|r| r["location"]["directory"].as_str());
    let bound_directory = if send_input || instruction_entry {
        let mut values = head.headers.get_all("x-codenomad-session-directory").iter();
        if let Some(raw_bound) = values.next() {
            if values.next().is_some() {
                return Err(error(Status::BAD_REQUEST, "Invalid session directory header"));
            }
            let bound = raw_bound
                .to_str()
                .ok()
                .filter(|v| v.len() <= 16_384)
                .and_then(crate::shared::decode_component)
                .ok_or_else(|| error(Status::BAD_REQUEST, "Invalid session directory header"))?;
            let matches_native =
                native_directory.is_some_and(|native| same_directory(&app.scope, &workspace.path, native, &bound));
            if !matches_native {
                return Err(foreign());
            }
            Some(bound)
        } else {
            None
        }
    } else {
        None
    };
    let directory = if send_input || inbox_or_background || instruction_entry {
        native_directory.or(requested.as_deref())
    } else if global_form_directory.is_some() {
        global_form_directory.as_deref()
    } else {
        requested.as_deref().or(native_directory)
    }
    .unwrap_or(opened.as_str())
    .to_owned();
    let (initial_identity, initial_checkout_root) = if message_list {
        let identity = if let Some(raw) = native_directory {
            let (scope, ws_anchor, raw) = (app.scope.clone(), workspace.path.clone(), raw.to_owned());
            let held_slot = list_admission_slot.clone();
            tokio::select! {
                biased;
                _ = principal.0.cancelled() => return Err(crate::auth_types::unauthorized()),
                _ = app.native.wait_retired(endpoint) => return Err(upstream_error()),
                _ = app.wait_workspace_closed(workspace) => return Err(not_found()),
                res = tokio::time::timeout_at(
                    list_deadline,
                    tokio::task::spawn_blocking(move || {
                        let _slot = held_slot;
                        crate::worktrees::ownership::resolve_media_path(&scope, Some(&ws_anchor), &raw).and_then(
                            |(resolved, anchor)| {
                                let identity = crate::fs_util::directory_identity(&anchor).ok()?;
                                Some((resolved, anchor, identity))
                            },
                        )
                    }),
                ) => res.map_err(|_| upstream_error())?.map_err(|_| upstream_error())?,
            }
        } else {
            None
        };
        (identity, None)
    } else if allow_subfolder && let Some(raw) = native_directory {
        let (scope, ws_anchor, raw) = (app.scope.clone(), workspace.path.clone(), raw.to_owned());
        let resolved = tokio::select! {
            biased;
            _ = principal.0.cancelled() => return Err(crate::auth_types::unauthorized()),
            _ = app.native.wait_retired(endpoint) => {
                return Err(if send_input { pre_dispatch_unavailable() } else { upstream_error() });
            }
            _ = app.wait_workspace_closed(workspace) => return Err(not_found()),
            res = tokio::task::spawn_blocking(move || {
                let id = directory_identity(&scope, &ws_anchor, Some(&raw), false)?;
                let checkout_root = crate::worktrees::fence::checkout_root(&scope, &id.1);
                Some((id, checkout_root))
            }) => res.map_err(|_| if send_input { pre_dispatch_unavailable() } else { upstream_error() })?,
        };
        match resolved {
            Some((id, checkout_root)) => (Some(id), Some(checkout_root)),
            None => (None, None),
        }
    } else {
        (None, None)
    };
    // Always verify the session's own resolved location freshly after `session.get` so an
    // alias retargeted between query validation and `session.get` cannot reuse a stale proof.
    let (input_checkout, admission_checkout_live) = if message_list {
        let proof = if let Some((resolved, anchor, _)) = &initial_identity {
            tokio::select! {
                biased;
                _ = principal.0.cancelled() => return Err(crate::auth_types::unauthorized()),
                _ = app.native.wait_retired(endpoint) => return Err(upstream_error()),
                _ = app.wait_workspace_closed(workspace) => return Err(not_found()),
                proof = tokio::time::timeout_at(
                    list_deadline,
                    Box::pin(crate::worktrees::ownership::media_directory_with_slot(
                        app,
                        workspace,
                        endpoint,
                        resolved,
                        anchor,
                        false,
                        list_admission_slot.clone(),
                    )),
                ) => proof.map_err(|_| upstream_error())??,
            }
        } else {
            None
        };
        (proof, None)
    } else if send_input
        && requested.as_deref().is_some_and(|req_dir| Some(req_dir) == native_directory)
        && requested_identity == initial_identity
    {
        (requested_checkout.take(), requested_fence_live.take())
    } else if let Some((_, physical, _)) = &initial_identity {
        let checkout_live = if send_input
            && let Some(checkout_root) = initial_checkout_root.as_ref()
            && *checkout_root != workspace.path
        {
            Some(crate::worktrees::fence::capture_display(&crate::worktrees::fence::identity(checkout_root)))
        } else {
            None
        };
        let proof = tokio::select! {
            biased;
            _ = principal.0.cancelled() => return Err(crate::auth_types::unauthorized()),
            _ = app.native.wait_retired(endpoint) => {
                return Err(if send_input { pre_dispatch_unavailable() } else { upstream_error() });
            }
            _ = app.wait_workspace_closed(workspace) => return Err(not_found()),
            proof = Box::pin(crate::worktrees::ownership::capture_directory_with_refresh(
                app, workspace, physical, true,
            )) => {
                proof.map_err(|err| input_proof_error(send_input, err))?
            }
        };
        (proof, checkout_live)
    } else {
        (None, None)
    };
    let admission_fence_live =
        admission_fence_base.map(|(root_live, session_live)| (root_live, session_live, admission_checkout_live));
    // TS checks the session's own location first and names a proven
    // departure, so the UI can drop a conversation moved out of the project.
    // A verified directory-only subfolder location already proves ownership.
    // Exact placement is still required for session GET and for a possible departure.
    let verified_placement = match &actual {
        Some(record)
            if allow_subfolder && input_checkout.is_some() && record["location"].get("workspaceID").is_none() =>
        {
            None
        }
        Some(record) => {
            let placement = if message_list {
                tokio::select! {
                    biased;
                    _ = principal.0.cancelled() => return Err(crate::auth_types::unauthorized()),
                    _ = app.native.wait_retired(endpoint) => return Err(upstream_error()),
                    _ = app.wait_workspace_closed(workspace) => return Err(not_found()),
                    res = tokio::time::timeout_at(
                        list_deadline,
                        Box::pin(crate::worktrees::placement_verified(app, workspace, &record["location"])),
                    ) => res.map_err(|_| upstream_error())?,
                }
            } else {
                tokio::select! {
                    biased;
                    _ = principal.0.cancelled() => return Err(crate::auth_types::unauthorized()),
                    _ = app.native.wait_retired(endpoint) => return Err(upstream_error()),
                    _ = app.wait_workspace_closed(workspace) => return Err(not_found()),
                    res = Box::pin(crate::worktrees::placement_verified(app, workspace, &record["location"])) => res,
                }
            };
            match placement {
                Ok(verified) => Some(verified),
                Err(elsewhere) => {
                    if input_checkout.is_some() && record["location"].get("workspaceID").is_none() {
                        None
                    } else {
                        let mut body = json!({"error":"Session does not belong to workspace"});
                        if elsewhere {
                            body["reason"] = json!(SESSION_LOCATED_ELSEWHERE);
                        }
                        return Err((Status::FORBIDDEN, Json(body)));
                    }
                }
            }
        }
        None => None,
    };
    let list_slug = verified_placement.as_ref().map(|p| p.slug.clone());
    if allow_subfolder {
        if input_checkout.is_none() {
            return Err(foreign());
        }
    } else {
        let reused_ok = if let Some(verified) =
            verified_placement.as_ref().filter(|_| native_directory == Some(directory.as_str()))
        {
            let verified = verified.clone();
            let scope = app.scope.clone();
            let ws = workspace.clone();
            let dir = directory.clone();
            tokio::task::spawn_blocking(move || verified.owns_now(&scope, &ws, &dir)).await.unwrap_or(false)
        } else {
            false
        };
        if !resolved_location_route && !reused_ok && !Box::pin(crate::worktrees::owns(app, workspace, &directory)).await
        {
            return Err(foreign());
        }
    }
    drop(list_admission_slot);
    Ok(AdmittedSession {
        actual,
        bound_directory,
        directory,
        initial_identity,
        initial_checkout_root,
        input_checkout,
        verified_placement,
        list_slug,
        verified_media_dirs,
        extra_mutation_dirs,
        pending_env,
        admission_placement_rev,
        admission_fence_live,
    })
}
