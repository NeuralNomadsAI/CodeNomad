use std::{
    collections::VecDeque,
    fs,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicI64, Ordering},
    },
    time::Duration,
};

use axum::{
    Json, Router,
    body::Body,
    extract::{Path, Request},
    http::{Method, StatusCode as Status, header},
    routing::{get, post, put},
};
use hyper::service::Service as _;
use serde_json::{Value, json};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use super::*;
use crate::{App, Shared, Workspace, auth, auth::Principal, direct, opencode::Native};

pub(super) const VALID_TOKEN: &str = "999000111:SYNTHETIC_TEST_TOKEN_ABCDEF123456";
pub(super) const VALID_TOKEN_BOT2: &str = "777000333:SYNTHETIC_BOT2_TOKEN_ZYXWVU987654";
const INVALID_TOKEN: &str = "888000222:SYNTHETIC_INVALID_TOKEN_XYZ987654";

#[derive(Clone, Debug)]
pub(super) struct SentTgMessage {
    pub(super) message_id: i64,
    pub(super) chat_id: i64,
    pub(super) message_thread_id: Option<i64>,
    pub(super) text: String,
    pub(super) reply_to: Option<i64>,
    pub(super) inline_keyboard: Vec<Vec<(String, String)>>,
}

#[derive(Clone, Debug)]
pub(super) struct CallbackAnswer {
    pub(super) callback_query_id: String,
    pub(super) text: Option<String>,
}

pub(super) struct FakeTelegramState {
    next_msg_id: AtomicI64,
    next_topic_id: AtomicI64,
    updates: Mutex<VecDeque<Value>>,
    updates_notify: Notify,
    sent: Mutex<Vec<SentTgMessage>>,
    sent_notify: Notify,
    callback_answers: Mutex<Vec<CallbackAnswer>>,
    callback_notify: Notify,
    cleared_markups: Mutex<Vec<(i64, i64)>>,
    clear_notify: Notify,
    pub(super) settings_calls: Mutex<Vec<Value>>,
    pub(super) created_topics: Mutex<Vec<(i64, String, i64)>>,
    pub(super) poll_count: AtomicI64,
    pub(super) last_observed_offset: AtomicI64,
    pub(super) fail_updates_unauthorized: AtomicBool,
    poll_notify: Notify,
}

impl Default for FakeTelegramState {
    fn default() -> Self {
        Self {
            next_msg_id: AtomicI64::new(100),
            next_topic_id: AtomicI64::new(500),
            updates: Mutex::new(VecDeque::new()),
            updates_notify: Notify::new(),
            sent: Mutex::new(Vec::new()),
            sent_notify: Notify::new(),
            callback_answers: Mutex::new(Vec::new()),
            callback_notify: Notify::new(),
            cleared_markups: Mutex::new(Vec::new()),
            clear_notify: Notify::new(),
            settings_calls: Mutex::new(Vec::new()),
            created_topics: Mutex::new(Vec::new()),
            poll_count: AtomicI64::new(0),
            last_observed_offset: AtomicI64::new(0),
            fail_updates_unauthorized: AtomicBool::new(false),
            poll_notify: Notify::new(),
        }
    }
}

impl FakeTelegramState {
    pub(super) fn push_update(&self, update: Value) {
        self.updates.lock().unwrap().push_back(update);
        self.updates_notify.notify_waiters();
    }

    pub(super) async fn wait_sent_count(&self, expected: usize) -> Vec<SentTgMessage> {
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
        .expect("timed out waiting for synthetic Telegram sendMessage")
    }

