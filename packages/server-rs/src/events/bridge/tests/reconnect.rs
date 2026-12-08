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
