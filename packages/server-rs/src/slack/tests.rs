use std::{
    collections::VecDeque,
    fs,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use axum::{
    Json, Router,
    body::Body,
    extract::{Path, Request},
    http::{HeaderMap, Method, StatusCode as Status, header},
    routing::{get, post, put},
};
use futures_util::{SinkExt, StreamExt};
use hyper::service::Service as _;
use serde_json::{Value, json};
use tokio::sync::Notify;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_util::sync::CancellationToken;

use super::*;
use crate::{App, Shared, Workspace, auth, auth::Principal, direct, opencode::Native};

pub(super) const VALID_BOT_TOKEN: &str = "xoxb-synthetic-codenomad-valid-bot-one";
pub(super) const VALID_BOT_TOKEN_2: &str = "xoxb-synthetic-codenomad-valid-bot-two";
const INVALID_BOT_TOKEN: &str = "xoxb-synthetic-codenomad-invalid-bot-x";

pub(super) const VALID_APP_TOKEN: &str = "xapp-synthetic-codenomad-valid-app-one";
pub(super) const VALID_APP_TOKEN_2: &str = "xapp-synthetic-codenomad-valid-app-two";
const INVALID_APP_TOKEN: &str = "xapp-synthetic-codenomad-invalid-app-x";

#[derive(Clone, Debug)]
pub(super) struct SentSlackMessage {
    pub(super) channel: String,
    pub(super) ts: String,
    pub(super) thread_ts: Option<String>,
    pub(super) text: String,
    /// `(button_text, action_id, value)` extracted from Block Kit `actions` blocks.
    pub(super) buttons: Vec<(String, String, String)>,
}

#[derive(Clone, Debug)]
pub(super) struct UpdatedSlackMessage {
    pub(super) channel: String,
    pub(super) ts: String,
    pub(super) text: String,
    pub(super) blocks: Vec<Value>,
}

pub(super) struct FakeSlackState {
    next_ts_seq: AtomicU64,
    outbound_frames: Mutex<VecDeque<Value>>,
    outbound_notify: Notify,
    acked_envelopes: Mutex<Vec<String>>,
    ack_notify: Notify,
    sent: Mutex<Vec<SentSlackMessage>>,
    sent_notify: Notify,
    updated: Mutex<Vec<UpdatedSlackMessage>>,
    updated_notify: Notify,
    pub(super) auth_test_count: AtomicU64,
    pub(super) open_count: AtomicU64,
    pub(super) ws_connections: AtomicU64,
    ws_conn_notify: Notify,
    pub(super) fail_open_unauthorized: AtomicBool,
}

impl Default for FakeSlackState {
    fn default() -> Self {
        Self {
            next_ts_seq: AtomicU64::new(100),
            outbound_frames: Mutex::new(VecDeque::new()),
            outbound_notify: Notify::new(),
            acked_envelopes: Mutex::new(Vec::new()),
            ack_notify: Notify::new(),
            sent: Mutex::new(Vec::new()),
            sent_notify: Notify::new(),
            updated: Mutex::new(Vec::new()),
            updated_notify: Notify::new(),
            auth_test_count: AtomicU64::new(0),
            open_count: AtomicU64::new(0),
            ws_connections: AtomicU64::new(0),
            ws_conn_notify: Notify::new(),
            fail_open_unauthorized: AtomicBool::new(false),
        }
    }
}

impl FakeSlackState {
    pub(super) fn push_frame(&self, frame: Value) {
        self.outbound_frames.lock().unwrap().push_back(frame);
        self.outbound_notify.notify_waiters();
    }

    pub(super) async fn wait_ws_connections(&self, expected: u64) {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let notified = self.ws_conn_notify.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                if self.ws_connections.load(Ordering::SeqCst) >= expected {
                    return;
                }
                notified.await;
            }
        })
        .await
        .expect("timed out waiting for synthetic Slack Socket Mode connection")
    }

    pub(super) async fn wait_ack(&self, envelope_id: &str) {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let notified = self.ack_notify.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                if self.acked_envelopes.lock().unwrap().iter().any(|id| id == envelope_id) {
                    return;
                }
                notified.await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("timed out waiting for Socket Mode ack of {envelope_id}"))
    }

    pub(super) async fn wait_sent_count(&self, expected: usize) -> Vec<SentSlackMessage> {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let notified = self.sent_notify.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                {
                    let list = self.sent.lock().unwrap();
                    if list.len() >= expected {
                        return list.clone();
                    }
                }
                notified.await;
            }
        })
        .await
        .expect("timed out waiting for synthetic Slack chat.postMessage")
    }

    pub(super) async fn wait_updated_count(&self, expected: usize) -> Vec<UpdatedSlackMessage> {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let notified = self.updated_notify.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                {
                    let list = self.updated.lock().unwrap();
                    if list.len() >= expected {
                        return list.clone();
                    }
                }
                notified.await;
            }
        })
        .await
        .expect("timed out waiting for synthetic Slack chat.update")
    }
}

