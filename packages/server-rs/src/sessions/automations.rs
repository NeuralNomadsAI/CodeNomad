//! Session-scoped `/automation` read and mutation routes:
//! - `GET /api/workspaces/{id}/sessions/{session}/automations`
//! - `POST /api/workspaces/{id}/sessions/{session}/automations/{automation}/pause`
//! - `POST /api/workspaces/{id}/sessions/{session}/automations/{automation}/resume`
//! - `POST /api/workspaces/{id}/sessions/{session}/automations/{automation}/run`
//! - `DELETE /api/workspaces/{id}/sessions/{session}/automations/{automation}`
//! Mirrors `packages/server/src/server/routes/session-automations.ts` and
//! `packages/server/src/opencode/automation-contract.ts`.

use std::{collections::HashMap, sync::Arc, time::Duration};

use axum::{
    Extension, Json,
    extract::{Path, State},
    http::{Method, StatusCode as Status, header::CACHE_CONTROL},
    response::{IntoResponse, Response},
};
use serde_json::{Map, Value, json};
use tokio::time::{Instant, timeout_at};

use crate::{
    App, Shared, Workspace,
    auth::Principal,
    error, fs_util,
    fs_util::node_path::Style,
    opencode::{self, Endpoint},
    worktrees::ownership,
};

const READ_TIMEOUT: Duration = Duration::from_secs(8);
const MUTATION_TIMEOUT: Duration = Duration::from_secs(10);
const RUN_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const MAX_NAME_CHARS: usize = 1024;
const MAX_TEXT_CHARS: usize = 64 * 1024;
const MAX_TZ_CHARS: usize = 128;

fn valid_session_id(id: &str) -> bool {
    (4..=512).contains(&id.len())
        && id.starts_with("ses")
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn valid_automation_id(id: &str) -> bool {
    id.strip_prefix("aut_").is_some_and(|rest| {
        (1..=256).contains(&rest.len()) && rest.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    })
}

fn trim_chars(text: &str, limit: usize) -> String {
    let mut chars = text.chars();
    let head: String = chars.by_ref().take(limit).collect();
    if chars.next().is_some() { format!("{head}…") } else { head }
}

fn epoch_millis(value: Option<&Value>) -> Option<f64> {
    let value = value?;
    if let Some(n) = value.as_f64() {
        return n.is_finite().then_some(n);
    }
    let s = value.as_str().filter(|s| !s.is_empty())?;
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(s) {
        return Some(dt.timestamp_millis() as f64);
    }
    None
}

struct Projected {
    automation: Value,
    session_id: Option<String>,
    project_id: String,
    directory: String,
}

fn project_automation(raw: &Value) -> Option<Projected> {
    let id = raw["id"].as_str().filter(|id| valid_automation_id(id))?;
    let name = raw["name"].as_str()?;
    let project_id = raw["projectID"].as_str().filter(|s| !s.is_empty())?;
    let directory = raw["directory"].as_str().filter(|s| !s.is_empty())?;
    let session_id = match raw.get("sessionID") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.clone()),
        _ => return None,
    };
    let status = raw["status"].as_str().filter(|s| matches!(*s, "active" | "paused" | "done"))?;
    let tz = raw["tz"].as_str()?;
    let run_count = raw["runCount"].as_u64()?;
    let created_at = epoch_millis(raw.get("time").and_then(|t| t.get("created")))?;
    let updated_at = epoch_millis(raw.get("time").and_then(|t| t.get("updated")))?;

    let trig = &raw["trigger"];
    let trigger = match trig["type"].as_str()? {
        "at" => {
            let at = trig["at"].as_str()?;
            let mut obj = Map::new();
            obj.insert("type".into(), json!("at"));
            obj.insert("at".into(), json!(trim_chars(at, 256)));
            if let Some(t) = trig["tz"].as_str().filter(|s| !s.is_empty()) {
                obj.insert("tz".into(), json!(trim_chars(t, MAX_TZ_CHARS)));
            }
            Value::Object(obj)
        }
        "every" => {
            let every = trig["every"].as_str()?;
            let mut obj = Map::new();
            obj.insert("type".into(), json!("every"));
            obj.insert("every".into(), json!(trim_chars(every, 256)));
            if let Some(t) = trig["tz"].as_str().filter(|s| !s.is_empty()) {
                obj.insert("tz".into(), json!(trim_chars(t, MAX_TZ_CHARS)));
            }
            Value::Object(obj)
        }
        "cron" => {
            let cron = trig["cron"].as_str()?;
            let mut obj = Map::new();
            obj.insert("type".into(), json!("cron"));
            obj.insert("cron".into(), json!(trim_chars(cron, 256)));
            if let Some(t) = trig["tz"].as_str().filter(|s| !s.is_empty()) {
                obj.insert("tz".into(), json!(trim_chars(t, MAX_TZ_CHARS)));
            }
            Value::Object(obj)
        }
        "event" => {
            let server = trig["server"].as_str()?;
            let event = trig["event"].as_str()?;
            json!({
                "type": "event",
                "server": trim_chars(server, 256),
                "event": trim_chars(event, 256),
            })
        }
        _ => return None,
    };

    let act = &raw["action"];
    let action = match act["type"].as_str()? {
        "prompt" => {
            let prompt = act["prompt"].as_str()?;
            let mut obj = Map::new();
            obj.insert("type".into(), json!("prompt"));
            obj.insert("prompt".into(), json!(trim_chars(prompt, MAX_TEXT_CHARS)));
            if let Some(to) = act.get("to").and_then(Value::as_object) {
                let mut target = Map::new();
                if let Some(ses) = to.get("session").and_then(Value::as_str) {
                    target.insert("session".into(), json!(trim_chars(ses, 512)));
                }
                if let Some(sub) = to.get("subagent").and_then(Value::as_str) {
                    target.insert("subagent".into(), json!(trim_chars(sub, 256)));
                }
                if !target.is_empty() {
                    obj.insert("target".into(), Value::Object(target));
                }
            }
            Value::Object(obj)
        }
        "code" => {
            let code = act["code"].as_str()?;
            json!({ "type": "code", "code": trim_chars(code, MAX_TEXT_CHARS) })
        }
        "shell" => {
            let command = act["command"].as_str()?;
            json!({ "type": "shell", "command": trim_chars(command, MAX_TEXT_CHARS) })
        }
        _ => return None,
    };

    let mut out = Map::new();
    out.insert("id".into(), json!(id));
    out.insert("name".into(), json!(trim_chars(name, MAX_NAME_CHARS)));
    out.insert("status".into(), json!(status));
    out.insert("trigger".into(), trigger);
    out.insert("tz".into(), json!(trim_chars(tz, MAX_TZ_CHARS)));
    out.insert("action".into(), action);
    out.insert("runCount".into(), json!(run_count));
    if let Some(v) = epoch_millis(raw.get("nextDueAt")) {
        out.insert("nextDueAt".into(), json!(v));
    }
    if let Some(v) = epoch_millis(raw.get("lastRunAt")) {
        out.insert("lastRunAt".into(), json!(v));
    }
    if let Some(outcome) = raw["lastOutcome"]
        .as_str()
        .filter(|s| matches!(*s, "fired" | "late" | "skipped" | "disabled" | "failed" | "expired"))
    {
        out.insert("lastOutcome".into(), json!(outcome));
    }
    if let Some(last_output) = raw["lastOutput"].as_str() {
        out.insert("lastOutput".into(), json!(trim_chars(last_output, MAX_TEXT_CHARS)));
    }
    if let Some(v) = epoch_millis(raw.get("expires")) {
        out.insert("expires".into(), json!(v));
    }
    if raw["running"].as_bool() == Some(true) {
        out.insert("running".into(), json!(true));
    }
    if let Some(state) = raw.get("state").filter(|v| !v.is_null())
        && let Ok(encoded) = serde_json::to_string_pretty(state)
    {
        out.insert("stateJson".into(), json!(trim_chars(&encoded, MAX_TEXT_CHARS)));
    }
    out.insert("createdAt".into(), json!(created_at));
    out.insert("updatedAt".into(), json!(updated_at));

    Some(Projected {
        automation: Value::Object(out),
        session_id,
        project_id: project_id.to_owned(),
        directory: directory.to_owned(),
    })
}

