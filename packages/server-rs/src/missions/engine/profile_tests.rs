use std::{
    path::PathBuf,
    sync::{Arc, Mutex, atomic::AtomicBool},
    time::Duration,
};

use axum::{
    Json, Router,
    extract::{Request, State},
    http::{Method, StatusCode as Status},
    response::{IntoResponse, Response},
};
use codenomad_missions::{Execution, Model, NewMission, Profiles, Store, Trigger, session_id};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::{Engine, FILE, Record, rpc};
use crate::{
    App, Shared, Workspace, auth, missions::v3_rpc::OpenedWorkspace, opencode::Native, settings::Kind,
    shared::panic_guard::Lock,
};

#[derive(Default)]
struct StateData {
    sessions: std::collections::HashMap<String, Value>,
    active: bool,
    fail_model: bool,
    jobs: Vec<Value>,
    agent_reads: usize,
    model_reads: usize,
    posts: Vec<(String, Value)>,
    created: Vec<Value>,
    agents: Vec<Value>,
    models: Vec<Value>,
}

struct Fake {
    directory: PathBuf,
    data: Mutex<StateData>,
}

async fn opencode(State(fake): State<Arc<Fake>>, request: Request) -> Response {
    let (method, path) = (request.method().clone(), request.uri().path().to_owned());
    let ok = |data: Value| Json(json!({ "data": data })).into_response();
    if path == "/api/config" {
        let folder = fake.directory.parent().unwrap().join("opencode");
        return Json(json!([{ "type": "directory", "path": folder }])).into_response();
    }
    if path == "/api/plugin" {
        return ok(json!([]));
    }
    if path == "/api/location" {
        return Json(json!({ "directory": fake.directory, "project": { "id": "prj", "canonical": fake.directory } }))
            .into_response();
    }
    if path == "/api/agent" {
        let mut data = fake.data.lock().unwrap();
        data.agent_reads += 1;
        return ok(json!(data.agents.clone()));
    }
    if path == "/api/model" {
        let mut data = fake.data.lock().unwrap();
        data.model_reads += 1;
        return ok(json!(data.models.clone()));
    }
    if path == "/api/session/active" {
        let active = fake.data.lock().unwrap().active;
        let map = if active {
            let mut m = serde_json::Map::new();
            for id in fake.data.lock().unwrap().sessions.keys() {
                m.insert(id.clone(), json!({}));
            }
            Value::Object(m)
        } else {
            json!({})
        };
        return ok(map);
    }
    if path == "/api/experimental/job" {
        return ok(json!(fake.data.lock().unwrap().jobs.clone()));
    }
    if (&method, path.as_str()) == (&Method::POST, "/api/session") {
        let body = axum::body::to_bytes(request.into_body(), 1024 * 1024).await.unwrap();
        let body: Value = serde_json::from_slice(&body).unwrap();
        let id = body["id"].as_str().unwrap().to_owned();
        let mut data = fake.data.lock().unwrap();
        data.created.push(body.clone());
        data.sessions.insert(
            id.clone(),
            json!({
                "id": id,
                "projectID": "prj",
                "location": { "directory": fake.directory },
                "agent": body.get("agent").cloned().unwrap_or(json!("build")),
                "model": body.get("model").cloned().unwrap_or(Value::Null),
            }),
        );
        return ok(body);
    }
    if let Some(rest) = path.strip_prefix("/api/session/") {
        let (id, tail) = rest.split_once('/').unwrap_or((rest, ""));
        if tail == "instructions/entries/missions" {
            return Status::NO_CONTENT.into_response();
        }
        if method == Method::GET && tail.is_empty() {
            let session = fake.data.lock().unwrap().sessions.get(id).cloned();
            return match session {
                Some(session) => ok(session),
                None => (Status::NOT_FOUND, Json(json!({ "_tag": "SessionNotFoundError", "sessionID": id })))
                    .into_response(),
            };
        }
        if method == Method::GET && tail == "message" {
            return ok(json!([{ "id": "msg_1", "type": "idle", "outcome": "succeeded", "time": { "created": 1 } }]));
        }
        if method == Method::GET && tail == "inbox" {
            return ok(json!([]));
        }
        if method == Method::POST && tail == "agent" {
            let body = axum::body::to_bytes(request.into_body(), 64 * 1024).await.unwrap();
            let body: Value = serde_json::from_slice(&body).unwrap();
            let mut data = fake.data.lock().unwrap();
            data.posts.push((format!("POST {path}"), body.clone()));
            if let Some(session) = data.sessions.get_mut(id) {
                session["agent"] = body["agent"].clone();
            }
            return Status::NO_CONTENT.into_response();
        }
        if method == Method::POST && tail == "model" {
            let body = axum::body::to_bytes(request.into_body(), 64 * 1024).await.unwrap();
            let body: Value = serde_json::from_slice(&body).unwrap();
            let mut data = fake.data.lock().unwrap();
            data.posts.push((format!("POST {path}"), body.clone()));
            if data.fail_model {
                return Status::SERVICE_UNAVAILABLE.into_response();
            }
            if let Some(session) = data.sessions.get_mut(id) {
                session["model"] = body["model"].clone();
            }
            return Status::NO_CONTENT.into_response();
        }
    }
    Status::NOT_IMPLEMENTED.into_response()
}

