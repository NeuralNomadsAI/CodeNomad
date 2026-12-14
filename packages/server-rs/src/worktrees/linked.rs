//! Linked worktrees: creation, removal with session evacuation and session placement.
mod create;
pub(crate) mod panel_items;
mod placement;
mod remove;
#[cfg(test)]
mod tests;

pub use super::inventory::{
    Catalogue, EventCache, Tree, blocking_invalidation, catalogue, event_catalogue_at, forget, invalidate,
    invalidate_blocking, readable_checkout, scope,
};
pub(crate) use super::inventory::{
    HttpSnapshot, ReadMode, emit_git_init_changed, emit_worktrees_changed, http_read, warm_http_snapshot,
};
use crate::{App, Error, Workspace, error, git};
use axum::http::{Method, StatusCode as Status};
#[cfg(test)]
pub use create::Create;
pub use create::create;
pub use placement::place;
#[cfg(test)]
pub use placement::{Move, family};
pub use remove::remove;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

pub(crate) async fn panel_work_item_branches(
    app: &App,
    workspace: &Workspace,
    endpoint: &std::sync::Arc<crate::opencode::Endpoint>,
    checkout: &Path,
) -> Result<Value, Error> {
    let (repository, mut links) = git::work_items::linked_branches(checkout).await?;
    if links.is_empty() {
        return Ok(json!({"repository":repository,"links":links}));
    }
    let inventory =
        super::inventory::catalogue_at(app, workspace, false, Some(endpoint), super::inventory::SCAN_TIMEOUT).await?;
    for row in &mut links {
        let branch = row["branch"].as_str();
        let tree = inventory.trees.iter().find(|tree| tree.branch.as_deref() == branch);
        row["worktree"] = json!(tree.is_some());
        row["current"] = json!(tree.is_some_and(|target| target.registered() == checkout));
    }
    Ok(json!({"repository":repository,"links":links}))
}

fn invalid(message: &str) -> Error {
    error(Status::BAD_REQUEST, message)
}
pub(super) fn conflict(message: &str) -> Error {
    error(Status::CONFLICT, message)
}
pub(super) fn missing() -> Error {
    error(Status::NOT_FOUND, "Worktree not found")
}

#[track_caller]
pub(super) fn native_error() -> Error {
    error(Status::BAD_GATEWAY, "Native worktree operation could not be verified")
}

pub(super) fn silent_native_error() -> Error {
    crate::app::error_silent(Status::BAD_GATEWAY, "Native worktree operation could not be verified")
}

pub async fn native(
    app: &App,
    method: Method,
    path: &str,
    query: &[(&str, &str)],
    body: Option<Value>,
    max: usize,
) -> Result<Value, Error> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let endpoint = app.native.acquire(deadline).await.map_err(|_| native_error())?;
    let url = endpoint.url.join(path).map_err(|_| native_error())?;
    let request = app.native.client.request(method, url).basic_auth("opencode", Some(&endpoint.password));
    send(request, query, body, max).await
}

pub(super) async fn send(
    request: reqwest::RequestBuilder,
    query: &[(&str, &str)],
    body: Option<Value>,
    max: usize,
) -> Result<Value, Error> {
    send_with_timeout(request, query, body, max, Duration::from_secs(60)).await
}

pub(super) async fn send_with_timeout(
    request: reqwest::RequestBuilder,
    query: &[(&str, &str)],
    body: Option<Value>,
    max: usize,
    timeout: Duration,
) -> Result<Value, Error> {
    let mut request = request.query(query).timeout(timeout);
    if let Some(body) = body {
        request = request.json(&body);
    }
    let response = request.send().await.ok().filter(|r| r.status().is_success()).ok_or_else(|| native_error())?;
    if response.status() == Status::NO_CONTENT {
        return Ok(Value::Null);
    }
    crate::opencode::read_json(response, max).await.map_err(|_| native_error())
}
async fn native_get(app: &App, path: &str, max: usize) -> Result<Value, Error> {
    native(app, Method::GET, path, &[], None, max).await
}
enum DeleteError {
    /// Failed before dispatching `DELETE /api/worktree` or OpenCode returned a confirmed 4xx refusal.
    ConfirmedNoDelete(Error),
    /// Dispatched `DELETE /api/worktree` and timed out, lost transport, or received 5xx: deletion
    /// may still be running in OpenCode, so evacuated sessions must remain at the main checkout.
    Uncertain(Error),
}

impl DeleteError {
    fn into_error(self) -> Error {
        match self {
            Self::ConfirmedNoDelete(err) | Self::Uncertain(err) => err,
        }
    }
}

