//! Runtime method dispatch (`POST /api/panel-scripts/{id}/call`), permission gating, and loopback
//! viewport descriptor stripping.

use std::time::Duration;

use axum::{
    Extension,
    extract::{Path, Request, State},
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::time::Instant;

use super::super::{DISABLED, INVALID, LIMIT, MISSING, UNAVAILABLE, payload_bytes, response};
use super::{
    capabilities::{images_status, preferences_set, work_items},
    store::{granted_check, granted_permission, with_granted},
};
use crate::{Shared, auth::Principal};

pub(in crate::extensions) const CALL_TIMEOUT: Duration = Duration::from_secs(19);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(in crate::extensions) struct Call {
    instance_id: String,
    pub(in crate::extensions) digest: String,
    pub(in crate::extensions) method: String,
    #[serde(rename = "sessionID")]
    pub(in crate::extensions) session_id: Option<String>,
    #[serde(default)]
    pub(in crate::extensions) input: Value,
}

/// Each method's permission.
pub(super) fn permission(method: &str) -> Option<&'static str> {
    Some(match method {
        "images.list" | "images.read" | "images.status" => "session.images.read",
        "conversation.status" | "conversation.open" | "conversation.startNew" => "images.conversation",
        "composer.references" => "composer.prefill",
        "preferences.get" | "preferences.set" => "panel.preferences",
        "workItems.list" | "workItems.open" => "repository.workItems.read",
        "worktrees.list" => "repository.worktrees.read",
        "worktrees.prepare" => "repository.worktrees.write",
        "notes.get" | "notes.set" | "notes.list" | "notes.delete" | "notes.open" => "panel.notes",
        "viewport.state" | "viewport.frame" | "viewport.input" => "integration.viewport",
        "plugin.getData" => "plugin.data",
        "plugin.action" => "plugin.actions",
        _ => return None,
    })
}

pub(in crate::extensions) fn valid_integration_id(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    (1..=32).contains(&bytes.len())
        && bytes[0].is_ascii_lowercase()
        && bytes.iter().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
}

/// Removes host-local loopback viewport descriptors before returning a viewport call answer over
/// remote HTTPS or a saved-server relay so remote clients stay on `/viewport-frame` and never learn
/// loopback ports or tokens.
pub(crate) fn strip_host_loopback_endpoints(output: &mut Value) {
    if let Some(obj) = output.as_object_mut() {
        obj.remove("direct_stream");
        obj.remove("local_rgba");
    }
}

