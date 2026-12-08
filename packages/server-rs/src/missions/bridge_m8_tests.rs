//! End-to-end bridge dispatch tests for the M8 Missions commands against a local fake native service.
use crate::{App, Workspace, missions::wire::sign};
use axum::{
    Json, Router,
    body::Body,
    extract::{Path, Query, State},
    http::{HeaderValue, Method, Request, StatusCode, header},
    routing::{delete, get, post, put},
};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[derive(Default)]
struct FakeState {
    prompted: Vec<(String, Value)>,
    interrupted: Vec<String>,
    control_calls: Vec<Value>,
    control_replies: VecDeque<Value>,
    panel_override: Option<Value>,
    extra_tasks: Vec<Value>,
    task_status: String,
    /// Bytes added to the project snapshot, as a project with many Missions has.
    snapshot_padding: usize,
    snapshot_calls: usize,
    hold_owner: Option<Arc<tokio::sync::Notify>>,
    control_action: Option<&'static str>,
    slow_owner: usize,
    queued: Vec<Value>,
}

async fn spawn_fake_native(dir: String, state: Arc<Mutex<FakeState>>) -> std::net::SocketAddr {
    let dir_loc = dir.clone();
    let app = Router::new()
        .route(
            "/api/location",
            get(move || {
                let d = dir_loc.clone();
                async move {
                    Json(json!({
                        "directory": d,
                        "project": { "id": "prj_test", "directory": d, "canonical": d }
                    }))
                }
            }),
        )
        .route(
            "/api/plugin",
            get(|| async {
                Json(json!({ "data": [{ "id": "codenomad.missions", "state": { "status": "active" } }] }))
            }),
        )
        .route(
            "/api/session/{id}",
            get({
                let d = dir.clone();
                move |State(st): State<Arc<Mutex<FakeState>>>, Path(id): Path<String>| {
                    let d = d.clone();
                    async move {
                        if id == "ses_co" {
                            let (held, slow) = {
                                let mut state = st.lock().unwrap();
                                let slow = if state.slow_owner > 0 {
                                    state.slow_owner -= 1;
                                    true
                                } else {
                                    false
                                };
                                (state.hold_owner.take(), slow)
                            };
                            if let Some(entered) = held {
                                entered.notify_one();
                                std::future::pending::<()>().await;
                            }
                            if slow {
                                tokio::time::sleep(Duration::from_secs(5)).await;
                            }
                        }
                        let parent = if matches!(id.as_str(), "ses_child" | "ses_sub") { json!("ses_co") } else { Value::Null };
                        Json(json!({
                            "data": {
                                "id": id,
                                "projectID": "prj_test",
                                "location": { "directory": d },
                                "parentID": parent,
                                "permissions": [],
                                "time": { "created": 1000 }
                            }
                        }))
                    }
                }
            }),
        )
        .route(
            "/api/session",
            get({
                let d = dir.clone();
                move |Query(q): Query<HashMap<String, String>>| {
                    let d = d.clone();
                    async move {
                        let parent = q.get("parentID").map(String::as_str);
                        let rows = if parent == Some("ses_co") {
                            vec![json!({
                                "id": "ses_child",
                                "title": "Task Child",
                                "projectID": "prj_test",
                                "location": { "directory": d },
                                "parentID": "ses_co"
                            })]
                        } else if parent == Some("ses_child") {
                            vec![]
                        } else {
                            vec![
                                json!({
                                    "id": "ses_co",
                                    "title": "Coordinator",
                                    "projectID": "prj_test",
                                    "location": { "directory": d },
                                    "parentID": null
                                }),
                                json!({
                                    "id": "ses_cn_schedule_hidden",
                                    "title": "Carrier",
                                    "projectID": "prj_test",
                                    "location": { "directory": d },
                                    "parentID": null
                                }),
                                json!({
                                    "id": "ses_sub",
                                    "title": "Subagent",
                                    "projectID": "prj_test",
                                    "location": { "directory": d },
                                    "parentID": "ses_co"
                                }),
                            ]
                        };
                        Json(json!({ "data": rows, "cursor": { "next": null } }))
                    }
                }
            }),
        )
        .route(
            "/api/session/{id}/message",
            get(|| async {
                Json(json!({
                    "data": [{
                        "type": "user",
                        "text": "# CodeNomad Mission Assignment\n\nYou are a native task actor in mission msn_test.\n\nPlaybook: Custom\nRole: Specialist\nTask key: task-a\nBlocked by: none"
                    }]
                }))
            }),
        )
        .route("/api/session/active", get(|| async { Json(json!({ "data": {} })) }))
        .route(
            "/api/session/{id}/inbox",
            get(|State(st): State<Arc<Mutex<FakeState>>>, Path(id): Path<String>| async move {
                let queued = if id == "ses_co" { st.lock().unwrap().queued.clone() } else { vec![] };
                Json(json!({ "data": queued }))
            }),
        )
        .route(
            "/api/session/ses_co/inbox/{id}",
            delete(|State(st): State<Arc<Mutex<FakeState>>>, Path(id): Path<String>| async move {
                let mut state = st.lock().unwrap();
                let index = state.queued.iter().position(|item| item["id"] == id).unwrap();
                state.queued.remove(index);
                Json(json!({ "ok": true }))
            }),
        )
        .route(
            "/api/session/{id}/interrupt",
            post(|State(st): State<Arc<Mutex<FakeState>>>, Path(id): Path<String>| async move {
                st.lock().unwrap().interrupted.push(id);
                Json(json!({ "data": { "interrupted": true } }))
            }),
        )
        .route(
            "/api/session/{id}/environment",
            put(|| async { Json(json!({ "ok": true })) }),
        )
        .route(
            "/api/session/{id}/prompt",
            post(|State(st): State<Arc<Mutex<FakeState>>>, Path(id): Path<String>, Json(body): Json<Value>| async move {
                st.lock().unwrap().prompted.push((id, body));
                Json(json!({ "ok": true }))
            }),
        )
        .route(
            "/api/rpc/codenomad.missions/{method}",
            post({
                let d = dir.clone();
                move |State(st): State<Arc<Mutex<FakeState>>>, Path(method): Path<String>, Json(body): Json<Value>| {
                    let d = d.clone();
                    async move {
                        let input = body["input"].clone();
                        match method.as_str() {
                            "snapshot" => {
                                let (status, extra, padding, action) = {
                                    let mut g = st.lock().unwrap();
                                    g.snapshot_calls += 1;
                                    (g.task_status.clone(), g.extra_tasks.clone(), "x".repeat(g.snapshot_padding), g.control_action)
                                };
                                let mut tasks = vec![json!({
                                    "key": "task-a",
                                    "status": status,
                                    "executionMode": { "kind": "native", "parentTaskKey": null }
                                })];
                                tasks.extend(extra);
                                Json(json!({
                                    "output": {
                                        "projectID": "prj_test",
                                        "version": 1,
                                        "discardedEvents": 0,
                                        "padding": padding,
                                        "controlUnavailable": false,
                                        "missions": [{
                                            "id": "msn_test",
                                            "projectID": "prj_test",
                                            "projectCanonical": d,
                                            "template": "custom",
                                            "taskMode": "native",
                                            "status": if action == Some("stop") { "stopped" } else { "active" },
                                            "runState": match action { Some("stop") => "stopped", Some("pause") => "paused", _ => "running" },
                                            "control": action.map(|action| json!({
                                                "id": format!("op_{action}"), "action": action, "requestID": format!("requested_{action}"),
                                                "expectedRevision": 3, "pending": ["ses_co"],
                                                "targets": [{"sessionID": "ses_co", "location": { "directory": d }}]
                                            })),
                                            "revision": 3,
                                            "coordinatorSessionId": "ses_co",
                                            "actors": [{ "sessionId": "ses_co", "location": { "directory": d } }],
                                            "tasks": tasks
                                        }]
                                    }
                                }))
                            }
                            "panelPage" => {
                                let custom = st.lock().unwrap().panel_override.clone();
                                Json(json!({
                                    "output": custom.unwrap_or_else(|| json!({
                                        "available": true,
                                        "version": 1,
                                        "projectID": "prj_test",
                                        "projectCanonical": d,
                                        "location": { "directory": d },
                                        "source": "summaries",
                                        "page": { "digest": "a".repeat(43), "total": 0, "pieces": [] }
                                    }))
                                }))
                            }
                            "projectControl" => {
                                let mut guard = st.lock().unwrap();
                                guard.control_calls.push(input);
                                let reply = guard
                                    .control_replies
                                    .pop_front()
                                    .unwrap_or_else(|| json!({ "receipt": { "state": "completed" } }));
                                Json(json!({ "output": { "json": reply.to_string() } }))
                            }
                            _ => Json(json!({ "output": {} })),
                        }
                    }
                }
            }),
        )
        .with_state(state);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    addr
}