#[derive(Clone, Debug)]
pub(super) struct PromptCall {
    pub(super) session_id: String,
    pub(super) body: Value,
}

#[derive(Default)]
pub(super) struct FakeOpenCode {
    pub(super) prompts: Mutex<Vec<PromptCall>>,
    prompts_notify: Notify,
    pub(super) env_put_gate: Mutex<Option<(tokio::sync::oneshot::Sender<()>, tokio::sync::oneshot::Receiver<()>)>>,
}

impl FakeOpenCode {
    pub(super) async fn wait_prompt_count(&self, expected: usize) -> Vec<PromptCall> {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let notified = self.prompts_notify.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                {
                    let list = self.prompts.lock().unwrap();
                    if list.len() >= expected {
                        return list.clone();
                    }
                }
                notified.await;
            }
        })
        .await
        .expect("timed out waiting for synthetic OpenCode prompt")
    }
}

pub(super) struct TestHarness {
    pub(super) app: Shared,
    pub(super) sl: Arc<FakeSlackState>,
    pub(super) oc: Arc<FakeOpenCode>,
    pub(super) forms: Arc<direct::form_fixture::FakeForms>,
    pub(super) data_dir: std::path::PathBuf,
    servers: Vec<tokio::task::JoinHandle<()>>,
}

impl Drop for TestHarness {
    fn drop(&mut self) {
        for handle in &self.servers {
            handle.abort();
        }
    }
}

fn bearer_token(headers: &HeaderMap) -> &str {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
        .unwrap_or("")
}

fn extract_buttons(body: &Value) -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    let Some(blocks) = body.get("blocks").and_then(Value::as_array) else {
        return out;
    };
    for block in blocks {
        if block.get("type").and_then(Value::as_str) != Some("actions") {
            continue;
        }
        let Some(elements) = block.get("elements").and_then(Value::as_array) else {
            continue;
        };
        for elem in elements {
            if elem.get("type").and_then(Value::as_str) == Some("button") {
                let label = elem["text"]["text"].as_str().unwrap_or("").to_owned();
                let action_id = elem["action_id"].as_str().unwrap_or("").to_owned();
                let value = elem["value"].as_str().unwrap_or("").to_owned();
                out.push((label, action_id, value));
            }
        }
    }
    out
}

