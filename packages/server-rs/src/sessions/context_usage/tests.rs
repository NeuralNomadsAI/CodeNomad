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

use super::read;

struct FakeDaemon {
    session_dir: String,
    second_session_dir: Option<String>,
    session_carrier: bool,
    second_session_carrier: bool,
    session_not_found: bool,
    session_calls: usize,
    usage_calls: usize,
    last_usage_query: HashMap<String, String>,
    usage_status: Status,
    usage_body: Value,
    raw_usage_body: Option<String>,
    remove_workspace_on_usage: bool,
    wid: Uuid,
    app_slot: Option<Arc<App>>,
}

fn sample_upstream(session_id: &str) -> Value {
    json!({
        "data": {
            "sessionID": session_id,
            "throughSeq": 12,
            "compacted": true,
            "compactionCount": 2,
            "estimatedTotal": 42000,
            "window": {
                "measured": 41500,
                "limit": 200000,
                "compactionTrigger": 180000,
                "reserve": 20000,
                "lastOutput": 1200,
                "lastReasoning": 300,
                "model": { "providerID": "anthropic", "modelID": "claude" }
            },
            "cache": {
                "last": { "input": 1000, "cacheRead": 39000, "cacheWrite": 1500 },
                "session": { "input": 8000, "cacheRead": 120000, "cacheWrite": 9000 },
                "misses": 3
            },
            "media": { "count": 2, "bytes": 99999, "dims": [{ "width": 800, "height": 600, "mime": "image/png" }] },
            "prompt": {
                "source": "live",
                "system": [{ "label": "secret-sys", "source": "/etc/passwd", "chars": 100, "tokens": 25, "text": "SECRET" }],
                "tools": [{ "label": "secret-tool", "source": "mcp", "chars": 50, "tokens": 12, "text": "TOOL_BODY" }]
            },
            "buckets": [
                {
                    "id": "files",
                    "tokens": 15000,
                    "count": 4,
                    "items": [{ "id": "it_1", "label": "secret/path.rs", "tokens": 5000, "chars": 20000 }],
                    "inTok": 1000,
                    "outTok": 14000
                },
                {
                    "id": "future_category",
                    "tokens": 500,
                    "count": 1,
                    "items": []
                }
            ],
            "steps": [
                {
                    "seq": 10,
                    "messageID": "msg_10",
                    "prompt": 30000,
                    "input": 1000,
                    "output": 500,
                    "reasoning": 100,
                    "cacheRead": 28000,
                    "cacheWrite": 1000,
                    "delta": 30000,
                    "primary": "files",
                    "label": "secret user prompt title"
                },
                {
                    "seq": 12,
                    "messageID": "msg_12",
                    "prompt": 25000,
                    "input": 500,
                    "output": 400,
                    "reasoning": 0,
                    "cacheRead": 24000,
                    "cacheWrite": 500,
                    "delta": -5000,
                    "label": "after compaction"
                }
            ]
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
        second_session_dir: None,
        session_carrier: false,
        second_session_carrier: false,
        session_not_found: false,
        session_calls: 0,
        usage_calls: 0,
        last_usage_query: HashMap::new(),
        usage_status: Status::OK,
        usage_body: sample_upstream("ses_ok"),
        raw_usage_body: None,
        remove_workspace_on_usage: false,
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
                if g.session_not_found {
                    return (
                        Status::NOT_FOUND,
                        Json(json!({ "_tag": "SessionNotFoundError", "sessionID": sid, "message": "not found" })),
                    )
                        .into_response();
                }
                let is_second = g.session_calls >= 2;
                let dir = if is_second {
                    g.second_session_dir.clone().unwrap_or_else(|| g.session_dir.clone())
                } else {
                    g.session_dir.clone()
                };
                let carrier = if is_second { g.second_session_carrier } else { g.session_carrier };
                let mut record = json!({
                    "id": sid,
                    "projectID": "proj_1",
                    "location": { "directory": dir }
                });
                if carrier {
                    record["metadata"] = json!({ "codenomad.schedule-carrier": true });
                }
                Json(json!({ "data": record })).into_response()
            }),
        )
        .route(
            "/api/experimental/session/{id}/context/usage",
            get(move |State(st): State<Arc<Mutex<FakeDaemon>>>, Query(q): Query<HashMap<String, String>>| async move {
                let (status, body, raw) = {
                    let mut g = st.lock().unwrap();
                    g.usage_calls += 1;
                    g.last_usage_query = q;
                    if g.remove_workspace_on_usage
                        && let Some(app) = &g.app_slot
                    {
                        app.inner.lock().unwrap().workspaces.retain(|w| w.id != g.wid);
                    }
                    (g.usage_status, g.usage_body.clone(), g.raw_usage_body.clone())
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

async fn call_route(app: Arc<App>, wid: &str, sid: &str, query: Option<&str>) -> (Status, Option<String>, Value) {
    let resp = read(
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
async fn projects_minimal_context_usage_and_strips_sensitive_detail_fields() {
    let (app, wid, dir, state) = setup_fixture("ctx-usage-ok", |_| {}).await;
    let (status, cc, body) = call_route(app, &wid.to_string(), "ses_ok", None).await;
    assert_eq!(status, Status::OK);
    assert_eq!(cc.as_deref(), Some("no-store"));

    let st = state.lock().unwrap();
    assert_eq!(st.last_usage_query.get("topItems").map(String::as_str), Some("1"));
    assert_eq!(st.last_usage_query.get("includeText").map(String::as_str), Some("false"));
    assert_eq!(st.session_calls, 2, "must verify session before and after upstream read");

    assert_eq!(body["sessionId"], "ses_ok");
    assert_eq!(body["throughSeq"], 12);
    assert_eq!(body["compacted"], true);
    assert_eq!(body["compactionCount"], 2);
    assert_eq!(body["estimatedTotal"], 42000);
    assert_eq!(body["window"]["measured"], 41500);
    assert_eq!(body["window"]["limit"], 200000);
    assert_eq!(body["window"]["compactionTrigger"], 180000);
    assert_eq!(body["window"]["reserve"], 20000);
    assert_eq!(body["window"]["lastOutput"], 1200);
    assert_eq!(body["window"]["lastReasoning"], 300);
    assert!(body["window"].get("model").is_none());
    assert_eq!(body["cache"]["misses"], 3);
    assert_eq!(body["buckets"].as_array().unwrap().len(), 2);
    assert_eq!(body["buckets"][1]["id"], "future_category");
    assert_eq!(body["steps"][1]["delta"], -5000);

    // Stripped fields must never leak in the projected JSON.
    assert!(body.get("prompt").is_none());
    assert!(body.get("media").is_none());
    let serialized = body.to_string();
    for forbidden in [
        "secret-sys",
        "SECRET",
        "TOOL_BODY",
        "secret/path.rs",
        "secret user prompt",
        "\"system\"",
        "\"tools\"",
        "\"items\"",
        "\"messageID\"",
    ] {
        assert!(!serialized.contains(forbidden), "unexpected leak of {forbidden} in {serialized}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn rejects_query_params_invalid_ids_carriers_and_foreign_sessions() {
    let foreign = dunce::canonicalize(crate::shared::test_dir("ctx-usage-foreign")).unwrap();
    let foreign_str = foreign.to_string_lossy().into_owned();
    let (app, wid, dir, state) = setup_fixture("ctx-usage-guards", |d| {
        d.session_dir = foreign_str;
    })
    .await;

    for q in ["includeText=true", ""] {
        let (status, cc, _) = call_route(app.clone(), &wid.to_string(), "ses_ok", Some(q)).await;
        assert_eq!(status, Status::BAD_REQUEST, "query {q:?}");
        assert_eq!(cc.as_deref(), Some("no-store"));
    }

    let (status, _, _) = call_route(app.clone(), &wid.to_string(), "ses_cn_schedule_1", None).await;
    assert_eq!(status, Status::FORBIDDEN);

    let (status, _, _) = call_route(app.clone(), &wid.to_string(), "bad/id", None).await;
    assert_eq!(status, Status::BAD_REQUEST);

    let (status, _, body) = call_route(app.clone(), &Uuid::new_v4().to_string(), "ses_ok", None).await;
    assert_eq!(status, Status::NOT_FOUND);
    assert_eq!(body["error"], "Workspace not found");

    // Foreign session location is rejected with 403 before calling context/usage.
    let (status, _, _) = call_route(app, &wid.to_string(), "ses_ok", None).await;
    assert_eq!(status, Status::FORBIDDEN);
    assert_eq!(state.lock().unwrap().usage_calls, 0);

    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&foreign);
}

#[tokio::test]
async fn maps_capability_absence_vs_missing_session_mismatch_and_oversized_caps() {
    // 2.4.2-style 404 route missing (without SessionNotFoundError tag) -> 501 unsupported.
    let (app, wid, dir, _) = setup_fixture("ctx-usage-242", |d| {
        d.usage_status = Status::NOT_FOUND;
        d.usage_body = json!({ "error": "Not Found" });
    })
    .await;
    let (status, _, body) = call_route(app, &wid.to_string(), "ses_ok", None).await;
    assert_eq!(status, Status::NOT_IMPLEMENTED);
    assert_eq!(body["code"], "unsupported");
    let _ = std::fs::remove_dir_all(&dir);

    // SessionNotFoundError on context/usage -> 404 "Session not found" (distinct from 501).
    let (app, wid, dir, _) = setup_fixture("ctx-usage-noses", |d| {
        d.usage_status = Status::NOT_FOUND;
        d.usage_body = json!({ "_tag": "SessionNotFoundError", "sessionID": "ses_ok", "message": "gone" });
    })
    .await;
    let (status, _, body) = call_route(app, &wid.to_string(), "ses_ok", None).await;
    assert_eq!(status, Status::NOT_FOUND);
    assert_eq!(body["error"], "Session not found");
    let _ = std::fs::remove_dir_all(&dir);

    // Mismatched sessionID in response -> 502.
    let (app, wid, dir, _) = setup_fixture("ctx-usage-mismatch", |d| {
        d.usage_body = sample_upstream("ses_other");
    })
    .await;
    let (status, _, _) = call_route(app, &wid.to_string(), "ses_ok", None).await;
    assert_eq!(status, Status::BAD_GATEWAY);
    let _ = std::fs::remove_dir_all(&dir);

    // Oversized steps (> 256) -> 413 too_large.
    let (app, wid, dir, _) = setup_fixture("ctx-usage-steps", |d| {
        let mut payload = sample_upstream("ses_ok");
        payload["data"]["steps"] =
            Value::Array((0..257).map(|i| json!({ "seq": i, "prompt": 100, "delta": 10 })).collect());
        d.usage_body = payload;
    })
    .await;
    let (status, _, body) = call_route(app, &wid.to_string(), "ses_ok", None).await;
    assert_eq!(status, Status::PAYLOAD_TOO_LARGE);
    assert_eq!(body["code"], "too_large");
    let _ = std::fs::remove_dir_all(&dir);

    // Oversized wire body (> 2 MiB) -> 413 too_large.
    let (app, wid, dir, _) = setup_fixture("ctx-usage-bytes", |d| {
        d.raw_usage_body = Some(format!("{{\"data\":{{\"pad\":\"{}\"}}}}", "x".repeat(2 * 1024 * 1024 + 64)));
    })
    .await;
    let (status, _, body) = call_route(app, &wid.to_string(), "ses_ok", None).await;
    assert_eq!(status, Status::PAYLOAD_TOO_LARGE);
    assert_eq!(body["code"], "too_large");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn fails_closed_on_post_io_toctou_session_move_or_workspace_close() {
    let foreign = dunce::canonicalize(crate::shared::test_dir("ctx-usage-toctou-foreign")).unwrap();
    let foreign_str = foreign.to_string_lossy().into_owned();

    // Session moved mid-flight -> 403.
    let (app, wid, dir, _) = setup_fixture("ctx-usage-toctou-move", |d| {
        d.second_session_dir = Some(foreign_str);
    })
    .await;
    let (status, _, _) = call_route(app, &wid.to_string(), "ses_ok", None).await;
    assert_eq!(status, Status::FORBIDDEN);
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&foreign);

    // Workspace closed mid-flight -> 404 "Workspace not found".
    let (app, wid, dir, _) = setup_fixture("ctx-usage-toctou-close", |d| {
        d.remove_workspace_on_usage = true;
    })
    .await;
    let (status, _, body) = call_route(app, &wid.to_string(), "ses_ok", None).await;
    assert_eq!(status, Status::NOT_FOUND);
    assert_eq!(body["error"], "Workspace not found");
    let _ = std::fs::remove_dir_all(&dir);
}