struct Env {
    app: Shared,
    fake: Arc<Fake>,
    record: Record,
    opened: OpenedWorkspace,
    engine: Engine,
    file: PathBuf,
}

async fn listen(router: Router) -> std::net::SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    address
}

impl Env {
    async fn new(name: &str) -> Self {
        let root = crate::shared::test_dir(name);
        let directory = root.join("workspace");
        std::fs::create_dir_all(&directory).unwrap();
        let fake = Arc::new(Fake {
            directory: directory.clone(),
            data: Mutex::new(StateData {
                agents: vec![
                    json!({ "id": "build", "mode": "primary", "hidden": false }),
                    json!({ "id": "plan", "mode": "primary", "hidden": false }),
                    json!({ "id": "general", "mode": "subagent", "hidden": false }),
                    json!({ "id": "ghost", "mode": "primary", "hidden": true }),
                ],
                models: vec![
                    json!({
                        "providerID": "p", "id": "m1", "enabled": true, "status": "active",
                        "variants": [{ "id": "low" }, { "id": "high" }]
                    }),
                    json!({
                        "providerID": "p", "id": "m2", "enabled": true, "status": "active",
                        "variants": [{ "id": "low" }, { "id": "high" }]
                    }),
                    json!({
                        "providerID": "p", "id": "novar", "enabled": true, "status": "active",
                        "variants": [{ "id": "low" }]
                    }),
                ],
                ..Default::default()
            }),
        });
        let address = listen(Router::new().fallback(opencode).with_state(fake.clone())).await;
        let native = Native::test_connection(address);
        let endpoint = native.endpoint().unwrap();
        let file = root.join(FILE);
        let store = Store::open(&file).unwrap();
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
        assert!(app.missions.set(record.clone()).is_ok());
        let workspace = Workspace {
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
        };
        app.inner.lock().unwrap().workspaces.push(workspace.clone());
        let dir_str = directory.to_str().unwrap().to_owned();
        let opened = OpenedWorkspace {
            workspace,
            dir: dir_str.clone(),
            project: "prj".into(),
            canonical: dir_str,
            endpoint,
            initial: String::new(),
            display: Arc::new(AtomicBool::new(true)),
        };
        let engine = Engine::new(record.clone(), CancellationToken::new());
        Self { app, fake, record, opened, engine, file }
    }

    fn set_defaults(&self, defaults: Value) {
        assert!(
            self.app
                .settings
                .patch(Kind::Config, "ui", &json!({ "settings": { "missionProfileDefaults": defaults } }))
                .is_ok()
        );
    }

    async fn rpc(&self, method: &str, input: Value) -> Result<Value, crate::Error> {
        rpc::call(&self.app, &self.record, &self.opened, &[], method, input).await
    }

    fn seed_session(&self, id: &str, agent: &str, model: Value) {
        self.fake.data.lock().unwrap().sessions.insert(
            id.into(),
            json!({
                "id": id,
                "projectID": "prj",
                "location": { "directory": self.fake.directory },
                "agent": agent,
                "model": model,
            }),
        );
    }
}

