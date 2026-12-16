use std::convert::Infallible;

use axum::{
    Router,
    response::sse::{Event, Sse},
    routing::get,
};
use futures_util::{StreamExt, stream};
use tokio::{
    task::AbortHandle,
    time::{advance, pause, sleep, timeout},
};
use tokio_util::sync::CancellationToken;

use super::{Arc, Duration, ROUTING_RESYNC_MIN, Routes, Uuid};
use crate::events::bridge::{
    bridge_with_routes,
    tests::{build_bridge_test_app, drain_hub},
};

#[tokio::test]
async fn live_bridge_aborts_pending_resyncs_on_consecutive_closes() {
    let dir = crate::shared::test_dir("bridge-live-close");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (app, first) = build_bridge_test_app(&dir, &dir, listener.local_addr().unwrap());
    let second = Uuid::new_v4();
    app.inner.lock().unwrap().workspaces.push(crate::Workspace { id: second, ..first.clone() });
    let native = Router::new().route(
        "/api/event",
        get(|| async {
            Sse::new(
                stream::once(async {
                    Ok::<_, Infallible>(Event::default().data(r#"{"type":"server.connected","data":{}}"#))
                })
                .chain(stream::pending()),
            )
        }),
    );
    let http = tokio::spawn(async move { axum::serve(listener, native).await.unwrap() });
    let sub = app.events.subscribe();
    let routes = Arc::new(Routes::default());
    let shutdown = CancellationToken::new();
    let bridge = tokio::spawn(bridge_with_routes(app.clone(), shutdown.clone(), routes.clone()));
    timeout(Duration::from_secs(5), async {
        loop {
            if drain_hub(&app, &sub).iter().any(|frame| frame["event"]["type"] == "server.connected") {
                break;
            }
            sub.ready.notified().await;
        }
    })
    .await
    .expect("the upstream feed must be live before closing workspaces");

    pause();
    let generation = app.inner.lock().unwrap().generation;
    for id in [first.id, second] {
        routes.request_routing_resync(&app, id, generation);
        routes.request_routing_resync(&app, id, generation);
    }
    drain_hub(&app, &sub);
    let abort_handle = |id| routes.resyncs.lock().unwrap().1[&id].timer.as_ref().unwrap().abort_handle();
    let first_timer = abort_handle(first.id);
    let second_timer = abort_handle(second);
    for (id, timer) in [(first.id, &first_timer), (second, &second_timer)] {
        app.remove(&mut app.inner.lock().unwrap(), 0, false);
        wait_for_abort(timer).await;
        assert!(!routes.resyncs.lock().unwrap().1.contains_key(&id));
    }

    advance(ROUTING_RESYNC_MIN * 2).await;
    assert!(routes.resyncs.lock().unwrap().1.is_empty(), "expired timers must not restore closed workspaces");
    assert!(drain_hub(&app, &sub).iter().all(|frame| frame["reason"] != "event routing failed"));
    {
        let store = app.inner.lock().unwrap();
        assert_eq!(store.generation, generation);
        assert_eq!(store.status, "connected");
    }
    shutdown.cancel();
    bridge.await.unwrap();
    http.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

async fn wait_for_abort(timer: &AbortHandle) {
    // Finish well before the resync deadline so natural completion cannot pass.
    timeout(ROUTING_RESYNC_MIN / 4, async {
        while !timer.is_finished() {
            sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("closing a workspace must abort its pending resync");
}
