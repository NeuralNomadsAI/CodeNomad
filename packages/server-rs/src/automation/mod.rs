//! The loopback bridge the bundled OpenCode plugins call (`routes/automation-plugin.ts`): its
//! registration, token, session ownership and the desktop host's browser and window requests.
//! Memory operations and Missions modes are answered by their domains.
pub mod actions;
pub(crate) mod browser;
mod developer;
pub(crate) use crate::diagnostics;
#[cfg(test)]
mod ownership_tests;
mod registry;

pub use developer::Pins;
pub(crate) use developer::tools::{Selections, call as tool_call, definitions as tool_definitions};

pub fn developer_routes() -> Router<Shared> {
    developer::channel::routes()
}
pub use registry::Record;

use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use axum::{
    Json, Router,
    extract::{Request, State},
    http::{HeaderMap, StatusCode as Status},
    middleware::from_fn,
    response::{IntoResponse, Response},
    routing::post,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::{Value, json};
use subtle::ConstantTimeEq;
use tokio_util::sync::CancellationToken;

use crate::{Shared, host::native_parent, shared::fastify};

pub const PATH: &str = "/api/opencode-plugin/automation";
const LIMIT: usize = 512 * 1024;
const NATIVE: Duration = native_parent::DEFAULT_DEADLINE;
static PUBLISHED: AtomicBool = AtomicBool::new(false);

/// 32 random bytes, base64url (`createAutomationBridgeRegistration`).
pub fn new_token() -> Option<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).ok()?;
    Some(URL_SAFE_NO_PAD.encode(bytes))
}

/// Whether a preview can be driven: conversations then get its guide, from the plugin or from this server.
pub fn preview_available(app: &crate::App) -> bool {
    crate::config::native_parent() || crate::config::desktop_daemon() || app.automation_pins.window_seen()
}

/// The Missions and memory plugins are provisioned only once the bridge is advertised.
pub fn published() -> bool {
    PUBLISHED.load(Ordering::Relaxed)
}

pub fn alone() -> bool {
    crate::config::automation_bridges().is_none_or(|dir| registry::alone(&dir))
}

/// Binds the private IPv4 loopback listener and writes its registration before the plugins are
/// provisioned, as `publishAutomationBridge` does; returns the server task and registration
/// record so shutdown removes the registration only after all listeners finish draining.
pub async fn publish(
    app: &Shared,
    stop: CancellationToken,
) -> Option<(tokio::task::JoinHandle<std::io::Result<()>>, Record)> {
    let token = app.bridge_token.clone()?;
    let opened = async {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
        let url = format!("http://127.0.0.1:{}{PATH}", listener.local_addr()?.port());
        let dir = crate::config::automation_bridges().ok_or_else(|| std::io::Error::other("No home directory"))?;
        if !crate::bench::private_registry(&dir) {
            return Err(std::io::Error::other("Fixture bridge registry outside the private home"));
        }
        Ok::<_, std::io::Error>((listener, registry::publish(&dir, &url, &token)?))
    };
    let (listener, record) = match opened.await {
        Ok(opened) => opened,
        Err(e) => {
            eprintln!("Failed to publish the local automation bridge; Missions are unavailable: {e}");
            return None;
        }
    };
    PUBLISHED.store(true, Ordering::Relaxed);
    let router =
        Router::new().route(PATH, post(handle)).layer(from_fn(crate::panic_guard::catch)).with_state(app.clone());
    Some((tokio::spawn(async move { crate::shared::serve_local(listener, router, stop, || {}).await }), record))
}

fn refuse(status: Status, message: &str) -> Response {
    crate::error(status, message).into_response()
}
fn invalid() -> Response {
    refuse(Status::BAD_REQUEST, "Invalid automation bridge request")
}
fn result(value: Value) -> Response {
    Json(json!({ "result": value })).into_response()
}