#[tokio::test]
async fn rpc_create_and_partial_update_resolve_defaults_and_preserve_omitted_fields() {
    let env = Env::new("missions-profile-rpc").await;
    env.set_defaults(json!([{
        "template": "all",
        "profiles": {
            "coordinator": { "agent": "build", "model": { "providerID": "p", "id": "m1" }, "variant": "low" },
            "roles": { "specialist": { "agent": "general", "model": { "providerID": "p", "id": "m1" }, "variant": "high" } }
        }
    }]));

    // `fromAgent: true` resolves Scenario -> Global over partial profiles.
    let created = env
        .rpc(
            "create",
            json!({
                "title": "T",
                "objective": "O",
                "template": "debug",
                "fromAgent": true,
                "profiles": { "roles": { "implementer": { "agent": "plan" } } },
                "start": false
            }),
        )
        .await
        .unwrap();
    assert_eq!(
        created["profiles"]["coordinator"],
        json!({ "agent": "build", "model": { "providerID": "p", "id": "m1", "variant": "low" } })
    );
    assert_eq!(
        created["profiles"]["roles"]["implementer"],
        json!({ "agent": "plan", "model": { "providerID": "p", "id": "m1", "variant": "high" } })
    );

    // Partial update preserves coordinator and implementer's agent while resetting variant on model switch.
    let updated = env
        .rpc(
            "update",
            json!({
                "missionID": created["id"],
                "partialProfiles": true,
                "profiles": { "roles": { "implementer": { "model": { "providerID": "p", "id": "m2" } } } }
            }),
        )
        .await
        .unwrap();
    assert_eq!(updated["profiles"]["coordinator"], created["profiles"]["coordinator"]);
    assert_eq!(
        updated["profiles"]["roles"]["implementer"],
        json!({ "agent": "plan", "model": { "providerID": "p", "id": "m2" } })
    );

    // Legacy explicit `profiles` without `fromAgent` or `profileChoices` keeps `profileChoices` absent.
    let legacy = env
        .rpc(
            "create",
            json!({
                "title": "Legacy",
                "objective": "O",
                "profiles": { "coordinator": { "agent": "plan" } },
                "start": false
            }),
        )
        .await
        .unwrap();
    assert!(legacy.get("profileChoices").is_none());
    assert_eq!(legacy["profiles"]["coordinator"], json!({ "agent": "plan" }));
}

