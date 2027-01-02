use super::State as UsageState;
use crate::{App, Workspace, auth::Principal, opencode::Native};
use axum::{
    Extension, Json, Router,
    extract::{Request, State},
    http::{Method, StatusCode as Status, header},
    response::{IntoResponse, Response},
    routing::any,
};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

mod margin;
mod policy_and_routes;
mod quota_and_contracts;
mod rotation_and_fences;
mod turn_recovery;
mod usage_reads;

struct TempDir(PathBuf);
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct MockState {
    directory: String,
    provider: String,
    model: String,
    integration: String,
    order: Vec<String>,
    entries: Vec<Value>,
    needs_auth: HashSet<String>,
    fail_activation: bool,
    activate_status: Status,
    activate_release: Option<Arc<tokio::sync::Notify>>,
    activate_received: Option<Arc<std::sync::atomic::AtomicBool>>,
    activate_seen: Option<Arc<tokio::sync::Notify>>,
    fail_native: bool,
    calls: Vec<String>,
    quota_calls: Vec<String>,
    quota_responses: HashMap<String, (u16, Value)>,
    quota_delay: Duration,
    /// Accounts whose usage call never answers.
    quota_hang: HashSet<String>,
    credential_hold: Option<(usize, Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>)>,
    plugin_response: Option<(Status, Value)>,
    /// The next plugin Usage read says it arrived, then waits to be released.
    plugin_hold: Option<(Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>)>,
    /// Bodies posted to a conversation's `synthetic` route.
    synthetics: Vec<Value>,
    fail_synthetic: bool,
    /// An earlier restart at once, refused again, precedes the failed turn.
    restarted_once: bool,
    /// Conversations are a subagent's.
    subagent: bool,
    fail_inbox: bool,
    /// The next quota call says it arrived, then waits to be released.
    quota_hold: Option<(Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>)>,
}

fn codex_entry(id: &str, active: bool, label: &str) -> Value {
    json!({
        "id": id,
        "integrationID": "openai",
        "label": label,
        "active": active,
        "value": {
            "type": "oauth",
            "methodID": "chatgpt-browser",
            "access": format!("secret-access-{id}"),
            "refresh": format!("secret-refresh-{id}"),
            "expires": crate::shared::now_ms() + 3_600_000,
            "metadata": {
                "accountID": format!("acct-{id}"),
                "email": format!("{id}@example.com"),
            }
        }
    })
}

fn go_key_entry(integration: &str, id: &str, active: bool) -> Value {
    json!({
        "id": id,
        "integrationID": integration,
        "label": id,
        "active": active,
        "value": {
            "type": "key",
            "key": format!("secret-{id}"),
        }
    })
}

fn codex_usage_payload(used: f64, reset_offset_ms: i64) -> Value {
    let reset_sec = ((crate::shared::now_ms() as i64 + reset_offset_ms) / 1000) as f64;
    json!({
        "rate_limit": {
            "allowed": used < 100.0,
            "limit_reached": used >= 100.0,
            "primary_window": {
                "used_percent": used,
                "limit_window_seconds": 18000,
                "reset_at": reset_sec
            }
        }
    })
}

fn go_usage_payload(used: f64) -> Value {
    json!({
        "usage": {
            "rolling": {
                "status": if used >= 100.0 { "rate-limited" } else { "ok" },
                "percent": used,
                "resetInSec": 3600
            }
        }
    })
}

