use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    Json, Router,
    body::Body,
    extract::{Path as AxumPath, Query, Request},
    http::{HeaderMap, Method, StatusCode as Status},
    routing::{get, post, put},
};
use hyper::service::Service as _;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::{
    bridge, delivery::send_guarded, model::DeliveryStatus, routes as direct_routes, store::ReplyInput,
    submit_user_reply,
};
use crate::{
    App, Shared,
    auth::{self, Principal},
    opencode::Native,
    worktrees::fence,
};

#[derive(Default)]
struct FakeState {
    session_dirs: Mutex<HashMap<String, String>>,
    prompts: Mutex<Vec<(String, Option<String>, Value)>>,
    synthetics: Mutex<Vec<(String, Option<String>, Value)>>,
    env_puts: Mutex<Vec<String>>,
    env_put_gate: Mutex<Option<(tokio::sync::oneshot::Sender<()>, tokio::sync::oneshot::Receiver<()>)>>,
    prompt_gate: Mutex<Option<(tokio::sync::oneshot::Sender<()>, tokio::sync::oneshot::Receiver<()>)>>,
}

struct Harness {
    app: Shared,
    fake: Arc<FakeState>,
    root: PathBuf,
    server: tokio::task::JoinHandle<()>,
}

impl Drop for Harness {
    fn drop(&mut self) {
        self.server.abort();
    }
}

async fn setup(name: &str, unrestricted: bool) -> Harness {
    let root = dunce::canonicalize(crate::shared::test_dir(name)).unwrap();
    let fake = Arc::new(FakeState::default());

    let fs_loc = fake.clone();
    let fs_sess = fake.clone();
    let fs_env = fake.clone();
    let fs_prompt = fake.clone();
    let fs_synth = fake.clone();
    let router = Router::new()
        .route(
            "/api/location",
            get(move |Query(q): Query<HashMap<String, String>>| {
                let _ = &fs_loc;
                async move {
                    let dir = q.get("location[directory]").cloned().unwrap_or_default();
                    Json(json!({ "data": { "directory": dir } }))
                }
            }),
        )
        .route(
            "/api/session/{id}",
            get(move |AxumPath(id): AxumPath<String>| {
                let fs_sess = fs_sess.clone();
                async move {
                    let dir = fs_sess.session_dirs.lock().unwrap().get(&id).cloned();
                    match dir {
                        Some(dir) => (
                            Status::OK,
                            Json(json!({
                                "data": {
                                    "id": id,
                                    "time": { "created": 1_700_000_000_000u64 },
                                    "location": { "directory": dir },
                                }
                            })),
                        ),
                        None => (Status::NOT_FOUND, Json(json!({ "_tag": "SessionNotFoundError", "sessionID": id }))),
                    }
                }
            }),
        )
        .route(
            "/api/session/{id}/environment",
            put(move |AxumPath(id): AxumPath<String>, Json(_body): Json<Value>| {
                let fs_env = fs_env.clone();
                async move {
                    fs_env.env_puts.lock().unwrap().push(id);
                    let gate = fs_env.env_put_gate.lock().unwrap().take();
                    if let Some((entered, release)) = gate {
                        let _ = entered.send(());
                        let _ = release.await;
                    }
                    (Status::OK, Json(json!({ "ok": true })))
                }
            }),
        )
        .route(
            "/api/session/{id}/message/{mid}",
            get(move |AxumPath((id, mid)): AxumPath<(String, String)>| async move {
                (Status::NOT_FOUND, Json(json!({ "_tag": "MessageNotFoundError", "sessionID": id, "messageID": mid })))
            }),
        )
        .route(
            "/api/session/{id}/prompt",
            post(move |AxumPath(id): AxumPath<String>, headers: HeaderMap, Json(body): Json<Value>| {
                let fs_prompt = fs_prompt.clone();
                async move {
                    let gate = fs_prompt.prompt_gate.lock().unwrap().take();
                    if let Some((entered, release)) = gate {
                        let _ = entered.send(());
                        let _ = release.await;
                    }
                    let dir = headers
                        .get("x-opencode-directory")
                        .and_then(|v| v.to_str().ok())
                        .and_then(|v| percent_encoding::percent_decode_str(v).decode_utf8().ok())
                        .map(|s| s.into_owned());
                    fs_prompt.prompts.lock().unwrap().push((id, dir, body.clone()));
                    (Status::OK, Json(json!({ "data": { "id": body["id"] } })))
                }
            }),
        )
        .route(
            "/api/session/{id}/synthetic",
            post(move |AxumPath(id): AxumPath<String>, headers: HeaderMap, Json(body): Json<Value>| {
                let fs_synth = fs_synth.clone();
                async move {
                    let dir = headers
                        .get("x-opencode-directory")
                        .and_then(|v| v.to_str().ok())
                        .and_then(|v| percent_encoding::percent_decode_str(v).decode_utf8().ok())
                        .map(|s| s.into_owned());
                    fs_synth.synthetics.lock().unwrap().push((id, dir, body.clone()));
                    (Status::OK, Json(json!({ "data": { "id": body["id"] } })))
                }
            }),
        );

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let native = Native::test_connection(listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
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
        unrestricted,
        settings,
        Value::Null,
        native,
        Default::default(),
        None,
        crate::files::watch::Watches::new(tokio::sync::mpsc::channel(1).0),
    ));
    Harness { app, fake, root, server }
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git").args(args).current_dir(dir).output().unwrap();
    assert!(out.status.success(), "git {args:?} failed: {}", String::from_utf8_lossy(&out.stderr));
}