#[tokio::test]
async fn saving_profile_choices_syncs_dedicated_session_only_at_rest_and_checks_staleness() {
    let mut env = Env::new("missions-profile-sync").await;
    env.set_defaults(json!([{
        "template": "all",
        "profiles": {
            "coordinator": { "agent": "build", "model": { "providerID": "p", "id": "m1" }, "variant": "low" }
        }
    }]));
    let created = env
        .rpc("create", json!({ "title": "M", "objective": "O", "profileChoices": {}, "start": true }))
        .await
        .unwrap();
    let id = created["id"].as_str().unwrap().to_owned();
    let pass = env.record.lock().unwrap().current_pass(&id).unwrap().unwrap().id;
    let session = session_id(&pass);
    env.record.lock().unwrap().give_session(&pass, &session).unwrap();
    env.seed_session(&session, "build", json!({ "providerID": "p", "id": "m1", "variant": "low" }));

    // Update Global defaults; re-saving unchanged `profileChoices` updates profiles and queues sync.
    env.set_defaults(json!([{
        "template": "all",
        "profiles": {
            "coordinator": { "agent": "plan", "model": { "providerID": "p", "id": "m2" }, "variant": "high" }
        }
    }]));
    let stale_defaults = env
        .rpc(
            "update",
            json!({
                "missionID": id,
                "profileChoices": {},
                "expectedResolvedCoordinator": { "agent": "build", "model": { "providerID": "p", "id": "m1", "variant": "low" } }
            }),
        )
        .await
        .unwrap_err();
    assert_eq!((stale_defaults.0, stale_defaults.1.0["code"].as_str()), (Status::CONFLICT, Some("profiles-stale")));

    let stale_session = env
        .rpc(
            "update",
            json!({
                "missionID": id,
                "profileChoices": {},
                "expectedCoordinator": { "agent": "build", "model": { "providerID": "p", "id": "m_other" } },
                "expectedResolvedCoordinator": { "agent": "plan", "model": { "providerID": "p", "id": "m2", "variant": "high" } }
            }),
        )
        .await
        .unwrap_err();
    assert_eq!(
        (stale_session.0, stale_session.1.0["code"].as_str()),
        (Status::CONFLICT, Some("session-selection-stale"))
    );

    let saved = env
        .rpc(
            "update",
            json!({
                "missionID": id,
                "profileChoices": {},
                "expectedCoordinator": { "agent": "build", "model": { "providerID": "p", "id": "m1", "variant": "low" } },
                "expectedResolvedCoordinator": { "agent": "plan", "model": { "providerID": "p", "id": "m2", "variant": "high" } }
            }),
        )
        .await
        .unwrap();
    assert_eq!(saved["coordinatorDedicated"], json!(true));
    assert_eq!(saved["coordinatorSyncPending"], json!(true));

    // Mid-turn: engine must wait until the session is at rest.
    env.fake.data.lock().unwrap().active = true;
    env.engine.sync_coordinators(&env.app, &env.opened.endpoint).await;
    assert!(env.fake.data.lock().unwrap().posts.is_empty());

    // At rest: posts agent then model, never null/empty, and clears pending sync.
    env.fake.data.lock().unwrap().active = false;
    env.engine.sync_coordinators(&env.app, &env.opened.endpoint).await;
    let posts = env.fake.data.lock().unwrap().posts.clone();
    assert_eq!(posts.len(), 2, "{posts:?}");
    assert_eq!(posts[0], (format!("POST /api/session/{session}/agent"), json!({ "agent": "plan" })));
    assert_eq!(
        posts[1],
        (
            format!("POST /api/session/{session}/model"),
            json!({ "model": { "providerID": "p", "id": "m2", "variant": "high" } })
        )
    );
    assert!(env.record.lock().unwrap().coordinator_sync(&id).unwrap().is_none());

    // Inverse: pre-existing session never queues a coordinator sync.
    env.seed_session("ses_user", "build", json!({ "providerID": "p", "id": "m1" }));
    let reused = env
        .rpc(
            "create",
            json!({ "title": "Reused", "objective": "O", "sessionID": "ses_user", "profileChoices": {}, "start": false }),
        )
        .await
        .unwrap();
    let reused_id = reused["id"].as_str().unwrap();
    assert_eq!(reused["coordinatorDedicated"], json!(false));
    let reused_saved = env.rpc("update", json!({ "missionID": reused_id, "profileChoices": {} })).await.unwrap();
    assert_eq!(reused_saved["coordinatorSyncPending"], json!(false));
    assert_eq!(env.fake.data.lock().unwrap().posts.len(), 2);
}

#[tokio::test]
async fn partial_sync_failure_persists_across_restart_and_retries_only_missing_post() {
    let mut env = Env::new("missions-profile-partial").await;
    env.set_defaults(json!([{
        "template": "all",
        "profiles": {
            "coordinator": { "agent": "plan", "model": { "providerID": "p", "id": "m2" }, "variant": "high" }
        }
    }]));
    let created = env
        .rpc("create", json!({ "title": "M", "objective": "O", "profileChoices": {}, "start": true }))
        .await
        .unwrap();
    let id = created["id"].as_str().unwrap().to_owned();
    let pass = env.record.lock().unwrap().current_pass(&id).unwrap().unwrap().id;
    let session = session_id(&pass);
    env.record.lock().unwrap().give_session(&pass, &session).unwrap();
    env.seed_session(&session, "build", json!({ "providerID": "p", "id": "m1", "variant": "low" }));
    env.rpc("update", json!({ "missionID": id, "profileChoices": {} })).await.unwrap();

    env.fake.data.lock().unwrap().fail_model = true;
    env.engine.sync_coordinators(&env.app, &env.opened.endpoint).await;
    assert_eq!(env.fake.data.lock().unwrap().posts.len(), 2);
    assert!(env.record.lock().unwrap().coordinator_sync(&id).unwrap().is_some());

    // Restart with a reopened store: agent already matches `plan`, so only `/model` is retried.
    let reopened = Arc::new(Lock::new(Store::open(&env.file).unwrap()));
    env.engine = Engine::new(reopened.clone(), CancellationToken::new());
    env.fake.data.lock().unwrap().fail_model = false;
    env.engine.sync_coordinators(&env.app, &env.opened.endpoint).await;
    let posts = env.fake.data.lock().unwrap().posts.clone();
    assert_eq!(posts.len(), 3, "{posts:?}");
    assert_eq!(posts[2].0, format!("POST /api/session/{session}/model"));
    assert!(reopened.lock().unwrap().coordinator_sync(&id).unwrap().is_none());
}

