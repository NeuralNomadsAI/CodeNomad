//! Admission of the session's own directory: identity, proofs and placement.
use std::path::PathBuf;

use axum::http::StatusCode as Status;

use super::super::guards::{directory_identity, foreign, same_directory};
use super::location::Requested;
use super::{Admission, ListSlot, input_proof_error};
use crate::opencode::{pre_dispatch_unavailable, upstream_error};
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
