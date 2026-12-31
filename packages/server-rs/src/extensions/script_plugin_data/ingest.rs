//! Snapshot ingestion from OpenCode plugin RPC events and authenticated HTTP pushes.

use axum::{
    Extension,
    extract::{Path, Request, State},
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::{Value, json};

use super::super::{DISABLED, Failure, INVALID, MISSING, payload, response, scripts::installed, valid_id};
use super::{
    store::{MAX_SNAPSHOT_BYTES, Scope},
    valid_plugin_id, valid_session_id,
};
use crate::{App, Shared, auth::Principal};

/// Broadcasts a compact invalidation without leaking foreign session IDs across workspaces.
fn emit_changed(app: &App, id: Option<&str>, plugin_id: &str, scope: &Scope) {
    let mut value = serde_json::Map::new();
    if let Some(id) = id {
        value.insert("id".into(), Value::String(id.to_owned()));
    }
    value.insert("pluginId".into(), Value::String(plugin_id.to_owned()));
    value.insert("scope".into(), Value::String(scope.label().to_owned()));
    app.emit(json!({
        "type": "storage.stateChanged",
        "owner": "panelPluginData",
        "value": Value::Object(value),
    }));
}

fn parse_scope(scope: Option<&str>, session_id: Option<&str>) -> Result<Scope, Failure> {
    match scope {
        Some("global") => Ok(Scope::Global),
        Some("session") => {
            let sid = session_id.filter(|s| valid_session_id(s)).ok_or(INVALID)?;
            Ok(Scope::Session(sid.to_owned()))
        }
        Some(_) => Err(INVALID),
        None => match session_id {
            Some(sid) if valid_session_id(sid) => Ok(Scope::Session(sid.to_owned())),
            Some(_) => Err(INVALID),
            None => Ok(Scope::Global),
        },
    }
}

fn optional_str_field<'a>(obj: &'a serde_json::Map<String, Value>, key: &str) -> Result<Option<&'a str>, Failure> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.as_str())),
        Some(_) => Err(INVALID),
    }
}

/// Handles upstream OpenCode plugin RPC events `rpc.<pluginId>.panel_data` and
/// `rpc.<pluginId>.panel_changed`. Returns `true` when the event was consumed (and must not be
/// relayed raw to workspace clients).
pub(crate) fn ingest_rpc_event(app: &App, event: &Value) -> bool {
    let Some(kind) = event["type"].as_str() else {
        return false;
    };
    let Some(rest) = kind.strip_prefix("rpc.") else {
        return false;
    };
    let (plugin_id, is_data) = if let Some(id) = rest.strip_suffix(".panel_data") {
        (id, true)
    } else if let Some(id) = rest.strip_suffix(".panel_changed") {
        (id, false)
    } else {
        return false;
    };
    if !valid_plugin_id(plugin_id) {
        return true;
    }
    let Some(payload) = event.get("data").and_then(Value::as_object) else {
        return true;
    };
    let Ok(raw_scope) = optional_str_field(payload, "scope") else {
        return true;
    };
    let raw_session = match optional_str_field(payload, "sessionID") {
        Ok(Some(sid)) => Some(sid),
        Ok(None) => match optional_str_field(payload, "sessionId") {
            Ok(sid) => sid,
            Err(_) => return true,
        },
        Err(_) => return true,
    };
    if !is_data && raw_scope.is_none() && raw_session.is_none() {
        return true;
    }
    let Ok(scope) = parse_scope(raw_scope, raw_session) else {
        return true;
    };
    // Only installed enabled panels holding `plugin.data` may consume store space or trigger SSE broadcasts.
    let bound = installed(app).is_ok_and(|rows| {
        rows.iter().any(|row| {
            row.enabled
                && row.effective_plugin_id() == plugin_id
                && row.manifest.permissions.iter().any(|p| p == "plugin.data")
        })
    });
    if !bound {
        return true;
    }
    if is_data {
        let Some(data) = payload.get("data") else {
            return true;
        };
        if app.panel_plugin_data.put(plugin_id, &scope, data.clone()).is_err() {
            return true;
        }
    }
    emit_changed(app, None, plugin_id, &scope);
    true
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PushDataRequest {
    #[serde(default)]
    scope: Option<String>,
    #[serde(rename = "sessionID", alias = "sessionId", default)]
    session_id: Option<String>,
    data: Value,
}

/// Authenticated `PUT /api/panel-scripts/{id}/data`: replaces (or clears with `data: null`) the
/// stored snapshot for an installed panel package holding `plugin.data` and notifies mounted panels.
pub(in crate::extensions) async fn put_data(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let work = async {
        if !valid_id(&id) {
            return Err(INVALID);
        }
        let body: PushDataRequest = payload(req, MAX_SNAPSHOT_BYTES + 4096).await?;
        let scope = parse_scope(body.scope.as_deref(), body.session_id.as_deref())?;
        let packages = installed(&app)?;
        let record = packages.iter().find(|row| row.manifest.id == id).ok_or(MISSING)?;
        if !record.enabled || !record.manifest.permissions.iter().any(|p| p == "plugin.data") {
            return Err(DISABLED);
        }
        let plugin_key = record.effective_plugin_id().to_owned();
        let (revision, updated_at) = app.panel_plugin_data.put(&plugin_key, &scope, body.data)?;
        emit_changed(&app, Some(&id), &plugin_key, &scope);
        Ok(json!({
            "stored": true,
            "scope": scope.label(),
            "revision": revision,
            "updatedAt": updated_at,
        }))
    };
    tokio::select! {
        biased;
        _ = principal.0.cancelled() => crate::auth::unauthorized().into_response(),
        result = work => response(result),
    }
}
