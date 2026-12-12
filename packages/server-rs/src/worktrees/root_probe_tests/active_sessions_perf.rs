use super::Harness;
use crate::{auth::Principal, opencode::proxy::active_sessions::shared_watcher};
use axum::{
    Json, Router,
    body::Body,
    extract::{Request, State},
    http::{Method, StatusCode},
    response::IntoResponse,
    routing::any,
};
use futures_util::future::join_all;
use serde_json::{Value, json};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn active_sessions_shared_watcher_multiplexes_16_concurrent_requests_cleans_up_and_revokes() {
    let h = Harness::new("active-shared-watcher-16", true, true).await;
    let root = h.ws.path.clone();
    let linked = h.linked.clone().unwrap();

    // Warm inventory so all 16 concurrent requests hit the steady-state path simultaneously.
    crate::worktrees::inventory::http_read(&h.app, &h.ws, crate::worktrees::inventory::ReadMode::Validated)
        .await
        .unwrap();

    assert_eq!(shared_watcher().path_refcount(&root), 0);
    assert_eq!(shared_watcher().path_refcount(&linked), 0);

    let responses = join_all((0..16).map(|_| {
        let app = h.app.clone();
        let uri = format!("{}/api/session/active", h.ws.proxy_path);
        async move {
            let mut req = Request::builder().method(Method::GET).uri(uri).body(Body::empty()).unwrap();
            req.extensions_mut().insert(Principal(CancellationToken::new()));
            crate::opencode::proxy::relay(State(app), req).await.unwrap()
        }
    }))
    .await;

    // While all 16 responses are still alive (holding their CancelWrite -> ActiveCheckoutGuard
    // leases), every checkout path has refcount == 16 on the shared registry.
    assert_eq!(shared_watcher().path_refcount(&root), 16);
    assert_eq!(shared_watcher().path_refcount(&linked), 16);

    // Take CancelWrite abort futures from two concurrent responses and keep the other 14 alive,
    // then revoke `linked/.git` on disk: both concurrent abort futures must fire immediately.
    let mut responses = responses;
    let cancel_a = responses
        .pop()
        .unwrap()
        .extensions()
        .get::<crate::shared::CancelWrite>()
        .and_then(crate::shared::CancelWrite::take)
        .expect("response A must carry CancelWrite");
    let cancel_b = responses
        .pop()
        .unwrap()
        .extensions()
        .get::<crate::shared::CancelWrite>()
        .and_then(crate::shared::CancelWrite::take)
        .expect("response B must carry CancelWrite");

    // Verify remaining 14 responses still carry valid payloads before revocation.
    for res in responses.drain(..) {
        assert_eq!(res.status(), StatusCode::OK);
        let body: Value =
            serde_json::from_slice(&axum::body::to_bytes(res.into_body(), 64 * 1024).await.unwrap()).unwrap();
        assert!(body["data"].get("ses_linked").is_some(), "{body}");
    }
    // Only the two held CancelWrite futures remain subscribed.
    shared_watcher().wait_pending_unwatches().await;
    assert_eq!(shared_watcher().path_refcount(&linked), 2);

    std::fs::remove_file(linked.join(".git")).unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        tokio::join!(cancel_a, cancel_b);
    })
    .await
    .expect("both concurrent responses must receive checkout revocation from the shared watcher");

    // Once all guards drop, RAII cleanup removes every refcount for this workspace's paths.
    shared_watcher().wait_pending_unwatches().await;
    assert_eq!(shared_watcher().path_refcount(&root), 0);
    assert_eq!(shared_watcher().path_refcount(&linked), 0);
}