async fn fake_native(State(state): State<Arc<Mutex<MockState>>>, req: Request) -> Response {
    let method = req.method().clone();
    let path = req.uri().path().to_owned();
    let query_dir = req.uri().query().and_then(|q| {
        reqwest::Url::parse(&format!("http://localhost/?{q}"))
            .ok()?
            .query_pairs()
            .find(|(k, _)| k == "location[directory]")
            .map(|(_, v)| v.into_owned())
    });
    if path == "/api/rpc/provider-usage.agy-agent/read" {
        let (directory, response, hold) = {
            let mut s = state.lock().unwrap();
            s.calls.push(format!("{method} {path}"));
            (s.directory.clone(), s.plugin_response.clone(), s.plugin_hold.take())
        };
        if let Some((seen, release)) = hold {
            seen.notify_one();
            release.notified().await;
        }
        assert_eq!(method, Method::POST);
        assert_eq!(query_dir.as_deref(), Some(directory.as_str()));
        assert_eq!(req.headers()[header::CONTENT_TYPE], "application/json");
        assert!(req.headers()[header::AUTHORIZATION].to_str().unwrap().starts_with("Basic "));
        assert!(!req.headers().contains_key("x-codenomad-location"));
        let bytes = axum::body::to_bytes(req.into_body(), 4096).await.unwrap();
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body, json!({"input":{"modelId":"gemini-neon"}}));
        return response.map_or_else(
            || Status::NOT_FOUND.into_response(),
            |(status, value)| (status, Json(value)).into_response(),
        );
    }
    if method == Method::POST && path.starts_with("/api/credential/") && path.ends_with("/activate") {
        let (release, received, seen) = {
            let mut s = state.lock().unwrap();
            s.calls.push(format!("{method} {path}"));
            (s.activate_release.clone(), s.activate_received.clone(), s.activate_seen.clone())
        };
        if let Some(flag) = received {
            flag.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        if let Some(release) = release {
            if let Some(notify) = seen {
                notify.notify_one();
            }
            let _ = tokio::time::timeout(Duration::from_secs(5), release.notified()).await;
        }
        let mut s = state.lock().unwrap();
        if s.fail_native {
            return (Status::INTERNAL_SERVER_ERROR, Json(json!({"error": "secret-upstream-detail"}))).into_response();
        }
        if s.fail_activation {
            return (Status::INTERNAL_SERVER_ERROR, Json(json!({"error": "secret-provider-error"}))).into_response();
        }
        let status = s.activate_status;
        let id = path.trim_start_matches("/api/credential/").trim_end_matches("/activate").to_owned();
        s.order.retain(|item| item != &id);
        s.order.insert(0, id.clone());
        for entry in &mut s.entries {
            entry["active"] = json!(entry["id"] == id);
        }
        return status.into_response();
    }
    if method == Method::POST && path.ends_with("/synthetic") {
        let bytes = axum::body::to_bytes(req.into_body(), 4096).await.unwrap();
        let mut s = state.lock().unwrap();
        if s.fail_synthetic {
            return Status::INTERNAL_SERVER_ERROR.into_response();
        }
        s.synthetics.push(serde_json::from_slice(&bytes).unwrap());
        return Json(json!({})).into_response();
    }
    if method == Method::GET && path == "/api/credential" {
        let (body, hold) = {
            let mut s = state.lock().unwrap();
            s.calls.push("GET /api/credential".into());
            if s.fail_native {
                return (Status::INTERNAL_SERVER_ERROR, Json(json!({"error":"secret-upstream-detail"})))
                    .into_response();
            }
            let count = s.calls.iter().filter(|call| *call == "GET /api/credential").count();
            let hold = s.credential_hold.as_ref().filter(|(at, _, _)| *at == count).cloned();
            (json!({"data":s.entries}), hold)
        };
        if let Some((_, captured, release)) = hold {
            captured.notify_one();
            release.notified().await;
        }
        return Json(body).into_response();
    }
    let mut s = state.lock().unwrap();
    s.calls.push(format!("{method} {path}"));
    if s.fail_native && path != "/api/location" && path != "/api/worktree" {
        return (Status::INTERNAL_SERVER_ERROR, Json(json!({"error": "secret-upstream-detail"}))).into_response();
    }
    match (method, path.as_str()) {
        (Method::GET, "/api/location") => Json(json!({
            "directory": s.directory,
            "project": {"id": "prj_test", "directory": s.directory, "canonical": s.directory}
        }))
        .into_response(),
        (Method::GET, "/api/worktree") => Json(json!([{"directory": s.directory}])).into_response(),
        (Method::PUT, p) if p.ends_with("/environment") => Status::NO_CONTENT.into_response(),
        (Method::GET, p) if p.ends_with("/inbox") && s.fail_inbox => Status::INTERNAL_SERVER_ERROR.into_response(),
        (Method::GET, p) if p.ends_with("/inbox") => Json(json!({"data": []})).into_response(),
        (Method::GET, p) if p.ends_with("/message") => {
            let mut data = vec![json!({"id": "msg_2", "type": "assistant", "error": {"type": "provider.quota"}})];
            if s.restarted_once {
                data.push(
                    json!({"id": "msg_1", "type": "synthetic", "metadata": {"source": "codenomad.quota-restart"}}),
                );
            }
            Json(json!({"data": data})).into_response()
        }
        (Method::GET, p) if p.starts_with("/api/session/") => Json(json!({
            "data": {
                "id": p.trim_start_matches("/api/session/"),
                "parentID": s.subagent.then_some("ses_parent"),
                "projectID": "prj_test",
                "location": {"directory": s.directory},
                "model": {"providerID": s.provider, "id": s.model},
                "time": {"created": 1}
            }
        }))
        .into_response(),
        (Method::GET, p) if p.starts_with("/api/provider/") => {
            let pid = p.trim_start_matches("/api/provider/");
            Json(json!({
                "location": {"directory": s.directory},
                "data": {"id": pid, "integrationID": s.integration, "name": "Fixture"}
            }))
            .into_response()
        }
        (Method::GET, p) if p.starts_with("/api/integration/") => {
            let iid = p.trim_start_matches("/api/integration/");
            let connections: Vec<Value> = s
                .order
                .iter()
                .filter_map(|id| {
                    let entry = s.entries.iter().find(|e| e["id"] == *id && e["integrationID"] == iid)?;
                    let mut conn = json!({
                        "type": "credential",
                        "id": id,
                        "label": entry["label"],
                        "method": if entry["value"]["type"] == "key" { "key" } else { "oauth" },
                    });
                    if s.needs_auth.contains(id) {
                        conn["status"] = json!({"status": "needs_auth", "message": "private-auth-error"});
                    }
                    Some(conn)
                })
                .collect();
            Json(json!({
                "location": {"directory": query_dir.as_deref().unwrap_or(&s.directory)},
                "data": {"id": iid, "name": "Fixture", "methods": [], "connections": connections}
            }))
            .into_response()
        }
        _ => Status::NOT_FOUND.into_response(),
    }
}

