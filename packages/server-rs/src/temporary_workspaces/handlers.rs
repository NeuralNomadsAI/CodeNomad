use std::{
    ffi::{OsStr, OsString},
    io::ErrorKind,
    path::Path,
    time::Duration,
};

use axum::{
    Json,
    body::Bytes,
    extract::{Path as RoutePath, State},
    http::{HeaderMap, StatusCode as Status},
    response::{IntoResponse, Response},
};
use cap_std::fs::Dir;
use chrono::Utc;
use serde_json::{Value, json};
use uuid::Uuid;

use super::{
    TemporaryFolderRegistry, fs_ops,
    registry::{folder_lock_key, host_identity, within},
    sessions::{active_sessions, deepest_first, list_sessions, remove_session},
};
use crate::{
    App, Error, Shared, Workspace, error,
    opencode::{self, daemon},
    shared::fastify,
    worktrees::fence,
};

const REMOVE_RETRIES: usize = if cfg!(test) { 1 } else { 5 };
const REMOVE_RETRY_DELAY: Duration = Duration::from_millis(if cfg!(test) { 10 } else { 200 });

#[derive(Debug)]
pub(super) struct TempError {
    code: &'static str,
    message: String,
    status: Status,
}

impl TempError {
    fn new(code: &'static str, message: impl Into<String>, status: Status) -> Self {
        Self { code, message: message.into(), status }
    }
    fn into_response(self) -> Response {
        (self.status, Json(json!({ "error": self.code, "message": self.message }))).into_response()
    }
}

pub(super) enum OpError {
    Temp(TempError),
    Server(Error),
}

impl From<TempError> for OpError {
    fn from(value: TempError) -> Self {
        Self::Temp(value)
    }
}
impl From<Error> for OpError {
    fn from(value: Error) -> Self {
        Self::Server(value)
    }
}
fn discard_registry_error((status, Json(body)): Error) -> TempError {
    TempError::new("temporary_not_found", body["error"].as_str().unwrap_or("Workspace not found"), status)
}
impl IntoResponse for OpError {
    fn into_response(self) -> Response {
        match self {
            Self::Temp(err) => err.into_response(),
            Self::Server(err) => err.into_response(),
        }
    }
}

fn unavailable() -> Error {
    error(Status::SERVICE_UNAVAILABLE, "Temporary workspaces are unavailable")
}

fn require_registry(app: &App) -> Result<&TemporaryFolderRegistry, OpError> {
    app.temporary_workspaces.as_ref().ok_or_else(|| OpError::Server(unavailable()))
}

/// `GET /api/workspaces/temporary` returns an empty list when temporary workspaces are unavailable,
/// matching TS `routes/temporary-workspaces.ts:38`.
pub(super) async fn list(State(app): State<Shared>) -> Json<Value> {
    let folders = app.temporary_workspaces.as_ref().map_or_else(Vec::new, |reg| reg.list());
    Json(json!({ "folders": folders }))
}

pub(super) async fn create(State(app): State<Shared>) -> Result<Response, OpError> {
    let _ = require_registry(&app)?;
    let app_clone = app.clone();
    let folder = tokio::task::spawn_blocking(move || -> Result<String, OpError> {
        let reg = require_registry(&app_clone)?;
        reg.verify_root()?;
        let name = create_unique_folder(&reg.root_dir).map_err(|e| error(Status::INTERNAL_SERVER_ERROR, &e))?;
        let child = fs_ops::open_dir_nofollow(&reg.root_dir, &name)
            .map_err(|e| error(Status::INTERNAL_SERVER_ERROR, &format!("Failed to verify created folder: {e}")))?;
        let identity = fs_ops::dir_identity(&child)
            .map_err(|e| error(Status::INTERNAL_SERVER_ERROR, &format!("Failed to stat created folder: {e}")))?;
        drop(child);
        let folder = reg.root.join(&name).to_string_lossy().into_owned();
        reg.add_and_emit(&app_clone, folder.clone(), identity)?;
        Ok(folder)
    })
    .await
    .map_err(|_| error(Status::INTERNAL_SERVER_ERROR, "Failed to create temporary workspace folder"))??;
    Ok((Status::CREATED, Json(json!({ "path": folder, "supportsCancelAndAbandon": true }))).into_response())
}

