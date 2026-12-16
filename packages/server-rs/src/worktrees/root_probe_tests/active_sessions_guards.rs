use super::{Harness, git_fixture};
use crate::auth::Principal;
use axum::{
    Json,
    extract::State,
    http::{Method, StatusCode as Status},
    response::IntoResponse,
};
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

#[tokio::test]
async fn active_sessions_guards_two_checkout_revocation_shared_deadline_and_foreign_isolation() {
    use axum::{Router, body::Body, http::Request, routing::any};
    use tokio_util::sync::CancellationToken;

    let h = Harness::new("active-r8-guards", true, true).await;
    let root_dir = h.ws.path.clone();
    let linked_a = h.linked.clone().unwrap();
    // Create a second linked worktree (`linked-b`) in the same repo so we have two distinct
    // linked checkouts A and B.
    let linked_b_raw = h._dir.0.join("linked-b");
    git_fixture(&root_dir, &["worktree", "add", "--quiet", "--detach", linked_b_raw.to_str().unwrap()]).await;
    let linked_b = dunce::canonicalize(&linked_b_raw).unwrap();
    let linked_a_git_backup = std::fs::read(linked_a.join(".git")).unwrap();
    let linked_a_admin_dir = {
        let git_text = String::from_utf8(linked_a_git_backup.clone()).unwrap();
        let raw = git_text.trim().strip_prefix("gitdir:").unwrap().trim();
        let path = Path::new(raw);
        if path.is_absolute() { path.to_path_buf() } else { linked_a.join(path) }
    };
    let linked_a_commondir_path = linked_a_admin_dir.join("commondir");
    let linked_a_commondir_backup = std::fs::read(&linked_a_commondir_path).unwrap();
    let foreign_same_proj = h._dir.0.join("foreign-unowned-checkout");
    std::fs::create_dir_all(&foreign_same_proj).unwrap();
    let foreign_same_proj = dunce::canonicalize(&foreign_same_proj).unwrap();

    let linked_a_str = linked_a.to_string_lossy().into_owned();
    let linked_b_str = linked_b.to_string_lossy().into_owned();

    let mode = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let mode_srv = mode.clone();
    let slow_tail = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let slow_tail_srv = slow_tail.clone();
    let root_srv = root_dir.clone();
    let a_srv = linked_a.clone();
    let b_srv = linked_b.clone();
    let foreign_srv = foreign_same_proj.clone();

    let router = Router::new().fallback(any(move |request: Request<Body>| {
        let mode = mode_srv.clone();
        let slow_tail = slow_tail_srv.clone();
        let root = root_srv.clone();
        let linked_a = a_srv.clone();
        let linked_b = b_srv.clone();
        let foreign_dir = foreign_srv.clone();
        async move {
            let path = request.uri().path();
            let current_mode = mode.load(std::sync::atomic::Ordering::SeqCst);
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
                    if current_mode == 2 {
                        // Cold inventory near the shared filter deadline.
                        tokio::time::sleep(Duration::from_millis(160)).await;
                    }
                    Json(json!([{"directory": root}, {"directory": linked_a}, {"directory": linked_b}])).into_response()
                }
                (Method::POST, "/api/worktree/refresh") => Status::NO_CONTENT.into_response(),
                (Method::GET, "/api/session") => {
                    // Mode 3: healthy workspace with foreign broken lookups outside the 2-page desc
                    // batch window (`ses_foreign_same_proj` + `ses_foreign_ws` discovered by
                    // `resolve_failed_active_lookups` asc scan; `ses_foreign_broken` absent).
                    // Mode 4: workspace with an owned broken lookup outside the 2-page desc batch
                    // window (`ses_own_broken` discovered by `resolve_failed_active_lookups` asc scan).
                    let is_asc = request.uri().query().is_some_and(|q| q.contains("order=asc"));
                    let mut rows = vec![
                        json!({"id": "ses_a", "projectID": "project_root_probe", "location": {"directory": linked_a}}),
                        json!({"id": "ses_b", "projectID": "project_root_probe", "location": {"directory": linked_b}}),
                    ];
                    if is_asc {
                        rows.push(json!({"id": "ses_foreign_same_proj", "projectID": "project_root_probe", "location": {"directory": foreign_dir}}));
                        rows.push(json!({"id": "ses_foreign_ws", "projectID": "project_root_probe", "location": {"directory": root, "workspaceID": "ws_remote"}}));
                        if current_mode == 4 {
                            rows.push(json!({"id": "ses_own_broken", "projectID": "project_root_probe", "location": {"directory": root}}));
                        }
                    }
                    Json(json!({"data": rows, "cursor": {"next": null}})).into_response()
                }
                (Method::GET, "/api/session/active") => {
                    if current_mode == 2 && slow_tail.load(std::sync::atomic::Ordering::SeqCst) {
                        // Delay upstream headers before cold inventory runs so both share one deadline.
                        tokio::time::sleep(Duration::from_millis(150)).await;
                    }
                    let data = match current_mode {
                        2 => json!({
                            "ses_01": {"type": "running"},
                            "ses_02": {"type": "running"},
                            "ses_03": {"type": "running"},
                            "ses_04": {"type": "running"},
                        }),
                        3 => json!({
                            "ses_a": {"type": "running"},
                            "ses_b": {"type": "running"},
                            "ses_foreign_broken": {"type": "running"},
                            "ses_foreign_same_proj": {"type": "running"},
                            "ses_foreign_ws": {"type": "running"},
                        }),
                        4 => json!({
                            "ses_a": {"type": "running"},
                            "ses_own_broken": {"type": "running"},
                        }),
                        _ => json!({
                            "ses_a": {"type": "running"},
                            "ses_b": {"type": "running"},
                        }),
                    };
                    Json(json!({ "data": data })).into_response()
                }
                (Method::GET, "/api/session/ses_a") => Json(json!({
                    "data": {"id": "ses_a", "projectID": "project_root_probe", "location": {"directory": linked_a}}
                }))
                .into_response(),
                (Method::GET, "/api/session/ses_b") => Json(json!({
                    "data": {"id": "ses_b", "projectID": "project_root_probe", "location": {"directory": linked_b}}
                }))
                .into_response(),
                (Method::GET, "/api/session/ses_01") => Json(json!({
                    "data": {"id": "ses_01", "projectID": "project_root_probe", "location": {"directory": root}}
                }))
                .into_response(),
                (Method::GET, "/api/session/ses_02") => {
                    if current_mode == 2 {
                        tokio::time::sleep(Duration::from_millis(60)).await;
                    }
                    Json(json!({
                        "data": {"id": "ses_02", "projectID": "project_root_probe", "location": {"directory": linked_a}}
                    }))
                    .into_response()
                }
                (Method::GET, "/api/session/ses_03" | "/api/session/ses_04") => {
                    if current_mode == 2 && slow_tail.load(std::sync::atomic::Ordering::SeqCst) {
                        tokio::time::sleep(Duration::from_millis(1200)).await;
                    }
                    let sid = path.rsplit('/').next().unwrap();
                    Json(json!({
                        "data": {"id": sid, "projectID": "project_root_probe", "location": {"directory": linked_b}}
                    }))
                    .into_response()
                }
                (
                    Method::GET,
                    "/api/session/ses_foreign_broken"
                    | "/api/session/ses_foreign_same_proj"
                    | "/api/session/ses_foreign_ws"
                    | "/api/session/ses_own_broken",
                ) => Status::INTERNAL_SERVER_ERROR.into_response(),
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

    // 1. Two-checkout mid-proof revocation race on a non-stalled response:
    //    `linked-a` is checked first and passes; while `linked-b` is checked, `linked-a/.git` is
    //    removed on disk. Neither legacy nor paginated responses may publish `ses_a`.
    let armed = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let armed_hook = armed.clone();
    let linked_a_hook = linked_a.clone();
    let linked_b_match = linked_b_str.clone();
    crate::opencode::proxy::active_sessions::set_test_proof_hook(
        h.ws.id,
        Some(Arc::new(move |dir: &str| {
            if dir == linked_b_match && armed_hook.swap(false, std::sync::atomic::Ordering::SeqCst) {
                let _ = std::fs::remove_file(linked_a_hook.join(".git"));
            }
        })),
    );
    let mut legacy_race_req = Request::builder()
        .method(Method::GET)
        .uri(format!("{}/api/session/active", h.ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    legacy_race_req.extensions_mut().insert(Principal(CancellationToken::new()));
    let legacy_race_err = crate::opencode::proxy::relay(State(h.app.clone()), legacy_race_req).await.unwrap_err();
    assert_eq!(
        legacy_race_err.0,
        Status::BAD_GATEWAY,
        "legacy /api/session/active must fail closed with 502 when checkout A loses .git while checkout B is checked"
    );

    // Restore `linked-a/.git` and verify paginated non-stalled response also omits `ses_a` and
    // marks `incomplete: true` while keeping `ses_b`.
    std::fs::write(linked_a.join(".git"), &linked_a_git_backup).unwrap();
    crate::worktrees::inventory::invalidate(&h.app);
    armed.store(true, std::sync::atomic::Ordering::SeqCst);
    let mut paged_race_req = Request::builder()
        .method(Method::GET)
        .uri(format!("{}/api/session/active?paginated=1", h.ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    paged_race_req.extensions_mut().insert(Principal(CancellationToken::new()));
    let paged_race_res = crate::opencode::proxy::relay(State(h.app.clone()), paged_race_req).await.unwrap();
    assert_eq!(paged_race_res.status(), Status::OK);
    let paged_race_body: Value =
        serde_json::from_slice(&axum::body::to_bytes(paged_race_res.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert!(
        paged_race_body["data"].get("ses_a").is_none(),
        "revoked checkout A must not publish on paginated non-stalled response: {paged_race_body}"
    );
    assert!(paged_race_body["data"].get("ses_b").is_some(), "live checkout B should publish: {paged_race_body}");
    assert_eq!(paged_race_body["incomplete"], json!(true));
    crate::opencode::proxy::active_sessions::set_test_proof_hook(h.ws.id, None);
    std::fs::write(linked_a.join(".git"), &linked_a_git_backup).unwrap();

    // 1b. Administrative marker revocation race while leaving checkout `.git` pointer intact:
    //     alter `<admin>/commondir` during checkout B's proof check without touching `linked-a/.git`.
    let admin_armed = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let admin_armed_hook = admin_armed.clone();
    let commondir_hook = linked_a_commondir_path.clone();
    let linked_b_admin_match = linked_b_str.clone();
    crate::worktrees::inventory::invalidate(&h.app);
    crate::opencode::proxy::active_sessions::set_test_proof_hook(
        h.ws.id,
        Some(Arc::new(move |dir: &str| {
            if dir == linked_b_admin_match && admin_armed_hook.swap(false, std::sync::atomic::Ordering::SeqCst) {
                let _ = std::fs::write(&commondir_hook, b"../foreign-git-admin\n");
            }
        })),
    );
    let mut admin_legacy_req = Request::builder()
        .method(Method::GET)
        .uri(format!("{}/api/session/active", h.ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    admin_legacy_req.extensions_mut().insert(Principal(CancellationToken::new()));
    let admin_legacy_err = crate::opencode::proxy::relay(State(h.app.clone()), admin_legacy_req).await.unwrap_err();
    assert_eq!(
        admin_legacy_err.0,
        Status::BAD_GATEWAY,
        "altering admin commondir while leaving checkout .git intact must block legacy publication"
    );
    std::fs::write(&linked_a_commondir_path, &linked_a_commondir_backup).unwrap();
    crate::worktrees::inventory::invalidate(&h.app);
    admin_armed.store(true, std::sync::atomic::Ordering::SeqCst);
    let mut admin_paged_req = Request::builder()
        .method(Method::GET)
        .uri(format!("{}/api/session/active?paginated=1", h.ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    admin_paged_req.extensions_mut().insert(Principal(CancellationToken::new()));
    let admin_paged_res = crate::opencode::proxy::relay(State(h.app.clone()), admin_paged_req).await.unwrap();
    assert_eq!(admin_paged_res.status(), Status::OK);
    let admin_paged_body: Value =
        serde_json::from_slice(&axum::body::to_bytes(admin_paged_res.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert!(
        admin_paged_body["data"].get("ses_a").is_none() && admin_paged_body["incomplete"] == true,
        "altering admin commondir must omit ses_a from paginated response while .git pointer stays intact: {admin_paged_body}"
    );
    assert!(admin_paged_body["data"].get("ses_b").is_some());
    crate::opencode::proxy::active_sessions::set_test_proof_hook(h.ws.id, None);
    std::fs::write(&linked_a_commondir_path, &linked_a_commondir_backup).unwrap();

    // 2. Unrelated session deletion during final proof pass must NOT cause 502 for this workspace.
    let app_for_unrelated = h.app.clone();
    let linked_a_match = linked_a_str.clone();
    crate::opencode::proxy::active_sessions::set_test_proof_hook(
        h.ws.id,
        Some(Arc::new(move |dir: &str| {
            if dir == linked_a_match {
                app_for_unrelated.note_session_placement_change(Some("ses_unrelated_other_workspace"));
            }
        })),
    );
    crate::worktrees::inventory::invalidate(&h.app);
    let mut unrelated_req = Request::builder()
        .method(Method::GET)
        .uri(format!("{}/api/session/active", h.ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    unrelated_req.extensions_mut().insert(Principal(CancellationToken::new()));
    let unrelated_res = crate::opencode::proxy::relay(State(h.app.clone()), unrelated_req).await.unwrap();
    assert_eq!(unrelated_res.status(), Status::OK);
    let unrelated_body: Value =
        serde_json::from_slice(&axum::body::to_bytes(unrelated_res.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert!(unrelated_body["data"].get("ses_a").is_some() && unrelated_body["data"].get("ses_b").is_some());
    crate::opencode::proxy::active_sessions::set_test_proof_hook(h.ws.id, None);

    // 3. Repeated cold reads with delayed upstream headers near the shared pre-dispatch deadline
    //    publish a verified page + cursor well within total budget and complete via continuation.
    mode.store(2, std::sync::atomic::Ordering::SeqCst);
    let tight = crate::opencode::proxy::active_sessions::ActiveBudgets {
        total: Duration::from_millis(1400),
        publication_reserve: Duration::from_millis(350),
        final_proof_reserve: Duration::from_millis(100),
        page: Duration::from_millis(350),
    };
    crate::opencode::proxy::active_sessions::set_test_budgets(h.ws.id, Some(tight));
    for _ in 0..2 {
        crate::worktrees::inventory::invalidate(&h.app);
        slow_tail.store(true, std::sync::atomic::Ordering::SeqCst);
        let started = std::time::Instant::now();
        let mut cold_req = Request::builder()
            .method(Method::GET)
            .uri(format!("{}/api/session/active?paginated=1", h.ws.proxy_path))
            .body(Body::empty())
            .unwrap();
        cold_req.extensions_mut().insert(Principal(CancellationToken::new()));
        let cold_res = crate::opencode::proxy::relay(State(h.app.clone()), cold_req).await.unwrap();
        let elapsed = started.elapsed();
        assert_eq!(cold_res.status(), Status::OK);
        assert!(
            elapsed < tight.total + Duration::from_millis(300),
            "cold page near shared deadline must publish within end-to-end budget, took {elapsed:?}"
        );
        let page1: Value =
            serde_json::from_slice(&axum::body::to_bytes(cold_res.into_body(), usize::MAX).await.unwrap()).unwrap();
        let cursor = page1["nextCursor"]
            .as_str()
            .expect("cold page hitting filter deadline must still return a valid nextCursor");
        assert!(page1["data"].get("ses_01").is_some());

        // Follow-up continuation completes the remaining sessions cleanly with warm inventory.
        slow_tail.store(false, std::sync::atomic::Ordering::SeqCst);
        let mut next_req = Request::builder()
            .method(Method::GET)
            .uri(format!("{}/api/session/active?paginated=1&after={cursor}", h.ws.proxy_path))
            .body(Body::empty())
            .unwrap();
        next_req.extensions_mut().insert(Principal(CancellationToken::new()));
        let next_res = crate::opencode::proxy::relay(State(h.app.clone()), next_req).await.unwrap();
        assert_eq!(next_res.status(), Status::OK);
        let page2: Value =
            serde_json::from_slice(&axum::body::to_bytes(next_res.into_body(), usize::MAX).await.unwrap()).unwrap();
        assert!(
            page2["data"].get("ses_03").is_some() && page2["data"].get("ses_04").is_some(),
            "continuation after cold page must finish remaining sessions cleanly: {page2}"
        );
    }
    crate::opencode::proxy::active_sessions::set_test_budgets(h.ws.id, None);

    // 4. Foreign failed lookup (`ses_foreign_broken` -> 500) does NOT cause 502 for a healthy
    //    legacy workspace once `GET /api/session?project=...` establishes it is foreign; an OWN
    //    failed lookup (`ses_own_broken` -> 500) STILL returns 502 for legacy callers.
    mode.store(3, std::sync::atomic::Ordering::SeqCst);
    let mut foreign_broken_req = Request::builder()
        .method(Method::GET)
        .uri(format!("{}/api/session/active", h.ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    foreign_broken_req.extensions_mut().insert(Principal(CancellationToken::new()));
    let foreign_broken_res = crate::opencode::proxy::relay(State(h.app.clone()), foreign_broken_req).await.unwrap();
    assert_eq!(foreign_broken_res.status(), Status::OK);
    let foreign_broken_body: Value =
        serde_json::from_slice(&axum::body::to_bytes(foreign_broken_res.into_body(), usize::MAX).await.unwrap())
            .unwrap();
    assert!(foreign_broken_body["data"].get("ses_a").is_some() && foreign_broken_body["data"].get("ses_b").is_some());
    assert!(foreign_broken_body["data"].get("ses_foreign_broken").is_none());
    assert!(foreign_broken_body["data"].get("ses_foreign_same_proj").is_none());
    assert!(foreign_broken_body["data"].get("ses_foreign_ws").is_none());

    mode.store(4, std::sync::atomic::Ordering::SeqCst);
    let mut own_broken_req = Request::builder()
        .method(Method::GET)
        .uri(format!("{}/api/session/active", h.ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    own_broken_req.extensions_mut().insert(Principal(CancellationToken::new()));
    let own_broken_err = crate::opencode::proxy::relay(State(h.app.clone()), own_broken_req).await.unwrap_err();
    assert_eq!(
        own_broken_err.0,
        Status::BAD_GATEWAY,
        "legacy /api/session/active must still return 502 when an OWNED session's record lookup fails"
    );

    // 5. Non-Git workspace failed-lookup fallback uses literal `directory` query parameter (not
    //    `location[directory]`) and ignores unrelated foreign failed sessions.
    let ng = Harness::new("active-r9-nongit", false, false).await;
    let ng_root = ng.ws.path.clone();
    let ng_foreign = ng._dir.0.join("ng-foreign");
    std::fs::create_dir_all(&ng_foreign).unwrap();
    let ng_foreign = dunce::canonicalize(&ng_foreign).unwrap();
    let seen_session_list_query = Arc::new(Mutex::new(Vec::<(String, String)>::new()));
    let seen_q_srv = seen_session_list_query.clone();
    let ng_root_srv = ng_root.clone();
    let ng_foreign_srv = ng_foreign.clone();
    let ng_router = Router::new().fallback(any(move |request: Request<Body>| {
        let seen_q = seen_q_srv.clone();
        let ng_root = ng_root_srv.clone();
        let ng_foreign = ng_foreign_srv.clone();
        async move {
            match (request.method().clone(), request.uri().path()) {
                (Method::GET, "/api/session/active") => Json(json!({
                    "data": {
                        "ses_ng_own": {"type": "running"},
                        "ses_ng_foreign_broken": {"type": "running"},
                    }
                }))
                .into_response(),
                (Method::GET, "/api/session/ses_ng_own") => Json(json!({
                    "data": {"id": "ses_ng_own", "location": {"directory": ng_root}}
                }))
                .into_response(),
                (Method::GET, "/api/session/ses_ng_foreign_broken") => Status::INTERNAL_SERVER_ERROR.into_response(),
                (Method::GET, "/api/session") => {
                    let pairs: Vec<(String, String)> =
                        reqwest::Url::parse(&format!("http://localhost{}", request.uri()))
                            .map(|u| u.query_pairs().map(|(k, v)| (k.into_owned(), v.into_owned())).collect())
                            .unwrap_or_default();
                    *seen_q.lock().unwrap() = pairs.clone();
                    // Only honor literal `directory` filter (matching native OpenCode `session.list`).
                    let filtered = pairs.iter().any(|(k, v)| k == "directory" && v == ng_root.to_str().unwrap());
                    let rows = if filtered {
                        vec![json!({"id": "ses_ng_own", "location": {"directory": ng_root}})]
                    } else {
                        vec![
                            json!({"id": "ses_ng_own", "location": {"directory": ng_root}}),
                            json!({"id": "ses_ng_foreign_broken", "location": {"directory": ng_foreign}}),
                        ]
                    };
                    Json(json!({"data": rows, "cursor": {"next": null}})).into_response()
                }
                _ => Status::NOT_IMPLEMENTED.into_response(),
            }
        }
    }));
    let ng_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ng_addr = ng_listener.local_addr().unwrap();
    let ng_task = tokio::spawn(async move {
        let _ = axum::serve(ng_listener, ng_router).await;
    });
    ng.app.native.replace_test_endpoint(ng_addr);
    let mut ng_req = Request::builder()
        .method(Method::GET)
        .uri(format!("{}/api/session/active", ng.ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    ng_req.extensions_mut().insert(Principal(CancellationToken::new()));
    let ng_res = crate::opencode::proxy::relay(State(ng.app.clone()), ng_req).await.unwrap();
    assert_eq!(ng_res.status(), Status::OK);
    let ng_body: Value =
        serde_json::from_slice(&axum::body::to_bytes(ng_res.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert!(ng_body["data"].get("ses_ng_own").is_some());
    assert!(ng_body["data"].get("ses_ng_foreign_broken").is_none());
    let qs = seen_session_list_query.lock().unwrap().clone();
    assert!(
        qs.iter().any(|(k, _)| k == "directory") && !qs.iter().any(|(k, _)| k == "location[directory]"),
        "non-Git fallback must query native literal `directory` parameter: {qs:?}"
    );

    ng_task.abort();
    task.abort();
}
