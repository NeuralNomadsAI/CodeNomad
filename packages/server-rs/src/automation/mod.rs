//! What this server does for the `inspect`, `act` and `screenshot` tools it gives OpenCode, and the registration by
//! which the CodeNomad servers of this computer see each other.
pub mod actions;
pub(crate) mod browser;
mod developer;
pub(crate) use crate::diagnostics;
mod registry;

pub use developer::Pins;
pub(crate) use developer::tools::{Selections, call as tool_call, definitions as tool_definitions};

pub fn developer_routes() -> Router<Shared> {
    developer::channel::routes()
}
pub use registry::Record;

use std::time::Duration;

use axum::{
    Json, Router,
    http::StatusCode as Status,
    response::{IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::{Value, json};

use crate::{Shared, host::native_parent};

const NATIVE: Duration = native_parent::DEFAULT_DEADLINE;

/// Whether a preview can be driven: conversations then get its guide and its tools.
pub fn preview_available(app: &crate::App) -> bool {
    crate::config::native_parent() || crate::config::desktop_daemon() || app.automation_pins.window_seen()
}

pub fn alone() -> bool {
    crate::config::automation_bridges().is_none_or(|dir| registry::alone(&dir))
}

/// Whether an older CodeNomad is running: its plugin, and the Missions in it, stay until it is closed.
pub async fn older_runs(app: &crate::App) -> bool {
    // A test has a registry of its own, never the user's.
    #[cfg(test)]
    let dir = Some(app.data.join("automation-bridges"));
    #[cfg(not(test))]
    let dir = {
        let _ = app;
        crate::config::automation_bridges()
    };
    tokio::task::spawn_blocking(move || dir.is_some_and(|dir| registry::older_runs(&dir))).await.unwrap_or(true)
}

/// Registers this server, listening on `port`. Removed on a graceful stop.
pub fn register(port: u16) -> Option<Record> {
    let publish = || {
        let dir = crate::config::automation_bridges().ok_or_else(|| std::io::Error::other("No home directory"))?;
        if !crate::bench::private_registry(&dir) {
            return Err(std::io::Error::other("Fixture bridge registry outside the private home"));
        }
        let mut token = [0u8; 32];
        getrandom::fill(&mut token).map_err(std::io::Error::other)?;
        registry::publish(&dir, port, &URL_SAFE_NO_PAD.encode(token))
    };
    publish().map_err(|err| eprintln!("This server cannot register for the others to see it: {err}")).ok()
}

fn refuse(status: Status, message: &str) -> Response {
    crate::error(status, message).into_response()
}
fn result(value: Value) -> Response {
    Json(json!({ "result": value })).into_response()
}
fn invalid() -> Response {
    refuse(Status::BAD_REQUEST, "Invalid automation request")
}

/// Whether this server holds `session`, for a tool it gives itself: an open project owns it, or its folder is within
/// the authorized root.
pub(crate) async fn reaches(app: &Shared, session: &str) -> bool {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    // Never starts OpenCode: with none running, no conversation is at work here.
    let Ok(Some(endpoint)) = app.native.attach_running(deadline).await else { return false };
    let revision = app.session_placement_snapshot();
    let location = crate::opencode::session_location_at(app, &endpoint, session);
    let Ok(Ok(Some(directory))) = tokio::time::timeout_at(deadline, location).await else { return false };
    let held = match owned(app, &directory, true).await {
        Some(true) => true,
        Some(false) => {
            let folder = crate::worktrees::ownership::resolve_standalone_checked(app, &directory, true).await;
            matches!(folder, Ok(Some(_)))
        }
        None => false,
    };
    held && app.native.current(&endpoint)
        && !app.session_being_deleted(session)
        && !app.session_placement_changed_since(revision, &[session.to_owned()])
}
/// One request of the developer tools about a session owned by an open workspace.
async fn session(app: Shared, body: Value) -> Response {
    const MODES: [&str; 4] = ["developer-probe", "developer-execute", "developer-restart", "developer-reconnect"];
    let mode = body["mode"].as_str().unwrap_or_default();
    let Some(id) = body["sessionID"].as_str().filter(|s| s.encode_utf16().count() <= 256 && MODES.contains(&mode))
    else {
        return invalid();
    };
    // The host can confirm the relaunch even before the session's project has been restored.
    let reconnect = if mode == "developer-reconnect" {
        match developer::restart::Reconnect::read(&app.automation_pins, &body).await {
            Ok(reconnect) => Some(reconnect),
            Err(response) => return response,
        }
    } else {
        None
    };
    let inspection = if mode == "developer-execute" && developer::selects_window(&body["command"]) {
        let Some(ticket) = app.automation_pins.begin(id, body["order"].as_str()) else {
            return developer::stale_inspection();
        };
        Some(ticket)
    } else {
        None
    };
    let not_owner = |message: &str| {
        if let Some(reconnect) = &reconnect {
            return reconnect.pending();
        }
        (Status::NOT_FOUND, Json(json!({ "error": message }))).into_response()
    };
    // The desktop window can be ready before the successor has discovered OpenCode.
    // Developer discovery treats an unavailable endpoint as a retry, not a proxy fault.
    let Some(record) = crate::opencode::probe_session_record(&app.native, id).await else {
        return not_owner("Session not found");
    };
    let location = &record["location"];
    let Some(directory) = location["directory"].as_str().filter(|_| location.get("workspaceID").is_none()) else {
        return not_owner("Session is not owned by this CodeNomad instance");
    };
    let ownership = owned(&app, directory, false);
    if crate::diagnostics::AUTOMATION_OWNERSHIP_PROBE.scope((), ownership).await != Some(true) {
        return not_owner("Session is not owned by this CodeNomad instance");
    }
    if let Some(reconnect) = reconnect {
        return reconnect.inspect(&app.automation_pins, id, &body).await;
    }
    if mode == "developer-restart" {
        return developer::restart::dispatch(&app.automation_pins, id, &body).await;
    }
    developer::handle(&app.automation_pins, id, mode, &body, inspection).await
}

async fn owned(app: &Shared, directory: &str, strict: bool) -> Option<bool> {
    use crate::worktrees::ownership::resolve_checked;

    let workspaces = app.inner.lock().unwrap().workspaces.clone();
    if strict {
        if !crate::fs_util::paths::workspace_absolute(directory) {
            return None;
        }
        let anchors: Vec<&std::path::Path> = workspaces.iter().map(|w| w.path.as_path()).collect();
        // Match memory's exact-root fast path before consulting any checkout inventory.
        if crate::fs_util::paths::admits_for_any(&app.scope, &anchors, directory)
            && let Ok(path) = crate::bench::checked_fixture_path(std::path::Path::new(directory))
            && let Ok(root) = crate::fs_util::paths::canonicalize(path)
            && (app.scope.as_os_str().is_empty() || crate::fs_util::paths::under(&app.scope, &root))
            && workspaces.iter().any(|w| w.path == root && app.workspace(&w.id.to_string()).is_ok())
        {
            return Some(true);
        }
    }
    let mut unreadable = false;
    for w in &workspaces {
        match resolve_checked(app, w, directory, strict).await {
            Ok(Some(_)) if !strict || app.workspace(&w.id.to_string()).is_ok() => return Some(true),
            // Operations can admit a missing subfolder via its parent. A strict miss alone
            // cannot exclude that backend; the operation check can only veto a refusal.
            Ok(None) if strict && !unreadable => {
                unreadable = !matches!(resolve_checked(app, w, directory, false).await, Ok(None));
            }
            Ok(None) => {}
            Ok(Some(_)) | Err(()) => unreadable = true,
        }
    }
    if strict && !app.inner.lock().unwrap().workspaces.iter().map(|w| w.id).eq(workspaces.iter().map(|w| w.id)) {
        return None;
    }
    (!unreadable).then_some(false)
}
