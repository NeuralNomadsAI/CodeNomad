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

use crate::{App, Workspace, auth::Principal, search::query::number};

use super::{
    DAY, DAY_F64, cache,
    query::{query, strict, timezone},
    read, validate,
};

fn base_stats(from: u64, to: u64, tools: Value) -> Value {
    let tokens = json!({ "input": 10, "output": 5, "reasoning": 0, "cache": { "read": 1, "write": 2 } });
    json!({
        "range": { "from": from, "to": to },
        "sessions": 2,
        "subagents": 1,
        "prompts": 3,
        "steps": 4,
        "tokens": tokens,
        "cost": 0.25,
        "tools": tools,
        "activeDays": 1,
        "streak": 1,
        "models": [{
            "model": { "providerID": "anthropic", "id": "claude-sonnet" },
            "steps": 4,
            "tokens": tokens,
            "cost": 0.25
        }],
        "activity": [{ "date": "2026-12-21", "steps": 4 }]
    })
}

struct FakeDaemon {
    root_dir: String,
    project_id: String,
    location_calls: usize,
    stats_calls: usize,
    last_stats_query: HashMap<String, String>,
    stats_status: Status,
    stats_body: Value,
    raw_stats_body: Option<String>,
    remove_workspace_on_stats: bool,
    wid: Uuid,
    app_slot: Option<Arc<App>>,
}