#[tokio::test]
async fn active_sessions_non_paginated_batches_owned_sessions_with_zero_point_reads_and_preserves_fences() {
    let h = Harness::new("active-non-paged-batch", true, true).await;
    let root = h.ws.path.clone();
    let linked = h.linked.clone().unwrap();
    let foreign = h._dir.0.join("foreign-non-paged");
    std::fs::create_dir_all(&foreign).unwrap();
    let foreign = dunce::canonicalize(&foreign).unwrap();

    let owned_point_reads = Arc::new(AtomicUsize::new(0));
    let foreign_point_reads = Arc::new(AtomicUsize::new(0));
    let catalogue_reads = Arc::new(AtomicUsize::new(0));
    let oob_move_ses5 = Arc::new(AtomicBool::new(false));
    let oob_move_ses7 = Arc::new(AtomicBool::new(false));
    let move_ses5_after_first_list = Arc::new(AtomicBool::new(false));

    let router = Router::new().fallback(any({
        let (
            root,
            linked,
            foreign,
            owned_point_reads,
            foreign_point_reads,
            catalogue_reads,
            oob_move_ses5,
            oob_move_ses7,
            move_after,
        ) = (
            root.clone(),
            linked.clone(),
            foreign.clone(),
            owned_point_reads.clone(),
            foreign_point_reads.clone(),
            catalogue_reads.clone(),
            oob_move_ses5.clone(),
            oob_move_ses7.clone(),
            move_ses5_after_first_list.clone(),
        );
        move |req: Request<Body>| {
            let (
                root,
                linked,
                foreign,
                owned_point_reads,
                foreign_point_reads,
                catalogue_reads,
                oob_move_ses5,
                oob_move_ses7,
                move_after,
            ) = (
                root.clone(),
                linked.clone(),
                foreign.clone(),
                owned_point_reads.clone(),
                foreign_point_reads.clone(),
                catalogue_reads.clone(),
                oob_move_ses5.clone(),
                oob_move_ses7.clone(),
                move_after.clone(),
            );
            async move {
                match (req.method().clone(), req.uri().path()) {
                    (Method::GET, "/api/location") => Json(json!({
                        "directory": root,
                        "project": {"id": "project_batch_np", "directory": root, "canonical": root}
                    }))
                    .into_response(),
                    (Method::POST, "/api/worktree/refresh") => StatusCode::NO_CONTENT.into_response(),
                    (Method::GET, "/api/worktree") => {
                        Json(json!([{"directory": root}, {"directory": linked}])).into_response()
                    }
                    (Method::GET, "/api/session/active") => {
                        let mut data = serde_json::Map::new();
                        for i in 0..25 {
                            data.insert(format!("ses_own_{i:02}"), json!({"type": "running"}));
                        }
                        data.insert("ses_foreign_same_proj".into(), json!({"type": "running"}));
                        data.insert("ses_foreign_ws".into(), json!({"type": "running"}));
                        data.insert("ses_foreign_other".into(), json!({"type": "running"}));
                        Json(json!({"data": data})).into_response()
                    }
                    (Method::GET, "/api/session") => {
                        let call = catalogue_reads.fetch_add(1, Ordering::SeqCst);
                        if move_after.load(Ordering::SeqCst) && call >= 1 {
                            oob_move_ses5.store(true, Ordering::SeqCst);
                        }
                        let mut rows: Vec<Value> = (0..25)
                            .map(|i| {
                                let dir = if (i == 5 && oob_move_ses5.load(Ordering::SeqCst))
                                    || (i == 7 && oob_move_ses7.load(Ordering::SeqCst))
                                {
                                    &foreign
                                } else if i % 2 == 0 {
                                    &root
                                } else {
                                    &linked
                                };
                                json!({
                                    "id": format!("ses_own_{i:02}"),
                                    "projectID": "project_batch_np",
                                    "location": {"directory": dir}
                                })
                            })
                            .collect();
                        rows.push(json!({
                            "id": "ses_foreign_same_proj",
                            "projectID": "project_batch_np",
                            "location": {"directory": foreign}
                        }));
                        rows.push(json!({
                            "id": "ses_foreign_ws",
                            "projectID": "project_batch_np",
                            "location": {"directory": root, "workspaceID": "ws_remote"}
                        }));
                        Json(json!({"data": rows, "cursor": {"next": null}})).into_response()
                    }
                    (Method::GET, "/api/session/ses_foreign_other") => {
                        foreign_point_reads.fetch_add(1, Ordering::SeqCst);
                        Json(json!({
                            "data": {
                                "id": "ses_foreign_other",
                                "projectID": "project_unrelated",
                                "location": {"directory": foreign}
                            }
                        }))
                        .into_response()
                    }
                    (Method::GET, path) if path.starts_with("/api/session/ses_own_") => {
                        owned_point_reads.fetch_add(1, Ordering::SeqCst);
                        let sid = path.rsplit('/').next().unwrap();
                        Json(json!({
                            "data": {"id": sid, "projectID": "project_batch_np", "location": {"directory": root}}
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

    let send_non_paged = |app: crate::Shared, proxy_path: String| async move {
        let mut req = Request::builder()
            .method(Method::GET)
            .uri(format!("{proxy_path}/api/session/active"))
            .body(Body::empty())
            .unwrap();
        req.extensions_mut().insert(Principal(CancellationToken::new()));
        crate::opencode::proxy::relay(State(app), req).await
    };

    // 1. Steady state: 25 owned sessions + 3 foreign sessions. Non-paginated must resolve ALL 25
    //    owned sessions via batch catalogue with ZERO `/api/session/{id}` point reads for them
    //    and fuse Step 4 with Step 5 on the calm path (3 catalogue reads total).
    let res = send_non_paged(h.app.clone(), h.ws.proxy_path.clone()).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let body: Value =
        serde_json::from_slice(&axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert_eq!(body["data"].as_object().unwrap().len(), 25, "{body}");
    assert!(body["data"].get("ses_foreign_same_proj").is_none());
    assert!(body["data"].get("ses_foreign_ws").is_none());
    assert!(body["data"].get("ses_foreign_other").is_none());
    assert!(body.get("paginated").is_none());
    assert!(body.get("incomplete").is_none());
    assert_eq!(
        owned_point_reads.load(Ordering::SeqCst),
        0,
        "non-paginated /api/session/active must not issue per-ID point reads for catalogue-placed owned sessions"
    );
    assert_eq!(foreign_point_reads.load(Ordering::SeqCst), 1, "only the unplaced other-project foreign ID falls back");
    assert_eq!(
        catalogue_reads.load(Ordering::SeqCst),
        3,
        "constant 3 batched catalogue reads on calm path independent of N=25"
    );

    // 2. Out-of-band move between Step 2 and Step 5c (withheld SSE): calm-path confirm-fwd falls
    //    back to Step 4 reconciliation and omits the moved session cleanly with zero point reads.
    catalogue_reads.store(0, Ordering::SeqCst);
    owned_point_reads.store(0, Ordering::SeqCst);
    move_ses5_after_first_list.store(true, Ordering::SeqCst);
    let moved_res = send_non_paged(h.app.clone(), h.ws.proxy_path.clone()).await.unwrap();
    assert_eq!(moved_res.status(), StatusCode::OK);
    let moved_body: Value =
        serde_json::from_slice(&axum::body::to_bytes(moved_res.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert_eq!(moved_body["data"].as_object().unwrap().len(), 24, "{moved_body}");
    assert!(moved_body["data"].get("ses_own_05").is_none(), "OOB-moved session must be omitted");
    assert_eq!(owned_point_reads.load(Ordering::SeqCst), 0);

    // 3. Out-of-band move during Step 5b proof pass (withheld SSE): calm-path mismatch triggers
    //    Step 4 reconciliation for ses_own_05, and a subsequent OOB move of ses_own_07 during the
    //    reconciled Step 5b proof pass fails closed with 502.
    move_ses5_after_first_list.store(false, Ordering::SeqCst);
    oob_move_ses5.store(false, Ordering::SeqCst);
    oob_move_ses7.store(false, Ordering::SeqCst);
    let oob_hook_5 = oob_move_ses5.clone();
    let oob_hook_7 = oob_move_ses7.clone();
    let hook_hits = Arc::new(AtomicUsize::new(0));
    let linked_match = linked.to_string_lossy().into_owned();
    crate::opencode::proxy::active_sessions::set_test_proof_hook(
        h.ws.id,
        Some(Arc::new(move |dir: &str| {
            if dir == linked_match {
                if hook_hits.fetch_add(1, Ordering::SeqCst) == 0 {
                    oob_hook_5.store(true, Ordering::SeqCst);
                } else {
                    oob_hook_7.store(true, Ordering::SeqCst);
                }
            }
        })),
    );
    let err = send_non_paged(h.app.clone(), h.ws.proxy_path.clone()).await.unwrap_err();
    crate::opencode::proxy::active_sessions::set_test_proof_hook(h.ws.id, None);
    assert_eq!(err.0, StatusCode::BAD_GATEWAY, "OOB move during Step 5b must fail closed on non-paginated path");

    // 4. In-flight brokered placement mutation guard (withheld SSE): fails closed with 502.
    oob_move_ses5.store(false, Ordering::SeqCst);
    oob_move_ses7.store(false, Ordering::SeqCst);
    {
        let _guard = h.app.begin_session_placement_mutation(Some("ses_own_05"));
        let err = send_non_paged(h.app.clone(), h.ws.proxy_path.clone()).await.unwrap_err();
        assert_eq!(err.0, StatusCode::BAD_GATEWAY, "in-flight brokered mutation must fence non-paginated response");
    }

    shared_watcher().wait_pending_unwatches().await;
    server.abort();
}

#[tokio::test]
async fn active_sessions_linked_owned_proof_watch_targets_carry_directory_identities() {
    let h = Harness::new("active-linked-watch-targets", true, true).await;
    let root = h.ws.path.clone();
    let linked = h.linked.clone().unwrap();
    let linked_str = linked.to_string_lossy().into_owned();

    let proof = crate::worktrees::owns_proof(&h.app, &h.ws, &linked_str)
        .await
        .expect("owned linked worktree lookup must succeed")
        .expect("linked worktree must be owned");

    let targets = proof.watch_targets();
    let lookup_id = |expected_path: &std::path::Path| {
        let canonical = dunce::simplified(expected_path);
        targets
            .iter()
            .find(|(p, _)| dunce::simplified(p) == canonical)
            .and_then(|(_, id)| id.as_deref())
            .map(str::to_owned)
    };

    let expected_linked_id = crate::files::directory_identity(&linked).unwrap();
    let expected_root_id = crate::files::directory_identity(&root).unwrap();
    let expected_common_id = crate::files::directory_identity(&root.join(".git")).unwrap();
    let linked_admin = {
        let git_text = std::fs::read_to_string(linked.join(".git")).unwrap();
        let raw = git_text.trim().strip_prefix("gitdir:").unwrap().trim();
        let p = std::path::Path::new(raw);
        dunce::canonicalize(if p.is_absolute() { p.to_path_buf() } else { linked.join(p) }).unwrap()
    };
    let expected_admin_id = crate::files::directory_identity(&linked_admin).unwrap();

    assert_eq!(
        lookup_id(&linked).as_deref(),
        Some(expected_linked_id.as_str()),
        "OwnedProof::Linked::watch_targets must carry in-memory identity for linked checkout: {targets:?}"
    );
    assert_eq!(
        lookup_id(&root).as_deref(),
        Some(expected_root_id.as_str()),
        "OwnedProof::Linked::watch_targets must carry in-memory identity for root checkout: {targets:?}"
    );
    assert_eq!(
        lookup_id(&linked_admin).as_deref(),
        Some(expected_admin_id.as_str()),
        "OwnedProof::Linked::watch_targets must carry in-memory identity for linked admin dir: {targets:?}"
    );
    assert_eq!(
        lookup_id(&root.join(".git")).as_deref(),
        Some(expected_common_id.as_str()),
        "OwnedProof::Linked::watch_targets must carry in-memory identity for common .git dir: {targets:?}"
    );
}

#[tokio::test]
async fn active_sessions_non_paginated_below_threshold_uses_point_reads_without_catalogue() {
    let h = Harness::new("active-non-paged-thresh", true, true).await;
    let root = h.ws.path.clone();
    let linked = h.linked.clone().unwrap();
    let foreign = h._dir.0.join("foreign-non-paged-thresh");
    std::fs::create_dir_all(&foreign).unwrap();
    let foreign = dunce::canonicalize(&foreign).unwrap();

    let owned_count = 4usize;
    let foreign_count = Arc::new(AtomicUsize::new(1));
    let owned_point_reads = Arc::new(AtomicUsize::new(0));
    let foreign_point_reads = Arc::new(AtomicUsize::new(0));
    let catalogue_reads = Arc::new(AtomicUsize::new(0));

    let router = Router::new().fallback(any({
        let (root, linked, foreign, foreign_count, owned_point_reads, foreign_point_reads, catalogue_reads) = (
            root.clone(),
            linked.clone(),
            foreign.clone(),
            foreign_count.clone(),
            owned_point_reads.clone(),
            foreign_point_reads.clone(),
            catalogue_reads.clone(),
        );
        move |req: Request<Body>| {
            let (root, linked, foreign, foreign_count, owned_point_reads, foreign_point_reads, catalogue_reads) = (
                root.clone(),
                linked.clone(),
                foreign.clone(),
                foreign_count.clone(),
                owned_point_reads.clone(),
                foreign_point_reads.clone(),
                catalogue_reads.clone(),
            );
            async move {
                let f_count = foreign_count.load(Ordering::SeqCst);
                match (req.method().clone(), req.uri().path()) {
                    (Method::GET, "/api/location") => Json(json!({
                        "directory": root,
                        "project": {"id": "project_thresh_np", "directory": root, "canonical": root}
                    }))
                    .into_response(),
                    (Method::POST, "/api/worktree/refresh") => StatusCode::NO_CONTENT.into_response(),
                    (Method::GET, "/api/worktree") => {
                        Json(json!([{"directory": root}, {"directory": linked}])).into_response()
                    }
                    (Method::GET, "/api/session/active") => {
                        let mut data = serde_json::Map::new();
                        for i in 0..owned_count {
                            data.insert(format!("ses_own_{i:02}"), json!({"type": "running"}));
                        }
                        for i in 0..f_count {
                            data.insert(format!("ses_foreign_{i:02}"), json!({"type": "running"}));
                        }
                        Json(json!({"data": data})).into_response()
                    }
                    (Method::GET, "/api/session") => {
                        catalogue_reads.fetch_add(1, Ordering::SeqCst);
                        let mut rows: Vec<Value> = (0..owned_count)
                            .map(|i| {
                                let dir = if i % 2 == 0 { &root } else { &linked };
                                json!({
                                    "id": format!("ses_own_{i:02}"),
                                    "projectID": "project_thresh_np",
                                    "location": {"directory": dir}
                                })
                            })
                            .collect();
                        for i in 0..f_count {
                            rows.push(json!({
                                "id": format!("ses_foreign_{i:02}"),
                                "projectID": "project_thresh_np",
                                "location": {"directory": foreign}
                            }));
                        }
                        Json(json!({"data": rows, "cursor": {"next": null}})).into_response()
                    }
                    (Method::GET, path) if path.starts_with("/api/session/ses_own_") => {
                        owned_point_reads.fetch_add(1, Ordering::SeqCst);
                        let sid = path.rsplit('/').next().unwrap();
                        let idx: usize = sid.trim_start_matches("ses_own_").parse().unwrap();
                        let dir = if idx % 2 == 0 { &root } else { &linked };
                        Json(json!({
                            "data": {"id": sid, "projectID": "project_thresh_np", "location": {"directory": dir}}
                        }))
                        .into_response()
                    }
                    (Method::GET, path) if path.starts_with("/api/session/ses_foreign_") => {
                        foreign_point_reads.fetch_add(1, Ordering::SeqCst);
                        let sid = path.rsplit('/').next().unwrap();
                        Json(json!({
                            "data": {"id": sid, "projectID": "project_thresh_np", "location": {"directory": foreign}}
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

    let send_active = |app: crate::Shared, proxy_path: String, query: &'static str| async move {
        let mut req = Request::builder()
            .method(Method::GET)
            .uri(format!("{proxy_path}/api/session/active{query}"))
            .body(Body::empty())
            .unwrap();
        req.extensions_mut().insert(Principal(CancellationToken::new()));
        crate::opencode::proxy::relay(State(app), req).await
    };

    // 1. Non-paginated with 5 total sessions (4 owned + 1 foreign, below threshold 24):
    //    must skip GET /api/session?project=... completely and use direct per-ID point reads
    //    (3 passes on calm path: Step 2 + Step 5c fwd & rev).
    let res = send_active(h.app.clone(), h.ws.proxy_path.clone(), "").await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let body: Value =
        serde_json::from_slice(&axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert_eq!(body["data"].as_object().unwrap().len(), owned_count, "{body}");
    assert!(body["data"].get("ses_foreign_00").is_none());
    assert_eq!(
        catalogue_reads.load(Ordering::SeqCst),
        0,
        "non-paginated below threshold must not call batched catalogue GET /api/session"
    );
    assert_eq!(
        owned_point_reads.load(Ordering::SeqCst),
        owned_count * 3,
        "4 owned sessions should use per-ID reads across Step 2 and Step 5c fwd + rev on calm path"
    );
    assert_eq!(foreign_point_reads.load(Ordering::SeqCst), 1);

    // 2. Paginated mode with the same 5 sessions stays catalogue-batched (3 passes on calm path).
    catalogue_reads.store(0, Ordering::SeqCst);
    owned_point_reads.store(0, Ordering::SeqCst);
    foreign_point_reads.store(0, Ordering::SeqCst);
    let paged_res = send_active(h.app.clone(), h.ws.proxy_path.clone(), "?paginated=1").await.unwrap();
    assert_eq!(paged_res.status(), StatusCode::OK);
    let paged_body: Value =
        serde_json::from_slice(&axum::body::to_bytes(paged_res.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert_eq!(paged_body["data"].as_object().unwrap().len(), owned_count, "{paged_body}");
    assert_eq!(paged_body["paginated"], Value::Bool(true));
    assert_eq!(catalogue_reads.load(Ordering::SeqCst), 3, "paginated mode must keep batched catalogue reads");
    assert_eq!(owned_point_reads.load(Ordering::SeqCst), 0);
    assert_eq!(foreign_point_reads.load(Ordering::SeqCst), 0);

    // 3. Non-paginated with 24 total sessions (4 owned + 20 foreign):
    //    Step 2 batches (>= 24), while Step 5c and CancelWrite use per-ID reads (4 < 24).
    foreign_count.store(20, Ordering::SeqCst);
    catalogue_reads.store(0, Ordering::SeqCst);
    owned_point_reads.store(0, Ordering::SeqCst);
    foreign_point_reads.store(0, Ordering::SeqCst);
    let mut mixed_res = send_active(h.app.clone(), h.ws.proxy_path.clone(), "").await.unwrap();
    assert_eq!(mixed_res.status(), StatusCode::OK);
    let cancel_fut = mixed_res
        .extensions_mut()
        .remove::<crate::shared::CancelWrite>()
        .and_then(|cw| cw.take())
        .expect("mixed response must carry CancelWrite");
    let mixed_body: Value =
        serde_json::from_slice(&axum::body::to_bytes(mixed_res.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert_eq!(mixed_body["data"].as_object().unwrap().len(), owned_count, "{mixed_body}");
    assert_eq!(
        catalogue_reads.load(Ordering::SeqCst),
        1,
        "only Step 2 (24 active IDs) should batch; Step 5c (4 owned) must use per-ID reads"
    );
    assert_eq!(owned_point_reads.load(Ordering::SeqCst), owned_count * 2);
    assert_eq!(foreign_point_reads.load(Ordering::SeqCst), 0);

    // Let CancelWrite's proof_and_placement_watch run one pass and confirm it stays per-ID too.
    let _ = tokio::time::timeout(Duration::from_millis(80), cancel_fut).await;
    assert_eq!(
        catalogue_reads.load(Ordering::SeqCst),
        1,
        "CancelWrite with 4 owned sessions must not issue catalogue reads"
    );
    assert!(
        owned_point_reads.load(Ordering::SeqCst) > owned_count * 2,
        "CancelWrite must confirm the 4 owned sessions via per-ID reads"
    );

    shared_watcher().wait_pending_unwatches().await;
    server.abort();
}