    pub(super) async fn wait_callback_count(&self, expected: usize) -> Vec<CallbackAnswer> {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let notified = self.callback_notify.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                {
                    let list = self.callback_answers.lock().unwrap();
                    if list.len() >= expected {
                        return list.clone();
                    }
                }
                notified.await;
            }
        })
        .await
        .expect("timed out waiting for synthetic Telegram answerCallbackQuery")
    }

    pub(super) async fn wait_clear_count(&self, expected: usize) -> Vec<(i64, i64)> {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let notified = self.clear_notify.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                {
                    let list = self.cleared_markups.lock().unwrap();
                    if list.len() >= expected {
                        return list.clone();
                    }
                }
                notified.await;
            }
        })
        .await
        .expect("timed out waiting for synthetic Telegram editMessageReplyMarkup")
    }

    pub(super) async fn wait_offset_past(&self, update_id: i64) {
        let wanted = update_id + 1;
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let notified = self.poll_notify.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                if self.last_observed_offset.load(Ordering::SeqCst) >= wanted {
                    return;
                }
                notified.await;
            }
        })
        .await
        .expect("timed out waiting for worker to advance Telegram update offset")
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
    pub(super) tg: Arc<FakeTelegramState>,
    pub(super) oc: Arc<FakeOpenCode>,
    pub(super) forms: Arc<direct::form_fixture::FakeForms>,
    servers: Vec<tokio::task::JoinHandle<()>>,
}

impl Drop for TestHarness {
    fn drop(&mut self) {
        for handle in &self.servers {
            handle.abort();
        }
    }
}

