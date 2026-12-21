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
    routing::get,
};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{App, Workspace, auth::Principal};

use super::{MAX_SESSION_EXPORT_BYTES, export};

struct FakeDaemon {
    session_dir: String,
    project_id: String,
    second_session_dir: Option<String>,
    second_project_id: Option<String>,
    session_calls: usize,
    export_calls: usize,
    last_export_query: HashMap<String, String>,
    export_status: Status,
    export_body: Option<Value>,
    raw_export_body: Option<String>,
    remove_workspace_on_export: bool,
    wid: Uuid,
    app_slot: Option<Arc<App>>,
}

fn sample_transfer(session_id: &str, project_id: &str, directory: &str, sanitized: bool) -> Value {
    let exported_dir =
        if sanitized { format!("/[redacted:session-directory:{session_id}]") } else { directory.to_owned() };
    json!({
        "data": {
            "info": {
                "id": session_id,
                "projectID": project_id,
                "title": if sanitized { format!("[redacted:session-title:{session_id}]") } else { "Real title".into() },
                "location": { "directory": exported_dir },
                "futureTopField": { "nested": 42 }
            },
            "messages": [
                {
                    "id": "msg_1",
                    "type": "user",
                    "text": if sanitized { "[redacted:text:msg_1]" } else { "Hello" },
                    "futureMsgField": "preserve-me",
                    "time": { "created": 1 }
                }
            ],
            "futureTransferField": true
        }
    })
}

