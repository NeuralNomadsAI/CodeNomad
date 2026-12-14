use std::{
    convert::Infallible,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use axum::{
    Router,
    response::sse::{Event, Sse},
    routing::get,
};
use serde_json::{Value, json};
use tokio::{
    sync::{Notify, mpsc},
    time::timeout,
};
use tokio_util::sync::CancellationToken;

use super::super::{bridge, lanes::Lanes, routes::Routes, routing_payload};
use super::{build_bridge_test_app, drain_hub, lane};

#[tokio::test]
async fn last_recipient_closed_before_pruning_falls_back_to_open_workspaces() {
    let dir = crate::shared::test_dir("events-resync");
    let (app, first) = build_bridge_test_app(&dir, &dir, "127.0.0.1:1".parse().unwrap());
    let second = uuid::Uuid::new_v4();
    app.inner.lock().unwrap().workspaces.push(crate::Workspace { id: second, ..first.clone() });
    let routes = Arc::new(Routes::default());
    routes.held.lock().unwrap().remember("ses_a", first.id);
    let sub = app.events.subscribe();
    routes.request_session_resync(&app, "ses_a", 1);
    let known = drain_hub(&app, &sub);
    assert_eq!(known.len(), 2);
    assert!(known.iter().all(|frame| frame["instanceId"] == first.id.to_string()));

    app.remove(&mut app.inner.lock().unwrap(), 0, false);
    drain_hub(&app, &sub);
    // The bridge has not yet handled workspace_closed.
    routes.request_session_resync(&app, "ses_a", 1);
    let fallback = drain_hub(&app, &sub);
    let _ = std::fs::remove_dir_all(dir);
    assert_eq!(fallback.iter().map(|f| f["status"].as_str().unwrap()).collect::<Vec<_>>(), ["error", "connected"]);
    assert!(fallback.iter().all(|frame| frame["instanceId"] == second.to_string()));
}

#[tokio::test]
async fn expired_global_job_cannot_publish_even_when_immediately_ready() {
    let dir = crate::shared::test_dir("events-deadline");
    let (app, _) = build_bridge_test_app(&dir, &dir, "127.0.0.1:1".parse().unwrap());
    let routes = Arc::new(Routes::default());
    let generation = routes.reset_locations();
    let lanes = Arc::new(Lanes::default());
    let sub = app.events.subscribe();
    let enqueue = |age| {
        let event = json!({"type":"agent.updated","data":{"age":age}});
        lanes.enqueue_root(
            &app,
            &routes,
            lane(&event),
            512,
            event,
            app.native.endpoint().unwrap(),
            (Instant::now() - Duration::from_secs(age), 0),
            generation,
            1,
        )
    };
    assert!(enqueue(0));
    timeout(Duration::from_secs(2), sub.ready.notified()).await.unwrap();
    assert_eq!(drain_hub(&app, &sub)[0]["event"]["data"]["age"], 0);
    if enqueue(61) {
        timeout(Duration::from_secs(2), lanes.failed.cancelled()).await.unwrap();
    }
    let frames = drain_hub(&app, &sub);
    let _ = std::fs::remove_dir_all(dir);
    assert!(frames.is_empty(), "expired event published: {frames:?}");
}

#[tokio::test(start_paused = true)]
async fn expired_resume_reconnects_before_a_ready_delivery_can_publish() {
    let lanes = Lanes::default();
    let hub = crate::events::Hub::default();
    let sub = hub.subscribe();
    let ready = Notify::new();
    let mut job = std::pin::pin!(lanes.run_before_deadline(tokio::time::Instant::now().into_std(), async {
        ready.notified().await;
        hub.publish_instance_event(uuid::Uuid::nil(), &json!({"type":"agent.updated","data":{}}), None);
    }));
    assert!(futures_util::poll!(&mut job).is_pending());
    // Hold the worker until both the lookup and the timer are ready.
    ready.notify_one();
    tokio::time::advance(Duration::from_secs(61)).await;
    assert!(!job.await);
    assert!(lanes.failed.is_cancelled());
    assert!(matches!(hub.pop(&sub), crate::events::Next::Empty));
}

#[test]
fn inbox_projects_on_both_sides_of_the_sdk_limit() {
    const LIMIT: usize = 16 << 20;
    for units in [LIMIT - 1, LIMIT + 1] {
        let files = vec![json!({"mime":"application/octet-stream","data":""}); 4];
        let mut event = json!({"type":"session.inbox.enqueued","data":{"sessionID":"ses_a",
            "item":{"type":"user","payload":{"text":"","files":files}}}});
        // Four valid base64 strings; ASCII padding puts the wire exactly one unit either side.
        let room = units - event.to_string().len();
        let payload = &mut event["data"]["item"]["payload"];
        payload["text"] = Value::String("x".repeat(room % 16));
        for file in payload["files"].as_array_mut().unwrap() {
            file["data"] = Value::String("A".repeat(room / 16 * 4));
        }
        let raw = event.to_string();
        assert_eq!(raw.len(), units);
        let (wire, retained) = routing_payload(&mut event, Some(raw)).unwrap();
        assert!(retained < 16 << 10);
        assert_eq!(&*wire, event.to_string());
        let files = event["data"]["item"]["payload"]["files"].as_array().unwrap();
        assert_eq!(files.len(), 4);
        assert!(files.iter().all(|file| file["source"]["type"] == "deferred" && file.get("data").is_none()));
    }
}

async fn next_frame(app: &crate::App, sub: &crate::events::Sub, wanted: impl Fn(&Value) -> bool) -> Value {
    loop {
        if let Some(frame) = drain_hub(app, sub).into_iter().find(&wanted) {
            return frame;
        }
        sub.ready.notified().await;
    }
}

#[tokio::test]
async fn retained_budget_covers_both_queued_wire_and_decoded_payloads() {
    let dir = crate::shared::test_dir("events-bytes");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (app, _) = build_bridge_test_app(&dir, &dir, listener.local_addr().unwrap());
    let (send, receive) = mpsc::unbounded_channel::<String>();
    let receive = Arc::new(Mutex::new(Some(receive)));
    let entered = Arc::new(Notify::new());
    let native = Router::new()
        .route(
            "/api/event",
            get(move || async move {
                let rx = receive.lock().unwrap().take();
                Sse::new(async_stream::stream! {
                    yield Ok::<_, Infallible>(Event::default().data(r#"{"type":"server.connected","data":{}}"#));
                    if let Some(mut rx) = rx {
                        while let Some(frame) = rx.recv().await {
                            yield Ok(Event::default().data(frame));
                        }
                    }
                    std::future::pending::<()>().await;
                })
            }),
        )
        .route(
            "/api/session/ses_parked",
            get({
                let entered = entered.clone();
                move || async move {
                    entered.notify_one();
                    std::future::pending::<axum::Json<Value>>().await
                }
            }),
        );
    let http = tokio::spawn(async move { axum::serve(listener, native).await.unwrap() });
    let sub = app.events.subscribe();
    let shutdown = CancellationToken::new();
    let task = tokio::spawn(bridge(app.clone(), shutdown.clone()));
    let result = timeout(Duration::from_secs(6), async {
        next_frame(&app, &sub, |f| f["event"]["type"] == "server.connected").await;
        send.send(r#"{"type":"session.text.started","data":{"sessionID":"ses_parked"}}"#.into()).unwrap();
        entered.notified().await;
        let frame = json!({"type":"session.text.delta","data":{"sessionID":"ses_parked",
            "assistantMessageID":"msg_a","ordinal":0,"delta":"x".repeat(9 << 20)}})
        .to_string();
        // The global lane is independent of the parked lookup. The first pair fits;
        // a second simultaneously retained wire + decoded pair would exceed 32 MiB.
        let marker = |n: u8| {
            send.send(frame.clone()).unwrap();
            send.send(json!({"type":"agent.updated","data":{"n":n}}).to_string()).unwrap();
            next_frame(&app, &sub, |f| f["status"] == "error" || f["event"]["type"] == "agent.updated")
        };
        assert_eq!(marker(1).await["event"]["data"]["n"], 1);
        marker(2).await
    })
    .await;
    shutdown.cancel();
    task.await.unwrap();
    http.abort();
    let _ = std::fs::remove_dir_all(dir);
    let observed = result.expect("lookup must remain parked through both admissions");
    assert_eq!(observed["status"], "error", "two 9 MiB wire + two 9 MiB decoded strings queued: {observed}");
}
