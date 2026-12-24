//! The instance proxy keeps native RPCs private. Only this fixed goal read is exposed;
//! writes go through the ordinary session command relay, like the composer.
use std::{sync::atomic::Ordering::Relaxed, time::Duration};

use axum::{
    Extension, Json,
    extract::{Path, State},
    http::{StatusCode as Status, header::CACHE_CONTROL},
    response::{IntoResponse, Response},
};
use serde_json::{Map, Value, json};
use tokio::time::{Instant, timeout_at};

use crate::{
    Shared,
    auth::Principal,
    error, opencode,
    worktrees::{fence, ownership},
};

/// OpenCode's own plugin.
const PLUGIN: &str = "opencode.goal";
/// How long an empty `GET /api/plugin` catalogue (`[]`) is waited on while a cold Location activates.
const EMPTY_CATALOGUE_WAIT: Duration = Duration::from_millis(500);
const MAX_REPLY: usize = 512 * 1024;
const READ_TIMEOUT: Duration = Duration::from_secs(8);

pub(super) async fn read(
    State(app): State<Shared>,
    Path((workspace, session)): Path<(String, String)>,
    Extension(principal): Extension<Principal>,
) -> Response {
    // Fastify rejects overlong route parameters before the Zod session check.
    let response = if session.encode_utf16().nth(100).is_some() || workspace.encode_utf16().nth(100).is_some() {
        Status::NOT_FOUND.into_response()
    } else if !valid_session(&session) {
        error(Status::BAD_REQUEST, "Invalid session").into_response()
    } else {
        let deadline = Instant::now() + READ_TIMEOUT;
        tokio::select! {
            biased;
            _ = principal.0.cancelled() => crate::auth::unauthorized().into_response(),
            result = timeout_at(deadline, read_goal(&app, &workspace, &session, deadline)) => {
                match result {
                    Ok(Ok(reply)) => Json(reply).into_response(),
                    Ok(Err(err)) => err.into_response(),
                    Err(_) => Json(unavailable()).into_response(),
                }
            }
        }
    };
    ([(CACHE_CONTROL, "no-store")], response).into_response()
}

fn valid_session(id: &str) -> bool {
    (4..=512).contains(&id.len()) && id.starts_with("ses") && opencode::valid_id(id)
}

fn unavailable() -> Value {
    json!({"status":"unavailable"})
}

/// Whether the folder's catalogue has OpenCode's goal plugin active: read again while it loads,
/// and given up once the catalogue settles without it.
async fn goal_plugin_active(
    directory: &str,
    deadline: Instant,
    request: impl Fn() -> Option<reqwest::RequestBuilder>,
) -> bool {
    let settled_non_active = |status: &str| matches!(status, "failed" | "disabled" | "inactive" | "unloaded");
    let mut empty_deadline: Option<Instant> = None;
    loop {
        let left =
            empty_deadline.map_or(deadline, |limit| deadline.min(limit)).saturating_duration_since(Instant::now());
        let Some(request) = request().filter(|_| !left.is_zero()) else { return false };
        let Ok(listed) = request.query(&[("location[directory]", directory)]).timeout(left).send().await else {
            return false;
        };
        if !listed.status().is_success() {
            return false;
        }
        let Ok(catalogue) = opencode::read_json(listed, 1024 * 1024).await else { return false };
        let Some(rows) = catalogue["data"].as_array().filter(|_| catalogue["location"]["directory"] == directory)
        else {
            return false;
        };
        if let Some(entry) = rows.iter().find(|row| row["id"] == PLUGIN) {
            match entry["state"]["status"].as_str() {
                Some("active") => return true,
                Some(status) if settled_non_active(status) => return false,
                _ => empty_deadline = None,
            }
        } else if rows.is_empty() {
            empty_deadline.get_or_insert_with(|| Instant::now() + EMPTY_CATALOGUE_WAIT);
        } else if rows.iter().all(|row| {
            row["state"]["status"].as_str().is_some_and(|status| status == "active" || settled_non_active(status))
        }) {
            return false;
        } else {
            empty_deadline = None;
        }
        let left =
            empty_deadline.map_or(deadline, |limit| deadline.min(limit)).saturating_duration_since(Instant::now());
        tokio::time::sleep(Duration::from_millis(50).min(left)).await;
    }
}

