use super::*;
use crate::{
    App, Shared, Workspace, auth,
    auth::{Principal, remote::DeviceAdmission},
    opencode::Native,
};
use axum::{
    Json, Router,
    body::Body,
    extract::{Path, Request},
    http::{HeaderMap, Method, StatusCode as Status, header},
    routing::{get, post, put},
};
use hyper::service::Service as _;
use serde_json::{Value, json};
use std::{
    fs,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU16, AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio_util::sync::CancellationToken;

#[derive(Clone, Debug)]
pub(super) struct PromptCall {
    pub(super) session_id: String,
    pub(super) directory: Option<String>,
    pub(super) body: Value,
}

#[derive(Clone, Debug)]
pub(super) struct BackgroundCall {
    pub(super) session_id: String,
    pub(super) directory: Option<String>,
    pub(super) had_content_type: bool,
    pub(super) body_empty: bool,
}

#[derive(Default)]
pub(super) struct FakeOpenCodeState {
    pub(super) prompts: Mutex<Vec<PromptCall>>,
    pub(super) backgrounds: Mutex<Vec<BackgroundCall>>,
    pub(super) background_status: AtomicU16,
    pub(super) env_puts: Mutex<Vec<String>>,
    pub(super) recorded_ids: Mutex<Vec<(String, String)>>,
    pub(super) override_session_dir: Mutex<Option<String>>,
    pub(super) relocate_after_env_put: Mutex<Option<String>>,
    pub(super) override_created_at: Mutex<Option<u64>>,
    pub(super) change_created_at_after_env_put: Mutex<Option<u64>>,
    pub(super) env_put_gate: Mutex<Option<(tokio::sync::oneshot::Sender<()>, tokio::sync::oneshot::Receiver<()>)>>,
    pub(super) prompt_gate: Mutex<Option<(tokio::sync::oneshot::Sender<()>, tokio::sync::oneshot::Receiver<()>)>>,
    pub(super) reconcile_payload_override: Mutex<Option<Value>>,
    pub(super) supervised_session: AtomicBool,
    pub(super) switch_to_supervised_after_env_put: AtomicBool,
    pub(super) fail_next_prompt_after_record: AtomicBool,
    pub(super) fail_next_prompt_before_record: AtomicBool,
    pub(super) unmarked_missing_404: AtomicBool,
    pub(super) prompt_delay_ms: AtomicUsize,
    /// Native forms by ID, as `GET /api/session/{id}/form/{form}` returns them.
    pub(super) forms: Mutex<std::collections::BTreeMap<String, Value>>,
    pub(super) form_calls: Mutex<Vec<(Method, String, Value)>>,
}

pub(super) async fn fixture() -> (Shared, Arc<FakeOpenCodeState>, std::path::PathBuf, tokio::task::JoinHandle<()>) {
    let root = crate::shared::test_dir("direct-channel");
    let opened = root.join("workspace");
    fs::create_dir_all(&opened).unwrap();
    let dir_a = opened.clone();
    let fake = Arc::new(FakeOpenCodeState::default());

    let fake_session = fake.clone();
    let fake_get = fake.clone();
    let fake_env = fake.clone();
    let fake_post = fake.clone();
    let fake_bg = fake.clone();
    let (fake_form, fake_reply, fake_cancel) = (fake.clone(), fake.clone(), fake.clone());
    let oc_routes = Router::new()
        .route(
            "/api/session/{id}/form/{form}",
            get(move |Path((_, form)): Path<(String, String)>| {
                let row = fake_form.forms.lock().unwrap().get(&form).cloned();
                async move {
                    match row {
                        Some(row) => (Status::OK, Json(json!({ "data": row }))),
                        None => (Status::NOT_FOUND, Json(json!({ "_tag": "FormNotFoundError", "id": form }))),
                    }
                }
            })
            .delete(move |Path((_, form)): Path<(String, String)>| {
                fake_cancel.form_calls.lock().unwrap().push((Method::DELETE, form.clone(), Value::Null));
                fake_cancel.forms.lock().unwrap().get_mut(&form).unwrap()["state"] = json!({ "status": "cancelled" });
                async { Status::NO_CONTENT }
            }),
        )
        .route(
            "/api/session/{id}/form/{form}/reply",
            post(move |Path((_, form)): Path<(String, String)>, Json(body): Json<Value>| {
                fake_reply.form_calls.lock().unwrap().push((Method::POST, form.clone(), body));
                fake_reply.forms.lock().unwrap().get_mut(&form).unwrap()["state"] = json!({ "status": "answered" });
                async { Status::NO_CONTENT }
            }),
        )
        .route(
            "/api/session/{id}",
            get(move |Path(id): Path<String>| {
                let dir_a = dir_a.clone();
                let fake_session = fake_session.clone();
                async move {
                    let dir = fake_session
                        .override_session_dir
                        .lock()
                        .unwrap()
                        .clone()
                        .unwrap_or_else(|| dir_a.to_string_lossy().into_owned());
                    match id.as_str() {
                        "ses_orion_a"
                        | "ses_orion_b"
                        | "ses_orion_guard_idem"
                        | "ses_orion_guard_fence"
                        | "ses_orion_guard_drift"
                        | "ses_orion_guard_deleted" => {
                            let created =
                                fake_session.override_created_at.lock().unwrap().unwrap_or(1_700_000_000_000u64);
                            let mut data = json!({
                                "id": id,
                                "time": { "created": created },
                                "location": { "directory": dir },
                            });
                            if fake_session.supervised_session.load(Ordering::SeqCst) {
                                data["permissions"] = json!([
                                    { "action": "edit", "resource": "*", "effect": "ask" },
                                    { "action": "shell", "resource": "*", "effect": "ask" }
                                ]);
                            }
                            (Status::OK, Json(json!({ "data": data })))
                        }
                        "ses_cn_schedule_1" => (
                            Status::OK,
                            Json(json!({
                                "data": {
                                    "id": id,
                                    "title": "Mission schedule carrier",
                                    "location": { "directory": dir }
                                }
                            })),
                        ),
                        _ => (Status::NOT_FOUND, Json(json!({ "_tag": "SessionNotFoundError", "sessionID": id }))),
                    }
                }
            }),
        )
        .route(
            "/api/session/{id}/environment",
            put(move |Path(id): Path<String>, Json(_body): Json<Value>| {
                let fake_env = fake_env.clone();
                async move {
                    fake_env.env_puts.lock().unwrap().push(id);
                    let gate = fake_env.env_put_gate.lock().unwrap().take();
                    if let Some((entered, release)) = gate {
                        let _ = entered.send(());
                        let _ = release.await;
                    }
                    if let Some(foreign_dir) = fake_env.relocate_after_env_put.lock().unwrap().take() {
                        *fake_env.override_session_dir.lock().unwrap() = Some(foreign_dir);
                    }
                    if let Some(next_created) = fake_env.change_created_at_after_env_put.lock().unwrap().take() {
                        *fake_env.override_created_at.lock().unwrap() = Some(next_created);
                    }
                    if fake_env.switch_to_supervised_after_env_put.swap(false, Ordering::SeqCst) {
                        fake_env.supervised_session.store(true, Ordering::SeqCst);
                    }
                    (Status::OK, Json(json!({ "ok": true })))
                }
            }),
        )
        .route(
            "/api/session/{id}/message/{mid}",
            get(move |Path((id, mid)): Path<(String, String)>| {
                let fake_get = fake_get.clone();
                async move {
                    if let Some(custom) = fake_get.reconcile_payload_override.lock().unwrap().clone() {
                        return (Status::OK, Json(custom));
                    }
                    let exists = fake_get.recorded_ids.lock().unwrap().iter().any(|(s, m)| s == &id && m == &mid);
                    if exists {
                        (Status::OK, Json(json!({ "data": { "id": mid, "type": "user", "sessionID": id } })))
                    } else if fake_get.unmarked_missing_404.load(Ordering::SeqCst) {
                        (Status::NOT_FOUND, Json(json!({ "error": "not found" })))
                    } else {
                        (
                            Status::NOT_FOUND,
                            Json(json!({ "_tag": "MessageNotFoundError", "sessionID": id, "messageID": mid })),
                        )
                    }
                }
            }),
        )
        .route(
            "/api/session/{id}/prompt",
            post(move |Path(id): Path<String>, headers: HeaderMap, Json(body): Json<Value>| {
                let fake_post = fake_post.clone();
                async move {
                    let delay = fake_post.prompt_delay_ms.load(Ordering::Relaxed);
                    if delay > 0 {
                        tokio::time::sleep(Duration::from_millis(delay as u64)).await;
                    }
                    let gate = fake_post.prompt_gate.lock().unwrap().take();
                    if let Some((entered, release)) = gate {
                        let _ = entered.send(());
                        let _ = release.await;
                    }
                    let directory = headers
                        .get("x-opencode-directory")
                        .and_then(|v| v.to_str().ok())
                        .and_then(|v| percent_encoding::percent_decode_str(v).decode_utf8().ok())
                        .map(|s| s.into_owned());
                    fake_post.prompts.lock().unwrap().push(PromptCall {
                        session_id: id.clone(),
                        directory,
                        body: body.clone(),
                    });

                    if fake_post.fail_next_prompt_before_record.swap(false, Ordering::SeqCst) {
                        return (Status::BAD_GATEWAY, Json(json!({ "error": "transient error before save" })));
                    }
                    if let Some(mid) = body["id"].as_str() {
                        fake_post.recorded_ids.lock().unwrap().push((id, mid.to_owned()));
                    }
                    if fake_post.fail_next_prompt_after_record.swap(false, Ordering::SeqCst) {
                        return (Status::BAD_GATEWAY, Json(json!({ "error": "dropped after save" })));
                    }
                    (Status::OK, Json(json!({ "data": { "id": body["id"] } })))
                }
            })
            .layer(axum::extract::DefaultBodyLimit::disable()),
        )
        .route(
            "/api/session/{id}/background",
            post(move |Path(id): Path<String>, headers: HeaderMap, body: axum::body::Bytes| {
                let fake_bg = fake_bg.clone();
                async move {
                    let directory = headers
                        .get("x-opencode-directory")
                        .and_then(|v| v.to_str().ok())
                        .and_then(|v| percent_encoding::percent_decode_str(v).decode_utf8().ok())
                        .map(|s| s.into_owned());
                    fake_bg.backgrounds.lock().unwrap().push(BackgroundCall {
                        session_id: id,
                        directory,
                        had_content_type: headers.contains_key(header::CONTENT_TYPE),
                        body_empty: body.is_empty(),
                    });
                    let code = fake_bg.background_status.load(Ordering::SeqCst);
                    Status::from_u16(if code == 0 { 204 } else { code }).unwrap_or(Status::NO_CONTENT)
                }
            }),
        );

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let native = Native::test_connection(listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, oc_routes).await.unwrap() });
    let auth = auth::Auth::new(auth::Settings {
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
    let app = Arc::new(App::new(
        auth,
        0,
        root.clone(),
        root.clone(),
        false,
        settings,
        Value::Null,
        native,
        Default::default(),
        None,
        crate::files::watch::Watches::new(tokio::sync::mpsc::channel(1).0),
    ));
    app.inner.lock().unwrap().workspaces.push(Workspace {
        id: uuid::Uuid::new_v4(),
        request_id: None,
        location: json!({ "directory": opened }),
        path: opened.clone(),
        name: None,
        status: "running",
        proxy_path: String::new(),
        binary_id: Default::default(),
        binary_label: String::new(),
        created_at: String::new(),
        updated_at: String::new(),
        temporary: None,
    });
    (app, fake, opened, server)
}

pub(super) async fn call_route(
    app: &Shared,
    method: Method,
    path: &str,
    principal: Principal,
    device: Option<DeviceAdmission>,
    body: Option<Value>,
) -> (Status, Value) {
    let router = routes().with_state(app.clone());
    let mut builder = Request::builder().method(method).uri(path);
    let payload = if let Some(b) = body {
        builder = builder.header("content-type", "application/json");
        Body::from(b.to_string())
    } else {
        Body::empty()
    };
    let mut req = builder.body(payload).unwrap();
    req.extensions_mut().insert(principal);
    if let Some(d) = device {
        req.extensions_mut().insert(d);
    }
    let resp = hyper_util::service::TowerToHyperService::new(router).call(req).await.unwrap();
    let status = resp.status();
    assert_eq!(
        resp.headers().get(header::CACHE_CONTROL).and_then(|v| v.to_str().ok()),
        Some("no-store"),
        "all /api/direct/* responses (success, error, and fallback) must set Cache-Control: no-store"
    );
    let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

#[tokio::test]
async fn round_trip_publish_reply_and_idempotent_concurrent_retries_deliver_once() {
    let (app, fake, opened, server) = fixture().await;
    let sub = app.events.subscribe();

    // 1. Agent publishes a question with choices and a typed sourceRef + version.
    let published = bridge(
        &app,
        "direct-publish",
        "ses_orion_a",
        Some(json!({
            "title": "Plan ORI_010_020",
            "label": "Orion",
            "missionId": "msn_orion_1",
            "kind": "decision",
            "text": "Plan complet. Valider la livraison ?",
            "choices": [
                { "id": "approve", "label": "Valider" },
                { "id": "fix", "label": "Corriger d'abord" }
            ],
            "sourceRef": { "kind": "workflow_visa", "id": "ORI_010_020", "version": "v3" },
            "clientMessageId": "agent-pub-1"
        })),
    )
    .await
    .unwrap()
    .0;
    assert_eq!(published["result"]["deduplicated"], false);
    let thread_id = published["result"]["thread"]["id"].as_str().unwrap().to_owned();
    let agent_msg_id = published["result"]["message"]["id"].as_str().unwrap().to_owned();
    assert_eq!(published["result"]["thread"]["needsReply"], true);
    assert_eq!(published["result"]["thread"]["unreadCount"], 1);
    assert_eq!(published["result"]["message"]["sourceRef"]["version"], "v3");

    // Agent publish retry with same clientMessageId is deduplicated.
    let dup_pub = bridge(
        &app,
        "direct-publish",
        "ses_orion_a",
        Some(json!({
            "kind": "decision",
            "text": "Plan complet. Valider la livraison ?",
            "clientMessageId": "agent-pub-1"
        })),
    )
    .await
    .unwrap()
    .0;
    assert_eq!(dup_pub["result"]["deduplicated"], true);
    assert_eq!(dup_pub["result"]["message"]["id"], agent_msg_id);

    // 2. Authorized remote device lists and reads the thread.
    let principal = Principal(CancellationToken::new());
    let device_id = uuid::Uuid::new_v4();
    let device = Some(DeviceAdmission { id: device_id, logout_epoch: 0 });
    let (status, listed) = call_route(&app, Method::GET, "/api/direct/threads", principal.clone(), device, None).await;
    assert_eq!(status, Status::OK);
    assert_eq!(listed["threads"].as_array().unwrap().len(), 1);
    assert_eq!(listed["threads"][0]["id"], thread_id);

    // 3. Two concurrent replies with the same clientMessageId serialize and deliver ONCE.
    fake.prompt_delay_ms.store(60, Ordering::Relaxed);
    let reply_body = json!({
        "clientMessageId": "reply-idem-1",
        "inReplyTo": agent_msg_id,
        "choiceId": "approve",
        "sourceRef": { "kind": "workflow_visa", "id": "ORI_010_020", "version": "v3" },
        "text": "OK pour moi sur la v3."
    });
    let reply_path = format!("/api/direct/threads/{thread_id}/replies");
    let (r1, r2) = tokio::join!(
        call_route(&app, Method::POST, &reply_path, principal.clone(), device, Some(reply_body.clone())),
        call_route(&app, Method::POST, &reply_path, principal.clone(), device, Some(reply_body.clone())),
    );
    assert_eq!(r1.0, Status::OK);
    assert_eq!(r2.0, Status::OK);
    assert_eq!(r1.1["message"]["id"], r2.1["message"]["id"]);
    assert_eq!(r1.1["message"]["delivery"]["status"], "delivered");
    assert_eq!(r1.1["message"]["deviceId"], device_id.to_string());
    assert!(r1.1["deduplicated"] == true || r2.1["deduplicated"] == true);

    // A third sequential retry after reconnect also delivers zero extra prompts.
    let (r3_status, r3_body) =
        call_route(&app, Method::POST, &reply_path, principal.clone(), device, Some(reply_body)).await;
    assert_eq!(r3_status, Status::OK);
    assert_eq!(r3_body["deduplicated"], true);

    // Verify OpenCode received PUT /environment and EXACTLY ONE POST /prompt to ses_orion_a.
    assert_eq!(fake.env_puts.lock().unwrap().as_slice(), &["ses_orion_a".to_owned()]);
    let prompts = fake.prompts.lock().unwrap().clone();
    assert_eq!(prompts.len(), 1, "target session must receive exactly one prompt");
    assert_eq!(prompts[0].session_id, "ses_orion_a");
    assert_eq!(prompts[0].directory.as_deref(), Some(opened.to_str().unwrap()));
    assert_eq!(prompts[0].body["delivery"], "steer");
    let text = prompts[0].body["text"].as_str().unwrap();
    assert_eq!(
        text,
        format!(
            "[Direct {thread_id} · reply to {agent_msg_id} · choice: Valider (approve) \
             · source: workflow_visa:ORI_010_020@v3 · reply in Direct first, before continuing]\n\n\
             OK pour moi sur la v3."
        )
    );
    let backgrounds = fake.backgrounds.lock().unwrap().clone();
    assert_eq!(backgrounds.len(), 1, "fresh reply must trigger one /background call across retries");
    assert_eq!(backgrounds[0].session_id, "ses_orion_a");
    assert_eq!(backgrounds[0].directory.as_deref(), Some(opened.to_str().unwrap()));
    assert!(!backgrounds[0].had_content_type);
    assert!(backgrounds[0].body_empty);

    // SSE event emitted.
    let ev = app.events.pop(&sub);
    assert!(matches!(ev, crate::events::Next::Frame(_)));

    // Persisted store survives reload from disk.
    let reloaded = DirectState::new(&app.data);
    let thread = reloaded.get_thread(&thread_id).unwrap();
    assert_eq!(thread.messages.len(), 2);
    assert_eq!(thread.needs_reply, false);
    assert_eq!(thread.unread_count, 0);

    server.abort();
}

#[tokio::test]
async fn reconnect_retry_reconciles_recorded_message_without_double_delivery() {
    let (app, fake, _opened, server) = fixture().await;
    let published =
        bridge(&app, "direct-publish", "ses_orion_a", Some(json!({ "kind": "question", "text": "Continuer ?" })))
            .await
            .unwrap()
            .0;
    let thread_id = published["result"]["thread"]["id"].as_str().unwrap().to_owned();
    let principal = Principal(CancellationToken::new());
    let path = format!("/api/direct/threads/{thread_id}/replies");

    // Case 1: upstream drops AFTER recording message -> retry must reconcile and NOT POST again.
    fake.fail_next_prompt_after_record.store(true, Ordering::SeqCst);
    let body1 = json!({ "clientMessageId": "drop-after-save", "text": "Oui" });
    let (s1, b1) = call_route(&app, Method::POST, &path, principal.clone(), None, Some(body1.clone())).await;
    assert_eq!(s1, Status::OK);
    assert_eq!(b1["message"]["delivery"]["status"], "failed");
    assert_eq!(b1["thread"]["needsReply"], true, "failed delivery must keep needsReply true");
    assert_eq!(fake.prompts.lock().unwrap().len(), 1);

    let (s2, b2) = call_route(&app, Method::POST, &path, principal.clone(), None, Some(body1)).await;
    assert_eq!(s2, Status::OK);
    assert_eq!(b2["message"]["delivery"]["status"], "delivered");
    assert_eq!(b2["deduplicated"], true, "reconciled delivery must report deduplicated=true");
    assert_eq!(b2["thread"]["needsReply"], false, "reconciled delivery clears needsReply");
    assert_eq!(fake.prompts.lock().unwrap().len(), 1, "reconciled message must not be re-posted");
    assert_eq!(fake.backgrounds.lock().unwrap().len(), 0, "failed or reconciled prompt must not call /background");

    // Case 2: upstream fails BEFORE recording -> structured MessageNotFoundError allows one retry with same ID.
    fake.fail_next_prompt_before_record.store(true, Ordering::SeqCst);
    let body2 = json!({ "clientMessageId": "drop-before-save", "text": "Reessaie" });
    let (s3, b3) = call_route(&app, Method::POST, &path, principal.clone(), None, Some(body2.clone())).await;
    assert_eq!(s3, Status::OK);
    assert_eq!(b3["message"]["delivery"]["status"], "failed");
    assert_eq!(b3["deduplicated"], false);
    let first_oc_id = b3["message"]["delivery"]["opencodeMessageId"].as_str().unwrap().to_owned();

    // Case 2a: an unmarked generic 404 during reconciliation MUST fail closed without re-POSTing.
    fake.unmarked_missing_404.store(true, Ordering::SeqCst);
    let (s3b, b3b) = call_route(&app, Method::POST, &path, principal.clone(), None, Some(body2.clone())).await;
    assert_eq!(s3b, Status::OK);
    assert_eq!(b3b["message"]["delivery"]["status"], "failed");
    assert_eq!(fake.prompts.lock().unwrap().len(), 2, "unmarked 404 must not re-POST prompt");
    fake.unmarked_missing_404.store(false, Ordering::SeqCst);

    // Case 2b: malformed 200 OK reconciliation payloads (missing type, assistant type, non-string sessionID) fail closed.
    for malformed in [
        json!({ "data": { "id": first_oc_id } }),
        json!({ "data": { "id": first_oc_id, "type": "assistant", "sessionID": "ses_orion_a" } }),
        json!({ "data": { "id": first_oc_id, "type": "user", "sessionID": 123 } }),
    ] {
        *fake.reconcile_payload_override.lock().unwrap() = Some(malformed);
        let (sm, bm) = call_route(&app, Method::POST, &path, principal.clone(), None, Some(body2.clone())).await;
        assert_eq!(sm, Status::OK);
        assert_eq!(bm["message"]["delivery"]["status"], "failed");
        assert_eq!(fake.prompts.lock().unwrap().len(), 2, "malformed 200 reconciliation must fail closed");
    }
    *fake.reconcile_payload_override.lock().unwrap() = None;

    // Case 2c: structured MessageNotFoundError confirms absence and re-POSTs once with the exact same ID.
    let (s4, b4) = call_route(&app, Method::POST, &path, principal.clone(), None, Some(body2)).await;
    assert_eq!(s4, Status::OK);
    assert_eq!(b4["message"]["delivery"]["status"], "delivered");
    assert_eq!(b4["deduplicated"], false, "fresh retry after confirmed absence is not deduplicated");
    assert_eq!(b4["message"]["delivery"]["opencodeMessageId"], first_oc_id);
    assert_eq!(fake.prompts.lock().unwrap().len(), 3);
    assert_eq!(fake.backgrounds.lock().unwrap().len(), 1, "only fresh successful POST /prompt calls /background");
    assert_eq!(fake.prompts.lock().unwrap()[1].body["id"], first_oc_id);
    assert_eq!(fake.prompts.lock().unwrap()[2].body["id"], first_oc_id);

    // Case 3: session relocates to an unowned foreign directory right after PUT /environment -> POST /prompt MUST NOT fire.
    let foreign_dir = crate::shared::test_dir("direct-foreign-relocate");
    *fake.relocate_after_env_put.lock().unwrap() = Some(foreign_dir.to_string_lossy().into_owned());
    let (s5, b5) = call_route(
        &app,
        Method::POST,
        &path,
        principal,
        None,
        Some(json!({ "clientMessageId": "relocate-mid-flight", "text": "Should fail closed" })),
    )
    .await;
    assert_eq!(s5, Status::OK);
    assert_eq!(b5["message"]["delivery"]["status"], "failed");
    assert_eq!(fake.prompts.lock().unwrap().len(), 3, "relocated session must never receive POST /prompt");

    server.abort();
}

#[tokio::test]
async fn reply_files_reach_the_session_or_the_reply_is_not_delivered() {
    let (app, fake, _opened, server) = fixture().await;
    let published = bridge(&app, "direct-publish", "ses_orion_a", Some(json!({ "text": "Send it" }))).await.unwrap().0;
    let thread_id = published["result"]["thread"]["id"].as_str().unwrap().to_owned();
    let principal = Principal(CancellationToken::new());
    let path = format!("/api/direct/threads/{thread_id}/replies");
    let post = |body: Value| call_route(&app, Method::POST, &path, principal.clone(), None, Some(body));
    // Above the 64 KiB of a text reply and axum's 2 MiB default.
    let uri = format!("data:image/png;base64,{}", "A".repeat(4 * 1024 * 1024));
    let files = json!([{ "name": "shot.png", "uri": uri }]);
    let body = json!({ "clientMessageId": "with-file", "text": "Look", "files": files });

    fake.fail_next_prompt_before_record.store(true, Ordering::SeqCst);
    let (status, failed) = post(body.clone()).await;
    assert_eq!(status, Status::OK);
    assert_eq!(failed["message"]["delivery"]["status"], "failed");
    assert_eq!(failed["message"]["files"][0]["size"], 3 * 1024 * 1024);
    let store = fs::read_to_string(app.data.join("direct-threads.json")).unwrap();
    assert!(store.contains("shot.png") && !store.contains("base64"), "the store keeps no contents");

    // A retry that lost or changed the file is refused.
    for changed in [json!([]), json!([{ "name": "shot.png", "uri": "data:image/png;base64,AAAA" }])] {
        let (status, _) = post(json!({ "clientMessageId": "with-file", "text": "Look", "files": changed })).await;
        assert_eq!(status, Status::CONFLICT);
    }
    assert_eq!(fake.prompts.lock().unwrap().len(), 1);

    let (_, sent) = post(body).await;
    assert_eq!(sent["message"]["delivery"]["status"], "delivered");
    let prompts = fake.prompts.lock().unwrap().clone();
    assert_eq!(prompts.len(), 2);
    assert_eq!(prompts[1].body["files"], files);

    // Files alone. OpenCode returns them inline, so the lost-response check reads more than 1 MiB.
    fake.fail_next_prompt_after_record.store(true, Ordering::SeqCst);
    let alone = json!({ "clientMessageId": "files-alone", "text": "", "files": files });
    let (_, lost) = post(alone.clone()).await;
    let id = lost["message"]["delivery"]["opencodeMessageId"].clone();
    *fake.reconcile_payload_override.lock().unwrap() =
        Some(json!({ "data": { "id": id, "type": "user", "files": [{ "data": "A".repeat(4 * 1024 * 1024) }] } }));
    let (_, found) = post(alone).await;
    assert_eq!(found["message"]["delivery"]["status"], "delivered");
    assert_eq!(fake.prompts.lock().unwrap().len(), 3);

    server.abort();
}

#[tokio::test]
async fn eviction_at_max_threads_unread_cap_and_byte_budget_preserve_isolation() {
    let root = crate::shared::test_dir("direct-channel-bounds");
    let state = DirectState::new(&root);

    // 1. Fill all MAX_THREADS slots with unread question threads, then publish from a 129th session.
    for i in 0..model::MAX_THREADS {
        let out = state
            .publish_agent_message(
                store::PublishInput {
                    thread_id: None,
                    target: model::ThreadTarget {
                        session_id: format!("ses_fill_{i}"),
                        directory: root.to_string_lossy().into_owned(),
                        mission_id: None,
                    },
                    title: Some(format!("Thread {i}")),
                    label: None,
                    kind: model::MessageKind::Question,
                    text: format!("Question {i}"),
                    choices: Vec::new(),
                    source_ref: None,
                    client_message_id: None,
                    form: None,
                },
                1_000 + i as u64,
            )
            .unwrap();
        assert_eq!(out.thread.target.session_id, format!("ses_fill_{i}"));
    }

    let overflow = state
        .publish_agent_message(
            store::PublishInput {
                thread_id: None,
                target: model::ThreadTarget {
                    session_id: "ses_fill_128".into(),
                    directory: root.to_string_lossy().into_owned(),
                    mission_id: None,
                },
                title: Some("Thread 128".into()),
                label: None,
                kind: model::MessageKind::Update,
                text: "Isolated 129th session".into(),
                choices: Vec::new(),
                source_ref: None,
                client_message_id: None,
                form: None,
            },
            500, // Even with an older timestamp, the brand-new thread must NEVER self-evict.
        )
        .unwrap();
    assert_eq!(overflow.thread.target.session_id, "ses_fill_128");
    assert_eq!(overflow.thread.messages.len(), 1);
    assert_eq!(overflow.thread.messages[0].text, "Isolated 129th session");
    assert_eq!(state.list_summaries().unwrap().len(), model::MAX_THREADS);

    // 2. Publishing more than MAX_MESSAGES_PER_THREAD unread messages caps unread_count to retained messages.
    let active_tid = overflow.thread.id.clone();
    for i in 0..(model::MAX_MESSAGES_PER_THREAD + 5) {
        state
            .publish_agent_message(
                store::PublishInput {
                    thread_id: Some(active_tid.clone()),
                    target: model::ThreadTarget {
                        session_id: "ses_fill_128".into(),
                        directory: root.to_string_lossy().into_owned(),
                        mission_id: None,
                    },
                    title: None,
                    label: None,
                    kind: model::MessageKind::Update,
                    text: format!("Burst message {i}"),
                    choices: Vec::new(),
                    source_ref: None,
                    client_message_id: None,
                    form: None,
                },
                2_000 + i as u64,
            )
            .unwrap();
    }
    let after_burst = state.get_thread(&active_tid).unwrap();
    assert_eq!(after_burst.messages.len(), model::MAX_MESSAGES_PER_THREAD);
    assert_eq!(after_burst.unread_count as usize, model::MAX_MESSAGES_PER_THREAD);

    // 3. Large messages across threads trigger byte-budget compaction and keep subsequent writes working.
    let budget_root = crate::shared::test_dir("direct-channel-byte-budget");
    let budget_state = DirectState::with_budgets(&budget_root, 32 * 1024, 24 * 1024);
    let big_text = "x".repeat(model::MAX_TEXT_CHARS);
    for t in 0..8 {
        for m in 0..2 {
            budget_state
                .publish_agent_message(
                    store::PublishInput {
                        thread_id: None,
                        target: model::ThreadTarget {
                            session_id: format!("ses_big_{t}"),
                            directory: budget_root.to_string_lossy().into_owned(),
                            mission_id: None,
                        },
                        title: Some(format!("Big {t}")),
                        label: None,
                        kind: model::MessageKind::Question,
                        text: big_text.clone(),
                        choices: Vec::new(),
                        source_ref: None,
                        client_message_id: None,
                        form: None,
                    },
                    10_000 + (t * 10 + m) as u64,
                )
                .unwrap();
        }
    }
    let bytes_on_disk = fs::metadata(budget_root.join("direct-threads.json")).unwrap().len() as usize;
    assert!(bytes_on_disk <= 24 * 1024, "compacted store must stay within write budget");

    let latest_tid = budget_state.list_for_session("ses_big_7", None).unwrap()[0].id.clone();
    let prepared = budget_state
        .prepare_user_reply(
            store::ReplyInput {
                thread_id: latest_tid.clone(),
                text: "Reply after compaction".into(),
                in_reply_to: None,
                choice_id: None,
                source_ref: None,
                client_message_id: "compact-reply-1".into(),
                device_id: None,
            },
            Vec::new(),
            20_000,
        )
        .unwrap();
    budget_state.record_delivery_attempt(&latest_tid, &prepared.message.id).unwrap();
    let (done_thread, done_msg) = budget_state.finish_delivery(&latest_tid, &prepared.message.id, Ok(20_001)).unwrap();
    assert_eq!(done_msg.delivery.unwrap().status, model::DeliveryStatus::Delivered);
    assert_eq!(done_thread.needs_reply, false);
    budget_state.mark_read(&latest_tid, None).unwrap();
    assert!(
        fs::metadata(budget_root.join("direct-threads.json")).unwrap().len() as usize <= 32 * 1024,
        "post-delivery metadata updates must remain within hard ceiling"
    );
}

#[tokio::test]
async fn routing_uses_canonical_session_identity_not_display_label_and_enforces_rights() {
    let (app, fake, _opened, server) = fixture().await;

    // Two distinct sessions share the exact same display label "Orion".
    let pub_a =
        bridge(&app, "direct-publish", "ses_orion_a", Some(json!({ "label": "Orion", "text": "Message from A" })))
            .await
            .unwrap()
            .0;
    let pub_b =
        bridge(&app, "direct-publish", "ses_orion_b", Some(json!({ "label": "Orion", "text": "Message from B" })))
            .await
            .unwrap()
            .0;
    let tid_a = pub_a["result"]["thread"]["id"].as_str().unwrap().to_owned();
    let tid_b = pub_b["result"]["thread"]["id"].as_str().unwrap().to_owned();
    assert_ne!(tid_a, tid_b);

    // Session B cannot publish into or read session A's thread.
    let err_pub = bridge(&app, "direct-publish", "ses_orion_b", Some(json!({ "threadId": tid_a, "text": "Hijack" })))
        .await
        .unwrap_err();
    assert_eq!(err_pub.0, Status::FORBIDDEN);
    let err_read = bridge(&app, "direct-read", "ses_orion_b", Some(json!({ "threadId": tid_a }))).await.unwrap_err();
    assert_eq!(err_read.0, Status::FORBIDDEN);

    // Schedule carrier session is rejected.
    let err_carrier =
        bridge(&app, "direct-publish", "ses_cn_schedule_1", Some(json!({ "text": "Carrier" }))).await.unwrap_err();
    assert_eq!(err_carrier.0, Status::FORBIDDEN);

    // Replying to thread A delivers strictly to ses_orion_a, never ses_orion_b.
    let principal = Principal(CancellationToken::new());
    let (status, _) = call_route(
        &app,
        Method::POST,
        &format!("/api/direct/threads/{tid_a}/replies"),
        principal.clone(),
        None,
        Some(json!({ "clientMessageId": "to-a", "text": "Pour A uniquement" })),
    )
    .await;
    assert_eq!(status, Status::OK);
    let prompts = fake.prompts.lock().unwrap();
    assert_eq!(prompts.len(), 1);
    assert_eq!(prompts[0].session_id, "ses_orion_a");

    // Revoked/cancelled principal is rejected with 401 on user routes.
    let revoked_token = CancellationToken::new();
    revoked_token.cancel();
    let revoked = Principal(revoked_token);
    let (unauth, _) = call_route(&app, Method::GET, "/api/direct/threads", revoked.clone(), None, None).await;
    assert_eq!(unauth, Status::UNAUTHORIZED);

    // Mark read clears unread count on thread B, stays monotonic against older message IDs,
    // and emits no redundant SSE event on no-op read receipts.
    let pub_b2 = bridge(&app, "direct-publish", "ses_orion_b", Some(json!({ "text": "Second message from B" })))
        .await
        .unwrap()
        .0;
    let first_b_msg = pub_b["result"]["message"]["id"].as_str().unwrap().to_owned();
    let second_b_msg = pub_b2["result"]["message"]["id"].as_str().unwrap().to_owned();
    let sub = app.events.subscribe();
    let (read_status, read_body) =
        call_route(&app, Method::POST, &format!("/api/direct/threads/{tid_b}/read"), principal.clone(), None, None)
            .await;
    assert_eq!(read_status, Status::OK);
    assert_eq!(read_body["thread"]["unreadCount"], 0);
    assert_eq!(read_body["thread"]["lastReadMessageId"], second_b_msg);
    assert!(matches!(app.events.pop(&sub), crate::events::Next::Frame(_)), "advancing read must emit SSE");
    let (older_status, older_body) = call_route(
        &app,
        Method::POST,
        &format!("/api/direct/threads/{tid_b}/read"),
        principal.clone(),
        None,
        Some(json!({ "messageId": first_b_msg })),
    )
    .await;
    assert_eq!(older_status, Status::OK);
    assert_eq!(older_body["thread"]["unreadCount"], 0);
    assert_eq!(older_body["thread"]["lastReadMessageId"], second_b_msg);
    assert!(matches!(app.events.pop(&sub), crate::events::Next::Empty), "no-op mark_read must not emit SSE");

    // Supervised session delivery succeeds after permission refresh; mid-flight transition fails closed.
    drop(prompts);
    fake.supervised_session.store(true, Ordering::SeqCst);
    let (sup_status, sup_body) = call_route(
        &app,
        Method::POST,
        &format!("/api/direct/threads/{tid_a}/replies"),
        principal.clone(),
        None,
        Some(json!({ "clientMessageId": "supervised-ok", "text": "Reply to supervised session" })),
    )
    .await;
    assert_eq!(sup_status, Status::OK);
    assert_eq!(
        sup_body["message"]["delivery"]["status"], "delivered",
        "Supervised sessions must deliver after pre-send permission check"
    );
    assert_eq!(fake.prompts.lock().unwrap().len(), 2);

    fake.supervised_session.store(false, Ordering::SeqCst);
    fake.switch_to_supervised_after_env_put.store(true, Ordering::SeqCst);
    let (flip_status, flip_body) = call_route(
        &app,
        Method::POST,
        &format!("/api/direct/threads/{tid_a}/replies"),
        principal,
        None,
        Some(json!({ "clientMessageId": "midflight-supervised", "text": "Must fail closed" })),
    )
    .await;
    assert_eq!(flip_status, Status::OK);
    assert_eq!(flip_body["message"]["delivery"]["status"], "failed");
    assert_eq!(fake.prompts.lock().unwrap().len(), 2, "mid-flight Autonomous->Supervised transition must not dispatch");

    // Preview-capability host refuses both literal and percent-encoded /api/direct/* with 404 + no-store.
    let preview_router = Router::new()
        .fallback(|| async { (Status::OK, "unexpected") })
        .layer(axum::middleware::from_fn_with_state(app.clone(), crate::previews::admit_local));
    for raw_path in ["/api/direct/threads", "/%61pi/direct/threads", "/api/%64irect/threads;v=1"] {
        let req = Request::builder()
            .method(Method::GET)
            .uri(raw_path)
            .header(header::HOST, format!("{}.preview.localhost:{}", uuid::Uuid::new_v4(), app.port))
            .body(Body::empty())
            .unwrap();
        let resp = hyper_util::service::TowerToHyperService::new(preview_router.clone()).call(req).await.unwrap();
        assert_eq!(resp.status(), Status::NOT_FOUND, "preview host must refuse {raw_path}");
        assert_eq!(
            resp.headers().get(header::CACHE_CONTROL).and_then(|v| v.to_str().ok()),
            Some("no-store"),
            "preview host refusal for {raw_path} must set Cache-Control: no-store"
        );
    }

    // The no-store path predicate also covers encoded and suffixed forms.
    assert!(crate::auth_types::is_direct_path("/api/direct/threads"));
    assert!(crate::auth_types::is_direct_path("/api/%64irect/threads;v=1"));
    assert!(!crate::auth_types::is_direct_path("/api/workspaces"));

    server.abort();
}

#[tokio::test]
async fn direct_publish_triggers_push_and_read_suppresses_stale_alert() {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    use ring::{
        agreement::{ECDH_P256, EphemeralPrivateKey},
        rand::{SecureRandom, SystemRandom},
    };

    let (app, _fake, _opened, server) = fixture().await;
    let sent = Arc::new(Mutex::new(Vec::<String>::new()));
    let sent_hook = sent.clone();
    app.push.set_test_sender(Some(Arc::new(move |endpoint, _, _, _| {
        sent_hook.lock().unwrap().push(endpoint.url.to_string());
        crate::push::transport::PushSendOutcome::Delivered
    })));

    let rng = SystemRandom::new();
    let priv_key = EphemeralPrivateKey::generate(&ECDH_P256, &rng).unwrap();
    let pub_key = priv_key.compute_public_key().unwrap();
    let mut auth = [0u8; 16];
    rng.fill(&mut auth).unwrap();
    let caller = crate::push::store::PushCaller::for_device(uuid::Uuid::new_v4(), "https://remote.example".into());
    app.push
        .upsert_subscription(
            &caller,
            "https://fcm.googleapis.com/fcm/send/direct-e2e",
            &URL_SAFE_NO_PAD.encode(pub_key.as_ref()),
            &URL_SAFE_NO_PAD.encode(auth),
            crate::push::store::PushPreferences::default(),
            1_000,
        )
        .unwrap();

    // Publish via direct bridge -> triggers one push alert.
    let published = bridge(
        &app,
        "direct-publish",
        "ses_orion_a",
        Some(json!({ "text": "Validation requise", "kind": "question", "clientMessageId": "push-e2e-1" })),
    )
    .await
    .unwrap()
    .0;
    let tid = published["result"]["thread"]["id"].as_str().unwrap().to_owned();
    let mid = published["result"]["message"]["id"].as_str().unwrap().to_owned();
    assert!(app.direct.has_unhandled_message(&tid, &mid));
    tokio::time::sleep(Duration::from_millis(80)).await;
    assert_eq!(sent.lock().unwrap().len(), 1);

    // Marking thread read marks it handled; has_unhandled_message flips to false and suppresses further push.
    let principal = Principal(CancellationToken::new());
    let (read_status, _) =
        call_route(&app, Method::POST, &format!("/api/direct/threads/{tid}/read"), principal.clone(), None, None).await;
    assert_eq!(read_status, Status::OK);
    assert!(!app.direct.has_unhandled_message(&tid, &mid));
    crate::push::notify_direct_message(&app, &tid, "ses_orion_a", &mid);
    tokio::time::sleep(Duration::from_millis(80)).await;
    assert_eq!(sent.lock().unwrap().len(), 1, "read thread must not re-alert");

    // Partial read of M2 must NOT suppress a newer unread message M3 (even within the same millisecond).
    let pub_2 = bridge(
        &app,
        "direct-publish",
        "ses_orion_a",
        Some(json!({ "threadId": tid, "text": "Message M2", "clientMessageId": "push-e2e-2" })),
    )
    .await
    .unwrap()
    .0;
    let mid2 = pub_2["result"]["message"]["id"].as_str().unwrap().to_owned();
    let pub_3 = bridge(
        &app,
        "direct-publish",
        "ses_orion_a",
        Some(json!({ "threadId": tid, "text": "Message M3", "clientMessageId": "push-e2e-3" })),
    )
    .await
    .unwrap()
    .0;
    let mid3 = pub_3["result"]["message"]["id"].as_str().unwrap().to_owned();
    let (partial_status, partial_body) = call_route(
        &app,
        Method::POST,
        &format!("/api/direct/threads/{tid}/read"),
        principal,
        None,
        Some(json!({ "messageId": mid2 })),
    )
    .await;
    assert_eq!(partial_status, Status::OK);
    assert_eq!(partial_body["thread"]["unreadCount"], 1);
    assert!(!app.direct.has_unhandled_message(&tid, &mid2));
    assert!(app.direct.has_unhandled_message(&tid, &mid3));
    tokio::time::sleep(Duration::from_millis(80)).await;
    assert!(sent.lock().unwrap().len() >= 2, "partial read up to M2 must never suppress newer unread message M3");

    server.abort();
}
