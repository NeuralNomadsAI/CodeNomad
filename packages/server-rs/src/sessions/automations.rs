//! Session-scoped `/automation` read and mutation routes:
//! - `GET /api/workspaces/{id}/sessions/{session}/automations`
//! - `POST /api/workspaces/{id}/sessions/{session}/automations/{automation}/pause`
//! - `POST /api/workspaces/{id}/sessions/{session}/automations/{automation}/resume`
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
    error, files,
    opencode::{self, Endpoint},
    worktrees::ownership,
};

const READ_TIMEOUT: Duration = Duration::from_secs(8);
const MUTATION_TIMEOUT: Duration = Duration::from_secs(10);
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
    session["location"]["directory"]
        .as_str()
        .or_else(|| session["directory"].as_str())
        .filter(|dir| files::paths::local_absolute(dir))
}

fn same_directory(left: &str, right: &str) -> bool {
    let normalize = |raw: &str| {
        let mut s = raw.replace('\\', "/");
        while s.len() > 1 && s.ends_with('/') {
            if cfg!(windows) && s.len() == 3 && s.as_bytes()[1] == b':' {
                break;
            }
            s.pop();
        }
        if cfg!(windows) { s.to_ascii_lowercase() } else { s }
    };
    normalize(left) == normalize(right)
}

async fn owned_location(app: &App, workspace: &Workspace, dir: &str) -> bool {
    if !files::paths::local_absolute(dir) {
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
    if session["metadata"].get("codenomad.schedule-carrier").is_some()
        || session["model"]["providerID"].as_str() == Some("codenomad-missions-local")
        || session["title"].as_str() == Some("Mission schedule carrier")
    {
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

    no_store(Json(json!({ "status": "ok", "automations": automations })).into_response())
}

#[derive(Clone, Copy)]
enum Action {
    Pause,
    Resume,
    Delete,
}

async fn mutate(app: Shared, wid: String, session_id: String, automation_id: String, action: Action) -> Response {
    if !valid_session_id(&session_id) || !valid_automation_id(&automation_id) {
        return no_store(
            (Status::BAD_REQUEST, Json(json!({ "status": "error", "error": "Invalid automation request" })))
                .into_response(),
        );
    }
    let deadline = Instant::now() + MUTATION_TIMEOUT;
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
    let Some(current) = inspect_body.as_ref().and_then(|v| project_automation(&v["data"])) else {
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

    let (method, target_path) = match action {
        Action::Pause => (Method::POST, format!("/api/experimental/automation/{automation_id}/pause")),
        Action::Resume => (Method::POST, format!("/api/experimental/automation/{automation_id}/resume")),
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
    if matches!(action, Action::Delete) {
        return no_store(Json(json!({ "status": "ok" })).into_response());
    }
    if let Some(updated) = body.as_ref().and_then(|v| project_automation(&v["data"])) {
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
