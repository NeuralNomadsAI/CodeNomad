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
    routing::{get, patch, post, put},
};
use futures_util::{SinkExt, StreamExt};
use hyper::service::Service as _;
use serde_json::{Value, json};
use tokio::sync::Notify;
use tokio_tungstenite::tungstenite::{
    Message as WsMessage,
    protocol::{CloseFrame, frame::coding::CloseCode},
};
use tokio_util::sync::CancellationToken;

use super::*;
use crate::{App, Shared, Workspace, auth, auth::Principal, direct, opencode::Native};

pub(super) const VALID_TOKEN: &str = "SYNTH_DC_BOT1.ts1000.SYNTHETIC_TEST_TOKEN_ABCDEF123456";
pub(super) const VALID_TOKEN_BOT2: &str = "SYNTH_DC_BOT2.ts2000.SYNTHETIC_BOT2_TOKEN_ZYXWVU987654";
const INVALID_TOKEN: &str = "SYNTH_DC_BAD0.ts9999.SYNTHETIC_INVALID_TOKEN_XYZ987654";
pub(super) const BOT1_ID: &str = "111000111000111001";
pub(super) const BOT2_ID: &str = "222000222000222002";

#[derive(Clone, Debug)]
pub(super) struct SentDiscordMsg {
    pub(super) message_id: String,
    pub(super) channel_id: String,
    pub(super) content: String,
    pub(super) reply_to: Option<String>,
    pub(super) buttons: Vec<(String, String)>,
}

#[derive(Clone, Debug)]
pub(super) struct RecordedInteractionCb {
    pub(super) interaction_id: String,
    pub(super) kind: u64,
}

pub(super) struct FakeDiscordState {
    next_msg_id: AtomicU64,
    next_seq: AtomicU64,
    gateway_url: Mutex<String>,
    pub(super) next_resume_gateway_url: Mutex<Option<String>>,
    pub(super) gateway_bot_calls: AtomicU64,
    outbox: Mutex<VecDeque<Value>>,
    outbox_notify: Notify,
    sent: Mutex<Vec<SentDiscordMsg>>,
    sent_notify: Notify,
    interaction_cbs: Mutex<Vec<RecordedInteractionCb>>,
    interaction_notify: Notify,
    cleared_components: Mutex<Vec<(String, String)>>,
    clear_notify: Notify,
    pub(super) identified_intents: Mutex<Vec<u64>>,
    pub(super) resumed_sessions: Mutex<Vec<(String, Option<u64>)>>,
    pub(super) ready_count: AtomicU64,
    pub(super) resumed_count: AtomicU64,
    pub(super) heartbeat_count: AtomicU64,
    pub(super) fail_gateway_unauthorized: AtomicBool,
    pub(super) gw_notify: Notify,
}

impl Default for FakeDiscordState {
    fn default() -> Self {
        Self {
            next_msg_id: AtomicU64::new(700000000000000100),
            next_seq: AtomicU64::new(1),
            gateway_url: Mutex::new(String::new()),
            next_resume_gateway_url: Mutex::new(None),
            gateway_bot_calls: AtomicU64::new(0),
            outbox: Mutex::new(VecDeque::new()),
            outbox_notify: Notify::new(),
            sent: Mutex::new(Vec::new()),
            sent_notify: Notify::new(),
            interaction_cbs: Mutex::new(Vec::new()),
            interaction_notify: Notify::new(),
            cleared_components: Mutex::new(Vec::new()),
            clear_notify: Notify::new(),
            identified_intents: Mutex::new(Vec::new()),
            resumed_sessions: Mutex::new(Vec::new()),
            ready_count: AtomicU64::new(0),
            resumed_count: AtomicU64::new(0),
            heartbeat_count: AtomicU64::new(0),
            fail_gateway_unauthorized: AtomicBool::new(false),
            gw_notify: Notify::new(),
        }
    }
}

impl FakeDiscordState {
    pub(super) fn push_gateway_frame(&self, frame: Value) {
        self.outbox.lock().unwrap().push_back(frame);
        self.outbox_notify.notify_waiters();
    }

    pub(super) fn push_dispatch(&self, event_name: &str, data: Value) {
        self.push_gateway_frame(json!({ "op": 0, "t": event_name, "d": data }));
    }

