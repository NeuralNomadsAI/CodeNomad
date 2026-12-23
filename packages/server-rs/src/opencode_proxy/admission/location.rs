//! Admission of the directories a request names, then the session record read.
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use axum::http::StatusCode as Status;
use serde_json::Value;
use tokio::sync::Semaphore;

use super::super::guards::{directory_identity, foreign, resolve_media_path_async};
use super::{Admission, ListSlot, input_proof_error};
use crate::opencode::upstream_error;
use crate::worktrees::ownership::{DirectoryAuthority, DirectoryProof};
use crate::{Error, error, not_found};

// Hold the admission slot across the entire `message.list` admission phase (query/header
// checks, `session.get`, session location identity, and `media_directory`/placement inventory),
// moving the owned permit into `spawn_blocking` probes so cancellation never frees a slot
// while a detached filesystem worker is still executing.
pub(super) async fn list_slot(cx: Admission<'_>) -> Result<ListSlot, Error> {
    let Admission { app, workspace, endpoint, principal, list_deadline, message_list, .. } = cx;
    static LIST_ADMISSION_SLOTS: OnceLock<Arc<Semaphore>> = OnceLock::new();
    let list_admission_slots = || Arc::clone(LIST_ADMISSION_SLOTS.get_or_init(|| Arc::new(Semaphore::new(4))));
    Ok(if message_list {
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
    })
}

/// What the request's own directories proved.
pub(super) struct Requested {
    pub requested_checkout: Option<DirectoryProof>,
    pub requested_identity: Option<(PathBuf, PathBuf, String)>,
    pub verified_media_dirs: Vec<(String, PathBuf, Option<DirectoryAuthority>)>,
    pub extra_mutation_dirs: Vec<(String, PathBuf, String, DirectoryProof)>,
}

// TS checks every client-supplied directory and ambient context before session lookup or relay
// (`http-server.ts:1248-1269`).
pub(super) async fn requested_directories(
    cx: Admission<'_>,
    requested_dirs: &[String],
    list_admission_slot: &ListSlot,
) -> Result<Requested, Error> {
    let Admission {
        app,
        workspace,
        endpoint,
        send_input,
        message_list,
        resolved_location_route,
        inbox_or_background,
        instruction_entry,
        location_read,
        session_row_write,
        ..
    } = cx;
    let mut requested_checkout = None;
    let mut requested_identity: Option<(PathBuf, PathBuf, String)> = None;
    let mut verified_media_dirs: Vec<(String, PathBuf, Option<DirectoryAuthority>)> = Vec::new();
    let mut extra_mutation_dirs: Vec<(String, PathBuf, String, DirectoryProof)> = Vec::new();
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
            let Some((resolved, physical, dir_id)) =
                tokio::task::spawn_blocking(move || directory_identity(&scope, &ws_anchor, Some(&req_owned), false))
                    .await
                    .map_err(|_| input_proof_error(send_input, upstream_error()))?
            else {
                return Err(foreign());
            };
            if resolved != physical {
                return Err(foreign());
            }
            let proof =
                Box::pin(crate::worktrees::ownership::capture_directory_with_refresh(app, workspace, &physical, true))
                    .await
                    .map_err(|err| input_proof_error(send_input, err))?
                    .ok_or_else(foreign)?;
            if inbox_or_background {
                extra_mutation_dirs.push((req_dir.clone(), physical, dir_id, proof));
            } else if requested_checkout.is_none() {
                requested_identity = Some((resolved, physical, dir_id));
                requested_checkout = Some(proof);
            }
        } else if !instruction_entry && !resolved_location_route {
            let settled = crate::worktrees::settle_location(app, workspace, req_dir, location_read, session_row_write);
            match settled.await {
                Some(true) => continue,
                Some(false) => return Err(foreign()),
                None => {}
            }
            match Box::pin(crate::worktrees::owns_checked(app, workspace, req_dir)).await {
                Ok(true) => {}
                Ok(false) => return Err(foreign()),
                Err(()) => return Err(upstream_error()),
            }
        }
    }
    Ok(Requested { requested_checkout, requested_identity, verified_media_dirs, extra_mutation_dirs })
}

/// `message.list` only: the ambient location must be the one the query selects.
pub(super) async fn list_location_context(
    cx: Admission<'_>,
    parsed_location_context: Option<&Value>,
    requested_dirs: &[String],
    list_admission_slot: &ListSlot,
    verified_media_dirs: &mut Vec<(String, PathBuf, Option<DirectoryAuthority>)>,
) -> Result<(), Error> {
    let Admission { app, workspace, endpoint, message_list, .. } = cx;
    if message_list && let Some(ctx_dir) = parsed_location_context.and_then(|v| v["directory"].as_str()) {
        let ctx_resolved = if let Some((_, resolved, _)) = verified_media_dirs.iter().find(|(raw, _, _)| raw == ctx_dir)
        {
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
    Ok(())
}