pub(super) fn create_unique_folder(root_dir: &Dir) -> Result<OsString, String> {
    let stamp = Utc::now().format("%Y%m%d-%H%M%S").to_string();
    for _ in 0..16 {
        let mut bytes = [0u8; 4];
        getrandom::fill(&mut bytes).map_err(|_| "Secure random source unavailable".to_owned())?;
        let suffix: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        let name = OsString::from(format!("{stamp}-{suffix}"));
        match fs_ops::create_dir_anchored(root_dir, &name) {
            Ok(()) => return Ok(name),
            Err(err) if err.kind() == ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(format!("Failed to create temporary folder: {err}")),
        }
    }
    Err("Failed to allocate unique temporary workspace folder".into())
}

/// Strict Fastify `Content-Type` + Zod `z.object({ path: z.string().min(1), requestId?: ... })`
/// parsing. Rejects `text/plain`, unsupported media types, arrays (`[]`), `null`, and primitives.
fn parse_abandon_body(headers: &HeaderMap, body: &Bytes) -> Result<(String, Option<String>), Error> {
    let invalid = || error(Status::BAD_REQUEST, "Invalid temporary workspace abandon request");
    let parsed = match fastify::body(headers, body)? {
        Some(fastify::Body::Json(Value::Object(map))) => map,
        _ => return Err(invalid()),
    };
    let Some(path) = parsed.get("path").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
        return Err(invalid());
    };
    let request_id = match parsed.get("requestId") {
        None => None,
        Some(Value::String(raw)) => {
            let trimmed = raw.trim_matches(crate::shared::js_space).to_owned();
            if !crate::workspaces::request_id_valid(&trimmed) {
                return Err(invalid());
            }
            Some(trimmed)
        }
        Some(_) => return Err(invalid()),
    };
    Ok((path.to_owned(), request_id))
}

/// Strict Fastify `Content-Type` + Zod `DiscardSchema.parse(request.body ?? {})` parsing.
/// Accepts empty body without Content-Type, JSON `null`, or a JSON object with optional boolean
/// `onlyIfEmpty`; rejects `text/plain`, unsupported media types, arrays (`[]`), and primitives.
fn parse_discard_body(headers: &HeaderMap, body: &Bytes) -> Result<bool, Error> {
    let invalid = || error(Status::BAD_REQUEST, "Invalid temporary workspace discard request");
    match fastify::body(headers, body)? {
        None | Some(fastify::Body::Json(Value::Null)) => Ok(false),
        Some(fastify::Body::Json(Value::Object(map))) => match map.get("onlyIfEmpty") {
            None => Ok(false),
            Some(Value::Bool(v)) => Ok(*v),
            Some(_) => Err(invalid()),
        },
        Some(fastify::Body::Json(_)) | Some(fastify::Body::Text(_)) => Err(invalid()),
    }
}

pub(super) async fn abandon(State(app): State<Shared>, headers: HeaderMap, body: Bytes) -> Result<Status, OpError> {
    let reg = require_registry(&app)?;
    let (raw_path, request_id) = parse_abandon_body(&headers, &body)?;
    let Some(initial_folder) = reg.lookup(&raw_path) else {
        return Err(
            TempError::new("temporary_not_temporary", "This folder is not temporary", Status::BAD_REQUEST).into()
        );
    };
    let folder_guard = fence::serialize(folder_lock_key(&initial_folder)).await;
    let Some(folder) = reg.lookup(&initial_folder) else {
        return Err(
            TempError::new("temporary_not_temporary", "This folder is not temporary", Status::BAD_REQUEST).into()
        );
    };
    let Some(name) = reg.child_name(&folder) else {
        return Err(
            TempError::new("temporary_not_temporary", "This folder is not temporary", Status::BAD_REQUEST).into()
        );
    };
    if let Some(key) = &request_id {
        app.cancel_workspace_creation(key);
    }
    let folder_fence = fence::identity(Path::new(&folder));
    let blocked =
        fence::block(std::slice::from_ref(&folder_fence)).await.map_err(|msg| error(Status::BAD_GATEWAY, msg))?;
    let reservation = {
        let store = app.inner.lock().unwrap();
        if store.workspaces.iter().any(|w| within(&folder, &w.path.to_string_lossy())) {
            return Err(TempError::new(
                "temporary_open_elsewhere",
                "This temporary folder is open in a tab",
                Status::CONFLICT,
            )
            .into());
        }
        fence::reserve_deletion_root(&folder_fence).map_err(|_| {
            TempError::new("temporary_open_elsewhere", "This temporary folder is open in a tab", Status::CONFLICT)
        })?
    };
    let app_clone = app.clone();
    tokio::task::spawn_blocking(move || -> Result<(), OpError> {
        let _folder_guard = folder_guard;
        let _blocked = blocked;
        let _reservation = reservation;
        let reg = require_registry(&app_clone)?;
        reg.verify_root()?;
        remove_empty_child_anchored(reg, &name, reg.identity_of(&folder))?;
        reg.delete_and_emit(&app_clone, &folder, || {})?;
        Ok(())
    })
    .await
    .map_err(|_| error(Status::INTERNAL_SERVER_ERROR, "Failed to remove temporary folder"))??;
    Ok(Status::NO_CONTENT)
}

