//! Panel script read (`plugin.getData`) and action dispatch (`plugin.action`) handlers.

use std::sync::Arc;

use serde_json::{Value, json};
use tokio::time::Instant;

use super::super::{
    Failure, INVALID, LIMIT, UNAVAILABLE,
    scripts::{Call, Record, granted_check},
    scripts_integration::read_json_bounded,
};
use super::{store::Scope, valid_action_name, valid_plugin_id, valid_session_id};
use crate::{App, Shared, Workspace, opencode};

pub(in crate::extensions) const MAX_ACTION_REQUEST_BYTES: usize = 64 * 1024;
const MAX_ACTION_RESPONSE_BYTES: usize = 256 * 1024;

/// Fast-path read for `plugin.getData({ scope: "global" })` without touching the OpenCode daemon.
pub(in crate::extensions) fn get_global(app: &App, _id: &str, record: &Record) -> Result<Value, Failure> {
    let plugin_id = record.effective_plugin_id();
    let snap = app.panel_plugin_data.get(plugin_id, &Scope::Global);
    Ok(match snap {
        Some(snap) => json!({
            "scope": "global",
            "data": snap.to_value(),
            "revision": snap.revision,
            "updatedAt": snap.updated_at,
        }),
        None => json!({
            "scope": "global",
            "data": null,
            "revision": 0,
            "updatedAt": null,
        }),
    })
}

/// Handles `plugin.getData` and `plugin.action` inside `POST /api/panel-scripts/{id}/call`.
pub(in crate::extensions) async fn call(
    app: &Shared,
    endpoint: &Arc<opencode::Endpoint>,
    workspace: &Workspace,
    id: &str,
    record: &Record,
    request: &Call,
    deadline: Instant,
) -> Result<Value, Failure> {
    let plugin_id = record.effective_plugin_id();
    match request.method.as_str() {
        "plugin.getData" => {
            let scope_name = match request.input.get("scope") {
                None | Some(Value::Null) => "session",
                Some(Value::String(name)) => name.as_str(),
                Some(_) => return Err(INVALID),
            };
            let scope = match scope_name {
                "global" => Scope::Global,
                "session" => {
                    let Some(sid) = request.session_id.as_deref() else {
                        return Ok(json!({
                            "scope": "session",
                            "data": null,
                            "revision": 0,
                            "updatedAt": null,
                        }));
                    };
                    if !valid_session_id(sid) {
                        return Err(INVALID);
                    }
                    // Verify the displayed session belongs to this workspace before returning its data.
                    let _ = crate::sessions::pruning::panel_session_directory(app, workspace, endpoint, sid, deadline)
                        .await
                        .map_err(|()| UNAVAILABLE)?;
                    Scope::Session(sid.to_owned())
                }
                _ => return Err(INVALID),
            };
            let snap = app.panel_plugin_data.get(plugin_id, &scope);
            Ok(match snap {
                Some(snap) => json!({
                    "scope": scope.label(),
                    "data": snap.to_value(),
                    "revision": snap.revision,
                    "updatedAt": snap.updated_at,
                }),
                None => json!({
                    "scope": scope.label(),
                    "data": null,
                    "revision": 0,
                    "updatedAt": null,
                }),
            })
        }
        "plugin.action" => {
            if !valid_plugin_id(plugin_id) {
                return Err(INVALID);
            }
            let action = request
                .input
                .get("action")
                .and_then(Value::as_str)
                .filter(|name| valid_action_name(name))
                .ok_or(INVALID)?;
            let action_payload = request.input.get("payload").cloned().unwrap_or(Value::Null);
            let encoded = serde_json::to_vec(&action_payload).map_err(|_| INVALID)?;
            if encoded.len() > MAX_ACTION_REQUEST_BYTES {
                return Err(LIMIT);
            }
            let dir = match request.session_id.as_deref() {
                Some(sid) => {
                    if !valid_session_id(sid) {
                        return Err(INVALID);
                    }
                    crate::sessions::pruning::panel_session_directory(app, workspace, endpoint, sid, deadline)
                        .await
                        .map_err(|()| UNAVAILABLE)?
                }
                None => workspace.location["directory"]
                    .as_str()
                    .map_or_else(|| workspace.path.to_string_lossy().into_owned(), str::to_owned),
            };
            granted_check(app, id, &request.digest)?;
            let route = format!("{plugin_id}/panelAction");
            let rpc_input = json!({
                "action": action,
                "payload": action_payload,
                "sessionID": request.session_id,
                "panelID": id,
            });
            let resp = tokio::time::timeout_at(deadline, app.native.rpc(endpoint, &route, &dir, &rpc_input).send())
                .await
                .map_err(|_| UNAVAILABLE)?
                .map_err(|_| UNAVAILABLE)?;
            if !resp.status().is_success() {
                return Ok(json!({"status": "unavailable"}));
            }
            let body = read_json_bounded(resp, MAX_ACTION_RESPONSE_BYTES).await?;
            let result = body.get("output").cloned().unwrap_or(body);
            Ok(json!({
                "status": "ok",
                "result": result,
            }))
        }
        _ => Err(INVALID),
    }
}
