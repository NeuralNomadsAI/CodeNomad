use super::Harness;
use crate::{auth::Principal, worktrees::owns_proof};
use axum::{
    Json, Router,
    body::Body,
    extract::{Request, State},
    http::{Method, StatusCode as Status},
    response::IntoResponse,
    routing::any,
};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

#[tokio::test]
async fn active_sessions_reserves_time_to_classify_a_stalled_foreign_lookup() {
    use crate::opencode::proxy::active_sessions::{ActiveBudgets, set_test_budgets};
    use std::sync::atomic::Ordering::Relaxed;

    let h = Harness::new("active-scoped-fallback", true, true).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    h.app.native.replace_test_endpoint(listener.local_addr().unwrap());
    let fixture = h.fixture.clone();
    let fallback = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let fallback_seen = fallback.clone();
    let router = Router::new().fallback(any(move |req: Request| {
        let fixture = fixture.clone();
        let fallback_seen = fallback_seen.clone();
        async move {
            match req.uri().path() {
                "/api/session/active" => Json(json!({"data": {
                    "ses_foreign": {"type": "running"},
                    "ses_linked": {"type": "running"}
                }}))
                .into_response(),
                "/api/session/ses_foreign" => std::future::pending().await,
                "/api/session" => {
                    if req.uri().query().is_some_and(|q| q.contains("order=asc")) {
                        fallback_seen.store(true, Relaxed);
                    }
                    Json(json!({"data": [], "cursor": {"next": null}})).into_response()
                }
                _ => super::fake_native(State(fixture), req).await,
            }
        }
    }));
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let linked = h.linked.as_ref().unwrap().to_str().unwrap();
    assert!(owns_proof(&h.app, &h.ws, linked).await.unwrap().is_some());
    set_test_budgets(
        h.ws.id,
        Some(ActiveBudgets {
            total: Duration::from_secs(8),
            publication_reserve: Duration::from_secs(3),
            final_proof_reserve: Duration::from_secs(1),
            page: Duration::from_secs(2),
        }),
    );
    let mut request = Request::get(format!("{}/api/session/active", h.ws.proxy_path)).body(Body::empty()).unwrap();
    request.extensions_mut().insert(Principal(CancellationToken::new()));
    let response = crate::opencode::proxy::relay(State(h.app.clone()), request).await;
    assert!(fallback.load(Relaxed), "point read expiry must leave time for the scoped list");
    let body = axum::body::to_bytes(response.unwrap().into_body(), 4096).await.unwrap();
    let body: Value = serde_json::from_slice(&body).unwrap();
    assert!(body["data"].get("ses_linked").is_some());
    assert!(body["data"].get("ses_foreign").is_none());

    // Paginated reads keep the same fallback reserve and lookup cap so a stalled foreign ids[0]
    // is classified as LookupFailed and resolved via the scoped list instead of exhausting filter_deadline.
    fallback.store(false, Relaxed);
    let mut paged_request =
        Request::get(format!("{}/api/session/active?paginated=1", h.ws.proxy_path)).body(Body::empty()).unwrap();
    paged_request.extensions_mut().insert(Principal(CancellationToken::new()));
    let paged_response = crate::opencode::proxy::relay(State(h.app.clone()), paged_request).await;
    set_test_budgets(h.ws.id, None);
    assert!(fallback.load(Relaxed), "paginated point read expiry must leave time for the scoped list");
    let paged_body = axum::body::to_bytes(paged_response.unwrap().into_body(), 4096).await.unwrap();
    let paged_body: Value = serde_json::from_slice(&paged_body).unwrap();
    assert_eq!(paged_body["paginated"], json!(true));
    assert!(paged_body.get("incomplete").is_none(), "{paged_body}");
    assert!(paged_body.get("nextCursor").is_none(), "{paged_body}");
    assert!(paged_body["data"].get("ses_linked").is_some(), "{paged_body}");
    assert!(paged_body["data"].get("ses_foreign").is_none(), "{paged_body}");
    server.abort();
}