    pub(super) async fn wait_ready_count(&self, expected: u64) {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let notified = self.gw_notify.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                if self.ready_count.load(Ordering::SeqCst) >= expected {
                    return;
                }
                notified.await;
            }
        })
        .await
        .expect("timed out waiting for fake Discord Gateway READY");
    }

    pub(super) async fn wait_resumed_count(&self, expected: u64) {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let notified = self.gw_notify.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                if self.resumed_count.load(Ordering::SeqCst) >= expected {
                    return;
                }
                notified.await;
            }
        })
        .await
        .expect("timed out waiting for fake Discord Gateway RESUMED");
    }

    pub(super) async fn wait_sent_count(&self, expected: usize) -> Vec<SentDiscordMsg> {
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
        .unwrap_or_else(|_| {
            panic!(
                "timed out waiting for {expected} synthetic Discord messages: {} sent, {} ready, {} resumed, {} heartbeats",
                self.sent.lock().unwrap().len(),
                self.ready_count.load(Ordering::SeqCst),
                self.resumed_count.load(Ordering::SeqCst),
                self.heartbeat_count.load(Ordering::SeqCst),
            )
        })
    }

    pub(super) async fn wait_interaction_cb_count(&self, expected: usize) -> Vec<RecordedInteractionCb> {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let notified = self.interaction_notify.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                {
                    let list = self.interaction_cbs.lock().unwrap();
                    if list.len() >= expected {
                        return list.clone();
                    }
                }
                notified.await;
            }
        })
        .await
        .expect("timed out waiting for synthetic Discord interaction callback")
    }

    pub(super) async fn wait_cleared_components(&self, expected: usize) -> Vec<(String, String)> {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let notified = self.clear_notify.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                {
                    let list = self.cleared_components.lock().unwrap();
                    if list.len() >= expected {
                        return list.clone();
                    }
                }
                notified.await;
            }
        })
        .await
        .expect("timed out waiting for cleared Discord message components")
    }
}

#[derive(Clone, Debug)]
pub(super) struct PromptCall {
    pub(super) session_id: String,
    pub(super) body: Value,
}

type EnvGate = (tokio::sync::oneshot::Sender<()>, tokio::sync::oneshot::Receiver<()>);

#[derive(Default)]
pub(super) struct FakeOpenCode {
    pub(super) prompts: Mutex<Vec<PromptCall>>,
    prompts_notify: Notify,
    env_put_gate: Mutex<Option<EnvGate>>,
}

impl FakeOpenCode {
    pub(super) fn block_next_env_put(&self) -> (tokio::sync::oneshot::Receiver<()>, tokio::sync::oneshot::Sender<()>) {
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        *self.env_put_gate.lock().unwrap() = Some((entered_tx, release_rx));
        (entered_rx, release_tx)
    }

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
        .expect("timed out waiting for synthetic OpenCode prompt delivery")
    }
}

