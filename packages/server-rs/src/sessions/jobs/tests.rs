use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    Extension, Json, Router,
    extract::{Path as Route, Query, RawQuery, State},
    http::{StatusCode as Status, header},
    response::IntoResponse,
    routing::{get, post},
};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{App, Workspace, auth::Principal};

use super::{cancel, list, parse::MAX_JOBS};

struct FakeDaemon {
    session_dir: String,
    session_extra: Value,
    jobs_status: Status,
    jobs_body: Value,
    jobs_calls: usize,
    last_jobs_query: HashMap<String, String>,
    cancelled: Vec<String>,
    move_session_on_jobs: Option<String>,
    remove_workspace_on_jobs: bool,
    wid: Uuid,
    app_slot: Option<Arc<App>>,
}

async fn setup_fixture(
    tag: &str,
    jobs_status: Status,
    jobs_body: Value,
) -> (Arc<App>, Uuid, std::path::PathBuf, Arc<Mutex<FakeDaemon>>) {
    let dir = dunce::canonicalize(crate::shared::test_dir(tag)).unwrap();
    let dir_str = dir.to_string_lossy().into_owned();
    let wid = Uuid::new_v4();
    let state = Arc::new(Mutex::new(FakeDaemon {
        session_dir: dir_str.clone(),
        session_extra: json!({}),
        jobs_status,
        jobs_body,
        jobs_calls: 0,
        last_jobs_query: HashMap::new(),
        cancelled: Vec::new(),
        move_session_on_jobs: None,
        remove_workspace_on_jobs: false,
        wid,
        app_slot: None,
    }));

    let router = Router::new()
        .route(
            "/api/session/{session_id}",
            get(move |State(st): State<Arc<Mutex<FakeDaemon>>>, Route(sid): Route<String>| async move {
                let g = st.lock().unwrap();
                let mut record = json!({
                    "id": sid,
                    "title": "Normal session",
                    "location": { "directory": g.session_dir }
                });
                if let Some(extra) = g.session_extra.as_object() {
                    for (k, v) in extra {
                        record[k] = v.clone();
                    }
                }
                Json(json!({ "data": record }))
            }),
        )
        .route(
            "/api/experimental/job",
            get(move |State(st): State<Arc<Mutex<FakeDaemon>>>, Query(q): Query<HashMap<String, String>>| async move {
                let (status, body) = {
                    let mut g = st.lock().unwrap();
                    g.jobs_calls += 1;
                    g.last_jobs_query = q;
                    if let Some(next_dir) = g.move_session_on_jobs.take() {
                        g.session_dir = next_dir;
                    }
                    if g.remove_workspace_on_jobs
                        && let Some(app) = &g.app_slot
                    {
                        app.inner.lock().unwrap().workspaces.retain(|w| w.id != g.wid);
                    }
                    (g.jobs_status, g.jobs_body.clone())
                };
                (status, Json(body)).into_response()
            }),
        )
        .route(
            "/api/experimental/job/{job_id}/cancel",
            post(|State(st): State<Arc<Mutex<FakeDaemon>>>, Route(job): Route<String>| async move {
                st.lock().unwrap().cancelled.push(job);
                Status::NO_CONTENT
            }),
        )
        .with_state(state.clone());

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });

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
    let app = Arc::new(App::new(
        auth,
        0,
        dir.clone(),
        dir.clone(),
        false,
        settings,
        Value::Null,
        crate::opencode::Native::test_connection(addr),
        std::path::PathBuf::new(),
        None,
        crate::files::watch::Watches::new(tx),
    ));
    app.inner.lock().unwrap().workspaces.push(Workspace {
        id: wid,
        request_id: None,
        path: dir.clone(),
        name: None,
        status: "ready",
        proxy_path: format!("/workspaces/{wid}/instance"),
        binary_id: std::path::PathBuf::new(),
        binary_label: String::new(),
        created_at: "2026-12-21T00:00:00Z".into(),
        updated_at: "2026-12-21T00:00:00Z".into(),
        location: json!({ "directory": dir_str }),
        temporary: None,
    });
    state.lock().unwrap().app_slot = Some(app.clone());
    (app, wid, dir, state)
}

async fn call_list(app: Arc<App>, wid: &str, sid: &str, query: Option<&str>) -> (Status, Option<String>, Value) {
    let resp = list(
        State(app),
        Route((wid.to_owned(), sid.to_owned())),
        RawQuery(query.map(str::to_owned)),
        Extension(Principal(tokio_util::sync::CancellationToken::new())),
    )
    .await;
    let status = resp.status();
    let cc = resp.headers().get(header::CACHE_CONTROL).and_then(|v| v.to_str().ok()).map(str::to_owned);
    let bytes = axum::body::to_bytes(resp.into_body(), 4 * 1024 * 1024).await.unwrap();
    let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, cc, body)
}

