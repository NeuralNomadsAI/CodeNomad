use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    Json, Router,
    extract::{Request, State},
    http::{Method, StatusCode as Status},
    response::{IntoResponse, Response},
};
use codenomad_missions::{
    Execution, Model, NewMission, PauseReason, Profiles, Status as MissionStatus, Store, Trigger, session_id,
};
use futures_util::{SinkExt, StreamExt};
use hyper_util::rt::TokioIo;
use serde_json::{Value, json};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{Message, handshake::derive_accept_key, protocol::Role},
};
use tokio_util::sync::CancellationToken;

use super::Engine;
use crate::{App, Shared, Workspace, auth, opencode::Native};

const SESSION: &str = "ses_coordinator";

/// One OpenCode conversation. A message accepted by OpenCode starts a turn that ends at once.
struct Fake {
    directory: PathBuf,
    /// Where the conversation is now.
    place: Mutex<PathBuf>,
    session: Mutex<String>,
    /// Conversations asked for, in order.
    created: Mutex<Vec<Value>>,
    /// ID and outcome of the latest `idle` message; `None` once the conversation is deleted.
    stop: Mutex<Option<(String, &'static str)>>,
    jobs: Mutex<Vec<Value>>,
    /// IDs accepted by OpenCode, in order.
    accepted: Mutex<Vec<String>>,
    sends: Mutex<Vec<Value>>,
    /// Accept the next message, then lose the answer.
    lose_answer: Mutex<bool>,
    /// Held to keep OpenCode from listing the tools.
    unlisted: tokio::sync::Mutex<()>,
    /// The tools socket, once OpenCode has listed the tools.
    tools: tokio::sync::Mutex<Option<ToolsSocket>>,
}

type ToolsSocket = WebSocketStream<TokioIo<hyper::upgrade::Upgraded>>;

async fn ask(socket: &mut ToolsSocket, method: &str, params: Value) -> Value {
    let request = json!({ "jsonrpc": "2.0", "id": 7, "method": method, "params": params });
    socket.send(Message::text(request.to_string())).await.unwrap();
    let reply = socket.next().await.unwrap().unwrap();
    let reply: Value = serde_json::from_str(reply.to_text().unwrap()).unwrap();
    assert_eq!(reply["id"], 7);
    reply["result"].clone()
}

/// OpenCode's side of the tools socket.
async fn attach(fake: Arc<Fake>, mut request: Request) -> Response {
    let url = url::Url::parse(&format!("http://localhost{}", request.uri())).unwrap();
    let query: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
    assert_eq!(query["location[directory]"], fake.place.lock().unwrap().to_str().unwrap());
    assert_eq!(query["name"], "missions");
    assert!(request.headers().contains_key("authorization"));
    let accept = derive_accept_key(request.headers()["sec-websocket-key"].as_bytes());
    let upgrade = hyper::upgrade::on(&mut request);
    tokio::spawn(async move {
        let stream = TokioIo::new(upgrade.await.unwrap());
        let mut socket = WebSocketStream::from_raw_socket(stream, Role::Server, None).await;
        ask(&mut socket, "initialize", json!({ "protocolVersion": "2025-11-25" })).await;
        drop(fake.unlisted.lock().await);
        let listed = ask(&mut socket, "tools/list", json!({})).await;
        assert_eq!(listed["tools"].as_array().unwrap().len(), 5);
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
    if (&method, path.as_str()) == (&Method::POST, "/api/session") {
        let body = axum::body::to_bytes(request.into_body(), 1024 * 1024).await.unwrap();
        let body: Value = serde_json::from_slice(&body).unwrap();
        *fake.session.lock().unwrap() = body["id"].as_str().unwrap().into();
        fake.created.lock().unwrap().push(body.clone());
        if std::mem::take(&mut *fake.lose_answer.lock().unwrap()) {
            return Status::BAD_GATEWAY.into_response();
        }
        return ok(body);
    }
    let session = fake.session.lock().unwrap().clone();
    let Some((stop, outcome)) = fake.stop.lock().unwrap().clone() else {
        return (Status::NOT_FOUND, Json(json!({ "_tag": "SessionNotFoundError", "sessionID": session })))
            .into_response();
    };
    let own = path.strip_prefix(&format!("/api/session/{session}")).unwrap_or(&path).to_owned();
    match (method, own.as_str()) {
        (Method::GET, "") => {
            ok(json!({ "id": session, "time": { "created": 1 }, "location": { "directory": *fake.place.lock().unwrap() } }))
        }
        (Method::GET, "/message") if stop.is_empty() => ok(json!([])),
        (Method::GET, "/message") => ok(json!([{ "id": stop, "type": "idle", "outcome": outcome }])),
        (Method::GET, "/inbox") => ok(json!([])),
        (Method::GET, "/api/session/active") => ok(json!({})),
        (Method::GET, "/api/experimental/job") => {
            let query = request.uri().query().unwrap_or("");
            assert!(
                query.split('&').any(|pair| pair == "status=running"),
                "expected status=running in job query: {query}"
            );
            ok(json!(*fake.jobs.lock().unwrap()))
        }
        (Method::PUT, "/environment") => ok(json!({})),
        (Method::POST, "/synthetic") => {
            let body = axum::body::to_bytes(request.into_body(), 1024 * 1024).await.unwrap();
            let body: Value = serde_json::from_slice(&body).unwrap();
            let id = body["id"].as_str().unwrap().to_owned();
            fake.sends.lock().unwrap().push(body);
            let mut accepted = fake.accepted.lock().unwrap();
            if !accepted.contains(&id) {
                accepted.push(id);
                *fake.stop.lock().unwrap() = Some((format!("msg_stop{}", accepted.len()), "succeeded"));
            }
            if std::mem::take(&mut *fake.lose_answer.lock().unwrap()) {
                return Status::BAD_GATEWAY.into_response();
            }
            ok(json!({}))
        }
        _ => Status::NOT_IMPLEMENTED.into_response(),
    }
}

struct Fixture {
    app: Shared,
    fake: Arc<Fake>,
    engine: Engine,
    mission: String,
    file: PathBuf,
}

/// A Mission whose coordinator already received its opening.
async fn fixture(name: &str) -> Fixture {
    let f = launched(name, NewMission { session: Some(SESSION.into()), ..Default::default() }).await;
    let mut store = f.engine.store.lock().unwrap();
    let pass = store.current_pass(&f.mission).unwrap().unwrap().id;
    let opening = store.prepare_opening(&pass, SESSION, "start", 2).unwrap();
    store.confirm_turn(&opening.message, 2).unwrap();
    drop(store);
    f
}

/// A Mission that was just launched.
async fn launched(name: &str, new: NewMission) -> Fixture {
    let root = crate::shared::test_dir(name);
    let directory = root.join("workspace");
    std::fs::create_dir_all(&directory).unwrap();
    let fake = Arc::new(Fake {
        directory: directory.clone(),
        place: Mutex::new(directory.clone()),
        session: Mutex::new(SESSION.into()),
        created: Default::default(),
        stop: Mutex::new(Some(("msg_stop0".into(), "succeeded"))),
        jobs: Default::default(),
        accepted: Default::default(),
        sends: Default::default(),
        lose_answer: Default::default(),
        unlisted: Default::default(),
        tools: Default::default(),
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let native = Native::test_connection(listener.local_addr().unwrap());
    let router = Router::new().fallback(opencode).with_state(fake.clone());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    let file = root.join(super::FILE);
    let mut store = Store::open(&file).unwrap();
    let new = NewMission { directory: directory.to_str().unwrap().into(), ..new };
    let mission = store.create(&new, 1).unwrap().id;
    store.open_pass(&mission, &Trigger { kind: "manual".into(), cause: None }, 2).unwrap();
    let engine = Engine::new(store, CancellationToken::new());
    Fixture { app: app(&root, &directory, native), fake, engine, mission, file }
}

fn app(root: &Path, directory: &Path, native: Native) -> Shared {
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
    let watches = crate::files::watch::Watches::new(tokio::sync::mpsc::channel(1).0);
    let app = Arc::new(App::new(
        auth,
        0,
        root.into(),
        root.into(),
        false,
        settings,
        Value::Null,
        native,
        Default::default(),
        None,
        watches,
    ));
    app.inner.lock().unwrap().workspaces.push(Workspace {
        id: uuid::Uuid::new_v4(),
        request_id: None,
        location: json!({ "directory": directory }),
        path: directory.into(),
        name: None,
        status: "running",
        proxy_path: String::new(),
        binary_id: Default::default(),
        binary_label: String::new(),
        created_at: String::new(),
        updated_at: String::new(),
        temporary: None,
    });
    app
}

impl Fixture {
    /// One tick of an engine that has its tools in place.
    async fn tick(&mut self) {
        let directory = self.fake.directory.to_str().unwrap().to_owned();
        self.engine.links.keep(&self.app, &[&directory].into(), &self.engine.principal.0);
        self.linked(&directory).await;
        self.engine.held.clear();
        self.engine.tick(&self.app).await;
    }
    async fn linked(&self, directory: &str) {
        let linked = async {
            while !self.engine.links.ready(directory) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(10), linked).await.expect("the tools");
    }
    async fn call(&self, session: &str, tool: &str, arguments: Value) -> Value {
        let params = json!({ "name": tool, "arguments": arguments, "_meta": { "ai.opencode/sessionID": session } });
        ask(self.fake.tools.lock().await.as_mut().unwrap(), "tools/call", params).await
    }
    fn sends(&self) -> usize {
        self.fake.sends.lock().unwrap().len()
    }
    fn stop(&self, id: &str, outcome: &'static str) {
        *self.fake.stop.lock().unwrap() = Some((id.into(), outcome));
    }
    fn state(&self) -> (MissionStatus, Option<PauseReason>) {
        let store = self.engine.store.lock().unwrap();
        (store.mission(&self.mission).unwrap().status, store.current_pass(&self.mission).unwrap().unwrap().paused)
    }
}

#[tokio::test]
async fn each_stop_gets_one_turn_even_when_the_answer_is_lost_and_the_server_restarts() {
    let mut f = fixture("missions-engine-restart").await;
    *f.fake.lose_answer.lock().unwrap() = true;
    f.tick().await;
    assert_eq!(f.sends(), 1);

    // The agent already moved on: the restarted server must answer the new stop, never the old one again.
    f.engine = Engine::new(Store::open(&f.file).unwrap(), CancellationToken::new());
    f.tick().await;
    f.stop("msg_stop1", "succeeded");
    f.tick().await;
    let sends = f.fake.sends.lock().unwrap().clone();
    assert_eq!(sends.len(), 2);
    assert_ne!(sends[0]["id"], sends[1]["id"]);
    assert_eq!(sends[1]["metadata"]["missionID"], f.mission);
    assert_eq!(f.fake.accepted.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn a_send_that_never_arrived_is_repeated_with_the_same_id() {
    let mut f = fixture("missions-engine-retry").await;
    // A worktree deletion refuses the send after the turn was saved.
    let checkout = crate::worktrees::fence::checkout_root(&f.app.scope, &f.fake.directory);
    let key = crate::worktrees::fence::identity(&checkout);
    let deletion = crate::worktrees::fence::block(std::slice::from_ref(&key)).await.unwrap();
    f.tick().await;
    assert_eq!(f.sends(), 0);
    assert_eq!(f.engine.held.len(), 1);
    drop(deletion);

    let saved = {
        let store = f.engine.store.lock().unwrap();
        let pass = store.current_pass(&f.mission).unwrap().unwrap().id;
        store.turn(&pass, "msg_stop0").unwrap().unwrap()
    };
    assert_eq!(saved.sent, None);
    f.engine = Engine::new(Store::open(&f.file).unwrap(), CancellationToken::new());
    f.tick().await;
    assert_eq!(f.fake.accepted.lock().unwrap().as_slice(), [saved.message]);
}

#[tokio::test]
async fn background_work_holds_the_turn() {
    let mut f = fixture("missions-engine-jobs").await;
    f.fake.jobs.lock().unwrap().push(json!({ "id": "job_1", "status": "running" }));
    f.tick().await;
    assert_eq!((f.sends(), f.state().0), (0, MissionStatus::Running));
    // Finished jobs returned by the server must never hold the turn.
    *f.fake.jobs.lock().unwrap() = vec![
        json!({ "id": "job_1", "status": "completed" }),
        json!({ "id": "job_2", "status": "error" }),
        json!({ "id": "job_3", "status": "cancelled" }),
    ];
    f.tick().await;
    assert_eq!(f.sends(), 1);
}

#[tokio::test]
async fn an_agent_that_cannot_go_on_pauses_the_mission() {
    for (name, outcome, reason) in [
        ("interrupted", Some("interrupted"), PauseReason::Interrupted),
        ("failed", Some("failed"), PauseReason::Failed),
        ("gone", None, PauseReason::Gone),
    ] {
        let mut f = fixture(&format!("missions-engine-{name}")).await;
        *f.fake.stop.lock().unwrap() = outcome.map(|outcome| ("msg_stop0".into(), outcome));
        f.tick().await;
        f.tick().await;
        assert_eq!((f.sends(), f.state()), (0, (MissionStatus::Paused, Some(reason))), "{name}");
    }
    let mut f = fixture("missions-engine-stalled").await;
    for _ in 0..8 {
        f.tick().await;
    }
    assert_eq!((f.sends(), f.state()), (5, (MissionStatus::Paused, Some(PauseReason::Stalled))));
}

#[tokio::test]
async fn progress_recorded_during_a_check_is_not_a_stall() {
    let mut f = fixture("missions-engine-late-progress").await;
    let before = loop {
        f.tick().await;
        let run = f.engine.record(|store| store.running()).await.unwrap().remove(0);
        if run.stalled == 5 {
            break run;
        }
    };
    let step = json!({ "key": "fix", "title": "Fix", "role": "builder", "brief": "Fix it" });
    f.call(SESSION, "plan", json!({ "set": [step] })).await;
    f.call(SESSION, "start", json!({ "step": "fix" })).await;
    let sent = f.sends();
    f.engine.advance(&f.app, &before).await.unwrap();
    assert_eq!((f.sends(), f.state()), (sent + 1, (MissionStatus::Running, None)));
}

/// Without its tools, an agent could neither record its work nor end the Mission.
#[tokio::test]
async fn an_agent_gets_its_turn_only_once_its_tools_are_there() {
    let mut f = fixture("missions-engine-tools").await;
    let fake = f.fake.clone();
    let unlisted = fake.unlisted.lock().await;
    f.engine.tick(&f.app).await;
    assert_eq!((f.sends(), f.engine.held.len()), (0, 0));
    drop(unlisted);
    f.tick().await;
    assert_eq!(f.sends(), 1);

    let stranger = f.call("ses_other", "finish", json!({ "outcome": "failed", "summary": "" })).await;
    assert_eq!(stranger["isError"], true);
    let unknown = f.call(SESSION, "nope", json!({})).await;
    assert_eq!(unknown["isError"], true);
    let read = f.call(SESSION, "read", Value::Null).await;
    assert_eq!(read["structuredContent"]["id"], f.mission);
    let ended = f.call(SESSION, "finish", json!({ "outcome": "completed", "summary": "ok" })).await;
    assert_eq!(ended["structuredContent"]["status"], "completed");

    f.stop("msg_stop9", "succeeded");
    f.tick().await;
    assert_eq!(f.sends(), 1);
    assert!(f.engine.homes.is_empty());
}

/// It can be recording what it did when the server restarts, or when its conversation moves to another worktree.
#[tokio::test]
async fn a_paused_agent_keeps_its_tools_wherever_it_is() {
    let mut f = fixture("missions-engine-paused").await;
    f.tick().await;
    {
        let mut store = f.engine.store.lock().unwrap();
        let pass = store.current_pass(&f.mission).unwrap().unwrap().id;
        store.pause(&pass, PauseReason::User, None, 9).unwrap();
    }
    f.engine = Engine::new(Store::open(&f.file).unwrap(), CancellationToken::new());
    let moved = f.fake.directory.with_file_name("moved");
    for place in [f.fake.directory.clone(), moved] {
        std::fs::create_dir_all(&place).unwrap();
        *f.fake.place.lock().unwrap() = place.clone();
        *f.fake.tools.lock().await = None;
        f.engine.tick(&f.app).await;
        f.linked(place.to_str().unwrap()).await;
        let read = f.call(SESSION, "read", Value::Null).await;
        assert_eq!(read["structuredContent"]["id"], f.mission);
    }
    assert_eq!((f.engine.links.live.len(), f.sends()), (1, 1));
}

#[tokio::test]
async fn a_launch_creates_one_conversation_and_opens_it_once() {
    let model = Model { provider: "p".into(), id: "m".into(), variant: None };
    let coordinator = Execution { agent: None, model: Some(model) };
    let new = NewMission {
        title: "Title".into(),
        objective: "OBJECTIVE".into(),
        profiles: Profiles { coordinator, ..Default::default() },
        ..Default::default()
    };
    let mut f = launched("missions-engine-launch", new).await;
    // A new conversation has not stopped yet.
    f.stop("", "");
    *f.fake.lose_answer.lock().unwrap() = true;
    f.tick().await;
    assert_eq!((f.sends(), f.engine.held.len()), (0, 1));
    // The server restarts, creates the same conversation, then loses the answer to the opening.
    f.engine = Engine::new(Store::open(&f.file).unwrap(), CancellationToken::new());
    *f.fake.lose_answer.lock().unwrap() = false;
    f.tick().await;
    // Its tools come before its opening.
    assert_eq!(f.sends(), 0);
    f.tick().await;
    f.tick().await;

    let created = f.fake.created.lock().unwrap().clone();
    let pass = f.engine.store.lock().unwrap().current_pass(&f.mission).unwrap().unwrap().id;
    let session = session_id(&pass);
    assert!(created.len() == 2 && created[0] == created[1], "{created:?}");
    assert_eq!(created[0]["id"], session);
    assert_eq!(created[0]["model"], json!({ "providerID": "p", "id": "m" }));
    assert_eq!(created[0]["permissions"][1]["action"], "missions_read");
    let sends = f.fake.sends.lock().unwrap().clone();
    assert!(sends[0]["text"].as_str().unwrap().contains("OBJECTIVE"));
    assert!(!sends[1]["text"].as_str().unwrap().contains("OBJECTIVE"));
    let read = f.call(&session, "read", Value::Null).await;
    assert_eq!(read["structuredContent"]["id"], f.mission);
}

/// The user launches a Mission from a conversation they just interrupted: that is not a reason to pause it.
#[tokio::test]
async fn an_earlier_interruption_does_not_stop_a_launch() {
    let new = NewMission { session: Some(SESSION.into()), ..Default::default() };
    let mut f = launched("missions-engine-reused", new).await;
    f.stop("msg_stop0", "interrupted");
    *f.fake.lose_answer.lock().unwrap() = true;
    f.tick().await;
    f.stop("msg_other", "interrupted");
    f.tick().await;
    assert!(f.fake.created.lock().unwrap().is_empty());
    let accepted = f.fake.accepted.lock().unwrap().clone();
    assert_eq!((f.sends(), accepted.len(), f.state().0), (2, 1, MissionStatus::Running));
}