fn no_store(mut response: Response) -> Response {
    response.headers_mut().insert(CACHE_CONTROL, "no-store".parse().unwrap());
    response
}

fn session_directory(session: &Value) -> Option<&str> {
    if session["location"].get("workspaceID").is_some() {
        return None;
    }
    session["location"]["directory"]
        .as_str()
        .or_else(|| session["directory"].as_str())
        .filter(|dir| fs_util::paths::workspace_absolute(dir))
}

fn same_directory(left: &str, right: &str) -> bool {
    same_directory_for(Style::host(), left, right)
}

fn same_directory_for(style: Style, left: &str, right: &str) -> bool {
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

async fn owned_location(app: &App, workspace: &Workspace, dir: &str) -> bool {
    if !fs_util::paths::admits_for(&app.scope, &workspace.path, dir) {
        return false;
    }
    ownership::resolve(app, workspace, dir).await.is_some()
}

struct OwnedSession {
    workspace: Workspace,
    endpoint: Arc<Endpoint>,
    project_id: String,
    directory: String,
}

enum ResolveOutcome {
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

fn is_current(app: &App, wid: &str, owned: &OwnedSession) -> bool {
    app.native.endpoint().is_some_and(|ep| Arc::ptr_eq(&ep, &owned.endpoint))
        && app.workspace(wid).is_ok_and(|w| {
            w.id == owned.workspace.id
                && w.path == owned.workspace.path
                && w.location == owned.workspace.location
                && w.created_at == owned.workspace.created_at
        })
}

enum RevalidateOutcome {
    Ok,
    Forbidden,
    Unavailable,
}

async fn revalidate_owned_session(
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

async fn resolve_owned_session(app: &Shared, wid: &str, session_id: &str, deadline: Instant) -> ResolveOutcome {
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

async fn read_bounded(mut response: reqwest::Response, limit: usize) -> Result<Vec<u8>, ()> {
    if response.content_length().is_some_and(|len| len > limit as u64) {
        return Err(());
    }
    let mut out = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| ())? {
        if out.len().saturating_add(chunk.len()) > limit {
            return Err(());
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

async fn automation_request(
    app: &App,
    endpoint: &Endpoint,
    method: Method,
    path: &str,
    directory: &str,
    query: &[(&str, &str)],
    deadline: Instant,
) -> Result<(Status, Option<Value>), ()> {
    let mut url = endpoint.url.join(path).map_err(|_| ())?;
    {
        let mut pairs = url.query_pairs_mut();
        pairs.append_pair("directory", directory);
        for (k, v) in query {
            pairs.append_pair(k, v);
        }
    }
    let encoded_dir = percent_encoding::utf8_percent_encode(directory, percent_encoding::NON_ALPHANUMERIC).to_string();
    let req = app
        .native
        .client
        .request(method, url)
        .basic_auth("opencode", Some(&endpoint.password))
        .header("x-opencode-directory", encoded_dir);
    let response = timeout_at(deadline, req.send()).await.map_err(|_| ())?.map_err(|_| ())?;
    let status = response.status();
    let bytes =
        timeout_at(deadline, read_bounded(response, MAX_RESPONSE_BYTES)).await.map_err(|_| ())?.map_err(|_| ())?;
    let parsed = if bytes.is_empty() { None } else { serde_json::from_slice::<Value>(&bytes).ok() };
    Ok((status, parsed))
}

fn upstream_error_message(body: Option<&Value>) -> Option<String> {
    let body = body?;
    body["message"]
        .as_str()
        .or_else(|| body["error"].as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

pub(crate) async fn list(
    State(app): State<Shared>,
    Path((wid, session_id)): Path<(String, String)>,
    Extension(p): Extension<Principal>,
) -> Response {
    if p.live().is_err() {
        return no_store(crate::auth::unauthorized().into_response());
    }
    if !valid_session_id(&session_id) {
        return no_store(error(Status::BAD_REQUEST, "Invalid session ID").into_response());
    }
    let deadline = Instant::now() + READ_TIMEOUT;
    let owned = match resolve_owned_session(&app, &wid, &session_id, deadline).await {
        ResolveOutcome::Ok(owned) => owned,
        ResolveOutcome::NotFound => return no_store(error(Status::NOT_FOUND, "Session not found").into_response()),
        ResolveOutcome::Forbidden => {
            return no_store(error(Status::FORBIDDEN, "Session does not belong to workspace").into_response());
        }
        ResolveOutcome::Unavailable => {
            return no_store(Json(json!({ "status": "unavailable" })).into_response());
        }
    };

    let Ok((status, body)) = automation_request(
        &app,
        &owned.endpoint,
        Method::GET,
        "/api/experimental/automation",
        &owned.directory,
        &[("sessionID", session_id.as_str())],
        deadline,
    )
    .await
    else {
        return no_store(Json(json!({ "status": "unavailable" })).into_response());
    };

    if status == Status::NOT_FOUND || status == Status::METHOD_NOT_ALLOWED || status == Status::NOT_IMPLEMENTED {
        return no_store(Json(json!({ "status": "unsupported" })).into_response());
    }
    if !status.is_success() {
        return no_store(Json(json!({ "status": "unavailable" })).into_response());
    }
    let Some(rows) = body.as_ref().and_then(|v| v["data"].as_array()) else {
        return no_store(Json(json!({ "status": "unavailable" })).into_response());
    };

    let mut automations = Vec::new();
    let mut owned_dirs: HashMap<String, bool> = HashMap::new();
    for raw in rows {
        let Some(projected) = project_automation(raw) else {
            continue;
        };
        if projected.session_id.as_deref() != Some(session_id.as_str()) {
            continue;
        }
        if projected.project_id != owned.project_id {
            continue;
        }
        let allowed = if same_directory(&projected.directory, &owned.directory) {
            true
        } else if let Some(&cached) = owned_dirs.get(&projected.directory) {
            cached
        } else {
            let ok = timeout_at(deadline, owned_location(&app, &owned.workspace, &projected.directory))
                .await
                .unwrap_or(false);
            owned_dirs.insert(projected.directory.clone(), ok);
            ok
        };
        if allowed {
            automations.push(projected.automation);
        }
    }

    match revalidate_owned_session(&app, &wid, &session_id, &owned, deadline).await {
        RevalidateOutcome::Ok => {
            let mut payload = json!({ "status": "ok", "automations": automations });
            if app.native.capabilities().automation_run {
                payload["canRunNow"] = json!(true);
            }
            no_store(Json(payload).into_response())
        }
        RevalidateOutcome::Forbidden => {
            no_store(error(Status::FORBIDDEN, "Session does not belong to workspace").into_response())
        }
        RevalidateOutcome::Unavailable => no_store(Json(json!({ "status": "unavailable" })).into_response()),
    }
}

#[derive(Clone, Copy)]
enum Action {
    Pause,
    Resume,
    Run,
    Delete,
}

async fn mutate(app: Shared, wid: String, session_id: String, automation_id: String, action: Action) -> Response {
    if !valid_session_id(&session_id) || !valid_automation_id(&automation_id) {
        return no_store(
            (Status::BAD_REQUEST, Json(json!({ "status": "error", "error": "Invalid automation request" })))
                .into_response(),
        );
    }
    let deadline = Instant::now() + if matches!(action, Action::Run) { RUN_TIMEOUT } else { MUTATION_TIMEOUT };
    let owned = match resolve_owned_session(&app, &wid, &session_id, deadline).await {
        ResolveOutcome::Ok(owned) => owned,
        ResolveOutcome::NotFound => {
            return no_store(
                (Status::NOT_FOUND, Json(json!({ "status": "error", "error": "Session not found" }))).into_response(),
            );
        }
        ResolveOutcome::Forbidden => {
            return no_store(
                (
                    Status::FORBIDDEN,
                    Json(json!({ "status": "error", "error": "Session does not belong to workspace" })),
                )
                    .into_response(),
            );
        }
        ResolveOutcome::Unavailable => {
            return no_store(
                (
                    Status::SERVICE_UNAVAILABLE,
                    Json(json!({ "status": "error", "error": "OpenCode service unavailable" })),
                )
                    .into_response(),
            );
        }
    };

    let inspect_path = format!("/api/experimental/automation/{automation_id}");
    let Ok((inspect_status, inspect_body)) =
        automation_request(&app, &owned.endpoint, Method::GET, &inspect_path, &owned.directory, &[], deadline).await
    else {
        return no_store(
            (Status::BAD_GATEWAY, Json(json!({ "status": "error", "error": "Could not inspect the automation" })))
                .into_response(),
        );
    };
    if inspect_status == Status::NOT_FOUND {
        return no_store(
            (Status::NOT_FOUND, Json(json!({ "status": "error", "error": "Automation not found" }))).into_response(),
        );
    }
    if !inspect_status.is_success() {
        let upstream = upstream_error_message(inspect_body.as_ref());
        let payload = if let Some(msg) = upstream {
            json!({ "status": "error", "error": msg, "upstream": true })
        } else {
            json!({ "status": "error", "error": "Could not inspect the automation" })
        };
        return no_store((Status::BAD_GATEWAY, Json(payload)).into_response());
    }
    let project_target = |body: &Value| {
        let data = &body["data"];
        if data["id"] != automation_id {
            return None;
        }
        project_automation(data)
    };
    let Some(current) = inspect_body.as_ref().and_then(project_target) else {
        return no_store(
            (Status::BAD_GATEWAY, Json(json!({ "status": "error", "error": "Automation response was invalid" })))
                .into_response(),
        );
    };
    let dir_owned = same_directory(&current.directory, &owned.directory)
        || timeout_at(deadline, owned_location(&app, &owned.workspace, &current.directory)).await.unwrap_or(false);
    if current.session_id.as_deref() != Some(session_id.as_str())
        || current.project_id != owned.project_id
        || !dir_owned
    {
        return no_store(
            (Status::FORBIDDEN, Json(json!({ "status": "error", "error": "Automation does not belong to session" })))
                .into_response(),
        );
    }
    match revalidate_owned_session(&app, &wid, &session_id, &owned, deadline).await {
        RevalidateOutcome::Ok => {}
        RevalidateOutcome::Forbidden => {
            return no_store(
                (
                    Status::FORBIDDEN,
                    Json(json!({ "status": "error", "error": "Session does not belong to workspace" })),
                )
                    .into_response(),
            );
        }
        RevalidateOutcome::Unavailable => {
            return no_store(
                (Status::BAD_GATEWAY, Json(json!({ "status": "error", "error": "Could not update the automation" })))
                    .into_response(),
            );
        }
    }

    let (method, target_path) = match action {
        Action::Pause => (Method::POST, format!("/api/experimental/automation/{automation_id}/pause")),
        Action::Resume => (Method::POST, format!("/api/experimental/automation/{automation_id}/resume")),
        Action::Run => (Method::POST, format!("/api/experimental/automation/{automation_id}/run")),
        Action::Delete => (Method::DELETE, format!("/api/experimental/automation/{automation_id}")),
    };
    let Ok((status, body)) =
        automation_request(&app, &owned.endpoint, method, &target_path, &current.directory, &[], deadline).await
    else {
        return no_store(
            (Status::BAD_GATEWAY, Json(json!({ "status": "error", "error": "Could not update the automation" })))
                .into_response(),
        );
    };
    if status == Status::NOT_FOUND {
        return no_store(
            (Status::NOT_FOUND, Json(json!({ "status": "error", "error": "Automation not found" }))).into_response(),
        );
    }
    if !status.is_success() {
        let upstream = upstream_error_message(body.as_ref());
        let payload = if let Some(msg) = upstream {
            json!({ "status": "error", "error": msg, "upstream": true })
        } else {
            json!({ "status": "error", "error": "Could not update the automation" })
        };
        return no_store((Status::BAD_GATEWAY, Json(payload)).into_response());
    }
    if !is_current(&app, &wid, &owned) {
        return no_store(
            (Status::BAD_GATEWAY, Json(json!({ "status": "error", "error": "Could not update the automation" })))
                .into_response(),
        );
    }
    if matches!(action, Action::Delete) {
        return no_store(Json(json!({ "status": "ok" })).into_response());
    }
    if let Some(updated) = body.as_ref().and_then(project_target)
        && updated.session_id == current.session_id
        && updated.project_id == current.project_id
        && same_directory(&updated.directory, &current.directory)
    {
        return no_store(Json(json!({ "status": "ok", "automation": updated.automation })).into_response());
    }
    no_store(Json(json!({ "status": "ok" })).into_response())
}

pub(crate) async fn pause(
    State(app): State<Shared>,
    Path((wid, session_id, automation_id)): Path<(String, String, String)>,
    Extension(p): Extension<Principal>,
) -> Response {
    if p.live().is_err() {
        return no_store(crate::auth::unauthorized().into_response());
    }
    mutate(app, wid, session_id, automation_id, Action::Pause).await
}

pub(crate) async fn resume(
    State(app): State<Shared>,
    Path((wid, session_id, automation_id)): Path<(String, String, String)>,
    Extension(p): Extension<Principal>,
) -> Response {
    if p.live().is_err() {
        return no_store(crate::auth::unauthorized().into_response());
    }
    mutate(app, wid, session_id, automation_id, Action::Resume).await
}

pub(crate) async fn run(
    State(app): State<Shared>,
    Path((wid, session_id, automation_id)): Path<(String, String, String)>,
    Extension(p): Extension<Principal>,
) -> Response {
    if p.live().is_err() {
        return no_store(crate::auth::unauthorized().into_response());
    }
    mutate(app, wid, session_id, automation_id, Action::Run).await
}

pub(crate) async fn delete(
    State(app): State<Shared>,
    Path((wid, session_id, automation_id)): Path<(String, String, String)>,
    Extension(p): Extension<Principal>,
) -> Response {
    if p.live().is_err() {
        return no_store(crate::auth::unauthorized().into_response());
    }
    mutate(app, wid, session_id, automation_id, Action::Delete).await
}

const BULK_DELETE_TIMEOUT: Duration = Duration::from_secs(30);
const BULK_DELETE_CONCURRENCY: usize = 8;

pub(crate) async fn delete_done(
    State(app): State<Shared>,
    Path((wid, session_id)): Path<(String, String)>,
    Extension(p): Extension<Principal>,
) -> Response {
    if p.live().is_err() {
        return no_store(crate::auth::unauthorized().into_response());
    }
    if !valid_session_id(&session_id) {
        return no_store(
            (Status::BAD_REQUEST, Json(json!({ "status": "error", "error": "Invalid session ID" }))).into_response(),
        );
    }
    let deadline = Instant::now() + BULK_DELETE_TIMEOUT;
    let owned = match resolve_owned_session(&app, &wid, &session_id, deadline).await {
        ResolveOutcome::Ok(owned) => owned,
        ResolveOutcome::NotFound => {
            return no_store(
                (Status::NOT_FOUND, Json(json!({ "status": "error", "error": "Session not found" }))).into_response(),
            );
        }
        ResolveOutcome::Forbidden => {
            return no_store(
                (
                    Status::FORBIDDEN,
                    Json(json!({ "status": "error", "error": "Session does not belong to workspace" })),
                )
                    .into_response(),
            );
        }
        ResolveOutcome::Unavailable => {
            return no_store(
                (
                    Status::SERVICE_UNAVAILABLE,
                    Json(json!({ "status": "error", "error": "OpenCode service unavailable" })),
                )
                    .into_response(),
            );
        }
    };

    let Ok((status, body)) = automation_request(
        &app,
        &owned.endpoint,
        Method::GET,
        "/api/experimental/automation",
        &owned.directory,
        &[("sessionID", session_id.as_str())],
        deadline,
    )
    .await
    else {
        return no_store(
            (Status::BAD_GATEWAY, Json(json!({ "status": "error", "error": "Could not inspect automations" })))
                .into_response(),
        );
    };
    if status == Status::NOT_FOUND || status == Status::METHOD_NOT_ALLOWED || status == Status::NOT_IMPLEMENTED {
        return no_store(Json(json!({ "status": "ok", "deleted": 0, "failed": 0 })).into_response());
    }
    if !status.is_success() {
        return no_store(
            (Status::BAD_GATEWAY, Json(json!({ "status": "error", "error": "Could not inspect automations" })))
                .into_response(),
        );
    }
    let Some(rows) = body.as_ref().and_then(|v| v["data"].as_array()) else {
        return no_store(
            (Status::BAD_GATEWAY, Json(json!({ "status": "error", "error": "Automation response was invalid" })))
                .into_response(),
        );
    };

    let mut targets: Vec<(String, String)> = Vec::new();
    let mut owned_dirs: HashMap<String, bool> = HashMap::new();
    for raw in rows {
        let Some(projected) = project_automation(raw) else {
            continue;
        };
        if projected.automation["status"].as_str() != Some("done") {
            continue;
        }
        if projected.session_id.as_deref() != Some(session_id.as_str()) || projected.project_id != owned.project_id {
            continue;
        }
        let allowed = if same_directory(&projected.directory, &owned.directory) {
            true
        } else if let Some(&cached) = owned_dirs.get(&projected.directory) {
            cached
        } else {
            let ok = timeout_at(deadline, owned_location(&app, &owned.workspace, &projected.directory))
                .await
                .unwrap_or(false);
            owned_dirs.insert(projected.directory.clone(), ok);
            ok
        };
        if allowed && let Some(id) = projected.automation["id"].as_str() {
            targets.push((id.to_owned(), projected.directory));
        }
    }

    match revalidate_owned_session(&app, &wid, &session_id, &owned, deadline).await {
        RevalidateOutcome::Ok => {}
        RevalidateOutcome::Forbidden => {
            return no_store(
                (
                    Status::FORBIDDEN,
                    Json(json!({ "status": "error", "error": "Session does not belong to workspace" })),
                )
                    .into_response(),
            );
        }
        RevalidateOutcome::Unavailable => {
            return no_store(
                (Status::BAD_GATEWAY, Json(json!({ "status": "error", "error": "Could not update the automation" })))
                    .into_response(),
            );
        }
    }

    let mut deleted: usize = 0;
    let mut failed: usize = 0;
    for chunk in targets.chunks(BULK_DELETE_CONCURRENCY) {
        if !is_current(&app, &wid, &owned) || p.live().is_err() {
            failed += targets.len().saturating_sub(deleted + failed);
            break;
        }
        let mut set = tokio::task::JoinSet::new();
        for (id, dir) in chunk {
            let app = app.clone();
            let endpoint = owned.endpoint.clone();
            let path = format!("/api/experimental/automation/{id}");
            let dir = dir.clone();
            set.spawn(async move {
                matches!(
                    automation_request(&app, &endpoint, Method::DELETE, &path, &dir, &[], deadline).await,
                    Ok((st, _)) if st.is_success() || st == Status::NOT_FOUND
                )
            });
        }
        while let Some(res) = set.join_next().await {
            if matches!(res, Ok(true)) {
                deleted += 1;
            } else {
                failed += 1;
            }
        }
    }
    if !is_current(&app, &wid, &owned) {
        return no_store(
            (Status::BAD_GATEWAY, Json(json!({ "status": "error", "error": "Could not update the automation" })))
                .into_response(),
        );
    }
    no_store(Json(json!({ "status": "ok", "deleted": deleted, "failed": failed })).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_directory_preserves_literal_backslashes_on_posix() {
        assert!(same_directory_for(Style::Posix, r"/tmp/projet\src", r"/tmp/projet\src/"));
        assert!(!same_directory_for(Style::Posix, "/tmp/projet/src", r"/tmp/projet\src"));
    }

    #[test]
    fn same_directory_accepts_mixed_separators_on_windows() {
        assert!(same_directory_for(Style::Win32, "C:/projet/src/", r"c:\projet\src"));
        assert!(!same_directory_for(Style::Win32, "C:/projet/src", r"C:\projet\other"));
    }

    #[test]
    fn projects_automation_and_strips_internal_fields() {
        let raw = json!({
            "id": "aut_watch_1",
            "name": "Veille Rune Android",
            "projectID": "proj_1",
            "directory": "D:\\CodeNomad",
            "sessionID": "ses_abc",
            "status": "active",
            "trigger": { "type": "every", "every": "15 minutes", "tz": "Europe/Paris" },
            "tz": "Europe/Paris",
            "action": { "type": "prompt", "prompt": "Check", "to": { "session": "ses_abc" } },
            "runCount": 36,
            "nextDueAt": "2026-11-28T21:38:00.000Z",
            "lastRunAt": 1700000000000i64,
            "lastOutcome": "fired",
            "time": { "created": 1700000000000i64, "updated": 1700000005000i64 },
            "secret": "drop-me"
        });
        let projected = project_automation(&raw).expect("valid automation");
        assert_eq!(projected.session_id.as_deref(), Some("ses_abc"));
        assert_eq!(projected.automation["id"], "aut_watch_1");
        assert_eq!(projected.automation["runCount"], 36);
        assert!(projected.automation["nextDueAt"].as_f64().is_some());
        assert!(projected.automation.get("secret").is_none());
    }

    #[tokio::test]
    async fn list_revalidates_session_toctou_and_fails_closed_on_move_or_carrier_change() {
        use axum::{Router, extract::State as AxState, routing::get};
        use std::sync::Mutex;

        struct FakeAuto {
            session_calls: usize,
            second_directory: Option<String>,
            second_carrier: bool,
            remove_workspace_on_list: bool,
            wid: uuid::Uuid,
            app_slot: Option<Arc<App>>,
        }

        let dir = dunce::canonicalize(crate::shared::test_dir("automations-toctou-1821")).unwrap();
        let dir_str = dir.to_string_lossy().into_owned();
        let foreign = dunce::canonicalize(crate::shared::test_dir("automations-foreign-1821")).unwrap();
        let foreign_str = foreign.to_string_lossy().into_owned();

        let run_case = |second_directory: Option<String>, second_carrier: bool, remove_workspace_on_list: bool| {
            let dir = dir.clone();
            let dir_str = dir_str.clone();
            async move {
                let wid = uuid::Uuid::new_v4();
                let st = Arc::new(Mutex::new(FakeAuto {
                    session_calls: 0,
                    second_directory,
                    second_carrier,
                    remove_workspace_on_list,
                    wid,
                    app_slot: None,
                }));
                let d_ses = dir_str.clone();
                let d_list = dir_str.clone();
                let router = Router::new()
                    .route(
                        "/api/session/{id}",
                        get(move |AxState(st): AxState<Arc<Mutex<FakeAuto>>>| {
                            let d = d_ses.clone();
                            async move {
                                let mut g = st.lock().unwrap();
                                g.session_calls += 1;
                                let is_second = g.session_calls >= 2;
                                let loc = if is_second { g.second_directory.clone().unwrap_or(d) } else { d };
                                let title = if is_second && g.second_carrier {
                                    "Mission schedule carrier"
                                } else {
                                    "Ordinary session"
                                };
                                Json(json!({
                                    "data": {
                                        "id": "ses_a",
                                        "projectID": "proj_1",
                                        "title": title,
                                        "location": { "directory": loc }
                                    }
                                }))
                            }
                        }),
                    )
                    .route(
                        "/api/experimental/automation",
                        get(move |AxState(st): AxState<Arc<Mutex<FakeAuto>>>| {
                            let d = d_list.clone();
                            async move {
                                {
                                    let g = st.lock().unwrap();
                                    if g.remove_workspace_on_list
                                        && let Some(app) = &g.app_slot
                                    {
                                        app.inner.lock().unwrap().workspaces.retain(|w| w.id != g.wid);
                                    }
                                }
                                let rows: Vec<Value> = (0..5)
                                    .map(|i| {
                                        json!({
                                            "id": format!("aut_{i}"),
                                            "name": format!("Check {i}"),
                                            "projectID": "proj_1",
                                            "directory": d,
                                            "sessionID": "ses_a",
                                            "status": "active",
                                            "trigger": { "type": "every", "every": "5 minutes" },
                                            "tz": "UTC",
                                            "action": { "type": "shell", "command": "echo hi" },
                                            "runCount": 1,
                                            "time": { "created": 1000, "updated": 1000 }
                                        })
                                    })
                                    .collect();
                                Json(json!({ "data": rows }))
                            }
                        }),
                    )
                    .with_state(st.clone());

                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                let addr = listener.local_addr().unwrap();
                tokio::spawn(async move {
                    axum::serve(listener, router).await.unwrap();
                });

                let auth = crate::auth::Auth::new(crate::auth::Settings {
                    username: "opencode".into(),
                    password: None,
                    file: None,
                    cookie: "cn".into(),
                    token: false,
                    skip: true,
                    managed_local: false,
                    idle: Duration::from_secs(60),
                    absolute: Duration::from_secs(60),
                })
                .unwrap();
                let (tx, _rx) = tokio::sync::mpsc::channel(1);
                let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
                    dir.join("config.yaml").to_str().unwrap(),
                ));
                let app = Arc::new(App::new(
                    auth,
                    0,
                    dir.clone(),
                    dir.clone(),
                    false,
                    settings,
                    Value::Null,
                    crate::opencode::Native::test_connection(addr),
                    std::path::PathBuf::new(),
                    None,
                    crate::files::watch::Watches::new(tx),
                ));
                app.inner.lock().unwrap().workspaces.push(Workspace {
                    id: wid,
                    request_id: None,
                    path: dir.clone(),
                    name: None,
                    status: "ready",
                    proxy_path: format!("/workspaces/{wid}/instance"),
                    binary_id: std::path::PathBuf::new(),
                    binary_label: String::new(),
                    created_at: String::new(),
                    updated_at: String::new(),
                    location: json!({ "directory": dir_str }),
                    temporary: None,
                });
                st.lock().unwrap().app_slot = Some(app.clone());

                let resp = list(
                    State(app),
                    Path((wid.to_string(), "ses_a".into())),
                    Extension(Principal(tokio_util::sync::CancellationToken::new())),
                )
                .await;
                let status = resp.status();
                let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024).await.unwrap();
                let body: Value = serde_json::from_slice(&bytes).unwrap();
                let calls = st.lock().unwrap().session_calls;
                (status, body, calls)
            }
        };

        // 1. Clean read succeeds after revalidation (2 session.get calls: initial + post-loop revalidate).
        let (status, body, calls) = run_case(None, false, false).await;
        assert_eq!(status, Status::OK);
        assert_eq!(body["status"], "ok");
        assert_eq!(body["automations"].as_array().unwrap().len(), 5);
        assert_eq!(calls, 2);

        // 2. Session moved to foreign directory mid-read fails closed as unavailable.
        let (status, body, _) = run_case(Some(foreign_str), false, false).await;
        assert_eq!(status, Status::OK);
        assert_eq!(body, json!({ "status": "unavailable" }));

        // 3. Session became a schedule carrier mid-read returns 403.
        let (status, _, _) = run_case(None, true, false).await;
        assert_eq!(status, Status::FORBIDDEN);

        // 4. Workspace closed mid-read fails closed as unavailable.
        let (status, body, _) = run_case(None, false, true).await;
        assert_eq!(status, Status::OK);
        assert_eq!(body, json!({ "status": "unavailable" }));
    }

    #[test]
    fn session_directory_rejects_foreign_workspace_id() {
        let path = if cfg!(windows) { r"C:\workspace\project" } else { "/workspace/project" };
        let local = json!({
            "id": "ses_local",
            "location": { "directory": path }
        });
        assert_eq!(session_directory(&local), Some(path));

        let foreign = json!({
            "id": "ses_foreign_ws",
            "location": { "directory": path, "workspaceID": "ws_other" }
        });
        assert_eq!(session_directory(&foreign), None);
    }

    #[tokio::test]
    async fn delete_done_removes_only_done_automations_for_target_session() {
        use axum::{
            Router,
            extract::{Path as AxPath, State as AxState},
            routing::{delete as ax_delete, get},
        };
        use std::sync::Mutex;

        let dir = dunce::canonicalize(crate::shared::test_dir("automations-delete-done")).unwrap();
        let dir_str = dir.to_string_lossy().into_owned();
        let wid = uuid::Uuid::new_v4();
        let deleted_ids: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let d_ses = dir_str.clone();
        let d_list = dir_str.clone();
        let del_state = Arc::clone(&deleted_ids);

        let router = Router::new()
            .route(
                "/api/session/{id}",
                get(move || {
                    let d = d_ses.clone();
                    async move {
                        Json(json!({
                            "data": {
                                "id": "ses_a",
                                "projectID": "proj_1",
                                "title": "Ordinary session",
                                "location": { "directory": d }
                            }
                        }))
                    }
                }),
            )
            .route(
                "/api/experimental/automation",
                get(move || {
                    let d = d_list.clone();
                    async move {
                        Json(json!({
                            "data": [
                                {
                                    "id": "aut_done_1",
                                    "name": "Done 1",
                                    "projectID": "proj_1",
                                    "directory": d,
                                    "sessionID": "ses_a",
                                    "status": "done",
                                    "trigger": { "type": "at", "at": "2026-12-01T10:00:00Z" },
                                    "tz": "UTC",
                                    "action": { "type": "shell", "command": "echo 1" },
                                    "runCount": 1,
                                    "time": { "created": 1000, "updated": 1000 }
                                },
                                {
                                    "id": "aut_done_2",
                                    "name": "Done 2",
                                    "projectID": "proj_1",
                                    "directory": d,
                                    "sessionID": "ses_a",
                                    "status": "done",
                                    "trigger": { "type": "at", "at": "2026-12-01T11:00:00Z" },
                                    "tz": "UTC",
                                    "action": { "type": "shell", "command": "echo 2" },
                                    "runCount": 1,
                                    "time": { "created": 1000, "updated": 1000 }
                                },
                                {
                                    "id": "aut_active",
                                    "name": "Still Active",
                                    "projectID": "proj_1",
                                    "directory": d,
                                    "sessionID": "ses_a",
                                    "status": "active",
                                    "trigger": { "type": "every", "every": "5 minutes" },
                                    "tz": "UTC",
                                    "action": { "type": "shell", "command": "echo active" },
                                    "runCount": 2,
                                    "time": { "created": 1000, "updated": 1000 }
                                },
                                {
                                    "id": "aut_other_ses",
                                    "name": "Other Session Done",
                                    "projectID": "proj_1",
                                    "directory": d,
                                    "sessionID": "ses_b",
                                    "status": "done",
                                    "trigger": { "type": "at", "at": "2026-12-01T12:00:00Z" },
                                    "tz": "UTC",
                                    "action": { "type": "shell", "command": "echo other" },
                                    "runCount": 1,
                                    "time": { "created": 1000, "updated": 1000 }
                                }
                            ]
                        }))
                    }
                }),
            )
            .route(
                "/api/experimental/automation/{id}",
                ax_delete(
                    move |AxPath(id): AxPath<String>, AxState(st): AxState<Arc<Mutex<Vec<String>>>>| async move {
                        st.lock().unwrap().push(id);
                        Json(json!({ "status": "ok" }))
                    },
                ),
            )
            .with_state(del_state);

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });

        let auth = crate::auth::Auth::new(crate::auth::Settings {
            username: "opencode".into(),
            password: None,
            file: None,
            cookie: "cn".into(),
            token: false,
            skip: true,
            managed_local: false,
            idle: Duration::from_secs(60),
            absolute: Duration::from_secs(60),
        })
        .unwrap();
        let (tx, _rx) = tokio::sync::mpsc::channel(1);
        let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
            dir.join("config.yaml").to_str().unwrap(),
        ));
        let app = Arc::new(App::new(
            auth,
            0,
            dir.clone(),
            dir.clone(),
            false,
            settings,
            Value::Null,
            crate::opencode::Native::test_connection(addr),
            std::path::PathBuf::new(),
            None,
            crate::files::watch::Watches::new(tx),
        ));
        app.inner.lock().unwrap().workspaces.push(Workspace {
            id: wid,
            request_id: None,
            path: dir.clone(),
            name: None,
            status: "ready",
            proxy_path: format!("/workspaces/{wid}/instance"),
            binary_id: std::path::PathBuf::new(),
            binary_label: String::new(),
            created_at: String::new(),
            updated_at: String::new(),
            location: json!({ "directory": dir_str }),
            temporary: None,
        });

        let resp = delete_done(
            State(app),
            Path((wid.to_string(), "ses_a".into())),
            Extension(Principal(tokio_util::sync::CancellationToken::new())),
        )
        .await;
        let status = resp.status();
        let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024).await.unwrap();
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        server.abort();

        assert_eq!(status, Status::OK);
        assert_eq!(body, json!({ "status": "ok", "deleted": 2, "failed": 0 }));
        let mut ids = deleted_ids.lock().unwrap().clone();
        ids.sort();
        assert_eq!(ids, vec!["aut_done_1", "aut_done_2"]);
    }

    #[tokio::test]
    async fn list_advertises_can_run_now_and_run_forwards_to_upstream() {
        let (status, body, posts) = run_now_case("aut_active", "aut_active").await;
        assert_eq!(posts, 1);
        assert_eq!(status, Status::OK);
        assert_eq!(body["status"], "ok");
        assert_eq!(body["automation"]["runCount"], 2);
    }

    #[tokio::test]
    async fn run_refuses_to_dispatch_after_inspecting_another_automation() {
        let (status, body, posts) = run_now_case("aut_other", "aut_active").await;
        assert_eq!(posts, 0, "unexpected POST after mismatched inspection: {status} {body}");
        assert!(!status.is_success());
    }

    #[tokio::test]
    async fn run_does_not_publish_another_automations_result() {
        let (status, body, posts) = run_now_case("aut_active", "aut_other").await;
        assert_eq!(posts, 1);
        assert!(body.get("automation").is_none(), "mismatched result: {status} {body}");
    }

    async fn run_now_case(inspected: &'static str, returned: &'static str) -> (Status, Value, usize) {
        use axum::routing::{get, post};
        use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

        let dir = dunce::canonicalize(crate::shared::test_dir("automations-run-now")).unwrap();
        let dir_str = dir.to_string_lossy().into_owned();
        let wid = uuid::Uuid::new_v4();

        let dir_sess = dir_str.clone();
        let dir_list = dir_str.clone();
        let dir_get = dir_str.clone();
        let dir_run = dir_str.clone();
        let posts = Arc::new(AtomicUsize::new(0));
        let counted = posts.clone();
        let router = axum::Router::new()
            .route(
                "/api/session/ses_a",
                get(move || {
                    let d = dir_sess.clone();
                    async move {
                        Json(json!({
                            "data": { "id": "ses_a", "projectID": "proj_1", "location": { "directory": d } }
                        }))
                    }
                }),
            )
            .route(
                "/api/experimental/automation",
                get(move || {
                    let d = dir_list.clone();
                    async move {
                        Json(json!({
                            "data": [{
                                "id": "aut_active",
                                "name": "Periodic",
                                "projectID": "proj_1",
                                "directory": d,
                                "sessionID": "ses_a",
                                "status": "active",
                                "trigger": { "type": "every", "every": "5 minutes" },
                                "tz": "UTC",
                                "action": { "type": "shell", "command": "echo hi" },
                                "runCount": 1,
                                "time": { "created": 1000, "updated": 1000 }
                            }]
                        }))
                    }
                }),
            )
            .route(
                "/api/experimental/automation/aut_active",
                get(move || {
                    let d = dir_get.clone();
                    async move {
                        Json(json!({
                            "data": {
                                "id": inspected,
                                "name": "Periodic",
                                "projectID": "proj_1",
                                "directory": d,
                                "sessionID": "ses_a",
                                "status": "active",
                                "trigger": { "type": "every", "every": "5 minutes" },
                                "tz": "UTC",
                                "action": { "type": "shell", "command": "echo hi" },
                                "runCount": 1,
                                "time": { "created": 1000, "updated": 1000 }
                            }
                        }))
                    }
                }),
            )
            .route(
                "/api/experimental/automation/aut_active/run",
                post(move || {
                    counted.fetch_add(1, Relaxed);
                    let d = dir_run.clone();
                    async move {
                        Json(json!({
                            "data": {
                                "id": returned,
                                "name": "Periodic",
                                "projectID": "proj_1",
                                "directory": d,
                                "sessionID": "ses_a",
                                "status": "active",
                                "trigger": { "type": "every", "every": "5 minutes" },
                                "tz": "UTC",
                                "action": { "type": "shell", "command": "echo hi" },
                                "runCount": 2,
                                "time": { "created": 1000, "updated": 2000 }
                            }
                        }))
                    }
                }),
            );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });

        let auth = crate::auth::Auth::new(crate::auth::Settings {
            username: "opencode".into(),
            password: None,
            file: None,
            cookie: "cn".into(),
            token: false,
            skip: true,
            managed_local: false,
            idle: Duration::from_secs(60),
            absolute: Duration::from_secs(60),
        })
        .unwrap();
        let (tx, _rx) = tokio::sync::mpsc::channel(1);
        let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
            dir.join("config.yaml").to_str().unwrap(),
        ));
        let app = Arc::new(App::new(
            auth,
            0,
            dir.clone(),
            dir.clone(),
            false,
            settings,
            Value::Null,
            crate::opencode::Native::test_connection(addr),
            std::path::PathBuf::new(),
            None,
            crate::files::watch::Watches::new(tx),
        ));
        app.inner.lock().unwrap().workspaces.push(Workspace {
            id: wid,
            request_id: None,
            path: dir.clone(),
            name: None,
            status: "ready",
            proxy_path: format!("/workspaces/{wid}/instance"),
            binary_id: std::path::PathBuf::new(),
            binary_label: String::new(),
            created_at: String::new(),
            updated_at: String::new(),
            location: json!({ "directory": dir_str }),
            temporary: None,
        });

        let resp_off = list(
            State(app.clone()),
            Path((wid.to_string(), "ses_a".into())),
            Extension(Principal(tokio_util::sync::CancellationToken::new())),
        )
        .await;
        let body_off: Value =
            serde_json::from_slice(&axum::body::to_bytes(resp_off.into_body(), 1024 * 1024).await.unwrap()).unwrap();
        assert_eq!(body_off["status"], "ok");
        assert!(body_off.get("canRunNow").is_none());

        app.native
            .set_test_capabilities(crate::opencode::admission::Capabilities { reload: true, automation_run: true });
        let resp_on = list(
            State(app.clone()),
            Path((wid.to_string(), "ses_a".into())),
            Extension(Principal(tokio_util::sync::CancellationToken::new())),
        )
        .await;
        let body_on: Value =
            serde_json::from_slice(&axum::body::to_bytes(resp_on.into_body(), 1024 * 1024).await.unwrap()).unwrap();
        assert_eq!(body_on["canRunNow"], json!(true));

        let resp_run = run(
            State(app),
            Path((wid.to_string(), "ses_a".into(), "aut_active".into())),
            Extension(Principal(tokio_util::sync::CancellationToken::new())),
        )
        .await;
        let status = resp_run.status();
        let body_run: Value =
            serde_json::from_slice(&axum::body::to_bytes(resp_run.into_body(), 1024 * 1024).await.unwrap()).unwrap();
        server.abort();
        let _ = std::fs::remove_dir_all(dir);
        (status, body_run, posts.load(Relaxed))
    }
}
