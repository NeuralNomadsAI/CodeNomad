use super::{Harness, Principal};
use axum::{
    Json, Router,
    body::Body,
    extract::{Request, State},
    http::StatusCode,
    response::IntoResponse,
    routing::any,
};
use serde_json::{Value, json};
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio_util::sync::CancellationToken;

async fn page(h: &Harness) -> Value {
    let mut req = Request::builder()
        .uri(format!("{}/api/session/active?paginated=1", h.ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    req.extensions_mut().insert(Principal(CancellationToken::new()));
    let reply = crate::opencode::proxy::relay(State(h.app.clone()), req).await.unwrap();
    assert_eq!(reply.status(), StatusCode::OK);
    serde_json::from_slice(&axum::body::to_bytes(reply.into_body(), usize::MAX).await.unwrap()).unwrap()
}

#[tokio::test]
async fn active_sessions_paged_reads_fresh_activity_and_scoped_placements_without_points() {
    let h = Harness::new("active-paged-fresh", false, false).await;
    let active_reads = Arc::new(AtomicUsize::new(0));
    let catalogue_reads = Arc::new(AtomicUsize::new(0));
    let checkout_checks = Arc::new(AtomicUsize::new(0));
    crate::opencode::proxy::active_sessions::set_test_proof_hook(
        h.id,
        Some(Arc::new({
            let checks = checkout_checks.clone();
            move |_| {
                checks.fetch_add(1, Ordering::SeqCst);
            }
        })),
    );
    let router = Router::new().fallback(any({
        let (reads, lists, root, app) =
            (active_reads.clone(), catalogue_reads.clone(), h.fixture.root.clone(), h.app.clone());
        move |req: Request<Body>| {
            let (reads, lists, root, app) = (reads.clone(), lists.clone(), root.clone(), app.clone());
            async move {
                match req.uri().path() {
                    "/api/session/active" => {
                        if reads.fetch_add(1, Ordering::SeqCst) == 2 {
                            return Json(json!({"data":{}})).into_response();
                        }
                        let mut data: serde_json::Map<_, _> =
                            (0..100).map(|id| (format!("ses_{id:03}"), json!({"type":"running"}))).collect();
                        data.insert("ses_other".to_owned(), json!({"type":"running"}));
                        Json(json!({"data":data})).into_response()
                    }
                    "/api/session" => {
                        let query: std::collections::HashMap<_, _> =
                            url::form_urlencoded::parse(req.uri().query().unwrap().as_bytes()).into_owned().collect();
                        assert_eq!(query.get("directory").map(String::as_str), root.to_str());
                        if lists.fetch_add(1, Ordering::SeqCst) == 1 {
                            app.note_session_placement_change(Some("ses_005"));
                        }
                        let rows: Vec<_> = (0..100)
                            .map(|id| json!({"id":format!("ses_{id:03}"),"location":{"directory":root}}))
                            .collect();
                        Json(json!({"data":rows,"cursor":{}})).into_response()
                    }
                    path if path.starts_with("/api/session/") => panic!("unexpected native point read: {path}"),
                    _ => StatusCode::NOT_IMPLEMENTED.into_response(),
                }
            }
        }
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    h.app.native.replace_test_endpoint(listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    let first = page(&h).await;
    assert_eq!(first["data"].as_object().unwrap().len(), 100, "{first}");
    assert!(first["data"].get("ses_other").is_none());
    assert!(first.get("incomplete").is_none());
    let moved = page(&h).await;
    assert_eq!(moved["data"].as_object().unwrap().len(), 99, "{moved}");
    assert!(moved["data"].get("ses_005").is_none());
    assert_eq!(moved["incomplete"], true);
    let idle = page(&h).await;
    assert_eq!(idle["data"], json!({}));
    assert!(idle.get("incomplete").is_none());
    assert_eq!(active_reads.load(Ordering::SeqCst), 3);
    assert_eq!(catalogue_reads.load(Ordering::SeqCst), 2);
    assert_eq!(checkout_checks.load(Ordering::SeqCst), 2);
    crate::opencode::proxy::active_sessions::set_test_proof_hook(h.id, None);
    server.abort();
}

#[tokio::test]
async fn active_sessions_paged_deadline_keeps_rows_proved_before_slow_continuation() {
    let h = Harness::new("active-paged-deadline", false, false).await;
    crate::opencode::proxy::active_sessions::set_test_budgets(
        h.id,
        Some(crate::opencode::proxy::active_sessions::ActiveBudgets {
            page: Duration::from_secs(2),
            ..Default::default()
        }),
    );
    let root = h.fixture.root.clone();
    let router = Router::new().fallback(any(move |req: Request<Body>| {
        let root = root.clone();
        async move {
            match req.uri().path() {
                "/api/session/active" => {
                    Json(json!({"data":{"ses_first":{"type":"running"},"ses_late":{"type":"running"}}})).into_response()
                }
                "/api/session" if req.uri().query() == Some("cursor=slow") => std::future::pending().await,
                "/api/session" => {
                    Json(json!({"data":[{"id":"ses_first","location":{"directory":root}}],"cursor":{"next":"slow"}}))
                        .into_response()
                }
                path if path.starts_with("/api/session/") => panic!("unexpected native point read: {path}"),
                _ => StatusCode::NOT_IMPLEMENTED.into_response(),
            }
        }
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    h.app.native.replace_test_endpoint(listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let snapshot = tokio::time::timeout(Duration::from_secs(3), page(&h)).await.unwrap();
    assert_eq!(snapshot["data"], json!({"ses_first":{"type":"running"}}));
    assert_eq!(snapshot["incomplete"], true);
    crate::opencode::proxy::active_sessions::set_test_budgets(h.id, None);
    server.abort();
}

#[tokio::test]
async fn active_sessions_paged_cold_scope_validates_root_and_registered_first_before_refresh() {
    let h = Harness::new("active-paged-cold-scope", true, true).await;
    let root = h.ws.path.clone();
    let linked = h.linked.clone().unwrap();
    let refreshes = Arc::new(AtomicUsize::new(0));
    let worktree_lists = Arc::new(AtomicUsize::new(0));
    let phase = Arc::new(AtomicUsize::new(0));
    let router = Router::new().fallback(any({
        let (root, linked, refreshes, worktree_lists, phase) =
            (root.clone(), linked.clone(), refreshes.clone(), worktree_lists.clone(), phase.clone());
        move |req: Request<Body>| {
            let (root, linked, refreshes, worktree_lists, phase) =
                (root.clone(), linked.clone(), refreshes.clone(), worktree_lists.clone(), phase.clone());
            async move {
                match (req.method().clone(), req.uri().path()) {
                    (axum::http::Method::GET, "/api/location") => Json(json!({
                        "directory": root,
                        "project": {"id": "project_cold_scope", "directory": root, "canonical": root}
                    }))
                    .into_response(),
                    (axum::http::Method::POST, "/api/worktree/refresh") => {
                        refreshes.fetch_add(1, Ordering::SeqCst);
                        StatusCode::NO_CONTENT.into_response()
                    }
                    (axum::http::Method::GET, "/api/worktree") => {
                        worktree_lists.fetch_add(1, Ordering::SeqCst);
                        let p = phase.load(Ordering::SeqCst);
                        let list = if p == 2 && refreshes.load(Ordering::SeqCst) == 0 {
                            json!([{"directory": root}])
                        } else {
                            json!([{"directory": root}, {"directory": linked}])
                        };
                        Json(list).into_response()
                    }
                    (axum::http::Method::GET, "/api/session/active") => {
                        let p = phase.load(Ordering::SeqCst);
                        let data = if p == 0 {
                            json!({"ses_root": {"type": "running"}})
                        } else {
                            json!({"ses_root": {"type": "running"}, "ses_linked": {"type": "running"}})
                        };
                        Json(json!({"data": data})).into_response()
                    }
                    (axum::http::Method::GET, "/api/session") => {
                        let p = phase.load(Ordering::SeqCst);
                        let rows = if p == 0 {
                            json!([{"id": "ses_root", "projectID": "project_cold_scope", "location": {"directory": root}}])
                        } else {
                            json!([
                                {"id": "ses_root", "projectID": "project_cold_scope", "location": {"directory": root}},
                                {"id": "ses_linked", "projectID": "project_cold_scope", "location": {"directory": linked}}
                            ])
                        };
                        Json(json!({"data": rows, "cursor": {}})).into_response()
                    }
                    _ => StatusCode::NOT_IMPLEMENTED.into_response(),
                }
            }
        }
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    h.app.native.replace_test_endpoint(listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    // Phase 0: cold cache + only root active session -> no worktree list or refresh.
    let root_only = page(&h).await;
    assert_eq!(root_only["data"], json!({"ses_root": {"type": "running"}}));
    assert!(root_only.get("incomplete").is_none());
    assert_eq!(worktree_lists.load(Ordering::SeqCst), 0);
    assert_eq!(refreshes.load(Ordering::SeqCst), 0);

    // Phase 1: cold cache + registered linked worktree -> ReadMode::Registered succeeds without refresh.
    phase.store(1, Ordering::SeqCst);
    let registered = page(&h).await;
    assert_eq!(registered["data"].as_object().unwrap().len(), 2, "{registered}");
    assert!(registered.get("incomplete").is_none());
    assert_eq!(worktree_lists.load(Ordering::SeqCst), 1);
    assert_eq!(refreshes.load(Ordering::SeqCst), 0);

    // Phase 2: unregistered linked worktree -> misses Registered, falls back to Validated refresh and admits row.
    crate::worktrees::inventory::invalidate(&h.app);
    phase.store(2, Ordering::SeqCst);
    let refreshed = page(&h).await;
    assert_eq!(refreshed["data"].as_object().unwrap().len(), 2, "{refreshed}");
    assert!(refreshed.get("incomplete").is_none());
    assert_eq!(refreshes.load(Ordering::SeqCst), 1);

    server.abort();
}