pub(super) async fn call(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let remote = crate::auth::tls::https_only(&req).is_some();
    let work = async {
        let bytes = payload_bytes(req, super::super::script_notes::SET_REQUEST_BYTES).await?;
        let p: Call =
            serde_json::from_slice(&bytes).map_err(|_| if bytes.len() > 16 * 1024 { LIMIT } else { INVALID })?;
        let limit = match p.method.as_str() {
            "notes.set" => super::super::script_notes::SET_REQUEST_BYTES,
            "plugin.action" => super::super::script_plugin_data::MAX_ACTION_REQUEST_BYTES + 4096,
            _ => 16 * 1024,
        };
        if bytes.len() > limit {
            return Err(LIMIT);
        }
        let (needed, prompts, cached_prefs, plugin_record) = with_granted(&app, &id, &p.digest, |record| {
            let needed = permission(&p.method).ok_or(INVALID)?;
            if !record.manifest.permissions.iter().any(|held| held == needed) {
                return Err(DISABLED);
            }
            let prompts = p.method == "images.list"
                && record.manifest.permissions.iter().any(|held| held == "session.images.prompts");
            let prefs = (p.method == "preferences.get")
                .then(|| if record.preferences.is_object() { record.preferences.clone() } else { json!({}) });
            let plugin_record = p.method.starts_with("plugin.").then(|| record.clone());
            Ok((needed, prompts, prefs, plugin_record))
        })?;
        if let Some(prefs) = cached_prefs {
            return Ok(prefs);
        }
        if p.method == "preferences.set" {
            return preferences_set(&app, id, p.digest, p.input).await;
        }
        if p.method == "plugin.getData" && p.input.get("scope").and_then(Value::as_str) == Some("global") {
            let record = plugin_record.as_ref().ok_or(UNAVAILABLE)?;
            return super::super::script_plugin_data::get_global(&app, &id, record);
        }
        let workspace = app.workspace(&p.instance_id).map_err(|_| MISSING)?;
        let deadline = Instant::now() + CALL_TIMEOUT;
        let endpoint = app.native.acquire(deadline).await.map_err(|_| UNAVAILABLE)?;
        let _ = tokio::time::timeout_at(deadline, crate::bundled_plugins::lifecycle::prepare(&app, &endpoint)).await;
        let session = p.session_id.as_deref();
        let plugin = |method: &'static str, session: Option<&str>, input: Value, limit: usize| {
            let (app, workspace, endpoint, session) =
                (app.clone(), workspace.clone(), endpoint.clone(), session.map(str::to_owned));
            async move {
                let remaining = deadline.saturating_duration_since(Instant::now());
                crate::sessions::pruning::panel_method(
                    &app,
                    &workspace,
                    &endpoint,
                    session.as_deref(),
                    method,
                    &input,
                    limit,
                    remaining,
                )
                .await
                .map_err(|()| UNAVAILABLE)
            }
        };
        let answer = match p.method.as_str() {
            "images.list" => {
                let Some(session) = session else { return Ok(json!({"status":"page","entries":[],"cursor":null})) };
                let mut input = json!({"sessionID": session, "prompts": prompts});
                if let Some(cursor) = p.input.as_str() {
                    input["cursor"] = json!(cursor);
                }
                plugin("images", Some(session), input, 1024 * 1024).await?
            }
            "images.read" => {
                let session = session.ok_or(INVALID)?;
                plugin(
                    "imageRead",
                    Some(session),
                    json!({"sessionID": session, "target": p.input["target"]}),
                    12 * 1024 * 1024,
                )
                .await?
            }
            "images.status" => {
                tokio::time::timeout_at(deadline, images_status(&app, &workspace, &endpoint, session, deadline))
                    .await
                    .map_err(|_| UNAVAILABLE)??
            }
            "workItems.list" | "workItems.open" | "worktrees.list" | "worktrees.prepare" => {
                tokio::time::timeout_at(deadline, work_items(&app, &workspace, &endpoint, session, &p.method, p.input))
                    .await
                    .map_err(|_| UNAVAILABLE)??
            }
            // The paths a prefill cites its images by: each target is checked again by the
            // plugin, and one it refuses leaves `null`.
            "composer.references" => {
                let session = session.ok_or(INVALID)?;
                let targets = p.input.as_array().filter(|targets| (1..=16).contains(&targets.len())).ok_or(INVALID)?;
                let mut paths = Vec::with_capacity(targets.len());
                for target in targets {
                    let found = plugin(
                        "imageReference",
                        Some(session),
                        json!({"sessionID": session, "target": target}),
                        16 * 1024,
                    )
                    .await?;
                    paths.push(found["path"].as_str().filter(|_| found["status"] == "path").map(str::to_owned));
                }
                json!({"paths": paths})
            }
            "conversation.status" => {
                let retry_granted = || granted_permission(&app, &id, &p.digest, needed).is_ok();
                let found = crate::sessions::pruning::panel_images_lookup(
                    &app,
                    &workspace,
                    &endpoint,
                    session,
                    deadline,
                    retry_granted,
                )
                .await
                .map_err(|()| UNAVAILABLE)?;
                json!({
                    "lookup": found["status"].as_str().filter(|status| matches!(*status, "found" | "absent")).unwrap_or("unknown"),
                    "imageCount": null,
                    "lastUsed": null,
                    "displayedIsImages": session.is_some() && found["sessionID"].as_str() == session,
                    "gitExclusion": null,
                })
            }
            method if method.starts_with("notes.") => tokio::time::timeout_at(
                deadline,
                super::super::script_notes::call(&app, &endpoint, &workspace, &id, &p),
            )
            .await
            .map_err(|_| UNAVAILABLE)??,
            method if method.starts_with("plugin.") => {
                let record = plugin_record.as_ref().ok_or(UNAVAILABLE)?;
                tokio::time::timeout_at(
                    deadline,
                    super::super::script_plugin_data::call(&app, &endpoint, &workspace, &id, record, &p, deadline),
                )
                .await
                .map_err(|_| UNAVAILABLE)??
            }
            "viewport.state" | "viewport.frame" | "viewport.input" => {
                let Some(sid) = session else {
                    return Ok(json!({"status": "unavailable"}));
                };
                let integration =
                    p.input["integration"].as_str().filter(|id| valid_integration_id(id)).ok_or(INVALID)?;
                let rpc_method = match p.method.as_str() {
                    "viewport.state" => "viewportState",
                    "viewport.frame" => "viewportFrame",
                    _ => "viewportInput",
                };
                let route = format!("neuralnomads.{integration}/{rpc_method}");
                let mut payload = if p.input.is_object() { p.input.clone() } else { json!({}) };
                if let Some(obj) = payload.as_object_mut() {
                    obj.insert("sessionID".into(), json!(sid));
                }
                let dir = crate::sessions::pruning::panel_session_directory(&app, &workspace, &endpoint, sid, deadline)
                    .await
                    .map_err(|()| UNAVAILABLE)?;
                granted_check(&app, &id, &p.digest)?;
                let resp = tokio::time::timeout_at(deadline, app.native.rpc(&endpoint, &route, &dir, &payload).send())
                    .await
                    .map_err(|_| UNAVAILABLE)?
                    .map_err(|_| UNAVAILABLE)?;
                if !resp.status().is_success() {
                    json!({"status": "unavailable"})
                } else {
                    let body: Value =
                        super::super::scripts_integration::read_json_bounded(resp, 16 * 1024 * 1024).await?;
                    let mut output = body.get("output").cloned().unwrap_or(body);
                    if remote {
                        strip_host_loopback_endpoints(&mut output);
                    }
                    output
                }
            }
            mode => {
                let mode = if mode == "conversation.open" { "open" } else { "new" };
                let found =
                    plugin("imagesConversation", session, json!({"mode": mode, "title": "Design"}), 64 * 1024).await?;
                json!({"opened": found["status"] == "found", "created": found["created"] == true, "sessionID": found["sessionID"]})
            }
        };
        // The grant is checked again once the daemon has answered: a package disabled, replaced
        // or removed meanwhile gets nothing.
        granted_check(&app, &id, &p.digest)?;
        Ok(answer)
    };
    tokio::select! {
        biased;
        _ = principal.0.cancelled() => crate::auth::unauthorized().into_response(),
        result = work => response(result),
    }
}
