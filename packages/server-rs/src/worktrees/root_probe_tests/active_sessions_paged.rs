use super::{Harness, Principal, TempDir, git_fixture};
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
                        let list_call = lists.fetch_add(1, Ordering::SeqCst);
                        // Page 1 runs 3 calm-path catalogue passes (0..3); on Page 2's Step 2
                        // (list_call == 3), ses_005 moves out so Step 4 runs (list_call == 4).
                        let ses5_moved = list_call >= 4;
                        if list_call == 3 {
                            app.note_session_placement_change(Some("ses_005"));
                        }
                        let rows: Vec<_> = (0..100)
                            .filter(|&id| !(ses5_moved && id == 5))
                            .map(|id| json!({"id":format!("ses_{id:03}"),"location":{"directory":root}}))
                            .collect();
                        Json(json!({"data":rows,"cursor":{}})).into_response()
                    }
                    "/api/session/ses_other" => (
                        StatusCode::NOT_FOUND,
                        Json(json!({"_tag":"SessionNotFoundError","sessionID":"ses_other","message":"Session not found"})),
                    )
                        .into_response(),
                    "/api/session/ses_005" if lists.load(Ordering::SeqCst) >= 4 => (
                        StatusCode::NOT_FOUND,
                        Json(json!({"_tag":"SessionNotFoundError","sessionID":"ses_005","message":"Session not found"})),
                    )
                        .into_response(),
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
    assert!(moved.get("incomplete").is_none(), "{moved}");
    let idle = page(&h).await;
    assert_eq!(idle["data"], json!({}));
    assert!(idle.get("incomplete").is_none());
    assert_eq!(active_reads.load(Ordering::SeqCst), 3);
    // Page 1 runs 3 calm-path scoped catalogue passes (Step 2 + Step 5c forward/reverse), and
    // Page 2 runs 4 passes (Step 2, Step 4 after placement change, Step 5c forward/reverse).
    assert_eq!(catalogue_reads.load(Ordering::SeqCst), 7);
    assert_eq!(checkout_checks.load(Ordering::SeqCst), 2);
    crate::opencode::proxy::active_sessions::set_test_proof_hook(h.id, None);
    server.abort();
}

