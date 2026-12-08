use super::Harness;
use crate::auth::Principal;
use axum::{
    Json, Router,
    body::Body,
    extract::{Request, State},
    http::StatusCode as Status,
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
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

pub(super) async fn page(h: &Harness) -> Value {
    page_after(h, None).await
}

async fn page_after(h: &Harness, after: Option<&str>) -> Value {
    let response = tokio::time::timeout(Duration::from_millis(750), async {
        let query = after.map_or_else(String::new, |token| format!("&after={token}"));
        let mut req = Request::builder()
            .uri(format!("{}/api/session/active?paginated=1{query}", h.ws.proxy_path))
            .body(Body::empty())
            .unwrap();
        req.extensions_mut().insert(Principal(CancellationToken::new()));
        crate::opencode::proxy::relay(State(h.app.clone()), req).await.unwrap()
    })
    .await
    .expect("the native activity read must not wait for placement verification");
    assert_eq!(response.status(), Status::OK);
    serde_json::from_slice(&axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap()).unwrap()
}

#[tokio::test]
async fn active_sessions_keep_verified_rows_and_expire_a_withheld_move() {
    let h = Harness::new("cached-activity", false, false).await;
    let started = Arc::new(Notify::new());
    let finish = Arc::new(Notify::new());
    let activity_reads = Arc::new(AtomicUsize::new(0));
    let active_now = Arc::new(AtomicBool::new(false));
    let silent_read = Arc::new(Notify::new());
    let silent_finish = Arc::new(Notify::new());
    let moved = Arc::new(AtomicBool::new(false));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    h.app.native.replace_test_endpoint(listener.local_addr().unwrap());
    let directory = h.fixture.root.clone();
    let rows: Vec<_> =
        (0..100).map(|i| json!({"id":format!("ses_{i:03}"),"location":{"directory":directory}})).collect();
    let mut active: serde_json::Map<_, _> =
        (0..100).map(|i| (format!("ses_{i:03}"), json!({"type":"running"}))).collect();
    active.insert("ses_slow".into(), json!({"type":"running"}));
    let router = Router::new().fallback(any({
        let (started, finish) = (started.clone(), finish.clone());
        let (silent_read, silent_finish) = (silent_read.clone(), silent_finish.clone());
        let (moved, active_now, activity_reads) = (moved.clone(), active_now.clone(), activity_reads.clone());
        move |req: Request<Body>| {
            let (active, rows, started, finish) = (active.clone(), rows.clone(), started.clone(), finish.clone());
            let (silent_read, silent_finish) = (silent_read.clone(), silent_finish.clone());
            let (activity_reads, moved, active_now) = (activity_reads.clone(), moved.clone(), active_now.clone());
            async move {
                match req.uri().path() {
                    "/api/session/active" => {
                        activity_reads.fetch_add(1, Ordering::AcqRel);
                        Json(if active_now.load(Ordering::Acquire) { json!({"data":active}) } else { json!({"data":{}}) })
                            .into_response()
                    }
                    "/api/session/ses_slow" => {
                        if !moved.load(Ordering::Acquire) {
                            started.notify_one();
                            finish.notified().await;
                        }
                        Json(json!({"data":{"id":"ses_slow","location":{"directory":"/elsewhere","workspaceID":"ws_remote"}}})).into_response()
                    }
                    "/api/session/ses_002" => {
                        silent_read.notify_one();
                        silent_finish.notified().await;
                        Json(json!({"data":{"id":"ses_002","location":{"directory":"/elsewhere","workspaceID":"ws_remote"}}})).into_response()
                    }
                    "/api/session" => Json(json!({"data":rows,"cursor":{"next":null}})).into_response(),
                    "/api/session/ses_001" => Status::NOT_FOUND.into_response(),
                    path => panic!("unexpected native point lookup: {path}"),
                }
            }
        }
    }));
    let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    let empty = page(&h).await;
    assert_eq!(empty["data"], json!({}));
    assert!(empty.get("incomplete").is_none());
    assert_eq!(activity_reads.load(Ordering::Acquire), 1);
    // The next HTTP request must observe native activity begun during a relay gap.
    active_now.store(true, Ordering::Release);
    {
        let mut inventory = h.app.inner.lock().unwrap();
        inventory.generation += 1;
        inventory.status = "connecting";
    }
    assert_eq!(page(&h).await["incomplete"], true);
    assert_eq!(activity_reads.load(Ordering::Acquire), 2);
    tokio::time::timeout(Duration::from_secs(12), async {
        loop {
            let snapshot = page(&h).await;
            if snapshot["data"].as_object().unwrap().len() == 100 {
                assert_eq!(snapshot["incomplete"], true);
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("verified sessions must be usable while the point lookup is blocked");
    tokio::time::timeout(Duration::from_secs(3), started.notified()).await.unwrap();
    h.app.note_session_placement_change(Some("ses_slow"));
    moved.store(true, Ordering::Release);
    finish.notify_one();
    h.app.session_placement.lock().unwrap().locations.expire("ses_002");
    let expired = page(&h).await;
    assert!(expired["data"].get("ses_002").is_none());
    assert_eq!(expired["data"].as_object().unwrap().len(), 99);
    assert_eq!(expired["incomplete"], true);
    tokio::time::timeout(Duration::from_secs(3), async {
        while !tokio::select! {
            _ = silent_read.notified() => true,
            _ = tokio::time::sleep(Duration::from_millis(20)) => false,
        } {
            page(&h).await;
        }
    })
    .await
    .unwrap();
    silent_finish.notify_one();
    let snapshot = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let snapshot = page(&h).await;
            if snapshot.get("incomplete").is_none() {
                break snapshot;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(snapshot["data"].as_object().unwrap().len(), 99);
    assert!(snapshot["data"].get("ses_002").is_none());
    assert!(snapshot["data"].get("ses_slow").is_none());
    assert_eq!(snapshot["incomplete"], Value::Null);

    {
        let mut inventory = h.app.inner.lock().unwrap();
        inventory.generation += 1;
        inventory.status = "error";
    }
    let reconnected = page(&h).await;
    assert_eq!(reconnected["data"], snapshot["data"]);
    assert!(reconnected.get("incomplete").is_none(), "relay generation must not invalidate warmed placements");

    let cursor = h.app.issue_active_cursor(h.ws.id, "ses_049".into(), h.app.session_placement_snapshot());
    h.app.note_session_placement_change(Some("ses_000"));
    let later = page_after(&h, Some(&cursor)).await;
    assert_eq!(later["data"].as_object().unwrap().len(), 50);
    assert_eq!(later["incomplete"], true, "an older prefix was invalidated despite a verified tail");

    h.app.note_session_placement_change(Some("ses_001"));
    assert!(page(&h).await["data"].get("ses_001").is_none());
    active_now.store(false, Ordering::Release);
    let snapshot = page(&h).await;
    assert_eq!(snapshot["data"], json!({}));
    assert!(snapshot.get("incomplete").is_none(), "a fresh native empty set is complete");
    task.abort();
}

#[tokio::test]
async fn active_sessions_cached_checkout_is_revoked_when_its_git_marker_disappears() {
    let h = Harness::new("cached-checkout-revocation", true, true).await;
    let linked = h.linked.as_ref().unwrap();
    crate::worktrees::list(
        State(h.app.clone()),
        axum::extract::Path(h.id.to_string()),
        Ok(axum::extract::Query(crate::worktrees::Input { fresh: None })),
    )
    .await
    .unwrap();
    let worktree_reads = h.native_calls("native GET /api/worktree");

    tokio::time::timeout(Duration::from_secs(15), async {
        while page(&h).await["data"].get("ses_linked").is_none() {
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .expect("linked checkout proof did not settle");
    assert_eq!(h.native_calls("native GET /api/worktree"), worktree_reads, "priming reuses the verified catalogue");
    std::fs::remove_file(linked.join(".git")).unwrap();
    tokio::time::timeout(Duration::from_secs(2), async {
        while page(&h).await["data"].get("ses_linked").is_some() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("watcher did not revoke the cached checkout proof");
}

#[tokio::test]
async fn active_sessions_checkout_queue_keeps_an_earlier_workspace_miss() {
    use crate::opencode::proxy::active_sessions::cached::Proofs;

    let h = Harness::new("cached-checkout-queue", true, true).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    h.app.native.replace_test_endpoint(listener.local_addr().unwrap());
    let router = Router::new().fallback(any(|| std::future::pending::<Status>()));
    let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let endpoint = h.app.native.endpoint().unwrap();
    let linked: Arc<str> = Arc::from(h.linked.as_ref().unwrap().to_str().unwrap());
    let healthy: Arc<str> = Arc::from(h.ws.location["directory"].as_str().unwrap());
    let mut blockers = Vec::new();
    for _ in 0..5 {
        let mut workspace = h.ws.clone();
        workspace.id = uuid::Uuid::new_v4();
        h.app.inner.lock().unwrap().workspaces.push(workspace.clone());
        blockers.push(workspace);
    }
    for workspace in &blockers[..4] {
        Proofs::warm_checkout(&h.app, workspace, &endpoint, linked.clone());
    }
    for name in ["backlog-one", "backlog-two"] {
        let directory = h._dir.0.join(name);
        std::fs::create_dir(&directory).unwrap();
        Proofs::warm_checkout(&h.app, &blockers[4], &endpoint, Arc::from(directory.to_str().unwrap()));
    }
    Proofs::warm_checkout(&h.app, &h.ws, &endpoint, healthy.clone());
    assert!(h.app.active_checkout_proofs.has_checkout(h.id, healthy.clone()));
    assert!(!h.app.active_checkout_proofs.checkout_ready(h.id, healthy.clone()));

    // Free two slots. The workspace with a backlog gets one turn, and the healthy
    // workspace gets the other without having to request its checkout again.
    h.app.inner.lock().unwrap().workspaces.retain(|workspace| !blockers[..2].iter().any(|b| b.id == workspace.id));
    h.app.workspace_closed.notify_waiters();
    tokio::time::timeout(Duration::from_secs(3), async {
        while !h.app.active_checkout_proofs.checkout_ready(h.id, healthy.clone()) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("an earlier checkout miss must keep its place across workspaces");
    task.abort();
}

#[tokio::test]
async fn active_sessions_evict_checkout_when_endpoint_retires_during_verification() {
    use crate::opencode::proxy::active_sessions::cached::Proofs;

    let h = Harness::new("cached-checkout-retirement", true, true).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    h.app.native.replace_test_endpoint(listener.local_addr().unwrap());
    let started = Arc::new(Notify::new());
    let router = Router::new().fallback(any({
        let started = started.clone();
        move || {
            let started = started.clone();
            async move {
                started.notify_one();
                std::future::pending::<Status>().await
            }
        }
    }));
    let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let endpoint = h.app.native.endpoint().unwrap();
    let linked: Arc<str> = Arc::from(h.linked.as_ref().unwrap().to_str().unwrap());
    Proofs::warm_checkout(&h.app, &h.ws, &endpoint, linked.clone());
    tokio::time::timeout(Duration::from_secs(8), started.notified()).await.unwrap();
    assert!(h.app.active_checkout_proofs.has_checkout(h.id, linked.clone()));

    let replacement = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    h.app.native.replace_test_endpoint(replacement.local_addr().unwrap());
    tokio::time::timeout(Duration::from_secs(2), async {
        while h.app.active_checkout_proofs.has_checkout(h.id, linked.clone()) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the cancelled proof should release its cache entry");
    task.abort();
}