async fn setup_fixture(
    tag: &str,
    init: impl FnOnce(&mut FakeDaemon),
) -> (Arc<App>, Uuid, std::path::PathBuf, Arc<Mutex<FakeDaemon>>) {
    let dir = dunce::canonicalize(crate::shared::test_dir(tag)).unwrap();
    let dir_str = dir.to_string_lossy().into_owned();
    let wid = Uuid::new_v4();
    let mut daemon = FakeDaemon {
        session_dir: dir_str.clone(),
        project_id: "proj_alpha".into(),
        second_session_dir: None,
        second_project_id: None,
        session_calls: 0,
        export_calls: 0,
        last_export_query: HashMap::new(),
        export_status: Status::OK,
        export_body: None,
        raw_export_body: None,
        remove_workspace_on_export: false,
        wid,
        app_slot: None,
    };
    init(&mut daemon);
    let state = Arc::new(Mutex::new(daemon));

    let router = Router::new()
        .route(
            "/api/session/{id}",
            get(move |State(st): State<Arc<Mutex<FakeDaemon>>>, Route(sid): Route<String>| async move {
                let mut g = st.lock().unwrap();
                g.session_calls += 1;
                let is_second = g.session_calls >= 2;
                let dir = if is_second {
                    g.second_session_dir.clone().unwrap_or_else(|| g.session_dir.clone())
                } else {
                    g.session_dir.clone()
                };
                let project = if is_second {
                    g.second_project_id.clone().unwrap_or_else(|| g.project_id.clone())
                } else {
                    g.project_id.clone()
                };
                Json(json!({
                    "data": {
                        "id": sid,
                        "projectID": project,
                        "location": { "directory": dir }
                    }
                }))
            }),
        )
        .route(
            "/api/experimental/session/{id}/export",
            get(
                move |State(st): State<Arc<Mutex<FakeDaemon>>>,
                      Route(sid): Route<String>,
                      Query(q): Query<HashMap<String, String>>| async move {
                    let (status, body, raw) = {
                        let mut g = st.lock().unwrap();
                        g.export_calls += 1;
                        g.last_export_query = q.clone();
                        if g.remove_workspace_on_export
                            && let Some(app) = &g.app_slot
                        {
                            app.inner.lock().unwrap().workspaces.retain(|w| w.id != g.wid);
                        }
                        let sanitized = q.get("sanitize").map(String::as_str) == Some("true");
                        let default_body = sample_transfer(&sid, &g.project_id, &g.session_dir, sanitized);
                        (g.export_status, g.export_body.clone().unwrap_or(default_body), g.raw_export_body.clone())
                    };
                    if let Some(raw) = raw {
                        (status, [(header::CONTENT_TYPE, "application/json")], raw).into_response()
                    } else {
                        (status, Json(body)).into_response()
                    }
                },
            ),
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

async fn call_route(app: Arc<App>, wid: &str, sid: &str, query: Option<&str>) -> (Status, Option<String>, Vec<u8>) {
    let resp = export(
        State(app),
        Route((wid.to_owned(), sid.to_owned())),
        RawQuery(query.map(str::to_owned)),
        Extension(Principal(tokio_util::sync::CancellationToken::new())),
    )
    .await;
    let status = resp.status();
    let cc = resp.headers().get(header::CACHE_CONTROL).and_then(|v| v.to_str().ok()).map(str::to_owned);
    let bytes = axum::body::to_bytes(resp.into_body(), MAX_SESSION_EXPORT_BYTES + 1024).await.unwrap().to_vec();
    (status, cc, bytes)
}

#[tokio::test]
async fn defaults_to_sanitized_unwraps_data_envelope_and_preserves_unknown_fields() {
    let (app, wid, dir, state) = setup_fixture("session-export-ok", |_| {}).await;

    // Default (no query) passes sanitize=true and accepts rewritten info.location.directory.
    let (status, cc, bytes) = call_route(app.clone(), &wid.to_string(), "ses_ok", None).await;
    assert_eq!(status, Status::OK);
    assert_eq!(cc.as_deref(), Some("no-store"));
    assert_eq!(state.lock().unwrap().last_export_query.get("sanitize").map(String::as_str), Some("true"));
    assert_eq!(state.lock().unwrap().session_calls, 2);

    let parsed: Value = serde_json::from_slice(&bytes).unwrap();
    assert!(parsed.get("data").is_none(), "must unwrap OpenCode data envelope");
    assert_eq!(parsed["info"]["id"], "ses_ok");
    assert_eq!(parsed["info"]["projectID"], "proj_alpha");
    assert_eq!(parsed["info"]["location"]["directory"], "/[redacted:session-directory:ses_ok]");
    assert_eq!(parsed["info"]["futureTopField"]["nested"], 42);
    assert_eq!(parsed["messages"][0]["futureMsgField"], "preserve-me");
    assert_eq!(parsed["futureTransferField"], true);

    // Explicit sanitize=false passes sanitize=false and returns raw transfer.
    let (status, _, bytes_raw) = call_route(app, &wid.to_string(), "ses_ok", Some("sanitize=false")).await;
    assert_eq!(status, Status::OK);
    assert_eq!(state.lock().unwrap().last_export_query.get("sanitize").map(String::as_str), Some("false"));
    let parsed_raw: Value = serde_json::from_slice(&bytes_raw).unwrap();
    assert_eq!(parsed_raw["info"]["title"], "Real title");
    assert_eq!(parsed_raw["messages"][0]["text"], "Hello");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn rejects_invalid_queries_carriers_and_foreign_sessions_without_calling_export() {
    let foreign = dunce::canonicalize(crate::shared::test_dir("session-export-foreign")).unwrap();
    let foreign_str = foreign.to_string_lossy().into_owned();
    let (app, wid, dir, state) = setup_fixture("session-export-guards", |d| {
        d.session_dir = foreign_str;
    })
    .await;

    for bad_q in ["", "sanitize=1", "sanitize=TRUE", "foo=bar", "sanitize=true&sanitize=false"] {
        let (status, cc, _) = call_route(app.clone(), &wid.to_string(), "ses_ok", Some(bad_q)).await;
        assert_eq!(status, Status::BAD_REQUEST, "query {bad_q:?}");
        assert_eq!(cc.as_deref(), Some("no-store"));
    }

    let (status, _, _) = call_route(app.clone(), &wid.to_string(), "ses_cn_schedule_1", None).await;
    assert_eq!(status, Status::FORBIDDEN);

    let (status, _, bytes) = call_route(app.clone(), &Uuid::new_v4().to_string(), "ses_ok", None).await;
    assert_eq!(status, Status::NOT_FOUND);
    assert_eq!(serde_json::from_slice::<Value>(&bytes).unwrap()["error"], "Workspace not found");

    // Foreign session location is rejected before calling export.
    let (status, _, _) = call_route(app, &wid.to_string(), "ses_ok", None).await;
    assert_eq!(status, Status::FORBIDDEN);
    assert_eq!(state.lock().unwrap().export_calls, 0);

    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&foreign);
}

#[tokio::test]
async fn never_retries_sanitized_failure_in_plaintext_and_maps_errors_and_mismatches() {
    // Upstream 500 on sanitize=true -> 503 with exactly 1 upstream export call (never retries sanitize=false).
    let (app, wid, dir, state) = setup_fixture("session-export-no-fallback", |d| {
        d.export_status = Status::INTERNAL_SERVER_ERROR;
        d.export_body = Some(json!({ "error": "sensitive internal trace" }));
    })
    .await;
    let (status, _, bytes) = call_route(app, &wid.to_string(), "ses_ok", Some("sanitize=true")).await;
    assert_eq!(status, Status::SERVICE_UNAVAILABLE);
    assert!(!String::from_utf8_lossy(&bytes).contains("sensitive internal trace"));
    assert_eq!(state.lock().unwrap().export_calls, 1);
    assert_eq!(state.lock().unwrap().last_export_query.get("sanitize").map(String::as_str), Some("true"));
    let _ = std::fs::remove_dir_all(&dir);

    // 404 route missing (without SessionNotFoundError) -> 501 unsupported.
    let (app, wid, dir, _) = setup_fixture("session-export-unsup", |d| {
        d.export_status = Status::NOT_FOUND;
        d.export_body = Some(json!({ "error": "Not Found" }));
    })
    .await;
    let (status, _, bytes) = call_route(app, &wid.to_string(), "ses_ok", None).await;
    assert_eq!(status, Status::NOT_IMPLEMENTED);
    assert_eq!(serde_json::from_slice::<Value>(&bytes).unwrap()["code"], "unsupported");
    let _ = std::fs::remove_dir_all(&dir);

    // 404 SessionNotFoundError -> 404 "Session not found".
    let (app, wid, dir, _) = setup_fixture("session-export-noses", |d| {
        d.export_status = Status::NOT_FOUND;
        d.export_body = Some(json!({ "_tag": "SessionNotFoundError", "sessionID": "ses_ok" }));
    })
    .await;
    let (status, _, bytes) = call_route(app, &wid.to_string(), "ses_ok", None).await;
    assert_eq!(status, Status::NOT_FOUND);
    assert_eq!(serde_json::from_slice::<Value>(&bytes).unwrap()["error"], "Session not found");
    let _ = std::fs::remove_dir_all(&dir);

    // Mismatched projectID in export info -> 502.
    let (app, wid, dir, _) = setup_fixture("session-export-proj-mismatch", |d| {
        d.export_body = Some(sample_transfer("ses_ok", "proj_other", &d.session_dir, true));
    })
    .await;
    let (status, _, _) = call_route(app, &wid.to_string(), "ses_ok", None).await;
    assert_eq!(status, Status::BAD_GATEWAY);
    let _ = std::fs::remove_dir_all(&dir);

    // Mismatched info.id -> 502.
    let (app, wid, dir, _) = setup_fixture("session-export-id-mismatch", |d| {
        d.export_body = Some(sample_transfer("ses_other", "proj_alpha", &d.session_dir, true));
    })
    .await;
    let (status, _, _) = call_route(app, &wid.to_string(), "ses_ok", None).await;
    assert_eq!(status, Status::BAD_GATEWAY);
    let _ = std::fs::remove_dir_all(&dir);

    // Upstream ignores sanitize=true and returns cleartext directory -> 502 (never saved as sanitized).
    let (app, wid, dir, _) = setup_fixture("session-export-unsanitized-leak", |d| {
        d.export_body = Some(sample_transfer("ses_ok", "proj_alpha", &d.session_dir, false));
    })
    .await;
    let (status, _, bytes) = call_route(app, &wid.to_string(), "ses_ok", Some("sanitize=true")).await;
    assert_eq!(status, Status::BAD_GATEWAY);
    assert_eq!(serde_json::from_slice::<Value>(&bytes).unwrap()["error"], "Session export was not sanitized");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn fails_closed_on_post_io_toctou_and_size_limit() {
    let foreign = dunce::canonicalize(crate::shared::test_dir("session-export-toctou-foreign")).unwrap();
    let foreign_str = foreign.to_string_lossy().into_owned();

    // Session moved mid-flight -> 403.
    let (app, wid, dir, _) = setup_fixture("session-export-toctou-move", |d| {
        d.second_session_dir = Some(foreign_str);
    })
    .await;
    let (status, _, _) = call_route(app, &wid.to_string(), "ses_ok", None).await;
    assert_eq!(status, Status::FORBIDDEN);
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&foreign);

    // Workspace closed mid-flight -> 404 "Workspace not found".
    let (app, wid, dir, _) = setup_fixture("session-export-toctou-close", |d| {
        d.remove_workspace_on_export = true;
    })
    .await;
    let (status, _, bytes) = call_route(app, &wid.to_string(), "ses_ok", None).await;
    assert_eq!(status, Status::NOT_FOUND);
    assert_eq!(serde_json::from_slice::<Value>(&bytes).unwrap()["error"], "Workspace not found");
    let _ = std::fs::remove_dir_all(&dir);

    // Unit test for unwrap_and_validate size cap (> MAX_SESSION_EXPORT_BYTES -> 413 too_large)
    // without allocating a 32 MiB HTTP socket payload in unit tests.
    let dir_ok = "/repo";
    let huge = format!(
        "{{\"data\":{{\"info\":{{\"id\":\"ses_ok\",\"projectID\":\"proj_alpha\",\"location\":{{\"directory\":\"{dir_ok}\"}}}},\"messages\":[{{\"pad\":\"{}\"}}]}}}}",
        "x".repeat(MAX_SESSION_EXPORT_BYTES + 64)
    );
    let err = super::parse::unwrap_and_validate(huge.as_bytes(), "ses_ok", "proj_alpha", dir_ok, false).unwrap_err();
    assert_eq!(err.0, Status::PAYLOAD_TOO_LARGE);
    assert_eq!(err.1.0["code"], "too_large");
}