#[tokio::test]
async fn active_sessions_paged_deadline_keeps_rows_proved_before_slow_continuation() {
    let h = Harness::new("active-paged-deadline", false, false).await;
    // Warm Discovery inventory so the per-page budget arms after page 1 proves a row, matching dev.
    crate::worktrees::inventory::http_read(&h.app, &h.ws, crate::worktrees::inventory::ReadMode::Validated)
        .await
        .unwrap();
    assert!(crate::worktrees::is_inventory_warm(&h.app, &h.ws));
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
    assert!(
        snapshot["nextCursor"].as_str().is_some(),
        "catalogue timeout after proving ses_first must still issue nextCursor: {snapshot}"
    );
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

#[tokio::test]
async fn active_sessions_paged_recovers_session_updated_mid_scan_via_per_id_fallback() {
    let h = Harness::new("active-paged-mid-update", true, true).await;
    let root = h.ws.path.clone();
    let linked = h.linked.clone().unwrap();
    let per_id_calls = Arc::new(AtomicUsize::new(0));
    let router = Router::new().fallback(any({
        let (root, linked, per_id_calls) = (root.clone(), linked.clone(), per_id_calls.clone());
        move |req: Request<Body>| {
            let (root, linked, per_id_calls) = (root.clone(), linked.clone(), per_id_calls.clone());
            async move {
                match (req.method().clone(), req.uri().path()) {
                    (axum::http::Method::GET, "/api/location") => Json(json!({
                        "directory": root,
                        "project": {"id": "project_mid_update", "directory": root, "canonical": root}
                    }))
                    .into_response(),
                    (axum::http::Method::POST, "/api/worktree/refresh") => StatusCode::NO_CONTENT.into_response(),
                    (axum::http::Method::GET, "/api/worktree") => {
                        Json(json!([{"directory": root}, {"directory": linked}])).into_response()
                    }
                    (axum::http::Method::GET, "/api/session/active") => Json(json!({
                        "data": {
                            "ses_a_in_page": {"type": "running"},
                            "ses_mid_slipped": {"type": "running"},
                            "ses_z_in_page": {"type": "running"}
                        }
                    }))
                    .into_response(),
                    (axum::http::Method::GET, "/api/session") => {
                        // `ses_mid_slipped` (sorted in the middle, not last) updated mid-scan and jumped ahead of desc.
                        Json(json!({
                            "data": [
                                {"id": "ses_a_in_page", "projectID": "project_mid_update", "location": {"directory": root}},
                                {"id": "ses_z_in_page", "projectID": "project_mid_update", "location": {"directory": root}}
                            ],
                            "cursor": {"next": null}
                        }))
                        .into_response()
                    }
                    (axum::http::Method::GET, "/api/session/ses_mid_slipped") => {
                        per_id_calls.fetch_add(1, Ordering::SeqCst);
                        Json(json!({
                            "data": {"id": "ses_mid_slipped", "projectID": "project_mid_update", "location": {"directory": linked}}
                        }))
                        .into_response()
                    }
                    path => panic!("unexpected route {path:?}"),
                }
            }
        }
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    h.app.native.replace_test_endpoint(listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    let reply = page(&h).await;
    assert_eq!(reply["paginated"], json!(true));
    assert!(reply.get("incomplete").is_none(), "{reply}");
    assert!(reply["data"].get("ses_a_in_page").is_some(), "{reply}");
    assert!(reply["data"].get("ses_mid_slipped").is_some(), "{reply}");
    assert!(reply["data"].get("ses_z_in_page").is_some(), "{reply}");
    // Step 2 placement, Step 5c forward, and Step 5c reverse each check the uncovered middle
    // session per-ID on the calm path without point-reading catalogue-placed sessions.
    assert_eq!(per_id_calls.load(Ordering::SeqCst), 3);
    server.abort();
}

#[tokio::test]
async fn active_sessions_paged_handles_global_project_sessions_without_unscoped_global_scan() {
    let h = Harness::new("active-paged-global-proj", true, false).await;
    let root = h.ws.path.clone();
    let project_is_global = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let router = Router::new().fallback(any({
        let (root, project_is_global) = (root.clone(), project_is_global.clone());
        move |req: Request<Body>| {
            let (root, project_is_global) = (root.clone(), project_is_global.clone());
            async move {
                let global_repo = project_is_global.load(Ordering::SeqCst);
                match (req.method().clone(), req.uri().path()) {
                    (axum::http::Method::GET, "/api/location") => {
                        let pid = if global_repo { "global" } else { "project_git_repo" };
                        Json(json!({
                            "directory": root,
                            "project": {"id": pid, "directory": root, "canonical": root}
                        }))
                        .into_response()
                    }
                    (axum::http::Method::POST, "/api/worktree/refresh") => StatusCode::NO_CONTENT.into_response(),
                    (axum::http::Method::GET, "/api/worktree") => Json(json!([{"directory": root}])).into_response(),
                    (axum::http::Method::GET, "/api/session/active") => Json(json!({
                        "data": {"ses_pre_init": {"type": "running"}}
                    }))
                    .into_response(),
                    (axum::http::Method::GET, "/api/session") => {
                        let query = req.uri().query().unwrap_or_default();
                        assert!(
                            !query.contains("project=global"),
                            "must never scan project=global without a directory filter: {query}"
                        );
                        // Pre-git-init session has projectID "global", so project=project_git_repo omits it.
                        Json(json!({"data": [], "cursor": {"next": null}})).into_response()
                    }
                    (axum::http::Method::GET, "/api/session/ses_pre_init") => Json(json!({
                        "data": {"id": "ses_pre_init", "projectID": "global", "location": {"directory": root}}
                    }))
                    .into_response(),
                    _ => StatusCode::NOT_IMPLEMENTED.into_response(),
                }
            }
        }
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    h.app.native.replace_test_endpoint(listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    // 1. Session with projectID "global" in a Git workspace -> found via per-ID fallback.
    let pre_init = page(&h).await;
    assert_eq!(pre_init["paginated"], json!(true));
    assert!(pre_init.get("incomplete").is_none(), "{pre_init}");
    assert!(pre_init["data"].get("ses_pre_init").is_some(), "{pre_init}");

    // 2. Git repo whose native project is "global" -> skips unscoped global scan and resolves per-ID.
    crate::worktrees::inventory::invalidate(&h.app);
    project_is_global.store(true, Ordering::SeqCst);
    let global_repo = page(&h).await;
    assert_eq!(global_repo["paginated"], json!(true));
    assert!(global_repo.get("incomplete").is_none(), "{global_repo}");
    assert!(global_repo["data"].get("ses_pre_init").is_some(), "{global_repo}");

    server.abort();
}

#[tokio::test]
async fn active_sessions_paged_missing_git_falls_back_to_exact_root_per_id_path() {
    const CHILD_ENV: &str = "CNRS_TEST_MISSING_GIT_PAGED";
    if std::env::var_os(CHILD_ENV).is_none() {
        let dir = crate::shared::test_dir("active-paged-missing-git-bin");
        let empty_bin = dir.join("empty-bin");
        std::fs::create_dir_all(&empty_bin).unwrap();
        let mut child = tokio::process::Command::new(std::env::current_exe().unwrap());
        child
            .args(["--exact", "worktrees::root_probe_tests::active_sessions_paged::active_sessions_paged_missing_git_falls_back_to_exact_root_per_id_path"])
            .env(CHILD_ENV, "1")
            .env("PATH", &empty_bin)
            .kill_on_drop(true);
        #[cfg(windows)]
        child.creation_flags(0x0800_0000);
        let output = crate::shared::test_child_output(&mut child).await.unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }

    let h = Harness::new("active-paged-missing-git", false, false).await;
    let root = h.ws.path.clone();
    let router = Router::new().fallback(any({
        let root = root.clone();
        move |req: Request<Body>| {
            let root = root.clone();
            async move {
                match (req.method().clone(), req.uri().path()) {
                    (axum::http::Method::GET, "/api/session/active") => Json(json!({
                        "data": {"ses_root_only": {"type": "running"}}
                    }))
                    .into_response(),
                    (axum::http::Method::GET, "/api/session/ses_root_only") => Json(json!({
                        "data": {"id": "ses_root_only", "projectID": "global", "location": {"directory": root}}
                    }))
                    .into_response(),
                    _ => StatusCode::NOT_IMPLEMENTED.into_response(),
                }
            }
        }
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    h.app.native.replace_test_endpoint(listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    let reply = page(&h).await;
    assert_eq!(reply["paginated"], json!(true));
    assert!(reply.get("incomplete").is_none(), "MissingGit must fall back to exact-root per-ID path: {reply}");
    assert!(reply["data"].get("ses_root_only").is_some(), "{reply}");
    server.abort();
}

#[tokio::test]
async fn active_sessions_paged_fails_closed_when_final_proof_exceeds_deadline() {
    let h = Harness::new("active-paged-final-deadline", false, false).await;
    let root = h.ws.path.clone();
    crate::opencode::proxy::active_sessions::set_test_budgets(
        h.id,
        Some(crate::opencode::proxy::active_sessions::ActiveBudgets {
            total: Duration::from_millis(600),
            publication_reserve: Duration::from_millis(300),
            final_proof_reserve: Duration::from_millis(200),
            page: Duration::from_millis(300),
        }),
    );
    crate::opencode::proxy::active_sessions::set_test_proof_hook(
        h.id,
        Some(Arc::new(|_| {
            // Exceed the final proof reserve during Step 5b proof.live -> must fail closed with 502.
            std::thread::sleep(Duration::from_millis(700));
        })),
    );
    let router = Router::new().fallback(any({
        let root = root.clone();
        move |req: Request<Body>| {
            let root = root.clone();
            async move {
                match (req.method().clone(), req.uri().path()) {
                    (axum::http::Method::GET, "/api/session/active") => {
                        Json(json!({"data": {"ses_root": {"type": "running"}}})).into_response()
                    }
                    (axum::http::Method::GET, "/api/session") => Json(json!({
                        "data": [{"id": "ses_root", "location": {"directory": root}}],
                        "cursor": {"next": null}
                    }))
                    .into_response(),
                    _ => StatusCode::NOT_IMPLEMENTED.into_response(),
                }
            }
        }
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    h.app.native.replace_test_endpoint(listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    let mut req = Request::builder()
        .uri(format!("{}/api/session/active?paginated=1", h.ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    req.extensions_mut().insert(Principal(CancellationToken::new()));
    let err = crate::opencode::proxy::relay(State(h.app.clone()), req).await.unwrap_err();
    assert_eq!(err.0, StatusCode::BAD_GATEWAY, "final proof timeout must fail closed with 502");

    crate::opencode::proxy::active_sessions::set_test_proof_hook(h.id, None);
    crate::opencode::proxy::active_sessions::set_test_budgets(h.id, None);
    server.abort();
}

#[tokio::test]
async fn active_sessions_paged_cold_git_does_not_arm_page_budget_before_page2_linked_scan() {
    let h = Harness::new("active-paged-cold-p2-linked", true, true).await;
    let root = h.ws.path.clone();
    let linked = h.linked.clone().unwrap();
    assert!(!crate::worktrees::is_inventory_warm(&h.app, &h.ws));
    crate::opencode::proxy::active_sessions::set_test_budgets(
        h.id,
        Some(crate::opencode::proxy::active_sessions::ActiveBudgets {
            total: Duration::from_secs(4),
            publication_reserve: Duration::from_millis(500),
            final_proof_reserve: Duration::from_millis(200),
            page: Duration::from_millis(250),
        }),
    );
    let router = Router::new().fallback(any({
        let (root, linked) = (root.clone(), linked.clone());
        move |req: Request<Body>| {
            let (root, linked) = (root.clone(), linked.clone());
            async move {
                match (req.method().clone(), req.uri().path()) {
                    (axum::http::Method::GET, "/api/location") => Json(json!({
                        "directory": root,
                        "project": {"id": "project_cold_p2", "directory": root, "canonical": root}
                    }))
                    .into_response(),
                    (axum::http::Method::POST, "/api/worktree/refresh") => StatusCode::NO_CONTENT.into_response(),
                    (axum::http::Method::GET, "/api/worktree") => {
                        // Exceed the 250 ms page budget so arming the budget on cold page 1 would drop ses_linked.
                        tokio::time::sleep(Duration::from_millis(450)).await;
                        Json(json!([{"directory": root}, {"directory": linked}])).into_response()
                    }
                    (axum::http::Method::GET, "/api/session/active") => Json(json!({
                        "data": {"ses_root": {"type": "running"}, "ses_linked": {"type": "running"}}
                    }))
                    .into_response(),
                    (axum::http::Method::GET, "/api/session") if req.uri().query() == Some("cursor=p2") => Json(json!({
                        "data": [{"id": "ses_linked", "projectID": "project_cold_p2", "location": {"directory": linked}}],
                        "cursor": {"next": null}
                    }))
                    .into_response(),
                    (axum::http::Method::GET, "/api/session") => Json(json!({
                        "data": [{"id": "ses_root", "projectID": "project_cold_p2", "location": {"directory": root}}],
                        "cursor": {"next": "p2"}
                    }))
                    .into_response(),
                    _ => StatusCode::NOT_IMPLEMENTED.into_response(),
                }
            }
        }
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    h.app.native.replace_test_endpoint(listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    let reply = page(&h).await;
    assert_eq!(reply["paginated"], json!(true));
    assert!(reply.get("incomplete").is_none(), "cold page 2 linked scan must finish without truncation: {reply}");
    assert!(reply["data"].get("ses_root").is_some(), "{reply}");
    assert!(reply["data"].get("ses_linked").is_some(), "{reply}");
    // Only the Discovery lane counts as warm for arming the page budget, matching dev.
    assert!(!crate::worktrees::is_inventory_warm(&h.app, &h.ws));

    crate::opencode::proxy::active_sessions::set_test_budgets(h.id, None);
    server.abort();
}

#[tokio::test]
async fn active_sessions_paged_catches_oob_move_after_placement_and_inflight_brokered_move() {
    use std::sync::atomic::AtomicBool;

    let h = Harness::new("active-paged-oob-brokered", true, true).await;
    let root = h.ws.path.clone();
    let linked = h.linked.clone().unwrap();
    let foreign = h._dir.0.join("foreign-oob");
    std::fs::create_dir_all(&foreign).unwrap();
    let foreign = dunce::canonicalize(&foreign).unwrap();

    let oob_moved = Arc::new(AtomicBool::new(false));
    let move_after_first_list = Arc::new(AtomicBool::new(false));
    let force_step4 = Arc::new(AtomicBool::new(false));
    let list_calls = Arc::new(AtomicUsize::new(0));
    let router = Router::new().fallback(any({
        let (root, linked, foreign, oob_moved, move_after_first_list, force_step4, list_calls, app) = (
            root.clone(),
            linked.clone(),
            foreign.clone(),
            oob_moved.clone(),
            move_after_first_list.clone(),
            force_step4.clone(),
            list_calls.clone(),
            h.app.clone(),
        );
        move |req: Request<Body>| {
            let (root, linked, foreign, oob_moved, move_after_first_list, force_step4, list_calls, app) = (
                root.clone(),
                linked.clone(),
                foreign.clone(),
                oob_moved.clone(),
                move_after_first_list.clone(),
                force_step4.clone(),
                list_calls.clone(),
                app.clone(),
            );
            async move {
                match (req.method().clone(), req.uri().path()) {
                    (axum::http::Method::GET, "/api/location") => Json(json!({
                        "directory": root,
                        "project": {"id": "project_oob", "directory": root, "canonical": root}
                    }))
                    .into_response(),
                    (axum::http::Method::POST, "/api/worktree/refresh") => StatusCode::NO_CONTENT.into_response(),
                    (axum::http::Method::GET, "/api/worktree") => {
                        Json(json!([{"directory": root}, {"directory": linked}])).into_response()
                    }
                    (axum::http::Method::GET, "/api/session/active") => Json(json!({
                        "data": {"ses_root": {"type": "running"}, "ses_linked": {"type": "running"}}
                    }))
                    .into_response(),
                    (axum::http::Method::GET, "/api/session") => {
                        let call = list_calls.fetch_add(1, Ordering::SeqCst);
                        if force_step4.load(Ordering::SeqCst) && call == 0 {
                            app.note_session_placement_change(Some("ses_root"));
                        }
                        if move_after_first_list.load(Ordering::SeqCst) && call >= 1 {
                            oob_moved.store(true, Ordering::SeqCst);
                        }
                        let linked_dir = if oob_moved.load(Ordering::SeqCst) { &foreign } else { &linked };
                        Json(json!({
                            "data": [
                                {"id": "ses_root", "projectID": "project_oob", "location": {"directory": root}},
                                {"id": "ses_linked", "projectID": "project_oob", "location": {"directory": linked_dir}}
                            ],
                            "cursor": {"next": null}
                        }))
                        .into_response()
                    }
                    _ => StatusCode::NOT_IMPLEMENTED.into_response(),
                }
            }
        }
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    h.app.native.replace_test_endpoint(listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    // 1. Out-of-band move between Step 2 placement and Step 5c confirm-fwd (SSE withheld) falls
    //    back to Step 4 reconciliation and omits ses_linked.
    move_after_first_list.store(true, Ordering::SeqCst);
    let step4_reply = page(&h).await;
    assert!(step4_reply["data"].get("ses_root").is_some(), "{step4_reply}");
    assert!(
        step4_reply["data"].get("ses_linked").is_none(),
        "Step 4 batched recheck must omit out-of-band moved session: {step4_reply}"
    );

    // 2. Out-of-band move between Step 5b proof.live and Step 5c confirmation after Step 4
    //    reconciliation (SSE withheld) fails closed 502.
    move_after_first_list.store(false, Ordering::SeqCst);
    oob_moved.store(false, Ordering::SeqCst);
    list_calls.store(0, Ordering::SeqCst);
    force_step4.store(true, Ordering::SeqCst);
    let oob_hook = oob_moved.clone();
    let linked_match = linked.to_string_lossy().into_owned();
    crate::opencode::proxy::active_sessions::set_test_proof_hook(
        h.id,
        Some(Arc::new(move |dir: &str| {
            if dir == linked_match {
                oob_hook.store(true, Ordering::SeqCst);
            }
        })),
    );
    let mut step5c_req = Request::builder()
        .uri(format!("{}/api/session/active?paginated=1", h.ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    step5c_req.extensions_mut().insert(Principal(CancellationToken::new()));
    let step5c_err = crate::opencode::proxy::relay(State(h.app.clone()), step5c_req).await.unwrap_err();
    assert_eq!(step5c_err.0, StatusCode::BAD_GATEWAY, "Step 5c must fail closed on out-of-band move");
    crate::opencode::proxy::active_sessions::set_test_proof_hook(h.id, None);
    force_step4.store(false, Ordering::SeqCst);

    // 3. Out-of-band move during a stalled CancelWrite aborts the response promptly.
    oob_moved.store(false, Ordering::SeqCst);
    let mut stalled_req = Request::builder()
        .uri(format!("{}/api/session/active?paginated=1", h.ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    stalled_req.extensions_mut().insert(Principal(CancellationToken::new()));
    let stalled_res = crate::opencode::proxy::relay(State(h.app.clone()), stalled_req).await.unwrap();
    assert_eq!(stalled_res.status(), StatusCode::OK);
    let cancel_abort = stalled_res
        .extensions()
        .get::<crate::shared::CancelWrite>()
        .and_then(crate::shared::CancelWrite::take)
        .expect("paginated response must carry CancelWrite");
    oob_moved.store(true, Ordering::SeqCst);
    tokio::time::timeout(Duration::from_secs(2), cancel_abort)
        .await
        .expect("CancelWrite must abort stalled paginated write on out-of-band move");

    // 4. In-flight brokered move guard (with SSE withheld) fences ?paginated=1 with 502.
    oob_moved.store(false, Ordering::SeqCst);
    {
        let _move_guard = h.app.begin_session_placement_mutation(None);
        let mut fenced_req = Request::builder()
            .uri(format!("{}/api/session/active?paginated=1", h.ws.proxy_path))
            .body(Body::empty())
            .unwrap();
        fenced_req.extensions_mut().insert(Principal(CancellationToken::new()));
        let fenced_err = crate::opencode::proxy::relay(State(h.app.clone()), fenced_req).await.unwrap_err();
        assert_eq!(fenced_err.0, StatusCode::BAD_GATEWAY, "in-flight brokered move must fence ?paginated=1 with 502");
    }

    server.abort();
}

#[tokio::test]
async fn active_sessions_paged_nested_git_subfolder_workspace() {
    let dir = TempDir(crate::shared::test_dir("active-paged-nested-sub"));
    let repo = dir.0.join("repo");
    let sub = repo.join("packages").join("app");
    let other = repo.join("packages").join("other");
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::create_dir_all(&other).unwrap();
    git_fixture(&repo, &["init", "--quiet"]).await;
    git_fixture(
        &repo,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@invalid",
            "commit",
            "--quiet",
            "--allow-empty",
            "-m",
            "nested",
        ],
    )
    .await;
    let linked = dir.0.join("linked-nested");
    git_fixture(&repo, &["worktree", "add", "--quiet", "--detach", linked.to_str().unwrap()]).await;
    let linked_sub = linked.join("packages").join("app");
    let linked_other = linked.join("packages").join("other");
    std::fs::create_dir_all(&linked_sub).unwrap();
    std::fs::create_dir_all(&linked_other).unwrap();
    let repo = dunce::canonicalize(&repo).unwrap();
    let sub = dunce::canonicalize(&sub).unwrap();
    let other = dunce::canonicalize(&other).unwrap();
    let linked = dunce::canonicalize(&linked).unwrap();
    let linked_sub = dunce::canonicalize(&linked_sub).unwrap();
    let linked_other = dunce::canonicalize(&linked_other).unwrap();

    let h = Harness::attach(dir, sub.clone(), Some(linked.clone())).await;
    let router = Router::new().fallback(any({
        let (repo, sub, other, linked, linked_sub, linked_other) =
            (repo.clone(), sub.clone(), other.clone(), linked.clone(), linked_sub.clone(), linked_other.clone());
        move |req: Request<Body>| {
            let (repo, sub, other, linked, linked_sub, linked_other) =
                (repo.clone(), sub.clone(), other.clone(), linked.clone(), linked_sub.clone(), linked_other.clone());
            async move {
                match (req.method().clone(), req.uri().path()) {
                    (axum::http::Method::GET, "/api/location") => Json(json!({
                        "directory": sub,
                        "project": {"id": "project_nested", "directory": repo, "canonical": repo}
                    }))
                    .into_response(),
                    (axum::http::Method::POST, "/api/worktree/refresh") => StatusCode::NO_CONTENT.into_response(),
                    (axum::http::Method::GET, "/api/worktree") => {
                        Json(json!([{"directory": repo}, {"directory": linked}])).into_response()
                    }
                    (axum::http::Method::GET, "/api/session/active") => Json(json!({
                        "data": {
                            "ses_sub": {"type": "running"},
                            "ses_linked_sub": {"type": "running"},
                            "ses_repo_root": {"type": "running"},
                            "ses_other_sub": {"type": "running"},
                            "ses_linked_other": {"type": "running"}
                        }
                    }))
                    .into_response(),
                    (axum::http::Method::GET, "/api/session") => Json(json!({
                        "data": [
                            {"id": "ses_sub", "projectID": "project_nested", "location": {"directory": sub}},
                            {"id": "ses_linked_sub", "projectID": "project_nested", "location": {"directory": linked_sub}},
                            {"id": "ses_repo_root", "projectID": "project_nested", "location": {"directory": repo}},
                            {"id": "ses_other_sub", "projectID": "project_nested", "location": {"directory": other}},
                            {"id": "ses_linked_other", "projectID": "project_nested", "location": {"directory": linked_other}}
                        ],
                        "cursor": {"next": null}
                    }))
                    .into_response(),
                    _ => StatusCode::NOT_IMPLEMENTED.into_response(),
                }
            }
        }
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    h.app.native.replace_test_endpoint(listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    let reply = page(&h).await;
    assert_eq!(reply["paginated"], json!(true));
    assert!(reply.get("incomplete").is_none(), "{reply}");
    assert!(reply["data"].get("ses_sub").is_some(), "{reply}");
    assert!(reply["data"].get("ses_linked_sub").is_some(), "{reply}");
    assert!(reply["data"].get("ses_repo_root").is_none(), "{reply}");
    assert!(reply["data"].get("ses_other_sub").is_none(), "{reply}");
    assert!(reply["data"].get("ses_linked_other").is_none(), "{reply}");

    server.abort();
}
