use std::{
    collections::HashMap,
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
use codenomad_missions::{AttemptState, NewMission, PauseReason, Settlement, Status as MissionStatus, Store, Trigger};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::{Engine, FILE, rpc};
use crate::{
    App, Shared, Workspace, auth, missions::v3_rpc::OpenedWorkspace, opencode::Native, shared::panic_guard::Lock,
};

const SESSION: &str = "ses_unattended";

#[derive(Default)]
struct Fake {
    directory: PathBuf,
    stop: Mutex<Option<(String, &'static str)>>,
    permissions: Mutex<HashMap<String, Vec<Value>>>,
    forms: Mutex<HashMap<String, Vec<Value>>>,
    permission_reads: Mutex<usize>,
    interrupts: Mutex<usize>,
    fail_prompt: Mutex<bool>,
    prompts: Mutex<Vec<Value>>,
}

async fn handler(State(fake): State<Arc<Fake>>, request: Request) -> Response {
    let (method, path) = (request.method().clone(), request.uri().path().to_owned());
    let ok = |data: Value| Json(json!({ "data": data })).into_response();
    if path.contains("/instructions/entries/") {
        return Status::NO_CONTENT.into_response();
    }
    if let Some(rest) = path.strip_prefix("/api/session/") {
        let mut parts = rest.splitn(2, '/');
        let sid = parts.next().unwrap_or_default().to_owned();
        let tail = parts.next().unwrap_or_default();
        match (method.clone(), tail) {
            (Method::GET, "") => {
                return ok(json!({ "id": sid, "time": { "created": 1 }, "location": { "directory": fake.directory } }));
            }
            (Method::GET, "message") => {
                let rows = match fake.stop.lock().unwrap().clone() {
                    Some((id, outcome)) => {
                        json!([{ "id": id, "type": "idle", "outcome": outcome, "time": { "created": 5 } }])
                    }
                    None => json!([]),
                };
                return ok(rows);
            }
            (Method::GET, "inbox") => return ok(json!([])),
            (Method::GET, "permission") => {
                *fake.permission_reads.lock().unwrap() += 1;
                let rows = fake.permissions.lock().unwrap().get(&sid).cloned().unwrap_or_default();
                return ok(json!(rows));
            }
            (Method::GET, "form") => {
                let rows = fake.forms.lock().unwrap().get(&sid).cloned().unwrap_or_default();
                return ok(json!(rows));
            }
            (Method::POST, "interrupt") => {
                *fake.interrupts.lock().unwrap() += 1;
                return ok(json!({}));
            }
            (Method::POST, "synthetic") => return ok(json!({})),
            (Method::POST, "prompt") => {
                let body = axum::body::to_bytes(request.into_body(), 1024 * 1024).await.unwrap();
                fake.prompts.lock().unwrap().push(serde_json::from_slice(&body).unwrap());
                if *fake.fail_prompt.lock().unwrap() {
                    return Status::SERVICE_UNAVAILABLE.into_response();
                }
                return ok(json!({}));
            }
            (Method::PUT, "environment") => return ok(json!({})),
            _ => {}
        }
    }
    match (method, path.as_str()) {
        (Method::GET, "/api/session/active") => ok(json!({})),
        (Method::GET, "/api/experimental/job") => ok(json!([])),
        _ => Status::NOT_FOUND.into_response(),
    }
}

struct Harness {
    app: Shared,
    fake: Arc<Fake>,
    engine: Engine,
    opened: OpenedWorkspace,
    mission: String,
    pass: String,
}

async fn setup(name: &str, unattended: bool) -> Harness {
    let root = crate::shared::test_dir(name);
    let directory = root.join("workspace");
    std::fs::create_dir_all(&directory).unwrap();
    let dir_str = directory.to_str().unwrap().to_owned();
    let fake = Arc::new(Fake {
        directory: directory.clone(),
        stop: Mutex::new(Some(("msg_stop1".into(), "succeeded"))),
        ..Default::default()
    });
    let router = Router::new()
        .route("/api/session/{id}", axum::routing::get(handler))
        .route("/api/session/{id}/{tail}", axum::routing::any(handler))
        .route("/api/session/{id}/instructions/entries/{entry}", axum::routing::any(handler))
        .route("/api/session/active", axum::routing::get(handler))
        .route("/api/experimental/job", axum::routing::get(handler))
        .route("/api/experimental/session/{id}/instructions/entries/{entry}", axum::routing::any(handler))
        .with_state(fake.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let native = Native::test_connection(addr);
    let endpoint = native.endpoint().unwrap();

    let file = root.join(FILE);
    let mut store = Store::open(&file).unwrap();
    let mission = store
        .create(
            &NewMission {
                project: "prj".into(),
                title: "Nightly".into(),
                objective: "Check".into(),
                playbook: "custom".into(),
                directory: dir_str.clone(),
                session: Some(SESSION.into()),
                unattended,
                ..Default::default()
            },
            1,
        )
        .unwrap()
        .id;
    let pass = store.open_pass(&mission, &Trigger { kind: "manual".into(), cause: None }, 2).unwrap().unwrap().id;
    let opening = store.prepare_opening(&pass, SESSION, "start", 3).unwrap();
    store.confirm_turn(&opening.message, 3).unwrap();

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
    let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
        root.join("config.yaml").to_str().unwrap(),
    ));
    let mut app = App::new(
        auth,
        0,
        root.clone(),
        root,
        false,
        settings,
        Value::Null,
        native,
        Default::default(),
        None,
        crate::files::watch::Watches::new(tokio::sync::mpsc::channel(1).0),
    );
    app.mission_reads = true;
    let app = Arc::new(app);
    let workspace = Workspace {
        id: uuid::Uuid::new_v4(),
        request_id: None,
        path: directory,
        name: None,
        status: "running",
        proxy_path: String::new(),
        binary_id: Default::default(),
        binary_label: String::new(),
        created_at: String::new(),
        updated_at: String::new(),
        location: json!({ "directory": dir_str }),
        temporary: None,
    };
    app.inner.lock().unwrap().workspaces.push(workspace.clone());
    assert!(app.missions.set(record.clone()).is_ok());
    let engine = Engine::new(record, CancellationToken::new());
    let opened = OpenedWorkspace {
        workspace,
        dir: dir_str.clone(),
        project: "prj".into(),
        canonical: dir_str,
        endpoint,
        initial: String::new(),
        display: Arc::new(std::sync::atomic::AtomicBool::new(true)),
    };
    Harness { app, fake, engine, opened, mission, pass }
}

#[tokio::test]
async fn unattended_pauses_on_live_permission_without_interrupting_and_resumes_when_cleared() {
    let mut h = setup("unattended-live-permission", true).await;
    h.fake.permissions.lock().unwrap().insert(SESSION.into(), vec![json!({ "id": "per_1" })]);

    h.engine.tick(&h.app).await;
    let store = h.engine.store.lock().unwrap();
    assert_eq!(store.mission(&h.mission).unwrap().status, MissionStatus::Paused);
    assert_eq!(store.current_pass(&h.mission).unwrap().unwrap().paused, Some(PauseReason::WaitingInput));
    drop(store);
    assert_eq!(*h.fake.interrupts.lock().unwrap(), 0);
    assert!(*h.fake.permission_reads.lock().unwrap() >= 1);

    // Clearing the permission resumes automatically on the next tick.
    h.fake.permissions.lock().unwrap().clear();
    h.engine.tick(&h.app).await;
    let store = h.engine.store.lock().unwrap();
    assert_eq!(store.mission(&h.mission).unwrap().status, MissionStatus::Running);
    assert_eq!(store.current_pass(&h.mission).unwrap().unwrap().paused, None);
    drop(store);

    // Manual pause overrides WaitingInput and blocks auto-resume once permission clears.
    h.fake.permissions.lock().unwrap().insert(SESSION.into(), vec![json!({ "id": "per_2" })]);
    h.engine.tick(&h.app).await;
    {
        let mut store = h.engine.store.lock().unwrap();
        store.pause_and_halt(&h.pass, PauseReason::User, true, 10).unwrap();
    }
    h.fake.permissions.lock().unwrap().clear();
    h.engine.tick(&h.app).await;
    let store = h.engine.store.lock().unwrap();
    assert_eq!(store.mission(&h.mission).unwrap().status, MissionStatus::Paused);
    assert_eq!(store.current_pass(&h.mission).unwrap().unwrap().paused, Some(PauseReason::User));
}

#[tokio::test]
async fn non_unattended_mission_never_queries_permissions_or_forms() {
    let mut h = setup("unattended-inverse-off", false).await;
    h.fake.permissions.lock().unwrap().insert(SESSION.into(), vec![json!({ "id": "per_1" })]);
    let run = h.engine.store.lock().unwrap().running().unwrap().remove(0);
    let _ = h.engine.advance(&h.app, &run).await;
    assert_eq!(*h.fake.permission_reads.lock().unwrap(), 0);
    assert_eq!(h.engine.store.lock().unwrap().mission(&h.mission).unwrap().status, MissionStatus::Running);
}

#[tokio::test]
async fn unattended_blocked_only_pauses_and_control_resume_message_delivers_answer() {
    let mut h = setup("unattended-blocked-resume", true).await;
    {
        let mut store = h.engine.store.lock().unwrap();
        codenomad_missions::act(
            &mut store,
            SESSION,
            serde_json::from_value(json!({
                "tool": "plan",
                "arguments": { "set": [{ "key": "a", "title": "Approve", "brief": "Ask", "role": "specialist" }] }
            }))
            .unwrap(),
            4,
        )
        .unwrap();
        let att = store.start_attempt(&h.pass, "a", Some("ses_a"), None, 5).unwrap();
        store
            .settle(
                att.id,
                &Settlement {
                    state: AttemptState::Failed,
                    verdict: Some("blocked".into()),
                    summary: "Need approval".into(),
                    evidence: json!([]),
                    artifact: None,
                },
                6,
            )
            .unwrap();
    }
    let run = h.engine.store.lock().unwrap().running().unwrap().remove(0);
    assert!(run.blocked_only);
    h.engine.advance(&h.app, &run).await.unwrap();
    let rev = {
        let store = h.engine.store.lock().unwrap();
        assert_eq!(store.current_pass(&h.mission).unwrap().unwrap().paused, Some(PauseReason::WaitingInput));
        store.mission(&h.mission).unwrap().revision
    };

    let reply = rpc::call(
        &h.app,
        &h.engine.store,
        &h.opened,
        &[],
        "control",
        json!({
            "missionID": h.mission,
            "action": "resume",
            "expectedRevision": rev,
            "message": "Approved, proceed."
        }),
    )
    .await
    .unwrap();
    assert_eq!(reply["mission"]["status"], json!("running"));
    let saved = h.engine.store.lock().unwrap().turn(&h.pass, "msg_stop1").unwrap().unwrap();
    assert_eq!(saved.text, "Approved, proceed.");
}

#[tokio::test]
async fn edit_unattended_rejects_stale_and_updates_when_current() {
    let h = setup("unattended-edit", false).await;
    let rev = h.engine.store.lock().unwrap().mission(&h.mission).unwrap().revision;
    let err = rpc::call(
        &h.app,
        &h.engine.store,
        &h.opened,
        &[],
        "update",
        json!({ "missionID": h.mission, "expectedRevision": rev + 99, "unattended": true }),
    )
    .await
    .unwrap_err();
    assert_eq!(err.0, Status::CONFLICT);
    assert!(!h.engine.store.lock().unwrap().mission(&h.mission).unwrap().unattended);

    let ok = rpc::call(
        &h.app,
        &h.engine.store,
        &h.opened,
        &[],
        "update",
        json!({ "missionID": h.mission, "expectedRevision": rev, "unattended": true }),
    )
    .await
    .unwrap();
    assert_eq!(ok["unattended"], json!(true));
    assert!(h.engine.store.lock().unwrap().mission(&h.mission).unwrap().unattended);
}

#[tokio::test]
async fn control_message_is_accepted_on_start_and_resume_and_rejected_on_pause() {
    let h = setup("unattended-control-message", false).await;
    let rev = h.engine.store.lock().unwrap().mission(&h.mission).unwrap().revision;
    let pause_err = rpc::call(
        &h.app,
        &h.engine.store,
        &h.opened,
        &[],
        "control",
        json!({ "missionID": h.mission, "action": "pause", "expectedRevision": rev, "message": "not allowed" }),
    )
    .await
    .unwrap_err();
    assert_eq!(pause_err.0, Status::BAD_REQUEST);

    let pause_ok = rpc::call(
        &h.app,
        &h.engine.store,
        &h.opened,
        &[],
        "control",
        json!({ "missionID": h.mission, "action": "pause", "expectedRevision": rev }),
    )
    .await
    .unwrap();
    let paused_rev = pause_ok["mission"]["revision"].as_i64().unwrap();

    let resume_ok = rpc::call(
        &h.app,
        &h.engine.store,
        &h.opened,
        &[],
        "control",
        json!({
            "missionID": h.mission,
            "action": "resume",
            "expectedRevision": paused_rev,
            "message": "Continue with step A"
        }),
    )
    .await
    .unwrap();
    assert_eq!(resume_ok["mission"]["status"], json!("running"));
    assert_eq!(
        h.engine.store.lock().unwrap().turn(&h.pass, "msg_stop1").unwrap().unwrap().text,
        "Continue with step A"
    );

    let start_tools = super::manage::all_tools();
    let control_tool = start_tools.as_array().unwrap().iter().find(|t| t["name"] == "control").unwrap();
    assert!(control_tool["inputSchema"]["properties"]["message"].is_object());
}

#[tokio::test]
async fn graceful_pause_overrides_waiting_input_and_prompt_fallback_is_atomic_and_idempotent() {
    let h = setup("unattended-graceful-fallback", true).await;
    {
        let mut store = h.engine.store.lock().unwrap();
        let owed = codenomad_missions::Owed { session: SESSION, stop: "msg_stop1", text: "Go", failures: 0 };
        let sent = store.prepare_turn(&h.pass, &owed, 4).unwrap();
        store.confirm_turn(&sent.message, 4).unwrap();
        assert!(store.pause_waiting_request(&h.pass, 5).unwrap());
    }
    let rev = h.engine.store.lock().unwrap().mission(&h.mission).unwrap().revision;
    let paused = rpc::call(
        &h.app,
        &h.engine.store,
        &h.opened,
        &[],
        "control",
        json!({ "missionID": h.mission, "action": "pause", "graceful": true, "expectedRevision": rev }),
    )
    .await
    .unwrap();
    assert_eq!(paused["mission"]["status"], json!("paused"));
    {
        let store = h.engine.store.lock().unwrap();
        assert_eq!(store.current_pass(&h.mission).unwrap().unwrap().paused, Some(PauseReason::Graceful));
        assert!(store.waiting_requests().unwrap().is_empty());
    }

    // Pending halt is cleared before POST /prompt runs, and failure leaves the Mission paused so no
    // message is lost.
    {
        let mut store = h.engine.store.lock().unwrap();
        store.pause_and_halt(&h.pass, PauseReason::User, true, 6).unwrap();
        assert_eq!(store.halts().unwrap().len(), 1);
    }
    let paused_rev = h.engine.store.lock().unwrap().mission(&h.mission).unwrap().revision;
    *h.fake.fail_prompt.lock().unwrap() = true;
    let failed = rpc::call(
        &h.app,
        &h.engine.store,
        &h.opened,
        &[],
        "control",
        json!({
            "missionID": h.mission,
            "action": "resume",
            "expectedRevision": paused_rev,
            "message": "Proceed now"
        }),
    )
    .await
    .unwrap_err();
    assert_eq!(failed.0, Status::SERVICE_UNAVAILABLE);
    {
        let store = h.engine.store.lock().unwrap();
        assert_eq!(store.mission(&h.mission).unwrap().status, MissionStatus::Paused);
        assert!(store.halts().unwrap().is_empty());
    }

    // Retry sends the same deterministic message ID (independent of revision) and commits resume.
    *h.fake.fail_prompt.lock().unwrap() = false;
    let resumed = rpc::call(
        &h.app,
        &h.engine.store,
        &h.opened,
        &[],
        "control",
        json!({
            "missionID": h.mission,
            "action": "resume",
            "expectedRevision": paused_rev,
            "message": "Proceed now"
        }),
    )
    .await
    .unwrap();
    assert_eq!(resumed["mission"]["status"], json!("running"));
    let prompts = h.fake.prompts.lock().unwrap().clone();
    assert_eq!(prompts.len(), 2);
    let expected_id = codenomad_missions::resume_message_id(&h.pass, Some("msg_stop1"), "Proceed now");
    assert_eq!(prompts[0]["id"], json!(expected_id));
    assert_eq!(prompts[1]["id"], json!(expected_id));
    assert_eq!(prompts[1]["text"], json!("Proceed now"));
}
