//! Open workspaces: creation (validated by the daemon's location, cancellable by request
//! ID), listing, release of a creation claim and removal.
use std::time::{Duration, Instant};

use axum::{
    Extension, Json, Router,
    extract::{Path, State, rejection::JsonRejection},
    http::StatusCode as Status,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::{
    App, Error, Shared, Workspace,
    app::Inventory,
    auth,
    fs_util::paths,
    now,
    opencode::{Refusal, admission, adopt_configured_binary, daemon},
};

pub fn routes() -> Router<Shared> {
    Router::new()
        .route("/api/workspaces", get(list).post(create))
        .route("/api/workspaces/clone", post(crate::workspace_clone::clone))
        .route("/api/workspaces/{id}", get(detail).delete(delete))
        .route("/api/workspaces/creation/cancel", post(cancel))
        .route("/api/workspaces/{id}/creation/release", post(release))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Create {
    path: std::path::PathBuf,
    name: Option<String>,
    request_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Claim {
    request_id: String,
}

async fn list(State(app): State<Shared>) -> Json<Vec<Workspace>> {
    Json(app.inner.lock().unwrap().workspaces.clone())
}

async fn detail(State(app): State<Shared>, Path(id): Path<String>) -> Result<Json<Workspace>, Error> {
    app.workspace(&id).map(Json)
}

struct CreationGuard(Shared, String);
impl Drop for CreationGuard {
    fn drop(&mut self) {
        self.0.inner.lock().unwrap().pending.remove(&self.1);
    }
}

pub(crate) fn request_id_valid(key: &str) -> bool {
    !key.is_empty() && key.chars().count() <= 128
}

fn authorize_workspace_dir(
    root: &std::path::Path,
    scope: &std::path::Path,
    unrestricted: bool,
    input: &std::path::Path,
) -> Option<std::path::PathBuf> {
    let candidate = root.join(input);
    // `--unrestricted-root`: any local drive folder or valid Windows UNC share (device/verbatim paths stay refused).
    let candidate = match unrestricted {
        true => std::path::PathBuf::from(crate::files::browse::normalize(&candidate.to_string_lossy())),
        false => candidate,
    };
    let candidate = crate::bench::checked_fixture_path(&candidate).ok()?;
    paths::resolve_workspace_dir(scope, &candidate).filter(|path| path.is_dir())
}

async fn create(
    State(app): State<Shared>,
    Extension(principal): Extension<auth::Principal>,
    input: Result<Json<Create>, JsonRejection>,
) -> Response {
    let bad_request = |message: String| (Status::BAD_REQUEST, message).into_response();
    let Ok(Json(input)) = input else { return bad_request("Invalid workspace creation request".into()) };
    let request_id = input.request_id.map(|s| s.trim_matches(crate::shared::js_space).to_owned());
    if request_id.as_ref().is_some_and(|s| !request_id_valid(s)) {
        return bad_request("Invalid workspace creation request".into());
    }
    let cancellation = CancellationToken::new();
    let _claim = if let Some(key) = &request_id {
        let mut store = app.inner.lock().unwrap();
        if !store.early_cancellations.admits(key, Instant::now()) {
            return bad_request(format!("Workspace creation request {key} was cancelled"));
        }
        if store.pending.contains_key(key)
            || store.released.values().any(|v| v == key)
            || store.workspaces.iter().any(|w| w.request_id.as_deref() == Some(key))
        {
            return bad_request(format!("Workspace creation request {key} is already in use"));
        }
        if store.pending.len() >= 16 {
            return bad_request("Too many workspace creations are already in progress".into());
        }
        store.pending.insert(key.clone(), cancellation.clone());
        Some(CreationGuard(app.clone(), key.clone()))
    } else {
        None
    };
    let (root, scope, unrestricted, raw_path) =
        (app.root.clone(), app.scope.clone(), app.unrestricted, input.path.clone());
    let Some(path) =
        tokio::task::spawn_blocking(move || authorize_workspace_dir(&root, &scope, unrestricted, &raw_path))
            .await
            .ok()
            .flatten()
    else {
        return bad_request("Workspace directory is not authorized".into());
    };
    if crate::worktrees::fence::is_deleting_root(&crate::worktrees::fence::identity(&path)) {
        return bad_request("Workspace directory is being removed".into());
    }
    let cancelled =
        || bad_request(format!("Workspace creation request {} was cancelled", request_id.as_deref().unwrap_or("")));
    let location = tokio::select! {
        _ = cancellation.cancelled() => return cancelled(),
        _ = principal.0.cancelled() => return auth::unauthorized().into_response(),
        location = locate(&app, &path) => location,
    };
    let location = match location {
        Ok(location) => location,
        Err(refusal) => {
            eprintln!("Workspace failed to start: {refusal}");
            return match refusal {
                Refusal::Unsupported { ref actual, reason } => (
                    Status::UPGRADE_REQUIRED,
                    Json(json!({"error": "opencode_update_required", "message": refusal.to_string(),
                        "actualVersion": actual, "minimumVersion": admission::MINIMUM_VERSION, "reason": reason})),
                )
                    .into_response(),
                Refusal::Missing(message) => (
                    Status::UPGRADE_REQUIRED,
                    Json(json!({"error": "opencode_update_required", "message": message, "reason": "missing"})),
                )
                    .into_response(),
                Refusal::Failed(message) => bad_request(message),
            };
        }
    };
    let Some(location) = location else { return bad_request("OpenCode location is unavailable".into()) };
    if let Err(e) = principal.live() {
        return e.into_response();
    }
    match register(&app, path, input.name, request_id, &cancellation, location).await {
        Ok(workspace) => (Status::CREATED, Json(workspace)).into_response(),
        Err(message) => bad_request(message),
    }
}

/// Opens a folder for the server itself: no window shows it.
pub(crate) async fn open(app: &Shared, folder: &str) -> Result<(), String> {
    let (root, scope, unrestricted, folder) =
        (app.root.clone(), app.scope.clone(), app.unrestricted, folder.to_owned());
    let authorize = move || authorize_workspace_dir(&root, &scope, unrestricted, folder.as_ref());
    let path = tokio::task::spawn_blocking(authorize).await.ok().flatten();
    let path = path.ok_or("Workspace directory is not authorized")?;
    let location = locate(app, &path).await.map_err(|refusal| refusal.to_string())?;
    let location = location.ok_or("OpenCode location is unavailable")?;
    register(app, path, None, None, &CancellationToken::new(), location).await.map(drop)
}

/// Where OpenCode sees the folder.
async fn locate(app: &Shared, path: &std::path::Path) -> Result<Option<Value>, Refusal> {
    let deadline = tokio::time::Instant::now() + daemon::TIMEOUT;
    let mut connected = app.native.acquire(deadline).await;
    if matches!(connected, Err(Refusal::Missing(_))) {
        // OpenCode may have been installed since the server chose its command.
        adopt_configured_binary(app).await;
        connected = app.native.acquire(deadline).await;
    }
    connected?;
    let ask =
        || app.native.get("/api/location").query(&[("location[directory]", path)]).timeout(Duration::from_secs(15));
    let mut response = ask().send().await;
    // A plugin that arrives or leaves makes OpenCode reload, which cuts the requests under way.
    if response.as_ref().map_or_else(|err| !err.is_timeout(), |answer| answer.status().is_server_error()) {
        tokio::time::sleep(Duration::from_secs(1)).await;
        response = ask().send().await;
    }
    let Some(response) = response.ok().and_then(|answer| answer.error_for_status().ok()) else { return Ok(None) };
    let native: Value = response.json().await.unwrap_or_default();
    let location = native.get("data").unwrap_or(&native);
    let directory = match location["directory"].as_str() {
        Some(d) => {
            let candidate = d.to_owned();
            let expected = path.to_owned();
            let scope = app.scope.clone();
            tokio::task::spawn_blocking(move || {
                let normalized = paths::normalize_git_output(&candidate);
                let ok = paths::admits_for(&scope, &expected, &normalized)
                    && crate::bench::checked_fixture_path(std::path::Path::new(normalized.as_ref()))
                        .and_then(paths::canonicalize)
                        .is_ok_and(|resolved| resolved == expected);
                ok.then(|| normalized.into_owned())
            })
            .await
            .ok()
            .flatten()
        }
        None => None,
    };
    Ok(directory.map(|directory| json!({"directory": directory})))
}

async fn register(
    app: &Shared,
    path: std::path::PathBuf,
    name: Option<String>,
    request_id: Option<String>,
    cancellation: &CancellationToken,
    location: Value,
) -> Result<Workspace, String> {
    let temporary = app.temporary_workspaces.as_ref().filter(|reg| reg.has(&path));
    let stable_path = path.clone();
    let stable = tokio::task::spawn_blocking(move || {
        paths::canonicalize(&stable_path).ok().as_ref() == Some(&stable_path) && stable_path.is_dir()
    })
    .await
    .unwrap_or(false);
    if !stable {
        return Err("Workspace folder changed during opening".into());
    }
    let mut store = app.inner.lock().unwrap();
    if crate::worktrees::fence::is_deleting_root(&crate::worktrees::fence::identity(&path)) {
        return Err("Workspace directory is being removed".into());
    }
    if store.workspaces.len() >= 128 {
        return Err("Too many open workspaces".into());
    }
    if cancellation.is_cancelled() {
        return Err(format!("Workspace creation request {} was cancelled", request_id.unwrap_or_default()));
    }
    let id = Uuid::new_v4();
    // Keep can unregister the verified folder before we acquire the workspace lock.
    let temporary = temporary.and_then(|reg| reg.lookup(&path.to_string_lossy())).map(|_| true);
    let current_binary = app.current_binary();
    let mut workspace = Workspace {
        id,
        request_id,
        path,
        name,
        status: "starting",
        proxy_path: format!("/workspaces/{id}/instance"),
        binary_id: current_binary.clone(),
        binary_label: current_binary.file_name().unwrap_or_default().to_string_lossy().into_owned(),
        created_at: now(),
        updated_at: now(),
        location,
        temporary,
    };
    app.emit(json!({"type":"workspace.created","workspace":workspace}));
    workspace.status = "ready";
    workspace.updated_at = now();
    app.emit(json!({"type":"workspace.started","workspace":workspace}));
    store.workspaces.push(workspace.clone());
    if store.generation > 0 {
        app.emit_status(id, store.status, store.generation, None);
    }
    app.opened.notify_one();
    Ok(workspace)
}

async fn delete(State(app): State<Shared>, Path(id): Path<String>) -> Status {
    let mut store = app.inner.lock().unwrap();
    if let Some(index) = store.workspaces.iter().position(|w| w.id.to_string() == id) {
        app.remove(&mut store, index, true);
    }
    Status::NO_CONTENT
}

fn read_claim(input: Result<Json<Claim>, JsonRejection>) -> Result<String, (Status, &'static str)> {
    input
        .ok()
        .map(|value| value.0.request_id.trim_matches(crate::shared::js_space).to_owned())
        .filter(|key| request_id_valid(key))
        .ok_or((Status::BAD_REQUEST, "Invalid workspace creation request"))
}

async fn cancel(
    State(app): State<Shared>,
    input: Result<Json<Claim>, JsonRejection>,
) -> Result<Status, (Status, &'static str)> {
    let key = read_claim(input)?;
    app.cancel_workspace_creation(&key);
    Ok(Status::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claim_parsing_uses_javascript_trim_and_zod_scalar_bound() {
        let claim = |id: &str| read_claim(Ok(Json(Claim { request_id: id.into() })));
        assert_eq!(claim("\u{feff} request \u{feff}").unwrap(), "request");
        assert_eq!(claim("\u{85}request\u{85}").unwrap(), "\u{85}request\u{85}");
        assert!(claim(&format!("{}x", "🦀".repeat(64))).is_ok());
        assert!(claim(&"🦀".repeat(128)).is_ok());
        assert!(claim(&"🦀".repeat(129)).is_err());
        assert!(claim(&"x".repeat(128)).is_ok());
        assert!(claim(&"x".repeat(129)).is_err());
        assert!(claim("\u{feff} \t\u{feff}").is_err());
    }

    fn make_dir_link(link: &std::path::Path, target: &std::path::Path) {
        #[cfg(unix)]
        std::os::unix::fs::symlink(target, link).unwrap();
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            let out = std::process::Command::new("cmd")
                .creation_flags(0x0800_0000)
                .args(["/c", "mklink", "/J"])
                .arg(link)
                .arg(target)
                .output()
                .unwrap();
            assert!(out.status.success(), "mklink /J failed: {}", String::from_utf8_lossy(&out.stderr));
        }
    }

    #[test]
    fn authorize_workspace_dir_admits_canonical_alias_and_blocks_scope_escapes() {
        let base = dunce::canonicalize(crate::shared::test_dir("workspace-scope-alias")).unwrap();
        let scope = base.join("private").join("root");
        let project = scope.join("project");
        let outside = base.join("outside");
        let alias = base.join("var-root");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        make_dir_link(&alias, &scope);

        // Aliased path pointing to an existing directory inside canonical scope is admitted and canonicalized.
        assert_eq!(
            authorize_workspace_dir(&scope, &scope, false, &alias.join("project")).as_deref(),
            Some(project.as_path())
        );
        assert_eq!(
            authorize_workspace_dir(&scope, &scope, false, std::path::Path::new("project")).as_deref(),
            Some(project.as_path())
        );

        // Link inside scope pointing outside scope is rejected.
        let escape = scope.join("escape");
        make_dir_link(&escape, &outside);
        assert_eq!(authorize_workspace_dir(&scope, &scope, false, &escape), None);
        assert_eq!(authorize_workspace_dir(&scope, &scope, false, &outside), None);

        // Missing folder, regular file, and lexical `..` traversal are rejected in restricted mode.
        let file = scope.join("file.txt");
        std::fs::write(&file, "x").unwrap();
        assert_eq!(authorize_workspace_dir(&scope, &scope, false, &scope.join("missing")), None);
        assert_eq!(authorize_workspace_dir(&scope, &scope, false, &file), None);
        assert_eq!(
            authorize_workspace_dir(&scope, &scope, false, &project.join("..").join("..").join("outside")),
            None
        );

        // Unrestricted mode admits valid local folders outside `root` and still rejects non-directories.
        let empty_scope = std::path::Path::new("");
        assert_eq!(authorize_workspace_dir(&scope, empty_scope, true, &outside).as_deref(), Some(outside.as_path()));
        assert_eq!(authorize_workspace_dir(&scope, empty_scope, true, &file), None);

        #[cfg(windows)]
        {
            let _ = std::fs::remove_dir(&escape);
            let _ = std::fs::remove_dir(&alias);
        }
        let _ = std::fs::remove_dir_all(&base);
    }
}

async fn release(
    State(app): State<Shared>,
    Path(id): Path<Uuid>,
    input: Result<Json<Claim>, JsonRejection>,
) -> Result<Status, (Status, &'static str)> {
    let key = read_claim(input)?;
    let mut store = app.inner.lock().unwrap();
    if store.released.get(&id) == Some(&key) {
        return Ok(Status::NO_CONTENT);
    }
    let Some(workspace) = store.workspaces.iter_mut().find(|w| w.id == id && w.request_id.as_deref() == Some(&key))
    else {
        return Err((Status::NOT_FOUND, "Workspace creation request not found"));
    };
    workspace.request_id = None;
    store.released.insert(id, key);
    Ok(Status::NO_CONTENT)
}

impl App {
    pub(crate) fn cancel_workspace_creation(&self, key: &str) {
        let mut store = self.inner.lock().unwrap();
        if let Some(pending) = store.pending.get(key) {
            pending.cancel();
        } else if !store.released.values().any(|id| id == key)
            && !store.workspaces.iter().any(|w| w.request_id.as_deref() == Some(key))
        {
            // A departing client's keepalive can arrive before its creation POST.
            store.early_cancellations.cancel(key.to_owned(), Instant::now());
        }
        if let Some(index) = store.workspaces.iter().position(|w| w.request_id.as_deref() == Some(key)) {
            self.remove(&mut store, index, true);
        }
    }

    pub(crate) fn remove(&self, store: &mut Inventory, index: usize, temporary_retained: bool) {
        let workspace = store.workspaces.remove(index);
        crate::worktrees::linked::forget(self, workspace.id);
        self.file_watches.lock().unwrap().forget(workspace.id);
        store.released.remove(&workspace.id);
        self.emit_status(workspace.id, "disconnected", store.generation, Some("workspace stopped"));
        let mut stopped = json!({"type":"workspace.stopped","workspaceId":workspace.id,"reason":"deleted"});
        if temporary_retained {
            stopped["temporaryRetained"] = json!(true);
        }
        self.emit(stopped);
        self.workspace_closed.notify_waiters();
    }
}