async fn setup_fixture(
    tag: &str,
    project_id: &str,
    stats_status: Status,
    stats_body: Value,
    raw_stats_body: Option<String>,
    remove_workspace_on_stats: bool,
) -> (Arc<App>, Uuid, std::path::PathBuf, Arc<Mutex<FakeDaemon>>) {
    let dir = dunce::canonicalize(crate::shared::test_dir(tag)).unwrap();
    let dir_str = dir.to_string_lossy().into_owned();
    let wid = Uuid::new_v4();
    let state = Arc::new(Mutex::new(FakeDaemon {
        root_dir: dir_str.clone(),
        project_id: project_id.to_owned(),
        location_calls: 0,
        stats_calls: 0,
        last_stats_query: HashMap::new(),
        stats_status,
        stats_body,
        raw_stats_body,
        remove_workspace_on_stats,
        wid,
        app_slot: None,
    }));

    let config_dir = dir_str.clone();
    let router = Router::new()
        .route(
            "/api/config",
            get(move || {
                let d = config_dir.clone();
                async move { Json(json!([{ "type": "directory", "path": d }])) }
            }),
        )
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
            "/api/experimental/session/stats",
            get(move |State(st): State<Arc<Mutex<FakeDaemon>>>, Query(q): Query<HashMap<String, String>>| async move {
                let (status, body, raw) = {
                    let mut g = st.lock().unwrap();
                    g.stats_calls += 1;
                    g.last_stats_query = q;
                    if g.remove_workspace_on_stats
                        && let Some(app) = &g.app_slot
                    {
                        app.inner.lock().unwrap().workspaces.retain(|w| w.id != g.wid);
                    }
                    (g.stats_status, g.stats_body.clone(), g.raw_stats_body.clone())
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

async fn call_read(app: Arc<App>, wid: &str, raw_query: Option<&str>) -> (Status, Option<String>, Value) {
    call_read_with_principal(app, wid, raw_query, Principal(tokio_util::sync::CancellationToken::new())).await
}

async fn call_read_with_principal(
    app: Arc<App>,
    wid: &str,
    raw_query: Option<&str>,
    principal: Principal,
) -> (Status, Option<String>, Value) {
    let resp =
        read(State(app), Route(wid.to_owned()), RawQuery(raw_query.map(str::to_owned)), Extension(principal)).await;
    let status = resp.status();
    let cache_control = resp.headers().get(header::CACHE_CONTROL).and_then(|v| v.to_str().ok()).map(str::to_owned);
    let bytes = axum::body::to_bytes(resp.into_body(), 4 * 1024 * 1024).await.unwrap();
    let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, cache_control, body)
}

#[test]
fn queries_are_strict_and_coerced() {
    let fields = query(Some("from=0x10&to=+20&timezone=Europe%2FParis"));
    assert_eq!(
        strict(&fields, &["from", "to", "timezone"]).unwrap(),
        [Some("0x10"), Some(" 20"), Some("Europe/Paris")]
    );
    assert!(strict(&query(Some("from=1&from=2")), &["from"]).is_none());
    assert!(strict(&query(Some("other=1")), &["from"]).is_none());
    assert_eq!(number("0x10"), 16.0);
    assert!(timezone(Some("europe/paris")).is_some() && timezone(Some("Mars/Base")).is_none());
}

#[test]
fn audit_prefs_stats_cache_rejects_fractional_session_counts() {
    let cached = json!({
        "identity": "a".repeat(64), "days": 7, "timezone": "UTC",
        "snapshot": { "scope": "service", "stats": {
            "range": { "from": 0, "to": 604_800_000 }, "tools": { "mode": "none" },
            "sessions": 1.5, "subagents": 0, "prompts": 2, "steps": 2, "cost": 0.5,
            "tokens": { "input": 1, "output": 2, "reasoning": 0, "cache": { "read": 0, "write": 0 } },
            "activeDays": 1, "streak": 1, "models": [], "activity": []
        }}
    });
    assert!(cache::entry(&cached).is_none());
}

#[test]
fn snapshots_keep_the_schema_fields_only() {
    let tokens = json!({ "input": 1, "output": 2, "reasoning": 0, "cache": { "read": 0, "write": 0 }, "extra": 1 });
    let stats = json!({
        "range": { "from": 0, "to": 7.0 * DAY_F64 }, "sessions": 1, "subagents": 0, "prompts": 2,
        "steps": 3, "tokens": tokens, "cost": 0.5, "tools": { "mode": "none" }, "activeDays": 1, "streak": 1,
        "models": [{ "model": { "providerID": "p", "id": "m" }, "steps": 3, "tokens": tokens, "cost": 0.5 }],
        "activity": [{ "date": "2026-11-20", "steps": 3 }], "projects": []
    });
    let parsed = cache::snapshot(&json!({ "scope": "service", "stats": stats, "owner": "x" })).unwrap();
    assert!(parsed.get("owner").is_none() && parsed["stats"].get("projects").is_none());
    assert!(parsed["stats"]["tokens"].get("extra").is_none());
    let make_entry = |days| {
        cache::entry(&json!({
            "identity": "a".repeat(64), "days": days, "timezone": "Europe/Paris", "snapshot": parsed
        }))
    };
    assert!(make_entry(7).is_some() && make_entry(30).is_none());
    assert!(cache::snapshot(&json!({ "scope": "project", "projectId": "p1", "stats": stats })).is_none());
    for broken in [
        json!({ "activity": [{ "date": "2026-1-20", "steps": 3 }] }),
        json!({ "cost": -1 }),
        json!({ "tools": { "mode": "all" } }),
        json!({ "tools": { "mode": "summary", "totals": { "calls": 0, "succeeded": 0, "failed": 0, "unfinished": 0 } } }),
    ] {
        let mut s = stats.clone();
        for (key, value) in broken.as_object().unwrap() {
            s[key] = value.clone();
        }
        assert!(cache::snapshot(&json!({ "scope": "service", "stats": s })).is_none());
    }
}

#[tokio::test]
async fn scope_project_resolves_root_project_and_never_accepts_caller_project_id() {
    let to = 1_800_000_000_000u64;
    let from = to - 7 * DAY;
    let detail_tools = json!({
        "mode": "detail",
        "totals": { "calls": 3, "succeeded": 2, "failed": 1, "unfinished": 0 },
        "usage": [
            { "name": "read", "calls": 2, "succeeded": 2, "failed": 0, "unfinished": 0, "durationP50": 12.5 },
            { "name": "edit", "calls": 1, "succeeded": 0, "failed": 1, "unfinished": 0 }
        ]
    });
    let (app, wid, dir, state) = setup_fixture(
        "usage-project-detail",
        "dir_non_vcs_hash_123",
        Status::OK,
        json!({ "data": base_stats(from, to, detail_tools) }),
        None,
        false,
    )
    .await;

    // Caller-supplied project/projectID must be refused with 403 before any upstream call.
    for forbidden in [
        format!("from={from}&to={to}&timezone=UTC&project=other"),
        format!("from={from}&to={to}&timezone=UTC&scope=project&projectID=other"),
        format!("from={from}&to={to}&timezone=UTC&scope=project&projectId=other"),
        format!("from={from}&to={to}&timezone=UTC&location[project_id]=other"),
        format!("from={from}&to={to}&timezone=UTC&location[project][id]=other"),
    ] {
        let (status, cc, _) = call_read(app.clone(), &wid.to_string(), Some(&forbidden)).await;
        assert_eq!(status, Status::FORBIDDEN);
        assert_eq!(cc.as_deref(), Some("no-store"));
    }
    assert_eq!(state.lock().unwrap().stats_calls, 0);

    // Filtered read with scope=project and tools=detail succeeds and resolves root project server-side.
    let q = format!("from={from}&to={to}&timezone=UTC&scope=project&tools=detail");
    let (status, cc, body) = call_read(app.clone(), &wid.to_string(), Some(&q)).await;
    assert_eq!(status, Status::OK);
    assert_eq!(cc.as_deref(), Some("no-store"));
    assert_eq!(body["scope"], "project");
    assert_eq!(body["projectId"], "dir_non_vcs_hash_123");
    assert_eq!(body["stats"]["tools"]["mode"], "detail");
    assert_eq!(body["stats"]["tools"]["totals"]["calls"], 3);
    assert_eq!(body["stats"]["tools"]["usage"].as_array().unwrap().len(), 2);
    assert_eq!(body["stats"]["tools"]["usage"][0]["durationP50"], 12.5);
    assert!(body["stats"]["tools"]["usage"][1].get("durationP50").is_none());

    let daemon = state.lock().unwrap();
    assert_eq!(daemon.location_calls, 1);
    assert_eq!(daemon.stats_calls, 1);
    assert_eq!(daemon.last_stats_query.get("project").map(String::as_str), Some("dir_non_vcs_hash_123"));
    assert_eq!(daemon.last_stats_query.get("tools").map(String::as_str), Some("detail"));
    drop(daemon);

    // Filtered read must NOT write to global state.yaml display cache or saved period selections.
    assert!(app.settings.owner(crate::settings::Kind::State, "ui").get("serviceUsage").is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn scope_project_refuses_literal_global_without_falling_back_to_service() {
    let to = 1_800_000_000_000u64;
    let from = to - 7 * DAY;
    let (app, wid, dir, state) = setup_fixture(
        "usage-project-global",
        "global",
        Status::OK,
        json!({ "data": base_stats(from, to, json!({ "mode": "none" })) }),
        None,
        false,
    )
    .await;

    let q = format!("from={from}&to={to}&timezone=UTC&scope=project");
    let (status, cc, body) = call_read(app.clone(), &wid.to_string(), Some(&q)).await;
    assert_eq!(status, Status::FORBIDDEN);
    assert_eq!(cc.as_deref(), Some("no-store"));
    assert_eq!(body["code"], "global_scope_not_allowed");
    assert_eq!(state.lock().unwrap().location_calls, 1);
    assert_eq!(state.lock().unwrap().stats_calls, 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn tools_summary_zero_is_distinct_from_none_and_detail_ceiling_returns_413() {
    let to = 1_800_000_000_000u64;
    let from = to - 30 * DAY;
    let zero_summary = json!({
        "mode": "summary",
        "totals": { "calls": 0, "succeeded": 0, "failed": 0, "unfinished": 0 }
    });
    let (app, wid, dir, state) = setup_fixture(
        "usage-tools-zero-and-cap",
        "proj_alpha",
        Status::OK,
        json!({ "data": base_stats(from, to, zero_summary) }),
        None,
        false,
    )
    .await;

    let q = format!("from={from}&to={to}&timezone=UTC&scope=service&tools=summary");
    let (status, _, body) = call_read(app.clone(), &wid.to_string(), Some(&q)).await;
    assert_eq!(status, Status::OK);
    assert_eq!(body["scope"], "service");
    assert!(body.get("projectId").is_none());
    assert_eq!(body["stats"]["tools"]["mode"], "summary");
    assert_eq!(body["stats"]["tools"]["totals"]["calls"], 0);

    // Exceeding MAX_LIVE_TOOLS returns 413 too_large instead of truncating silently.
    let too_many_tools: Vec<Value> = (0..=validate::MAX_LIVE_TOOLS)
        .map(|i| json!({ "name": format!("tool_{i}"), "calls": 1, "succeeded": 1, "failed": 0, "unfinished": 0 }))
        .collect();
    state.lock().unwrap().stats_body = json!({
        "data": base_stats(from, to, json!({
            "mode": "detail",
            "totals": { "calls": too_many_tools.len(), "succeeded": too_many_tools.len(), "failed": 0, "unfinished": 0 },
            "usage": too_many_tools
        }))
    });
    let q_detail = format!("from={from}&to={to}&timezone=UTC&scope=service&tools=detail");
    let (status, _, body) = call_read(app.clone(), &wid.to_string(), Some(&q_detail)).await;
    assert_eq!(status, Status::PAYLOAD_TOO_LARGE);
    assert_eq!(body["code"], "too_large");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn rejects_over_366_days_and_filtered_restore_period_and_handles_toctou_and_unsupported() {
    let to = 1_800_000_000_000u64;
    let from = to - 7 * DAY;
    let (app, wid, dir, state) =
        setup_fixture("usage-guards", "proj_beta", Status::NOT_FOUND, json!({ "error": "not found" }), None, false)
            .await;

    // > 366 days refused with 400.
    let over_366 = format!("from={}&to={to}&timezone=UTC&scope=service&tools=none", to - 366 * DAY - 1);
    assert_eq!(call_read(app.clone(), &wid.to_string(), Some(&over_366)).await.0, Status::BAD_REQUEST);

    // restorePeriod=true cannot be combined with explicit scope/tools.
    let filtered_restore = format!("from={from}&to={to}&timezone=UTC&restorePeriod=true&scope=project");
    assert_eq!(call_read(app.clone(), &wid.to_string(), Some(&filtered_restore)).await.0, Status::BAD_REQUEST);

    // Cancelled principal fails with 401 before upstream I/O.
    let token = tokio_util::sync::CancellationToken::new();
    token.cancel();
    let q = format!("from={from}&to={to}&timezone=UTC&scope=service&tools=none");
    let (status, _, _) = call_read_with_principal(app.clone(), &wid.to_string(), Some(&q), Principal(token)).await;
    assert_eq!(status, Status::UNAUTHORIZED);
    assert_eq!(state.lock().unwrap().stats_calls, 0);

    // Upstream 404/405/501 maps to 501 unsupported.
    let (status, _, body) = call_read(app.clone(), &wid.to_string(), Some(&q)).await;
    assert_eq!(status, Status::NOT_IMPLEMENTED);
    assert_eq!(body["code"], "unsupported");

    // Workspace closed mid-flight returns 404 on post-I/O TOCTOU check.
    {
        let mut g = state.lock().unwrap();
        g.stats_status = Status::OK;
        g.stats_body = json!({ "data": base_stats(from, to, json!({ "mode": "none" })) });
        g.remove_workspace_on_stats = true;
    }
    let (status, _, _) = call_read(app.clone(), &wid.to_string(), Some(&q)).await;
    assert_eq!(status, Status::NOT_FOUND);

    let _ = std::fs::remove_dir_all(&dir);
}