pub(super) async fn setup(name: &str) -> TestHarness {
    let root = crate::shared::test_dir(name);
    let opened = root.join("workspace");
    fs::create_dir_all(&opened).unwrap();
    let dir_str = opened.to_string_lossy().into_owned();

    // 1. Fake OpenCode server.
    let oc = Arc::new(FakeOpenCode::default());
    let oc_env = oc.clone();
    let oc_prompt = oc.clone();
    let dir_for_session = dir_str.clone();
    let oc_router = Router::new()
        .route(
            "/api/session/{id}",
            get(move |Path(id): Path<String>| {
                let dir = dir_for_session.clone();
                async move {
                    if id.starts_with("ses_sl_") {
                        (
                            Status::OK,
                            Json(json!({
                                "data": {
                                    "id": id,
                                    "time": { "created": 1_700_000_000_000u64 },
                                    "location": { "directory": dir },
                                }
                            })),
                        )
                    } else {
                        (Status::NOT_FOUND, Json(json!({ "_tag": "SessionNotFoundError", "sessionID": id })))
                    }
                }
            }),
        )
        .route(
            "/api/session/{id}/environment",
            put(move |Path(_id): Path<String>, Json(_body): Json<Value>| {
                let oc_env = oc_env.clone();
                async move {
                    let gate = oc_env.env_put_gate.lock().unwrap().take();
                    if let Some((entered, release)) = gate {
                        let _ = entered.send(());
                        let _ = release.await;
                    }
                    (Status::OK, Json(json!({ "ok": true })))
                }
            }),
        )
        .route(
            "/api/session/{id}/prompt",
            post(move |Path(id): Path<String>, Json(body): Json<Value>| {
                let oc_prompt = oc_prompt.clone();
                async move {
                    oc_prompt.prompts.lock().unwrap().push(PromptCall { session_id: id, body });
                    oc_prompt.prompts_notify.notify_waiters();
                    (Status::OK, Json(json!({ "ok": true })))
                }
            }),
        );
    let forms = Arc::new(direct::form_fixture::FakeForms::default());
    let oc_router = oc_router.merge(forms.clone().routes());
    let oc_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let oc_addr = oc_listener.local_addr().unwrap();
    let oc_server = tokio::spawn(async move {
        let _ = axum::serve(oc_listener, oc_router).await;
    });

    // 2. Fake Slack Socket Mode WebSocket server.
    let sl = Arc::new(FakeSlackState::default());
    let ws_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ws_addr = ws_listener.local_addr().unwrap();
    let ws_url = format!("ws://{ws_addr}/link");
    let sl_ws = sl.clone();
    let ws_server = tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = ws_listener.accept().await else {
                break;
            };
            let sl = sl_ws.clone();
            tokio::spawn(async move {
                let Ok(ws) = tokio_tungstenite::accept_async(stream).await else {
                    return;
                };
                let (mut sink, mut source) = ws.split();
                let hello = json!({ "type": "hello", "num_connections": 1 }).to_string();
                if sink.send(WsMessage::Text(hello.into())).await.is_err() {
                    return;
                }
                sl.ws_connections.fetch_add(1, Ordering::SeqCst);
                sl.ws_conn_notify.notify_waiters();

                let sl_read = sl.clone();
                let reader = tokio::spawn(async move {
                    while let Some(Ok(msg)) = source.next().await {
                        if let WsMessage::Text(ref txt) = msg
                            && let Ok(val) = serde_json::from_str::<Value>(txt)
                            && let Some(env_id) = val.get("envelope_id").and_then(Value::as_str)
                        {
                            sl_read.acked_envelopes.lock().unwrap().push(env_id.to_owned());
                            sl_read.ack_notify.notify_waiters();
                        } else if matches!(msg, WsMessage::Close(_)) {
                            break;
                        }
                    }
                });

                loop {
                    let notified = sl.outbound_notify.notified();
                    tokio::pin!(notified);
                    notified.as_mut().enable();
                    let next = sl.outbound_frames.lock().unwrap().pop_front();
                    if let Some(frame) = next {
                        let is_disconnect = frame.get("type").and_then(Value::as_str) == Some("disconnect");
                        if sink.send(WsMessage::Text(frame.to_string().into())).await.is_err() {
                            break;
                        }
                        if is_disconnect {
                            let _ = sink.close().await;
                            break;
                        }
                        continue;
                    }
                    if reader.is_finished() {
                        break;
                    }
                    notified.await;
                }
                reader.abort();
            });
        }
    });

    // 3. Fake Slack Web API HTTP server.
    let sl_auth = sl.clone();
    let sl_open = sl.clone();
    let sl_post = sl.clone();
    let sl_update = sl.clone();
    let ws_url_for_open = ws_url.clone();
    let sl_router = Router::new()
        .route(
            "/auth.test",
            post(move |headers: HeaderMap| {
                let sl = sl_auth.clone();
                async move {
                    sl.auth_test_count.fetch_add(1, Ordering::SeqCst);
                    let token = bearer_token(&headers);
                    if token == VALID_BOT_TOKEN {
                        (
                            Status::OK,
                            Json(json!({
                                "ok": true,
                                "team_id": "T11111111",
                                "team": "CodeNomad Test",
                                "user_id": "U0BOT0001",
                                "bot_id": "B0BOT0001"
                            })),
                        )
                    } else if token == VALID_BOT_TOKEN_2 {
                        (
                            Status::OK,
                            Json(json!({
                                "ok": true,
                                "team_id": "T22222222",
                                "team": "CodeNomad Two",
                                "user_id": "U0BOT0002",
                                "bot_id": "B0BOT0002"
                            })),
                        )
                    } else {
                        // Deliberately echo token in error string to prove redaction scrubs it.
                        (Status::OK, Json(json!({ "ok": false, "error": format!("invalid_auth:{token}") })))
                    }
                }
            }),
        )
        .route(
            "/apps.connections.open",
            post(move |headers: HeaderMap| {
                let sl = sl_open.clone();
                let url = ws_url_for_open.clone();
                async move {
                    let token = bearer_token(&headers);
                    sl.open_count.fetch_add(1, Ordering::SeqCst);
                    let valid = token == VALID_APP_TOKEN || token == VALID_APP_TOKEN_2;
                    if !valid || sl.fail_open_unauthorized.load(Ordering::SeqCst) {
                        return (Status::OK, Json(json!({ "ok": false, "error": format!("invalid_auth:{token}") })));
                    }
                    (Status::OK, Json(json!({ "ok": true, "url": url })))
                }
            }),
        )
        .route(
            "/chat.postMessage",
            post(move |headers: HeaderMap, Json(body): Json<Value>| {
                let sl = sl_post.clone();
                async move {
                    let token = bearer_token(&headers);
                    if token != VALID_BOT_TOKEN && token != VALID_BOT_TOKEN_2 {
                        return (Status::OK, Json(json!({ "ok": false, "error": "invalid_auth" })));
                    }
                    let seq = sl.next_ts_seq.fetch_add(1, Ordering::SeqCst);
                    let ts = format!("1700000{seq:03}.000100");
                    let channel = body["channel"].as_str().unwrap_or("").to_owned();
                    let thread_ts = body.get("thread_ts").and_then(Value::as_str).map(str::to_owned);
                    let text = body["text"].as_str().unwrap_or("").to_owned();
                    let buttons = extract_buttons(&body);
                    sl.sent.lock().unwrap().push(SentSlackMessage {
                        channel: channel.clone(),
                        ts: ts.clone(),
                        thread_ts,
                        text,
                        buttons,
                    });
                    sl.sent_notify.notify_waiters();
                    (Status::OK, Json(json!({ "ok": true, "channel": channel, "ts": ts })))
                }
            }),
        )
        .route(
            "/chat.update",
            post(move |headers: HeaderMap, Json(body): Json<Value>| {
                let sl = sl_update.clone();
                async move {
                    let token = bearer_token(&headers);
                    if token != VALID_BOT_TOKEN && token != VALID_BOT_TOKEN_2 {
                        return (Status::OK, Json(json!({ "ok": false, "error": "invalid_auth" })));
                    }
                    let channel = body["channel"].as_str().unwrap_or("").to_owned();
                    let ts = body["ts"].as_str().unwrap_or("").to_owned();
                    let text = body["text"].as_str().unwrap_or("").to_owned();
                    let blocks = body.get("blocks").and_then(Value::as_array).cloned().unwrap_or_default();
                    sl.updated.lock().unwrap().push(UpdatedSlackMessage {
                        channel: channel.clone(),
                        ts: ts.clone(),
                        text,
                        blocks,
                    });
                    sl.updated_notify.notify_waiters();
                    (Status::OK, Json(json!({ "ok": true, "channel": channel, "ts": ts })))
                }
            }),
        );
    let sl_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let sl_addr = sl_listener.local_addr().unwrap();
    let sl_server = tokio::spawn(async move {
        let _ = axum::serve(sl_listener, sl_router).await;
    });

    // 4. Build App bound to fake OpenCode and fake Slack base URL.
    let auth_svc = auth::Auth::new(auth::Settings {
        username: "fixture".into(),
        password: None,
        file: None,
        cookie: "fixture".into(),
        token: false,
        managed_local: false,
        skip: true,
        idle: Duration::from_secs(60),
        absolute: Duration::from_secs(60),
    })
    .unwrap();
    let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
        root.join("config.yaml").to_str().unwrap(),
    ));
    let native = Native::test_connection(oc_addr);
    let (tx, _rx) = tokio::sync::mpsc::channel(8);
    let data_dir = root.join("data");
    let app = Arc::new(App::new(
        auth_svc,
        0,
        data_dir.clone(),
        root.clone(),
        false,
        settings,
        json!({}),
        native,
        "opencode".into(),
        None,
        crate::files::watch::Watches::new(tx),
    ));
    app.slack.set_test_api_base(Some(format!("http://{sl_addr}")));
    #[cfg(target_os = "macos")]
    app.slack.set_test_secret_backend(Arc::new(super::secret_tests::SimulatedScopedKeychain::default()));

    let ws_canonical = crate::fs_util::paths::canonicalize(&opened).unwrap();
    app.inner.lock().unwrap().workspaces.push(Workspace {
        id: uuid::Uuid::new_v4(),
        request_id: None,
        path: ws_canonical.clone(),
        name: None,
        status: "running",
        proxy_path: String::new(),
        binary_id: "opencode".into(),
        binary_label: "OpenCode".into(),
        created_at: "2026-01-01T00:00:00Z".into(),
        updated_at: "2026-01-01T00:00:00Z".into(),
        location: json!({ "directory": ws_canonical.to_string_lossy() }),
        temporary: None,
    });

    TestHarness { app, sl, oc, forms, data_dir, servers: vec![oc_server, ws_server, sl_server] }
}

