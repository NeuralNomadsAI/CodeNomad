//! Cold `ReadMode::Registered` fast path and discovery-refresh fallback for
//! placement, Git, files and conversation ownership.
use super::Harness;
use crate::{
    files, git,
    worktrees::{linked, ownership::resolve_session_ownership, placement_verified},
};
use axum::{
    Json, Router,
    body::Body,
    extract::{Path, Query, Request, State},
    http::{Method, StatusCode},
    response::IntoResponse,
    routing::any,
};
use serde_json::json;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

#[tokio::test]
async fn registered_fast_path_skips_refresh_and_falls_back_on_unregistered_worktree() {
    let _git = git::test_git_serial().await;
    let h = Harness::new("registered-fast-path", true, true).await;
    let root = h.ws.path.clone();
    let linked_path = h.linked.clone().unwrap();
    let linked_str = linked_path.to_string_lossy().into_owned();
    let require_refresh = Arc::new(AtomicBool::new(false));
    let refreshes = Arc::new(AtomicUsize::new(0));
    let fail_refresh = Arc::new(AtomicBool::new(false));

    let router = Router::new().fallback(any({
        let fail_refresh = fail_refresh.clone();
        let (root, linked_path, require_refresh, refreshes) =
            (root.clone(), linked_path.clone(), require_refresh.clone(), refreshes.clone());
        move |req: Request<Body>| {
            let fail_refresh = fail_refresh.clone();
            let (root, linked_path, require_refresh, refreshes) =
                (root.clone(), linked_path.clone(), require_refresh.clone(), refreshes.clone());
            async move {
                match (req.method().clone(), req.uri().path()) {
                    (Method::GET, "/api/location") => Json(json!({
                        "directory": root,
                        "project": {"id": "project_reg_fast", "directory": root, "canonical": root}
                    }))
                    .into_response(),
                    (Method::POST, "/api/worktree/refresh") => {
                        refreshes.fetch_add(1, Ordering::SeqCst);
                        if fail_refresh.load(Ordering::SeqCst) {
                            return StatusCode::SERVICE_UNAVAILABLE.into_response();
                        }
                        StatusCode::NO_CONTENT.into_response()
                    }
                    (Method::GET, "/api/worktree") => {
                        let hide_linked =
                            require_refresh.load(Ordering::SeqCst) && refreshes.load(Ordering::SeqCst) == 0;
                        let rows = if hide_linked {
                            json!([{"directory": root}])
                        } else {
                            json!([{"directory": root}, {"directory": linked_path}])
                        };
                        Json(rows).into_response()
                    }
                    _ => StatusCode::NOT_IMPLEMENTED.into_response(),
                }
            }
        }
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    h.app.native.replace_test_endpoint(listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let ws_id = h.id.to_string();

    // 1. Cold `placement_verified` on a registered linked worktree succeeds with 0 refreshes.
    let placed = placement_verified(&h.app, &h.ws, &json!({"directory": linked_str})).await.ok().unwrap();
    let linked_slug = placed.slug;
    assert!(linked_slug.starts_with("worktree-"), "expected linked worktree slug, got {linked_slug}");
    assert_eq!(refreshes.load(Ordering::SeqCst), 0);

    // 2. Cold `git::repo` on both `"root"` and registered linked slug succeeds with 0 refreshes.
    linked::invalidate_blocking(&h.app);
    assert!(git::repo(&h.app, &ws_id, "root").await.is_ok());
    assert_eq!(refreshes.load(Ordering::SeqCst), 0);

    linked::invalidate_blocking(&h.app);
    assert!(git::repo(&h.app, &ws_id, &linked_slug).await.is_ok());
    assert_eq!(refreshes.load(Ordering::SeqCst), 0);

    // 3. Cold `files::list` (`files::resolve::select`) by directory and by worktree slug succeeds with 0 refreshes.
    linked::invalidate_blocking(&h.app);
    let by_dir: files::Input = serde_json::from_value(json!({"directory": linked_str})).unwrap();
    assert!(files::list(State(h.app.clone()), Path(ws_id.clone()), Query(by_dir)).await.is_ok());
    assert_eq!(refreshes.load(Ordering::SeqCst), 0);

    linked::invalidate_blocking(&h.app);
    let by_slug: files::Input = serde_json::from_value(json!({"worktree": linked_slug})).unwrap();
    assert!(files::list(State(h.app.clone()), Path(ws_id.clone()), Query(by_slug)).await.is_ok());
    assert_eq!(refreshes.load(Ordering::SeqCst), 0);

    // 4. Unregistered linked worktree falls back from `Registered` to `Validated` (`POST /api/worktree/refresh`).
    require_refresh.store(true, Ordering::SeqCst);

    linked::invalidate_blocking(&h.app);
    refreshes.store(0, Ordering::SeqCst);
    let placed = placement_verified(&h.app, &h.ws, &json!({"directory": linked_str})).await.ok().unwrap();
    assert_eq!(placed.slug, linked_slug);
    assert_eq!(refreshes.load(Ordering::SeqCst), 1);

    linked::invalidate_blocking(&h.app);
    refreshes.store(0, Ordering::SeqCst);
    assert!(git::repo(&h.app, &ws_id, &linked_slug).await.is_ok());
    assert_eq!(refreshes.load(Ordering::SeqCst), 1);

    linked::invalidate_blocking(&h.app);
    refreshes.store(0, Ordering::SeqCst);
    let by_slug: files::Input = serde_json::from_value(json!({"worktree": linked_slug})).unwrap();
    assert!(files::list(State(h.app.clone()), Path(ws_id), Query(by_slug)).await.is_ok());
    assert_eq!(refreshes.load(Ordering::SeqCst), 1);

    // The agent tools look up the conversation independently of the visible worktree list.
    for (hidden, fail) in [(false, false), (true, false), (true, true)] {
        linked::invalidate_blocking(&h.app);
        require_refresh.store(hidden, Ordering::SeqCst);
        fail_refresh.store(fail, Ordering::SeqCst);
        refreshes.store(0, Ordering::SeqCst);
        let owner = resolve_session_ownership(&h.app, &linked_str).await;
        if fail {
            assert!(owner.is_none());
        } else {
            let (workspace, place) = owner.unwrap();
            assert_eq!(workspace.id, h.id);
            assert_eq!(place.checkout, linked_path);
        }
        assert_eq!(refreshes.load(Ordering::SeqCst), usize::from(hidden));
    }

    server.abort();
}
