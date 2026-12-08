use std::{
    convert::Infallible,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

use axum::{
    Extension, Json, Router,
    http::StatusCode,
    response::{
        IntoResponse,
        sse::{Event, Sse},
    },
    routing::get,
};
use futures_util::StreamExt;
use serde_json::{Value, json};
use tokio::{
    sync::{Notify, mpsc},
    time::timeout,
};
use tokio_util::sync::CancellationToken;

use super::super::{
    lanes::{BytesLease, Job, JobWork, Lanes, ROUTING_JOBS, ROUTING_TIMEOUT},
    routes::Routes,
};
use super::{build_bridge_test_app, drain_hub};

#[tokio::test]
async fn expired_delivery_resyncs_only_its_workspace() {
    let dir = crate::shared::test_dir("bridge-expired-delivery");
    let (app, affected) = build_bridge_test_app(&dir, &dir, "127.0.0.1:1".parse().unwrap());
    let other = crate::Workspace { id: uuid::Uuid::new_v4(), ..affected.clone() };
    app.inner.lock().unwrap().workspaces.push(other.clone());
    let endpoint = app.native.endpoint().unwrap();
    let routes = Arc::new(Routes::default());
    let lanes = Arc::new(Lanes::default());
    let sub = app.events.subscribe();
    for (workspace, age) in [(&affected, ROUTING_TIMEOUT), (&other, Duration::ZERO)] {
        let received_at = Instant::now() - age;
        assert!(lanes.enqueue_job(
            &app,
            &routes,
            format!("deliver:{}:global", workspace.id),
            Job {
                received_at,
                lease: Arc::new(BytesLease { lanes: Arc::downgrade(&lanes), bytes: 0 }),
                work: JobWork::Deliver {
                    workspace: workspace.clone(),
                    event: Arc::new(json!({"type":"config.updated"})),
                    endpoint: endpoint.clone(),
                    received: (received_at, 1),
                    directory: None,
                    foreign_workspace: false,
                    session_id: None,
                    app_generation: 1,
                },
            },
        ));
    }
    let frames = timeout(Duration::from_secs(2), async {
        let mut frames = Vec::new();
        loop {
            frames.extend(drain_hub(&app, &sub));
            if frames.len() >= 3 {
                return frames;
            }
            sub.ready.notified().await;
        }
    })
    .await
    .expect("a timeout must leave the other delivery running");
    let affected_id = affected.id.to_string();
    let states: Vec<_> =
        frames.iter().filter(|f| f["instanceId"] == affected_id).map(|f| f["status"].as_str().unwrap()).collect();
    assert_eq!(states, ["error", "connected"]);
    assert!(frames.iter().any(|f| f["instanceId"] == other.id.to_string() && f["event"]["type"] == "config.updated"));
    assert!(!lanes.closed.is_cancelled());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn queue_gap_recovers_pending_receipts_in_a_covered_workspace_without_reopening_upstream() {
    let _serial = crate::git::test_git_serial().await;
    timeout(Duration::from_secs(30), async {
        let root = crate::shared::test_dir("bridge-root-overflow");
        let native_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (app, workspace) = build_bridge_test_app(&root, &root, native_listener.local_addr().unwrap());
        let (tx, rx) = mpsc::unbounded_channel::<Value>();
        let upstreams = Arc::new(AtomicUsize::new(0));
        let (entered, release) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
        let permission_reads = Arc::new(AtomicUsize::new(0));
        let first_permission_read = Arc::new(Notify::new());
        let pending = Arc::new(AtomicBool::new(false));
        let permission = json!({"id":"per_gap","sessionID":"ses_overflow","action":"shell","resources":["fixture"]});
        let native = Router::new()
            .route(
                "/api/event",
                get({
                    let rx = Arc::new(Mutex::new(Some(rx)));
                    let upstreams = upstreams.clone();
                    move || async move {
                        upstreams.fetch_add(1, Relaxed);
                        let mut rx = rx.lock().unwrap().take();
                        Sse::new(async_stream::stream! {
                            if let Some(rx) = &mut rx {
                                while let Some(event) = rx.recv().await {
                                    yield Ok::<_, Infallible>(Event::default().data(event.to_string()));
                                }
                            }
                        })
                    }
                }),
            )
            .route(
                "/api/config",
                get({
                    let root = root.clone();
                    move || async move { Json(json!([{"type":"directory","path":root}])) }
                }),
            )
            .route(
                "/api/debug/location",
                get({
                    let root = root.clone();
                    move || async move { Json(json!([{"directory":root}])) }
                }),
            )
            .route(
                "/api/permission/request",
                get({
                    let (root, first_read, reads, pending, permission) = (
                        root.clone(),
                        first_permission_read.clone(),
                        permission_reads.clone(),
                        pending.clone(),
                        permission.clone(),
                    );
                    move || async move {
                        let rows = if pending.load(Relaxed) { vec![permission] } else { vec![] };
                        if reads.fetch_add(1, Relaxed) == 0 {
                            assert!(rows.is_empty(), "the initial scan covers an empty queue");
                            first_read.notify_one();
                        }
                        Json(json!({"location":{"directory":root},"data":rows}))
                    }
                }),
            )
            .route(
                "/api/session/ses_overflow",
                get({
                    let (entered, release, root) = (entered.clone(), release.clone(), root.clone());
                    let first_lookup = Arc::new(AtomicBool::new(true));
                    move || async move {
                        if first_lookup.swap(false, Relaxed) {
                            entered.notify_one();
                            release.notified().await;
                            // Drop the parked event before fanout so it frees one routing slot.
                            (StatusCode::NOT_FOUND, Json(json!({
                            "_tag":"SessionNotFoundError","sessionID":"ses_overflow","message":"Session not found"
                        }))).into_response()
                        } else {
                            Json(json!({"data":{"id":"ses_overflow","location":{"directory":root}}})).into_response()
                        }
                    }
                }),
            );
        let native = tokio::spawn(async move { axum::serve(native_listener, native).await.unwrap() });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let api = crate::events::routes()
            .layer(Extension(crate::auth::Principal(CancellationToken::new())))
            .with_state(app.clone());
        let server = tokio::spawn(async move { axum::serve(listener, api).await.unwrap() });
        let shutdown = CancellationToken::new();
        let response = reqwest::Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .get(format!("http://{addr}/api/events?clientId=fixture&connectionId=fixture"))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
        let mut frames =
            std::pin::pin!(crate::events::upstream::events::<Value, _, _>(Box::pin(response.bytes_stream()), || {},));
        let bridge = tokio::spawn(crate::events::bridge(app.clone(), shutdown.clone()));
        tx.send(json!({"type":"server.connected","data":{}})).unwrap();
        let workspace_id = workspace.id.to_string();
        loop {
            let frame = frames.next().await.unwrap().unwrap();
            if frame["instanceId"] == workspace_id && frame["event"]["type"] == "server.connected" {
                break;
            }
        }
        first_permission_read.notified().await;

        tx.send(json!({"type":"session.text.started","data":{"sessionID":"ses_overflow"}})).unwrap();
        entered.notified().await;
        let before = app.session_placement_snapshot();
        for seq in 0..ROUTING_JOBS - 1 {
            tx.send(json!({"type":"session.text.ended","location":{"directory":root},
                "data":{"sessionID":"ses_overflow","seq":seq}}))
                .unwrap();
        }
        pending.store(true, Relaxed);
        tx.send(json!({"type":"permission.asked","location":{"directory":root},"data":permission})).unwrap();
        tx.send(json!({"type":"session.moved","location":{"directory":root},
            "data":{"sessionID":"ses_overflow","location":{"directory":root}}}))
            .unwrap();
        loop {
            let changed = app.session_placement_changed.notified();
            if app.session_placement_changed_since(before, &["ses_overflow".into()]) {
                break;
            }
            changed.await;
        }
        release.notify_one();

        let mut delivered = 0;
        loop {
            let frame = frames.next().await.unwrap().unwrap();
            assert_ne!(frame["event"]["type"], "permission.asked", "the saturated lane refused the live ask");
            if frame["event"]["type"] == "session.text.ended" {
                assert_eq!(frame["event"]["data"]["seq"], delivered);
                delivered += 1;
            }
            if frame["status"] == "error" {
                assert_eq!(frame["instanceId"], workspace_id);
                assert_eq!(frame["reason"], "event routing failed");
                break;
            }
        }
        assert_eq!(delivered, ROUTING_JOBS - 1);
        let recovered = frames.next().await.unwrap().unwrap();
        assert_eq!(recovered["instanceId"], workspace_id);
        assert_eq!(recovered["status"], "connected");
        tx.send(json!({"type":"config.updated","data":{}})).unwrap();
        assert_eq!(frames.next().await.unwrap().unwrap()["event"]["type"], "config.updated");

        let captured = || -> Option<Value> {
            let scope = std::fs::read_dir(root.join("permission-receipts")).ok()?.flatten().next()?.path();
            let session = std::fs::read_dir(scope).ok()?.flatten().next()?.path();
            let file = std::fs::read_dir(session)
                .ok()?
                .flatten()
                .find(|f| f.path().extension().is_some_and(|ext| ext == "json"))?;
            serde_json::from_slice(&std::fs::read(file.path()).ok()?).ok()
        };
        let record = loop {
            if let Some(record) = captured() {
                break record;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        };
        assert_eq!(record["request"]["requestId"], "per_gap");
        assert_eq!(record["request"]["sessionId"], "ses_overflow");
        assert_eq!(record["request"]["action"], "shell");
        assert!(record.get("receipt").is_none());
        assert_eq!(permission_reads.load(Relaxed), 2);
        assert_eq!(upstreams.load(Relaxed), 1);
        shutdown.cancel();
        bridge.await.unwrap();
        server.abort();
        native.abort();
        let _ = std::fs::remove_dir_all(&root);
    })
    .await
    .expect("the gap must rescan the previously covered workspace and keep relaying upstream");
}