pub(super) async fn call_slack_route(
    app: &Shared,
    method: Method,
    path: &str,
    principal: Principal,
    server_header: bool,
    body: Option<Value>,
) -> (Status, Option<String>, Value) {
    let router = routes().with_state(app.clone());
    let mut builder = Request::builder().method(method).uri(path);
    if server_header {
        builder = builder.header("x-codenomad-server-request", "1");
    }
    let req_body = if let Some(b) = body {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
        Body::from(serde_json::to_vec(&b).unwrap())
    } else {
        Body::empty()
    };
    let mut req = builder.body(req_body).unwrap();
    req.extensions_mut().insert(principal);
    let resp = hyper_util::service::TowerToHyperService::new(router).call(req).await.unwrap();
    let status = resp.status();
    let cache = resp.headers().get(header::CACHE_CONTROL).and_then(|v| v.to_str().ok()).map(str::to_owned);
    let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024).await.unwrap();
    let val = if bytes.is_empty() { Value::Null } else { serde_json::from_slice(&bytes).unwrap_or(Value::Null) };
    (status, cache, val)
}

#[tokio::test]
async fn config_verifies_both_tokens_masks_secrets_never_leaks_and_serves_paired_servers() {
    let h = setup("sl-config").await;
    let principal = Principal(CancellationToken::new());

    // 1. Path classification and remote catalog.
    assert!(crate::auth_types::is_slack_path("/api/slack/status"));
    assert!(crate::auth_types::is_slack_path("/api/%73lack/config;v=1"));
    assert!(!crate::auth_types::is_slack_path("/api/direct/threads"));
    assert!(crate::auth::remote::in_catalog(&Method::GET, "/api/slack/status"));

    // 2. A paired server reads the status, never cached.
    let (st, cc, _) = call_slack_route(&h.app, Method::GET, "/api/slack/status", principal.clone(), true, None).await;
    assert_eq!(st, Status::OK);
    assert_eq!(cc.as_deref(), Some("no-store"));

    // 3. Initial config with only botToken (missing appToken) is rejected BEFORE calling auth.test.
    let (st, _, _) = call_slack_route(
        &h.app,
        Method::PUT,
        "/api/slack/config",
        principal.clone(),
        false,
        Some(json!({ "botToken": VALID_BOT_TOKEN, "enabled": true })),
    )
    .await;
    assert_eq!(st, Status::BAD_REQUEST);
    assert_eq!(h.sl.auth_test_count.load(Ordering::SeqCst), 0, "partial initial config must not call auth.test");

    // 4. Invalid botToken rejected by auth.test is never persisted and never echoed.
    let (st, cc, body) = call_slack_route(
        &h.app,
        Method::PUT,
        "/api/slack/config",
        principal.clone(),
        false,
        Some(json!({ "botToken": INVALID_BOT_TOKEN, "appToken": VALID_APP_TOKEN, "enabled": true })),
    )
    .await;
    assert_eq!(st, Status::BAD_REQUEST);
    assert_eq!(cc.as_deref(), Some("no-store"));
    assert!(!body.to_string().contains(INVALID_BOT_TOKEN), "bot token must never leak in error response");
    assert!(!h.app.slack.status(model::now_ms()).unwrap().configured);

    // 5. Invalid appToken rejected by apps.connections.open is never persisted and never echoed.
    let (st, cc, body) = call_slack_route(
        &h.app,
        Method::PUT,
        "/api/slack/config",
        principal.clone(),
        false,
        Some(json!({ "botToken": VALID_BOT_TOKEN, "appToken": INVALID_APP_TOKEN, "enabled": true })),
    )
    .await;
    assert_eq!(st, Status::BAD_REQUEST);
    assert_eq!(cc.as_deref(), Some("no-store"));
    assert!(!body.to_string().contains(INVALID_APP_TOKEN), "app token must never leak in error response");
    assert!(!h.app.slack.status(model::now_ms()).unwrap().configured);

    // 6. Malformed tokens are rejected before network IO.
    let (st, _, _) = call_slack_route(
        &h.app,
        Method::PUT,
        "/api/slack/config",
        principal.clone(),
        false,
        Some(json!({ "botToken": "not-a-bot-token", "appToken": VALID_APP_TOKEN })),
    )
    .await;
    assert_eq!(st, Status::BAD_REQUEST);

    // 7. Valid tokens verify via auth.test + apps.connections.open and expose only masked tokens.
    let (st, cc, body) = call_slack_route(
        &h.app,
        Method::PUT,
        "/api/slack/config",
        principal.clone(),
        false,
        Some(json!({ "botToken": VALID_BOT_TOKEN, "appToken": VALID_APP_TOKEN, "enabled": true })),
    )
    .await;
    assert_eq!(st, Status::OK);
    assert_eq!(cc.as_deref(), Some("no-store"));
    assert_eq!(body["configured"], true);
    assert_eq!(body["enabled"], true);
    assert_eq!(body["teamId"], "T11111111");
    assert_eq!(body["teamName"], "CodeNomad Test");
    assert_eq!(body["botUserId"], "U0BOT0001");
    assert!(body["maskedBotToken"].as_str().unwrap().starts_with("xoxb-"));
    assert!(body["maskedAppToken"].as_str().unwrap().starts_with("xapp-"));
    let body_text = body.to_string();
    assert!(!body_text.contains(VALID_BOT_TOKEN), "raw bot token must never appear in status");
    assert!(!body_text.contains(VALID_APP_TOKEN), "raw app token must never appear in status");

    // 8. Deleting config wipes stored tokens and disables bridge.
    let (st, cc, _) = call_slack_route(&h.app, Method::DELETE, "/api/slack/config", principal, false, None).await;
    assert_eq!(st, Status::NO_CONTENT);
    assert_eq!(cc.as_deref(), Some("no-store"));
    let after = h.app.slack.status(model::now_ms()).unwrap();
    assert!(
        !after.configured && !after.enabled && after.masked_bot_token.is_none() && after.masked_app_token.is_none()
    );
}