async fn fake_quota_upstream(State(state): State<Arc<Mutex<MockState>>>, req: Request) -> Response {
    let auth = req.headers().get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).unwrap_or("").to_owned();
    let account = req.headers().get("chatgpt-account-id").and_then(|v| v.to_str().ok()).unwrap_or("").to_owned();
    let key = if !account.is_empty() { account } else { auth.strip_prefix("Bearer ").unwrap_or(&auth).to_owned() };
    let (delay, result, hold) = {
        let mut s = state.lock().unwrap();
        s.quota_calls.push(key.clone());
        let delay = if s.quota_hang.contains(&key) { Duration::from_secs(3600) } else { s.quota_delay };
        (delay, s.quota_responses.get(&key).cloned(), s.quota_hold.take())
    };
    if let Some((seen, release)) = hold {
        seen.notify_one();
        release.notified().await;
    }
    if !delay.is_zero() {
        tokio::time::sleep(delay).await;
    }
    match result {
        Some((status, body)) => (Status::from_u16(status).unwrap(), Json(body)).into_response(),
        None => (Status::SERVICE_UNAVAILABLE, Json(json!({"error": "unavailable"}))).into_response(),
    }
}

struct TestHarness {
    _dir: TempDir,
    app: Arc<App>,
    workspace_id: String,
    directory: String,
    state: Arc<Mutex<MockState>>,
    endpoint: Arc<crate::opencode::Endpoint>,
    principal: Principal,
}

async fn setup_harness(integration: &str, provider: &str, entries: Vec<Value>) -> TestHarness {
    setup_harness_with_timeout(integration, provider, entries, Duration::from_secs(15)).await
}