async fn bridge_call(app: &Arc<App>, secret: &str, command: Value) -> Result<Value, (StatusCode, Json<Value>)> {
    bridge_call_as(app, secret, "ses_co", command).await
}

async fn bridge_call_as(
    app: &Arc<App>,
    secret: &str,
    session_id: &str,
    command: Value,
) -> Result<Value, (StatusCode, Json<Value>)> {
    let payload = serde_json::to_vec(&json!({
        "mode": "mission-input",
        "sessionID": session_id,
        "command": command,
    }))
    .unwrap();
    let mut req = Request::builder()
        .method(Method::POST)
        .uri("/internal/codenomad/automation")
        .header(header::CONTENT_TYPE, HeaderValue::from_static("application/json"))
        .header("x-codenomad-automation-token", HeaderValue::from_str(secret).unwrap())
        .body(Body::from(payload))
        .unwrap();
    let _ = req.headers_mut();
    super::run::dispatch(axum::extract::State(app.clone()), req).await.map(|Json(v)| v)
}

async fn automation_call(app: &Arc<App>, secret: &str, body: Value) -> (StatusCode, Value) {
    let payload = serde_json::to_vec(&body).unwrap();
    let req = Request::builder()
        .method(Method::POST)
        .uri(crate::automation::PATH)
        .header(header::CONTENT_TYPE, HeaderValue::from_static("application/json"))
        .header("x-codenomad-automation-token", HeaderValue::from_str(secret).unwrap())
        .body(Body::from(payload))
        .unwrap();
    let res = crate::automation::handle(axum::extract::State(app.clone()), req).await;
    let status = res.status();
    let bytes = axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}

