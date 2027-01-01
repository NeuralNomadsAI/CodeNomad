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
    Edit, Execution, Model, NewMission, PassOutcome, PauseReason, Profiles, Status as MissionStatus, Store, Trigger,
    session_id,
};
use futures_util::{SinkExt, StreamExt};
use hyper_util::rt::TokioIo;
use serde_json::{Value, json};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{Message, handshake::derive_accept_key, protocol::Role},
};
use tokio_util::sync::CancellationToken;

use super::{Engine, Record};
use crate::{App, Shared, Workspace, auth, opencode::Native, shared::panic_guard::Lock};

pub(super) const SESSION: &str = "ses_coordinator";

/// One OpenCode conversation. A message accepted by OpenCode starts a turn that ends at once.
pub(super) struct Fake {
    directory: PathBuf,
    /// Where the conversation is now.
    place: Mutex<PathBuf>,
    session: Mutex<String>,
    /// Conversations asked for, in order.
    created: Mutex<Vec<Value>>,
    /// ID and outcome of the latest `idle` message; `None` once the conversation is deleted.
    stop: Mutex<Option<(String, &'static str)>>,
    /// When it stopped.
    stopped: Mutex<i64>,
    jobs: Mutex<Vec<Value>>,
    /// IDs accepted by OpenCode, in order.
    accepted: Mutex<Vec<String>>,
    sends: Mutex<Vec<Value>>,
    /// Accept the next message, then lose the answer.
    lose_answer: Mutex<bool>,
    /// Held to keep OpenCode from listing the tools.
    unlisted: tokio::sync::Mutex<()>,
    /// Instructions of the conversation.
    guide: Mutex<Option<Value>>,
    /// Requests to stop or delete a conversation or a job.
    ended: Mutex<Vec<String>>,
    /// Fail interrupt and job cancel requests with 503.
    fail_interrupt: Mutex<bool>,
    /// The tools socket, once OpenCode has listed the tools.
    tools: tokio::sync::Mutex<Option<ToolsSocket>>,
    /// The database this OpenCode writes, for a move.
    database: Mutex<PathBuf>,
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
        // The engine is ready as soon as it answers: a call made then waits here for the socket.
        let mut tools = fake.tools.lock().await;
        let listed = ask(&mut socket, "tools/list", json!({})).await;
        assert_eq!(listed["tools"].as_array().unwrap().len(), 9);
        *tools = Some(socket);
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
    // What a move asks, of an OpenCode without the plugin's Missions.
    if path == "/api/experimental/space/write" {
        let body = axum::body::to_bytes(request.into_body(), 4096).await.unwrap();
        let change = serde_json::from_slice::<Value>(&body).unwrap()["changes"][0].clone();
        let database = rusqlite::Connection::open(&*fake.database.lock().unwrap()).unwrap();
        database
            .execute(
                "INSERT OR REPLACE INTO space VALUES(?1, ?2, ?3, 1)",
                [&change["space"], &change["key"], &change["value"]].map(|value| value.as_str().unwrap()),
            )
            .unwrap();
        return Json(json!({ "spaces": [{ "space": change["space"], "revision": 1 }] })).into_response();
    }
    if path == "/api/config" {
        let folder = fake.directory.parent().unwrap().join("opencode");
        return Json(json!([{ "type": "directory", "path": folder }])).into_response();
    }
    if path == "/api/plugin" {
        return ok(json!([]));
    }
    if path == "/api/experimental/automation" {
        return Status::NOT_FOUND.into_response();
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
    if path == "/api/location" {
        let project = json!({ "id": "prj", "canonical": fake.directory });
        return Json(json!({ "directory": fake.directory, "project": project })).into_response();
    }
    if path.ends_with("/instructions/entries/missions") {
        let body = axum::body::to_bytes(request.into_body(), 1024 * 1024).await.unwrap();
        *fake.guide.lock().unwrap() = serde_json::from_slice::<Value>(&body).ok().map(|body| body["value"].clone());
        return Status::NO_CONTENT.into_response();
    }
    // A turn sent with memory disabled removes its entry.
    if path.ends_with("/instructions/entries/codenomad.memory") {
        return Status::NO_CONTENT.into_response();
    }
    if (path.ends_with("/interrupt") || path.ends_with("/cancel")) && *fake.fail_interrupt.lock().unwrap() {
        return Status::SERVICE_UNAVAILABLE.into_response();
    }
    if method == Method::DELETE || path.ends_with("/interrupt") || path.ends_with("/cancel") {
        fake.ended.lock().unwrap().push(format!("{method} {path}"));
        if path.ends_with("/interrupt") {
            *fake.stop.lock().unwrap() = Some(("msg_user".into(), "interrupted"));
        }
        return ok(json!({}));
    }
    let session = fake.session.lock().unwrap().clone();
    let Some((stop, outcome)) = fake.stop.lock().unwrap().clone() else {
        return (Status::NOT_FOUND, Json(json!({ "_tag": "SessionNotFoundError", "sessionID": session })))
            .into_response();
    };
    let made = fake.created.lock().unwrap().last().map(|body| body["id"].as_str().unwrap().to_owned());
    let above = match session.as_str() {
        "ses_worker" => Some(made.unwrap_or(SESSION.into())),
        "ses_orphan" => Some("ses_deleted".into()),
        _ => None,
    };
    if path == "/api/session/ses_deleted" {
        return (Status::NOT_FOUND, Json(json!({ "_tag": "SessionNotFoundError", "sessionID": "ses_deleted" })))
            .into_response();
    }
    if above.as_ref().is_some_and(|above| path == format!("/api/session/{above}")) {
        return ok(json!({ "id": above, "time": { "created": 1 }, "location": { "directory": fake.directory } }));
    }
    let own = path.strip_prefix(&format!("/api/session/{session}")).unwrap_or(&path).to_owned();
    match (method, own.as_str()) {
        (Method::GET, "") => ok(
            json!({ "id": session, "parentID": above, "time": { "created": 1 }, "location": { "directory": *fake.place.lock().unwrap() },
                "tokens": { "input": 10, "output": 5 } }),
        ),
        (Method::GET, "/message") if stop.is_empty() => ok(json!([])),
        (Method::GET, "/message") => ok(
            json!([{ "id": stop, "type": "idle", "outcome": outcome, "time": { "created": *fake.stopped.lock().unwrap() } }]),
        ),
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

pub(super) struct Fixture {
    pub(super) app: Shared,
    pub(super) fake: Arc<Fake>,
    pub(super) engine: Engine,
    pub(super) mission: String,
    pub(super) file: PathBuf,
}

fn reopen(file: &Path) -> Record {
    Arc::new(Lock::new(Store::open(file).unwrap()))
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
pub(super) async fn launched(name: &str, new: NewMission) -> Fixture {
    let root = crate::shared::test_dir(name);
    let directory = root.join("workspace");
    std::fs::create_dir_all(&directory).unwrap();
    let (fake, address) = open_code(&directory).await;
    let native = Native::test_connection(address);

    let file = root.join(super::FILE);
    let mut store = Store::open(&file).unwrap();
    let new = NewMission { directory: directory.to_str().unwrap().into(), ..new };
    let mission = store.create(&new, 1).unwrap().id;
    store.open_pass(&mission, &Trigger { kind: "manual".into(), cause: None }, 2).unwrap();
    let record = Arc::new(Lock::new(store));
    let app = app(&root, &directory, native);
    assert!(app.missions.set(record.clone()).is_ok());
    let engine = Engine::new(record, CancellationToken::new());
    Fixture { app, fake, engine, mission, file }
}

async fn open_code(directory: &Path) -> (Arc<Fake>, std::net::SocketAddr) {
    let directory = directory.to_path_buf();
    let fake = Arc::new(Fake {
        directory: directory.clone(),
        place: Mutex::new(directory.clone()),
        session: Mutex::new(SESSION.into()),
        created: Default::default(),
        stop: Mutex::new(Some(("msg_stop0".into(), "succeeded"))),
        stopped: Default::default(),
        jobs: Default::default(),
        accepted: Default::default(),
        sends: Default::default(),
        lose_answer: Default::default(),
        unlisted: Default::default(),
        guide: Default::default(),
        ended: Default::default(),
        fail_interrupt: Default::default(),
        tools: Default::default(),
        database: Default::default(),
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let router = Router::new().fallback(opencode).with_state(fake.clone());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (fake, address)
}

/// A server without a record beside an OpenCode whose database it expects at `usual`.
struct Moving {
    app: Shared,
    fake: Arc<Fake>,
    endpoint: Arc<crate::opencode::Endpoint>,
    usual: PathBuf,
}

impl Moving {
    async fn new(name: &str) -> Self {
        let root = crate::shared::test_dir(name);
        let directory = root.join("workspace");
        std::fs::create_dir_all(&directory).unwrap();
        let (fake, address) = open_code(&directory).await;
        let native = Native::test_connection_with_identity(address, std::process::id().into(), "1.0.0");
        let usual = root.join("opencode.db");
        Self::database(&usual);
        *fake.database.lock().unwrap() = usual.clone();
        crate::sessions::history::name_test_database(&native, usual.clone());
        let endpoint = native.endpoint().unwrap();
        Self { app: app(&root, &directory, native), fake, endpoint, usual }
    }

    fn database(path: &Path) {
        let tables = "CREATE TABLE kv(key TEXT PRIMARY KEY, value TEXT);
            CREATE TABLE space(space TEXT, key TEXT, value TEXT, revision INTEGER, PRIMARY KEY(space, key));";
        rusqlite::Connection::open(path).unwrap().execute_batch(tables).unwrap();
    }

    async fn run(&self) -> Result<(), String> {
        super::switch::run(&self.app, &self.endpoint).await
    }

    fn nothing_moved(&self) -> bool {
        let written = [super::FILE, "missions-live.json"].map(|file| self.app.data.join(file).exists());
        written == [false, false] && !self.usual.with_extension(super::switch::OWNER).exists()
    }
}

/// An empty database left where OpenCode usually keeps it would give an empty record, for good.
#[tokio::test]
async fn missions_move_only_from_the_database_opencode_writes() {
    let server = Moving::new("move-unproven").await;
    let elsewhere = server.usual.with_file_name("elsewhere.db");
    Moving::database(&elsewhere);
    *server.fake.database.lock().unwrap() = elsewhere;
    let refused = server.run().await.unwrap_err();
    assert!(refused.contains("database_not_proven"), "{refused}");
    assert!(server.nothing_moved());

    *server.fake.database.lock().unwrap() = server.usual.clone();
    server.run().await.unwrap();
    assert!(server.app.data.join(super::FILE).exists());
}

/// An older CodeNomad still running works through the plugin, and would lose it with its Missions.
#[tokio::test]
async fn an_older_server_holds_the_move_and_a_current_one_does_not() {
    let server = Moving::new("move-older").await;
    let bridges = server.app.data.join("automation-bridges");
    std::fs::create_dir_all(&bridges).unwrap();
    let mut command = std::process::Command::new(if cfg!(windows) { "ping" } else { "sleep" });
    command.args(if cfg!(windows) { &["-n", "60", "127.0.0.1"][..] } else { &["60"][..] });
    let mut other = command.stdout(std::process::Stdio::null()).spawn().unwrap();
    let (pid, started) = (other.id(), crate::shared::now_ms());
    let file = bridges.join(format!("{started}-{pid}-abcdefghijkl.json"));
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/api/opencode-plugin/automation", listener.local_addr().unwrap());
    // As CodeNomad 2.0.7 writes it.
    let mut registration = json!({ "version": 1, "url": url, "token": "t", "pid": pid, "startedAt": started });
    std::fs::write(&file, registration.to_string()).unwrap();
    let held = server.run().await;
    let moved_nothing = server.nothing_moved();
    // The same process as a server of this version.
    registration["plugins"] = json!(false);
    std::fs::write(&file, registration.to_string()).unwrap();
    let went = server.run().await;
    other.kill().unwrap();
    other.wait().unwrap();
    assert!(held.unwrap_err().contains("older CodeNomad"));
    assert!(moved_nothing);
    went.unwrap();
    assert!(server.app.data.join(super::FILE).exists());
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
    let mut app = App::new(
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
    );
    app.mission_reads = true;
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
    Arc::new(app)
}

impl Fixture {
    /// One tick of an engine that has its tools in place.
    async fn api(&self) -> (reqwest::Client, String) {
        let window = self.app.inner.lock().unwrap().workspaces[0].id;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/api/workspaces/{window}/missions", listener.local_addr().unwrap());
        let routes = crate::missions::routes().with_state(self.app.clone());
        tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
        (reqwest::Client::builder().no_proxy().build().unwrap(), base)
    }
    pub(super) async fn tick(&mut self) {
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
    pub(super) async fn call(&self, session: &str, tool: &str, arguments: Value) -> Value {
        let params = json!({ "name": tool, "arguments": arguments, "_meta": { "ai.opencode/sessionID": session } });
        ask(self.fake.tools.lock().await.as_mut().unwrap(), "tools/call", params).await
    }
    fn sends(&self) -> usize {
        self.fake.sends.lock().unwrap().len()
    }
    pub(super) fn stop(&self, id: &str, outcome: &'static str) {
        *self.fake.stop.lock().unwrap() = Some((id.into(), outcome));
        *self.fake.stopped.lock().unwrap() = super::now();
    }
    pub(super) fn state(&self) -> (MissionStatus, Option<PauseReason>) {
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
    f.engine = Engine::new(reopen(&f.file), CancellationToken::new());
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
    f.engine = Engine::new(reopen(&f.file), CancellationToken::new());
    f.tick().await;
    assert_eq!(f.fake.accepted.lock().unwrap().as_slice(), [saved.message]);
}

#[tokio::test]
async fn background_work_holds_the_turn() {
    let mut f = fixture("missions-engine-jobs").await;
    // It just stopped: a job quiet for too long would wake it.
    *f.fake.stopped.lock().unwrap() = super::now();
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

/// The agent, or the user in the same conversation, can leave a server running for days.
#[tokio::test]
async fn a_command_left_running_from_before_does_not_hold_the_mission() {
    let mut f = fixture("missions-engine-left").await;
    // It just stopped: a job quiet for too long would wake it.
    *f.fake.stopped.lock().unwrap() = super::now();
    // The fixture opened at 2.
    let command = |started: i64| json!({ "kind": "shell", "status": "running", "time": { "started": started } });
    *f.fake.jobs.lock().unwrap() = vec![command(1)];
    f.tick().await;
    assert_eq!(f.sends(), 1);
    // The Mission started this one: its agent waits for the result.
    *f.fake.jobs.lock().unwrap() = vec![command(3)];
    f.tick().await;
    assert_eq!(f.sends(), 1);
    // For the next launch, it is an earlier one.
    {
        let mut store = f.engine.store.lock().unwrap();
        let pass = store.current_pass(&f.mission).unwrap().unwrap().id;
        store.close_pass(&pass, PassOutcome::Completed, "", MissionStatus::Completed, 8).unwrap();
        store.open_pass(&f.mission, &Trigger { kind: "manual".into(), cause: None }, 9).unwrap();
    }
    f.fake.jobs.lock().unwrap().push(json!({ "kind": "subagent", "status": "running", "time": { "started": 1 } }));
    f.tick().await;
    assert_eq!(f.sends(), 1);
    f.fake.jobs.lock().unwrap().pop();
    f.tick().await;
    assert_eq!(f.sends(), 2);
}

#[tokio::test]
async fn an_agent_that_cannot_go_on_pauses_the_mission() {
    for (outcome, state) in [
        ("interrupted", (MissionStatus::Paused, Some(PauseReason::Interrupted))),
        // It is tried again in a minute.
        ("failed", (MissionStatus::Running, None)),
    ] {
        let mut f = fixture(&format!("missions-engine-{outcome}")).await;
        f.stop("msg_stop0", outcome);
        f.tick().await;
        f.tick().await;
        assert_eq!((f.sends(), f.state()), (0, state), "{outcome}");
    }
    let mut f = fixture("missions-engine-stalled").await;
    for _ in 0..8 {
        f.tick().await;
    }
    assert_eq!((f.sends(), f.state()), (5, (MissionStatus::Paused, Some(PauseReason::Stalled))));
}

#[tokio::test]
async fn a_failed_turn_comes_back_later_and_later_until_the_pause() {
    let mut f = fixture("missions-engine-retries").await;
    for (sent, wait) in [1, 4, 16, 64].into_iter().enumerate() {
        f.stop(&format!("msg_fail{sent}"), "failed");
        *f.fake.lose_answer.lock().unwrap() = sent == 2;
        for (minutes, sends) in [(wait - 1, sent), (wait, sent + 1)] {
            *f.fake.stopped.lock().unwrap() = super::now() - minutes * 60_000;
            f.engine = Engine::new(reopen(&f.file), CancellationToken::new());
            f.tick().await;
            assert_eq!((f.sends(), f.state()), (sends, (MissionStatus::Running, None)), "{minutes} minutes");
        }
    }
    f.stop("msg_fail4", "failed");
    f.tick().await;
    assert_eq!((f.sends(), f.state()), (4, (MissionStatus::Paused, Some(PauseReason::Failed))));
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
    f.engine = Engine::new(reopen(&f.file), CancellationToken::new());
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
    // Its first directory is the open project, which keeps the tools for the other conversations.
    assert_eq!((f.engine.links.live.len(), f.sends()), (2, 1));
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
    f.engine = Engine::new(reopen(&f.file), CancellationToken::new());
    *f.fake.lose_answer.lock().unwrap() = false;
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
    assert!(sends[0]["text"].as_str().unwrap().contains("Title"));
    assert!(!sends[1]["text"].as_str().unwrap().contains("Title"));
    let guide = || f.fake.guide.lock().unwrap().clone();
    assert!(guide().unwrap().as_str().unwrap().contains("OBJECTIVE"));
    let edit = Edit { objective: Some("CHANGED".into()), ..Default::default() };
    f.engine.store.lock().unwrap().edit(&f.mission, None, &edit, 9).unwrap();
    f.engine.held.clear();
    f.engine.tick(&f.app).await;
    let changed = guide().unwrap();
    assert!(changed.as_str().unwrap().contains("CHANGED"));
    let read = f.call(&session, "read", Value::Null).await;
    assert_eq!(read["structuredContent"]["id"], f.mission);
    // The user can go on in this conversation: the Mission leaves it once it ended, even after a restart.
    f.call(&session, "finish", json!({ "outcome": "completed", "summary": "" })).await;
    f.engine = Engine::new(reopen(&f.file), CancellationToken::new());
    f.engine.tick(&f.app).await;
    assert_eq!(f.fake.guide.lock().unwrap().clone(), None);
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

#[tokio::test]
async fn a_deleted_conversation_ends_the_pass_and_the_next_one_gets_a_new_one() {
    let mut f = fixture("missions-engine-gone").await;
    *f.fake.stop.lock().unwrap() = None;
    f.tick().await;
    let mut store = f.engine.store.lock().unwrap();
    let mission = store.mission(&f.mission).unwrap();
    assert_eq!((mission.status, mission.session), (MissionStatus::Failed, None));
    store.open_pass(&f.mission, &Trigger { kind: "manual".into(), cause: None }, 9).unwrap();
    drop(store);
    f.stop("", "");
    f.tick().await;
    assert_eq!((f.fake.created.lock().unwrap().len(), f.sends()), (1, 1));
}

/// The user asks the agent of an ordinary conversation, which knows neither the project nor its Missions.
#[tokio::test]
async fn any_conversation_manages_the_missions_of_its_project() {
    let mut f = fixture("missions-engine-asked").await;
    f.engine.store.lock().unwrap().remove(&f.mission, 9).unwrap();
    f.tick().await;
    let ask = async |tool: &str, input: Value| f.call(SESSION, tool, input).await["structuredContent"].clone();
    let rule = json!({ "name": "D", "kind": "mission", "trigger": { "type": "cron", "cron": "0 4 * * *" } });
    let created =
        ask("create", json!({ "title": "T", "objective": "O", "playbook": "debug", "calendar": [rule] })).await;
    assert_eq!((&created["status"], &created["playbook"]), (&json!("idle"), &json!("debug")), "{created}");
    let id = created["id"].clone();
    let revision = created["revision"].as_i64().unwrap();
    let old = ask("update", json!({ "mission": id, "revision": revision - 1, "title": "OLD" })).await;
    assert!(old["title"].is_null(), "{old}");
    for wrong in [
        json!({ "mission": id, "title": "BLIND" }),
        json!({ "mission": id, "revision": revision, "template": "custom" }),
    ] {
        assert_eq!(f.call(SESSION, "update", wrong).await["isError"], true);
    }
    let changed = ask("update", json!({ "mission": id, "revision": revision, "title": "NEW" })).await;
    assert_eq!((&changed["title"], changed["calendar"].as_array().unwrap().len()), (&json!("NEW"), 1));
    assert_eq!(ask("control", json!({ "mission": id, "action": "start" })).await["status"], "running");
    let list = ask("list", json!({})).await;
    assert_eq!((&list["total"], &list["missions"][0]["id"]), (&json!(1), &id));
    assert_eq!(ask("list", json!({ "mission": id })).await["objective"], "O");

    // So does its subagent.
    *f.fake.session.lock().unwrap() = "ses_worker".into();
    let list = f.call("ses_worker", "list", json!({})).await;
    assert_eq!(list["structuredContent"]["total"], 1, "{list}");

    // Even once its conversation is deleted.
    *f.fake.session.lock().unwrap() = "ses_orphan".into();
    let removed = f.call("ses_orphan", "control", json!({ "mission": id, "action": "delete" })).await;
    assert_eq!(removed["structuredContent"]["deleted"], json!([id]), "{removed}");
    assert!(f.engine.store.lock().unwrap().mission(id.as_str().unwrap()).is_err());
}

/// Interrupted or deleted, it could not tell the user what it did.
#[tokio::test]
async fn an_agent_that_stops_its_own_mission_can_still_answer() {
    for worker in [false, true] {
        let new = NewMission { project: "prj".into(), ..Default::default() };
        let mut f = launched(&format!("missions-engine-own-{worker}"), new).await;
        f.stop("", "");
        f.tick().await;
        f.fake.jobs.lock().unwrap().push(json!({ "id": "job_1", "status": "running" }));
        if worker {
            *f.fake.session.lock().unwrap() = "ses_worker".into();
        }
        let asker = f.fake.session.lock().unwrap().clone();
        let stopped = f.call(&asker, "control", json!({ "mission": f.mission, "action": "stop" })).await;
        assert_eq!(stopped["structuredContent"]["status"], "stopped", "{stopped}");
        let delete = json!({ "mission": f.mission, "action": "delete", "conversations": true });
        let deleted = f.call(&asker, "control", delete).await;
        assert_eq!(deleted["structuredContent"]["deleted"], json!([f.mission]), "{deleted}");
        // The job of a subagent can be the very one that asks.
        let cancelled: &[&str] = if worker { &[] } else { &["POST /api/experimental/job/job_1/cancel"] };
        assert_eq!(f.fake.ended.lock().unwrap().as_slice(), cancelled);
    }
}

/// OpenCode only names the conversation that starts to work.
#[tokio::test]
async fn a_conversation_at_work_brings_the_tools_to_its_directory() {
    let mut f = fixture("missions-engine-places").await;
    f.engine.store.lock().unwrap().remove(&f.mission, 9).unwrap();
    let place = f.fake.directory.join("part");
    std::fs::create_dir_all(&place).unwrap();
    *f.fake.place.lock().unwrap() = place.clone();
    let event = json!({ "data": { "sessionID": SESSION } });
    crate::tool_link::seen(&f.app, "session.execution.started", &event);
    f.engine.tick(&f.app).await;
    assert!(f.engine.links.live.contains_key(place.to_str().unwrap()));
    f.app.inner.lock().unwrap().workspaces.clear();
    f.engine.tick(&f.app).await;
    assert!(f.engine.links.live.is_empty());
}

/// The routes of the application, over a Mission the server runs itself.
#[tokio::test]
async fn the_application_creates_controls_and_deletes_a_mission_of_the_server() {
    let mut f = fixture("missions-engine-application").await;
    f.engine.store.lock().unwrap().remove(&f.mission, 9).unwrap();
    let other_dir = f.fake.directory.with_file_name("other-project");
    std::fs::create_dir_all(&other_dir).unwrap();
    let new = NewMission { project: "prj".into(), directory: other_dir.to_str().unwrap().into(), ..Default::default() };
    let other = f.engine.store.lock().unwrap().create(&new, 1).unwrap().id;
    let (client, base) = f.api().await;
    let http = async |method: Method, path: String, body: Value| {
        let reply = client.request(method, format!("{base}{path}")).json(&body).send().await.unwrap();
        (reply.status(), reply.json::<Value>().await.unwrap())
    };

    let body = json!({ "objective": "OBJECTIVE", "start": true, "requestId": "req-1" });
    let (status, created) = http(Method::POST, String::new(), body.clone()).await;
    assert_eq!(status, Status::OK, "{created}");
    let id = created["missionID"].as_str().unwrap().to_owned();
    let session = created["coordinatorSessionId"].as_str().unwrap().to_owned();
    // The window asks again after a lost answer: still one Mission.
    let (_, again) = http(Method::POST, String::new(), body).await;
    assert_eq!(again["missionID"], id);

    // A Mission of another directory sharing the same project ID is not shown, and cannot be read.
    let (_, list) = http(Method::GET, "/v3".into(), json!({})).await;
    assert_eq!(list["missions"].as_array().unwrap().len(), 1);
    assert_eq!(http(Method::GET, format!("/v3/{other}"), json!({})).await.0, Status::NOT_FOUND);

    // The lists show the newest first, and the calendars only the Missions that have one.
    let planned = http(Method::POST, String::new(), json!({ "objective": "O" })).await.1["missionID"].clone();
    let rule = json!({ "name": "D", "kind": "mission", "trigger": { "type": "cron", "cron": "0 4 * * *" } });
    let path = format!("/{}", planned.as_str().unwrap());
    http(Method::PATCH, path, json!({ "schedules": [rule] })).await;
    let (_, list) = http(Method::GET, "/v3/summaries".into(), json!({})).await;
    let rows: Vec<_> = list["missions"].as_array().unwrap().iter().map(|row| (&row["id"], &row["scheduled"])).collect();
    assert_eq!(rows, [(&planned, &json!(true)), (&json!(id), &json!(false))], "{list}");
    // A disabled rule without dates does not hide the calendars of the others.
    let blank = http(Method::POST, String::new(), json!({ "objective": "O" })).await.1["missionID"].clone();
    let rule = json!({ "name": "B", "kind": "mission", "enabled": false, "trigger": { "type": "cron", "cron": "" } });
    let path = format!("/{}", blank.as_str().unwrap());
    let (status, saved) = http(Method::PATCH, path, json!({ "schedules": [rule] })).await;
    assert_eq!(status, Status::OK, "{saved}");
    let (_, list) = http(Method::GET, "/calendars".into(), json!({})).await;
    let shown: Vec<_> = list["calendars"].as_array().unwrap().iter().map(|row| &row["missionID"]).collect();
    assert_eq!(shown, [&planned], "{list}");

    // Stopped before its conversation exists.
    let body = json!({ "objective": "O", "start": true, "requestId": "req-early" });
    let early = http(Method::POST, String::new(), body).await.1;
    let read = http(Method::GET, format!("/v3/{}", early["missionID"].as_str().unwrap()), json!({})).await.1;
    let body =
        json!({ "requestId": "req-early-stop", "action": "stop", "expectedRevision": read["mission"]["revision"] });
    let (status, stopped) =
        http(Method::POST, format!("/{}/control", early["missionID"].as_str().unwrap()), body).await;
    assert_eq!(
        (status, &stopped["mission"]["coordinatorSessionId"]),
        (Status::OK, &early["coordinatorSessionId"]),
        "{stopped}"
    );

    f.stop("", "");
    f.tick().await;
    assert_eq!((f.fake.created.lock().unwrap()[0]["id"].as_str(), f.sends()), (Some(session.as_str()), 1));
    let step = json!({ "key": "a", "title": "A", "role": "r", "brief": "BRIEF" });
    f.call(&session, "plan", json!({ "set": [step] })).await;
    f.call(&session, "start", json!({ "step": "a" })).await;

    let read = async || http(Method::GET, format!("/v3/{id}"), json!({})).await.1["mission"].clone();
    let mission = read().await;
    let node = &mission["nodes"][0];
    assert_eq!(
        (&node["status"], &node["brief"], &mission["sessionID"]),
        (&json!("running"), &json!("BRIEF"), &json!(session))
    );
    let control = async |action: &str, revision: &Value| {
        let body = json!({ "requestId": format!("req-{action}"), "action": action, "expectedRevision": revision });
        http(Method::POST, format!("/{id}/control"), body).await
    };
    let (status, stale) = control("pause", &json!(1)).await;
    assert_eq!((status, &stale["code"]), (Status::CONFLICT, &json!("revision-conflict")));

    f.fake.jobs.lock().unwrap().push(json!({ "id": "job_1", "status": "running" }));
    let (status, paused) = control("pause", &mission["revision"]).await;
    assert_eq!((status, &paused["mission"]["runState"]), (Status::OK, &json!("paused")), "{paused}");
    let ended = f.fake.ended.lock().unwrap().clone();
    let expected = [format!("POST /api/session/{session}/interrupt"), "POST /api/experimental/job/job_1/cancel".into()];
    assert_eq!(ended, expected);
    f.fake.jobs.lock().unwrap().clear();
    f.tick().await;
    assert_eq!(f.sends(), 1);

    // Paused again, it shows the pause that counted.
    let (status, again) = control("pause", &paused["mission"]["revision"]).await;
    assert_eq!((status, &again["mission"]["revision"]), (Status::OK, &paused["mission"]["revision"]), "{again}");
    let map = http(Method::GET, format!("/v3/{id}/map"), json!({})).await.1;
    assert_eq!(map["mission"]["control"]["expectedRevision"], mission["revision"], "{map}");

    // The interruption came from the pause: resuming must not stop on it.
    let (status, resumed) = control("resume", &paused["mission"]["revision"]).await;
    assert_eq!((status, &resumed["mission"]["runState"]), (Status::OK, &json!("running")), "{resumed}");
    f.tick().await;
    assert_eq!(f.sends(), 2);

    let (status, edited) = http(Method::PATCH, format!("/{id}"), json!({ "title": "New" })).await;
    assert_eq!((status, &edited["mission"]["title"]), (Status::OK, &json!("New")), "{edited}");
    let (status, stopped) = control("stop", &edited["mission"]["revision"]).await;
    assert_eq!((status, &stopped["mission"]["status"]), (Status::OK, &json!("stopped")), "{stopped}");
    let body = json!({ "requestId": "req-delete", "expectedRevision": stopped["mission"]["revision"], "deleteManagedSessions": true });
    let (status, deleted) = http(Method::DELETE, format!("/{id}"), body).await;
    assert_eq!((status, &deleted["affectedIDs"]), (Status::OK, &json!([id])), "{deleted}");
    assert_eq!(f.fake.ended.lock().unwrap().last().unwrap(), &format!("DELETE /api/session/{session}"));
    assert_eq!(http(Method::GET, format!("/v3/{id}"), json!({})).await.0, Status::NOT_FOUND);
}

#[tokio::test]
async fn a_missed_interrupt_on_pause_or_stop_completes_after_restart() {
    let mut f = fixture("missions-engine-durable-halt").await;
    f.engine.store.lock().unwrap().remove(&f.mission, 9).unwrap();
    let (client, base) = f.api().await;
    let http = async |method: Method, path: String, body: Value| {
        let reply = client.request(method, format!("{base}{path}")).json(&body).send().await.unwrap();
        (reply.status(), reply.json::<Value>().await.unwrap())
    };
    let created = http(Method::POST, String::new(), json!({ "objective": "OBJECTIVE", "start": true })).await.1;
    let id = created["missionID"].as_str().unwrap().to_owned();
    let session = created["coordinatorSessionId"].as_str().unwrap().to_owned();
    f.stop("", "");
    f.tick().await;
    assert_eq!(f.sends(), 1);
    let pass = f.engine.store.lock().unwrap().current_pass(&id).unwrap().unwrap().id;
    let control = async |action: &str, rev: &Value, req: &str| {
        let body = json!({ "requestId": req, "action": action, "expectedRevision": rev });
        http(Method::POST, format!("/{id}/control"), body).await
    };
    let fake = f.fake.clone();
    let halts = |engine: &Engine| engine.store.lock().unwrap().halts().unwrap();
    let ended = || fake.ended.lock().unwrap().clone();
    let fail = |on| *fake.fail_interrupt.lock().unwrap() = on;

    // Immediate pause succeeds while OpenCode rejects interrupt; restart finishes it once.
    f.fake.jobs.lock().unwrap().push(json!({ "id": "job_1", "status": "running" }));
    fail(true);
    let rev = http(Method::GET, format!("/v3/{id}"), json!({})).await.1["mission"]["revision"].clone();
    let (status, paused) = control("pause", &rev, "req-pause-1").await;
    assert_eq!((status, &paused["mission"]["runState"]), (Status::OK, &json!("paused")), "{paused}");
    assert!(ended().is_empty());
    assert_eq!(halts(&f.engine), [(pass.clone(), session.clone())]);

    f.engine = Engine::new(reopen(&f.file), CancellationToken::new());
    fail(false);
    f.engine.tick(&f.app).await;
    let interrupt_path = format!("POST /api/session/{session}/interrupt");
    assert_eq!(ended(), [interrupt_path.clone(), "POST /api/experimental/job/job_1/cancel".into()]);
    assert!(halts(&f.engine).is_empty());
    f.engine.tick(&f.app).await;
    assert_eq!(ended().len(), 2);

    // Resuming before the retry clears the pending halt and sends no stale interrupt.
    f.fake.jobs.lock().unwrap().clear();
    let (status, resumed) = control("resume", &paused["mission"]["revision"], "req-resume-1").await;
    assert_eq!((status, &resumed["mission"]["runState"]), (Status::OK, &json!("running")), "{resumed}");
    f.tick().await;
    fail(true);
    let (status, paused2) = control("pause", &resumed["mission"]["revision"], "req-pause-2").await;
    assert_eq!((status, halts(&f.engine)), (Status::OK, vec![(pass.clone(), session.clone())]), "{paused2}");
    fail(false);
    let (status, resumed2) = control("resume", &paused2["mission"]["revision"], "req-resume-2").await;
    assert_eq!((status, &resumed2["mission"]["runState"]), (Status::OK, &json!("running")), "{resumed2}");
    assert!(halts(&f.engine).is_empty());
    f.engine.tick(&f.app).await;
    assert_eq!(ended().len(), 2);

    // Stop also persists halt until a restarted engine finishes interrupting.
    fail(true);
    let (status, stopped) = control("stop", &resumed2["mission"]["revision"], "req-stop").await;
    assert_eq!((status, &stopped["mission"]["status"]), (Status::OK, &json!("stopped")), "{stopped}");
    assert_eq!((ended().len(), halts(&f.engine)), (2, vec![(pass, session)]));
    f.engine = Engine::new(reopen(&f.file), CancellationToken::new());
    fail(false);
    f.engine.tick(&f.app).await;
    let done = ended();
    assert_eq!((done.len(), done.last(), halts(&f.engine).is_empty()), (3, Some(&interrupt_path), true));
}
