//! Plugin-to-panel data snapshots (`plugin.data`) and declared panel-to-plugin actions (`plugin.actions`).
//!
//! Snapshots are held in memory in a bounded per-plugin store and updated either by an OpenCode V2
//! plugin emitting `rpc.<pluginId>.panel_data` / `rpc.<pluginId>.panel_changed` events or by an
//! authenticated `PUT /api/panel-scripts/{id}/data` request. Writes broadcast a compact
//! `storage.stateChanged` (`owner: "panelPluginData"`) invalidation so mounted desktop and web
//! panels re-read their latest snapshot.

use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

use axum::{
    Extension,
    extract::{Path, Request, State},
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::time::Instant;

use super::{
    Failure, ID, INVALID, LIMIT, MISSING, UNAVAILABLE, payload, response,
    scripts::{Call, Record, granted_check, installed},
};
use crate::{App, Shared, Workspace, auth::Principal, opencode};

pub(super) const MAX_SNAPSHOT_BYTES: usize = 256 * 1024;
pub(super) const MAX_ACTION_REQUEST_BYTES: usize = 64 * 1024;
const MAX_ACTION_RESPONSE_BYTES: usize = 256 * 1024;
const MAX_SESSIONS_PER_PLUGIN: usize = 64;
const MAX_PLUGINS: usize = 64;

#[derive(Clone, Debug)]
pub(super) struct Snapshot {
    pub data: Value,
    pub revision: u64,
    pub updated_at: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Scope {
    Global,
    Session(String),
}

impl Scope {
    fn label(&self) -> &'static str {
        match self {
            Self::Global => "global",
            Self::Session(_) => "session",
        }
    }

    fn session_id(&self) -> Option<&str> {
        match self {
            Self::Global => None,
            Self::Session(id) => Some(id.as_str()),
        }
    }
}

#[derive(Default)]
struct PluginSlot {
    global: Option<Snapshot>,
    sessions: HashMap<String, Snapshot>,
    session_order: VecDeque<String>,
}

impl PluginSlot {
    fn touch_session(&mut self, session_id: &str) {
        self.session_order.retain(|existing| existing != session_id);
        self.session_order.push_back(session_id.to_owned());
        while self.session_order.len() > MAX_SESSIONS_PER_PLUGIN {
            if let Some(evicted) = self.session_order.pop_front() {
                self.sessions.remove(&evicted);
            }
        }
    }
}

#[derive(Default)]
struct StoreInner {
    revision: u64,
    plugins: HashMap<String, PluginSlot>,
    plugin_order: VecDeque<String>,
}

/// Bounded in-memory store for snapshots pushed by OpenCode plugins for their right-panel scripts.
#[derive(Default)]
pub struct PluginDataStore {
    inner: Mutex<StoreInner>,
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// Validates an OpenCode plugin identifier (third-party or `neuralnomads.*`).
pub(crate) fn valid_plugin_id(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    (1..=80).contains(&bytes.len())
        && bytes[0].is_ascii_lowercase()
        && bytes[bytes.len() - 1].is_ascii_alphanumeric()
        && !raw.contains("..")
        && bytes.iter().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(*b, b'-' | b'_' | b'.'))
}

pub(super) fn valid_action_name(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    (1..=64).contains(&bytes.len())
        && bytes[0].is_ascii_alphabetic()
        && bytes.iter().all(|b| b.is_ascii_alphanumeric() || matches!(*b, b'.' | b'_' | b'-' | b':'))
}

fn valid_session_id(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    (1..=128).contains(&bytes.len()) && bytes.iter().all(|b| b.is_ascii_graphic())
}

impl PluginDataStore {
    pub(super) fn put(&self, plugin_key: &str, scope: &Scope, data: Value) -> Result<(u64, u64), Failure> {
        if !data.is_null() {
            let encoded = serde_json::to_vec(&data).map_err(|_| INVALID)?;
            if encoded.len() > MAX_SNAPSHOT_BYTES {
                return Err(LIMIT);
            }
        }
        let mut inner = self.inner.lock().unwrap();
        let updated_at = now_ms();
        inner.revision = inner.revision.saturating_add(1);
        let revision = inner.revision;

        inner.plugin_order.retain(|existing| existing != plugin_key);
        inner.plugin_order.push_back(plugin_key.to_owned());
        while inner.plugin_order.len() > MAX_PLUGINS {
            if let Some(evicted) = inner.plugin_order.pop_front() {
                inner.plugins.remove(&evicted);
            }
        }

        let slot = inner.plugins.entry(plugin_key.to_owned()).or_default();
        if data.is_null() {
            match scope {
                Scope::Global => slot.global = None,
                Scope::Session(sid) => {
                    slot.sessions.remove(sid);
                    slot.session_order.retain(|existing| existing != sid);
                }
            }
        } else {
            let snap = Snapshot { data, revision, updated_at };
            match scope {
                Scope::Global => slot.global = Some(snap),
                Scope::Session(sid) => {
                    slot.sessions.insert(sid.clone(), snap);
                    slot.touch_session(sid);
                }
            }
        }
        Ok((revision, updated_at))
    }

    pub(super) fn get(&self, keys: &[&str], scope: &Scope) -> Option<Snapshot> {
        let inner = self.inner.lock().unwrap();
        let mut best: Option<&Snapshot> = None;
        for key in keys {
            let Some(slot) = inner.plugins.get(*key) else {
                continue;
            };
            let candidate = match scope {
                Scope::Global => slot.global.as_ref(),
                Scope::Session(sid) => slot.sessions.get(sid),
            };
            if let Some(snap) = candidate
                && best.is_none_or(|current| snap.revision > current.revision)
            {
                best = Some(snap);
            }
        }
        best.cloned()
    }

    pub(super) fn clear(&self, keys: &[&str]) {
        let mut inner = self.inner.lock().unwrap();
        for key in keys {
            inner.plugins.remove(*key);
            inner.plugin_order.retain(|existing| existing != key);
        }
    }
}

fn emit_changed(app: &App, id: Option<&str>, plugin_id: &str, scope: &Scope) {
    let mut value = serde_json::Map::new();
    if let Some(id) = id {
        value.insert("id".into(), Value::String(id.to_owned()));
    }
    value.insert("pluginId".into(), Value::String(plugin_id.to_owned()));
    value.insert("scope".into(), Value::String(scope.label().to_owned()));
    if let Some(sid) = scope.session_id() {
        value.insert("sessionID".into(), Value::String(sid.to_owned()));
    }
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
    let payload = &event["data"];
    let raw_scope = payload.get("scope").and_then(Value::as_str);
    let raw_session = payload.get("sessionID").or_else(|| payload.get("sessionId")).and_then(Value::as_str);
    let Ok(scope) = parse_scope(raw_scope, raw_session) else {
        return true;
    };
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
/// stored snapshot for an installed panel package and notifies mounted panels.
pub(super) async fn put_data(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let work = async {
        if !ID.is_match(&id) {
            return Err(INVALID);
        }
        let body: PushDataRequest = payload(req, MAX_SNAPSHOT_BYTES + 4096).await?;
        let scope = parse_scope(body.scope.as_deref(), body.session_id.as_deref())?;
        let packages = installed(&app)?;
        let record = packages.iter().find(|row| row.manifest.id == id).ok_or(MISSING)?;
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

/// Fast-path read for `plugin.getData({ scope: "global" })` without touching the OpenCode daemon.
pub(super) fn get_global(app: &App, id: &str, record: &Record) -> Result<Value, Failure> {
    let plugin_id = record.effective_plugin_id();
    let keys: Vec<&str> = if plugin_id == id { vec![id] } else { vec![id, plugin_id] };
    let snap = app.panel_plugin_data.get(&keys, &Scope::Global);
    Ok(match snap {
        Some(snap) => json!({
            "scope": "global",
            "data": snap.data,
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
pub(super) async fn call(
    app: &Shared,
    endpoint: &Arc<opencode::Endpoint>,
    workspace: &Workspace,
    id: &str,
    record: &Record,
    request: &Call,
    deadline: Instant,
) -> Result<Value, Failure> {
    let plugin_id = record.effective_plugin_id();
    let keys: Vec<&str> = if plugin_id == id { vec![id] } else { vec![id, plugin_id] };
    match request.method.as_str() {
        "plugin.getData" => {
            let scope_name = request.input.get("scope").and_then(Value::as_str).unwrap_or("session");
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
            let snap = app.panel_plugin_data.get(&keys, &scope);
            Ok(match snap {
                Some(snap) => json!({
                    "scope": scope.label(),
                    "data": snap.data,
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
            let body = super::scripts_integration::read_json_bounded(resp, MAX_ACTION_RESPONSE_BYTES).await?;
            let result = body.get("output").cloned().unwrap_or(body);
            Ok(json!({
                "status": "ok",
                "result": result,
            }))
        }
        _ => Err(INVALID),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_plugin_ids_and_action_names() {
        assert!(valid_plugin_id("acemarke.session-docs"));
        assert!(valid_plugin_id("plannotator"));
        assert!(valid_plugin_id("neuralnomads.usd"));
        assert!(valid_plugin_id("my_org.tool_1"));
        assert!(!valid_plugin_id(""));
        assert!(!valid_plugin_id("../escape"));
        assert!(!valid_plugin_id("a..b"));
        assert!(!valid_plugin_id("Upper.case"));
        assert!(!valid_plugin_id("trailing."));

        assert!(valid_action_name("refresh"));
        assert!(valid_action_name("docs.open-file"));
        assert!(valid_action_name("inbox:mark_read"));
        assert!(!valid_action_name(""));
        assert!(!valid_action_name("1starts-digit"));
        assert!(!valid_action_name("has space"));
        assert!(!valid_action_name("a/b"));
    }

    #[test]
    fn store_replaces_clears_and_bounds_sessions() {
        let store = PluginDataStore::default();
        let (r1, _) = store.put("acemarke.docs", &Scope::Session("s1".into()), json!({"n": 1})).unwrap();
        let (r2, _) = store.put("acemarke.docs", &Scope::Session("s1".into()), json!({"n": 2})).unwrap();
        assert!(r2 > r1);
        assert_eq!(store.get(&["acemarke.docs"], &Scope::Session("s1".into())).unwrap().data, json!({"n": 2}));

        store.put("acemarke.docs", &Scope::Global, json!({"pending": 3})).unwrap();
        assert_eq!(store.get(&["acemarke.docs"], &Scope::Global).unwrap().data, json!({"pending": 3}));

        // Clearing via null deletes only the targeted scope.
        store.put("acemarke.docs", &Scope::Session("s1".into()), Value::Null).unwrap();
        assert!(store.get(&["acemarke.docs"], &Scope::Session("s1".into())).is_none());
        assert!(store.get(&["acemarke.docs"], &Scope::Global).is_some());

        // Oversized snapshot is rejected.
        let huge = json!({"blob": "x".repeat(MAX_SNAPSHOT_BYTES + 1)});
        assert_eq!(store.put("acemarke.docs", &Scope::Global, huge), Err(LIMIT));

        // Evicts oldest sessions past MAX_SESSIONS_PER_PLUGIN.
        for i in 0..(MAX_SESSIONS_PER_PLUGIN + 4) {
            store.put("acemarke.docs", &Scope::Session(format!("s{i}")), json!({"i": i})).unwrap();
        }
        assert!(store.get(&["acemarke.docs"], &Scope::Session("s0".into())).is_none());
        assert!(store.get(&["acemarke.docs"], &Scope::Session(format!("s{}", MAX_SESSIONS_PER_PLUGIN + 3))).is_some());
    }

    #[tokio::test]
    async fn rpc_events_http_push_and_plugin_calls_work_end_to_end() {
        use axum::{Json, Router, extract::Request, http::StatusCode, routing::any};
        use std::sync::Mutex as StdMutex;

        let root = crate::shared::test_dir("plugin-data");
        let project_dir = root.join("project");
        let data_dir = root.join("data");
        std::fs::create_dir_all(&project_dir).unwrap();
        std::fs::create_dir_all(&data_dir).unwrap();
        let proj_str = project_dir.to_string_lossy().into_owned();
        let rpc_calls = Arc::new(StdMutex::new(Vec::<(String, Value)>::new()));
        let rpc_calls_srv = rpc_calls.clone();
        let proj_srv = proj_str.clone();

        let mock = Router::new().fallback(any(move |req: Request| {
            let rpc_calls = rpc_calls_srv.clone();
            let proj = proj_srv.clone();
            async move {
                let path = req.uri().path().to_owned();
                let bytes = axum::body::to_bytes(req.into_body(), 1024 * 1024).await.unwrap_or_default();
                let body: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
                if path == "/api/session/ses_1" {
                    return Json(json!({ "data": { "id": "ses_1", "location": { "directory": proj } } }));
                }
                if path.starts_with("/api/rpc/") {
                    rpc_calls.lock().unwrap().push((path, body));
                    return Json(json!({ "output": { "refreshed": true, "count": 4 } }));
                }
                Json(json!({}))
            }
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let native_addr = listener.local_addr().unwrap();
        let native_task = tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });

        let auth = crate::auth::Auth::new(crate::auth::Settings {
            username: crate::auth::DEFAULT_USERNAME.into(),
            password: Some("test-pass".into()),
            file: None,
            cookie: crate::auth::DEFAULT_COOKIE.into(),
            token: false,
            managed_local: false,
            skip: true,
            idle: std::time::Duration::from_secs(3600),
            absolute: std::time::Duration::from_secs(7200),
        })
        .unwrap();
        let settings =
            crate::settings::Settings::new(crate::settings::document::Location::resolve(&data_dir.to_string_lossy()));
        let (tx, _rx) = tokio::sync::mpsc::channel(8);
        let app = Arc::new(crate::App::new(
            auth,
            0,
            data_dir,
            root.clone(),
            false,
            settings,
            json!({}),
            crate::opencode::Native::test_connection(native_addr),
            std::path::PathBuf::new(),
            None,
            crate::files::watch::Watches::new(tx),
        ));
        let ws_uuid = uuid::Uuid::new_v4();
        app.inner.lock().unwrap().workspaces.push(crate::Workspace {
            id: ws_uuid,
            request_id: None,
            path: project_dir.clone(),
            name: Some("test".into()),
            status: "ready",
            proxy_path: format!("/workspaces/{ws_uuid}/instance"),
            binary_id: std::path::PathBuf::new(),
            binary_label: "opencode".into(),
            created_at: crate::now(),
            updated_at: crate::now(),
            location: json!({ "directory": project_dir }),
            temporary: None,
        });
        let ws_id = ws_uuid.to_string();

        let (mut record, _) = super::super::scripts_integration::parse_panel_bundle(&json!({
            "manifest": {
                "id": "acemarke.session-docs",
                "name": "Session Docs",
                "version": "1.0.0",
                "apiVersion": 1,
                "author": "Mark Erikson",
                "license": "MIT",
                "repository": "https://github.com/markerikson/session-docs",
                "permissions": ["session.context", "plugin.data", "plugin.actions"]
            },
            "files": { "init.tsx": "module.exports = { render() { return null; } };" }
        }))
        .unwrap();
        let digest = record.digest.clone();
        record.plugin_id = Some("acemarke.session-docs".into());
        super::super::scripts::store(&app, record, None).unwrap();

        // Enable the package.
        let principal = Principal(tokio_util::sync::CancellationToken::new());
        let http_router = super::super::routes().layer(Extension(principal)).with_state(app.clone());
        let api_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api_addr = api_listener.local_addr().unwrap();
        let api_task = tokio::spawn(async move { axum::serve(api_listener, http_router).await.unwrap() });
        let client = reqwest::Client::builder().no_proxy().build().unwrap();

        let enable = client
            .patch(format!("http://{api_addr}/api/panel-scripts/acemarke.session-docs"))
            .json(&json!({ "digest": digest, "enabled": true }))
            .send()
            .await
            .unwrap();
        assert_eq!(enable.status(), StatusCode::OK);

        // 1. Ingest a session snapshot from an upstream OpenCode plugin RPC event.
        assert!(ingest_rpc_event(
            &app,
            &json!({
                "type": "rpc.acemarke.session-docs.panel_data",
                "data": { "sessionID": "ses_1", "data": { "handoffs": 2 } }
            })
        ));
        // Unrelated RPC events are not consumed.
        assert!(!ingest_rpc_event(&app, &json!({ "type": "rpc.neuralnomads.blender.status_changed", "data": {} })));

        // 2. Panel reads the session snapshot via POST /call plugin.getData.
        let session_read = client
            .post(format!("http://{api_addr}/api/panel-scripts/acemarke.session-docs/call"))
            .json(&json!({
                "instanceId": ws_id,
                "digest": digest,
                "sessionID": "ses_1",
                "method": "plugin.getData",
                "input": { "scope": "session" }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(session_read.status(), StatusCode::OK);
        let session_body: Value = session_read.json().await.unwrap();
        assert_eq!(session_body["data"], json!({ "handoffs": 2 }));

        // 3. Push a global snapshot via authenticated PUT /api/panel-scripts/{id}/data.
        let put_global = client
            .put(format!("http://{api_addr}/api/panel-scripts/acemarke.session-docs/data"))
            .json(&json!({ "scope": "global", "data": { "inbox": 3 } }))
            .send()
            .await
            .unwrap();
        assert_eq!(put_global.status(), StatusCode::OK);

        // Read global snapshot via POST /call plugin.getData (no sessionID needed).
        let global_read = client
            .post(format!("http://{api_addr}/api/panel-scripts/acemarke.session-docs/call"))
            .json(&json!({
                "instanceId": ws_id,
                "digest": digest,
                "method": "plugin.getData",
                "input": { "scope": "global" }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(global_read.status(), StatusCode::OK);
        let global_body: Value = global_read.json().await.unwrap();
        assert_eq!(global_body["data"], json!({ "inbox": 3 }));

        // 4. Invoke a declared action on the bound OpenCode plugin.
        let action_resp = client
            .post(format!("http://{api_addr}/api/panel-scripts/acemarke.session-docs/call"))
            .json(&json!({
                "instanceId": ws_id,
                "digest": digest,
                "sessionID": "ses_1",
                "method": "plugin.action",
                "input": { "action": "refresh", "payload": { "full": true } }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(action_resp.status(), StatusCode::OK);
        let action_body: Value = action_resp.json().await.unwrap();
        assert_eq!(action_body, json!({ "status": "ok", "result": { "refreshed": true, "count": 4 } }));
        let calls = rpc_calls.lock().unwrap().clone();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, "/api/rpc/acemarke.session-docs/panelAction");
        assert_eq!(calls[0].1["input"]["action"], "refresh");
        assert_eq!(calls[0].1["input"]["payload"], json!({ "full": true }));

        api_task.abort();
        native_task.abort();
        let _ = std::fs::remove_dir_all(&root);
    }
}
