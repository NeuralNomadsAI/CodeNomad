//! Session ownership resolution, directory matching, and TOCTOU revalidation.

use std::sync::Arc;

use axum::http::StatusCode as Status;
use serde_json::Value;
use tokio::time::{Instant, timeout_at};

use crate::{
    App, Shared, Workspace, fs_util,
    fs_util::node_path::Style,
    opencode::{self, Endpoint},
    worktrees::ownership,
};

pub(super) fn session_directory(session: &Value) -> Option<&str> {
    if session["location"].get("workspaceID").is_some() {
        return None;
    }
    session["location"]["directory"]
        .as_str()
        .or_else(|| session["directory"].as_str())
        .filter(|dir| fs_util::paths::workspace_absolute(dir))
}

pub(super) fn same_directory(left: &str, right: &str) -> bool {
    same_directory_for(Style::host(), left, right)
}

pub(super) fn same_directory_for(style: Style, left: &str, right: &str) -> bool {
    let normalize = |raw: &str| {
        let mut s = if style == Style::Win32 { raw.replace('\\', "/") } else { raw.to_owned() };
        while s.len() > 1 && s.ends_with('/') {
            if style == Style::Win32 && s.len() == 3 && s.as_bytes()[1] == b':' {
                break;
            }
            s.pop();
        }
        if style == Style::Win32 { s.to_ascii_lowercase() } else { s }
    };
    normalize(left) == normalize(right)
}

pub(super) async fn owned_location(app: &App, workspace: &Workspace, dir: &str) -> bool {
    if !fs_util::paths::admits_for(&app.scope, &workspace.path, dir) {
        return false;
    }
    ownership::resolve(app, workspace, dir).await.is_some()
}

pub(super) struct OwnedSession {
    pub(super) workspace: Workspace,
    pub(super) endpoint: Arc<Endpoint>,
    pub(super) project_id: String,
    pub(super) directory: String,
}

/// Whether an automation of this conversation may be managed from here. One created before the conversation moved
/// still runs in its former folder, which only has to be one this server may open.
pub(super) async fn reachable(app: &App, owned: &OwnedSession, dir: &str, deadline: Instant) -> bool {
    if same_directory(dir, &owned.directory) {
        return true;
    }
    let (scope, former) = (app.scope.clone(), dir.to_owned());
    let openable = tokio::task::spawn_blocking(move || fs_util::paths::resolve_workspace_dir(&scope, former).is_some());
    matches!(timeout_at(deadline, openable).await, Ok(Ok(true)))
        || timeout_at(deadline, owned_location(app, &owned.workspace, dir)).await.unwrap_or(false)
}

pub(super) enum ResolveOutcome {
    Ok(OwnedSession),
    NotFound,
    Forbidden,
    Unavailable,
}

fn is_schedule_carrier(session: &Value) -> bool {
    session["metadata"].get("codenomad.schedule-carrier").is_some()
        || session["model"]["providerID"].as_str() == Some("codenomad-missions-local")
        || session["title"].as_str() == Some("Mission schedule carrier")
}

pub(super) fn is_current(app: &App, wid: &str, owned: &OwnedSession) -> bool {
    app.native.endpoint().is_some_and(|ep| Arc::ptr_eq(&ep, &owned.endpoint))
        && app.workspace(wid).is_ok_and(|w| {
            w.id == owned.workspace.id
                && w.path == owned.workspace.path
                && w.location == owned.workspace.location
                && w.created_at == owned.workspace.created_at
        })
}

pub(super) enum RevalidateOutcome {
    Ok,
    Forbidden,
    Unavailable,
}

pub(super) async fn revalidate_owned_session(
    app: &Shared,
    wid: &str,
    session_id: &str,
    owned: &OwnedSession,
    deadline: Instant,
) -> RevalidateOutcome {
    if !is_current(app, wid, owned) {
        return RevalidateOutcome::Unavailable;
    }
    let latest = match timeout_at(deadline, opencode::session_record_at(app, &owned.endpoint, session_id)).await {
        Ok(Ok(record)) => record,
        _ => return RevalidateOutcome::Unavailable,
    };
    if !is_current(app, wid, owned) {
        return RevalidateOutcome::Unavailable;
    }
    if is_schedule_carrier(&latest) {
        return RevalidateOutcome::Forbidden;
    }
    let Some(latest_dir) = session_directory(&latest) else {
        return RevalidateOutcome::Unavailable;
    };
    let Some(latest_project) = latest["projectID"].as_str().filter(|s| !s.is_empty()) else {
        return RevalidateOutcome::Unavailable;
    };
    if !same_directory(latest_dir, &owned.directory) || latest_project != owned.project_id {
        return RevalidateOutcome::Unavailable;
    }
    let still_owned = timeout_at(deadline, owned_location(app, &owned.workspace, latest_dir)).await.unwrap_or(false);
    if !still_owned || !is_current(app, wid, owned) {
        return RevalidateOutcome::Unavailable;
    }
    RevalidateOutcome::Ok
}

pub(super) async fn resolve_owned_session(
    app: &Shared,
    wid: &str,
    session_id: &str,
    deadline: Instant,
) -> ResolveOutcome {
    if session_id.starts_with("ses_cn_schedule_") {
        return ResolveOutcome::Forbidden;
    }
    let Ok(workspace) = app.workspace(wid) else {
        return ResolveOutcome::Forbidden;
    };
    let Some(endpoint) = app.native.endpoint() else {
        return ResolveOutcome::Unavailable;
    };
    let session = match timeout_at(deadline, opencode::session_record_at(app, &endpoint, session_id)).await {
        Ok(Ok(record)) => record,
        Ok(Err((Status::NOT_FOUND, _))) => return ResolveOutcome::NotFound,
        _ => return ResolveOutcome::Unavailable,
    };
    if is_schedule_carrier(&session) {
        return ResolveOutcome::Forbidden;
    }
    let Some(directory) = session_directory(&session).map(str::to_owned) else {
        return ResolveOutcome::Forbidden;
    };
    let Some(project_id) = session["projectID"].as_str().filter(|s| !s.is_empty()).map(str::to_owned) else {
        return ResolveOutcome::Forbidden;
    };
    let owned = match timeout_at(deadline, owned_location(app, &workspace, &directory)).await {
        Ok(ok) => ok,
        Err(_) => return ResolveOutcome::Unavailable,
    };
    if !owned {
        return ResolveOutcome::Forbidden;
    }
    ResolveOutcome::Ok(OwnedSession { workspace, endpoint, project_id, directory })
}
