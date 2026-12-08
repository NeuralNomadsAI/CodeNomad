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
    lanes::{BytesLease, Job, JobWork, Lanes, ROUTING_BYTES, ROUTING_JOBS, ROUTING_TIMEOUT},
    reset_routing,
    routes::{Routes, lane},
};
use super::{build_bridge_test_app, drain_hub};

fn enqueue(app: &crate::Shared, routes: &Arc<Routes>, lanes: &Arc<Lanes>, event: Value, bytes: usize) -> bool {
    let generation = routes.locations.lock().unwrap().0;
    let app_generation = app.inner.lock().unwrap().generation;
    lanes.enqueue_root(
        app,
        routes,
        lane(&event),
        bytes,
        event,
        app.native.endpoint().unwrap(),
        (Instant::now(), 1),
        generation,
        app_generation,
    )
}

async fn replace_failed_lanes(app: &crate::App, routes: &Routes, lanes: &mut Arc<Lanes>) {
    timeout(Duration::from_secs(8), lanes.failed.cancelled()).await.expect("a local failure must cancel all lanes");
    reset_routing(app, routes);
    *lanes = Arc::new(Lanes::default());
}

async fn next_frames(app: &crate::App, sub: &Arc<crate::events::hub::Sub>, count: usize) -> Vec<Value> {
    timeout(Duration::from_secs(8), async {
        let mut frames = Vec::new();
        loop {
            frames.extend(drain_hub(app, sub));
            if frames.len() >= count {
                return frames;
            }
            sub.ready.notified().await;
        }
    })
    .await
    .expect("expected event relay frames")
}

fn assert_resync(frames: &[Value], workspace: &crate::Workspace) {
    let id = workspace.id.to_string();
    assert_eq!(frames.len(), 2, "{frames:?}");
    assert!(frames.iter().all(|f| f["instanceId"] == id));
    assert_eq!(frames[0]["status"], "error");
    assert_eq!(frames[0]["reason"], "event routing failed");
    assert_eq!(frames[1]["status"], "connected");
}