/// The private token, and no browser-origin, cookie or forwarding header.
fn authorized(app: &Shared, headers: &HeaderMap) -> bool {
    let Some(secret) = app.bridge_token.as_deref() else { return false };
    let got = headers.get("x-codenomad-automation-token").map_or(&[][..], |v| v.as_bytes());
    got.len() == secret.len() && bool::from(secret.as_bytes().ct_eq(got)) && !browser_or_forwarded(headers)
}

/// A browser always sends `sec-fetch-site`; Node's `fetch` sends `sec-fetch-mode` too, so only the former marks a browser.
pub(crate) fn browser_or_forwarded(headers: &HeaderMap) -> bool {
    headers.keys().any(|k| {
        matches!(k.as_str(), "origin" | "referer" | "cookie" | "forwarded" | "x-forwarded-for" | "sec-fetch-site")
    })
}

pub(crate) async fn handle(State(app): State<Shared>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    if !authorized(&app, &parts.headers) {
        // The reference's session guard answers before its route sees the request.
        return refuse(Status::UNAUTHORIZED, "Unauthorized");
    }
    let Ok(bytes) = axum::body::to_bytes(body, LIMIT).await else {
        return fastify::error(Status::PAYLOAD_TOO_LARGE, "FST_ERR_CTP_BODY_TOO_LARGE", "Request body is too large")
            .into_response();
    };
    let body = match fastify::body(&parts.headers, &bytes) {
        Ok(Some(fastify::Body::Json(value))) => value,
        Ok(_) => return invalid(),
        Err(refusal) => return refusal.into_response(),
    };
    match body["mode"].as_str().unwrap_or_default() {
        mode @ ("memory-probe" | "quota-probe" | "direct-probe") => {
            let Some(id) = body["sessionID"].as_str() else { return invalid() };
            let memory = mode == "memory-probe";
            let limit = if memory || mode == "direct-probe" { 200 } else { 256 };
            if !crate::opencode::valid_id(id) || id.len() > limit {
                return invalid();
            }
            // Only a plugin that sends `folders` ranks an open project above a folder; an older one would report a
            // conflict between the two.
            let claim = probe_owner(&app, id).await.map(|claim| match claim {
                Claim::Folder if body["folders"] != true => Claim::Nobody,
                claim => claim,
            });
            match claim {
                Some(Claim::Project) => result(json!({"available":true})),
                // The plugin prefers a backend that has the project open over this one.
                Some(Claim::Folder) => result(json!({"available":true,"open":false})),
                Some(Claim::Nobody) if memory => (
                    Status::BAD_REQUEST,
                    Json(json!({"code":"invalid","error":"Memory operation failed: invalid","owned":false})),
                )
                    .into_response(),
                Some(Claim::Nobody) => (
                    Status::NOT_FOUND,
                    Json(json!({"error":"Session is not owned by this CodeNomad instance","owned":false})),
                )
                    .into_response(),
                None => (Status::SERVICE_UNAVAILABLE, Json(json!({"code":"unreadable"}))).into_response(),
            }
        }
        mode @ ("memory-input" | "memory-context") => match body["sessionID"].as_str() {
            Some(session) => {
                crate::memory::bridge(&app, mode, session, body.get("command").cloned()).await.into_response()
            }
            None => invalid(),
        },
        mode @ ("direct-publish" | "direct-read") => match body["sessionID"].as_str() {
            Some(session) => {
                crate::direct::bridge(&app, mode, session, body.get("command").cloned()).await.into_response()
            }
            None => invalid(),
        },
        _ => session(app, body).await,
    }
}

/// What this backend can answer for a session.
enum Claim {
    /// One of its open projects owns it.
    Project,
    /// No open project does, but its folder is within the server's authorized root.
    Folder,
    Nobody,
}

/// What a `direct-probe` answers, for a tool this server gives itself.
pub(crate) async fn reaches(app: &Shared, session: &str) -> bool {
    matches!(probe_owner(app, session).await, Some(Claim::Project | Claim::Folder))
}