#[tokio::test]
async fn catalog_validation_strips_unavailable_variant_on_open_and_sync() {
    let mut env = Env::new("missions-profile-variant").await;
    let model = Model { provider: "p".into(), id: "novar".into(), variant: Some("xhigh".into()) };
    let new = NewMission {
        title: "Var".into(),
        objective: "O".into(),
        playbook: "custom".into(),
        directory: env.opened.dir.clone(),
        profiles: Profiles {
            coordinator: Execution { agent: Some("build".into()), model: Some(model) },
            ..Default::default()
        },
        ..Default::default()
    };
    let mission = env.record.lock().unwrap().create(&new, 1).unwrap().id;
    env.record.lock().unwrap().open_pass(&mission, &Trigger { kind: "manual".into(), cause: None }, 2).unwrap();
    let run = env.record.lock().unwrap().running().unwrap().remove(0);
    let session = env.engine.open_conversation(&env.app, &env.opened.endpoint, &run).await.unwrap();
    let created_body = env.fake.data.lock().unwrap().created[0].clone();
    assert_eq!(created_body["model"], json!({ "providerID": "p", "id": "novar" }));
    assert!(created_body["model"].get("variant").is_none());

    // Queue a sync carrying the same unavailable variant: POST /model omits `variant`.
    env.seed_session(&session, "build", json!({ "providerID": "p", "id": "m1", "variant": "low" }));
    env.record
        .lock()
        .unwrap()
        .edit(&mission, None, &codenomad_missions::Edit { sync_coordinator: Some(true), ..Default::default() }, 3)
        .unwrap();
    env.engine.sync_coordinators(&env.app, &env.opened.endpoint).await;
    let posts = env.fake.data.lock().unwrap().posts.clone();
    assert_eq!(posts.len(), 1, "{posts:?}");
    assert_eq!(
        posts[0],
        (format!("POST /api/session/{session}/model"), json!({ "model": { "providerID": "p", "id": "novar" } }))
    );
}

#[tokio::test]
async fn renaming_from_an_older_form_preserves_inheritance_and_pending_sync() {
    let env = Env::new("missions-profile-rename").await;
    let mission = env.rpc("create", json!({ "title": "M", "objective": "O", "start": true })).await.unwrap();
    let id = mission["id"].as_str().unwrap();
    {
        let mut store = env.record.lock().unwrap();
        let pass = store.current_pass(id).unwrap().unwrap().id;
        store.give_session(&pass, &session_id(&pass)).unwrap();
    }
    let address = listen(crate::missions::routes().with_state(env.app.clone())).await;
    let base = format!("http://{address}/api/workspaces/{}/missions", env.opened.workspace.id);
    let client = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(5)).build().unwrap();
    let profiles = json!({ "coordinator": { "agent": "plan" } });
    let rule = json!({ "name": "D", "kind": "mission", "trigger": { "type": "cron", "cron": "0 4 * * *" } });
    let edit = json!({ "title": "Renamed", "template": "custom", "profiles": profiles });
    let replace = json!({ "profiles": profiles, "profileChoices": null });
    for (request, keep) in [
        (client.patch(format!("{base}/{id}")).json(&edit), true),
        (client.put(format!("{base}/calendars/{id}")).json(&json!({ "configuration": edit })), true),
        (client.put(format!("{base}/calendars/{id}")).json(&json!({ "configuration": replace })), false),
        (client.patch(format!("{base}/{id}")).json(&replace), false),
        (client.patch(format!("{base}/v3/{id}")).json(&edit), false),
        (client.patch(format!("{base}/{id}")).json(&json!({ "profiles": { "coordinator": {} } })), false),
        (client.patch(format!("{base}/{id}")).json(&json!({ "profiles": profiles, "template": "debug" })), false),
    ] {
        env.rpc("update", json!({ "missionID": id, "profileChoices": profiles, "schedules": [rule] })).await.unwrap();
        let before = env.record.lock().unwrap().profile_choices(id).unwrap().unwrap();
        assert!(env.record.lock().unwrap().coordinator_sync(id).unwrap().is_some());
        let response = request.send().await.unwrap();
        assert_eq!(response.status(), Status::OK, "{}", response.text().await.unwrap());
        let store = env.record.lock().unwrap();
        assert_eq!(store.profile_choices(id).unwrap(), keep.then_some(before));
        assert_eq!(store.coordinator_sync(id).unwrap().is_some(), keep);
    }
}