#[tokio::test]
async fn one_time_pairing_enforces_single_use_attempts_and_sender_user_id() {
    let h = setup("sl-pairing").await;
    let principal = Principal(CancellationToken::new());
    let stop = CancellationToken::new();
    let worker = tokio::spawn(run(h.app.clone(), stop.clone()));

    let (st, _, _) = call_slack_route(
        &h.app,
        Method::PUT,
        "/api/slack/config",
        principal.clone(),
        false,
        Some(json!({ "botToken": VALID_BOT_TOKEN, "appToken": VALID_APP_TOKEN, "enabled": true })),
    )
    .await;
    assert_eq!(st, Status::OK);
    h.sl.wait_ws_connections(1).await;

    let _published = direct::bridge(
        &h.app,
        "direct-publish",
        "ses_sl_pair",
        Some(json!({ "title": "PairCheck", "kind": "question", "text": "Hello?" })),
    )
    .await
    .unwrap();

    // Create a one-time pairing code: returned once, never echoed in GET /status.
    let (st, _, pair_resp) =
        call_slack_route(&h.app, Method::POST, "/api/slack/pairing", principal.clone(), false, None).await;
    assert_eq!(st, Status::OK);
    let code = pair_resp["code"].as_str().unwrap().to_owned();
    assert!(code.starts_with("CN-"));

    let (st, _, status_resp) =
        call_slack_route(&h.app, Method::GET, "/api/slack/status", principal.clone(), false, None).await;
    assert_eq!(st, Status::OK);
    assert!(!status_resp.to_string().contains(&code), "pairing code must not be re-exposed by GET /status");
    assert_eq!(status_resp["activePairing"]["remainingAttempts"], model::PAIRING_MAX_ATTEMPTS);

    // Persisted challenge stores a per-challenge 16-byte random hex salt and salted SHA-256 hash.
    let on_disk: Value = serde_json::from_slice(&fs::read(h.data_dir.join("slack-bridge.json")).unwrap()).unwrap();
    let salt = on_disk["activePairing"]["salt"].as_str().unwrap();
    let code_hash = on_disk["activePairing"]["codeHash"].as_str().unwrap();
    assert_eq!(salt.len(), 32, "expected 16-byte hex salt");
    assert_eq!(code_hash.len(), 64, "expected SHA-256 hex digest");
    let normalized_code = model::normalize_pairing_code(&code).unwrap();
    assert_ne!(
        code_hash,
        crate::direct::bridge_common::hash_pairing_code(&normalized_code),
        "pairing code hash must be salted"
    );

    // Valid code from a different workspace team_id must be rejected before pairing or burning attempts.
    h.sl.push_frame(json!({
        "envelope_id": "env_wrong_team",
        "type": "events_api",
        "payload": {
            "team_id": "T99999999",
            "event": {
                "type": "message",
                "channel_type": "im",
                "channel": "D0FOREIGN",
                "user": "U0ALICE01",
                "ts": "1700000000.000001",
                "text": code
            }
        }
    }));
    h.sl.wait_ack("env_wrong_team").await;
    tokio::time::sleep(Duration::from_millis(40)).await;
    let st_after_foreign = h.app.slack.status(model::now_ms()).unwrap();
    assert!(st_after_foreign.paired_channels.is_empty());
    assert_eq!(st_after_foreign.active_pairing.unwrap().remaining_attempts, model::PAIRING_MAX_ATTEMPTS);

    // Wrong code decrements remainingAttempts, acks Socket Mode envelope, and stays silent.
    h.sl.push_frame(json!({
        "envelope_id": "env_wrong_1",
        "type": "events_api",
        "payload": {
            "team_id": "T11111111",
            "event": {
                "type": "message",
                "channel_type": "im",
                "channel": "D0PAIR001",
                "user": "U0ALICE01",
                "ts": "1700000001.000001",
                "text": "pair CN-WRONG-CODE1"
            }
        }
    }));
    h.sl.wait_ack("env_wrong_1").await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while h.app.slack.status(model::now_ms()).unwrap().active_pairing.unwrap().remaining_attempts
        != model::PAIRING_MAX_ATTEMPTS - 1
    {
        assert!(tokio::time::Instant::now() < deadline, "timed out waiting for attempt decrement");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(h.sl.sent.lock().unwrap().is_empty());

    // Valid code (sent directly as DM text without slash) pairs (D0PAIR001, U0ALICE01).
    h.sl.push_frame(json!({
        "envelope_id": "env_pair_ok",
        "type": "events_api",
        "payload": {
            "team_id": "T11111111",
            "event": {
                "type": "message",
                "channel_type": "im",
                "channel": "D0PAIR001",
                "user": "U0ALICE01",
                "ts": "1700000002.000001",
                "text": code
            }
        }
    }));
    h.sl.wait_ack("env_pair_ok").await;
    let sent = h.sl.wait_sent_count(1).await;
    assert_eq!(sent[0].channel, "D0PAIR001");
    assert!(sent[0].text.contains("Paired"));

    // Replay consumed code from another DM, unauthorized user in paired DM, and bot message -> all ignored.
    h.sl.push_frame(json!({
        "envelope_id": "env_replay",
        "type": "events_api",
        "payload": {
            "team_id": "T11111111",
            "event": {
                "type": "message",
                "channel_type": "im",
                "channel": "D0OTHER02",
                "user": "U0EVE0009",
                "ts": "1700000003.000001",
                "text": format!("pair {code}")
            }
        }
    }));
    h.sl.push_frame(json!({
        "envelope_id": "env_unauth_user",
        "type": "events_api",
        "payload": {
            "team_id": "T11111111",
            "event": {
                "type": "message",
                "channel_type": "im",
                "channel": "D0PAIR001",
                "user": "U0BOB0002",
                "ts": "1700000004.000001",
                "text": "Unauthorized sender"
            }
        }
    }));
    h.sl.push_frame(json!({
        "envelope_id": "env_bot_msg",
        "type": "events_api",
        "payload": {
            "team_id": "T11111111",
            "event": {
                "type": "message",
                "channel_type": "im",
                "channel": "D0PAIR001",
                "user": "U0ALICE01",
                "bot_id": "B99999999",
                "ts": "1700000005.000001",
                "text": "Bot spoof"
            }
        }
    }));
    h.sl.wait_ack("env_bot_msg").await;
    tokio::time::sleep(Duration::from_millis(50)).await;

    let final_st = h.app.slack.status(model::now_ms()).unwrap();
    assert_eq!(final_st.paired_channels.len(), 1);
    assert_eq!(final_st.paired_channels[0].channel_id, "D0PAIR001");
    assert_eq!(final_st.paired_channels[0].paired_by_user_id, "U0ALICE01");
    assert!(final_st.active_pairing.is_none());
    assert!(h.oc.prompts.lock().unwrap().is_empty(), "unauthorized senders must never reach OpenCode");

    stop.cancel();
    assert!(worker.await.unwrap());
}

#[test]
fn malformed_non_null_thread_ts_is_rejected_instead_of_downgraded_to_root() {
    use super::socket::{SocketFrame, parse_envelope};

    for bad_ts in [json!("not-a-timestamp"), json!("1700000001.abc"), json!(12345), json!({ "ts": "1.1" })] {
        let im_raw = json!({
            "envelope_id": "env_bad_im",
            "type": "events_api",
            "payload": {
                "team_id": "T11111111",
                "event": {
                    "type": "message",
                    "channel_type": "im",
                    "channel": "D0TEST001",
                    "user": "U0ALICE01",
                    "ts": "1700000002.000100",
                    "thread_ts": bad_ts,
                    "text": "hello"
                }
            }
        })
        .to_string();
        assert_eq!(
            parse_envelope(&im_raw, Some("U0BOT0001")),
            Some((Some("env_bad_im".to_owned()), SocketFrame::Ignored)),
            "malformed thread_ts in events_api must be ignored, never treated as DM root"
        );

        let action_raw = json!({
            "envelope_id": "env_bad_act",
            "type": "interactive",
            "payload": {
                "type": "block_actions",
                "team": { "id": "T11111111" },
                "user": { "id": "U0ALICE01" },
                "channel": { "id": "D0TEST001" },
                "message": { "ts": "1700000002.000100", "thread_ts": bad_ts, "text": "Q" },
                "actions": [{ "action_id": "c:tok123", "value": "tok123" }]
            }
        })
        .to_string();
        assert_eq!(
            parse_envelope(&action_raw, Some("U0BOT0001")),
            Some((Some("env_bad_act".to_owned()), SocketFrame::Ignored)),
            "malformed thread_ts in block_actions must be ignored, never treated as DM root"
        );
    }

    // Explicit JSON null and valid thread_ts continue to parse normally.
    let null_ts = json!({
        "envelope_id": "env_null",
        "type": "events_api",
        "payload": {
            "team_id": "T11111111",
            "event": {
                "type": "message",
                "channel_type": "im",
                "channel": "D0TEST001",
                "user": "U0ALICE01",
                "ts": "1700000002.000100",
                "thread_ts": null,
                "text": "hello"
            }
        }
    })
    .to_string();
    assert!(matches!(parse_envelope(&null_ts, None), Some((Some(_), SocketFrame::Event(_)))));
}