/// Only a verified absence can exclude this backend when another backend claims the session.
async fn probe_owner(app: &Shared, id: &str) -> Option<Claim> {
    // Attach and location read end before the plugin's shortest probe timeout (5 s).
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    // A probe never starts OpenCode: with none running, no conversation is at work here.
    let Some(endpoint) = app.native.attach_running(deadline).await.ok()? else { return Some(Claim::Nobody) };
    let revision = app.session_placement_snapshot();
    let location = crate::opencode::session_location_at(app, &endpoint, id);
    let claim = match tokio::time::timeout_at(deadline, location).await.ok()? {
        Ok(Some(directory)) => {
            if owned(app, &directory, true).await? {
                Claim::Project
            } else {
                let folder = crate::worktrees::ownership::resolve_standalone_checked(app, &directory, true).await;
                if folder.ok()?.is_some() { Claim::Folder } else { Claim::Nobody }
            }
        }
        // session_location_at verifies the native SessionNotFoundError and its session ID.
        Ok(None) | Err((Status::NOT_FOUND, _)) => Claim::Nobody,
        Err(_) => return None,
    };
    (app.native.current(&endpoint)
        && !app.session_being_deleted(id)
        && !app.session_placement_changed_since(revision, &[id.to_owned()]))
    .then_some(claim)
}

/// Modes of one OpenCode session owned by an open workspace.
async fn session(app: Shared, body: Value) -> Response {
    const MODES: [&str; 8] = [
        "developer-probe",
        "developer-execute",
        "developer-restart",
        "developer-reconnect",
        "browser-claim",
        "browser-probe",
        "browser-execute",
        "quota-retry",
    ];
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
    if mode.starts_with("browser-") {
        return browser::handle(&app, mode, id, &body).await;
    }
    let not_owner = |message: &str| {
        if let Some(reconnect) = &reconnect {
            return reconnect.pending();
        }
        (Status::NOT_FOUND, Json(json!({ "error": message }))).into_response()
    };
    // The desktop window can be ready before the successor has discovered OpenCode.
    // Developer discovery treats an unavailable endpoint as a retry, not a proxy fault.
    let developer = mode.starts_with("developer-");
    let record = if developer {
        let Some(record) = crate::opencode::probe_session_record(&app.native, id).await else {
            return not_owner("Session not found");
        };
        record
    } else {
        match crate::opencode::session_record(&app, id).await {
            Ok(record) => record,
            Err(_) => return not_owner("Session not found"),
        }
    };
    let location = &record["location"];
    let Some(directory) = location["directory"].as_str().filter(|_| location.get("workspaceID").is_none()) else {
        return not_owner("Session is not owned by this CodeNomad instance");
    };
    let ownership = owned(&app, directory, false);
    let ownership = if developer {
        crate::diagnostics::AUTOMATION_OWNERSHIP_PROBE.scope((), ownership).await
    } else {
        ownership.await
    };
    // A quota pause is settled without an open project too.
    let folder_only = mode == "quota-retry"
        && ownership == Some(false)
        && crate::worktrees::ownership::resolve_session_directory(&app, directory).await.is_some();
    if ownership != Some(true) && !folder_only {
        return not_owner("Session is not owned by this CodeNomad instance");
    }
    if mode == "quota-retry" {
        return crate::provider_usage::quota_recovery::handle_retry(&app, id, &record, &body).await;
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

#[cfg(test)]
mod tests {
    use axum::http::{HeaderMap, HeaderValue};

    fn headers(names: &[&'static str]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for name in names {
            map.insert(*name, HeaderValue::from_static("x"));
        }
        map
    }

    #[test]
    fn node_and_bun_fetch_reach_the_bridge_and_browsers_do_not() {
        // Node's fetch (undici) always sends `sec-fetch-mode`; Bun's sends none.
        assert!(!super::browser_or_forwarded(&headers(&["sec-fetch-mode", "accept-language"])));
        assert!(!super::browser_or_forwarded(&headers(&[])));
        for browser in ["sec-fetch-site", "origin", "referer", "cookie", "forwarded", "x-forwarded-for"] {
            assert!(super::browser_or_forwarded(&headers(&["sec-fetch-mode", browser])), "{browser}");
        }
    }
}