/// `DELETE /api/worktree`, pinned to an acquired endpoint and shared deadline.
async fn delete_worktree_at(
    app: &App,
    endpoint: &std::sync::Arc<crate::opencode::Endpoint>,
    project: &str,
    directory: &str,
    force: bool,
    deadline: tokio::time::Instant,
) -> Result<(), DeleteError> {
    if !app.native.current(endpoint) {
        return Err(DeleteError::ConfirmedNoDelete(native_error()));
    }
    let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
    if remaining.is_zero() {
        return Err(DeleteError::ConfirmedNoDelete(native_error()));
    }
    let body = json!({"projectID": project, "directory": directory, "force": force});
    let url = endpoint.url.join("/api/worktree").map_err(|_| DeleteError::ConfirmedNoDelete(native_error()))?;
    let response = app
        .native
        .client
        .request(Method::DELETE, url)
        .basic_auth("opencode", Some(&endpoint.password))
        .json(&body)
        .timeout(remaining)
        .send()
        .await
        .map_err(|_| DeleteError::Uncertain(native_error()))?;
    let status = response.status();
    if status.is_success() {
        if status == Status::NO_CONTENT {
            return Ok(());
        }
        crate::opencode::read_json(response, 16384).await.map(drop).map_err(|_| DeleteError::Uncertain(native_error()))
    } else if status.is_client_error() {
        Err(DeleteError::ConfirmedNoDelete(native_error()))
    } else {
        Err(DeleteError::Uncertain(native_error()))
    }
}

async fn native_at(
    app: &App,
    endpoint: &std::sync::Arc<crate::opencode::Endpoint>,
    method: Method,
    path: &str,
    query: &[(&str, &str)],
    body: Option<Value>,
    max: usize,
) -> Result<Value, Error> {
    native_at_deadline(
        app,
        endpoint,
        method,
        path,
        query,
        body,
        max,
        tokio::time::Instant::now() + Duration::from_secs(60),
    )
    .await
}

async fn native_at_deadline(
    app: &App,
    endpoint: &std::sync::Arc<crate::opencode::Endpoint>,
    method: Method,
    path: &str,
    query: &[(&str, &str)],
    body: Option<Value>,
    max: usize,
    deadline: tokio::time::Instant,
) -> Result<Value, Error> {
    if !app.native.current(endpoint) {
        return Err(native_error());
    }
    let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
    if remaining.is_zero() {
        return Err(native_error());
    }
    let url = endpoint.url.join(path).map_err(|_| native_error())?;
    let request = app.native.client.request(method, url).basic_auth("opencode", Some(&endpoint.password));
    send_with_timeout(request, query, body, max, remaining).await
}
fn row_id(row: &Value) -> Result<&str, Error> {
    row["id"].as_str().ok_or_else(|| native_error())
}
pub(super) async fn git(path: &Path, args: &[&str]) -> Result<String, Error> {
    Ok(git::run(path, args, 128 * 1024).await?.ok()?.text())
}
pub(super) fn physical(scope: &Path, anchor: &Path, s: &str) -> Option<PathBuf> {
    if !crate::fs_util::paths::admits_for(scope, anchor, s) {
        return None;
    }
    let path = crate::bench::checked_fixture_path(Path::new(s)).ok()?;
    let real = crate::fs_util::paths::canonicalize(path).ok().filter(|p| p.is_dir())?;
    crate::fs_util::paths::admits_canonical(scope, anchor, &real).then_some(real)
}
/// Like [`physical`], normalizing Git for Windows forward-slash UNC output (`//server/share/…`).
pub(super) fn physical_git(scope: &Path, anchor: &Path, s: &str) -> Option<PathBuf> {
    let normalized = crate::fs_util::paths::normalize_git_output(s);
    physical(scope, anchor, &normalized)
}
pub(super) fn host(path: &Path) -> Result<&str, Error> {
    path.to_str().ok_or_else(|| native_error())
}

fn announce(app: &App, w: &Workspace) {
    invalidate_blocking(app);
    emit_worktrees_changed(app, w.id);
}

async fn repo_common(path: &Path, non_git: Status) -> Result<PathBuf, Error> {
    let out = git::run(path, &["rev-parse", "--path-format=absolute", "--git-common-dir"], 16 * 1024).await?;
    if out.not_a_repository() {
        return Err(error(non_git, "Workspace is not a Git repository"));
    }
    let text = out.ok()?.text();
    let normalized = crate::fs_util::paths::normalize_git_output(text.trim());
    if !crate::fs_util::paths::admits_for(Path::new(""), path, &normalized) {
        return Err(native_error());
    }
    let common_path = crate::bench::checked_fixture_path(Path::new(normalized.as_ref())).map_err(|_| native_error())?;
    let real = crate::fs_util::paths::canonicalize(common_path).map_err(|_| native_error())?;
    crate::fs_util::paths::admits_canonical(Path::new(""), path, &real).then_some(real).ok_or_else(native_error)
}

/// Coordinate session moves and worktree deletions across occurrences of the same repository.
async fn topology(
    app: &App,
    id: &str,
    non_git: Status,
) -> Result<(Workspace, tokio::sync::OwnedMutexGuard<()>), Error> {
    let workspace = app.workspace(id)?;
    let common = repo_common(&workspace.path, non_git).await?;
    #[cfg(test)]
    super::fence_test_trace::record("topology reservation", "wait");
    let guard = super::fence::serialize(format!("worktree\n{}", super::fence::identity(&common))).await;
    if !crate::sessions::permission_mode::workspace_current(app, &workspace)
        || repo_common(&workspace.path, non_git).await.ok().as_ref() != Some(&common)
    {
        return Err(conflict("Workspace changed"));
    }
    Ok((workspace, guard))
}

#[cfg(test)]
#[path = "linked_move_tests.rs"]
mod linked_move_tests;

#[cfg(test)]
#[path = "mutation_race.rs"]
mod mutation_race;

#[cfg(test)]
#[path = "linked/rollback_and_race_tests.rs"]
mod rollback_and_race_tests;