fn init_repo_with_worktree(base: &Path) -> (PathBuf, PathBuf, PathBuf, PathBuf) {
    let main = base.join("repo");
    fs::create_dir_all(&main).unwrap();
    git(&main, &["init", "-q"]);
    git(
        &main,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=t@e",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "init",
        ],
    );
    let sub = main.join("packages").join("app");
    fs::create_dir_all(&sub).unwrap();
    let wt = main.join(".codenomad").join("worktrees").join("wt1");
    fs::create_dir_all(wt.parent().unwrap()).unwrap();
    git(&main, &["worktree", "add", "-q", "-b", "wt1", wt.to_str().unwrap()]);
    let wt_sub = wt.join("nested");
    fs::create_dir_all(&wt_sub).unwrap();
    (
        dunce::canonicalize(&main).unwrap(),
        dunce::canonicalize(&wt).unwrap(),
        dunce::canonicalize(&sub).unwrap(),
        dunce::canonicalize(&wt_sub).unwrap(),
    )
}

async fn call_workspace_route(app: &Shared, method: Method, uri: &str, body: Option<Value>) -> (Status, Value) {
    let router = crate::workspaces::routes().merge(direct_routes()).with_state(app.clone());
    let mut builder = Request::builder().method(method).uri(uri);
    let payload = if let Some(b) = body {
        builder = builder.header("content-type", "application/json");
        Body::from(b.to_string())
    } else {
        Body::empty()
    };
    let mut req = builder.body(payload).unwrap();
    req.extensions_mut().insert(Principal(CancellationToken::new()));
    let resp = hyper_util::service::TowerToHyperService::new(router).call(req).await.unwrap();
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

async fn call_automation(app: &Shared, body: Value) -> (Status, Value) {
    let req = Request::post(crate::automation::PATH)
        .header("content-type", "application/json")
        .header("x-codenomad-automation-token", app.bridge_token.as_ref().unwrap())
        .body(Body::from(body.to_string()))
        .unwrap();
    let resp = crate::automation::handle(axum::extract::State(app.clone()), req).await;
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

#[tokio::test]
async fn closed_windows_delivery_works_for_main_worktree_and_subfolders_without_creating_workspaces() {
    let _git = crate::git::test_git_serial().await;
    let h = setup("direct-closed-git", false).await;
    let (main, wt, sub, wt_sub) = init_repo_with_worktree(&h.root);
    let principal = Principal(CancellationToken::new());

    for (sid, dir) in [("ses_main", &main), ("ses_wt", &wt), ("ses_sub", &sub), ("ses_wt_sub", &wt_sub)] {
        h.fake.session_dirs.lock().unwrap().insert(sid.into(), dir.to_string_lossy().into_owned());
    }

    assert!(h.app.inner.lock().unwrap().workspaces.is_empty());

    for (sid, expected_dir) in [("ses_main", &main), ("ses_wt", &wt), ("ses_sub", &sub), ("ses_wt_sub", &wt_sub)] {
        // Automation probe + agent publish must succeed with no project open.
        let (probe_status, probe_body) =
            call_automation(&h.app, json!({ "mode": "direct-probe", "sessionID": sid })).await;
        assert_eq!(probe_status, Status::OK, "direct-probe for {sid}: {probe_body}");
        assert_eq!(probe_body["result"]["available"], true);

        let published =
            bridge(&h.app, "direct-publish", sid, Some(json!({ "title": sid, "kind": "question", "text": "Ready?" })))
                .await
                .unwrap_or_else(|e| panic!("direct-publish failed for {sid}: {e:?}"))
                .0;
        let tid = published["result"]["thread"]["id"].as_str().unwrap().to_owned();

        let outcome = submit_user_reply(
            &h.app,
            &principal,
            ReplyInput {
                thread_id: tid,
                text: format!("Reply to {sid}"),
                in_reply_to: None,
                choice_id: None,
                source_ref: None,
                client_message_id: format!("cid-{sid}"),
                device_id: Some("telegram:12345".into()),
            },
        )
        .await
        .unwrap();
        assert_eq!(
            outcome.message.delivery.as_ref().map(|d| d.status),
            Some(DeliveryStatus::Delivered),
            "delivery failed for {sid}: {:?}",
            outcome.message.delivery
        );
        let last = h.fake.prompts.lock().unwrap().last().cloned().unwrap();
        assert_eq!(last.0, sid);
        assert_eq!(last.1.as_deref(), Some(expected_dir.to_string_lossy().as_ref()));
    }

    // Missions engine `send_guarded` also works with no project open.
    let endpoint = h.app.native.endpoint().unwrap();
    send_guarded(
        &h.app,
        &endpoint,
        &principal,
        "ses_wt",
        Method::POST,
        "synthetic",
        &json!({ "id": "m1", "text": "go" }),
        || Ok(()),
    )
    .await
    .expect("send_guarded must succeed with no project open");
    assert_eq!(h.fake.synthetics.lock().unwrap().len(), 1);

    // Worktree deletion root reservation on nested `wt` blocks `ses_wt` and `ses_wt_sub`,
    // without blocking the main checkout; `fence::block` on `wt` also blocks `ses_wt`/`ses_wt_sub`.
    let wt_key = fence::identity(&wt);
    {
        let _deleting = fence::reserve_deletion_root(&wt_key).unwrap();
        assert!(
            send_guarded(
                &h.app,
                &endpoint,
                &principal,
                "ses_wt",
                Method::POST,
                "synthetic",
                &json!({ "id": "m2", "text": "blocked" }),
                || Ok(())
            )
            .await
            .is_err(),
            "reserving linked worktree deletion must block delivery to session in that worktree"
        );
        assert!(
            send_guarded(
                &h.app,
                &endpoint,
                &principal,
                "ses_wt_sub",
                Method::POST,
                "synthetic",
                &json!({ "id": "m3", "text": "blocked" }),
                || Ok(())
            )
            .await
            .is_err(),
            "reserving linked worktree deletion must block delivery to session in its subfolder"
        );
        send_guarded(
            &h.app,
            &endpoint,
            &principal,
            "ses_main",
            Method::POST,
            "synthetic",
            &json!({ "id": "m4", "text": "allowed" }),
            || Ok(()),
        )
        .await
        .expect("reserving nested linked worktree deletion must not block main checkout");
    }
    {
        let _wt_block = fence::block(std::slice::from_ref(&wt_key)).await.unwrap();
        assert!(
            send_guarded(
                &h.app,
                &endpoint,
                &principal,
                "ses_wt",
                Method::POST,
                "synthetic",
                &json!({ "id": "m5", "text": "blocked" }),
                || Ok(())
            )
            .await
            .is_err(),
            "active worktree deletion fence must block delivery to session in that worktree"
        );
        assert!(
            send_guarded(
                &h.app,
                &endpoint,
                &principal,
                "ses_wt_sub",
                Method::POST,
                "synthetic",
                &json!({ "id": "m6", "text": "blocked" }),
                || Ok(())
            )
            .await
            .is_err(),
            "active worktree deletion fence must block delivery to session in its subfolder"
        );
    }

    // Memory and quota probes also succeed with no project open.
    for mode in ["memory-probe", "quota-probe"] {
        let (st, body) = call_automation(&h.app, json!({ "mode": mode, "sessionID": "ses_wt" })).await;
        assert_eq!(st, Status::OK, "{mode}: {body}");
        assert_eq!(body["result"]["available"], true);
        assert_eq!(body["result"]["open"], false);
    }

    // No workspace record was implicitly registered.
    assert!(h.app.inner.lock().unwrap().workspaces.is_empty());
    let _ = fs::remove_dir_all(&h.root);
}

#[tokio::test]
async fn closed_windows_rejects_deleted_folder_and_out_of_scope_session_in_restricted_mode() {
    let h = setup("direct-closed-bounds", false).await;
    let principal = Principal(CancellationToken::new());
    let in_scope = h.root.join("project");
    fs::create_dir_all(&in_scope).unwrap();
    let outside = dunce::canonicalize(crate::shared::test_dir("direct-closed-outside")).unwrap();
    assert!(!crate::fs_util::paths::under(&h.app.scope, &outside));

    h.fake.session_dirs.lock().unwrap().insert("ses_ok".into(), in_scope.to_string_lossy().into_owned());
    h.fake.session_dirs.lock().unwrap().insert("ses_outside".into(), outside.to_string_lossy().into_owned());

    // Create a thread while `in_scope` exists, then delete `in_scope`.
    let published = bridge(
        &h.app,
        "direct-publish",
        "ses_ok",
        Some(json!({ "title": "Vanishing", "kind": "question", "text": "Here?" })),
    )
    .await
    .unwrap()
    .0;
    let tid = published["result"]["thread"]["id"].as_str().unwrap().to_owned();
    fs::remove_dir_all(&in_scope).unwrap();

    let outcome = submit_user_reply(
        &h.app,
        &principal,
        ReplyInput {
            thread_id: tid,
            text: "Should fail because folder is gone".into(),
            in_reply_to: None,
            choice_id: None,
            source_ref: None,
            client_message_id: "cid-gone".into(),
            device_id: Some("telegram:1".into()),
        },
    )
    .await
    .unwrap();
    assert_eq!(outcome.message.delivery.as_ref().map(|d| d.status), Some(DeliveryStatus::Failed));
    assert!(h.fake.env_puts.lock().unwrap().is_empty());
    assert!(h.fake.prompts.lock().unwrap().is_empty());

    // Session outside authorized root in restricted mode must be refused on probe, publish, and send_guarded.
    let (probe_status, probe_body) =
        call_automation(&h.app, json!({ "mode": "direct-probe", "sessionID": "ses_outside" })).await;
    assert_eq!(probe_status, Status::NOT_FOUND);
    assert_eq!(probe_body["owned"], false);
    assert!(bridge(&h.app, "direct-publish", "ses_outside", Some(json!({ "text": "nope" }))).await.is_err());
    let endpoint = h.app.native.endpoint().unwrap();
    assert!(
        send_guarded(
            &h.app,
            &endpoint,
            &principal,
            "ses_outside",
            Method::POST,
            "synthetic",
            &json!({ "id": "m", "text": "x" }),
            || Ok(())
        )
        .await
        .is_err()
    );
    assert!(h.fake.prompts.lock().unwrap().is_empty());
    assert!(h.fake.synthetics.lock().unwrap().is_empty());

    let _ = fs::remove_dir_all(&h.root);
    let _ = fs::remove_dir_all(&outside);
}

#[tokio::test]
async fn project_opening_or_closing_mid_delivery_succeeds_once_and_reopen_leaves_one_project() {
    let h = setup("direct-midflight-ws", false).await;
    let principal = Principal(CancellationToken::new());
    let project = dunce::canonicalize({
        let p = h.root.join("proj");
        fs::create_dir_all(&p).unwrap();
        p
    })
    .unwrap();
    h.fake.session_dirs.lock().unwrap().insert("ses_mid".into(), project.to_string_lossy().into_owned());

    // 1. Open project via POST /api/workspaces.
    let (st, ws_body) = call_workspace_route(
        &h.app,
        Method::POST,
        "/api/workspaces",
        Some(json!({ "path": project.to_string_lossy() })),
    )
    .await;
    assert_eq!(st, Status::CREATED);
    let ws_id = ws_body["id"].as_str().unwrap().to_owned();
    assert_eq!(h.app.inner.lock().unwrap().workspaces.len(), 1);

    let published =
        bridge(&h.app, "direct-publish", "ses_mid", Some(json!({ "title": "Mid", "kind": "question", "text": "Go?" })))
            .await
            .unwrap()
            .0;
    let tid = published["result"]["thread"]["id"].as_str().unwrap().to_owned();

    // 2. Close project in the middle of delivery (paused inside PUT /environment).
    let (env_in_tx, env_in_rx) = tokio::sync::oneshot::channel();
    let (env_rel_tx, env_rel_rx) = tokio::sync::oneshot::channel();
    *h.fake.env_put_gate.lock().unwrap() = Some((env_in_tx, env_rel_rx));

    let app_t = h.app.clone();
    let p_t = principal.clone();
    let tid_t = tid.clone();
    let task_close = tokio::spawn(async move {
        submit_user_reply(
            &app_t,
            &p_t,
            ReplyInput {
                thread_id: tid_t,
                text: "While closing".into(),
                in_reply_to: None,
                choice_id: None,
                source_ref: None,
                client_message_id: "cid-mid-close".into(),
                device_id: Some("telegram:1".into()),
            },
        )
        .await
    });
    tokio::time::timeout(Duration::from_secs(5), env_in_rx).await.unwrap().unwrap();
    let (del_st, _) = call_workspace_route(&h.app, Method::DELETE, &format!("/api/workspaces/{ws_id}"), None).await;
    assert_eq!(del_st, Status::NO_CONTENT);
    assert!(h.app.inner.lock().unwrap().workspaces.is_empty());
    env_rel_tx.send(()).unwrap();

    let out_close = tokio::time::timeout(Duration::from_secs(5), task_close).await.unwrap().unwrap().unwrap();
    assert_eq!(out_close.message.delivery.as_ref().map(|d| d.status), Some(DeliveryStatus::Delivered));
    assert_eq!(h.fake.prompts.lock().unwrap().len(), 1);
    assert!(h.app.inner.lock().unwrap().workspaces.is_empty());

    // 3. Open project in the middle of a second delivery (starting with 0 open projects).
    let (env_in_tx2, env_in_rx2) = tokio::sync::oneshot::channel();
    let (env_rel_tx2, env_rel_rx2) = tokio::sync::oneshot::channel();
    *h.fake.env_put_gate.lock().unwrap() = Some((env_in_tx2, env_rel_rx2));

    let app_t2 = h.app.clone();
    let p_t2 = principal.clone();
    let tid_t2 = tid.clone();
    let task_open = tokio::spawn(async move {
        submit_user_reply(
            &app_t2,
            &p_t2,
            ReplyInput {
                thread_id: tid_t2,
                text: "While opening".into(),
                in_reply_to: None,
                choice_id: None,
                source_ref: None,
                client_message_id: "cid-mid-open".into(),
                device_id: Some("telegram:1".into()),
            },
        )
        .await
    });
    tokio::time::timeout(Duration::from_secs(5), env_in_rx2).await.unwrap().unwrap();
    let (open_st, _) = call_workspace_route(
        &h.app,
        Method::POST,
        "/api/workspaces",
        Some(json!({ "path": project.to_string_lossy() })),
    )
    .await;
    assert_eq!(open_st, Status::CREATED);
    env_rel_tx2.send(()).unwrap();

    let out_open = tokio::time::timeout(Duration::from_secs(5), task_open).await.unwrap().unwrap().unwrap();
    assert_eq!(out_open.message.delivery.as_ref().map(|d| d.status), Some(DeliveryStatus::Delivered));
    assert_eq!(h.fake.prompts.lock().unwrap().len(), 2);

    // Exactly one project exists after reopening (no duplicate).
    let (list_st, list_body) = call_workspace_route(&h.app, Method::GET, "/api/workspaces", None).await;
    assert_eq!(list_st, Status::OK);
    let workspaces = list_body.as_array().unwrap();
    assert_eq!(workspaces.len(), 1);
    assert_eq!(workspaces[0]["path"].as_str(), Some(project.to_string_lossy().as_ref()));

    let _ = fs::remove_dir_all(&h.root);
}
