use std::{
    convert::Infallible,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering::Relaxed},
    },
    time::Duration,
};

use axum::{
    Json, Router,
    response::sse::{Event, Sse},
    routing::get,
};
use serde_json::{Value, json};
use tokio::{
    sync::{Notify, mpsc},
    time::timeout,
};
use tokio_util::sync::CancellationToken;

use super::super::lanes::ROUTING_JOBS;
use super::{build_bridge_test_app, drain_hub};

/// A client holds its read after `connected` until OpenCode's hello reaches it, so `connected` is
/// announced only once OpenCode has greeted the server, and ahead of the relayed hello.
#[tokio::test]
async fn connected_follows_opencode_hello_and_precedes_its_relay() {
    let dir = crate::shared::test_dir("bridge-greeting-first");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (app, _workspace) = build_bridge_test_app(&dir, &dir, listener.local_addr().unwrap());
    // A first stream opens and says something else than the hello; the next one greets.
    let subscriptions = Arc::new(AtomicUsize::new(0));
    let native = Router::new().route(
        "/api/event",
        get(move || {
            let kind = match subscriptions.fetch_add(1, Relaxed) {
                0 => "config.updated",
                _ => "server.connected",
            };
            async move {
                Sse::new(async_stream::stream! {
                    let event = json!({"type": kind, "data": {}});
                    yield Ok::<_, Infallible>(Event::default().data(event.to_string()));
                    std::future::pending::<()>().await;
                })
            }
        }),
    );
    let http = tokio::spawn(async move { axum::serve(listener, native).await.unwrap() });
    let sub = app.events.subscribe();
    let shutdown = CancellationToken::new();
    let bridge = tokio::spawn(crate::events::bridge(app.clone(), shutdown.clone()));
    let mut seen = Vec::new();
    timeout(Duration::from_secs(15), async {
        loop {
            for frame in drain_hub(&app, &sub) {
                let word = frame["status"].as_str().or(frame["event"]["type"].as_str());
                if let Some(word @ ("error" | "connected" | "server.connected")) = word {
                    seen.push(word.to_owned());
                }
            }
            if seen.iter().any(|word| word == "server.connected") {
                return;
            }
            sub.ready.notified().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(seen, ["error", "connected", "server.connected"]);
    shutdown.cancel();
    bridge.await.unwrap();
    http.abort();
}

#[tokio::test]
async fn lane_refusal_discards_buffered_frames_before_resubscribing() {
    let dir = crate::shared::test_dir("bridge-reconnect-backlog");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (app, workspace) = build_bridge_test_app(&dir, &dir, listener.local_addr().unwrap());
    let (send, receive) = mpsc::unbounded_channel::<Value>();
    let receive = Arc::new(Mutex::new(Some(receive)));
    let subscriptions = Arc::new(AtomicUsize::new(0));
    let entered = Arc::new(Notify::new());
    let native = Router::new()
        .route(
            "/api/event",
            get({
                let subscriptions = subscriptions.clone();
                move || async move {
                    let count = subscriptions.fetch_add(1, Relaxed);
                    let old = receive.lock().unwrap().take();
                    Sse::new(async_stream::stream! {
                        let connected = json!({"type":"server.connected","data":{}});
                        yield Ok::<_, Infallible>(Event::default().data(connected.to_string()));
                        if let Some(mut old) = old {
                            while let Some(event) = old.recv().await {
                                yield Ok(Event::default().data(event.to_string()));
                            }
                        } else {
                            assert_eq!(count, 1);
                            let new = json!({"type":"config.updated","data":{"new":true}});
                            yield Ok(Event::default().data(new.to_string()));
                            std::future::pending::<()>().await;
                        }
                    })
                }
            }),
        )
        .route(
            "/api/session/ses_parked",
            get({
                let entered = entered.clone();
                move || async move {
                    entered.notify_one();
                    std::future::pending::<Json<Value>>().await
                }
            }),
        )
        .route(
            "/api/session/ses_buffered",
            get({
                let dir = dir.clone();
                move || async move { Json(json!({"data":{"id":"ses_buffered","location":{"directory":dir}}})) }
            }),
        );
    let http = tokio::spawn(async move { axum::serve(listener, native).await.unwrap() });
    let sub = app.events.subscribe();
    let shutdown = CancellationToken::new();
    let bridge = tokio::spawn(crate::events::bridge(app.clone(), shutdown.clone()));
    let workspace_id = workspace.id.to_string();
    timeout(Duration::from_secs(15), async {
        loop {
            if drain_hub(&app, &sub).iter().any(|frame| frame["event"]["type"] == "server.connected") {
                break;
            }
            sub.ready.notified().await;
        }

        let parked = json!({"type":"session.text.started","data":{"sessionID":"ses_parked"}});
        send.send(parked.clone()).unwrap();
        entered.notified().await;
        for _ in 0..ROUTING_JOBS - 1 {
            send.send(parked.clone()).unwrap();
        }
        // The next admission fails. Its trailing frame belongs to the old subscription
        // even though a fresh session lookup could route it to this workspace.
        send.send(parked).unwrap();
        let _ = send.send(json!({"type":"session.text.delta","data":{"sessionID":"ses_buffered","delta":"old"}}));

        let mut disconnected = false;
        loop {
            for frame in drain_hub(&app, &sub) {
                if frame["instanceId"] != workspace_id {
                    continue;
                }
                disconnected |= frame["reason"] == "Shared OpenCode event stream ended";
                assert_ne!(frame["event"]["type"], "session.text.delta", "buffered old frames must be discarded");
                if frame["event"]["data"]["new"] == true {
                    assert!(disconnected);
                    assert_eq!(subscriptions.load(Relaxed), 2);
                    return;
                }
            }
            sub.ready.notified().await;
        }
    })
    .await
    .expect("a refused lane must reconnect without waiting for the parked lookup");
    shutdown.cancel();
    bridge.await.unwrap();
    http.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn worktree_updated_rescans_already_seen_workspace_for_pending_receipts() {
    use axum::routing::post;
    use std::sync::atomic::AtomicBool;

    let base = dunce::canonicalize(crate::shared::test_dir("bridge-worktree-receipt-recovery")).unwrap();
    let repo = base.join("repo");
    let wt = base.join("wt");
    std::fs::create_dir_all(&repo).unwrap();
    assert_eq!(crate::git::run(&repo, &["init", "--quiet"], 4096).await.unwrap().code, 0);
    assert_eq!(crate::git::run(&repo, &["config", "user.email", "test@example.com"], 4096).await.unwrap().code, 0);
    assert_eq!(crate::git::run(&repo, &["config", "user.name", "Test"], 4096).await.unwrap().code, 0);
    assert_eq!(crate::git::run(&repo, &["commit", "--allow-empty", "-m", "init"], 4096).await.unwrap().code, 0);
    assert_eq!(
        crate::git::run(&repo, &["worktree", "add", "--quiet", wt.to_str().unwrap(), "-b", "wt-receipts"], 4096)
            .await
            .unwrap()
            .code,
        0
    );
    let repo = dunce::canonicalize(&repo).unwrap();
    let wt = dunce::canonicalize(&wt).unwrap();
    let repo_str = repo.to_string_lossy().into_owned();
    let wt_str = wt.to_string_lossy().into_owned();
    let cfg_dir = base.join("cfg");
    std::fs::create_dir_all(&cfg_dir).unwrap();
    let cfg_str = cfg_dir.to_string_lossy().into_owned();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (app, _workspace) = build_bridge_test_app(&base, &repo, listener.local_addr().unwrap());
    let (send, receive) = mpsc::unbounded_channel::<Value>();
    let receive = Arc::new(Mutex::new(Some(receive)));
    let wt_ready = Arc::new(AtomicBool::new(false));
    let initial_scanned = Arc::new(Notify::new());
    let wt_scanned = Arc::new(Notify::new());

    let native = Router::new()
        .route(
            "/api/event",
            get(move || async move {
                let mut rx = receive.lock().unwrap().take();
                Sse::new(async_stream::stream! {
                    let connected = json!({"type":"server.connected","data":{}});
                    yield Ok::<_, Infallible>(Event::default().data(connected.to_string()));
                    if let Some(rx) = rx.as_mut() {
                        while let Some(event) = rx.recv().await {
                            yield Ok(Event::default().data(event.to_string()));
                        }
                    }
                    std::future::pending::<()>().await;
                })
            }),
        )
        .route(
            "/api/config",
            get({
                let cfg_str = cfg_str.clone();
                move || {
                    let cfg_str = cfg_str.clone();
                    async move { Json(json!([{"type": "directory", "path": cfg_str}])) }
                }
            }),
        )
        .route(
            "/api/debug/location",
            get({
                let (repo_str, wt_str, wt_ready) = (repo_str.clone(), wt_str.clone(), wt_ready.clone());
                move || {
                    let (repo_str, wt_str, wt_ready) = (repo_str.clone(), wt_str.clone(), wt_ready.clone());
                    async move {
                        if wt_ready.load(Relaxed) {
                            Json(json!([{"directory": repo_str}, {"directory": wt_str}]))
                        } else {
                            Json(json!([{"directory": repo_str}]))
                        }
                    }
                }
            }),
        )
        .route(
            "/api/location",
            get({
                let repo_str = repo_str.clone();
                move |axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, String>>| {
                    let repo_str = repo_str.clone();
                    let requested = q.get("location[directory]").cloned().unwrap_or_else(|| repo_str.clone());
                    async move {
                        Json(json!({
                            "directory": requested,
                            "project": { "id": "proj_wt", "directory": repo_str, "canonical": repo_str }
                        }))
                    }
                }
            }),
        )
        .route(
            "/api/worktree",
            get({
                let (repo_str, wt_str, wt_ready) = (repo_str.clone(), wt_str.clone(), wt_ready.clone());
                move || {
                    let (repo_str, wt_str, wt_ready) = (repo_str.clone(), wt_str.clone(), wt_ready.clone());
                    async move {
                        if wt_ready.load(Relaxed) {
                            Json(json!([{"directory": repo_str}, {"directory": wt_str}]))
                        } else {
                            Json(json!([{"directory": repo_str}]))
                        }
                    }
                }
            }),
        )
        .route("/api/worktree/refresh", post(|| async { axum::http::StatusCode::NO_CONTENT }))
        .route(
            "/api/permission/request",
            get({
                let (repo_str, wt_str, initial_scanned, wt_scanned) =
                    (repo_str.clone(), wt_str.clone(), initial_scanned.clone(), wt_scanned.clone());
                move |axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, String>>| {
                    let (repo_str, wt_str, initial_scanned, wt_scanned) =
                        (repo_str.clone(), wt_str.clone(), initial_scanned.clone(), wt_scanned.clone());
                    let dir = q.get("location[directory]").cloned().unwrap_or_default();
                    async move {
                        if dir == wt_str {
                            wt_scanned.notify_one();
                            Json(json!({
                                "location": { "directory": wt_str },
                                "data": [{
                                    "id": "perm_wt_1",
                                    "sessionID": "ses_wt_1",
                                    "action": "edit",
                                    "resources": ["a.rs"],
                                    "message": "Edit file",
                                    "source": { "type": "tool", "messageID": "msg_wt_1", "id": "call_wt_1" }
                                }]
                            }))
                        } else {
                            initial_scanned.notify_one();
                            Json(json!({
                                "location": { "directory": repo_str },
                                "data": []
                            }))
                        }
                    }
                }
            }),
        )
        .route(
            "/api/session/ses_wt_1",
            get({
                let wt_str = wt_str.clone();
                move || {
                    let wt_str = wt_str.clone();
                    async move {
                        Json(json!({
                            "data": {
                                "id": "ses_wt_1",
                                "projectID": "proj_wt",
                                "location": { "directory": wt_str }
                            }
                        }))
                    }
                }
            }),
        );

    let http = tokio::spawn(async move { axum::serve(listener, native).await.unwrap() });
    let shutdown = CancellationToken::new();
    let bridge = tokio::spawn(crate::events::bridge(app.clone(), shutdown.clone()));

    // Wait for initial server.connected scan to complete and mark the workspace as seen.
    timeout(Duration::from_secs(10), initial_scanned.notified())
        .await
        .expect("initial recovery scan must query the workspace root");
    tokio::time::sleep(Duration::from_millis(100)).await;

    // Attach the linked worktree and emit worktree.updated on the same SSE connection.
    wt_ready.store(true, Relaxed);
    send.send(json!({"type": "worktree.updated", "data": {}})).unwrap();

    timeout(Duration::from_secs(5), wt_scanned.notified())
        .await
        .expect("worktree.updated must rescan an already-seen workspace for linked worktree permissions");

    // Verify the recovered receipt snapshot was persisted on disk.
    let receipts_root = base.join("permission-receipts");
    let persisted = timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(scopes) = std::fs::read_dir(&receipts_root) {
                for scope_entry in scopes.flatten() {
                    if let Ok(sessions) = std::fs::read_dir(scope_entry.path()) {
                        for sess_entry in sessions.flatten() {
                            if let Ok(files) = std::fs::read_dir(sess_entry.path()) {
                                for file in files.flatten() {
                                    if let Ok(text) = std::fs::read_to_string(file.path())
                                        && text.contains("perm_wt_1")
                                    {
                                        return true;
                                    }
                                }
                            }
                        }
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap_or(false);
    assert!(persisted, "recovered pending permission snapshot from linked worktree must be persisted");

    shutdown.cancel();
    bridge.await.unwrap();
    http.abort();
    let _ = std::fs::remove_dir_all(&base);
}

#[tokio::test]
async fn upstream_event_stream_requests_gzip_and_decodes_flushed_frames_without_buffering() {
    use std::io::Write;

    let dir = crate::shared::test_dir("bridge-gzip-sse");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (app, _workspace) = build_bridge_test_app(&dir, &dir, listener.local_addr().unwrap());
    let saw_accept_encoding = Arc::new(Mutex::new(None::<String>));
    let send_second = Arc::new(Notify::new());
    let native = Router::new().route(
        "/api/event",
        get({
            let saw_accept_encoding = saw_accept_encoding.clone();
            let send_second = send_second.clone();
            move |headers: axum::http::HeaderMap| async move {
                *saw_accept_encoding.lock().unwrap() =
                    headers.get(axum::http::header::ACCEPT_ENCODING).and_then(|v| v.to_str().ok()).map(str::to_owned);
                let stream = async_stream::stream! {
                    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
                    let connected = format!("data: {}\n\n", json!({"type":"server.connected","data":{}}));
                    encoder.write_all(connected.as_bytes()).unwrap();
                    encoder.flush().unwrap();
                    yield Ok::<_, Infallible>(bytes::Bytes::from(std::mem::take(encoder.get_mut())));

                    send_second.notified().await;
                    let updated = format!("data: {}\n\n", json!({"type":"config.updated","data":{"streamed":true}}));
                    encoder.write_all(updated.as_bytes()).unwrap();
                    encoder.flush().unwrap();
                    yield Ok::<_, Infallible>(bytes::Bytes::from(std::mem::take(encoder.get_mut())));

                    // Keep the gzip stream open so delivery proves per-frame streaming without waiting for EOF.
                    std::future::pending::<()>().await;
                };
                axum::response::Response::builder()
                    .status(axum::http::StatusCode::OK)
                    .header(axum::http::header::CONTENT_TYPE, "text/event-stream")
                    .header(axum::http::header::CONTENT_ENCODING, "gzip")
                    .body(axum::body::Body::from_stream(stream))
                    .unwrap()
            }
        }),
    );
    let http = tokio::spawn(async move { axum::serve(listener, native).await.unwrap() });
    let sub = app.events.subscribe();
    let shutdown = CancellationToken::new();
    let bridge = tokio::spawn(crate::events::bridge(app.clone(), shutdown.clone()));

    timeout(Duration::from_secs(10), async {
        loop {
            if drain_hub(&app, &sub).iter().any(|frame| frame["event"]["type"] == "server.connected") {
                break;
            }
            sub.ready.notified().await;
        }
        send_second.notify_one();
        loop {
            if drain_hub(&app, &sub)
                .iter()
                .any(|frame| frame["event"]["type"] == "config.updated" && frame["event"]["data"]["streamed"] == true)
            {
                break;
            }
            sub.ready.notified().await;
        }
    })
    .await
    .expect("bridge must stream per-frame flushed gzip SSE events without waiting for EOF");

    assert_eq!(saw_accept_encoding.lock().unwrap().as_deref(), Some("gzip"));

    shutdown.cancel();
    bridge.await.unwrap();
    http.abort();
    let _ = std::fs::remove_dir_all(&dir);
}