/// Opens `name` under `reg.root_dir` without following links and verifies both its live kernel
/// handle path and recorded physical directory identity. Returns `Ok(None)` if already removed.
fn verify_child_identity(
    reg: &TemporaryFolderRegistry,
    name: &OsStr,
    expected_identity: Option<fs_ops::DirIdentity>,
) -> Result<Option<(Dir, fs_ops::DirIdentity)>, OpError> {
    reg.verify_root()?;
    let expected_child = reg.root.join(name);
    match fs_ops::open_dir_nofollow(&reg.root_dir, name) {
        Ok(child) => {
            fs_ops::verify_open_root_handle(&child, &expected_child, &reg.scope)
                .map_err(|_| error(Status::CONFLICT, "Temporary workspace folder identity changed"))?;
            fs_ops::ensure_same_mount(&reg.root_dir, &child)
                .map_err(|_| error(Status::CONFLICT, "Temporary workspace folder identity changed"))?;
            let actual = fs_ops::dir_identity(&child)
                .map_err(|e| error(Status::INTERNAL_SERVER_ERROR, &format!("Failed to stat temporary folder: {e}")))?;
            if let Some(expected_id) = expected_identity
                && actual != expected_id
            {
                return Err(error(Status::CONFLICT, "Temporary workspace folder identity changed").into());
            }
            Ok(Some((child, actual)))
        }
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
        Err(err) if fs_ops::is_not_physical_dir(&err) => {
            Err(error(Status::CONFLICT, "Temporary workspace folder identity changed").into())
        }
        Err(err) => {
            Err(error(Status::INTERNAL_SERVER_ERROR, &format!("Failed to inspect temporary folder: {err}")).into())
        }
    }
}

/// Removes an empty direct child directory strictly by handle relative to `reg.root_dir`,
/// verifying both live kernel handle path and recorded physical directory identity, refusing
/// symlinks/reparse points and returning `409 temporary_not_empty` when non-empty.
fn remove_empty_child_anchored(
    reg: &TemporaryFolderRegistry,
    name: &OsStr,
    expected_identity: Option<fs_ops::DirIdentity>,
) -> Result<(), OpError> {
    let Some((child, actual_id)) = verify_child_identity(reg, name, expected_identity)? else {
        return Ok(());
    };
    let expected_child = reg.root.join(name);
    #[cfg(windows)]
    drop(child);
    reg.verify_root()?;
    let res =
        fs_ops::delete_entry_anchored(&reg.root_dir, name, true, Some(actual_id), Some((&expected_child, &reg.scope)));
    #[cfg(not(windows))]
    drop(child);
    match res {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
        Err(err) if err.kind() == ErrorKind::InvalidInput => {
            Err(error(Status::CONFLICT, "Temporary workspace folder identity changed").into())
        }
        Err(err) if is_dir_not_empty(&err) => {
            Err(TempError::new("temporary_not_empty", "This temporary folder is not empty", Status::CONFLICT).into())
        }
        Err(err) => {
            Err(error(Status::INTERNAL_SERVER_ERROR, &format!("Failed to remove temporary folder: {err}")).into())
        }
    }
}

