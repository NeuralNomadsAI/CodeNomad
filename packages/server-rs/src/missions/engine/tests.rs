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
use codenomad_missions::{NewMission, PauseReason, Status as MissionStatus, Store, Trigger};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::Engine;
use crate::{App, Shared, Workspace, auth, opencode::Native};

const SESSION: &str = "ses_coordinator";

/// One OpenCode conversation. A message accepted by OpenCode starts a turn that ends at once.
struct Fake {
    directory: PathBuf,
    /// ID and outcome of the latest `idle` message; `None` once the conversation is deleted.
    stop: Mutex<Option<(String, &'static str)>>,
    jobs: Mutex<Vec<Value>>,
    /// IDs accepted by OpenCode, in order.
    accepted: Mutex<Vec<String>>,
    sends: Mutex<Vec<Value>>,
    /// Accept the next message, then lose the answer.
    lose_answer: Mutex<bool>,
}

async fn opencode(State(fake): State<Arc<Fake>>, request: Request) -> Response {
    let (method, path) = (request.method().clone(), request.uri().path().to_owned());
    let ok = |data: Value| Json(json!({ "data": data })).into_response();
    let Some((stop, outcome)) = fake.stop.lock().unwrap().clone() else {
        return (Status::NOT_FOUND, Json(json!({ "_tag": "SessionNotFoundError", "sessionID": SESSION })))
            .into_response();
    };
    let own = path.strip_prefix(&format!("/api/session/{SESSION}")).unwrap_or(&path).to_owned();
    match (method, own.as_str()) {
        (Method::GET, "") => {
            ok(json!({ "id": SESSION, "time": { "created": 1 }, "location": { "directory": fake.directory } }))
        }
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

async fn fixture(name: &str) -> Fixture {
    let root = crate::shared::test_dir(name);
    let directory = root.join("workspace");
    std::fs::create_dir_all(&directory).unwrap();
    let fake = Arc::new(Fake {
        directory: directory.clone(),
        stop: Mutex::new(Some(("msg_stop0".into(), "succeeded"))),
        jobs: Default::default(),
        accepted: Default::default(),
        sends: Default::default(),
        lose_answer: Default::default(),
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let native = Native::test_connection(listener.local_addr().unwrap());
    let router = Router::new().fallback(opencode).with_state(fake.clone());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    let file = root.join(super::FILE);
    let mut store = Store::open(&file).unwrap();
    let new = NewMission { session: Some(SESSION.into()), ..Default::default() };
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
    async fn tick(&mut self) {
        self.engine.held.clear();
        self.engine.tick(&self.app).await;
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
