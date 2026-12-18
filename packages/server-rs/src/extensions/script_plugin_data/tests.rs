use std::sync::Arc;

use axum::Extension;
use serde_json::{Value, json};

use super::super::LIMIT;
use super::{
    PluginDataStore, ingest_rpc_event,
    store::{MAX_PLUGINS, MAX_SESSIONS_PER_PLUGIN, MAX_SNAPSHOT_BYTES, Scope},
    valid_action_name, valid_plugin_id,
};
use crate::auth::Principal;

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
fn snapshot_reads_keep_the_active_session_in_the_lru() {
    let store = PluginDataStore::default();
    let session = |i: usize| Scope::Session(format!("s{i}"));
    for i in 0..MAX_SESSIONS_PER_PLUGIN {
        store.put("demo.docs", &session(i), json!(i)).unwrap();
    }
    assert!(store.get("demo.docs", &session(0)).is_some());
    store.put("demo.docs", &session(MAX_SESSIONS_PER_PLUGIN), json!(42)).unwrap();
    assert!(store.get("demo.docs", &session(0)).is_some(), "the most recently read snapshot was evicted");
    assert!(store.get("demo.docs", &session(1)).is_none());
}

#[test]
fn snapshot_reads_keep_recent_plugins_but_misses_do_not() {
    let store = PluginDataStore::default();
    for i in 0..MAX_PLUGINS {
        store.put(&format!("demo.{i}"), &Scope::Global, json!(i)).unwrap();
    }
    assert!(store.get("demo.0", &Scope::Global).is_some());
    assert!(store.get("demo.1", &Scope::Session("missing".into())).is_none());
    store.put("demo.new", &Scope::Global, json!(42)).unwrap();
    assert!(store.get("demo.0", &Scope::Global).is_some());
    assert!(store.get("demo.1", &Scope::Global).is_none());
}

#[test]
fn store_replaces_clears_and_bounds_sessions() {
    let store = PluginDataStore::default();
    let (r1, _) = store.put("acemarke.docs", &Scope::Session("s1".into()), json!({"n": 1})).unwrap();
    let (r2, _) = store.put("acemarke.docs", &Scope::Session("s1".into()), json!({"n": 2})).unwrap();
    assert!(r2 > r1);
    assert_eq!(store.get("acemarke.docs", &Scope::Session("s1".into())).unwrap().to_value(), json!({"n": 2}));

    store.put("acemarke.docs", &Scope::Global, json!({"pending": 3})).unwrap();
    assert_eq!(store.get("acemarke.docs", &Scope::Global).unwrap().to_value(), json!({"pending": 3}));

    // Clearing via null deletes only the targeted scope and prunes emptied slots without allocating.
    store.put("acemarke.docs", &Scope::Session("s1".into()), Value::Null).unwrap();
    assert!(store.get("acemarke.docs", &Scope::Session("s1".into())).is_none());
    assert!(store.get("acemarke.docs", &Scope::Global).is_some());
    for i in 0..(MAX_PLUGINS + 10) {
        store.put(&format!("ghost.{i}"), &Scope::Global, Value::Null).unwrap();
    }
    assert!(store.get("acemarke.docs", &Scope::Global).is_some(), "null clears must not evict live plugins");

    // Oversized snapshot is rejected.
    let huge = json!({"blob": "x".repeat(MAX_SNAPSHOT_BYTES + 1)});
    assert_eq!(store.put("acemarke.docs", &Scope::Global, huge), Err(LIMIT));

    // Evicts oldest sessions past MAX_SESSIONS_PER_PLUGIN.
    for i in 0..(MAX_SESSIONS_PER_PLUGIN + 4) {
        store.put("acemarke.docs", &Scope::Session(format!("s{i}")), json!({"i": i})).unwrap();
    }
    assert!(store.get("acemarke.docs", &Scope::Session("s0".into())).is_none());
    assert!(store.get("acemarke.docs", &Scope::Session(format!("s{}", MAX_SESSIONS_PER_PLUGIN + 3))).is_some());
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

    // Disabled package rejects PUT /data.
    let put_disabled = client
        .put(format!("http://{api_addr}/api/panel-scripts/acemarke.session-docs/data"))
        .json(&json!({ "scope": "global", "data": { "inbox": 1 } }))
        .send()
        .await
        .unwrap();
    assert_eq!(put_disabled.status(), StatusCode::FORBIDDEN);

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

    // 5. Reject non-string scope values on plugin.getData and ignore uninstalled plugin RPC pushes.
    let bad_scope = client
        .post(format!("http://{api_addr}/api/panel-scripts/acemarke.session-docs/call"))
        .json(&json!({
            "instanceId": ws_id,
            "digest": digest,
            "method": "plugin.getData",
            "input": { "scope": 123 }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_scope.status(), StatusCode::BAD_REQUEST);

    assert!(ingest_rpc_event(
        &app,
        &json!({
            "type": "rpc.uninstalled.plugin.panel_data",
            "data": { "scope": "global", "data": { "x": 1 } }
        })
    ));
    assert!(app.panel_plugin_data.get("uninstalled.plugin", &Scope::Global).is_none());

    api_task.abort();
    native_task.abort();
    let _ = std::fs::remove_dir_all(&root);
}
