//! Admission of the session's own directory: identity, proofs and placement.
use std::path::PathBuf;

use axum::{Json, http::StatusCode as Status};
use serde_json::{Value, json};

use super::super::guards::{directory_identity, foreign, same_directory, same_directory_off_thread};
use super::location::Requested;
use super::{Admission, ListSlot, input_proof_error};
use crate::opencode::{SESSION_LOCATED_ELSEWHERE, pre_dispatch_unavailable, upstream_error};
use crate::worktrees::VerifiedPlacement;
use crate::worktrees::ownership::DirectoryProof;
use crate::{Error, error, not_found};

/// The directory a prompt or instruction entry says it was composed for.
pub(super) fn bound_directory(cx: Admission<'_>, native_directory: Option<&str>) -> Result<Option<String>, Error> {
    let Admission { app, workspace, head, send_input, instruction_entry, .. } = cx;
    Ok(if send_input || instruction_entry {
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
    })
}

/// Physical identity of the session's own directory, and its checkout root for a mutation.
pub(super) async fn session_identity(
    cx: Admission<'_>,
    allow_subfolder: bool,
    native_directory: Option<&str>,
    list_admission_slot: &ListSlot,
) -> Result<(Option<(PathBuf, PathBuf, String)>, Option<PathBuf>), Error> {
    let Admission { app, workspace, endpoint, principal, list_deadline, send_input, message_list, .. } = cx;
    Ok(if message_list {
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
    })
}

// Always verify the session's own resolved location freshly after `session.get` so an
// alias retargeted between query validation and `session.get` cannot reuse a stale proof.
pub(super) async fn input_checkout(
    cx: Admission<'_>,
    native_directory: Option<&str>,
    requested: Option<&str>,
    checked: &mut Requested,
    initial_identity: &Option<(PathBuf, PathBuf, String)>,
    list_admission_slot: &ListSlot,
) -> Result<Option<DirectoryProof>, Error> {
    let Admission { app, workspace, endpoint, principal, list_deadline, send_input, message_list, .. } = cx;
    Ok(if message_list {
        if let Some((resolved, anchor, _)) = initial_identity {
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
        }
    } else if send_input
        && requested.is_some_and(|req_dir| Some(req_dir) == native_directory)
        && checked.requested_identity == *initial_identity
    {
        checked.requested_checkout.take()
    } else if let Some((_, physical, _)) = initial_identity {
        tokio::select! {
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
        }
    } else {
        None
    })
}

// TS checks the session's own location first and names a proven
// departure, so the UI can drop a conversation moved out of the project.
// A verified directory-only subfolder location already proves ownership.
// Exact placement is still required for session GET and for a possible departure.
pub(super) async fn session_placement(
    cx: Admission<'_>,
    actual: &Option<Value>,
    allow_subfolder: bool,
    input_checkout: &Option<DirectoryProof>,
) -> Result<Option<VerifiedPlacement>, Error> {
    let Admission { app, workspace, endpoint, principal, list_deadline, message_list, location_read: read, .. } = cx;
    Ok(match actual {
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
                        Box::pin(crate::worktrees::placement_for(app, workspace, &record["location"], read)),
                    ) => res.map_err(|_| upstream_error())?,
                }
            } else {
                tokio::select! {
                    biased;
                    _ = principal.0.cancelled() => return Err(crate::auth_types::unauthorized()),
                    _ = app.native.wait_retired(endpoint) => return Err(upstream_error()),
                    _ = app.wait_workspace_closed(workspace) => return Err(not_found()),
                    res = Box::pin(crate::worktrees::placement_for(app, workspace, &record["location"], read)) => res,
                }
            };
            match placement {
                Ok(verified) => {
                    if read && let Some(directory) = record["location"]["directory"].as_str() {
                        crate::worktrees::ownership::refresh_after_read(app, workspace, endpoint, directory);
                    }
                    Some(verified)
                }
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
    })
}

/// The directory the relay will use belongs to this workspace.
pub(super) async fn check_directory(
    cx: Admission<'_>,
    allow_subfolder: bool,
    input_checkout: &Option<DirectoryProof>,
    verified_placement: &Option<VerifiedPlacement>,
    native_directory: Option<&str>,
    directory: &str,
) -> Result<(), Error> {
    let Admission { app, workspace, head, resolved_location_route, location_read, .. } = cx;
    if allow_subfolder {
        if input_checkout.is_none() {
            return Err(foreign());
        }
    } else {
        let is_read = matches!(head.method, axum::http::Method::GET | axum::http::Method::HEAD);
        let reused_ok = if let Some(verified) = verified_placement.as_ref()
            && let Some(native) = native_directory
            && (native == directory
                || (is_read && same_directory_off_thread(&app.scope, &workspace.path, native, directory).await))
        {
            let verified = verified.clone();
            let scope = app.scope.clone();
            let ws = workspace.clone();
            let dir = directory.to_owned();
            tokio::task::spawn_blocking(move || verified.owns_now(&scope, &ws, &dir)).await.unwrap_or(false)
        } else {
            false
        };
        if !resolved_location_route && !reused_ok {
            if is_read && !location_read {
                match crate::worktrees::owns_registered_checkout(app, workspace, directory).await {
                    Some(true) => return Ok(()),
                    Some(false) => return Err(foreign()),
                    None => {}
                }
            }
            if !crate::worktrees::owns_location(app, workspace, directory, location_read).await {
                return Err(foreign());
            }
        }
    }
    Ok(())
}
