//! Project-scoped `worktree.updated` invalidation, non-blocking SSE event routing under a hung
//! Git process, brand-new worktree event delivery, and FS-only foreign-repo dismissal.
use super::{Harness, git_fixture};
use crate::{
    Workspace,
    worktrees::{EventOwnership, event_inventory_revision, event_ownership, linked},
};
use axum::{
    Json, Router,
    body::Body,
    extract::{Query, Request},
    http::{Method, StatusCode},
    response::IntoResponse,
    routing::any,
};
use serde_json::json;
use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::sync::{Notify, broadcast};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

const FAST_BUDGET: Duration = Duration::from_millis(500);

#[tokio::test]
async fn project_scoped_invalidation_keeps_other_projects_warm_and_unscanned() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("storm-project-scope", true, true).await;
    let repo_a = h.ws.path.clone();
    let wt_a = h.linked.clone().unwrap();
    let repo_b = h._dir.0.join("project-b");
    std::fs::create_dir(&repo_b).unwrap();
    git_fixture(&repo_b, &["init", "--quiet"]).await;
    git_fixture(
        &repo_b,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@invalid",
            "commit",
            "--quiet",
            "--allow-empty",
            "-m",
            "init-b",
        ],
    )
    .await;
    let repo_b_canon = dunce::canonicalize(&repo_b).unwrap();
    let ws_b = Workspace {
        id: Uuid::new_v4(),
        path: repo_b_canon.clone(),
        proxy_path: "/api/workspaces/b/instance".into(),
        status: "ready",
        created_at: "2026-01-01T00:00:00.000Z".into(),
        location: json!({"directory": repo_b_canon}),
    };
    h.app.inner.lock().unwrap().workspaces.push(ws_b.clone());

    let repo_a_c = repo_a.clone();
    let wt_a_c = wt_a.clone();
    let repo_b_c = repo_b_canon.clone();
    let worktree_calls_b = Arc::new(AtomicUsize::new(0));
    let calls_b = Arc::clone(&worktree_calls_b);
    let router = Router::new().fallback(any(move |req: Request<Body>| {
        let (repo_a, wt_a, repo_b, calls_b) = (repo_a_c.clone(), wt_a_c.clone(), repo_b_c.clone(), calls_b.clone());
        async move {
            let query = req.uri().query().unwrap_or_default().to_owned();
            match (req.method().clone(), req.uri().path()) {
                (Method::GET, "/api/location") => {
                    if query.contains("project-b") {
                        Json(json!({
                            "directory": repo_b,
                            "project": {"id": "project_b", "directory": repo_b, "canonical": repo_b}
                        }))
                        .into_response()
                    } else {
                        Json(json!({
                            "directory": repo_a,
                            "project": {"id": "project_a", "directory": repo_a, "canonical": repo_a}
                        }))
                        .into_response()
                    }
                }
                (Method::POST, "/api/worktree/refresh") => StatusCode::NO_CONTENT.into_response(),
                (Method::GET, "/api/worktree") => {
                    if query.contains("project-b") {
                        calls_b.fetch_add(1, Ordering::SeqCst);
                        Json(json!([{"directory": repo_b}])).into_response()
                    } else {
                        Json(json!([{"directory": repo_a}, {"directory": wt_a}])).into_response()
                    }
                }
                _ => StatusCode::NOT_IMPLEMENTED.into_response(),
            }
        }
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    h.app.native.replace_test_endpoint(listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let endpoint = h.app.native.endpoint().unwrap();

    // Warm both workspaces (HTTP Discovery + SSE).
    assert!(linked::http_read(&h.app, &h.ws, linked::ReadMode::Fresh).await.is_ok());
    assert!(linked::http_read(&h.app, &ws_b, linked::ReadMode::Fresh).await.is_ok());
    assert!(linked::event_catalogue_at(&h.app, &h.ws, &endpoint).await.is_some());
    assert!(linked::event_catalogue_at(&h.app, &ws_b, &endpoint).await.is_some());

    let rev_a_before = event_inventory_revision(&h.app, h.id);
    let calls_b_before = worktree_calls_b.load(Ordering::SeqCst);

    // Project-scoped invalidation for project_a leaves project_b warm and untouched.
    linked::invalidate_project(&h.app, "project_a");

    assert!(!linked::is_http_inventory_warm(&h.app, h.id), "project_a must be invalidated");
    assert!(linked::is_http_inventory_warm(&h.app, ws_b.id), "project_b must stay warm");
    assert_ne!(event_inventory_revision(&h.app, h.id), rev_a_before);
    assert!(linked::event_catalogue_at(&h.app, &ws_b, &endpoint).await.is_some());
    assert_eq!(worktree_calls_b.load(Ordering::SeqCst), calls_b_before, "project_b must not rescan");

    // Global invalidation (absent projectID) invalidates both.
    linked::invalidate(&h.app);
    assert!(!linked::is_http_inventory_warm(&h.app, ws_b.id));

    server.abort();
}

#[tokio::test]
async fn event_ownership_never_blocks_on_hung_git_admits_brand_new_wt_and_dismisses_foreign() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("storm-event-ownership", true, true).await;
    let endpoint = h.app.native.endpoint().unwrap();
    let existing_wt = h.linked.clone().unwrap();
    let existing_str = existing_wt.to_string_lossy().into_owned();

    // Unrelated Git repository in the same scope.
    let foreign_repo = h._dir.0.join("foreign-repo");
    std::fs::create_dir(&foreign_repo).unwrap();
    git_fixture(&foreign_repo, &["init", "--quiet"]).await;
    git_fixture(
        &foreign_repo,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@invalid",
            "commit",
            "--quiet",
            "--allow-empty",
            "-m",
            "foreign",
        ],
    )
    .await;
    let foreign_str = dunce::canonicalize(&foreign_repo).unwrap().to_string_lossy().into_owned();

    // Warm the SSE catalogue first (includes only root + existing_wt).
    assert!(linked::event_catalogue_at(&h.app, &h.ws, &endpoint).await.is_some());

    // Create a brand-new worktree NOT present in any cache yet.
    let brand_new_wt = h._dir.0.join("brand-new-wt");
    git_fixture(&h.ws.path, &["worktree", "add", "--quiet", "--detach", brand_new_wt.to_str().unwrap()]).await;
    let brand_new_str = dunce::canonicalize(&brand_new_wt).unwrap().to_string_lossy().into_owned();

    // Invalidate (simulating `worktree.updated`) and completely hang Git.
    linked::invalidate(&h.app);
    let hang = crate::git_exec::block_git_for_test().await;

    // 1. Existing linked worktree stays Owned immediately via last-known catalogue (0 Git wait).
    let existing_res = tokio::time::timeout(FAST_BUDGET, event_ownership(&h.app, &h.ws, &endpoint, &existing_str))
        .await
        .expect("streamed event on existing linked worktree must not wait for Git");
    assert_eq!(existing_res, EventOwnership::Owned);

    // 2. Unrelated Git folder is dismissed via FS common-dir comparison without Git.
    let foreign_res = tokio::time::timeout(FAST_BUDGET, event_ownership(&h.app, &h.ws, &endpoint, &foreign_str))
        .await
        .expect("unrelated Git repo must be dismissed without Git");
    assert_eq!(foreign_res, EventOwnership::NotOwned);

    // 3. Brand-new worktree (never in last_known!) is admitted immediately via FS common-dir.
    let new_res = tokio::time::timeout(FAST_BUDGET, event_ownership(&h.app, &h.ws, &endpoint, &brand_new_str))
        .await
        .expect("brand-new worktree must receive events without waiting for Git");
    assert_eq!(new_res, EventOwnership::Owned);

    drop(hang);

    // 4. Removed worktree and folder replaced by another repo stop receiving events immediately.
    git_fixture(&h.ws.path, &["worktree", "remove", "--force", brand_new_wt.to_str().unwrap()]).await;
    {
        let _hang = crate::git_exec::block_git_for_test().await;
        let gone = tokio::time::timeout(FAST_BUDGET, event_ownership(&h.app, &h.ws, &endpoint, &brand_new_str))
            .await
            .expect("removed worktree must settle without Git");
        assert_eq!(gone, EventOwnership::NotOwned);
    }

    std::fs::create_dir_all(&brand_new_wt).unwrap();
    git_fixture(&brand_new_wt, &["init", "--quiet"]).await;
    {
        let _hang = crate::git_exec::block_git_for_test().await;
        let replaced = tokio::time::timeout(FAST_BUDGET, event_ownership(&h.app, &h.ws, &endpoint, &brand_new_str))
            .await
            .expect("replaced worktree must settle without Git");
        assert_eq!(replaced, EventOwnership::NotOwned);
    }
}

#[tokio::test]
async fn bridge_worktree_updated_with_project_id_rescans_only_matching_workspace_receipts() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("storm-bridge-receipts", true, false).await;
    let repo_a = h.ws.path.clone();
    let repo_b = h._dir.0.join("repo-b");
    std::fs::create_dir(&repo_b).unwrap();
    git_fixture(&repo_b, &["init", "--quiet"]).await;
    git_fixture(
        &repo_b,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@invalid",
            "commit",
            "--quiet",
            "--allow-empty",
            "-m",
            "init-b",
        ],
    )
    .await;
    let repo_b = dunce::canonicalize(&repo_b).unwrap();
    let ws_b = Workspace {
        id: Uuid::new_v4(),
        path: repo_b.clone(),
        proxy_path: "/api/workspaces/b/instance".into(),
        status: "ready",
        created_at: "2026-01-01T00:00:00.000Z".into(),
        location: json!({"directory": repo_b}),
    };
    h.app.inner.lock().unwrap().workspaces.push(ws_b);

    let (send, _) = broadcast::channel::<serde_json::Value>(16);
    let a_scans = Arc::new(AtomicUsize::new(0));
    let b_scans = Arc::new(AtomicUsize::new(0));
    let a_notified = Arc::new(Notify::new());
    let b_notified = Arc::new(Notify::new());

    let (ra, rb) = (repo_a.to_string_lossy().into_owned(), repo_b.to_string_lossy().into_owned());
    let router = Router::new().fallback(any({
        let (send, a_scans, b_scans, a_notified, b_notified) =
            (send.clone(), a_scans.clone(), b_scans.clone(), a_notified.clone(), b_notified.clone());
        move |req: Request<Body>| {
            let (ra, rb, send) = (ra.clone(), rb.clone(), send.clone());
            let (a_scans, b_scans, a_notified, b_notified) =
                (a_scans.clone(), b_scans.clone(), a_notified.clone(), b_notified.clone());
            async move {
                let path = req.uri().path().to_owned();
                let query: HashMap<String, String> =
                    Query::<HashMap<String, String>>::try_from_uri(req.uri()).map(|q| q.0).unwrap_or_default();
                let dir = query.get("location[directory]").cloned().unwrap_or_default();
                match (req.method().clone(), path.as_str()) {
                    (Method::GET, "/api/event") => {
                        let mut rx = send.subscribe();
                        let stream = async_stream::stream! {
                            yield Ok::<_, std::convert::Infallible>(axum::response::sse::Event::default().data(json!({"type": "server.connected", "data": {}}).to_string()));
                            while let Ok(evt) = rx.recv().await {
                                yield Ok::<_, std::convert::Infallible>(axum::response::sse::Event::default().data(evt.to_string()));
                            }
                        };
                        axum::response::sse::Sse::new(stream).into_response()
                    }
                    (Method::GET, "/api/config/directories") => {
                        Json(json!([{"type": "directory", "path": ra}])).into_response()
                    }
                    (Method::GET, "/api/debug/location") => {
                        Json(json!([{"directory": ra}, {"directory": rb}])).into_response()
                    }
                    (Method::GET, "/api/location") => {
                        let (pid, d) = if dir == rb { ("proj_b", rb) } else { ("proj_a", ra) };
                        Json(json!({"directory": d, "project": {"id": pid, "directory": d, "canonical": d}}))
                            .into_response()
                    }
                    (Method::GET, "/api/worktree") => {
                        if dir == rb {
                            Json(json!([{"directory": rb}])).into_response()
                        } else {
                            Json(json!([{"directory": ra}])).into_response()
                        }
                    }
                    (Method::GET, "/api/permission/request") => {
                        if dir == rb {
                            b_scans.fetch_add(1, Ordering::SeqCst);
                            b_notified.notify_one();
                        } else if dir == ra {
                            a_scans.fetch_add(1, Ordering::SeqCst);
                            a_notified.notify_one();
                        }
                        Json(json!({"location": {"directory": dir}, "data": []})).into_response()
                    }
                    _ => StatusCode::NOT_IMPLEMENTED.into_response(),
                }
            }
        }
    }));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    h.app.native.replace_test_endpoint(listener.local_addr().unwrap());
    let http = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let shutdown = CancellationToken::new();
    let bridge = tokio::spawn(crate::events::bridge(h.app.clone(), shutdown.clone()));

    // Wait for initial server.connected scan to cover both workspaces.
    tokio::time::timeout(Duration::from_secs(10), async {
        while a_scans.load(Ordering::SeqCst) == 0 || b_scans.load(Ordering::SeqCst) == 0 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("initial scan must cover both workspaces");
    tokio::time::sleep(Duration::from_millis(100)).await;

    let a_before = a_scans.load(Ordering::SeqCst);
    let b_before = b_scans.load(Ordering::SeqCst);

    // Emit worktree.updated scoped strictly to proj_a.
    send.send(json!({"type": "worktree.updated", "data": {"projectID": "proj_a"}})).unwrap();

    tokio::time::timeout(Duration::from_secs(5), async {
        while a_scans.load(Ordering::SeqCst) <= a_before {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("proj_a must be rescanned on matching worktree.updated");
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(b_scans.load(Ordering::SeqCst), b_before, "unrelated proj_b must NOT be rescanned");

    shutdown.cancel();
    let _ = tokio::time::timeout(Duration::from_secs(2), bridge).await;
    http.abort();
}
