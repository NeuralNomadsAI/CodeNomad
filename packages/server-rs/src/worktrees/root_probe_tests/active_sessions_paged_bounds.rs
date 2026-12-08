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
    let list_calls = Arc::new(AtomicUsize::new(0));

    let router = Router::new().fallback(any({
        let (root, linked, other_project_dir, ses_b_state, flip_after_first_list, list_calls) = (
            root.clone(),
            linked.clone(),
            other_project_dir.clone(),
            ses_b_state.clone(),
            flip_after_first_list.clone(),
            list_calls.clone(),
        );
        move |req: Request<Body>| {
            let (root, linked, other_project_dir, ses_b_state, flip_after_first_list, list_calls) = (
                root.clone(),
                linked.clone(),
                other_project_dir.clone(),
                ses_b_state.clone(),
                flip_after_first_list.clone(),
                list_calls.clone(),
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

        // 2. Caught by Step 5c (disappears during Step 5b proof.live hook -> fails closed 502).
        flip_after_first_list.store(0, Ordering::SeqCst);
        ses_b_state.store(0, Ordering::SeqCst);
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
                        // Call 0 = Step 2, Call 1 = Step 4, Call 2 = Step 5c confirm-fwd,
                        // Call 3 = Step 5c confirm-rev: move `ses_z` (sorted LAST!) out-of-band.
                        let call = list_calls.fetch_add(1, Ordering::SeqCst);
                        let z_dir = if call >= 3 { &foreign } else { &linked };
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
    assert_eq!(list_calls.load(Ordering::SeqCst), 4);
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
    // Step 2 reads 2 pages (ses_global absent), while Step 4 + Step 5c fwd/rev only target ses_owned
    // (1 page each) -> 5 catalogue reads total, never walking page 3+.
    assert_eq!(list_calls.load(Ordering::SeqCst), 5);
    server.abort();
}