async fn setup_harness_with_timeout(
    integration: &str,
    provider: &str,
    entries: Vec<Value>,
    preflight_timeout: Duration,
) -> TestHarness {
    let dir = TempDir(crate::shared::test_dir("provider-accounts-selection"));
    let project = dir.0.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let root = dunce::canonicalize(&project).unwrap();
    let directory = root.to_string_lossy().into_owned();
    let order = entries.iter().filter_map(|e| e["id"].as_str().map(str::to_owned)).collect();
    let state = Arc::new(Mutex::new(MockState {
        directory: directory.clone(),
        provider: provider.into(),
        model: "model-1".into(),
        integration: integration.into(),
        order,
        entries,
        needs_auth: HashSet::new(),
        fail_activation: false,
        activate_status: Status::NO_CONTENT,
        activate_release: None,
        activate_received: None,
        activate_seen: None,
        fail_native: false,
        calls: Vec::new(),
        quota_calls: Vec::new(),
        quota_responses: HashMap::new(),
        quota_delay: Duration::ZERO,
        quota_hang: HashSet::new(),
        credential_hold: None,
        plugin_response: None,
        plugin_hold: None,
        synthetics: Vec::new(),
        fail_synthetic: false,
        restarted_once: false,
        subagent: false,
        fail_inbox: false,
        quota_hold: None,
    }));
    let native_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let native_addr = native_listener.local_addr().unwrap();
    let native_router = Router::new().fallback(any(fake_native)).with_state(Arc::clone(&state));
    tokio::spawn(async move {
        let _ = axum::serve(native_listener, native_router).await;
    });

    let quota_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let quota_addr = quota_listener.local_addr().unwrap();
    let quota_router = Router::new().fallback(any(fake_quota_upstream)).with_state(Arc::clone(&state));
    tokio::spawn(async move {
        let _ = axum::serve(quota_listener, quota_router).await;
    });

    let auth = crate::auth::Auth::new(crate::auth::Settings {
        username: "codenomad".into(),
        password: None,
        file: None,
        cookie: crate::auth::DEFAULT_COOKIE.into(),
        token: false,
        managed_local: false,
        skip: true,
        idle: Duration::from_secs(60),
        absolute: Duration::from_secs(60),
    })
    .unwrap();
    let (tx, _rx) = tokio::sync::mpsc::channel(4);
    let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
        dir.0.join("config.yaml").to_str().unwrap(),
    ));
    let native = Native::test_connection(native_addr);
    let endpoint = native.endpoint().unwrap();
    let mut app = App::new(
        auth,
        0,
        dir.0.clone(),
        root.clone(),
        false,
        settings,
        Value::Null,
        native,
        PathBuf::new(),
        None,
        crate::files::watch::Watches::new(tx),
    );
    app.provider_usage = Arc::new(UsageState::with_test_accounts_timeout(
        reqwest::Url::parse(&format!("http://{quota_addr}/")).unwrap(),
        Duration::ZERO,
        preflight_timeout,
    ));
    let ws_id = Uuid::new_v4();
    app.inner.lock().unwrap().workspaces.push(Workspace {
        id: ws_id,
        request_id: None,
        path: root,
        name: Some("project".into()),
        status: "ready",
        proxy_path: format!("/workspaces/{ws_id}/instance"),
        binary_id: PathBuf::new(),
        binary_label: "opencode".into(),
        created_at: "2026-01-01T00:00:00.000Z".into(),
        updated_at: "2026-01-01T00:00:00.000Z".into(),
        location: json!({"directory": directory}),
        temporary: None,
    });
    TestHarness {
        _dir: dir,
        app: Arc::new(app),
        workspace_id: ws_id.to_string(),
        directory,
        state,
        endpoint,
        principal: Principal(CancellationToken::new()),
    }
}

async fn send_route(
    app: Arc<App>,
    principal: Principal,
    method: Method,
    uri: &str,
    body: Option<Value>,
) -> (Status, String, Value) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let router = super::routes().layer(Extension(principal)).with_state(app);
    let task = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let mut req = client.request(method, format!("http://{addr}{uri}"));
    if let Some(payload) = body {
        req = req.header(header::CONTENT_TYPE, "application/json").body(payload.to_string());
    }
    let response = req.send().await.unwrap();
    let status = response.status();
    let cc = response.headers().get(header::CACHE_CONTROL).and_then(|v| v.to_str().ok()).unwrap_or("").to_owned();
    let bytes = response.bytes().await.unwrap();
    task.abort();
    let json: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, cc, json)
}