#[tokio::test]
async fn m8_bridge_commands_dispatch_end_to_end() {
    let dir = dunce::canonicalize(crate::shared::test_dir("missions-m8-bridge")).unwrap();
    let dir_str = dir.to_string_lossy().into_owned();
    let state = Arc::new(Mutex::new(FakeState { task_status: "withdrawn".into(), ..Default::default() }));
    let addr = spawn_fake_native(dir_str.clone(), state.clone()).await;

    let auth = crate::auth::Auth::new(crate::auth::Settings {
        username: "opencode".into(),
        password: None,
        file: None,
        cookie: "cn".into(),
        token: false,
        skip: true,
        managed_local: false,
        idle: Duration::from_secs(60),
        absolute: Duration::from_secs(60),
    })
    .unwrap();
    let (tx, _rx) = tokio::sync::mpsc::channel(1);
    let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
        dir.join("config.yaml").to_str().unwrap(),
    ));
    let mut app = App::new(
        auth,
        0,
        dir.clone(),
        dir.clone(),
        false,
        settings,
        Value::Null,
        crate::opencode::Native::test_connection(addr),
        PathBuf::new(),
        None,
        crate::files::watch::Watches::new(tx),
    );
    let secret = "test-bridge-secret".to_owned();
    app.mission_bridge = Some(secret.clone());
    app.bridge_token = Some(secret.clone());
    app.mission_reads = true;
    let wid = uuid::Uuid::new_v4();
    app.inner.lock().unwrap().workspaces.push(Workspace {
        id: wid,
        request_id: None,
        path: dir.clone(),
        name: None,
        status: "ready",
        proxy_path: format!("/workspaces/{wid}/instance"),
        binary_id: PathBuf::new(),
        binary_label: String::new(),
        created_at: String::new(),
        updated_at: String::new(),
        location: json!({ "directory": dir_str }),
        temporary: None,
    });
    let app = Arc::new(app);

    // 1. configurations
    let configs = bridge_call(&app, &secret, json!({"kind":"configurations","input":{}})).await.unwrap();
    assert_eq!(configs["result"], json!([]));
    let controls = ["pause", "stop"].map(|action| {
        (
            json!({"kind":"lifecycle","input":{
                "missionID":"msn_test", "operationID":action, "sessionID":"ses_co"
            }}),
            11,
        )
    });
    for (command, seconds) in [(json!({"kind":"configurations","input":{}}), 5)].into_iter().chain(controls) {
        let entered = Arc::new(tokio::sync::Notify::new());
        state.lock().unwrap().hold_owner = Some(entered.clone());
        let response = bridge_call(&app, &secret, command);
        tokio::pin!(response);
        tokio::select! {
            ready = tokio::time::timeout(Duration::from_secs(3), entered.notified()) => ready.unwrap(),
            _ = &mut response => panic!("bridge request settled before the ownership lookup"),
        }
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(seconds)).await;
        tokio::time::resume();
        let response = tokio::time::timeout(Duration::from_secs(1), response).await.expect("ownership deadline elapsed");
        assert_eq!(response.unwrap_err().0, StatusCode::BAD_GATEWAY);
        let observed = state.lock().unwrap();
        assert_eq!(observed.snapshot_calls, 0, "expired ownership must prevent lifecycle admission");
        assert!(observed.interrupted.is_empty());
    }

    for (payload, expected_status, extended) in [
        (
            json!({"mode":"browser-claim","sessionID":"ses_co","purpose":"mission-preferences"}),
            StatusCode::SERVICE_UNAVAILABLE,
            false,
        ),
        (
            json!({"mode":"mission-input","sessionID":"ses_co","command":{"kind":"configurations","input":{}}}),
            StatusCode::SERVICE_UNAVAILABLE,
            false,
        ),
        (
            json!({"mode":"mission-input","sessionID":"ses_co","command":{"kind":"prompt","input":{}}}),
            StatusCode::NOT_FOUND,
            false,
        ),
        (json!({"mode":"browser-claim","sessionID":"ses_co","purpose":"mission"}), StatusCode::NOT_FOUND, true),
        (
            json!({"mode":"mission-input","sessionID":"ses_co","command":{"kind":"lifecycle","input":{
                "missionID":"msn_test", "operationID":"pause", "sessionID":"ses_co"
            }}}),
            StatusCode::NOT_FOUND,
            true,
        ),
    ] {
        let entered = Arc::new(tokio::sync::Notify::new());
        state.lock().unwrap().hold_owner = Some(entered.clone());
        let response = automation_call(&app, &secret, payload);
        tokio::pin!(response);
        tokio::select! {
            ready = tokio::time::timeout(Duration::from_secs(3), entered.notified()) => ready.unwrap(),
            _ = &mut response => panic!("automation bridge settled before the ownership lookup"),
        }
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(5)).await;
        if extended {
            tokio::select! {
                biased;
                _ = &mut response => panic!("lifecycle lookup timed out before its 10 s deadline"),
                _ = tokio::time::sleep(Duration::from_millis(100)) => {}
            }
            tokio::time::advance(Duration::from_secs(6)).await;
        }
        tokio::time::resume();
        let (status, _) =
            tokio::time::timeout(Duration::from_secs(1), response).await.expect("ownership deadline elapsed");
        assert_eq!(status, expected_status);
        let observed = state.lock().unwrap();
        assert_eq!(observed.snapshot_calls, 0, "expired ownership must prevent lifecycle admission");
        assert!(observed.interrupted.is_empty());
    }

    // 2. settings: read, save, conflict on stale expectation, invalid input -> 200 refused
    let read_pref = bridge_call(
        &app,
        &secret,
        json!({"kind":"settings","input":{"scope":"preferences","action":"read","field":"missionDeleteSessions"}}),
    )
    .await
    .unwrap();
    assert_eq!(read_pref["result"]["value"], false);
    let exp = read_pref["result"]["expectation"].as_str().unwrap().to_owned();
    let saved = bridge_call(
        &app,
        &secret,
        json!({"kind":"settings","input":{"scope":"preferences","action":"save","field":"missionDeleteSessions","deleteSessions":true,"expectation":exp}}),
    )
    .await
    .unwrap();
    assert_eq!(saved["result"]["saved"], true);
    let conflict = bridge_call(
        &app,
        &secret,
        json!({"kind":"settings","input":{"scope":"preferences","action":"save","field":"missionDeleteSessions","deleteSessions":false,"expectation":exp}}),
    )
    .await
    .unwrap();
    assert_eq!(conflict["result"], json!({"refused":true,"code":"settings-conflict"}));
    let invalid = bridge_call(&app, &secret, json!({"kind":"settings","input":{"scope":"depth","action":"reset"}}))
        .await
        .unwrap();
    assert_eq!(invalid["result"], json!({"refused":true,"code":"settings-invalid"}));

    // 3. project-read: playbook, coordinators source (filters schedule carrier & subagent), panel
    let pb = bridge_call(
        &app,
        &secret,
        json!({"kind":"project-read","input":{"kind":"playbook","template":"custom","taskMode":"independent"}}),
    )
    .await
    .unwrap();
    assert_eq!(pb["result"]["taskMode"], "independent");
    assert_eq!(pb["result"]["playbook"]["id"], "custom");

    let coords =
        bridge_call(&app, &secret, json!({"kind":"project-read","input":{"kind":"sources","source":"coordinators"}}))
            .await
            .unwrap();
    assert_eq!(coords["result"]["sources"], json!([{"id":"ses_co","title":"Coordinator"}]));

    let panel = bridge_call(
        &app,
        &secret,
        json!({"kind":"project-read","input":{"kind":"panel","input":{"source":"summaries","initial":true}}}),
    )
    .await
    .unwrap();
    assert_eq!(panel["result"]["source"], "summaries");

    // 4. project-control: signs and forwards to projectControl RPC
    let ctrl = bridge_call(
        &app,
        &secret,
        json!({"kind":"project-control","input":{"tool":"control","input":{"missionID":"msn_test","action":"read"}}}),
    )
    .await
    .unwrap();
    assert_eq!(ctrl["result"]["receipt"]["state"], "completed");
    assert_eq!(state.lock().unwrap().control_calls.len(), 1);

    // 5. project-control-verify & 6. project-update
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as u64;
    let unsigned = json!({
        "principal": { "kind": "agent", "sessionID": "ses_co" },
        "projectID": "prj_test",
        "directory": dir_str,
        "command": {
            "tool": "control",
            "input": { "missionID": "msn_test", "action": "request-update", "requestID": "req_brief_1", "expectedRevision": 3, "language": "fr" }
        },
        "issuedAt": now,
    });
    let mut signed = unsigned.clone();
    signed["proof"] = json!(sign(&unsigned, &secret));

    let verified = bridge_call(&app, &secret, json!({"kind":"project-control-verify","input":signed})).await.unwrap();
    assert_eq!(verified["result"], json!({"verified":true}));

    let updated = bridge_call(&app, &secret, json!({"kind":"project-update","input":signed})).await.unwrap();
    assert_eq!(updated["result"]["admitted"], true);
    assert!(updated["result"]["messageID"].as_str().is_some_and(|s| s.starts_with("msg_")));
    assert_eq!(state.lock().unwrap().prompted.len(), 1);
    assert_eq!(state.lock().unwrap().prompted[0].1["delivery"], "steer");

    // 7. interrupt: stops retired native task root; refuses active task. The project snapshot
    // it reads is larger than one Mission's bound, as a project with dozens of Missions is.
    state.lock().unwrap().snapshot_padding = 5 * 1024 * 1024;
    let read = super::reads::admission(axum::extract::State(app.clone()), Path((wid.to_string(), "msn_test".into())))
        .await
        .unwrap();
    let read: Value =
        serde_json::from_slice(&axum::body::to_bytes(read.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert_ne!(read["available"], false, "the admission read narrows a large project snapshot: {read}");
    let intr =
        bridge_call(&app, &secret, json!({"kind":"interrupt","input":{"missionID":"msn_test","taskKey":"task-a"}}))
            .await
            .unwrap();
    assert_eq!(intr["result"]["complete"], true);
    assert_eq!(intr["result"]["sessions"][0]["sessionID"], "ses_child");
    assert_eq!(intr["result"]["sessions"][0]["interrupted"], true);
    assert_eq!(state.lock().unwrap().interrupted, vec!["ses_child"]);

    state.lock().unwrap().task_status = "in-progress".into();
    let refused =
        bridge_call(&app, &secret, json!({"kind":"interrupt","input":{"missionID":"msn_test","taskKey":"task-a"}}))
            .await
            .unwrap_err();
    assert_eq!(refused.0, StatusCode::CONFLICT);
    assert_eq!(refused.1.0["code"], "task-not-retired");

    state.lock().unwrap().slow_owner = 2;
    let (claim_status, claim_body) = automation_call(
        &app,
        &secret,
        json!({"mode":"browser-claim","sessionID":"ses_co","purpose":"mission"}),
    )
    .await;
    assert_eq!(claim_status, StatusCode::OK, "mission claim must survive five-second lookups: {claim_body}");
    assert_eq!(claim_body["result"], json!({"available":true}));
    assert_eq!(state.lock().unwrap().slow_owner, 0, "both automation and bridge lookups must run");

    for action in ["pause", "stop"] {
        {
            let mut state = state.lock().unwrap();
            state.snapshot_padding = 0;
            state.control_action = Some(action);
            state.slow_owner = 2;
            state.interrupted.clear();
            if action == "stop" {
                state.queued.push(json!({
                    "id": "inbox_mission", "type": "user",
                    "payload": {"metadata": {"codenomad.mission": {"missionID": "msn_test"}}}
                }));
            }
        }
        let (status, control) = automation_call(
            &app,
            &secret,
            json!({
                "mode": "mission-input",
                "sessionID": "ses_co",
                "command": {"kind":"lifecycle","input":{
                    "missionID":"msn_test", "operationID":format!("op_{action}"), "sessionID":"ses_co"
                }}
            }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{action} must dispatch after five-second lookups: {control}");
        let acknowledgement = &control["result"]["nativeAcknowledgement"];
        assert_eq!(acknowledgement["action"], action);
        assert_eq!(acknowledgement["disposition"], "interrupt-observed");
        let observed = state.lock().unwrap();
        assert_eq!(observed.slow_owner, 0, "both automation and bridge lookups must run");
        assert_eq!(observed.interrupted, ["ses_co"]);
        if action == "stop" {
            assert_eq!(acknowledgement["cancellations"], json!([
                {"inboxID": "inbox_mission", "disposition": "native-acknowledged"}
            ]));
            assert!(observed.queued.is_empty());
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn m8_bridge_child_agent_holds_provenance_and_refusals() {
    let dir = dunce::canonicalize(crate::shared::test_dir("missions-m8-edges")).unwrap();
    let dir_str = dir.to_string_lossy().into_owned();
    let state = Arc::new(Mutex::new(FakeState { task_status: "withdrawn".into(), ..Default::default() }));
    let addr = spawn_fake_native(dir_str.clone(), state.clone()).await;

    let auth = crate::auth::Auth::new(crate::auth::Settings {
        username: "opencode".into(),
        password: None,
        file: None,
        cookie: "cn".into(),
        token: false,
        skip: true,
        managed_local: false,
        idle: Duration::from_secs(60),
        absolute: Duration::from_secs(60),
    })
    .unwrap();
    let (tx, _rx) = tokio::sync::mpsc::channel(1);
    let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
        dir.join("config.yaml").to_str().unwrap(),
    ));
    let mut app = App::new(
        auth,
        0,
        dir.clone(),
        dir.clone(),
        false,
        settings,
        Value::Null,
        crate::opencode::Native::test_connection(addr),
        PathBuf::new(),
        None,
        crate::files::watch::Watches::new(tx),
    );
    let secret = "edge-bridge-secret".to_owned();
    app.mission_bridge = Some(secret.clone());
    let wid = uuid::Uuid::new_v4();
    app.inner.lock().unwrap().workspaces.push(Workspace {
        id: wid,
        request_id: None,
        path: dir.clone(),
        name: None,
        status: "ready",
        proxy_path: format!("/workspaces/{wid}/instance"),
        binary_id: PathBuf::new(),
        binary_label: String::new(),
        created_at: String::new(),
        updated_at: String::new(),
        location: json!({ "directory": dir_str }),
        temporary: None,
    });
    let app = Arc::new(app);

    // B1: child session (`ses_sub`, parentID: "ses_co") succeeds on settings, project-read,
    // project-control, project-control-verify, and project-update.
    let child_pref = bridge_call_as(
        &app,
        &secret,
        "ses_sub",
        json!({"kind":"settings","input":{"scope":"preferences","action":"read","field":"missionDeleteSessions"}}),
    )
    .await
    .unwrap();
    assert_eq!(child_pref["result"]["principal"]["sessionID"], "ses_sub");

    let child_pb = bridge_call_as(
        &app,
        &secret,
        "ses_sub",
        json!({"kind":"project-read","input":{"kind":"playbook","template":"custom"}}),
    )
    .await
    .unwrap();
    assert_eq!(child_pb["result"]["playbook"]["id"], "custom");

    let child_ctrl = bridge_call_as(
        &app,
        &secret,
        "ses_sub",
        json!({"kind":"project-control","input":{"tool":"control","input":{"missionID":"msn_test","action":"read"}}}),
    )
    .await
    .unwrap();
    assert_eq!(child_ctrl["result"]["receipt"]["state"], "completed");

    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as u64;
    let child_unsigned = json!({
        "principal": { "kind": "agent", "sessionID": "ses_sub" },
        "projectID": "prj_test",
        "directory": dir_str,
        "command": {
            "tool": "control",
            "input": { "missionID": "msn_test", "action": "request-update", "requestID": "req_child_1", "expectedRevision": 3 }
        },
        "issuedAt": now,
    });
    let mut child_signed = child_unsigned.clone();
    child_signed["proof"] = json!(sign(&child_unsigned, &secret));
    assert_eq!(
        bridge_call_as(&app, &secret, "ses_sub", json!({"kind":"project-control-verify","input":child_signed}))
            .await
            .unwrap()["result"],
        json!({"verified":true})
    );
    assert_eq!(
        bridge_call_as(&app, &secret, "ses_sub", json!({"kind":"project-update","input":child_signed})).await.unwrap()
            ["result"]["admitted"],
        true
    );

    // Tampered proof (wrong sessionID / directory) is refused with 403.
    let mut wrong_dir = child_unsigned.clone();
    wrong_dir["directory"] = json!("/other");
    wrong_dir["proof"] = json!(sign(&wrong_dir, &secret));
    assert_eq!(
        bridge_call_as(&app, &secret, "ses_sub", json!({"kind":"project-control-verify","input":wrong_dir}))
            .await
            .unwrap_err()
            .0,
        StatusCode::FORBIDDEN
    );

    // M1: RETAINED hold registry -> pending, request-conflict, control-pending, read observed, retry -> completed.
    {
        let mut g = state.lock().unwrap();
        g.control_replies.push_back(json!({"receipt":{"state":"pending","retryable":true,"command":{"tool":"control","input":{"action":"pause"}}}}));
        // other request checks pending receipt -> not retryable, blocks non-stop
        g.control_replies.push_back(json!({"receipt":{"state":"pending","retryable":false,"command":{"tool":"control","input":{"action":"pause"}}}}));
        // read marks observed = true
        g.control_replies.push_back(json!({"receipt":{"state":"pending","retryable":true,"command":{"tool":"control","input":{"action":"pause"}}}}));
        // retry observes still pending+retryable, then executes and completes
        g.control_replies.push_back(json!({"receipt":{"state":"pending","retryable":true,"command":{"tool":"control","input":{"action":"pause"}}}}));
        g.control_replies.push_back(json!({"receipt":{"state":"completed"}}));
    }
    let pending = bridge_call_as(
        &app,
        &secret,
        "ses_sub",
        json!({"kind":"project-control","input":{"tool":"control","input":{"missionID":"msn_test","action":"pause","requestID":"req_hold_1","expectedRevision":3}}}),
    )
    .await
    .unwrap();
    assert_eq!(pending["result"]["receipt"]["state"], "pending");

    // Different command with same requestID -> request-conflict
    let conflict = bridge_call_as(
        &app,
        &secret,
        "ses_sub",
        json!({"kind":"project-control","input":{"tool":"control","input":{"missionID":"msn_test","action":"resume","requestID":"req_hold_1","expectedRevision":3}}}),
    )
    .await
    .unwrap();
    assert_eq!(conflict["result"]["code"], "request-conflict");

    // Another requestID while held -> control-pending
    let blocked = bridge_call_as(
        &app,
        &secret,
        "ses_sub",
        json!({"kind":"project-control","input":{"tool":"control","input":{"missionID":"msn_test","action":"resume","requestID":"req_hold_2","expectedRevision":3}}}),
    )
    .await
    .unwrap();
    assert_eq!(blocked["result"]["code"], "control-pending");

    // Read marks observed = true, then retry succeeds and releases the hold
    let _ = bridge_call_as(
        &app,
        &secret,
        "ses_sub",
        json!({"kind":"project-control","input":{"tool":"control","input":{"missionID":"msn_test","action":"read","requestID":"req_hold_1"}}}),
    )
    .await
    .unwrap();
    let retried = bridge_call_as(
        &app,
        &secret,
        "ses_sub",
        json!({"kind":"project-control","input":{"tool":"control","input":{"missionID":"msn_test","action":"pause","requestID":"req_hold_1","expectedRevision":3,"retry":true}}}),
    )
    .await
    .unwrap();
    assert_eq!(retried["result"]["receipt"]["state"], "completed");

    // M1: delete fallback reads missionDeleteSessions (null -> false, true -> true)
    crate::settings::patch_owner(
        &app,
        crate::settings::Kind::Config,
        "ui",
        json!({"settings":{"missionDeleteSessions":true}}),
    )
    .ok()
    .unwrap();
    {
        let mut g = state.lock().unwrap();
        g.control_calls.clear();
        g.control_replies.push_back(json!({}));
        g.control_replies.push_back(json!({"receipt":{"state":"completed"}}));
    }
    let del = bridge_call_as(
        &app,
        &secret,
        "ses_sub",
        json!({"kind":"project-control","input":{"tool":"delete","input":{"missionID":"msn_test","action":"delete","requestID":"req_del_1","expectedRevision":3}}}),
    )
    .await
    .unwrap();
    assert_eq!(del["result"]["receipt"]["state"], "completed");
    assert_eq!(state.lock().unwrap().control_calls[1]["command"]["input"]["deleteManagedSessions"], true);

    // M1: project-read provenance refusal on foreign projectID
    state.lock().unwrap().panel_override = Some(json!({
        "available": true,
        "version": 1,
        "projectID": "prj_foreign",
        "projectCanonical": dir_str,
        "location": { "directory": dir_str },
        "source": "summaries",
        "page": { "digest": "a".repeat(43), "total": 0, "pieces": [] }
    }));
    assert_eq!(
        bridge_call_as(
            &app,
            &secret,
            "ses_sub",
            json!({"kind":"project-read","input":{"kind":"panel","input":{"source":"summaries"}}}),
        )
        .await
        .unwrap_err()
        .0,
        StatusCode::FORBIDDEN
    );

    // M1: interrupt refuses task-reused when an active continuation references task-a
    state.lock().unwrap().extra_tasks.push(json!({
        "key": "task-b",
        "status": "in-progress",
        "executionMode": { "kind": "native", "parentTaskKey": null, "reuseFromTaskKey": "task-a" }
    }));
    let reused =
        bridge_call(&app, &secret, json!({"kind":"interrupt","input":{"missionID":"msn_test","taskKey":"task-a"}}))
            .await
            .unwrap_err();
    assert_eq!(reused.0, StatusCode::CONFLICT);
    assert_eq!(reused.1.0["code"], "task-reused");

    let _ = std::fs::remove_dir_all(&dir);
}
