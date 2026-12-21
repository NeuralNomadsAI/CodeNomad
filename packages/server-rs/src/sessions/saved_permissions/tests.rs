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

use super::list;

struct FakeDaemon {
    root_dir: String,
    project_id: String,
    location_calls: usize,
    saved_calls: usize,
    last_saved_query: HashMap<String, String>,
    saved_status: Status,
    saved_body: Value,
    raw_saved_body: Option<String>,
    remove_workspace_on_saved: bool,
    wid: Uuid,
    app_slot: Option<Arc<App>>,
}

async fn setup_fixture(
    tag: &str,
    project_id: &str,
    saved_status: Status,
    saved_body: Value,
    raw_saved_body: Option<String>,
    remove_workspace_on_saved: bool,
) -> (Arc<App>, Uuid, std::path::PathBuf, Arc<Mutex<FakeDaemon>>) {
    let dir = dunce::canonicalize(crate::shared::test_dir(tag)).unwrap();
    let dir_str = dir.to_string_lossy().into_owned();
    let wid = Uuid::new_v4();
    let state = Arc::new(Mutex::new(FakeDaemon {
        root_dir: dir_str.clone(),
        project_id: project_id.to_owned(),
        location_calls: 0,
        saved_calls: 0,
        last_saved_query: HashMap::new(),
        saved_status,
        saved_body,
        raw_saved_body,
        remove_workspace_on_saved,
        wid,
        app_slot: None,
    }));

    let router = Router::new()
        .route(
            "/api/location",
            get(move |State(st): State<Arc<Mutex<FakeDaemon>>>| async move {
                let mut g = st.lock().unwrap();
                g.location_calls += 1;
                Json(json!({
                    "directory": g.root_dir,
                    "project": {
                        "id": g.project_id,
                        "directory": g.root_dir,
                        "canonical": g.root_dir
                    }
                }))
            }),
        )
        .route(
            "/api/permission/saved",
            get(move |State(st): State<Arc<Mutex<FakeDaemon>>>, Query(q): Query<HashMap<String, String>>| async move {
                let (status, body, raw) = {
                    let mut g = st.lock().unwrap();
                    g.saved_calls += 1;
                    g.last_saved_query = q;
                    if g.remove_workspace_on_saved
                        && let Some(app) = &g.app_slot
                    {
                        app.inner.lock().unwrap().workspaces.retain(|w| w.id != g.wid);
                    }
                    (g.saved_status, g.saved_body.clone(), g.raw_saved_body.clone())
                };
                if let Some(raw) = raw {
                    (status, [(header::CONTENT_TYPE, "application/json")], raw).into_response()
                } else {
                    (status, Json(body)).into_response()
                }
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

async fn call_route(app: Arc<App>, wid: &str, query: Option<&str>) -> (Status, Option<String>, Value) {
    let resp = list(
        State(app),
        Route(wid.to_owned()),
        RawQuery(query.map(str::to_owned)),
        Extension(Principal(tokio_util::sync::CancellationToken::new())),
    )
    .await;
    let status = resp.status();
    let cache_control = resp.headers().get(header::CACHE_CONTROL).and_then(|v| v.to_str().ok()).map(str::to_owned);
    let bytes = axum::body::to_bytes(resp.into_body(), 4 * 1024 * 1024).await.unwrap();
    let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, cache_control, body)
}

#[tokio::test]
async fn lists_verified_saved_permissions_and_preserves_project_id_when_empty() {
    let (app, wid, dir, state) = setup_fixture(
        "saved-perm-ok",
        "proj_alpha",
        Status::OK,
        json!({
            "data": [
                {
                    "id": "psv_1",
                    "projectID": "proj_alpha",
                    "action": "edit",
                    "resource": "src/*",
                    "time": { "created": 1700000001000u64, "updated": 1700000002000u64 }
                }
            ]
        }),
        None,
        false,
    )
    .await;

    let (status, cc, body) = call_route(app.clone(), &wid.to_string(), None).await;
    assert_eq!(status, Status::OK);
    assert_eq!(cc.as_deref(), Some("no-store"));
    assert_eq!(body["projectId"], "proj_alpha");
    assert_eq!(body["items"].as_array().unwrap().len(), 1);
    assert_eq!(body["items"][0]["id"], "psv_1");
    assert_eq!(body["items"][0]["action"], "edit");
    assert_eq!(body["items"][0]["resource"], "src/*");
    assert_eq!(body["items"][0]["createdMs"], 1700000001000u64);
    assert_eq!(body["items"][0]["updatedMs"], 1700000002000u64);
    assert_eq!(state.lock().unwrap().last_saved_query.get("projectID").map(String::as_str), Some("proj_alpha"));

    // Empty list still returns authoritative projectId.
    state.lock().unwrap().saved_body = json!({ "data": [] });
    let (status, _, body) = call_route(app, &wid.to_string(), None).await;
    assert_eq!(status, Status::OK);
    assert_eq!(body["projectId"], "proj_alpha");
    assert_eq!(body["items"], json!([]));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn rejects_project_id_override_foreign_directory_and_invalid_queries_without_upstream_io() {
    let (app, wid, dir, state) =
        setup_fixture("saved-perm-guards", "proj_alpha", Status::OK, json!({ "data": [] }), None, false).await;
    let foreign = dunce::canonicalize(crate::shared::test_dir("saved-perm-foreign")).unwrap();
    let foreign_q = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("directory", &foreign.to_string_lossy())
        .finish();

    for q in [
        "projectID=proj_other",
        "projectID=",
        "projectId=proj_other",
        "location[projectID]=proj_other",
        "directory=x&projectID=proj_other",
        "workspaceID=ws_1",
    ] {
        let (status, cc, _) = call_route(app.clone(), &wid.to_string(), Some(q)).await;
        assert_eq!(status, Status::FORBIDDEN, "query {q}");
        assert_eq!(cc.as_deref(), Some("no-store"));
    }

    for q in [
        "unknown=1",
        "directory=",
        "directory=relative/path",
        "&",
        "&&",
        "directory=/repo&",
        "&directory=/repo",
        "directory=%FF",
        "directory=/repo/%ZZ",
        "directory=/repo%0Aevil",
    ] {
        let (status, _, _) = call_route(app.clone(), &wid.to_string(), Some(q)).await;
        assert_eq!(status, Status::BAD_REQUEST, "query {q}");
    }

    // Foreign directory is refused with 403 and never falls back to workspace root.
    let (status, _, _) = call_route(app.clone(), &wid.to_string(), Some(&foreign_q)).await;
    assert_eq!(status, Status::FORBIDDEN);
    assert_eq!(state.lock().unwrap().location_calls, 0);
    assert_eq!(state.lock().unwrap().saved_calls, 0);

    // Unknown workspace returns 404 "Workspace not found".
    let (status, _, body) = call_route(app, &Uuid::new_v4().to_string(), None).await;
    assert_eq!(status, Status::NOT_FOUND);
    assert_eq!(body["error"], "Workspace not found");

    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&foreign);
}

#[tokio::test]
async fn refuses_literal_global_scope_and_empty_project_id_without_faking_empty_list() {
    // Non-Git directory (no `.git` folder) with a per-directory OpenCode project ID succeeds.
    let (app_dir, wid_dir, dir_plain, _) = setup_fixture(
        "saved-perm-non-git-dir-id",
        "dir_a1b2c3d4e5f6",
        Status::OK,
        json!({
            "data": [{
                "id": "psv_plain_1",
                "projectID": "dir_a1b2c3d4e5f6",
                "action": "edit",
                "resource": "notes.md",
                "time": { "created": 1700000010000u64, "updated": 1700000010000u64 }
            }]
        }),
        None,
        false,
    )
    .await;
    assert!(!dir_plain.join(".git").exists(), "fixture must be a non-Git directory");
    let (status_dir, _, body_dir) = call_route(app_dir, &wid_dir.to_string(), None).await;
    assert_eq!(status_dir, Status::OK);
    assert_eq!(body_dir["projectId"], "dir_a1b2c3d4e5f6");
    assert_eq!(body_dir["items"].as_array().unwrap().len(), 1);
    let _ = std::fs::remove_dir_all(&dir_plain);

    // Literal "global" project ID is refused explicitly without simulating an empty list.
    let (app, wid, dir, state) =
        setup_fixture("saved-perm-global", "global", Status::OK, json!({ "data": [] }), None, false).await;
    let (status, cc, body) = call_route(app, &wid.to_string(), None).await;
    assert_eq!(status, Status::FORBIDDEN);
    assert_eq!(cc.as_deref(), Some("no-store"));
    assert_eq!(body["code"], "global_scope_not_allowed");
    assert_eq!(state.lock().unwrap().saved_calls, 0, "global refusal must happen before saved.list");
    let _ = std::fs::remove_dir_all(&dir);

    let (app2, wid2, dir2, state2) =
        setup_fixture("saved-perm-empty-proj", "", Status::OK, json!({ "data": [] }), None, false).await;
    let (status2, _, _) = call_route(app2, &wid2.to_string(), None).await;
    assert_eq!(status2, Status::BAD_GATEWAY);
    assert_eq!(state2.lock().unwrap().saved_calls, 0, "empty project.id must never call saved.list");
    let _ = std::fs::remove_dir_all(&dir2);
}

#[tokio::test]
async fn rejects_mixed_project_rows_oversized_responses_and_maps_capability_absence() {
    // Mixed projectID row fails entire request (502).
    let (app, wid, dir, _) = setup_fixture(
        "saved-perm-mixed",
        "proj_alpha",
        Status::OK,
        json!({
            "data": [
                { "id": "psv_1", "projectID": "proj_alpha", "action": "edit", "resource": "a", "time": { "created": 1, "updated": 1 } },
                { "id": "psv_2", "projectID": "proj_other", "action": "bash", "resource": "b", "time": { "created": 2, "updated": 2 } }
            ]
        }),
        None,
        false,
    )
    .await;
    let (status, _, _) = call_route(app, &wid.to_string(), None).await;
    assert_eq!(status, Status::BAD_GATEWAY);
    let _ = std::fs::remove_dir_all(&dir);

    // Exceeding item count cap returns explicit 413 too_large (no silent truncation).
    let rows: Vec<Value> = (0..2_001)
        .map(|i| {
            json!({
                "id": format!("psv_{i}"),
                "projectID": "proj_alpha",
                "action": "edit",
                "resource": format!("f/{i}"),
                "time": { "created": 1, "updated": 1 }
            })
        })
        .collect();
    let (app, wid, dir, _) =
        setup_fixture("saved-perm-many", "proj_alpha", Status::OK, json!({ "data": rows }), None, false).await;
    let (status, _, body) = call_route(app, &wid.to_string(), None).await;
    assert_eq!(status, Status::PAYLOAD_TOO_LARGE);
    assert_eq!(body["code"], "too_large");
    let _ = std::fs::remove_dir_all(&dir);

    // Exceeding byte cap (> 2 MiB) returns explicit 413 too_large.
    let huge = format!("{{\"data\":[{{\"padding\":\"{}\"}}]}}", "a".repeat(2 * 1024 * 1024 + 64));
    let (app, wid, dir, _) =
        setup_fixture("saved-perm-bytes", "proj_alpha", Status::OK, Value::Null, Some(huge), false).await;
    let (status, _, body) = call_route(app, &wid.to_string(), None).await;
    assert_eq!(status, Status::PAYLOAD_TOO_LARGE);
    assert_eq!(body["code"], "too_large");
    let _ = std::fs::remove_dir_all(&dir);

    // Upstream 404/405/501 maps to 501 unsupported; 503 stays 503 temporary.
    for upstream_status in [Status::NOT_FOUND, Status::METHOD_NOT_ALLOWED, Status::NOT_IMPLEMENTED] {
        let (app, wid, dir, _) =
            setup_fixture("saved-perm-unsup", "proj_alpha", upstream_status, json!({}), None, false).await;
        let (status, _, body) = call_route(app, &wid.to_string(), None).await;
        assert_eq!(status, Status::NOT_IMPLEMENTED);
        assert_eq!(body["code"], "unsupported");
        let _ = std::fs::remove_dir_all(&dir);
    }

    let (app, wid, dir, _) =
        setup_fixture("saved-perm-503", "proj_alpha", Status::SERVICE_UNAVAILABLE, json!({}), None, false).await;
    let (status, _, _) = call_route(app, &wid.to_string(), None).await;
    assert_eq!(status, Status::SERVICE_UNAVAILABLE);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn fails_closed_when_workspace_closes_during_upstream_read() {
    let (app, wid, dir, _) =
        setup_fixture("saved-perm-toctou", "proj_alpha", Status::OK, json!({ "data": [] }), None, true).await;
    let (status, _, body) = call_route(app, &wid.to_string(), None).await;
    assert_eq!(status, Status::NOT_FOUND);
    assert_eq!(body["error"], "Workspace not found");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn rejects_mismatched_location_project_paths_without_calling_saved_list() {
    let dir = dunce::canonicalize(crate::shared::test_dir("saved-perm-loc-root")).unwrap();
    let foreign = dunce::canonicalize(crate::shared::test_dir("saved-perm-loc-foreign")).unwrap();
    let dir_str = dir.to_string_lossy().into_owned();
    let foreign_str = foreign.to_string_lossy().into_owned();
    let saved_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let saved_calls_srv = saved_calls.clone();
    let loc_dir = dir_str.clone();
    let loc_foreign = foreign_str.clone();

    let router = Router::new()
        .route(
            "/api/location",
            get(move || {
                let d = loc_dir.clone();
                let f = loc_foreign.clone();
                async move {
                    Json(json!({
                        "directory": d,
                        "project": { "id": "proj_foreign", "directory": f, "canonical": f }
                    }))
                }
            }),
        )
        .route(
            "/api/permission/saved",
            get(move || {
                let calls = saved_calls_srv.clone();
                async move {
                    calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    Json(json!({ "data": [] }))
                }
            }),
        );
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
    let wid = Uuid::new_v4();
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

    let (status, _, _) = call_route(app, &wid.to_string(), None).await;
    assert_eq!(status, Status::BAD_GATEWAY);
    assert_eq!(saved_calls.load(std::sync::atomic::Ordering::SeqCst), 0);
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&foreign);
}