#[tokio::test]
async fn aggregate_byte_refusal_fences_a_parked_lookup_across_a_move() {
    let _serial = crate::git::test_git_serial().await;
    let dir = crate::shared::test_dir("bridge-byte-gap-move");
    let source = dir.join("from");
    let destination = dir.join("to");
    std::fs::create_dir(&source).unwrap();
    std::fs::create_dir(&destination).unwrap();
    let source = dunce::canonicalize(source).unwrap();
    let destination = dunce::canonicalize(destination).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (app, origin) = build_bridge_test_app(&dir, &source, listener.local_addr().unwrap());
    let target = crate::Workspace {
        id: uuid::Uuid::new_v4(),
        path: destination.clone(),
        location: json!({"directory":destination}),
        ..origin.clone()
    };
    app.inner.lock().unwrap().workspaces.push(target.clone());
    let (entered, release) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
    let native = Router::new().route(
        "/api/session/ses_move",
        get({
            let (entered, release, destination) = (entered.clone(), release.clone(), destination.clone());
            move || async move {
                entered.notify_one();
                release.notified().await;
                Json(json!({"data":{"id":"ses_move","location":{"directory":destination}}}))
            }
        }),
    );
    let http = tokio::spawn(async move { axum::serve(listener, native).await.unwrap() });
    let routes = Arc::new(Routes::default());
    let mut lanes = Arc::new(Lanes::default());
    let sub = app.events.subscribe();
    assert!(enqueue(
        &app,
        &routes,
        &lanes,
        json!({"type":"session.text.started","data":{"sessionID":"ses_move"}}),
        ROUTING_BYTES - 64
    ));
    timeout(Duration::from_secs(5), entered.notified()).await.unwrap();
    assert!(enqueue(
        &app,
        &routes,
        &lanes,
        json!({
            "type":"session.text.ended","location":{"directory":source},"data":{"sessionID":"ses_move"}
        }),
        64
    ));
    assert!(
        !enqueue(
            &app,
            &routes,
            &lanes,
            json!({
                "type":"session.moved","location":{"directory":source},
                "data":{"sessionID":"ses_move","location":{"directory":destination}}
            }),
            256
        ),
        "a small frame is refused because the aggregate payload budget is full"
    );
    replace_failed_lanes(&app, &routes, &mut lanes).await;
    let frames = next_frames(&app, &sub, 4).await;
    assert_resync(&frames[..2], &origin);
    assert_resync(&frames[2..], &target);
    release.notify_one();

    assert!(enqueue(
        &app,
        &routes,
        &lanes,
        json!({
            "type":"session.text.started","location":{"directory":destination},
            "data":{"sessionID":"ses_move","new":true}
        }),
        256
    ));
    let frames = next_frames(&app, &sub, 1).await;
    assert_eq!(frames.len(), 1, "{frames:?}");
    assert_eq!(frames[0]["instanceId"], target.id.to_string());
    assert_eq!(frames[0]["event"]["data"]["new"], true);
    assert!(!lanes.failed.is_cancelled());
    http.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn ingress_gap_clears_form_placement_and_fences_parked_delivery() {
    let _serial = crate::git::test_git_serial().await;
    let dir = dunce::canonicalize(crate::shared::test_dir("bridge-form-gap")).unwrap();
    let from = dir.join("from");
    let to = dir.join("to");
    let child = from.join("child");
    std::fs::create_dir_all(&child).unwrap();
    std::fs::create_dir(&to).unwrap();
    for args in [
        &["init", "-q"][..],
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "--allow-empty",
            "-qm",
            "root",
        ],
    ] {
        assert!(std::process::Command::new("git").current_dir(&from).args(args).status().unwrap().success());
    }

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (app, origin) = build_bridge_test_app(&dir, &from, listener.local_addr().unwrap());
    let target = crate::Workspace {
        id: uuid::Uuid::new_v4(),
        path: to.clone(),
        location: json!({"directory":to}),
        ..origin.clone()
    };
    app.inner.lock().unwrap().workspaces.push(target.clone());
    let entered = Arc::new(Notify::new());
    let release = CancellationToken::new();
    let native = Router::new()
        .route(
            "/api/location",
            get({
                let (entered, release, from) = (entered.clone(), release.clone(), from.clone());
                move || async move {
                    entered.notify_one();
                    release.cancelled().await;
                    Json(json!({"directory":from,"project":{"id":"prj_form","directory":from,"canonical":from}}))
                }
            }),
        )
        .route(
            "/api/worktree",
            get({
                let from = from.clone();
                move || async move { Json(json!([{"directory":from}])) }
            }),
        )
        .route(
            "/api/session/ses_form",
            get({
                let to = to.clone();
                move || async move { Json(json!({"data":{"id":"ses_form","location":{"directory":to}}})) }
            }),
        );
    let http = tokio::spawn(async move { axum::serve(listener, native).await.unwrap() });
    let routes = Arc::new(Routes::default());
    let mut lanes = Arc::new(Lanes::default());
    let sub = app.events.subscribe();
    let push = |lanes: &Arc<Lanes>, event, bytes| enqueue(&app, &routes, lanes, event, bytes);
    assert!(push(
        &lanes,
        json!({
            "type":"form.created","location":{"directory":from},"data":{"form":{"id":"frm_gap","sessionID":"ses_form"}}
        }),
        256
    ));
    let seeded = next_frames(&app, &sub, 1).await;
    assert_eq!(seeded[0]["instanceId"], origin.id.to_string());
    assert_eq!(seeded[0]["event"]["type"], "form.created");

    assert!(push(
        &lanes,
        json!({
            "type":"session.text.started","location":{"directory":child},"data":{"sessionID":"ses_form"}
        }),
        ROUTING_BYTES - 1024
    ));
    timeout(Duration::from_secs(5), entered.notified()).await.expect("delivery must be parked in ownership lookup");
    assert!(!push(
        &lanes,
        json!({
            "type":"session.moved","location":{"directory":from},
            "data":{"sessionID":"ses_form","location":{"directory":to}}
        }),
        2048
    ));
    replace_failed_lanes(&app, &routes, &mut lanes).await;
    let resync = next_frames(&app, &sub, 4).await;
    assert_resync(&resync[..2], &origin);
    assert_resync(&resync[2..], &target);

    assert!(push(&lanes, json!({"type":"form.replied","data":{"id":"frm_gap","sessionID":"ses_form"}}), 128));
    assert!(push(
        &lanes,
        json!({"type":"session.text.delta","data":{"sessionID":"ses_form","delta":"after the move"}}),
        128
    ));
    assert!(push(
        &lanes,
        json!({
            "type":"session.text.ended","location":{"directory":from},"data":{"sessionID":"ses_form"}
        }),
        256
    ));
    release.cancel();

    let mut delivered = Vec::new();
    while delivered.len() < 3 {
        delivered.extend(next_frames(&app, &sub, 1).await.into_iter().filter(|f| f["type"] == "instance.event"));
    }
    let kinds = |workspace: &crate::Workspace| {
        let id = workspace.id.to_string();
        delivered
            .iter()
            .filter(|f| f["instanceId"] == id)
            .map(|f| f["event"]["type"].as_str().unwrap())
            .collect::<Vec<_>>()
    };
    assert_eq!(kinds(&origin), ["session.text.ended"]);
    assert_eq!(kinds(&target), ["form.replied", "session.text.delta"]);
    assert_eq!(
        crate::worktrees::event_ownership(&app, &origin, &app.native.endpoint().unwrap(), child.to_str().unwrap())
            .await,
        crate::worktrees::EventOwnership::Owned,
        "the parked delivery would have been owned without the fence"
    );
    assert!(!lanes.failed.is_cancelled());
    http.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn fanout_refusal_during_move_clears_cached_form_for_every_workspace() {
    let _serial = crate::git::test_git_serial().await;
    let dir = crate::shared::test_dir("bridge-fanout-gap");
    let from = dir.join("from");
    let to = dir.join("to");
    std::fs::create_dir(&from).unwrap();
    std::fs::create_dir(&to).unwrap();
    let from = dunce::canonicalize(from).unwrap();
    let to = dunce::canonicalize(to).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (app, origin) = build_bridge_test_app(&dir, &from, listener.local_addr().unwrap());
    let target = crate::Workspace {
        id: uuid::Uuid::new_v4(),
        path: to.clone(),
        location: json!({"directory":to}),
        ..origin.clone()
    };
    app.inner.lock().unwrap().workspaces.push(target.clone());
    let entered = Arc::new(Notify::new());
    let native = Router::new()
        .route(
            "/api/session/ses_busy",
            get({
                let entered = entered.clone();
                move || async move {
                    entered.notify_one();
                    std::future::pending::<StatusCode>().await
                }
            }),
        )
        .route(
            "/api/session/ses_moved",
            get({
                let to = to.clone();
                move || async move { Json(json!({"data":{"id":"ses_moved","location":{"directory":to}}})) }
            }),
        );
    let http = tokio::spawn(async move { axum::serve(listener, native).await.unwrap() });
    let routes = Arc::new(Routes::default());
    let mut lanes = Arc::new(Lanes::default());
    let sub = app.events.subscribe();
    let form = json!({
        "type":"form.created","location":{"directory":from},"data":{"form":{"id":"frm_move","sessionID":"ses_moved"}}
    });
    assert!(routes.location(0, "form.created", Some("ses_moved"), &form).is_some());

    let busy = json!({"type":"session.text.started","data":{"sessionID":"ses_busy"}});
    assert!(enqueue(&app, &routes, &lanes, busy.clone(), 64));
    timeout(Duration::from_secs(5), entered.notified()).await.unwrap();
    for _ in 1..ROUTING_JOBS - 2 {
        assert!(enqueue(&app, &routes, &lanes, busy.clone(), 64));
    }

    // The move is admitted at ingress. Only the first fanout job fits.
    assert!(enqueue(
        &app,
        &routes,
        &lanes,
        json!({
            "type":"session.moved","location":{"directory":from},
            "data":{"sessionID":"ses_moved","location":{"directory":to}}
        }),
        256
    ));
    replace_failed_lanes(&app, &routes, &mut lanes).await;
    let frames = next_frames(&app, &sub, 4).await;
    assert_resync(&frames[..2], &origin);
    assert_resync(&frames[2..], &target);

    assert!(enqueue(
        &app,
        &routes,
        &lanes,
        json!({"type":"form.replied","data":{"id":"frm_move","sessionID":"ses_moved"}}),
        128
    ));
    assert!(enqueue(
        &app,
        &routes,
        &lanes,
        json!({"type":"session.text.delta","data":{"sessionID":"ses_moved","delta":"after the move"}}),
        128
    ));
    let mut delivered = Vec::new();
    while delivered.len() < 2 {
        delivered.extend(next_frames(&app, &sub, 1).await.into_iter().filter(|f| f["type"] == "instance.event"));
    }
    assert!(delivered.iter().all(|f| f["instanceId"] == target.id.to_string()), "{delivered:?}");
    let kinds: Vec<_> = delivered.iter().map(|f| f["event"]["type"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["form.replied", "session.text.delta"]);
    http.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn in_flight_delivery_timeout_resyncs_and_releases_the_lane() {
    let _serial = crate::git::test_git_serial().await;
    let dir = dunce::canonicalize(crate::shared::test_dir("bridge-in-flight-delivery")).unwrap();
    let child = dir.join("child");
    std::fs::create_dir(&child).unwrap();
    assert!(std::process::Command::new("git").args(["init", "-q"]).current_dir(&dir).status().unwrap().success());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (app, workspace) = build_bridge_test_app(&dir, &dir, listener.local_addr().unwrap());
    let entered = Arc::new(Notify::new());
    let native = Router::new().route(
        "/api/location",
        get({
            let entered = entered.clone();
            move || async move {
                entered.notify_one();
                std::future::pending::<StatusCode>().await
            }
        }),
    );
    let http = tokio::spawn(async move { axum::serve(listener, native).await.unwrap() });
    let routes = Arc::new(Routes::default());
    let mut lanes = Arc::new(Lanes::default());
    let sub = app.events.subscribe();
    let received_at = Instant::now() - (ROUTING_TIMEOUT - Duration::from_secs(5));
    assert!(lanes.enqueue_job(
        &app,
        &routes,
        format!("deliver:{}:session:ses_slow", workspace.id),
        Job {
            received_at,
            lease: Arc::new(BytesLease { lanes: Arc::downgrade(&lanes), bytes: 0 }),
            work: JobWork::Deliver {
                workspace: workspace.clone(),
                event: Arc::new(json!({"type":"session.text.started","data":{"sessionID":"ses_slow"}})),
                endpoint: app.native.endpoint().unwrap(),
                received: (received_at, 1),
                directory: Some(Arc::from(child.to_str().unwrap())),
                foreign_workspace: false,
                session_id: Some(Arc::from("ses_slow")),
                app_generation: 1,
            },
        },
    ));
    timeout(Duration::from_secs(5), entered.notified()).await.expect("ownership must begin before the deadline");
    replace_failed_lanes(&app, &routes, &mut lanes).await;
    assert_resync(&next_frames(&app, &sub, 2).await, &workspace);
    assert!(enqueue(
        &app,
        &routes,
        &lanes,
        json!({
            "type":"session.text.ended","location":{"directory":dir},"data":{"sessionID":"ses_slow"}
        }),
        128
    ));
    let frames = next_frames(&app, &sub, 1).await;
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0]["event"]["type"], "session.text.ended");
    assert!(!lanes.failed.is_cancelled());
    http.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn expired_delivery_resyncs_all_workspaces_before_resuming() {
    let dir = crate::shared::test_dir("bridge-expired-delivery");
    let (app, affected) = build_bridge_test_app(&dir, &dir, "127.0.0.1:1".parse().unwrap());
    let other = crate::Workspace { id: uuid::Uuid::new_v4(), ..affected.clone() };
    app.inner.lock().unwrap().workspaces.push(other.clone());
    let endpoint = app.native.endpoint().unwrap();
    let routes = Arc::new(Routes::default());
    let mut lanes = Arc::new(Lanes::default());
    let sub = app.events.subscribe();
    let received_at = Instant::now() - ROUTING_TIMEOUT;
    assert!(lanes.enqueue_job(
        &app,
        &routes,
        format!("deliver:{}:global", affected.id),
        Job {
            received_at,
            lease: Arc::new(BytesLease { lanes: Arc::downgrade(&lanes), bytes: 0 }),
            work: JobWork::Deliver {
                workspace: affected.clone(),
                event: Arc::new(json!({"type":"config.updated"})),
                endpoint,
                received: (received_at, 1),
                directory: None,
                foreign_workspace: false,
                session_id: None,
                app_generation: 1,
            },
        },
    ));
    replace_failed_lanes(&app, &routes, &mut lanes).await;
    let frames = next_frames(&app, &sub, 4).await;
    assert_resync(&frames[..2], &affected);
    assert_resync(&frames[2..], &other);
    assert!(enqueue(&app, &routes, &lanes, json!({"type":"config.updated","data":{"after":true}}), 128));
    let frames = next_frames(&app, &sub, 2).await;
    assert_eq!(frames.len(), 2);
    assert!(frames.iter().all(|f| f["event"]["data"]["after"] == true));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn ingress_refusal_cancels_parked_lookup_clears_id_only_form_and_rescans_receipts() {
    let _serial = crate::git::test_git_serial().await;
    timeout(Duration::from_secs(30), async {
        let root = crate::shared::test_dir("bridge-root-overflow");
        let native_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (app, workspace) = build_bridge_test_app(&root, &root, native_listener.local_addr().unwrap());
        let (tx, rx) = mpsc::unbounded_channel::<Value>();
        let upstreams = Arc::new(AtomicUsize::new(0));
        let entered = Arc::new(Notify::new());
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
                    let (entered, root) = (entered.clone(), root.clone());
                    let first_lookup = Arc::new(AtomicBool::new(true));
                    move || async move {
                        if first_lookup.swap(false, Relaxed) {
                            entered.notify_one();
                            std::future::pending().await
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

        tx.send(json!({"type":"form.created","location":{"directory":root},
            "data":{"form":{"id":"frm_gap","sessionID":"ses_form"}}}))
            .unwrap();
        assert_eq!(frames.next().await.unwrap().unwrap()["event"]["type"], "form.created");
        tx.send(json!({"type":"session.text.started","data":{"sessionID":"ses_overflow"}})).unwrap();
        entered.notified().await;
        for seq in 0..ROUTING_JOBS - 2 {
            tx.send(json!({"type":"session.text.ended","location":{"directory":root},
                "data":{"sessionID":"ses_overflow","seq":seq}}))
                .unwrap();
        }
        pending.store(true, Relaxed);
        tx.send(json!({"type":"permission.asked","location":{"directory":root},"data":permission})).unwrap();
        tx.send(json!({"type":"session.moved","location":{"directory":root},
            "data":{"sessionID":"ses_overflow","location":{"directory":root}}}))
            .unwrap();
        // The reply arrives before the client sees the reset. The old lookup never returns.
        tx.send(json!({"type":"form.replied","data":{"id":"frm_gap"}})).unwrap();
        tx.send(json!({"type":"config.updated","data":{}})).unwrap();

        loop {
            let frame = frames.next().await.unwrap().unwrap();
            assert_ne!(frame["type"], "instance.event", "the gap fences the parked job and its queue: {frame}");
            if frame["status"] == "error" {
                assert_eq!(frame["instanceId"], workspace_id);
                assert_eq!(frame["reason"], "event routing failed");
                break;
            }
        }
        let recovered = frames.next().await.unwrap().unwrap();
        assert_eq!(recovered["instanceId"], workspace_id);
        assert_eq!(recovered["status"], "connected");
        let (mut form_resynced, mut stream_continued) = (false, false);
        while !form_resynced || !stream_continued {
            let frame = frames.next().await.unwrap().unwrap();
            if frame["type"] == "instance.event" {
                assert_eq!(frame["event"]["type"], "config.updated", "the old Form reply must not publish: {frame}");
                stream_continued = true;
            } else if frame["status"] == "connected" && frame["instanceId"] == workspace_id {
                form_resynced = true;
            }
        }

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