pub(super) struct TestHarness {
    pub(super) app: Shared,
    pub(super) dc: Arc<FakeDiscordState>,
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

fn extract_bot_token(headers: &HeaderMap) -> Option<&str> {
    headers.get(header::AUTHORIZATION)?.to_str().ok()?.strip_prefix("Bot ")
}

async fn run_fake_gateway_conn(stream: tokio::net::TcpStream, dc: Arc<FakeDiscordState>) {
    let Ok(mut ws) = tokio_tungstenite::accept_async(stream).await else { return };
    // A missed ACK drops the connection, and this fake does not replay events on Resume.
    let hello = json!({ "op": 10, "d": { "heartbeat_interval": 10_000 } });
    if ws.send(WsMessage::Text(hello.to_string().into())).await.is_err() {
        return;
    }

    let first_text = loop {
        match ws.next().await {
            Some(Ok(WsMessage::Text(t))) => break t,
            Some(Ok(WsMessage::Ping(p))) => {
                let _ = ws.send(WsMessage::Pong(p)).await;
            }
            _ => return,
        }
    };
    let Ok(first_payload) = serde_json::from_str::<Value>(&first_text) else { return };
    let op = first_payload["op"].as_u64().unwrap_or(99);
    let token = first_payload["d"]["token"].as_str().unwrap_or("");
    let token_valid = token == VALID_TOKEN || token == VALID_TOKEN_BOT2;
    if !token_valid || (token == VALID_TOKEN && dc.fail_gateway_unauthorized.load(Ordering::SeqCst)) {
        let _ =
            ws.close(Some(CloseFrame { code: CloseCode::Library(4004), reason: "Authentication failed".into() })).await;
        return;
    }

    let bot_id = if token == VALID_TOKEN_BOT2 { BOT2_ID } else { BOT1_ID };
    let seq = dc.next_seq.fetch_add(1, Ordering::SeqCst);
    if op == 2 {
        if let Some(intents) = first_payload["d"]["intents"].as_u64() {
            dc.identified_intents.lock().unwrap().push(intents);
        }
        let n = dc.ready_count.fetch_add(1, Ordering::SeqCst) + 1;
        let resume_url =
            dc.next_resume_gateway_url.lock().unwrap().take().unwrap_or_else(|| dc.gateway_url.lock().unwrap().clone());
        let ready = json!({
            "op": 0,
            "s": seq,
            "t": "READY",
            "d": {
                "session_id": format!("synth_sess_{n}"),
                "resume_gateway_url": resume_url,
                "application": { "id": bot_id }
            }
        });
        if ws.send(WsMessage::Text(ready.to_string().into())).await.is_err() {
            return;
        }
        dc.gw_notify.notify_waiters();
    } else if op == 6 {
        let sid = first_payload["d"]["session_id"].as_str().unwrap_or("").to_owned();
        let rseq = first_payload["d"]["seq"].as_u64();
        dc.resumed_sessions.lock().unwrap().push((sid, rseq));
        dc.resumed_count.fetch_add(1, Ordering::SeqCst);
        let resumed = json!({ "op": 0, "s": seq, "t": "RESUMED", "d": {} });
        if ws.send(WsMessage::Text(resumed.to_string().into())).await.is_err() {
            return;
        }
        dc.gw_notify.notify_waiters();
    } else {
        return;
    }

    loop {
        let out_notified = dc.outbox_notify.notified();
        tokio::pin!(out_notified);
        out_notified.as_mut().enable();

        let next_frame = dc.outbox.lock().unwrap().pop_front();
        if let Some(mut frame) = next_frame {
            let fop = frame["op"].as_u64().unwrap_or(0);
            if fop == 0 && frame.get("s").is_none() {
                let s = dc.next_seq.fetch_add(1, Ordering::SeqCst);
                frame["s"] = json!(s);
            }
            if ws.send(WsMessage::Text(frame.to_string().into())).await.is_err() {
                break;
            }
            if fop == 7 || fop == 9 {
                let _ = ws.close(None).await;
                break;
            }
            continue;
        }

        tokio::select! {
            _ = out_notified => {}
            incoming = ws.next() => match incoming {
                Some(Ok(WsMessage::Text(text))) => {
                    if let Ok(val) = serde_json::from_str::<Value>(&text)
                        && val["op"].as_u64() == Some(1)
                    {
                        dc.heartbeat_count.fetch_add(1, Ordering::SeqCst);
                        dc.gw_notify.notify_waiters();
                        let ack = json!({ "op": 11 });
                        if ws.send(WsMessage::Text(ack.to_string().into())).await.is_err() {
                            break;
                        }
                    }
                }
                Some(Ok(WsMessage::Ping(p))) => {
                    let _ = ws.send(WsMessage::Pong(p)).await;
                }
                Some(Ok(WsMessage::Close(_))) | Some(Err(_)) | None => break,
                _ => {}
            }
        }
    }
}

pub(super) async fn setup(label: &str) -> TestHarness {
    let root = crate::shared::test_dir(&format!("discord-{label}"));
    let opened = root.join("workspace");
    fs::create_dir_all(&opened).unwrap();
    let opened_str = opened.to_string_lossy().to_string();

    // 1. Fake OpenCode service.
    let oc = Arc::new(FakeOpenCode::default());
    let oc_env = oc.clone();
    let oc_prompt = oc.clone();
    let opened_for_get = opened_str.clone();
    let oc_router = Router::new()
        .route("/api/health", get(|| async { (Status::OK, Json(json!({ "ok": true }))) }))
        .route(
            "/api/session/{id}",
            get(move |Path(id): Path<String>| {
                let dir = opened_for_get.clone();
                async move {
                    if id.starts_with("ses_dc_") {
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

    // 2. Fake Discord WebSocket Gateway server.
    let dc = Arc::new(FakeDiscordState::default());
    let edited = forms.clone();
    let gw_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let gw_addr = gw_listener.local_addr().unwrap();
    let gw_url = format!("ws://{gw_addr}");
    *dc.gateway_url.lock().unwrap() = gw_url.clone();
    let dc_gw = dc.clone();
    let gw_server = tokio::spawn(async move {
        while let Ok((stream, _)) = gw_listener.accept().await {
            let dc = dc_gw.clone();
            tokio::spawn(run_fake_gateway_conn(stream, dc));
        }
    });

    // 3. Fake Discord REST API v10 server.
    let dc_gw_url = gw_url.clone();
    let dc_gw_bot = dc.clone();
    let dc_send = dc.clone();
    let dc_cb = dc.clone();
    let dc_patch = dc.clone();
    let rest_router = Router::new()
        .route(
            "/users/@me",
            get(|headers: HeaderMap| async move {
                match extract_bot_token(&headers) {
                    Some(t) if t == VALID_TOKEN => {
                        (Status::OK, Json(json!({ "id": BOT1_ID, "username": "cn_synth_dc", "bot": true })))
                    }
                    Some(t) if t == VALID_TOKEN_BOT2 => {
                        (Status::OK, Json(json!({ "id": BOT2_ID, "username": "cn_synth_dc2", "bot": true })))
                    }
                    Some(bad) => (
                        Status::UNAUTHORIZED,
                        // Deliberately echo token to prove sanitization redacts it.
                        Json(json!({ "code": 0, "message": format!("401: Unauthorized for {bad}") })),
                    ),
                    None => (Status::UNAUTHORIZED, Json(json!({ "code": 0, "message": "Missing auth" }))),
                }
            }),
        )
        .route(
            "/gateway/bot",
            get(move |headers: HeaderMap| {
                let url = dc_gw_url.clone();
                let dc = dc_gw_bot.clone();
                async move {
                    dc.gateway_bot_calls.fetch_add(1, Ordering::SeqCst);
                    match extract_bot_token(&headers) {
                        Some(t) if t == VALID_TOKEN || t == VALID_TOKEN_BOT2 => {
                            (Status::OK, Json(json!({ "url": url, "shards": 1 })))
                        }
                        _ => (Status::UNAUTHORIZED, Json(json!({ "code": 0, "message": "Unauthorized" }))),
                    }
                }
            }),
        )
        .route(
            "/channels/{channel_id}/messages",
            post(move |Path(channel_id): Path<String>, headers: HeaderMap, Json(body): Json<Value>| {
                let dc = dc_send.clone();
                async move {
                    match extract_bot_token(&headers) {
                        Some(t) if t == VALID_TOKEN || t == VALID_TOKEN_BOT2 => {}
                        _ => return (Status::UNAUTHORIZED, Json(json!({ "message": "Unauthorized" }))),
                    }
                    let mid = dc.next_msg_id.fetch_add(1, Ordering::SeqCst).to_string();
                    let content = body["content"].as_str().unwrap_or("").to_owned();
                    let reply_to = body
                        .get("message_reference")
                        .and_then(|r| r.get("message_id"))
                        .and_then(Value::as_str)
                        .map(str::to_owned);
                    let mut buttons = Vec::new();
                    if let Some(rows) = body.get("components").and_then(Value::as_array) {
                        for row in rows {
                            if let Some(comps) = row.get("components").and_then(Value::as_array) {
                                for comp in comps {
                                    if let (Some(lbl), Some(cid)) = (
                                        comp.get("label").and_then(Value::as_str),
                                        comp.get("custom_id").and_then(Value::as_str),
                                    ) {
                                        buttons.push((lbl.to_owned(), cid.to_owned()));
                                    }
                                }
                            }
                        }
                    }
                    dc.sent.lock().unwrap().push(SentDiscordMsg {
                        message_id: mid.clone(),
                        channel_id,
                        content,
                        reply_to,
                        buttons,
                    });
                    dc.sent_notify.notify_waiters();
                    (Status::OK, Json(json!({ "id": mid })))
                }
            }),
        )
        .route(
            "/channels/{channel_id}/messages/{message_id}",
            patch(
                move |Path((channel_id, message_id)): Path<(String, String)>,
                      headers: HeaderMap,
                      Json(body): Json<Value>| {
                    let dc = dc_patch.clone();
                    edited.edits.lock().unwrap().push(body);
                    async move {
                        match extract_bot_token(&headers) {
                            Some(t) if t == VALID_TOKEN || t == VALID_TOKEN_BOT2 => {}
                            _ => return Status::UNAUTHORIZED,
                        }
                        dc.cleared_components.lock().unwrap().push((channel_id, message_id));
                        dc.clear_notify.notify_waiters();
                        Status::OK
                    }
                },
            ),
        )
        .route(
            "/interactions/{interaction_id}/{interaction_token}/callback",
            post(move |Path((interaction_id, _tok)): Path<(String, String)>, Json(body): Json<Value>| {
                let dc = dc_cb.clone();
                async move {
                    let kind = body["type"].as_u64().unwrap_or(0);
                    dc.interaction_cbs.lock().unwrap().push(RecordedInteractionCb { interaction_id, kind });
                    dc.interaction_notify.notify_waiters();
                    Status::NO_CONTENT
                }
            }),
        )
        .route(
            "/webhooks/{app_id}/{interaction_token}",
            post(|Path((_app_id, _tok)): Path<(String, String)>, Json(_): Json<Value>| async { Status::OK }),
        );
    let rest_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let rest_addr = rest_listener.local_addr().unwrap();
    let rest_server = tokio::spawn(async move {
        let _ = axum::serve(rest_listener, rest_router).await;
    });

    // 4. Build App wired to fake OpenCode and fake Discord REST/Gateway.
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
    app.discord.set_test_endpoints(Some(format!("http://{rest_addr}")), None);
    #[cfg(target_os = "macos")]
    app.discord.set_test_secret_backend(Arc::new(super::secret_tests::SimulatedKeychain::default()));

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

    TestHarness { app, dc, oc, forms, servers: vec![oc_server, gw_server, rest_server] }
}

pub(super) async fn call_dc_route(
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
    let h = setup("config").await;
    let principal = Principal(CancellationToken::new());

    // 1. Path classification and remote catalog.
    assert!(crate::auth_types::is_discord_path("/api/discord/status"));
    assert!(crate::auth_types::is_discord_path("/api/%64iscord/config;v=1"));
    assert!(crate::auth_types::is_bridge_path("/api/discord/pairing"));
    assert!(crate::auth_types::is_bridge_path("/api/telegram/status"));
    assert!(!crate::auth_types::is_discord_path("/api/direct/threads"));

    // 2. A paired server reads the status, never cached.
    let (st, cc, _) = call_dc_route(&h.app, Method::GET, "/api/discord/status", principal.clone(), true, None).await;
    assert_eq!(st, Status::OK);
    assert_eq!(cc.as_deref(), Some("no-store"));

    // 3. Invalid token rejected by /users/@me is never persisted and never echoed in error body.
    let (st, cc, body) = call_dc_route(
        &h.app,
        Method::PUT,
        "/api/discord/config",
        principal.clone(),
        false,
        Some(json!({ "botToken": INVALID_TOKEN, "enabled": true })),
    )
    .await;
    assert_eq!(st, Status::BAD_REQUEST);
    assert_eq!(cc.as_deref(), Some("no-store"));
    let body_text = body.to_string();
    assert!(!body_text.contains(INVALID_TOKEN));
    assert!(!body_text.contains("SYNTHETIC_INVALID_TOKEN"));

    // 4. Valid token verifies via /users/@me + /gateway/bot, masks secret, defaults autoMirror=false.
    let (st, cc, body) = call_dc_route(
        &h.app,
        Method::PUT,
        "/api/discord/config",
        principal.clone(),
        false,
        Some(json!({ "botToken": VALID_TOKEN, "enabled": true })),
    )
    .await;
    assert_eq!(st, Status::OK);
    assert_eq!(cc.as_deref(), Some("no-store"));
    assert_eq!(body["configured"], true);
    assert_eq!(body["enabled"], true);
    assert_eq!(body["autoMirrorNewThreads"], false);
    assert_eq!(body["botId"], BOT1_ID);
    assert_eq!(body["botUsername"], "cn_synth_dc");
    assert_eq!(body["maskedToken"], "SYNTH_:***");
    assert!(!body.to_string().contains(VALID_TOKEN));

    // 5. Delete config wipes everything cleanly.
    let (st, _, _) = call_dc_route(&h.app, Method::DELETE, "/api/discord/config", principal.clone(), false, None).await;
    assert_eq!(st, Status::NO_CONTENT);
    let (st, _, status) =
        call_dc_route(&h.app, Method::GET, "/api/discord/status", principal.clone(), false, None).await;
    assert_eq!(st, Status::OK);
    assert_eq!(status["configured"], false);
    assert_eq!(status["autoMirrorNewThreads"], false);
}

#[tokio::test]
async fn post_test_respects_thread_binding_isolation_and_never_falls_back() {
    let h = setup("test-isolation").await;
    let principal = Principal(CancellationToken::new());

    let (st, _, _) = call_dc_route(
        &h.app,
        Method::PUT,
        "/api/discord/config",
        principal.clone(),
        false,
        Some(json!({ "botToken": VALID_TOKEN, "enabled": true })),
    )
    .await;
    assert_eq!(st, Status::OK);

    // Pair two channels directly through the pairing flow.
    for (cid, uid) in [("900000000000000001", "500000000000000001"), ("900000000000000002", "500000000000000001")] {
        let (challenge, _) = h.app.discord.issue_pairing_code(model::now_ms()).unwrap();
        let norm = model::normalize_pairing_code(&challenge.code).unwrap();
        h.app
            .discord
            .try_complete_pairing_at_epoch(
                None,
                &norm,
                model::PairedChannel {
                    channel_id: cid.into(),
                    channel_type: "dm".into(),
                    guild_id: None,
                    name: None,
                    paired_by_user_id: uid.into(),
                    paired_by_username: Some("owner".into()),
                    paired_at: model::now_ms(),
                },
                model::now_ms(),
            )
            .unwrap();
    }

    // Create two Direct threads; bind only thread A to channel 2.
    let ws = h.app.inner.lock().unwrap().workspaces[0].clone();
    let ta = h
        .app
        .direct
        .publish_agent_message(
            direct::store::PublishInput {
                thread_id: None,
                target: direct::model::ThreadTarget {
                    session_id: "ses_dc_test_a".into(),
                    directory: ws.path.to_string_lossy().into(),
                    mission_id: None,
                },
                title: Some("Thread A".into()),
                label: Some("Alpha".into()),
                kind: direct::model::MessageKind::Update,
                text: "hello a".into(),
                choices: vec![],
                source_ref: None,
                client_message_id: None,
                form: None,
            },
            model::now_ms(),
        )
        .unwrap()
        .thread
        .id;
    let tb = h
        .app
        .direct
        .publish_agent_message(
            direct::store::PublishInput {
                thread_id: None,
                target: direct::model::ThreadTarget {
                    session_id: "ses_dc_test_b".into(),
                    directory: ws.path.to_string_lossy().into(),
                    mission_id: None,
                },
                title: Some("Thread B".into()),
                label: Some("Beta".into()),
                kind: direct::model::MessageKind::Update,
                text: "hello b".into(),
                choices: vec![],
                source_ref: None,
                client_message_id: None,
                form: None,
            },
            model::now_ms(),
        )
        .unwrap()
        .thread
        .id;

    let (st, _, _) = call_dc_route(
        &h.app,
        Method::PUT,
        &format!("/api/discord/bindings/{ta}"),
        principal.clone(),
        false,
        Some(json!({ "channelId": "900000000000000002" })),
    )
    .await;
    assert_eq!(st, Status::OK);

    // 1. Unbound thread B must return 404 (never fall back to defaultChannelId 900...001).
    let (st, _, _) = call_dc_route(
        &h.app,
        Method::POST,
        "/api/discord/test",
        principal.clone(),
        false,
        Some(json!({ "threadId": tb })),
    )
    .await;
    assert_eq!(st, Status::NOT_FOUND);

    // 2. Mismatched channelId for bound thread A must return 400.
    let (st, _, _) = call_dc_route(
        &h.app,
        Method::POST,
        "/api/discord/test",
        principal.clone(),
        false,
        Some(json!({ "threadId": ta, "channelId": "900000000000000001" })),
    )
    .await;
    assert_eq!(st, Status::BAD_REQUEST);

    // 3. Bound thread A sends strictly to channel 2.
    let (st, _, resp) = call_dc_route(
        &h.app,
        Method::POST,
        "/api/discord/test",
        principal.clone(),
        false,
        Some(json!({ "threadId": ta })),
    )
    .await;
    assert_eq!(st, Status::OK);
    assert_eq!(resp["ok"], true);
    assert_eq!(resp["channelId"], "900000000000000002");

    // 4. Omitting threadId sends to defaultChannelId (channel 1).
    let (st, _, resp) =
        call_dc_route(&h.app, Method::POST, "/api/discord/test", principal.clone(), false, Some(json!({}))).await;
    assert_eq!(st, Status::OK);
    assert_eq!(resp["channelId"], "900000000000000001");
}