fn is_dir_not_empty(err: &std::io::Error) -> bool {
    if matches!(err.kind(), ErrorKind::DirectoryNotEmpty | ErrorKind::AlreadyExists) {
        return true;
    }
    #[cfg(windows)]
    {
        // ERROR_DIR_NOT_EMPTY (145)
        if err.raw_os_error() == Some(145) {
            return true;
        }
    }
    false
}

fn require_temporary(app: &App, reg: &TemporaryFolderRegistry, id: &str) -> Result<(Workspace, String), OpError> {
    let workspace = app
        .workspace(id)
        .map_err(|_| TempError::new("temporary_not_found", "Workspace not found", Status::NOT_FOUND))?;
    let Some(folder) = reg.lookup(&workspace.path.to_string_lossy()) else {
        return Err(
            TempError::new("temporary_not_temporary", "This workspace is not temporary", Status::BAD_REQUEST).into()
        );
    };
    Ok((workspace, folder))
}

pub(super) async fn keep(State(app): State<Shared>, RoutePath(id): RoutePath<String>) -> Result<Status, OpError> {
    let reg = require_registry(&app)?;
    let (_, initial_folder) = require_temporary(&app, reg, &id)?;
    let folder_guard = fence::serialize(folder_lock_key(&initial_folder)).await;
    let (workspace, folder) = require_temporary(&app, reg, &id)?;
    let app_clone = app.clone();
    tokio::task::spawn_blocking(move || -> Result<(), OpError> {
        let _folder_guard = folder_guard;
        let reg = require_registry(&app_clone)?;
        reg.delete_and_emit(&app_clone, &folder, || {
            let mut store = app_clone.inner.lock().unwrap();
            let folder_id = host_identity(&workspace.path.to_string_lossy());
            for record in &mut store.workspaces {
                if host_identity(&record.path.to_string_lossy()) == folder_id {
                    record.temporary = None;
                }
            }
        })?;
        Ok(())
    })
    .await
    .map_err(|_| error(Status::INTERNAL_SERVER_ERROR, "Failed to save temporary workspaces"))??;
    Ok(Status::NO_CONTENT)
}