#[tokio::test]
async fn lists_non_shell_jobs_strips_sensitive_fields_and_forces_exact_session_without_descendants() {
    let payload = json!({
        "data": [
            {
                "id": "job_shell_1",
                "sessionID": "ses_ok",
                "kind": "shell",
                "status": "running",
                "shellID": "sh_1",
                "command": "rm -rf secret",
                "time": { "started": 1700000001000u64 }
            },
            {
                "id": "job_sub_1",
                "sessionID": "ses_ok",
                "kind": "subagent",
                "status": "running",
                "title": "Inspect\nmodule\tauth",
                "childSessionID": "ses_child_secret",
                "agent": "explore",
                "description": "RAW SECRET PROMPT DESCRIPTION",
                "time": { "started": 1700000002000u64 },
                "progress": {
                    "progress": 0.5,
                    "phase": "scanning",
                    "message": "Step 1",
                    "etaSeconds": 12.5,
                    "previews": ["https://evil.example/preview.png", "/tmp/secret.png"]
                }
            },
            {
                "id": "job_img_1",
                "sessionID": "ses_ok",
                "kind": "image",
                "status": "completed",
                "path": "/secret/output/image.png",
                "model": "imagen-4",
                "time": { "started": 1700000003000u64, "completed": 1700000009000u64 }
            },
            {
                "id": "job_vid_1",
                "sessionID": "ses_ok",
                "kind": "video",
                "status": "error",
                "path": "/secret/video.mp4",
                "time": { "started": 1700000004000u64, "completed": 1700000005000u64 },
                "progress": { "previews": ["file:///secret/frame.jpg"] }
            },
            {
                "id": "job_cm_1",
                "sessionID": "ses_ok",
                "kind": "codemode",
                "status": "cancelled",
                "time": { "started": 1700000005000u64 }
            }
        ]
    });
    let (app, wid, dir, state) = setup_fixture("session-jobs-ok", Status::OK, payload).await;
    let (status, cc, body) = call_list(app, &wid.to_string(), "ses_ok", None).await;
    assert_eq!(status, Status::OK);
    assert_eq!(cc.as_deref(), Some("no-store"));

    let daemon = state.lock().unwrap();
    assert_eq!(daemon.jobs_calls, 1);
    assert_eq!(daemon.last_jobs_query.get("sessionID").map(String::as_str), Some("ses_ok"));
    assert_eq!(daemon.last_jobs_query.get("descendants").map(String::as_str), Some("false"));
    drop(daemon);

    let jobs = body["jobs"].as_array().unwrap();
    assert_eq!(jobs.len(), 4);
    assert_eq!(jobs[0]["id"], "job_sub_1");
    assert_eq!(jobs[0]["sessionId"], "ses_ok");
    assert_eq!(jobs[0]["kind"], "subagent");
    assert_eq!(jobs[0]["status"], "running");
    assert_eq!(jobs[0]["title"], "Inspect module auth");
    assert_eq!(jobs[0]["startedMs"], 1700000002000u64);
    assert!(jobs[0].get("completedMs").is_none());
    assert_eq!(jobs[0]["progress"]["progress"], 0.5);
    assert!(jobs[0]["progress"].get("total").is_none());
    assert_eq!(jobs[0]["progress"]["phase"], "scanning");
    assert_eq!(jobs[0]["progress"]["etaSeconds"], 12.5);
    assert!(jobs[0]["progress"].get("previews").is_none());
    assert!(jobs[0].get("childSessionID").is_none());
    assert!(jobs[0].get("description").is_none());
    assert!(jobs[0].get("agent").is_none());

    // Image/video paths and model stripped; progress with previews-only omitted entirely.
    assert!(jobs[1].get("path").is_none() && jobs[1].get("model").is_none());
    assert_eq!(jobs[1]["completedMs"], 1700000009000u64);
    assert!(jobs[2].get("path").is_none() && jobs[2].get("progress").is_none());
    assert_eq!(jobs[3]["kind"], "codemode");
    assert_eq!(jobs[3]["status"], "cancelled");

    let serialized = body.to_string();
    for forbidden in ["rm -rf", "ses_child_secret", "RAW SECRET", "evil.example", "/secret/", "imagen-4"] {
        assert!(!serialized.contains(forbidden), "leaked forbidden field: {forbidden}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn refuses_query_params_schedule_carriers_mismatched_session_and_maps_unsupported_or_not_found() {
    let (app, wid, dir, state) =
        setup_fixture("session-jobs-guards", Status::NOT_FOUND, json!({ "error": "not found" })).await;

    // Any query parameter (even empty) refused with 400.
    assert_eq!(call_list(app.clone(), &wid.to_string(), "ses_ok", Some("")).await.0, Status::BAD_REQUEST);
    assert_eq!(
        call_list(app.clone(), &wid.to_string(), "ses_ok", Some("descendants=true")).await.0,
        Status::BAD_REQUEST
    );

    // Schedule carrier prefix refused with 403 before upstream I/O.
    assert_eq!(call_list(app.clone(), &wid.to_string(), "ses_cn_schedule_1", None).await.0, Status::FORBIDDEN);
    assert_eq!(state.lock().unwrap().jobs_calls, 0);

    // Non-SessionNotFoundError 404 maps to 501 unsupported.
    let (status, cc, body) = call_list(app.clone(), &wid.to_string(), "ses_ok", None).await;
    assert_eq!(status, Status::NOT_IMPLEMENTED);
    assert_eq!(cc.as_deref(), Some("no-store"));
    assert_eq!(body["code"], "unsupported");

    // SessionNotFoundError 404 maps to 404 Session not found.
    state.lock().unwrap().jobs_body = json!({ "_tag": "SessionNotFoundError", "sessionID": "ses_ok" });
    let (status, _, body) = call_list(app.clone(), &wid.to_string(), "ses_ok", None).await;
    assert_eq!(status, Status::NOT_FOUND);
    assert_eq!(body["error"], "Session not found");

    // Cross-session row returned by upstream fails closed with 502.
    {
        let mut g = state.lock().unwrap();
        g.jobs_status = Status::OK;
        g.jobs_body = json!({
            "data": [{
                "id": "job_foreign",
                "sessionID": "ses_other",
                "kind": "codemode",
                "status": "running",
                "time": { "started": 1700000001000u64 }
            }]
        });
    }
    assert_eq!(call_list(app.clone(), &wid.to_string(), "ses_ok", None).await.0, Status::BAD_GATEWAY);

    // Exceeding MAX_JOBS fails closed with 413 too_large (no silent truncation).
    let rows: Vec<Value> = (0..=MAX_JOBS)
        .map(|i| {
            json!({
                "id": format!("job_{i}"),
                "sessionID": "ses_ok",
                "kind": "codemode",
                "status": "running",
                "time": { "started": 1700000001000u64 }
            })
        })
        .collect();
    state.lock().unwrap().jobs_body = json!({ "data": rows });
    let (status, _, body) = call_list(app.clone(), &wid.to_string(), "ses_ok", None).await;
    assert_eq!(status, Status::PAYLOAD_TOO_LARGE);
    assert_eq!(body["code"], "too_large");

    // Session moved mid-flight fails post-I/O TOCTOU check with 403.
    {
        let mut g = state.lock().unwrap();
        g.jobs_body = json!({ "data": [] });
        g.move_session_on_jobs = Some(dir.join("moved-away").to_string_lossy().into_owned());
    }
    assert_eq!(call_list(app.clone(), &wid.to_string(), "ses_ok", None).await.0, Status::FORBIDDEN);

    let _ = std::fs::remove_dir_all(&dir);
}

async fn call_cancel(app: Arc<App>, wid: &str, sid: &str, job: &str) -> Status {
    cancel(
        State(app),
        Route((wid.to_owned(), sid.to_owned())),
        Extension(Principal(tokio_util::sync::CancellationToken::new())),
        Json(serde_json::from_value(json!({ "id": job })).unwrap()),
    )
    .await
    .status()
}

/// OpenCode cancels any job by ID, so only a running job of the admitted session may reach it.
#[tokio::test]
async fn cancels_only_a_running_job_of_the_session_when_opencode_offers_it() {
    let job = |id: &str, status: &str| json!({"id": id, "sessionID": "ses_ok", "kind": "subagent", "status": status, "time": {"started": 1}});
    let payload = json!({ "data": [job("job_live", "running"), job("job_done", "completed")] });
    let (app, wid, dir, state) = setup_fixture("session-jobs-cancel", Status::OK, payload).await;
    let wid = wid.to_string();

    // Without the capability the list offers no cancellation and the route refuses it.
    assert!(call_list(app.clone(), &wid, "ses_ok", None).await.2.get("canCancel").is_none());
    assert_eq!(call_cancel(app.clone(), &wid, "ses_ok", "job_live").await, Status::NOT_IMPLEMENTED);
    assert!(state.lock().unwrap().cancelled.is_empty());

    app.native
        .set_test_capabilities(crate::opencode::admission::Capabilities { job_cancel: true, ..Default::default() });
    assert_eq!(call_list(app.clone(), &wid, "ses_ok", None).await.2["canCancel"], true);
    // Finished, or not in this session's list: nothing to stop, and no error.
    assert_eq!(call_cancel(app.clone(), &wid, "ses_ok", "job_done").await, Status::OK);
    assert_eq!(call_cancel(app.clone(), &wid, "ses_ok", "job_elsewhere").await, Status::OK);
    // A URL path drops these, which would name another route to OpenCode.
    for job in [".", ".."] {
        assert_eq!(call_cancel(app.clone(), &wid, "ses_ok", job).await, Status::BAD_REQUEST);
    }
    assert!(state.lock().unwrap().cancelled.is_empty());
    assert_eq!(call_cancel(app.clone(), &wid, "ses_ok", "job_live").await, Status::OK);
    assert_eq!(state.lock().unwrap().cancelled, ["job_live"]);

    // A conversation this workspace does not own stops nothing.
    let other = crate::shared::test_dir("session-jobs-cancel-other");
    state.lock().unwrap().session_dir = other.to_string_lossy().into_owned();
    assert_eq!(call_cancel(app.clone(), &wid, "ses_ok", "job_live").await, Status::FORBIDDEN);
    assert_eq!(state.lock().unwrap().cancelled.len(), 1);
    let _ = std::fs::remove_dir_all(&other);
    let _ = std::fs::remove_dir_all(&dir);
}
