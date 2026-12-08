use super::Harness;
use crate::auth::Principal;
use axum::{extract::State, http::StatusCode as Status};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn active_sessions_fences_withheld_sse_moves_inbound_moves_and_post_status_body() {
    use axum::{Json, Router, body::Body, extract::Request, http::Method, response::IntoResponse, routing::any};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    let h = Harness::new("active-r10-fences", true, true).await;
    let root_str = h.ws.path.to_string_lossy().into_owned();
    let linked_a = h.linked.clone().unwrap();
    let outside = h._dir.0.join("outside-r10");
    std::fs::create_dir_all(&outside).unwrap();
    let outside = dunce::canonicalize(&outside).unwrap();
    let linked_a_str = linked_a.to_string_lossy().into_owned();
    let outside_str = outside.to_string_lossy().into_owned();

    // Modes:
    // 1: `ses_a` moves out during `TEST_PROOF_HOOK` AFTER Step 4's lookup with NO SSE event.
    // 2: `ses_a_in` starts foreign in Step 2, moves INTO `linked_a` while `ses_z` is looked up
    //    (with SSE event), and recheck succeeds.
    // 3: Same as mode 2, except recheck of `ses_a_in` fails with 500.
    // 4: Healthy single session used to verify reading body AFTER `total_deadline` succeeds once
    //    HTTP 200 has been selected.
    let mode = Arc::new(AtomicUsize::new(1));
    let ses_a_moved = Arc::new(AtomicBool::new(false));
    let ses_a_calls = Arc::new(AtomicUsize::new(0));
    let ses_a_in_moved = Arc::new(AtomicBool::new(false));
    let ses_z_seen = Arc::new(AtomicUsize::new(0));

    let mode_srv = mode.clone();
    let ses_a_moved_srv = ses_a_moved.clone();
    let ses_a_calls_srv = ses_a_calls.clone();
    let ses_a_in_moved_srv = ses_a_in_moved.clone();
    let ses_z_seen_srv = ses_z_seen.clone();
    let app_srv = h.app.clone();
    let root_srv = root_str.clone();
    let linked_srv = linked_a_str.clone();
    let outside_srv = outside_str.clone();

    let router = Router::new().fallback(any(move |req: Request<Body>| {
        let mode = mode_srv.load(Ordering::SeqCst);
        let ses_a_moved = ses_a_moved_srv.clone();
        let ses_a_calls = ses_a_calls_srv.clone();
        let ses_a_in_moved = ses_a_in_moved_srv.clone();
        let ses_z_seen = ses_z_seen_srv.clone();
        let app = app_srv.clone();
        let root = root_srv.clone();
        let linked = linked_srv.clone();
        let outside = outside_srv.clone();
        async move {
            match (req.method().clone(), req.uri().path()) {
                (Method::GET, "/api/location") => Json(json!({
                    "directory": root,
                    "project": {"id": "project_r10", "directory": root, "canonical": root}
                }))
                .into_response(),
                (Method::GET, "/api/worktree") => {
                    Json(json!([{"directory": root}, {"directory": linked}])).into_response()
                }
                (Method::POST, "/api/worktree/refresh") => Status::NO_CONTENT.into_response(),
                (Method::GET, "/api/session/active") => match mode {
                    1 | 4 => Json(json!({"data": {"ses_a": {"type": "running"}}})).into_response(),
                    2 | 3 => Json(json!({
                        "data": {
                            "ses_a_in": {"type": "running"},
                            "ses_z": {"type": "running"}
                        }
                    }))
                    .into_response(),
                    _ => Status::NOT_IMPLEMENTED.into_response(),
                },
                (Method::GET, "/api/session/ses_a") => {
                    ses_a_calls.fetch_add(1, Ordering::SeqCst);
                    let dir = if ses_a_moved.load(Ordering::SeqCst) { &outside } else { &linked };
                    Json(json!({"data": {"id": "ses_a", "projectID": "project_r10", "location": {"directory": dir}}}))
                        .into_response()
                }
                (Method::GET, "/api/session/ses_a_in") => {
                    if ses_a_in_moved.load(Ordering::SeqCst) {
                        if mode == 3 {
                            return Status::INTERNAL_SERVER_ERROR.into_response();
                        }
                        Json(json!({
                            "data": {"id": "ses_a_in", "projectID": "project_r10", "location": {"directory": linked}}
                        }))
                        .into_response()
                    } else {
                        Json(json!({
                            "data": {"id": "ses_a_in", "projectID": "project_other", "location": {"directory": outside}}
                        }))
                        .into_response()
                    }
                }
                (Method::GET, "/api/session/ses_z") => {
                    let n = ses_z_seen.fetch_add(1, Ordering::SeqCst);
                    if matches!(mode, 2 | 3) && n == 0 {
                        // Give `ses_a_in` time to classify as foreign first, then move it IN.
                        tokio::time::sleep(Duration::from_millis(25)).await;
                        ses_a_in_moved.store(true, Ordering::SeqCst);
                        app.note_session_placement_change(Some("ses_a_in"));
                    }
                    Json(json!({
                        "data": {"id": "ses_z", "projectID": "project_r10", "location": {"directory": linked}}
                    }))
                    .into_response()
                }
                _ => Status::NOT_IMPLEMENTED.into_response(),
            }
        }
    }));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    h.app.native.replace_test_endpoint(addr);

    // 1. Move `ses_a` out of the workspace during Step 5's filesystem proof pass (AFTER Step 4's
    //    lookup) while withholding its SSE event (no `note_session_placement_change`).
    //    Publication must fail closed with 502 instead of publishing the moved session.
    let ses_a_moved_hook = ses_a_moved.clone();
    crate::opencode::proxy::active_sessions::set_test_proof_hook(
        h.ws.id,
        Some(Arc::new(move |_| {
            ses_a_moved_hook.store(true, Ordering::SeqCst);
        })),
    );
    let mut withheld_req = Request::builder()
        .method(Method::GET)
        .uri(format!("{}/api/session/active", h.ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    withheld_req.extensions_mut().insert(Principal(CancellationToken::new()));
    let withheld_err = crate::opencode::proxy::relay(State(h.app.clone()), withheld_req).await.unwrap_err();
    crate::opencode::proxy::active_sessions::set_test_proof_hook(h.ws.id, None);
    assert_eq!(
        withheld_err.0,
        Status::BAD_GATEWAY,
        "session moved out after Step 4 lookup with SSE withheld must fail closed, never publish"
    );
    assert!(ses_a_moved.load(Ordering::SeqCst), "proof hook must actually have executed after Step 4 lookup");
    assert_eq!(
        ses_a_calls.load(Ordering::SeqCst),
        3,
        "must execute Step 2 lookup, Step 4 recheck, and Step 5c final authoritative confirmation"
    );
    ses_a_moved.store(false, Ordering::SeqCst);

    // 2a. Session initially classified foreign moves INTO workspace during Step 2 -> both legacy
    //     and paginated responses recheck and include `ses_a_in`, and paginated emits `paginated: true`.
    mode.store(2, Ordering::SeqCst);
    for (suffix, expect_paginated) in [("", false), ("?paginated=1", true)] {
        ses_a_in_moved.store(false, Ordering::SeqCst);
        ses_z_seen.store(0, Ordering::SeqCst);
        let mut req = Request::builder()
            .method(Method::GET)
            .uri(format!("{}/api/session/active{suffix}", h.ws.proxy_path))
            .body(Body::empty())
            .unwrap();
        req.extensions_mut().insert(Principal(CancellationToken::new()));
        let res = crate::opencode::proxy::relay(State(h.app.clone()), req).await.unwrap();
        assert_eq!(res.status(), Status::OK);
        let body: Value =
            serde_json::from_slice(&axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap()).unwrap();
        assert!(
            body["data"].get("ses_a_in").is_some(),
            "session moving INTO workspace mid-scan must be rechecked and included ({suffix}): {body}"
        );
        assert!(body["data"].get("ses_z").is_some());
        if expect_paginated {
            assert_eq!(body["paginated"], json!(true));
        } else {
            assert!(body.get("paginated").is_none());
        }
    }

    // 2b. When rechecking the foreign-turned-owned session fails, legacy fails closed with 502
    //     and paginated returns `incomplete: true` with `paginated: true` and no cursor skipping it.
    mode.store(3, Ordering::SeqCst);
    ses_a_in_moved.store(false, Ordering::SeqCst);
    ses_z_seen.store(0, Ordering::SeqCst);
    let mut legacy_fail_req = Request::builder()
        .method(Method::GET)
        .uri(format!("{}/api/session/active", h.ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    legacy_fail_req.extensions_mut().insert(Principal(CancellationToken::new()));
    let legacy_fail_err = crate::opencode::proxy::relay(State(h.app.clone()), legacy_fail_req).await.unwrap_err();
    assert_eq!(legacy_fail_err.0, Status::BAD_GATEWAY);

    ses_a_in_moved.store(false, Ordering::SeqCst);
    ses_z_seen.store(0, Ordering::SeqCst);
    let mut paged_fail_req = Request::builder()
        .method(Method::GET)
        .uri(format!("{}/api/session/active?paginated=1", h.ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    paged_fail_req.extensions_mut().insert(Principal(CancellationToken::new()));
    let paged_fail_res = crate::opencode::proxy::relay(State(h.app.clone()), paged_fail_req).await.unwrap();
    assert_eq!(paged_fail_res.status(), Status::OK);
    let paged_fail_body: Value =
        serde_json::from_slice(&axum::body::to_bytes(paged_fail_res.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert_eq!(paged_fail_body["paginated"], json!(true));
    assert_eq!(paged_fail_body["incomplete"], json!(true));
    assert!(paged_fail_body.get("nextCursor").is_none());

    // 3. Budgeted validation completes BEFORE selecting HTTP 200: reading the body AFTER
    //    `total_deadline` has elapsed must NOT abort or truncate the already-validated 200 body.
    mode.store(4, Ordering::SeqCst);
    crate::opencode::proxy::active_sessions::set_test_budgets(
        h.ws.id,
        Some(crate::opencode::proxy::active_sessions::ActiveBudgets {
            total: Duration::from_millis(800),
            publication_reserve: Duration::from_millis(300),
            final_proof_reserve: Duration::from_millis(150),
            page: Duration::from_millis(400),
        }),
    );
    let mut body_req = Request::builder()
        .method(Method::GET)
        .uri(format!("{}/api/session/active", h.ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    body_req.extensions_mut().insert(Principal(CancellationToken::new()));
    let body_res = crate::opencode::proxy::relay(State(h.app.clone()), body_req).await.unwrap();
    crate::opencode::proxy::active_sessions::set_test_budgets(h.ws.id, None);
    assert_eq!(body_res.status(), Status::OK);
    tokio::time::sleep(Duration::from_millis(900)).await;
    let body_bytes = axum::body::to_bytes(body_res.into_body(), usize::MAX)
        .await
        .expect("already-validated 200 response body must not abort on post-status deadline expiry");
    let body_json: Value = serde_json::from_slice(&body_bytes).unwrap();
    assert!(body_json["data"].get("ses_a").is_some());

    task.abort();
}

#[tokio::test]
async fn active_sessions_fences_brokered_moves_reverse_confirm_omitted_returns_and_cursor_prefix() {
    use axum::{Json, Router, body::Body, extract::Request, http::Method, response::IntoResponse, routing::any};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    let h = Harness::new("active-r11-fences", true, true).await;
    let root_str = h.ws.path.to_string_lossy().into_owned();
    let linked_a = h.linked.clone().unwrap();
    let outside = h._dir.0.join("outside-r11");
    std::fs::create_dir_all(&outside).unwrap();
    let outside = dunce::canonicalize(&outside).unwrap();
    let linked_a_str = linked_a.to_string_lossy().into_owned();
    let outside_str = outside.to_string_lossy().into_owned();

    // Modes:
    // 1: Brokered `POST /api/session/ses_a/move` held mid-flight (with SSE withheld) while
    //    `GET /api/session/active` runs.
    // 2: Two sessions (`ses_a`, `ses_b`): `ses_a` moves out (withheld SSE) during `ses_b`'s
    //    Step 5c forward check; sequential reverse Step 5c must catch `ses_a`.
    // 3: Provisionally omitted `MovedOrGone`: `ses_a` starts owned in Step 2, moves out for
    //    Step 4 (`MovedOrGone`, leaving `owned_proofs` empty), then moves back in before
    //    publication (`note_session_placement_change(Some("ses_a"))`).
    // 4: Paginated cursor prefix invalidation: Page 1 stops at `ses_mid`; `ses_below` (< `ses_mid`)
    //    moves in before Page 2 -> Page 2 must mark `incomplete: true`.
    let mode = Arc::new(AtomicUsize::new(1));
    let move_entered = Arc::new(tokio::sync::Notify::new());
    let move_release = Arc::new(tokio::sync::Notify::new());
    let ses_a_moved = Arc::new(AtomicBool::new(false));
    let ses_a_calls = Arc::new(AtomicUsize::new(0));
    let ses_b_calls = Arc::new(AtomicUsize::new(0));
    let slow_page1_tail = Arc::new(AtomicBool::new(false));

    let mode_srv = mode.clone();
    let move_entered_srv = move_entered.clone();
    let move_release_srv = move_release.clone();
    let ses_a_moved_srv = ses_a_moved.clone();
    let ses_a_calls_srv = ses_a_calls.clone();
    let ses_b_calls_srv = ses_b_calls.clone();
    let slow_page1_tail_srv = slow_page1_tail.clone();
    let app_srv = h.app.clone();
    let root_srv = root_str.clone();
    let linked_srv = linked_a_str.clone();
    let outside_srv = outside_str.clone();

    let router = Router::new().fallback(any(move |req: Request<Body>| {
        let mode = mode_srv.load(Ordering::SeqCst);
        let move_entered = move_entered_srv.clone();
        let move_release = move_release_srv.clone();
        let ses_a_moved = ses_a_moved_srv.clone();
        let ses_a_calls = ses_a_calls_srv.clone();
        let ses_b_calls = ses_b_calls_srv.clone();
        let slow_page1_tail = slow_page1_tail_srv.clone();
        let app = app_srv.clone();
        let root = root_srv.clone();
        let linked = linked_srv.clone();
        let outside = outside_srv.clone();
        async move {
            match (req.method().clone(), req.uri().path()) {
                (Method::GET, "/api/location") => {
                    let requested = reqwest::Url::parse(&format!("http://localhost{}", req.uri()))
                        .ok()
                        .and_then(|url| {
                            url.query_pairs().find(|(k, _)| k == "location[directory]").map(|(_, v)| v.into_owned())
                        })
                        .unwrap_or_else(|| root.clone());
                    Json(json!({
                        "directory": requested,
                        "project": {"id": "project_root_probe", "directory": root, "canonical": root}
                    }))
                    .into_response()
                }
                (Method::GET, "/api/worktree") => {
                    Json(json!([{"directory": root}, {"directory": linked}])).into_response()
                }
                (Method::POST, "/api/worktree/refresh") => Status::NO_CONTENT.into_response(),
                (Method::DELETE, "/api/session/ses_a") => {
                    move_entered.notify_one();
                    move_release.notified().await;
                    ses_a_moved.store(true, Ordering::SeqCst);
                    Status::NO_CONTENT.into_response()
                }
                (Method::GET, "/api/session/active") => match mode {
                    1 | 3 => Json(json!({"data": {"ses_a": {"type": "running"}}})).into_response(),
                    2 => Json(json!({
                        "data": {
                            "ses_a": {"type": "running"},
                            "ses_b": {"type": "running"}
                        }
                    }))
                    .into_response(),
                    4 => Json(json!({
                        "data": {
                            "ses_01": {"type": "running"},
                            "ses_02_mid": {"type": "running"},
                            "ses_03_tail": {"type": "running"}
                        }
                    }))
                    .into_response(),
                    _ => Status::NOT_IMPLEMENTED.into_response(),
                },
                (Method::GET, "/api/session/ses_a") => {
                    let n = ses_a_calls.fetch_add(1, Ordering::SeqCst);
                    if mode == 3 {
                        // Call 0 (Step 2): owned at `linked`, then move `ses_a` out + fire SSE so
                        // Step 4 runs and observes `MovedOrGone`.
                        // Call 1 (Step 4): returns `outside` (`MovedOrGone`), and simultaneously
                        // moves `ses_a` back IN via `note_session_placement_change` so publication
                        // must NOT return a false-empty 200.
                        if n == 0 {
                            app.note_session_placement_change(Some("ses_a"));
                            return Json(json!({
                                "data": {"id": "ses_a", "projectID": "project_root_probe", "location": {"directory": linked}}
                            }))
                            .into_response();
                        }
                        if n == 1 {
                            app.note_session_placement_change(Some("ses_a"));
                            return Json(json!({
                                "data": {"id": "ses_a", "projectID": "project_other", "location": {"directory": outside}}
                            }))
                            .into_response();
                        }
                        return Json(json!({
                            "data": {"id": "ses_a", "projectID": "project_root_probe", "location": {"directory": linked}}
                        }))
                        .into_response();
                    }
                    let dir = if ses_a_moved.load(Ordering::SeqCst) { &outside } else { &linked };
                    Json(json!({"data": {"id": "ses_a", "projectID": "project_root_probe", "location": {"directory": dir}}}))
                        .into_response()
                }
                (Method::GET, "/api/session/ses_b") => {
                    let n = ses_b_calls.fetch_add(1, Ordering::SeqCst);
                    if mode == 2 && n == 1 {
                        // Call 0 is Step 2; call 1 is Step 5c forward pass (after `ses_a` already
                        // passed forward Step 5c). Move `ses_a` out WITHOUT any SSE event!
                        tokio::time::sleep(Duration::from_millis(25)).await;
                        ses_a_moved.store(true, Ordering::SeqCst);
                    }
                    Json(json!({
                        "data": {"id": "ses_b", "projectID": "project_root_probe", "location": {"directory": linked}}
                    }))
                    .into_response()
                }
                (Method::GET, "/api/session/ses_01") => Json(json!({
                    "data": {"id": "ses_01", "projectID": "project_root_probe", "location": {"directory": root}}
                }))
                .into_response(),
                (Method::GET, "/api/session/ses_02_mid") => {
                    if slow_page1_tail.load(Ordering::SeqCst) {
                        tokio::time::sleep(Duration::from_millis(40)).await;
                    }
                    Json(json!({
                        "data": {"id": "ses_02_mid", "projectID": "project_root_probe", "location": {"directory": linked}}
                    }))
                    .into_response()
                }
                (Method::GET, "/api/session/ses_03_tail") => {
                    if slow_page1_tail.load(Ordering::SeqCst) {
                        tokio::time::sleep(Duration::from_millis(700)).await;
                    }
                    Json(json!({
                        "data": {"id": "ses_03_tail", "projectID": "project_root_probe", "location": {"directory": linked}}
                    }))
                    .into_response()
                }
                _ => Status::NOT_IMPLEMENTED.into_response(),
            }
        }
    }));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    h.app.native.replace_test_endpoint(addr);

    // 1. Brokered `DELETE /api/session/ses_a` held mid-flight with SSE withheld fences
    //    `GET /api/session/active` via `PlacementMutationGuard` so it never publishes `ses_a`
    //    while the brokered mutation is in flight.
    {
        let del_app = h.app.clone();
        let del_path = format!("{}/api/session/ses_a", h.ws.proxy_path);
        let del_task = tokio::spawn(async move {
            let mut del_req = Request::builder().method(Method::DELETE).uri(del_path).body(Body::empty()).unwrap();
            del_req.extensions_mut().insert(Principal(CancellationToken::new()));
            crate::opencode::proxy::relay(State(del_app), del_req).await
        });
        tokio::time::timeout(Duration::from_secs(3), move_entered.notified()).await.unwrap();

        let mut active_req = Request::builder()
            .method(Method::GET)
            .uri(format!("{}/api/session/active", h.ws.proxy_path))
            .body(Body::empty())
            .unwrap();
        active_req.extensions_mut().insert(Principal(CancellationToken::new()));
        let active_err = crate::opencode::proxy::relay(State(h.app.clone()), active_req).await.unwrap_err();
        assert_eq!(
            active_err.0,
            Status::BAD_GATEWAY,
            "active sessions must fail closed while a brokered session delete is in flight"
        );

        move_release.notify_one();
        let del_res = del_task.await.unwrap().unwrap();
        assert_eq!(del_res.status(), Status::NO_CONTENT);
    }

    // 1b. Global brokered move guard (`begin_session_placement_mutation(None)`) also fences
    //     `GET /api/session/active` even when SSE is withheld.
    {
        ses_a_moved.store(false, Ordering::SeqCst);
        let _global_guard = h.app.begin_session_placement_mutation(None);
        let mut active_req = Request::builder()
            .method(Method::GET)
            .uri(format!("{}/api/session/active", h.ws.proxy_path))
            .body(Body::empty())
            .unwrap();
        active_req.extensions_mut().insert(Principal(CancellationToken::new()));
        let active_err = crate::opencode::proxy::relay(State(h.app.clone()), active_req).await.unwrap_err();
        assert_eq!(
            active_err.0,
            Status::BAD_GATEWAY,
            "active sessions must fail closed while a global placement mutation guard is held"
        );
    }

    // 2. Two-session sequential forward-then-reverse Step 5c catches `ses_a` moving out during
    //    `ses_b`'s forward check even with SSE completely withheld.
    mode.store(2, Ordering::SeqCst);
    ses_a_moved.store(false, Ordering::SeqCst);
    ses_a_calls.store(0, Ordering::SeqCst);
    ses_b_calls.store(0, Ordering::SeqCst);
    let mut rev_req = Request::builder()
        .method(Method::GET)
        .uri(format!("{}/api/session/active", h.ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    rev_req.extensions_mut().insert(Principal(CancellationToken::new()));
    let rev_err = crate::opencode::proxy::relay(State(h.app.clone()), rev_req).await.unwrap_err();
    assert_eq!(
        rev_err.0,
        Status::BAD_GATEWAY,
        "reverse Step 5c confirmation must catch earlier session moving out during later session's check"
    );
    assert!(
        ses_a_calls.load(Ordering::SeqCst) >= 3,
        "ses_a must be checked in Step 2, forward Step 5c, and reverse Step 5c"
    );

    // 3. Provisionally omitted `MovedOrGone` session returning to the workspace before publication
    //    must fail closed for legacy (502) and mark `incomplete: true` for paginated, never a
    //    false-empty authoritative 200.
    mode.store(3, Ordering::SeqCst);
    ses_a_calls.store(0, Ordering::SeqCst);
    let mut legacy_ret_req = Request::builder()
        .method(Method::GET)
        .uri(format!("{}/api/session/active", h.ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    legacy_ret_req.extensions_mut().insert(Principal(CancellationToken::new()));
    let legacy_ret_err = crate::opencode::proxy::relay(State(h.app.clone()), legacy_ret_req).await.unwrap_err();
    assert_eq!(
        legacy_ret_err.0,
        Status::BAD_GATEWAY,
        "legacy /api/session/active must return 502 if a provisionally omitted MovedOrGone session moves back in"
    );

    ses_a_calls.store(0, Ordering::SeqCst);
    let mut paged_ret_req = Request::builder()
        .method(Method::GET)
        .uri(format!("{}/api/session/active?paginated=1", h.ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    paged_ret_req.extensions_mut().insert(Principal(CancellationToken::new()));
    let paged_ret_res = crate::opencode::proxy::relay(State(h.app.clone()), paged_ret_req).await.unwrap();
    assert_eq!(paged_ret_res.status(), Status::OK);
    let paged_ret_body: Value =
        serde_json::from_slice(&axum::body::to_bytes(paged_ret_res.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert_eq!(paged_ret_body["paginated"], json!(true));
    assert_eq!(
        paged_ret_body["incomplete"],
        json!(true),
        "paginated response must mark incomplete when a provisionally omitted MovedOrGone session moves back in: {paged_ret_body}"
    );

    // 4. Paginated continuation cursor binds to prefix placement authority: if a session sorting
    //    at or before the cursor moves in between Page 1 and Page 2, Page 2 marks `incomplete: true`.
    mode.store(4, Ordering::SeqCst);
    slow_page1_tail.store(true, Ordering::SeqCst);
    crate::opencode::proxy::active_sessions::set_test_budgets(
        h.ws.id,
        Some(crate::opencode::proxy::active_sessions::ActiveBudgets {
            total: Duration::from_millis(2000),
            publication_reserve: Duration::from_millis(300),
            final_proof_reserve: Duration::from_millis(100),
            page: Duration::from_millis(220),
        }),
    );
    let mut page1_req = Request::builder()
        .method(Method::GET)
        .uri(format!("{}/api/session/active?paginated=1", h.ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    page1_req.extensions_mut().insert(Principal(CancellationToken::new()));
    let page1_res = crate::opencode::proxy::relay(State(h.app.clone()), page1_req).await.unwrap();
    assert_eq!(page1_res.status(), Status::OK);
    let page1_body: Value =
        serde_json::from_slice(&axum::body::to_bytes(page1_res.into_body(), usize::MAX).await.unwrap()).unwrap();
    let cursor =
        page1_body["nextCursor"].as_str().expect("page 1 hitting page budget before ses_03_tail must issue nextCursor");
    assert!(page1_body["data"].get("ses_01").is_some());

    // Move a session sorting below the cursor into the workspace before Page 2 runs.
    h.app.note_session_placement_change(Some("ses_00_inbound"));
    slow_page1_tail.store(false, Ordering::SeqCst);
    let mut page2_req = Request::builder()
        .method(Method::GET)
        .uri(format!("{}/api/session/active?paginated=1&after={cursor}", h.ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    page2_req.extensions_mut().insert(Principal(CancellationToken::new()));
    let page2_res = crate::opencode::proxy::relay(State(h.app.clone()), page2_req).await.unwrap();
    crate::opencode::proxy::active_sessions::set_test_budgets(h.ws.id, None);
    assert_eq!(page2_res.status(), Status::OK);
    let page2_body: Value =
        serde_json::from_slice(&axum::body::to_bytes(page2_res.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert_eq!(page2_body["paginated"], json!(true));
    assert_eq!(
        page2_body["incomplete"],
        json!(true),
        "continuation page must mark incomplete when a session at or before the cursor moved after page 1: {page2_body}"
    );
    assert!(page2_body["data"].get("ses_03_tail").is_some());

    task.abort();
}
#[tokio::test]
async fn active_sessions_keep_verified_rows_when_other_placements_change() {
    use axum::{Json, Router, body::Body, extract::Request, response::IntoResponse, routing::any};

    let h = Harness::new("active-partial-placement", false, false).await;
    let root = h.fixture.root.clone();
    let app = h.app.clone();
    let reads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let router = Router::new().fallback(any(move |req: Request<Body>| {
        let root = root.clone();
        let app = app.clone();
        let reads = reads.clone();
        async move {
            let path = req.uri().path();
            if path == "/api/session/active" {
                return Json(json!({"data": {
                    "ses_moved": {"type": "running"},
                    "ses_revoked": {"type": "running"},
                    "ses_stable": {"type": "running"}
                }}))
                .into_response();
            }
            let sid = path.rsplit('/').next().unwrap();
            let mut directory = root;
            match sid {
                "ses_moved" if reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst) != 0 => {
                    directory.push("elsewhere");
                }
                "ses_revoked" => app.note_session_placement_change(Some(sid)),
                _ => {}
            }
            Json(json!({"data": {"id": sid, "location": {"directory": directory}}})).into_response()
        }
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    h.app.native.replace_test_endpoint(listener.local_addr().unwrap());
    let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    let mut req = Request::builder()
        .uri(format!("{}/api/session/active?paginated=1", h.ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    req.extensions_mut().insert(Principal(CancellationToken::new()));
    let res = crate::opencode::proxy::relay(State(h.app.clone()), req).await.unwrap();
    assert_eq!(res.status(), Status::OK);
    let body: Value =
        serde_json::from_slice(&axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert_eq!(body["data"], json!({"ses_stable": {"type": "running"}}));
    assert_eq!(body["incomplete"], json!(true));
    task.abort();
}

#[tokio::test]
async fn active_sessions_recheck_batched_placements_and_point_read_unlisted_ids() {
    use axum::{Json, Router, body::Body, extract::Request, response::IntoResponse, routing::any};
    use std::sync::atomic::{AtomicUsize, Ordering};

    let h = Harness::new("active-batched-placement", false, false).await;
    let root = h.fixture.root.clone();
    let pages = Arc::new(AtomicUsize::new(0));
    let point_reads = Arc::new(AtomicUsize::new(0));
    let router = Router::new().fallback(any({
        let pages = pages.clone();
        let point_reads = point_reads.clone();
        move |req: Request<Body>| {
            let root = root.clone();
            let pages = pages.clone();
            let point_reads = point_reads.clone();
            async move {
                match req.uri().path() {
                    "/api/session/active" => {
                        let data: serde_json::Map<String, Value> =
                            (0..20).map(|id| (format!("ses_{id:02}"), json!({"type": "running"}))).collect();
                        Json(json!({"data":data})).into_response()
                    }
                    "/api/session" => {
                        let reverse = pages.fetch_add(1, Ordering::SeqCst) >= 2;
                        let rows: Vec<_> = (0..19)
                            .map(|id| {
                                let dir = if reverse && id == 0 { root.join("different") } else { root.clone() };
                                json!({"id":format!("ses_{id:02}"),"location":{"directory":dir}})
                            })
                            .collect();
                        Json(json!({"data":rows,"cursor":{"next":null}})).into_response()
                    }
                    "/api/session/ses_19" => {
                        point_reads.fetch_add(1, Ordering::SeqCst);
                        Json(json!({"data":{"id":"ses_19","location":{"directory":root}}})).into_response()
                    }
                    _ => Status::NOT_IMPLEMENTED.into_response(),
                }
            }
        }
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    h.app.native.replace_test_endpoint(listener.local_addr().unwrap());
    let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    let mut req = Request::builder()
        .uri(format!("{}/api/session/active?paginated=1", h.ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    req.extensions_mut().insert(Principal(CancellationToken::new()));
    let res = crate::opencode::proxy::relay(State(h.app.clone()), req).await.unwrap();
    let body: Value =
        serde_json::from_slice(&axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap()).unwrap();
    let rows = body["data"].as_object().unwrap();
    assert_eq!(rows.len(), 19);
    assert!(!rows.contains_key("ses_00") && rows.contains_key("ses_19"));
    assert_eq!(body["incomplete"], json!(true));
    assert_eq!(pages.load(Ordering::SeqCst), 3);
    assert_eq!(point_reads.load(Ordering::SeqCst), 3);
    task.abort();
}

#[tokio::test]
async fn active_sessions_keep_rows_beyond_a_blocked_lookup_without_skipping_it() {
    use axum::{Json, Router, body::Body, extract::Request, response::IntoResponse, routing::any};

    let h = Harness::new("active-blocked-lookup", false, false).await;
    let root = h.fixture.root.clone();
    let router = Router::new().fallback(any(move |req: Request<Body>| {
        let root = root.clone();
        async move {
            match req.uri().path() {
                "/api/session/active" => Json(json!({"data":{
                    "ses_blocked":{"type":"running"},
                    "ses_verified":{"type":"running"}
                }}))
                .into_response(),
                "/api/session/ses_blocked" => std::future::pending().await,
                "/api/session/ses_verified" => {
                    Json(json!({"data":{"id":"ses_verified","location":{"directory":root}}})).into_response()
                }
                _ => Status::NOT_IMPLEMENTED.into_response(),
            }
        }
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    h.app.native.replace_test_endpoint(listener.local_addr().unwrap());
    let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    crate::opencode::proxy::active_sessions::set_test_budgets(
        h.ws.id,
        Some(crate::opencode::proxy::active_sessions::ActiveBudgets {
            total: Duration::from_secs(2),
            publication_reserve: Duration::from_secs(1),
            final_proof_reserve: Duration::from_millis(650),
            page: Duration::from_secs(1),
        }),
    );

    let mut req = Request::builder()
        .uri(format!("{}/api/session/active?paginated=1", h.ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    req.extensions_mut().insert(Principal(CancellationToken::new()));
    let result = crate::opencode::proxy::relay(State(h.app.clone()), req).await;
    crate::opencode::proxy::active_sessions::set_test_budgets(h.ws.id, None);
    let res = result.unwrap();
    let body: Value =
        serde_json::from_slice(&axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert_eq!(body["data"], json!({"ses_verified":{"type":"running"}}));
    assert_eq!(body["incomplete"], json!(true));
    assert!(body.get("nextCursor").is_none());
    task.abort();
}