async fn read_goal(app: &Shared, id: &str, session_id: &str, deadline: Instant) -> Result<Value, crate::Error> {
    let forbidden = || error(Status::FORBIDDEN, "Session does not belong to workspace");
    let workspace = app
        .workspace(id)
        .ok()
        .filter(|w| w.status == "ready" && w.location["directory"].is_string())
        .ok_or_else(forbidden)?;
    if session_id.starts_with("ses_cn_schedule_") {
        return Err(forbidden());
    }
    let Ok(endpoint) = app.native.acquire(deadline).await else { return Ok(unavailable()) };
    let current = || {
        app.native.current(&endpoint)
            && app.workspace(id).is_ok_and(|w| {
                w.id == workspace.id
                    && w.status == "ready"
                    && w.path == workspace.path
                    && w.location == workspace.location
                    && w.created_at == workspace.created_at
            })
    };
    let result = async {
        if !current() {
            return Ok(unavailable());
        }
        let record = opencode::session_record_with_timeout_at(app, &endpoint, session_id, READ_TIMEOUT).await;
        if !current() {
            return Ok(unavailable());
        }
        // The reference treats a rejected initial session lookup as a missing session.
        let record = record.map_err(|_| error(Status::NOT_FOUND, "Session not found"))?;
        let location = &record["location"];
        let Some(directory) =
            location["directory"].as_str().filter(|dir| !dir.trim().is_empty() && !dir.contains('\0'))
        else {
            return Ok(unavailable());
        };
        if location.get("workspaceID").is_some()
            || record["metadata"].get("codenomad.schedule-carrier").is_some()
            || record["model"]["providerID"] == "codenomad-missions-local"
        {
            return Err(forbidden());
        }
        let source = fence::capture_display(directory);
        let Some(owned) = ownership::resolve(app, &workspace, directory).await else { return Err(forbidden()) };
        let checkout = fence::capture_display(&owned.checkout.to_string_lossy());
        let live = || current() && source.load(Relaxed) && checkout.load(Relaxed);
        let revalidate = || async {
            if !live() {
                return false;
            }
            let Ok(latest) = opencode::session_record_with_timeout_at(app, &endpoint, session_id, READ_TIMEOUT).await
            else {
                return false;
            };
            latest["location"]["directory"] == directory
                && latest["location"].get("workspaceID").is_none()
                && latest["projectID"] == record["projectID"]
                && ownership::resolve(app, &workspace, directory)
                    .await
                    .is_some_and(|fresh| fresh.checkout == owned.checkout && fresh.directory == owned.directory)
                && live()
        };

        let Ok(plugin_url) = endpoint.url.join("/api/plugin") else { return Ok(unavailable()) };
        if !goal_plugin_active(directory, deadline, || {
            live().then(|| {
                app.native
                    .client_for(&endpoint)
                    .get(plugin_url.clone())
                    .basic_auth("opencode", Some(&endpoint.password))
            })
        })
        .await
            || !revalidate().await
        {
            return Ok(unavailable());
        }
        let Ok(rpc_url) = endpoint.url.join("/api/rpc/opencode.goal/get") else { return Ok(unavailable()) };
        let Ok(response) = app
            .native
            .client
            .post(rpc_url)
            .basic_auth("opencode", Some(&endpoint.password))
            .query(&[("location[directory]", directory)])
            .json(&json!({"input":{"sessionID":session_id}}))
            .send()
            .await
        else {
            return Ok(unavailable());
        };
        let status = response.status();
        let Ok(body) = opencode::read_json(response, MAX_REPLY).await else { return Ok(unavailable()) };
        if !revalidate().await {
            return Ok(unavailable());
        }
        if !status.is_success() {
            return Ok(if body["_tag"] == "RpcError" && body["type"] == "rpc.method_not_found" {
                json!({"status":"unsupported"})
            } else {
                unavailable()
            });
        }
        Ok(body.get("output").and_then(project).map_or_else(unavailable, |goal| json!({"status":"goal","goal":goal})))
    };
    tokio::select! {
        biased;
        _ = app.native.wait_retired(&endpoint) => Ok(unavailable()),
        reply = result => reply,
    }
}

fn project(raw: &Value) -> Option<Value> {
    if raw.is_null() {
        return Some(Value::Null);
    }
    let text = |value: &Value, limit| value.as_str().is_some_and(|s| s.encode_utf16().nth(limit).is_none());
    if !text(&raw["id"], 256)
        || raw["id"] == ""
        || !text(&raw["objective"], 64 * 1024)
        || !matches!(raw["status"].as_str(), Some("active" | "paused" | "complete"))
        || raw.get("reason").is_some_and(|reason| !text(reason, 16 * 1024))
        || !["rounds", "maxRounds"].iter().all(|key| {
            raw[*key].as_f64().is_some_and(|n| (0.0..=9_007_199_254_740_991.0).contains(&n) && n.fract() == 0.0)
        })
        || !raw["updatedAt"].is_number()
    {
        return None;
    }
    let fields = ["id", "objective", "status", "reason", "rounds", "maxRounds", "updatedAt"];
    Some(Value::Object(
        fields.into_iter().filter_map(|key| Some((key.into(), raw.get(key)?.clone()))).collect::<Map<_, _>>(),
    ))
}

#[cfg(test)]
#[path = "goal_tests.rs"]
mod tests;