#[tokio::test]
async fn sync_clears_on_shared_attach_and_legacy_replace_checks_jobs_agents_and_projection() {
    let mut env = Env::new("missions-profile-edge").await;
    env.set_defaults(json!([{
        "template": "all",
        "profiles": {
            "coordinator": { "agent": "build", "model": { "providerID": "p", "id": "m1" }, "variant": "low" }
        }
    }]));
    let created = env
        .rpc("create", json!({ "title": "M1", "objective": "O", "profileChoices": {}, "start": true }))
        .await
        .unwrap();
    let id = created["id"].as_str().unwrap().to_owned();
    let pass = env.record.lock().unwrap().current_pass(&id).unwrap().unwrap().id;
    let session = session_id(&pass);
    {
        let mut store = env.record.lock().unwrap();
        store.give_session(&pass, &session).unwrap();
        let turn = store.prepare_opening(&pass, &session, "msg_1", 1000).unwrap();
        store.confirm_turn(&turn.message, 1001).unwrap();
    }
    env.seed_session(&session, "build", json!({ "providerID": "p", "id": "m1", "variant": "low" }));

    // Projection keeps the new fields beside `profiles`, never inside `profiles`.
    env.set_defaults(json!([{
        "template": "all",
        "profiles": {
            "coordinator": { "agent": "plan", "model": { "providerID": "p", "id": "m2" }, "variant": "high" }
        }
    }]));
    env.rpc("update", json!({ "missionID": id, "profileChoices": {} })).await.unwrap();
    let mapped = crate::missions::v3_reads::map(
        State(env.app.clone()),
        axum::extract::Path((env.opened.workspace.id.to_string(), id.clone())),
    )
    .await
    .unwrap()
    .0;
    let view = &mapped["mission"];
    assert!(view["profiles"].get("profileChoices").is_none());
    assert!(view["profiles"].get("coordinatorDedicated").is_none());
    assert!(view["profiles"].get("coordinatorSyncPending").is_none());
    assert!(view.get("profileChoices").is_some());
    assert_eq!(view["coordinatorDedicated"], json!(true));
    assert_eq!(view["coordinatorSyncPending"], json!(true));

    // Attaching a second Mission clears pending sync without posting.
    let shared = env
        .rpc("create", json!({ "title": "M2", "objective": "O", "sessionID": session, "start": false }))
        .await
        .unwrap();
    env.engine.sync_coordinators(&env.app, &env.opened.endpoint).await;
    assert!(env.fake.data.lock().unwrap().posts.is_empty());
    assert!(env.record.lock().unwrap().coordinator_sync(&id).unwrap().is_none());
    env.record.lock().unwrap().remove(shared["id"].as_str().unwrap(), 2).unwrap();

    // Role-only partial update keeps pending coordinator sync queued.
    env.rpc("update", json!({ "missionID": id, "profileChoices": {} })).await.unwrap();
    assert!(env.record.lock().unwrap().coordinator_sync(&id).unwrap().is_some());
    env.rpc(
        "update",
        json!({
            "missionID": id,
            "partialProfiles": true,
            "profiles": { "roles": { "specialist": { "agent": "general" } } }
        }),
    )
    .await
    .unwrap();
    assert!(env.record.lock().unwrap().coordinator_sync(&id).unwrap().is_some());

    // Legacy full `profiles` replace clears any stale queued sync.
    env.rpc(
        "update",
        json!({
            "missionID": id,
            "profiles": { "coordinator": { "agent": "plan", "model": { "providerID": "p", "id": "m2" } } }
        }),
    )
    .await
    .unwrap();
    assert!(env.record.lock().unwrap().coordinator_sync(&id).unwrap().is_none());

    // Shell job started at/after `opened` blocks sync; job started before `opened` is ignored.
    env.rpc("update", json!({ "missionID": id, "profileChoices": {} })).await.unwrap();
    env.fake.data.lock().unwrap().jobs =
        vec![json!({ "kind": "shell", "status": "running", "time": { "started": 1000 } })];
    env.engine.sync_coordinators(&env.app, &env.opened.endpoint).await;
    assert!(env.fake.data.lock().unwrap().posts.is_empty());
    env.fake.data.lock().unwrap().jobs =
        vec![json!({ "kind": "shell", "status": "running", "time": { "started": 999 } })];
    env.engine.sync_coordinators(&env.app, &env.opened.endpoint).await;
    assert_eq!(env.fake.data.lock().unwrap().posts.len(), 2);
    assert!(env.record.lock().unwrap().coordinator_sync(&id).unwrap().is_none());
    env.fake.data.lock().unwrap().jobs.clear();

    // Subagent and hidden agents are rejected; `sync_coordinator_for` short-circuits while held.
    for (name, bad_agent) in [("sub", "general"), ("hidden", "ghost")] {
        let m = env
            .rpc("create", json!({ "title": name, "objective": "O", "profileChoices": {}, "start": true }))
            .await
            .unwrap();
        let mid = m["id"].as_str().unwrap().to_owned();
        let mpass = env.record.lock().unwrap().current_pass(&mid).unwrap().unwrap().id;
        let mses = session_id(&mpass);
        env.record.lock().unwrap().give_session(&mpass, &mses).unwrap();
        env.seed_session(&mses, "build", json!({ "providerID": "p", "id": "m1" }));
        env.record
            .lock()
            .unwrap()
            .edit(
                &mid,
                None,
                &codenomad_missions::Edit {
                    profiles: Some(Profiles {
                        coordinator: Execution { agent: Some(bad_agent.into()), model: None },
                        ..Default::default()
                    }),
                    sync_coordinator: Some(true),
                    ..Default::default()
                },
                3,
            )
            .unwrap();
        let posts_before = env.fake.data.lock().unwrap().posts.len();
        env.engine.sync_coordinators(&env.app, &env.opened.endpoint).await;
        assert_eq!(env.fake.data.lock().unwrap().posts.len(), posts_before);
        let reads_before = env.fake.data.lock().unwrap().agent_reads;
        assert!(!env.engine.sync_coordinator_for(&env.app, &env.opened.endpoint, &mid, None).await.unwrap());
        assert_eq!(env.fake.data.lock().unwrap().agent_reads, reads_before);

        // Fixing the coordinator bumps `generation`, so `sync_coordinator_for` retries immediately without waiting.
        env.record
            .lock()
            .unwrap()
            .edit(
                &mid,
                None,
                &codenomad_missions::Edit {
                    profiles: Some(Profiles {
                        coordinator: Execution { agent: Some("plan".into()), model: None },
                        ..Default::default()
                    }),
                    sync_coordinator: Some(true),
                    ..Default::default()
                },
                4,
            )
            .unwrap();
        assert!(env.engine.sync_coordinator_for(&env.app, &env.opened.endpoint, &mid, None).await.unwrap());
        assert!(env.record.lock().unwrap().coordinator_sync(&mid).unwrap().is_none());
    }

    // Matching live agent and model skips `/api/model` even if that model is absent from the catalog.
    let kept = env
        .rpc("create", json!({ "title": "Kept", "objective": "O", "profileChoices": {}, "start": true }))
        .await
        .unwrap();
    let kid = kept["id"].as_str().unwrap().to_owned();
    let kpass = env.record.lock().unwrap().current_pass(&kid).unwrap().unwrap().id;
    let kses = session_id(&kpass);
    env.record.lock().unwrap().give_session(&kpass, &kses).unwrap();
    let deprecated = json!({ "providerID": "p", "id": "deprecated" });
    env.seed_session(&kses, "plan", deprecated);
    env.record
        .lock()
        .unwrap()
        .edit(
            &kid,
            None,
            &codenomad_missions::Edit {
                profiles: Some(Profiles {
                    coordinator: Execution {
                        agent: Some("plan".into()),
                        model: Some(Model { provider: "p".into(), id: "deprecated".into(), variant: None }),
                    },
                    ..Default::default()
                }),
                sync_coordinator: Some(true),
                ..Default::default()
            },
            4,
        )
        .unwrap();
    let model_reads_before = env.fake.data.lock().unwrap().model_reads;
    let posts_before = env.fake.data.lock().unwrap().posts.len();
    env.engine.sync_coordinators(&env.app, &env.opened.endpoint).await;
    assert_eq!(env.fake.data.lock().unwrap().model_reads, model_reads_before);
    assert_eq!(env.fake.data.lock().unwrap().posts.len(), posts_before);
    assert!(env.record.lock().unwrap().coordinator_sync(&kid).unwrap().is_none());
}