pub(super) async fn discard(
    State(app): State<Shared>,
    RoutePath(id): RoutePath<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Status, OpError> {
    let _ = require_registry(&app)?;
    let only_if_empty = parse_discard_body(&headers, &body)?;
    // Detach the mutation so an HTTP client disconnect mid-flight cannot leave
    // sessions deleted while the tab or temporary folder remains half-discarded.
    tokio::spawn(discard_owned(app, id, only_if_empty))
        .await
        .map_err(|_| error(Status::INTERNAL_SERVER_ERROR, "Failed to discard temporary workspace"))?
}

async fn discard_owned(app: Shared, id: String, only_if_empty: bool) -> Result<Status, OpError> {
    let reg = require_registry(&app)?;
    let (_, initial_folder) = require_temporary(&app, reg, &id)?;
    let folder_guard = fence::serialize(folder_lock_key(&initial_folder)).await;

    let (workspace, folder) = require_temporary(&app, reg, &id)?;
    let Some(name) = reg.child_name(&folder) else {
        return Err(
            TempError::new("temporary_not_temporary", "This workspace is not temporary", Status::BAD_REQUEST).into()
        );
    };
    if has_other_overlapping_tab(&app, workspace.id, &folder) {
        return Err(TempError::new(
            "temporary_open_elsewhere",
            "This temporary folder is open in another tab",
            Status::CONFLICT,
        )
        .into());
    }
    let service_directory = workspace.location["directory"].as_str().unwrap_or(&folder).to_owned();
    let folder_fence = fence::identity(Path::new(&folder));
    let service_fence = fence::identity(Path::new(&service_directory));
    let mut fence_paths = vec![folder_fence.clone()];
    if service_fence != folder_fence {
        fence_paths.push(service_fence);
    }
    let blocked = fence::block(&fence_paths).await.map_err(|msg| error(Status::BAD_GATEWAY, msg))?;

    // Re-check under the deletion fence before querying native sessions.
    let _ = require_temporary(&app, reg, &id)?;
    if has_other_overlapping_tab(&app, workspace.id, &folder) {
        return Err(TempError::new(
            "temporary_open_elsewhere",
            "This temporary folder is open in another tab",
            Status::CONFLICT,
        )
        .into());
    }

    let deadline = tokio::time::Instant::now() + daemon::TIMEOUT;
    let endpoint =
        app.native.acquire(deadline).await.map_err(|r| error(Status::SERVICE_UNAVAILABLE, &r.to_string()))?;
    crate::extensions::lifecycle::prepare(&app, &endpoint).await;

    let inventory = list_sessions(&app, &endpoint, &service_directory).await?;
    if only_if_empty {
        if !inventory.in_folder.is_empty() {
            return Err(TempError::new(
                "temporary_has_conversations",
                "This temporary instance has conversations",
                Status::CONFLICT,
            )
            .into());
        }
        let app_check = app.clone();
        let name_check = name.clone();
        let folder_check = folder.clone();
        let non_empty = tokio::task::spawn_blocking(move || -> Result<bool, OpError> {
            let reg = require_registry(&app_check)?;
            match verify_child_identity(reg, &name_check, reg.identity_of(&folder_check))? {
                Some((child, _)) => fs_ops::is_dir_empty_anchored(&child).map(|empty| !empty).map_err(|e| {
                    error(Status::INTERNAL_SERVER_ERROR, &format!("Failed to inspect temporary folder: {e}")).into()
                }),
                None => Ok(false),
            }
        })
        .await
        .map_err(|_| error(Status::INTERNAL_SERVER_ERROR, "Failed to inspect temporary folder"))??;
        if non_empty {
            return Err(
                TempError::new("temporary_not_empty", "This temporary folder is not empty", Status::CONFLICT).into()
            );
        }
    }

    let active = active_sessions(&app, &endpoint).await?;
    let all_affected = inventory.in_folder.iter().chain(inventory.external_descendants.iter());
    if all_affected.clone().any(|s| s["id"].as_str().is_some_and(|sid| active.contains(sid))) {
        return Err(TempError::new(
            "temporary_running",
            "A conversation is still running in this temporary instance",
            Status::CONFLICT,
        )
        .into());
    }

    for session in all_affected {
        let sid = session["id"].as_str().ok_or_else(|| opencode::upstream_error())?;
        let session_dir = session["location"]["directory"].as_str().ok_or_else(|| opencode::upstream_error())?;
        let session_ws_id = session["location"].get("workspaceID").and_then(Value::as_str);
        crate::opencode::proxy::verify_ordinary_session_at(&app, &endpoint, sid, session_dir, session_ws_id, session)
            .await?;
    }

    if !inventory.external_descendants.is_empty() {
        return Err(TempError::new(
            "temporary_open_elsewhere",
            "A conversation in this temporary instance has linked conversations in another folder",
            Status::CONFLICT,
        )
        .into());
    }

    let sessions = inventory.in_folder;

    // Reserve the deletion root BEFORE any irreversible mutation (session deletion, workspace
    // close or folder removal), under the global lock order `app.inner -> fence::STATE`, so no
    // new tab on the folder or any descendant can open mid-discard.
    let reservation = {
        let store = app.inner.lock().unwrap();
        if !store.workspaces.iter().any(|w| w.id == workspace.id) {
            return Err(TempError::new("temporary_not_found", "Workspace not found", Status::NOT_FOUND).into());
        }
        if store.workspaces.iter().any(|w| w.id != workspace.id && within(&folder, &w.path.to_string_lossy())) {
            return Err(TempError::new(
                "temporary_open_elsewhere",
                "This temporary folder is open in another tab",
                Status::CONFLICT,
            )
            .into());
        }
        fence::reserve_deletion_root(&folder_fence).map_err(|_| {
            TempError::new("temporary_open_elsewhere", "This temporary folder is open in another tab", Status::CONFLICT)
        })?
    };

    if only_if_empty {
        let app_clone = app.clone();
        let workspace_id = workspace.id;
        tokio::task::spawn_blocking(move || -> Result<(), OpError> {
            let _folder_guard = folder_guard;
            let _blocked = blocked;
            let _reservation = reservation;
            let reg = require_registry(&app_clone)?;
            reg.verify_root()?;
            remove_empty_child_anchored(reg, &name, reg.identity_of(&folder))?;
            {
                let mut store = app_clone.inner.lock().unwrap();
                if let Some(index) = store.workspaces.iter().position(|w| w.id == workspace_id) {
                    app_clone.remove(&mut store, index, false);
                }
            }
            reg.delete_and_emit(&app_clone, &folder, || {}).map_err(discard_registry_error)?;
            Ok(())
        })
        .await
        .map_err(|_| error(Status::INTERNAL_SERVER_ERROR, "Failed to remove temporary folder"))??;
        return Ok(Status::NO_CONTENT);
    }

    // Verify the target folder still matches its recorded physical identity and has no nested
    // mount points BEFORE deleting any conversations or closing the tab so a replaced or mounted
    // directory fails cleanly with 409.
    {
        let app_check = app.clone();
        let name_check = name.clone();
        let folder_check = folder.clone();
        tokio::task::spawn_blocking(move || -> Result<(), OpError> {
            let reg = require_registry(&app_check)?;
            if let Some((child, _)) = verify_child_identity(reg, &name_check, reg.identity_of(&folder_check))? {
                let expected_child = reg.root.join(&name_check);
                fs_ops::verify_tree_same_mount(&child, &expected_child, &reg.scope).map_err(|err| {
                    if err.kind() == ErrorKind::InvalidInput {
                        error(Status::CONFLICT, "Temporary workspace folder identity changed")
                    } else {
                        error(Status::INTERNAL_SERVER_ERROR, &format!("Failed to inspect temporary folder: {err}"))
                    }
                })?;
            }
            Ok(())
        })
        .await
        .map_err(|_| error(Status::INTERNAL_SERVER_ERROR, "Failed to verify temporary folder"))??;
    }

    for session in deepest_first(&sessions) {
        if let Some(sid) = session["id"].as_str() {
            remove_session(&app, &endpoint, sid).await?;
        }
    }

    let app_clone = app.clone();
    tokio::task::spawn_blocking(move || -> Result<(), OpError> {
        let _folder_guard = folder_guard;
        let _blocked = blocked;
        let _reservation = reservation;
        let reg = require_registry(&app_clone)?;
        reg.verify_root()?;
        remove_dir_all_anchored_with_retries(reg, &name, reg.identity_of(&folder))?;
        {
            let mut store = app_clone.inner.lock().unwrap();
            if let Some(index) = store.workspaces.iter().position(|w| w.id == workspace.id) {
                app_clone.remove(&mut store, index, false);
            }
        }
        reg.delete_and_emit(&app_clone, &folder, || {}).map_err(discard_registry_error)?;
        Ok(())
    })
    .await
    .map_err(|_| error(Status::INTERNAL_SERVER_ERROR, "Failed to remove temporary folder"))??;

    Ok(Status::NO_CONTENT)
}

fn has_other_overlapping_tab(app: &App, id: Uuid, folder: &str) -> bool {
    app.inner
        .lock()
        .unwrap()
        .workspaces
        .iter()
        .any(|other| other.id != id && within(folder, &other.path.to_string_lossy()))
}

fn remove_dir_all_anchored_with_retries(
    reg: &TemporaryFolderRegistry,
    name: &OsStr,
    expected_identity: Option<fs_ops::DirIdentity>,
) -> Result<(), Error> {
    #[cfg(test)]
    if super::FAIL_NEXT_REMOVE.swap(false, std::sync::atomic::Ordering::SeqCst) {
        return Err(error(Status::INTERNAL_SERVER_ERROR, "Failed to remove temporary folder: simulated"));
    }
    let mut last_err = None;
    for attempt in 0..=REMOVE_RETRIES {
        match fs_ops::remove_dir_all_anchored(&reg.root_dir, name, &reg.root, &reg.scope, expected_identity) {
            Ok(()) => return Ok(()),
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(()),
            Err(err) if err.kind() == ErrorKind::InvalidInput => {
                return Err(error(Status::CONFLICT, "Temporary workspace folder identity changed"));
            }
            Err(err) => {
                last_err = Some(err);
                if attempt < REMOVE_RETRIES {
                    std::thread::sleep(REMOVE_RETRY_DELAY);
                }
            }
        }
    }
    let err = last_err.unwrap();
    Err(error(Status::INTERNAL_SERVER_ERROR, &format!("Failed to remove temporary folder: {err}")))
}