#[tokio::test]
async fn owns_proof_and_active_sessions_handle_non_git_linked_proof_revocation_and_cancel_write() {
    let _git = crate::git::test_git_serial().await;

    // 1. Confirmed non-Git workspace returns Ok(None) (not Err(())) for another canonical
    //    directory under app.scope, so `/api/session/active` never 502s on non-Git workspaces.
    let non_git = Harness::new("owns-non-git", false, false).await;
    let sibling_in_scope = non_git.ws.path.parent().unwrap().join("sibling-other-project");
    std::fs::create_dir_all(&sibling_in_scope).unwrap();
    let sibling_str = dunce::canonicalize(&sibling_in_scope).unwrap().to_string_lossy().into_owned();
    let res = owns_proof(&non_git.app, &non_git.ws, &sibling_str).await;
    assert!(
        matches!(res, Ok(None)),
        "confirmed non-Git workspace must classify sibling directory as confirmed non-owned Ok(None)"
    );

    // 2. Git workspace with linked worktree: exercise `/api/session/active` on a COLD inventory
    //    (not prewarmed), verifying linked-worktree retention and CancelWrite attachment.
    let h = Harness::new("active-linked-proof", true, true).await;
    let linked = h.linked.clone().unwrap();
    let linked_str = linked.to_string_lossy().into_owned();

    let principal = Principal(CancellationToken::new());
    let mut req = Request::builder()
        .method(Method::GET)
        .uri(format!("{}/api/session/active", h.ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    req.extensions_mut().insert(principal);
    let response = crate::opencode::proxy::relay(State(h.app.clone()), req).await.unwrap();
    assert_eq!(response.status(), Status::OK);
    let cancel_abort = response
        .extensions()
        .get::<crate::shared::CancelWrite>()
        .and_then(crate::shared::CancelWrite::take)
        .expect("/api/session/active response must carry CancelWrite protection");
    let body = axum::body::to_bytes(response.into_body(), 64 * 1024).await.unwrap();
    let payload: Value = serde_json::from_slice(&body).unwrap();
    assert!(
        payload["data"].get("ses_linked").is_some(),
        "owned linked-worktree session must be included in cold /api/session/active: {payload}"
    );
    assert!(payload.get("incomplete").is_none());

    // 2b. Verify CancelWrite actually cancels a stalled write when linked registration authority
    //     changes via a fresh inventory that drops the linked worktree (without calling invalidate).
    let proof_before_drop = owns_proof(&h.app, &h.ws, &linked_str)
        .await
        .expect("owned linked worktree lookup must succeed")
        .expect("linked worktree must be owned");
    assert!(proof_before_drop.live(&h.app));
    h.fixture.drop_linked_registration.store(true, std::sync::atomic::Ordering::SeqCst);
    let _ = crate::worktrees::inventory::http_read(&h.app, &h.ws, crate::worktrees::inventory::ReadMode::Fresh)
        .await
        .unwrap();
    assert!(
        !proof_before_drop.live(&h.app),
        "OwnedProof::live must invalidate when fresh inventory drops a native registration"
    );
    tokio::time::timeout(Duration::from_secs(2), cancel_abort)
        .await
        .expect("CancelWrite abort future must resolve immediately when linked registration authority changes");
    h.fixture.drop_linked_registration.store(false, std::sync::atomic::Ordering::SeqCst);
    let _ = crate::worktrees::inventory::http_read(&h.app, &h.ws, crate::worktrees::inventory::ReadMode::Fresh)
        .await
        .unwrap();

    // 2c. Non-paginated callers (Solid / blank-session cleanup) get HTTP 502 on unresolved
    //     ownership instead of a truncated 200 map; `?paginated=1` gets 200 with `incomplete: true`.
    h.fixture.include_uncertain_session.store(true, std::sync::atomic::Ordering::SeqCst);
    let mut non_paginated = Request::builder()
        .method(Method::GET)
        .uri(format!("{}/api/session/active", h.ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    non_paginated.extensions_mut().insert(Principal(CancellationToken::new()));
    let non_paginated_err = crate::opencode::proxy::relay(State(h.app.clone()), non_paginated).await.unwrap_err();
    assert_eq!(non_paginated_err.0, Status::BAD_GATEWAY);

    let mut paginated = Request::builder()
        .method(Method::GET)
        .uri(format!("{}/api/session/active?paginated=1", h.ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    paginated.extensions_mut().insert(Principal(CancellationToken::new()));
    let paginated_resp = crate::opencode::proxy::relay(State(h.app.clone()), paginated).await.unwrap();
    assert_eq!(paginated_resp.status(), Status::OK);
    let paginated_body: Value =
        serde_json::from_slice(&axum::body::to_bytes(paginated_resp.into_body(), 64 * 1024).await.unwrap()).unwrap();
    assert_eq!(paginated_body["incomplete"], json!(true));
    assert!(paginated_body["data"].get("ses_linked").is_some());
    assert!(paginated_body["data"].get("ses_uncertain").is_none());
    h.fixture.include_uncertain_session.store(false, std::sync::atomic::Ordering::SeqCst);

    // 2d. Session moving to a foreign directory mid-scan (between initial lookup and publication
    //     recheck) must NOT be published even though its former checkout stays live.
    let foreign_dir = h._dir.0.join("foreign-other");
    std::fs::create_dir_all(&foreign_dir).unwrap();
    *h.fixture.move_linked_on_recheck.lock().unwrap() = Some((foreign_dir, 0));
    let mut moved_req = Request::builder()
        .method(Method::GET)
        .uri(format!("{}/api/session/active", h.ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    moved_req.extensions_mut().insert(Principal(CancellationToken::new()));
    let moved_resp = crate::opencode::proxy::relay(State(h.app.clone()), moved_req).await.unwrap();
    assert_eq!(moved_resp.status(), Status::OK);
    let moved_body: Value =
        serde_json::from_slice(&axum::body::to_bytes(moved_resp.into_body(), 64 * 1024).await.unwrap()).unwrap();
    assert!(
        moved_body["data"].get("ses_linked").is_none(),
        "session that moved elsewhere before publication must be omitted: {moved_body}"
    );
    *h.fixture.move_linked_on_recheck.lock().unwrap() = None;

    // 3. Opaque workspace-bound continuation cursor never exposes foreign session IDs and
    //    cannot be resolved by a second workspace in the SAME App cursor store.
    let second_ws_id = Uuid::new_v4();
    let mut second_ws = h.ws.clone();
    second_ws.id = second_ws_id;
    second_ws.proxy_path = format!("/workspaces/{second_ws_id}/instance");
    h.app.inner.lock().unwrap().workspaces.push(second_ws.clone());
    let token = h.app.issue_active_cursor(h.ws.id, "ses_foreign_secret".to_owned(), 0);
    assert!(!token.contains("ses_foreign_secret"));
    assert_eq!(h.app.resolve_active_cursor(h.ws.id, &token).map(|(sid, _)| sid).as_deref(), Some("ses_foreign_secret"));
    assert!(h.app.resolve_active_cursor(second_ws_id, &token).is_none());
    let mut cross_ws_req = Request::builder()
        .method(Method::GET)
        .uri(format!("{}/api/session/active?paginated=1&after={token}", second_ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    cross_ws_req.extensions_mut().insert(Principal(CancellationToken::new()));
    let cross_ws_err = crate::opencode::proxy::relay(State(h.app.clone()), cross_ws_req).await.unwrap_err();
    assert_eq!(cross_ws_err.0, Status::BAD_REQUEST);

    // 4. OwnedProof invalidates on registration invalidation even while the checkout still exists,
    //    and also after the linked worktree is removed on disk.
    let proof = owns_proof(&h.app, &h.ws, &linked_str)
        .await
        .expect("owned linked worktree lookup must succeed")
        .expect("linked worktree must be owned");
    assert!(proof.live(&h.app), "proof must be live while linked worktree registration is valid");
    crate::worktrees::linked::invalidate(&h.app);
    assert!(
        !proof.live(&h.app),
        "retained OwnedProof must invalidate immediately when worktree registration is revoked"
    );

    let proof2 = owns_proof(&h.app, &h.ws, &linked_str).await.unwrap().unwrap();
    assert!(proof2.live(&h.app));

    // 5. Catalogue::classify_directory separates a confirmed inventory miss (`Ok(None)`) from a
    //    registered tree whose live Git/identity check failed (`Err(())`).
    let cat = crate::worktrees::inventory::http_read(&h.app, &h.ws, crate::worktrees::inventory::ReadMode::Validated)
        .await
        .unwrap()
        .snapshot
        .catalogue()
        .unwrap();
    let unregistered_dir = h._dir.0.join("unregistered-other");
    std::fs::create_dir_all(&unregistered_dir).unwrap();
    assert!(
        matches!(cat.classify_directory(unregistered_dir.to_str().unwrap()), Ok(None)),
        "unregistered existing directory must classify as confirmed miss Ok(None)"
    );

    // 6. Stalled socket write: serve `/api/session/active` through real `WriteStallIo` +
    //    `abortable_service` over a small duplex pipe that fills before the response completes;
    //    corrupt/remove the linked worktree on disk WITHOUT invalidating the cache and verify
    //    the stalled connection aborts!
    {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let app_srv = h.app.clone();
        let router = axum::Router::new().fallback(any(move |mut req: Request| {
            let app = app_srv.clone();
            async move {
                req.extensions_mut().insert(Principal(CancellationToken::new()));
                crate::opencode::proxy::relay(State(app), req).await
            }
        }));
        let (mut client, server_io) = tokio::io::duplex(32);
        let cancel = crate::shared::WriteCancel::new();
        let io = crate::shared::WriteStallIo::new(server_io, Duration::from_secs(30), cancel.clone());
        let (conn_done_tx, conn_done_rx) = tokio::sync::oneshot::channel();
        let _conn = tokio::spawn(async move {
            let res = hyper::server::conn::http1::Builder::new()
                .serve_connection(hyper_util::rt::TokioIo::new(io), crate::shared::abortable_service(router, cancel))
                .await;
            let _ = conn_done_tx.send(res.is_ok());
        });
        let raw_req = format!("GET {}/api/session/active HTTP/1.1\r\nHost: localhost\r\n\r\n", h.ws.proxy_path);
        client.write_all(raw_req.as_bytes()).await.unwrap();
        // Read just 16 bytes of the HTTP status line so the server begins writing and stalls on
        // the 32-byte duplex buffer without finishing the response body.
        let mut prefix = [0u8; 16];
        tokio::time::timeout(Duration::from_secs(5), client.read_exact(&mut prefix)).await.unwrap().unwrap();
        assert!(prefix.starts_with(b"HTTP/1.1 200 OK"));
        // Filesystem-only revocation: remove the linked worktree's `.git` pointer on disk
        // (NO `invalidate()` call and NO cache refresh!).
        std::fs::remove_file(linked.join(".git")).unwrap();
        assert!(
            cat.classify_directory(&linked_str).is_err(),
            "registered tree whose live Git layout failed must classify as Err(()), not confirmed miss Ok(None)"
        );
        let conn_ok = tokio::time::timeout(Duration::from_secs(5), conn_done_rx)
            .await
            .expect("stalled socket write must abort promptly after filesystem-only checkout revocation")
            .unwrap();
        assert!(!conn_ok, "aborted stalled write must terminate the HTTP connection with an error");
    }

    assert!(!proof2.live(&h.app), "retained OwnedProof must report not live after linked checkout .git removal");

    // 7. Root OwnedProof invalidates when the root directory is replaced by a different directory
    //    at the exact same path (different directory identity).
    let root_dir_str = non_git.ws.location["directory"].as_str().unwrap().to_owned();
    let root_proof = owns_proof(&non_git.app, &non_git.ws, &root_dir_str).await.unwrap().unwrap();
    assert!(root_proof.live(&non_git.app));
    let moved_aside = non_git._dir.0.join("project-replaced");
    std::fs::rename(&non_git.ws.path, &moved_aside).unwrap();
    std::fs::create_dir(&non_git.ws.path).unwrap();
    assert!(
        !root_proof.live(&non_git.app),
        "Root OwnedProof must invalidate when the checkout directory is replaced at the same path"
    );
}

#[tokio::test]
async fn active_sessions_rechecks_after_mid_publication_move_and_warms_cold_inventory_past_root_session() {
    let h = Harness::new("active-mid-move", true, true).await;
    let linked = h.linked.clone().unwrap();
    let outside = h._dir.0.join("moved-outside-mid-recheck");
    std::fs::create_dir_all(&outside).unwrap();
    let root_dir = h.ws.path.clone();

    // Verify cold cache starts not warm.
    assert!(!crate::worktrees::is_inventory_warm(&h.app, &h.ws));

    // Replace the fake native endpoint with one serving BOTH `ses_a_root` (sorted first, fast)
    // and `ses_z_linked` (sorted second, requires linked inventory).
    let app_for_move = h.app.clone();
    let root_for_srv = root_dir.clone();
    let linked_for_srv = linked.clone();
    let outside_for_srv = outside.clone();
    let enable_mid_move = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let enable_mid_move_srv = enable_mid_move.clone();
    let ses_a_moved = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let ses_a_moved_srv = ses_a_moved.clone();
    let ses_z_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let ses_z_calls_srv = ses_z_calls.clone();

    let custom_router = Router::new().fallback(any(move |request: Request| {
        let app_for_move = app_for_move.clone();
        let root = root_for_srv.clone();
        let linked = linked_for_srv.clone();
        let outside = outside_for_srv.clone();
        let enable_mid_move = enable_mid_move_srv.clone();
        let ses_a_moved = ses_a_moved_srv.clone();
        let ses_z_calls = ses_z_calls_srv.clone();
        async move {
            let path = request.uri().path();
            match (request.method().clone(), path) {
                (Method::GET, "/api/location") => {
                    let requested = reqwest::Url::parse(&format!("http://localhost{}", request.uri()))
                        .ok()
                        .and_then(|url| {
                            url.query_pairs().find(|(k, _)| k == "location[directory]").map(|(_, v)| v.into_owned())
                        })
                        .unwrap_or_else(|| root.to_string_lossy().into_owned());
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
                (Method::GET, "/api/session/active") => Json(json!({
                    "data": {
                        "ses_a_root": {"type": "running"},
                        "ses_z_linked": {"type": "running"}
                    }
                }))
                .into_response(),
                (Method::GET, "/api/session/ses_a_root") => {
                    let dir = if ses_a_moved.load(std::sync::atomic::Ordering::SeqCst) { &outside } else { &root };
                    Json(json!({
                        "data": {"id": "ses_a_root", "projectID": "project_root_probe", "location": {"directory": dir}}
                    }))
                    .into_response()
                }
                (Method::GET, "/api/session/ses_z_linked") => {
                    let n = ses_z_calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    // During the first publication placement recheck of `ses_z_linked` (call 2),
                    // AFTER `ses_a_root` already passed its first placement check, move `ses_a_root`
                    // out of scope and fire `note_session_placement_change()`.
                    if enable_mid_move.load(std::sync::atomic::Ordering::SeqCst) && n == 1 {
                        tokio::time::sleep(Duration::from_millis(20)).await;
                        if !ses_a_moved.swap(true, std::sync::atomic::Ordering::SeqCst) {
                            app_for_move.note_session_placement_change(Some("ses_a_root"));
                        }
                    }
                    Json(json!({
                        "data": {"id": "ses_z_linked", "projectID": "project_root_probe", "location": {"directory": linked}}
                    }))
                    .into_response()
                }
                _ => Status::NOT_IMPLEMENTED.into_response(),
            }
        }
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let custom_addr = listener.local_addr().unwrap();
    let custom_task = tokio::spawn(async move {
        let _ = axum::serve(listener, custom_router).await;
    });
    h.app.native.replace_test_endpoint(custom_addr);

    // 1. Cold cache with `ses_a_root` sorted before `ses_z_linked`: inventory warms and both publish.
    let mut cold_req = Request::builder()
        .method(Method::GET)
        .uri(format!("{}/api/session/active?paginated=1", h.ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    cold_req.extensions_mut().insert(Principal(CancellationToken::new()));
    let cold_res = crate::opencode::proxy::relay(State(h.app.clone()), cold_req).await.unwrap();
    assert_eq!(cold_res.status(), Status::OK);
    let cold_body: Value =
        serde_json::from_slice(&axum::body::to_bytes(cold_res.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert!(cold_body["data"].get("ses_a_root").is_some());
    assert!(cold_body["data"].get("ses_z_linked").is_some());
    assert!(crate::worktrees::is_inventory_warm(&h.app, &h.ws));

    // 2. Mid-publication move: `ses_a_root` passes its placement recheck first, then moves while
    //    `ses_z_linked` is rechecking. The placement revision fence triggers a confirmation pass
    //    that drops `ses_a_root` before publishing!
    ses_z_calls.store(0, std::sync::atomic::Ordering::SeqCst);
    enable_mid_move.store(true, std::sync::atomic::Ordering::SeqCst);
    let mut move_req = Request::builder()
        .method(Method::GET)
        .uri(format!("{}/api/session/active", h.ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    move_req.extensions_mut().insert(Principal(CancellationToken::new()));
    let move_res = crate::opencode::proxy::relay(State(h.app.clone()), move_req).await.unwrap();
    assert_eq!(move_res.status(), Status::OK);
    let move_body: Value =
        serde_json::from_slice(&axum::body::to_bytes(move_res.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert!(
        move_body["data"].get("ses_a_root").is_none(),
        "session that moved after its first placement check must not publish: {move_body}"
    );
    assert!(move_body["data"].get("ses_z_linked").is_some());

    // 3. Invalidating the cached inventory immediately marks it NOT warm so a subsequent
    //    paginated `/api/session/active` keeps the full cold-scan budget while refreshing.
    crate::worktrees::inventory::invalidate(&h.app);
    assert!(!crate::worktrees::is_inventory_warm(&h.app, &h.ws), "expired/invalidated inventory must not report warm");

    // 4. Removing `linked/.git` DURING the final proof pass prevents `ses_z_linked` from
    //    publishing (paginated caller gets `incomplete: true` with `ses_z_linked` excluded).
    let remove_git_on_recheck = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let remove_git_hook = remove_git_on_recheck.clone();
    let linked_for_hook = linked.clone();
    let linked_match = linked.to_string_lossy().into_owned();
    crate::opencode::proxy::active_sessions::set_test_proof_hook(
        h.ws.id,
        Some(Arc::new(move |dir: &str| {
            if dir == linked_match && remove_git_hook.swap(false, std::sync::atomic::Ordering::SeqCst) {
                let _ = std::fs::remove_file(linked_for_hook.join(".git"));
            }
        })),
    );
    let linked_for_rm = linked.clone();
    let root_for_rm = root_dir.clone();
    let rm_router = Router::new().fallback(any(move |request: Request| {
        let linked = linked_for_rm.clone();
        let root = root_for_rm.clone();
        async move {
            let path = request.uri().path();
            match (request.method().clone(), path) {
                (Method::GET, "/api/location") => {
                    let requested = reqwest::Url::parse(&format!("http://localhost{}", request.uri()))
                        .ok()
                        .and_then(|url| {
                            url.query_pairs().find(|(k, _)| k == "location[directory]").map(|(_, v)| v.into_owned())
                        })
                        .unwrap_or_else(|| root.to_string_lossy().into_owned());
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
                (Method::GET, "/api/session") => Json(json!({
                    "data": [{"id": "ses_z_linked", "projectID": "project_root_probe", "location": {"directory": linked}}],
                    "cursor": {"next": null}
                }))
                .into_response(),
                (Method::GET, "/api/session/active") => Json(json!({
                    "data": {"ses_z_linked": {"type": "running"}}
                }))
                .into_response(),
                (Method::GET, "/api/session/ses_z_linked") => Json(json!({
                    "data": {"id": "ses_z_linked", "projectID": "project_root_probe", "location": {"directory": linked}}
                }))
                .into_response(),
                _ => Status::NOT_IMPLEMENTED.into_response(),
            }
        }
    }));
    let rm_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let rm_addr = rm_listener.local_addr().unwrap();
    let rm_task = tokio::spawn(async move {
        let _ = axum::serve(rm_listener, rm_router).await;
    });
    h.app.native.replace_test_endpoint(rm_addr);
    let mut rm_req = Request::builder()
        .method(Method::GET)
        .uri(format!("{}/api/session/active?paginated=1", h.ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    rm_req.extensions_mut().insert(Principal(CancellationToken::new()));
    let rm_res = crate::opencode::proxy::relay(State(h.app.clone()), rm_req).await.unwrap();
    crate::opencode::proxy::active_sessions::set_test_proof_hook(h.ws.id, None);
    assert_eq!(rm_res.status(), Status::OK);
    let rm_body: Value =
        serde_json::from_slice(&axum::body::to_bytes(rm_res.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert!(
        rm_body["data"].get("ses_z_linked").is_none() && rm_body["incomplete"] == true,
        "checkout .git removed during verification must exclude ses_z_linked before publication: {rm_body}"
    );

    rm_task.abort();
    custom_task.abort();
}
