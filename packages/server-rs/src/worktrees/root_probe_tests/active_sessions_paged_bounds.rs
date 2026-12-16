use super::{Harness, Principal};
use axum::{
    Json, Router,
    body::Body,
    extract::{Request, State},
    http::{Method, StatusCode},
    response::IntoResponse,
    routing::any,
};
use serde_json::{Value, json};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio_util::sync::CancellationToken;

async fn page_result(h: &Harness) -> Result<Value, StatusCode> {
    let mut req = Request::builder()
        .uri(format!("{}/api/session/active?paginated=1", h.ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    req.extensions_mut().insert(Principal(CancellationToken::new()));
    let reply = crate::opencode::proxy::relay(State(h.app.clone()), req).await.map_err(|err| err.0)?;
    assert_eq!(reply.status(), StatusCode::OK);
    Ok(serde_json::from_slice(&axum::body::to_bytes(reply.into_body(), usize::MAX).await.unwrap()).unwrap())
}

#[tokio::test]
async fn active_sessions_paged_catches_oob_other_project_move_and_deletion_absent_from_catalogue() {
    let h = Harness::new("active-paged-oob-absent", true, true).await;
    let root = h.ws.path.clone();
    let linked = h.linked.clone().unwrap();
    let other_project_dir = h._dir.0.join("other-project");
    std::fs::create_dir_all(&other_project_dir).unwrap();
    let other_project_dir = dunce::canonicalize(&other_project_dir).unwrap();

    // 0 = live in scoped catalogue, 1 = moved to another project (absent from scoped catalogue),
    // 2 = deleted (absent from scoped catalogue, 404 SessionNotFoundError on point read).
    let ses_b_state = Arc::new(AtomicUsize::new(0));
    let flip_after_first_list = Arc::new(AtomicUsize::new(0));
    let force_step4 = Arc::new(AtomicBool::new(false));
    let list_calls = Arc::new(AtomicUsize::new(0));

    let router = Router::new().fallback(any({
        let (root, linked, other_project_dir, ses_b_state, flip_after_first_list, force_step4, list_calls, app) = (
            root.clone(),
            linked.clone(),
            other_project_dir.clone(),
            ses_b_state.clone(),
            flip_after_first_list.clone(),
            force_step4.clone(),
            list_calls.clone(),
            h.app.clone(),
        );
        move |req: Request<Body>| {
            let (root, linked, other_project_dir, ses_b_state, flip_after_first_list, force_step4, list_calls, app) = (
                root.clone(),
                linked.clone(),
                other_project_dir.clone(),
                ses_b_state.clone(),
                flip_after_first_list.clone(),
                force_step4.clone(),
                list_calls.clone(),
                app.clone(),
            );
            async move {
                match (req.method().clone(), req.uri().path()) {
                    (Method::GET, "/api/location") => Json(json!({
                        "directory": root,
                        "project": {"id": "project_absent", "directory": root, "canonical": root}
                    }))
                    .into_response(),
                    (Method::POST, "/api/worktree/refresh") => StatusCode::NO_CONTENT.into_response(),
                    (Method::GET, "/api/worktree") => {
                        Json(json!([{"directory": root}, {"directory": linked}])).into_response()
                    }
                    (Method::GET, "/api/session/active") => Json(json!({
                        "data": {"ses_a": {"type": "running"}, "ses_b": {"type": "running"}}
                    }))
                    .into_response(),
                    (Method::GET, "/api/session") => {
                        let call = list_calls.fetch_add(1, Ordering::SeqCst);
                        if force_step4.load(Ordering::SeqCst) && call == 0 {
                            app.note_session_placement_change(Some("ses_a"));
                        }
                        let target_state = flip_after_first_list.load(Ordering::SeqCst);
                        if target_state != 0 && call >= 1 {
                            ses_b_state.store(target_state, Ordering::SeqCst);
                        }
                        let mut rows =
                            vec![json!({"id": "ses_a", "projectID": "project_absent", "location": {"directory": root}})];
                        if ses_b_state.load(Ordering::SeqCst) == 0 {
                            rows.push(
                                json!({"id": "ses_b", "projectID": "project_absent", "location": {"directory": linked}}),
                            );
                        }
                        Json(json!({"data": rows, "cursor": {"next": null}})).into_response()
                    }
                    (Method::GET, "/api/session/ses_b") => match ses_b_state.load(Ordering::SeqCst) {
                        0 => Json(json!({
                            "data": {"id": "ses_b", "projectID": "project_absent", "location": {"directory": linked}}
                        }))
                        .into_response(),
                        1 => Json(json!({
                            "data": {"id": "ses_b", "projectID": "project_other", "location": {"directory": other_project_dir}}
                        }))
                        .into_response(),
                        _ => (
                            StatusCode::NOT_FOUND,
                            Json(json!({"_tag": "SessionNotFoundError", "sessionID": "ses_b", "message": "Session not found"})),
                        )
                            .into_response(),
                    },
                    _ => StatusCode::NOT_IMPLEMENTED.into_response(),
                }
            }
        }
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    h.app.native.replace_test_endpoint(listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    for (label, target_state) in [("other-project move", 1usize), ("deletion", 2usize)] {
        // 1. Caught by Step 4 (disappears from scoped catalogue between Step 2 and Step 4).
        ses_b_state.store(0, Ordering::SeqCst);
        list_calls.store(0, Ordering::SeqCst);
        flip_after_first_list.store(target_state, Ordering::SeqCst);
        let reply = page_result(&h).await.unwrap();
        assert!(reply["data"].get("ses_a").is_some(), "{label} Step 4: {reply}");
        assert!(reply["data"].get("ses_b").is_none(), "{label} Step 4 must omit ses_b: {reply}");

        // 2. Caught by Step 5c after Step 4 reconciliation (disappears during Step 5b proof.live
        //    hook -> fails closed 502).
        flip_after_first_list.store(0, Ordering::SeqCst);
        ses_b_state.store(0, Ordering::SeqCst);
        list_calls.store(0, Ordering::SeqCst);
        force_step4.store(true, Ordering::SeqCst);
        let state_hook = ses_b_state.clone();
        let linked_match = linked.to_string_lossy().into_owned();
        crate::opencode::proxy::active_sessions::set_test_proof_hook(
            h.id,
            Some(Arc::new(move |dir: &str| {
                if dir == linked_match {
                    state_hook.store(target_state, Ordering::SeqCst);
                }
            })),
        );
        let err = page_result(&h).await.unwrap_err();
        assert_eq!(err, StatusCode::BAD_GATEWAY, "{label} Step 5c must fail closed 502");
        crate::opencode::proxy::active_sessions::set_test_proof_hook(h.id, None);
        force_step4.store(false, Ordering::SeqCst);

        // 3. Caught by CancelWrite during a stalled write.
        ses_b_state.store(0, Ordering::SeqCst);
        let mut req = Request::builder()
            .uri(format!("{}/api/session/active?paginated=1", h.ws.proxy_path))
            .body(Body::empty())
            .unwrap();
        req.extensions_mut().insert(Principal(CancellationToken::new()));
        let res = crate::opencode::proxy::relay(State(h.app.clone()), req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let cancel_abort = res
            .extensions()
            .get::<crate::shared::CancelWrite>()
            .and_then(crate::shared::CancelWrite::take)
            .expect("paginated response must carry CancelWrite");
        ses_b_state.store(target_state, Ordering::SeqCst);
        tokio::time::timeout(Duration::from_secs(2), cancel_abort)
            .await
            .unwrap_or_else(|_| panic!("{label} CancelWrite must abort promptly"));
    }

    server.abort();
}

#[tokio::test]
async fn active_sessions_paged_catches_oob_move_between_confirm_fwd_and_confirm_rev() {
    let h = Harness::new("active-paged-fwd-rev-move", true, true).await;
    let root = h.ws.path.clone();
    let linked = h.linked.clone().unwrap();
    let foreign = h._dir.0.join("foreign-fwd-rev");
    std::fs::create_dir_all(&foreign).unwrap();
    let foreign = dunce::canonicalize(&foreign).unwrap();

    let list_calls = Arc::new(AtomicUsize::new(0));
    let router = Router::new().fallback(any({
        let (root, linked, foreign, list_calls) = (root.clone(), linked.clone(), foreign.clone(), list_calls.clone());
        move |req: Request<Body>| {
            let (root, linked, foreign, list_calls) =
                (root.clone(), linked.clone(), foreign.clone(), list_calls.clone());
            async move {
                match (req.method().clone(), req.uri().path()) {
                    (Method::GET, "/api/location") => Json(json!({
                        "directory": root,
                        "project": {"id": "project_fwd_rev", "directory": root, "canonical": root}
                    }))
                    .into_response(),
                    (Method::POST, "/api/worktree/refresh") => StatusCode::NO_CONTENT.into_response(),
                    (Method::GET, "/api/worktree") => {
                        Json(json!([{"directory": root}, {"directory": linked}])).into_response()
                    }
                    (Method::GET, "/api/session/active") => Json(json!({
                        "data": {"ses_a": {"type": "running"}, "ses_z": {"type": "running"}}
                    }))
                    .into_response(),
                    (Method::GET, "/api/session") => {
                        // On calm path: Call 0 = Step 2, Call 1 = Step 5c confirm-fwd,
                        // Call 2 = Step 5c confirm-rev: move `ses_z` (sorted LAST!) out-of-band.
                        let call = list_calls.fetch_add(1, Ordering::SeqCst);
                        let z_dir = if call >= 2 { &foreign } else { &linked };
                        Json(json!({
                            "data": [
                                {"id": "ses_a", "projectID": "project_fwd_rev", "location": {"directory": root}},
                                {"id": "ses_z", "projectID": "project_fwd_rev", "location": {"directory": z_dir}}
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

    let err = page_result(&h).await.unwrap_err();
    assert_eq!(
        err,
        StatusCode::BAD_GATEWAY,
        "confirm-rev must cover the last target and reject an out-of-band move after confirm-fwd"
    );
    assert_eq!(list_calls.load(Ordering::SeqCst), 3);
    server.abort();
}

#[tokio::test]
async fn active_sessions_paged_long_history_plus_global_session_stays_complete_within_budget() {
    let h = Harness::new("active-paged-long-history", true, false).await;
    let root = h.ws.path.clone();
    let walked_past_cap = Arc::new(AtomicBool::new(false));
    let list_calls = Arc::new(AtomicUsize::new(0));

    let router = Router::new().fallback(any({
        let (root, walked_past_cap, list_calls) = (root.clone(), walked_past_cap.clone(), list_calls.clone());
        move |req: Request<Body>| {
            let (root, walked_past_cap, list_calls) = (root.clone(), walked_past_cap.clone(), list_calls.clone());
            async move {
                match (req.method().clone(), req.uri().path()) {
                    (Method::GET, "/api/location") => Json(json!({
                        "directory": root,
                        "project": {"id": "project_long_hist", "directory": root, "canonical": root}
                    }))
                    .into_response(),
                    (Method::GET, "/api/session/active") => Json(json!({
                        "data": {
                            "ses_owned": {"type": "running"},
                            "ses_global": {"type": "running"}
                        }
                    }))
                    .into_response(),
                    (Method::GET, "/api/session") => {
                        list_calls.fetch_add(1, Ordering::SeqCst);
                        let query = req.uri().query().unwrap_or_default();
                        if query == "cursor=p2" {
                            // Page 2 of a 20-page history: older idle sessions pointing to p3.
                            let rows: Vec<_> = (100..200)
                                .map(|i| {
                                    json!({
                                        "id": format!("ses_hist_{i:04}"),
                                        "projectID": "project_long_hist",
                                        "location": {"directory": root}
                                    })
                                })
                                .collect();
                            return Json(json!({"data": rows, "cursor": {"next": "p3"}})).into_response();
                        }
                        if query.contains("cursor=p3") {
                            walked_past_cap.store(true, Ordering::SeqCst);
                            tokio::time::sleep(Duration::from_secs(5)).await;
                        }
                        // Page 1: ses_owned + 99 historical sessions, pointing to p2.
                        let mut rows = vec![json!({
                            "id": "ses_owned",
                            "projectID": "project_long_hist",
                            "location": {"directory": root}
                        })];
                        for i in 1..100 {
                            rows.push(json!({
                                "id": format!("ses_hist_{i:04}"),
                                "projectID": "project_long_hist",
                                "location": {"directory": root}
                            }));
                        }
                        Json(json!({"data": rows, "cursor": {"next": "p2"}})).into_response()
                    }
                    (Method::GET, "/api/session/ses_global") => Json(json!({
                        "data": {"id": "ses_global", "projectID": "global", "location": {"directory": root}}
                    }))
                    .into_response(),
                    path => panic!("unexpected route {path:?}"),
                }
            }
        }
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    h.app.native.replace_test_endpoint(listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    let reply = tokio::time::timeout(Duration::from_secs(3), page_result(&h))
        .await
        .expect("bounded catalogue pass + per-ID global fallback must finish well within budget")
        .unwrap();
    assert!(!walked_past_cap.load(Ordering::SeqCst), "must stop at the 2-page catalogue cap");
    assert_eq!(reply["paginated"], json!(true));
    assert!(reply.get("incomplete").is_none(), "{reply}");
    assert!(reply["data"].get("ses_owned").is_some(), "{reply}");
    assert!(reply["data"].get("ses_global").is_some(), "{reply}");
    // Step 2 reads 2 pages (ses_global absent), while calm-path Step 5c fwd/rev only target
    // ses_owned (1 page each) -> 4 catalogue reads total, never walking page 3+.
    assert_eq!(list_calls.load(Ordering::SeqCst), 4);
    server.abort();
}

#[tokio::test]
async fn active_sessions_paged_does_not_arm_budget_when_first_id_is_unplaced_global_session() {
    let h = Harness::new("active-paged-first-unplaced", true, false).await;
    let root = h.ws.path.clone();
    let router = Router::new().fallback(any({
        let root = root.clone();
        move |req: Request<Body>| {
            let root = root.clone();
            async move {
                match (req.method().clone(), req.uri().path()) {
                    (Method::GET, "/api/location") => Json(json!({
                        "directory": root,
                        "project": {"id": "project_first_unplaced", "directory": root, "canonical": root}
                    }))
                    .into_response(),
                    (Method::POST, "/api/worktree/refresh") => StatusCode::NO_CONTENT.into_response(),
                    (Method::GET, "/api/worktree") => Json(json!([{"directory": root}])).into_response(),
                    (Method::GET, "/api/session/active") => Json(json!({
                        "data": {
                            "ses_01_global": {"type": "running"},
                            "ses_02_repo": {"type": "running"}
                        }
                    }))
                    .into_response(),
                    (Method::GET, "/api/session") if req.uri().query() == Some("cursor=p2") => {
                        // Exceeds the 200 ms page budget; must NOT cut off batch/fallback since ids[0] is unplaced.
                        tokio::time::sleep(Duration::from_millis(350)).await;
                        Json(json!({"data": [], "cursor": {"next": null}})).into_response()
                    }
                    (Method::GET, "/api/session") => Json(json!({
                        "data": [{"id": "ses_02_repo", "projectID": "project_first_unplaced", "location": {"directory": root}}],
                        "cursor": {"next": "p2"}
                    }))
                    .into_response(),
                    (Method::GET, "/api/session/ses_01_global") => Json(json!({
                        "data": {"id": "ses_01_global", "projectID": "global", "location": {"directory": root}}
                    }))
                    .into_response(),
                    path => panic!("unexpected route {path:?}"),
                }
            }
        }
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    h.app.native.replace_test_endpoint(listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    // Warm Discovery inventory so only the ids[0]-resolved check prevents arming page_budget on page 1.
    crate::worktrees::inventory::http_read(&h.app, &h.ws, crate::worktrees::inventory::ReadMode::Validated)
        .await
        .unwrap();
    assert!(crate::worktrees::is_inventory_warm(&h.app, &h.ws));
    crate::opencode::proxy::active_sessions::set_test_budgets(
        h.id,
        Some(crate::opencode::proxy::active_sessions::ActiveBudgets {
            total: Duration::from_secs(4),
            publication_reserve: Duration::from_millis(500),
            final_proof_reserve: Duration::from_millis(200),
            page: Duration::from_millis(200),
        }),
    );

    let reply = page_result(&h).await.unwrap();
    assert_eq!(reply["paginated"], json!(true));
    assert!(reply.get("incomplete").is_none(), "{reply}");
    assert!(
        reply["data"].get("ses_01_global").is_some(),
        "unplaced ids[0] global session must not be dropped: {reply}"
    );
    assert!(reply["data"].get("ses_02_repo").is_some(), "later-sorted repo session must be preserved: {reply}");

    crate::opencode::proxy::active_sessions::set_test_budgets(h.id, None);
    server.abort();
}

#[tokio::test]
async fn active_sessions_paged_step4_preserves_session_moved_within_workspace() {
    let h = Harness::new("active-paged-moved-within", true, true).await;
    let root = h.ws.path.clone();
    let linked = h.linked.clone().unwrap();
    let list_calls = Arc::new(AtomicUsize::new(0));
    let router = Router::new().fallback(any({
        let (root, linked, list_calls) = (root.clone(), linked.clone(), list_calls.clone());
        move |req: Request<Body>| {
            let (root, linked, list_calls) = (root.clone(), linked.clone(), list_calls.clone());
            async move {
                match (req.method().clone(), req.uri().path()) {
                    (Method::GET, "/api/location") => Json(json!({
                        "directory": root,
                        "project": {"id": "project_moved_within", "directory": root, "canonical": root}
                    }))
                    .into_response(),
                    (Method::POST, "/api/worktree/refresh") => StatusCode::NO_CONTENT.into_response(),
                    (Method::GET, "/api/worktree") => {
                        Json(json!([{"directory": root}, {"directory": linked}])).into_response()
                    }
                    (Method::GET, "/api/session/active") => Json(json!({
                        "data": {"ses_mover": {"type": "running"}}
                    }))
                    .into_response(),
                    (Method::GET, "/api/session") => {
                        // Call 0 (Step 2): at root; Call 1+ (Step 4 & Step 5c): moved to owned linked worktree.
                        let dir = if list_calls.fetch_add(1, Ordering::SeqCst) == 0 { &root } else { &linked };
                        Json(json!({
                            "data": [{"id": "ses_mover", "projectID": "project_moved_within", "location": {"directory": dir}}],
                            "cursor": {"next": null}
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

    let reply = page_result(&h).await.unwrap();
    assert_eq!(reply["paginated"], json!(true));
    assert!(reply.get("incomplete").is_none(), "{reply}");
    assert!(
        reply["data"].get("ses_mover").is_some(),
        "session moved to another owned checkout must stay published: {reply}"
    );
    server.abort();
}

#[tokio::test]
async fn active_sessions_paged_over_128_sessions_round_trips_next_cursor_through_batch_place() {
    let h = Harness::new("active-paged-135-cursor", false, false).await;
    let root = h.ws.path.clone();
    let router = Router::new().fallback(any({
        let root = root.clone();
        move |req: Request<Body>| {
            let root = root.clone();
            async move {
                match (req.method().clone(), req.uri().path()) {
                    (Method::GET, "/api/session/active") => {
                        let data: serde_json::Map<_, _> =
                            (0..135).map(|i| (format!("ses_{i:03}"), json!({"type": "running"}))).collect();
                        Json(json!({"data": data})).into_response()
                    }
                    (Method::GET, "/api/session") if req.uri().query() == Some("cursor=p2") => {
                        let rows: Vec<_> = (100..135)
                            .map(|i| json!({"id": format!("ses_{i:03}"), "location": {"directory": root}}))
                            .collect();
                        Json(json!({"data": rows, "cursor": {"next": null}})).into_response()
                    }
                    (Method::GET, "/api/session") => {
                        let rows: Vec<_> = (0..100)
                            .map(|i| json!({"id": format!("ses_{i:03}"), "location": {"directory": root}}))
                            .collect();
                        Json(json!({"data": rows, "cursor": {"next": "p2"}})).into_response()
                    }
                    (Method::GET, path) if path.starts_with("/api/session/") => {
                        panic!("unexpected point read for batch-covered >128 page: {path}")
                    }
                    _ => StatusCode::NOT_IMPLEMENTED.into_response(),
                }
            }
        }
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    h.app.native.replace_test_endpoint(listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    let page1 = page_result(&h).await.unwrap();
    assert_eq!(page1["paginated"], json!(true));
    assert!(page1.get("incomplete").is_none(), "{page1}");
    assert_eq!(page1["data"].as_object().unwrap().len(), 128);
    assert!(page1["data"].get("ses_000").is_some());
    assert!(page1["data"].get("ses_127").is_some());
    assert!(page1["data"].get("ses_128").is_none());
    let cursor = page1["nextCursor"].as_str().expect("135 sessions must emit nextCursor after 128");

    let mut req2 = Request::builder()
        .uri(format!("{}/api/session/active?paginated=1&after={cursor}", h.ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    req2.extensions_mut().insert(Principal(CancellationToken::new()));
    let res2 = crate::opencode::proxy::relay(State(h.app.clone()), req2).await.unwrap();
    assert_eq!(res2.status(), StatusCode::OK);
    let page2: Value =
        serde_json::from_slice(&axum::body::to_bytes(res2.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert_eq!(page2["paginated"], json!(true));
    assert!(page2.get("incomplete").is_none(), "{page2}");
    assert!(page2.get("nextCursor").is_none(), "{page2}");
    assert_eq!(page2["data"].as_object().unwrap().len(), 7);
    assert!(page2["data"].get("ses_128").is_some());
    assert!(page2["data"].get("ses_134").is_some());

    server.abort();
}

#[tokio::test]
async fn active_sessions_paged_conflicting_duplicate_across_pages_falls_back_per_id() {
    let h = Harness::new("active-paged-dup-conflict", true, true).await;
    let root = h.ws.path.clone();
    let linked = h.linked.clone().unwrap();
    let per_id_calls = Arc::new(AtomicUsize::new(0));
    let router = Router::new().fallback(any({
        let (root, linked, per_id_calls) = (root.clone(), linked.clone(), per_id_calls.clone());
        move |req: Request<Body>| {
            let (root, linked, per_id_calls) = (root.clone(), linked.clone(), per_id_calls.clone());
            async move {
                match (req.method().clone(), req.uri().path()) {
                    (Method::GET, "/api/location") => Json(json!({
                        "directory": root,
                        "project": {"id": "project_dup_conflict", "directory": root, "canonical": root}
                    }))
                    .into_response(),
                    (Method::POST, "/api/worktree/refresh") => StatusCode::NO_CONTENT.into_response(),
                    (Method::GET, "/api/worktree") => {
                        Json(json!([{"directory": root}, {"directory": linked}])).into_response()
                    }
                    (Method::GET, "/api/session/active") => Json(json!({
                        "data": {
                            "ses_01_dup": {"type": "running"},
                            "ses_02_ok": {"type": "running"},
                            "ses_03_later": {"type": "running"}
                        }
                    }))
                    .into_response(),
                    (Method::GET, "/api/session") if req.uri().query() == Some("cursor=p2") => {
                        // Conflicting location for ses_01_dup on page 2 discards ses_01_dup from batch_place.
                        Json(json!({
                            "data": [
                                {"id": "ses_01_dup", "projectID": "project_dup_conflict", "location": {"directory": linked}},
                                {"id": "ses_03_later", "projectID": "project_dup_conflict", "location": {"directory": root}}
                            ],
                            "cursor": {"next": null}
                        }))
                        .into_response()
                    }
                    (Method::GET, "/api/session") => Json(json!({
                        "data": [
                            {"id": "ses_01_dup", "projectID": "project_dup_conflict", "location": {"directory": root}},
                            {"id": "ses_02_ok", "projectID": "project_dup_conflict", "location": {"directory": root}}
                        ],
                        "cursor": {"next": "p2"}
                    }))
                    .into_response(),
                    (Method::GET, "/api/session/ses_01_dup") => {
                        per_id_calls.fetch_add(1, Ordering::SeqCst);
                        Json(json!({
                            "data": {"id": "ses_01_dup", "projectID": "project_dup_conflict", "location": {"directory": linked}}
                        }))
                        .into_response()
                    }
                    (Method::GET, "/api/session/ses_03_later") => Json(json!({
                        "data": {"id": "ses_03_later", "projectID": "project_dup_conflict", "location": {"directory": root}}
                    }))
                    .into_response(),
                    path => panic!("unexpected route {path:?}"),
                }
            }
        }
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    h.app.native.replace_test_endpoint(listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    let reply = page_result(&h).await.unwrap();
    assert_eq!(reply["paginated"], json!(true));
    assert!(reply.get("incomplete").is_none(), "{reply}");
    assert!(reply["data"].get("ses_01_dup").is_some(), "{reply}");
    assert!(reply["data"].get("ses_02_ok").is_some(), "{reply}");
    assert!(reply["data"].get("ses_03_later").is_some(), "{reply}");
    // Conflicting ses_01_dup is evicted from batch_place and resolved/confirmed via per-ID lookups
    // (Step 2, Step 5c fwd & rev on calm path), while ses_02_ok stays on the batch path without point reads.
    assert_eq!(per_id_calls.load(Ordering::SeqCst), 3);
    server.abort();
}

#[tokio::test]
async fn active_sessions_paged_excludes_catalogue_row_with_workspace_id() {
    let h = Harness::new("active-paged-workspace-id", true, false).await;
    let root = h.ws.path.clone();
    // 0 = ses_moves_remote is local, 1 = ses_moves_remote carries location.workspaceID.
    let moves_remote_has_ws = Arc::new(AtomicBool::new(false));
    let flip_after_first_list = Arc::new(AtomicBool::new(false));
    let force_step4 = Arc::new(AtomicBool::new(false));
    let list_calls = Arc::new(AtomicUsize::new(0));
    let router = Router::new().fallback(any({
        let (root, moves_remote_has_ws, flip_after_first_list, force_step4, list_calls, app) = (
            root.clone(),
            moves_remote_has_ws.clone(),
            flip_after_first_list.clone(),
            force_step4.clone(),
            list_calls.clone(),
            h.app.clone(),
        );
        move |req: Request<Body>| {
            let (root, moves_remote_has_ws, flip_after_first_list, force_step4, list_calls, app) = (
                root.clone(),
                moves_remote_has_ws.clone(),
                flip_after_first_list.clone(),
                force_step4.clone(),
                list_calls.clone(),
                app.clone(),
            );
            async move {
                match (req.method().clone(), req.uri().path()) {
                    (Method::GET, "/api/location") => Json(json!({
                        "directory": root,
                        "project": {"id": "project_ws_id", "directory": root, "canonical": root}
                    }))
                    .into_response(),
                    (Method::GET, "/api/session/active") => Json(json!({
                        "data": {
                            "ses_local": {"type": "running"},
                            "ses_moves_remote": {"type": "running"},
                            "ses_remote_ws": {"type": "running"}
                        }
                    }))
                    .into_response(),
                    (Method::GET, "/api/session") => {
                        let call = list_calls.fetch_add(1, Ordering::SeqCst);
                        if force_step4.load(Ordering::SeqCst) && call == 0 {
                            app.note_session_placement_change(Some("ses_local"));
                        }
                        if flip_after_first_list.load(Ordering::SeqCst) && call >= 1 {
                            moves_remote_has_ws.store(true, Ordering::SeqCst);
                        }
                        let moves_loc = if moves_remote_has_ws.load(Ordering::SeqCst) {
                            json!({"directory": root, "workspaceID": "ws_remote"})
                        } else {
                            json!({"directory": root})
                        };
                        Json(json!({
                            "data": [
                                {"id": "ses_local", "projectID": "project_ws_id", "location": {"directory": root}},
                                {"id": "ses_moves_remote", "projectID": "project_ws_id", "location": moves_loc},
                                {"id": "ses_remote_ws", "projectID": "project_ws_id", "location": {"directory": root, "workspaceID": "ws_remote"}}
                            ],
                            "cursor": {"next": null}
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

    // 1. Catalogue row with location.workspaceID is classified foreign in batch_place without point reads;
    //    a row gaining location.workspaceID before Step 5c falls back to Step 4 and is omitted.
    flip_after_first_list.store(true, Ordering::SeqCst);
    let reply = page_result(&h).await.unwrap();
    assert_eq!(reply["paginated"], json!(true));
    assert!(reply.get("incomplete").is_none(), "{reply}");
    assert!(reply["data"].get("ses_local").is_some(), "{reply}");
    assert!(reply["data"].get("ses_remote_ws").is_none(), "workspaceID row must be excluded: {reply}");
    assert!(
        reply["data"].get("ses_moves_remote").is_none(),
        "row gaining location.workspaceID before Step 4 must be omitted: {reply}"
    );

    // 2. Row gaining location.workspaceID between Step 5b and Step 5c after Step 4 fails closed with 502.
    flip_after_first_list.store(false, Ordering::SeqCst);
    moves_remote_has_ws.store(false, Ordering::SeqCst);
    list_calls.store(0, Ordering::SeqCst);
    force_step4.store(true, Ordering::SeqCst);
    let ws_hook = moves_remote_has_ws.clone();
    crate::opencode::proxy::active_sessions::set_test_proof_hook(
        h.id,
        Some(Arc::new(move |_| {
            ws_hook.store(true, Ordering::SeqCst);
        })),
    );
    let err = page_result(&h).await.unwrap_err();
    assert_eq!(err, StatusCode::BAD_GATEWAY, "Step 5c must fail closed when row gains workspaceID");
    crate::opencode::proxy::active_sessions::set_test_proof_hook(h.id, None);
    force_step4.store(false, Ordering::SeqCst);
    server.abort();
}

#[tokio::test]
async fn active_sessions_paged_unattempted_global_first_id_marks_incomplete_without_fallback() {
    let h = Harness::new("active-paged-unattempted-global-first", true, false).await;
    let root = h.ws.path.clone();
    let point_calls = Arc::new(AtomicUsize::new(0));
    let fallback_calls = Arc::new(AtomicUsize::new(0));
    let router = Router::new().fallback(any({
        let (root, point_calls, fallback_calls) = (root.clone(), point_calls.clone(), fallback_calls.clone());
        move |req: Request<Body>| {
            let (root, point_calls, fallback_calls) = (root.clone(), point_calls.clone(), fallback_calls.clone());
            async move {
                match (req.method().clone(), req.uri().path()) {
                    (Method::GET, "/api/location") => Json(json!({
                        "directory": root,
                        "project": {"id": "project_unattempted", "directory": root, "canonical": root}
                    }))
                    .into_response(),
                    (Method::GET, "/api/session/active") => Json(json!({
                        "data": {
                            "ses_01_global": {"type": "running"},
                            "ses_02_repo": {"type": "running"}
                        }
                    }))
                    .into_response(),
                    (Method::GET, "/api/session") => {
                        if req.uri().query().is_some_and(|q| q.contains("order=asc")) {
                            fallback_calls.fetch_add(1, Ordering::SeqCst);
                        }
                        // Repo-scoped catalogue omits the global-project session `ses_01_global`.
                        Json(json!({
                            "data": [
                                {"id": "ses_02_repo", "projectID": "project_unattempted", "location": {"directory": root}}
                            ],
                            "cursor": {"next": null}
                        }))
                        .into_response()
                    }
                    (Method::GET, "/api/session/ses_01_global") => {
                        point_calls.fetch_add(1, Ordering::SeqCst);
                        Json(json!({
                            "data": {
                                "id": "ses_01_global",
                                "projectID": "global",
                                "location": {"directory": root}
                            }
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

    crate::opencode::proxy::active_sessions::set_test_budgets(
        h.id,
        Some(crate::opencode::proxy::active_sessions::ActiveBudgets {
            total: Duration::from_millis(1600),
            publication_reserve: Duration::from_millis(400),
            final_proof_reserve: Duration::from_millis(100),
            page: Duration::from_millis(1000),
        }),
    );
    crate::opencode::proxy::active_sessions::set_test_after_batch_past_filter_points(h.id, true);

    let reply = page_result(&h).await.unwrap();
    crate::opencode::proxy::active_sessions::set_test_after_batch_past_filter_points(h.id, false);
    crate::opencode::proxy::active_sessions::set_test_budgets(h.id, None);
    server.abort();

    assert_eq!(reply["paginated"], json!(true));
    assert_eq!(
        reply["incomplete"],
        json!(true),
        "unattempted global ids[0] past filter_points must mark the page incomplete, never omit it cleanly: {reply}"
    );
    assert!(reply.get("nextCursor").is_none(), "{reply}");
    assert_eq!(point_calls.load(Ordering::SeqCst), 0, "spent point budget must not dispatch a request");
    assert_eq!(
        fallback_calls.load(Ordering::SeqCst),
        0,
        "unattempted ids[0] must never enter failed_lookup_ids or invoke repo-scoped fallback"
    );
}

#[tokio::test]
async fn active_sessions_paged_batch_timeout_leaves_margin_for_unplaced_global_first_id() {
    let h = Harness::new("active-paged-batch-timeout-margin", true, false).await;
    let root = h.ws.path.clone();
    let batch_list_calls = Arc::new(AtomicUsize::new(0));
    let fallback_calls = Arc::new(AtomicUsize::new(0));
    let router = Router::new().fallback(any({
        let (root, batch_list_calls, fallback_calls) = (root.clone(), batch_list_calls.clone(), fallback_calls.clone());
        move |req: Request<Body>| {
            let (root, batch_list_calls, fallback_calls) =
                (root.clone(), batch_list_calls.clone(), fallback_calls.clone());
            async move {
                match (req.method().clone(), req.uri().path()) {
                    (Method::GET, "/api/location") => Json(json!({
                        "directory": root,
                        "project": {"id": "project_batch_timeout", "directory": root, "canonical": root}
                    }))
                    .into_response(),
                    (Method::GET, "/api/session/active") => Json(json!({
                        "data": {
                            "ses_01_global": {"type": "running"},
                            "ses_02_repo": {"type": "running"}
                        }
                    }))
                    .into_response(),
                    (Method::GET, "/api/session") => {
                        if req.uri().query().is_some_and(|q| q.contains("order=asc")) {
                            fallback_calls.fetch_add(1, Ordering::SeqCst);
                            return Json(json!({"data": [], "cursor": {"next": null}})).into_response();
                        }
                        batch_list_calls.fetch_add(1, Ordering::SeqCst);
                        std::future::pending::<()>().await;
                        unreachable!()
                    }
                    (Method::GET, "/api/session/ses_01_global") => Json(json!({
                        "data": {
                            "id": "ses_01_global",
                            "projectID": "global",
                            "location": {"directory": root}
                        }
                    }))
                    .into_response(),
                    (Method::GET, "/api/session/ses_02_repo") => Json(json!({
                        "data": {
                            "id": "ses_02_repo",
                            "projectID": "project_batch_timeout",
                            "location": {"directory": root}
                        }
                    }))
                    .into_response(),
                    path => panic!("unexpected route {path:?}"),
                }
            }
        }
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    h.app.native.replace_test_endpoint(listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    crate::opencode::proxy::active_sessions::set_test_budgets(
        h.id,
        Some(crate::opencode::proxy::active_sessions::ActiveBudgets {
            total: Duration::from_millis(2000),
            publication_reserve: Duration::from_millis(400),
            final_proof_reserve: Duration::from_millis(100),
            page: Duration::from_millis(1200),
        }),
    );

    let reply = page_result(&h).await.unwrap();
    crate::opencode::proxy::active_sessions::set_test_budgets(h.id, None);
    server.abort();

    assert!(batch_list_calls.load(Ordering::SeqCst) >= 1, "batch_place must have been attempted and timed out");
    assert_eq!(fallback_calls.load(Ordering::SeqCst), 0);
    assert_eq!(reply["paginated"], json!(true));
    assert!(reply.get("incomplete").is_none(), "batch timeout must still leave point-read margin: {reply}");
    assert!(reply.get("nextCursor").is_none(), "{reply}");
    assert!(reply["data"].get("ses_01_global").is_some(), "unplaced global ids[0] must resolve: {reply}");
    assert!(reply["data"].get("ses_02_repo").is_some(), "{reply}");
}

#[tokio::test]
async fn active_sessions_paged_later_id_filter_points_timeout_emits_next_cursor() {
    let h = Harness::new("active-paged-later-timeout-cursor", true, false).await;
    let root = h.ws.path.clone();
    let slow_second = Arc::new(AtomicBool::new(true));
    let fallback_calls = Arc::new(AtomicUsize::new(0));
    let router = Router::new().fallback(any({
        let (root, slow_second, fallback_calls) = (root.clone(), slow_second.clone(), fallback_calls.clone());
        move |req: Request<Body>| {
            let (root, slow_second, fallback_calls) = (root.clone(), slow_second.clone(), fallback_calls.clone());
            async move {
                match (req.method().clone(), req.uri().path()) {
                    (Method::GET, "/api/location") => Json(json!({
                        "directory": root,
                        "project": {"id": "project_later_cursor", "directory": root, "canonical": root}
                    }))
                    .into_response(),
                    (Method::GET, "/api/session/active") => Json(json!({
                        "data": {
                            "ses_01_fast": {"type": "running"},
                            "ses_02_slow": {"type": "running"}
                        }
                    }))
                    .into_response(),
                    (Method::GET, "/api/session") => {
                        if req.uri().query().is_some_and(|q| q.contains("order=asc")) {
                            fallback_calls.fetch_add(1, Ordering::SeqCst);
                        }
                        Json(json!({
                            "data": [
                                {"id": "ses_01_fast", "projectID": "project_later_cursor", "location": {"directory": root}}
                            ],
                            "cursor": {"next": null}
                        }))
                        .into_response()
                    }
                    (Method::GET, "/api/session/ses_02_slow") => {
                        if slow_second.load(Ordering::SeqCst) {
                            std::future::pending::<()>().await;
                            unreachable!()
                        }
                        Json(json!({
                            "data": {
                                "id": "ses_02_slow",
                                "projectID": "global",
                                "location": {"directory": root}
                            }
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

    // `page > scan_deadline` keeps `page_deadline == scan_deadline > filter_points.deadline`,
    // so the stalled later ID hits `filter_points.deadline` as LookupFailed before `page_deadline`.
    crate::opencode::proxy::active_sessions::set_test_budgets(
        h.id,
        Some(crate::opencode::proxy::active_sessions::ActiveBudgets {
            total: Duration::from_millis(1600),
            publication_reserve: Duration::from_millis(400),
            final_proof_reserve: Duration::from_millis(100),
            page: Duration::from_millis(2000),
        }),
    );

    let page1 = page_result(&h).await.unwrap();
    assert_eq!(page1["paginated"], json!(true));
    assert!(page1.get("incomplete").is_none(), "{page1}");
    assert!(page1["data"].get("ses_01_fast").is_some(), "{page1}");
    assert!(page1["data"].get("ses_02_slow").is_none(), "{page1}");
    assert_eq!(fallback_calls.load(Ordering::SeqCst), 0, "later-ID timeout should emit nextCursor without fallback");
    let cursor = page1["nextCursor"].as_str().expect("later-ID LookupFailed at filter_points must emit nextCursor");

    slow_second.store(false, Ordering::SeqCst);
    let mut req = Request::builder()
        .uri(format!("{}/api/session/active?paginated=1&after={cursor}", h.ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    req.extensions_mut().insert(Principal(CancellationToken::new()));
    let reply = crate::opencode::proxy::relay(State(h.app.clone()), req).await.unwrap();
    crate::opencode::proxy::active_sessions::set_test_budgets(h.id, None);
    server.abort();

    assert_eq!(reply.status(), StatusCode::OK);
    let page2: Value =
        serde_json::from_slice(&axum::body::to_bytes(reply.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert_eq!(page2["paginated"], json!(true));
    assert!(page2.get("incomplete").is_none(), "{page2}");
    assert!(page2.get("nextCursor").is_none(), "{page2}");
    assert!(page2["data"].get("ses_01_fast").is_none(), "{page2}");
    assert!(page2["data"].get("ses_02_slow").is_some(), "{page2}");
}
