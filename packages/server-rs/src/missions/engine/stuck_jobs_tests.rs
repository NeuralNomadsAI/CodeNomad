use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    Json, Router,
    extract::{Request, State},
    http::{Method, StatusCode as Status},
    response::{IntoResponse, Response},
};
use codenomad_missions::{NewMission, Status as MissionStatus, Store, Trigger};
use futures_util::{SinkExt, StreamExt};
use hyper_util::rt::TokioIo;
use serde_json::{Value, json};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{Message, handshake::derive_accept_key, protocol::Role},
};
use tokio_util::sync::CancellationToken;

use super::{Engine, FILE};
use crate::{App, Workspace, auth, opencode::Native, shared::panic_guard::Lock};

const SESSION: &str = "ses_stuck_coord";

struct Fake {
    directory: PathBuf,
    stop: Mutex<(String, &'static str, i64)>,
    jobs: Mutex<Vec<Value>>,
    active: Mutex<serde_json::Map<String, Value>>,
    sends: Mutex<Vec<Value>>,
    cancelled: Mutex<Vec<String>>,
    tools: tokio::sync::Mutex<Option<WebSocketStream<TokioIo<hyper::upgrade::Upgraded>>>>,
}

async fn ask(socket: &mut WebSocketStream<TokioIo<hyper::upgrade::Upgraded>>, method: &str, params: Value) -> Value {
    let request = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
    socket.send(Message::text(request.to_string())).await.unwrap();
    let reply = socket.next().await.unwrap().unwrap();
    serde_json::from_str::<Value>(reply.to_text().unwrap()).unwrap()["result"].clone()
}

async fn attach(fake: Arc<Fake>, mut request: Request) -> Response {
    let accept = derive_accept_key(request.headers()["sec-websocket-key"].as_bytes());
    let upgrade = hyper::upgrade::on(&mut request);
    tokio::spawn(async move {
        let stream = TokioIo::new(upgrade.await.unwrap());
        let mut socket = WebSocketStream::from_raw_socket(stream, Role::Server, None).await;
        ask(&mut socket, "initialize", json!({ "protocolVersion": "2025-11-25" })).await;
        ask(&mut socket, "tools/list", json!({})).await;
        *fake.tools.lock().await = Some(socket);
    });
    let headers = [("connection", "Upgrade"), ("upgrade", "websocket"), ("sec-websocket-accept", accept.as_str())];
    (Status::SWITCHING_PROTOCOLS, headers).into_response()
}

async fn opencode(State(fake): State<Arc<Fake>>, request: Request) -> Response {
    let (method, path) = (request.method().clone(), request.uri().path().to_owned());
    let ok = |data: Value| Json(json!({ "data": data })).into_response();
    if path == "/api/experimental/client-mcp" {
        return attach(fake, request).await;
    }
    if path == "/api/location" {
        let project = json!({ "id": "prj", "canonical": fake.directory });
        return Json(json!({ "directory": fake.directory, "project": project })).into_response();
    }
    if path.contains("/instructions/entries/") {
        return Status::NO_CONTENT.into_response();
    }
    if path.ends_with("/cancel") {
        fake.cancelled.lock().unwrap().push(path);
        return Status::NO_CONTENT.into_response();
    }
    let own = path.strip_prefix(&format!("/api/session/{SESSION}")).unwrap_or(&path).to_owned();
    match (method, own.as_str()) {
        (Method::GET, "") => {
            ok(json!({ "id": SESSION, "time": { "created": 1 }, "location": { "directory": fake.directory } }))
        }
        (Method::GET, "/message") => {
            let (id, outcome, at) = fake.stop.lock().unwrap().clone();
            ok(json!([{ "id": id, "type": "idle", "outcome": outcome, "time": { "created": at } }]))
        }
        (Method::GET, "/inbox") => ok(json!([])),
        (Method::GET, "/api/session/active") => ok(Value::Object(fake.active.lock().unwrap().clone())),
        (Method::GET, "/api/experimental/job") => ok(json!(*fake.jobs.lock().unwrap())),
        (Method::PUT, "/environment") => ok(json!({})),
        (Method::POST, "/synthetic") => {
            let body = axum::body::to_bytes(request.into_body(), 1024 * 1024).await.unwrap();
            let body: Value = serde_json::from_slice(&body).unwrap();
            let mut sends = fake.sends.lock().unwrap();
            sends.push(body);
            *fake.stop.lock().unwrap() = (format!("msg_stop{}", sends.len()), "succeeded", super::now());
            ok(json!({}))
        }
        _ => Status::NOT_IMPLEMENTED.into_response(),
    }
}

/// Quiet hung background jobs wake the coordinator after `STUCK_JOB_WAIT` without auto-cancelling them.
#[tokio::test]
async fn quiet_hung_background_jobs_wake_coordinator_after_timeout_without_cancelling() {
    let root = crate::shared::test_dir("missions-engine-stuck-jobs");
    let directory = root.join("workspace");
    std::fs::create_dir_all(&directory).unwrap();
    let old = super::now() - 20 * 60_000;
    let fake = Arc::new(Fake {
        directory: directory.clone(),
        stop: Mutex::new(("msg_stop0".into(), "succeeded", old)),
        jobs: Mutex::new(vec![
            json!({
                "id": "ses_sub",
                "kind": "subagent",
                "sessionID": SESSION,
                "status": "running",
                "time": { "started": old }
            }),
            json!({
                "id": "sh_hung",
                "kind": "shell",
                "sessionID": "ses_sub",
                "status": "running",
                "time": { "started": old }
            }),
        ]),
        active: Default::default(),
        sends: Default::default(),
        cancelled: Default::default(),
        tools: Default::default(),
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let router = Router::new().fallback(opencode).with_state(fake.clone());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    let mut store = Store::open(&root.join(FILE)).unwrap();
    let new = NewMission {
        directory: directory.to_str().unwrap().into(),
        session: Some(SESSION.into()),
        ..Default::default()
    };
    let mission = store.create(&new, 1).unwrap().id;
    let pass = store.open_pass(&mission, &Trigger { kind: "manual".into(), cause: None }, 2).unwrap().unwrap().id;
    let opening = store.prepare_opening(&pass, SESSION, "start", 2).unwrap();
    store.confirm_turn(&opening.message, 2).unwrap();
    let record = Arc::new(Lock::new(store));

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
    let config = root.join("config.yaml");
    let settings =
        crate::settings::Settings::new(crate::settings::document::Location::resolve(config.to_str().unwrap()));
    let mut app = App::new(
        auth,
        0,
        root.clone(),
        root,
        false,
        settings,
        Value::Null,
        Native::test_connection(addr),
        Default::default(),
        None,
        crate::files::watch::Watches::new(tokio::sync::mpsc::channel(1).0),
    );
    app.mission_reads = true;
    app.inner.lock().unwrap().workspaces.push(Workspace {
        id: uuid::Uuid::new_v4(),
        request_id: None,
        location: json!({ "directory": directory }),
        path: directory.clone(),
        name: None,
        status: "running",
        proxy_path: String::new(),
        binary_id: Default::default(),
        binary_label: String::new(),
        created_at: String::new(),
        updated_at: String::new(),
        temporary: None,
    });
    let app = Arc::new(app);
    assert!(app.missions.set(record.clone()).is_ok());
    let mut engine = Engine::new(record, CancellationToken::new());
    let dir_str = directory.to_str().unwrap().to_owned();
    let tick = async |engine: &mut Engine| {
        engine.links.keep(&app, &[&dir_str].into(), &engine.principal.0);
        let wait_ready = async {
            while !engine.links.ready(&dir_str) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(10), wait_ready).await.expect("the tools");
        engine.held.clear();
        engine.tick(&app).await;
    };

    // Inverse: while the subagent conversation is active, the engine stays waiting.
    fake.active.lock().unwrap().insert("ses_sub".into(), json!({}));
    tick(&mut engine).await;
    assert_eq!(fake.sends.lock().unwrap().len(), 0);
    assert!(fake.cancelled.lock().unwrap().is_empty());

    // Once all job conversations are quiet past STUCK_JOB_WAIT, the engine wakes the coordinator.
    fake.active.lock().unwrap().clear();
    tick(&mut engine).await;
    let sends = fake.sends.lock().unwrap().clone();
    assert_eq!(sends.len(), 1);
    let text = sends[0]["text"].as_str().unwrap_or_default();
    assert!(text.contains("ses_sub (subagent"), "{text}");
    assert!(text.contains("sh_hung (shell in ses_sub"), "{text}");
    assert!(fake.cancelled.lock().unwrap().is_empty());
    let status = engine.store.lock().unwrap().mission(&mission).unwrap().status;
    assert_eq!(status, MissionStatus::Running);

    // Inverse: after the wake turn finishes at a fresh stop, the next immediate tick waits again.
    tick(&mut engine).await;
    assert_eq!(fake.sends.lock().unwrap().len(), 1);
}