pub(super) async fn setup(name: &str) -> TestHarness {
    let root = crate::shared::test_dir(name);
    let opened = root.join("workspace");
    fs::create_dir_all(&opened).unwrap();
    let dir_str = opened.to_string_lossy().into_owned();

    // 1. Fake OpenCode server.
    let oc = Arc::new(FakeOpenCode::default());
    let oc_session = oc.clone();
    let oc_env = oc.clone();
    let oc_prompt = oc.clone();
    let dir_for_session = dir_str.clone();
    let oc_router = Router::new()
        .route(
            "/api/session/{id}",
            get(move |Path(id): Path<String>| {
                let dir = dir_for_session.clone();
                let _ = oc_session.clone();
                async move {
                    if id.starts_with("ses_tg_") {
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

    // 2. Fake Telegram Bot API server.
    let tg = Arc::new(FakeTelegramState::default());
    let tg_me = tg.clone();
    let tg_updates = tg.clone();
    let tg_send = tg.clone();
    let tg_cb = tg.clone();
    let tg_edit = tg.clone();
    let tg_settings = tg.clone();
    let tg_topic = tg.clone();
    let edited = forms.clone();
    let tg_router = Router::new()
        .route(
            "/{bot_segment}/setMySettings",
            post(move |Path(seg): Path<String>, Json(body): Json<Value>| {
                let tg = tg_settings.clone();
                async move {
                    let token = seg.strip_prefix("bot").unwrap_or("");
                    if token != VALID_TOKEN && token != VALID_TOKEN_BOT2 {
                        return (
                            Status::UNAUTHORIZED,
                            Json(json!({ "ok": false, "error_code": 401, "description": "Unauthorized" })),
                        );
                    }
                    tg.settings_calls.lock().unwrap().push(body);
                    (Status::OK, Json(json!({ "ok": true, "result": true })))
                }
            }),
        )
        .route(
            "/{bot_segment}/createForumTopic",
            post(move |Path(seg): Path<String>, Json(body): Json<Value>| {
                let tg = tg_topic.clone();
                async move {
                    let token = seg.strip_prefix("bot").unwrap_or("");
                    if token != VALID_TOKEN && token != VALID_TOKEN_BOT2 {
                        return (
                            Status::UNAUTHORIZED,
                            Json(json!({ "ok": false, "error_code": 401, "description": "Unauthorized" })),
                        );
                    }
                    let chat_id = body["chat_id"].as_i64().unwrap_or(0);
                    let name = body["name"].as_str().unwrap_or("").to_owned();
                    let mtid = tg.next_topic_id.fetch_add(1, Ordering::SeqCst);
                    tg.created_topics.lock().unwrap().push((chat_id, name.clone(), mtid));
                    (
                        Status::OK,
                        Json(json!({
                            "ok": true,
                            "result": {
                                "message_thread_id": mtid,
                                "name": name,
                                "icon_color": 7322096
                            }
                        })),
                    )
                }
            }),
        )
        .route(
            "/{bot_segment}/getMe",
            get(move |Path(seg): Path<String>| {
                let _ = tg_me.clone();
                async move {
                    let token = seg.strip_prefix("bot").unwrap_or("");
                    if token == VALID_TOKEN {
                        (
                            Status::OK,
                            Json(json!({
                                "ok": true,
                                "result": { "id": 999000111, "is_bot": true, "username": "cn_synth_bot" }
                            })),
                        )
                    } else if token == VALID_TOKEN_BOT2 {
                        (
                            Status::OK,
                            Json(json!({
                                "ok": true,
                                "result": { "id": 777000333, "is_bot": true, "username": "cn_synth_bot2" }
                            })),
                        )
                    } else {
                        // Deliberately echo token in description to prove sanitization redacts it.
                        (
                            Status::UNAUTHORIZED,
                            Json(json!({
                                "ok": false,
                                "error_code": 401,
                                "description": format!("Unauthorized for {token}")
                            })),
                        )
                    }
                }
            }),
        )
        .route(
            "/{bot_segment}/getUpdates",
            post(move |Path(seg): Path<String>, Json(body): Json<Value>| {
                let tg = tg_updates.clone();
                async move {
                    let token = seg.strip_prefix("bot").unwrap_or("");
                    let token_ok = token == VALID_TOKEN || token == VALID_TOKEN_BOT2;
                    if !token_ok || tg.fail_updates_unauthorized.load(Ordering::SeqCst) {
                        tg.poll_count.fetch_add(1, Ordering::SeqCst);
                        tg.poll_notify.notify_waiters();
                        return (
                            Status::UNAUTHORIZED,
                            Json(json!({ "ok": false, "error_code": 401, "description": "Unauthorized" })),
                        );
                    }
                    let offset = body.get("offset").and_then(Value::as_i64);
                    if let Some(off) = offset {
                        tg.last_observed_offset.fetch_max(off, Ordering::SeqCst);
                        tg.poll_notify.notify_waiters();
                    }
                    // Wait until an update arrives (or short test timeout expires).
                    let drain_ready = |tg: &FakeTelegramState, offset: Option<i64>| -> Vec<Value> {
                        let mut q = tg.updates.lock().unwrap();
                        if let Some(off) = offset {
                            while q.front().and_then(|u| u["update_id"].as_i64()).is_some_and(|id| id < off) {
                                q.pop_front();
                            }
                        }
                        q.drain(..).collect()
                    };
                    let notified = tg.updates_notify.notified();
                    tokio::pin!(notified);
                    notified.as_mut().enable();
                    let mut batch = drain_ready(&tg, offset);
                    if batch.is_empty() {
                        let _ = tokio::time::timeout(Duration::from_millis(250), notified).await;
                        batch = drain_ready(&tg, offset);
                    }
                    tg.poll_count.fetch_add(1, Ordering::SeqCst);
                    tg.poll_notify.notify_waiters();
                    (Status::OK, Json(json!({ "ok": true, "result": batch })))
                }
            }),
        )
        .route(
            "/{bot_segment}/sendMessage",
            post(move |Path(seg): Path<String>, Json(body): Json<Value>| {
                let tg = tg_send.clone();
                async move {
                    let token = seg.strip_prefix("bot").unwrap_or("");
                    if token != VALID_TOKEN && token != VALID_TOKEN_BOT2 {
                        return (
                            Status::UNAUTHORIZED,
                            Json(json!({ "ok": false, "error_code": 401, "description": "Unauthorized" })),
                        );
                    }
                    let mid = tg.next_msg_id.fetch_add(1, Ordering::SeqCst);
                    let chat_id = body["chat_id"].as_i64().unwrap();
                    let message_thread_id = body.get("message_thread_id").and_then(Value::as_i64);
                    let text = body["text"].as_str().unwrap_or("").to_owned();
                    let reply_to =
                        body.get("reply_parameters").and_then(|r| r.get("message_id")).and_then(Value::as_i64);
                    let mut kb = Vec::new();
                    if let Some(rows) =
                        body.get("reply_markup").and_then(|m| m.get("inline_keyboard")).and_then(Value::as_array)
                    {
                        for row in rows {
                            let mut r = Vec::new();
                            if let Some(btns) = row.as_array() {
                                for b in btns {
                                    r.push((
                                        b["text"].as_str().unwrap_or("").to_owned(),
                                        b["callback_data"].as_str().unwrap_or("").to_owned(),
                                    ));
                                }
                            }
                            kb.push(r);
                        }
                    }
                    tg.sent.lock().unwrap().push(SentTgMessage {
                        message_id: mid,
                        chat_id,
                        message_thread_id,
                        text,
                        reply_to,
                        inline_keyboard: kb,
                    });
                    tg.sent_notify.notify_waiters();
                    (Status::OK, Json(json!({ "ok": true, "result": { "message_id": mid } })))
                }
            }),
        )
        .route(
            "/{bot_segment}/answerCallbackQuery",
            post(move |Path(_seg): Path<String>, Json(body): Json<Value>| {
                let tg = tg_cb.clone();
                async move {
                    tg.callback_answers.lock().unwrap().push(CallbackAnswer {
                        callback_query_id: body["callback_query_id"].as_str().unwrap_or("").to_owned(),
                        text: body.get("text").and_then(Value::as_str).map(str::to_owned),
                    });
                    tg.callback_notify.notify_waiters();
                    (Status::OK, Json(json!({ "ok": true, "result": true })))
                }
            }),
        )
        .route(
            "/{bot_segment}/editMessageText",
            post(move |Json(body): Json<Value>| {
                edited.edits.lock().unwrap().push(body);
                async { Json(json!({ "ok": true, "result": true })) }
            }),
        )
        .route(
            "/{bot_segment}/editMessageReplyMarkup",
            post(move |Path(_seg): Path<String>, Json(body): Json<Value>| {
                let tg = tg_edit.clone();
                async move {
                    let chat_id = body["chat_id"].as_i64().unwrap_or(0);
                    let msg_id = body["message_id"].as_i64().unwrap_or(0);
                    tg.cleared_markups.lock().unwrap().push((chat_id, msg_id));
                    tg.clear_notify.notify_waiters();
                    (Status::OK, Json(json!({ "ok": true, "result": true })))
                }
            }),
        );
    let tg_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let tg_addr = tg_listener.local_addr().unwrap();
    let tg_server = tokio::spawn(async move {
        let _ = axum::serve(tg_listener, tg_router).await;
    });

    // 3. Build App bound to fake OpenCode and fake Telegram base URL.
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
    let app = Arc::new(App::new(
        auth_svc,
        0,
        root.join("data"),
        root.clone(),
        false,
        settings,
        json!({}),
        native,
        "opencode".into(),
        None,
        crate::files::watch::Watches::new(tx),
    ));
    app.telegram.set_test_api_base(Some(format!("http://{tg_addr}")), Some(1));
    #[cfg(target_os = "macos")]
    app.telegram.set_test_secret_backend(Arc::new(super::secret_tests::SimulatedKeychain::default()));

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

    TestHarness { app, tg, oc, forms, servers: vec![oc_server, tg_server] }
}

pub(super) async fn call_tg_route(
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
async fn config_verifies_token_masks_secret_never_leaks_and_serves_paired_servers() {
    let h = setup("tg-config").await;
    let principal = Principal(CancellationToken::new());

    // 1. Path classification and remote catalog.
    assert!(crate::auth_types::is_telegram_path("/api/telegram/status"));
    assert!(crate::auth_types::is_telegram_path("/api/%74elegram/config;v=1"));
    assert!(!crate::auth_types::is_telegram_path("/api/direct/threads"));
    assert!(crate::auth::remote::in_catalog(&Method::GET, "/api/telegram/status"));

    // 2. A paired server reads the status, never cached.
    let (st, cc, _) = call_tg_route(&h.app, Method::GET, "/api/telegram/status", principal.clone(), true, None).await;
    assert_eq!(st, Status::OK);
    assert_eq!(cc.as_deref(), Some("no-store"));

    // 3. Invalid token rejected by getMe is never persisted and never echoed in error body.
    let (st, cc, body) = call_tg_route(
        &h.app,
        Method::PUT,
        "/api/telegram/config",
        principal.clone(),
        false,
        Some(json!({ "botToken": INVALID_TOKEN, "enabled": true })),
    )
    .await;
    assert_eq!(st, Status::BAD_REQUEST);
    assert_eq!(cc.as_deref(), Some("no-store"));
    assert!(!body.to_string().contains(INVALID_TOKEN), "bot token must never leak in error response");
    assert!(!h.app.telegram.status(model::now_ms()).unwrap().configured);

    // 4. Malformed token with path injection characters is rejected before network IO.
    let (st, _, _) = call_tg_route(
        &h.app,
        Method::PUT,
        "/api/telegram/config",
        principal.clone(),
        false,
        Some(json!({ "botToken": "123456:bad/../../token?x=1" })),
    )
    .await;
    assert_eq!(st, Status::BAD_REQUEST);

    // 5. Valid synthetic token verifies via getMe and exposes only maskedToken.
    let (st, cc, body) = call_tg_route(
        &h.app,
        Method::PUT,
        "/api/telegram/config",
        principal.clone(),
        false,
        Some(json!({ "botToken": VALID_TOKEN, "enabled": true })),
    )
    .await;
    assert_eq!(st, Status::OK);
    assert_eq!(cc.as_deref(), Some("no-store"));
    assert_eq!(body["configured"], true);
    assert_eq!(body["enabled"], true);
    assert_eq!(body["botId"], 999000111);
    assert_eq!(body["botUsername"], "cn_synth_bot");
    assert_eq!(body["maskedToken"], "999000111:***");
    assert!(!body.to_string().contains(VALID_TOKEN), "raw bot token must never appear in status payload");

    // 6. Deleting config wipes stored token and disables bridge.
    let (st, cc, _) = call_tg_route(&h.app, Method::DELETE, "/api/telegram/config", principal, false, None).await;
    assert_eq!(st, Status::NO_CONTENT);
    assert_eq!(cc.as_deref(), Some("no-store"));
    let after = h.app.telegram.status(model::now_ms()).unwrap();
    assert!(!after.configured && !after.enabled && after.masked_token.is_none());
}

#[tokio::test]
async fn one_time_pairing_enforces_single_use_attempts_and_sender_user_id() {
    let h = setup("tg-pairing").await;
    let principal = Principal(CancellationToken::new());
    let stop = CancellationToken::new();
    let worker = tokio::spawn(run(h.app.clone(), stop.clone()));

    let (st, _, _) = call_tg_route(
        &h.app,
        Method::PUT,
        "/api/telegram/config",
        principal.clone(),
        false,
        Some(json!({ "botToken": VALID_TOKEN, "enabled": true })),
    )
    .await;
    assert_eq!(st, Status::OK);

    // Publish a Direct thread so we can verify unpaired/unauthorized senders cannot reach it.
    let published = direct::bridge(
        &h.app,
        "direct-publish",
        "ses_tg_pair",
        Some(json!({ "title": "PairCheck", "kind": "question", "text": "Hello?" })),
    )
    .await
    .unwrap()
    .0;
    let _tid = published["result"]["thread"]["id"].as_str().unwrap().to_owned();

    // Create a one-time pairing code: returned once, never echoed in GET /status.
    let (st, _, pair_resp) =
        call_tg_route(&h.app, Method::POST, "/api/telegram/pairing", principal.clone(), false, None).await;
    assert_eq!(st, Status::OK);
    let code = pair_resp["code"].as_str().unwrap().to_owned();
    assert!(code.starts_with("CN-"));

    let (st, _, status_resp) =
        call_tg_route(&h.app, Method::GET, "/api/telegram/status", principal.clone(), false, None).await;
    assert_eq!(st, Status::OK);
    assert!(!status_resp.to_string().contains(&code), "pairing code must not be re-exposed by GET /status");
    assert_eq!(status_resp["activePairing"]["remainingAttempts"], model::PAIRING_MAX_ATTEMPTS);

    // Wrong code decrements remainingAttempts and stays silent.
    h.tg.push_update(json!({
        "update_id": 1,
        "message": {
            "message_id": 10,
            "from": { "id": 7001, "is_bot": false, "username": "alice" },
            "chat": { "id": -1005001, "type": "supergroup", "title": "Ops" },
            "text": "/pair CN-WRONG-CODE1"
        }
    }));
    h.tg.wait_offset_past(1).await;
    let st_after_wrong = h.app.telegram.status(model::now_ms()).unwrap();
    assert!(st_after_wrong.paired_chats.is_empty());
    assert_eq!(st_after_wrong.active_pairing.unwrap().remaining_attempts, model::PAIRING_MAX_ATTEMPTS - 1);
    assert!(h.tg.sent.lock().unwrap().is_empty());

    // Valid code pairs (-1005001, user 7001), consumes code atomically, and confirms on Telegram.
    h.tg.push_update(json!({
        "update_id": 2,
        "message": {
            "message_id": 11,
            "from": { "id": 7001, "is_bot": false, "username": "alice" },
            "chat": { "id": -1005001, "type": "supergroup", "title": "Ops" },
            "text": format!("/PAIR {code}")
        }
    }));
    let sent = h.tg.wait_sent_count(1).await;
    assert_eq!(sent[0].chat_id, -1005001);
    assert!(sent[0].text.contains("Paired"));

    // Replaying the consumed code from another chat must fail silently.
    h.tg.push_update(json!({
        "update_id": 3,
        "message": {
            "message_id": 12,
            "from": { "id": 8888, "is_bot": false, "username": "eve" },
            "chat": { "id": -1005002, "type": "private" },
            "text": format!("/pair {code}")
        }
    }));
    // Unauthorized user (7002) and bot user in the paired group chat must both be ignored.
    h.tg.push_update(json!({
        "update_id": 4,
        "message": {
            "message_id": 13,
            "from": { "id": 7002, "is_bot": false, "username": "bob" },
            "chat": { "id": -1005001, "type": "supergroup", "title": "Ops" },
            "text": "Unauthorized group message"
        }
    }));
    h.tg.push_update(json!({
        "update_id": 5,
        "message": {
            "message_id": 14,
            "from": { "id": 7001, "is_bot": true, "username": "other_bot" },
            "chat": { "id": -1005001, "type": "supergroup", "title": "Ops" },
            "text": "Bot spoof message"
        }
    }));
    h.tg.wait_offset_past(5).await;
    let final_st = h.app.telegram.status(model::now_ms()).unwrap();
    assert_eq!(final_st.paired_chats.len(), 1);
    assert_eq!(final_st.paired_chats[0].chat_id, -1005001);
    assert_eq!(final_st.paired_chats[0].paired_by_user_id, 7001);
    assert!(final_st.active_pairing.is_none());
    assert!(h.oc.prompts.lock().unwrap().is_empty(), "unauthorized senders must never reach OpenCode");

    stop.cancel();
    assert!(worker.await.unwrap());
}
