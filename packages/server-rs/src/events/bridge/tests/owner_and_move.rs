use std::{
    convert::Infallible,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use axum::{
    Json, Router,
    extract::Request,
    http::StatusCode,
    response::{
        IntoResponse,
        sse::{Event, Sse},
    },
    routing::{any, get},
};
use serde_json::{Value, json};
use tokio::{
    sync::{Notify, mpsc},
    time::timeout,
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::super::{
    bridge_with_routes,
    delivery::{deliver, route},
    lanes::{BytesLease, Lanes},
    routes::{Routes, lane},
};
use super::{build_bridge_test_app, drain_hub};

async fn next_frame(app: &crate::App, sub: &crate::events::Sub, wanted: impl Fn(&Value) -> bool) -> Value {
    loop {
        if let Some(frame) = drain_hub(app, sub).into_iter().find(&wanted) {
            return frame;
        }
        sub.ready.notified().await;
    }
}

#[tokio::test]
async fn closing_workspace_during_location_lookup_and_ownership_resolution_drops_stale_delivery() {
    let _serial = crate::git::test_git_serial().await;

    let dir = crate::shared::test_dir("bridge-c08-close-owner");
    let root_a = dir.join("repo-a");
    let linked_a = dir.join("repo-a-wt");
    let root_b = dir.join("repo-b");
    std::fs::create_dir_all(&root_a).unwrap();
    std::fs::create_dir_all(&root_b).unwrap();
    let git = |p: &std::path::Path, args: &[&str]| {
        let status = std::process::Command::new("git")
            .arg("-C")
            .arg(p)
            .args(args)
            .env("GIT_CONFIG_GLOBAL", if cfg!(windows) { "NUL" } else { "/dev/null" })
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .status()
            .unwrap();
        assert!(status.success(), "{args:?}");
    };
    git(&root_a, &["init", "-q"]);
    git(&root_a, &["config", "user.name", "test"]);
    git(&root_a, &["config", "user.email", "test@example.com"]);
    git(&root_a, &["commit", "--allow-empty", "-q", "-m", "init"]);
    git(&root_a, &["worktree", "add", "--quiet", "--detach", linked_a.to_str().unwrap()]);
    // Includes leave ownership to Git, so the check below waits on the inventory.
    std::fs::write(root_a.join(".git").join("extra"), "").unwrap();
    git(&root_a, &["config", "include.path", "extra"]);
    let root_a = dunce::canonicalize(&root_a).unwrap();
    let linked_a = dunce::canonicalize(&linked_a).unwrap();
    let root_b = dunce::canonicalize(&root_b).unwrap();
    let root_a_str = root_a.to_string_lossy().into_owned();
    let linked_a_str = linked_a.to_string_lossy().into_owned();
    let root_b_str = root_b.to_string_lossy().into_owned();

    let lookup_entered = Arc::new(Notify::new());
    let release_lookup = Arc::new(Notify::new());
    let owner_entered = Arc::new(Notify::new());
    let release_owner = Arc::new(Notify::new());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let http = tokio::spawn({
        let lookup_entered = Arc::clone(&lookup_entered);
        let release_lookup = Arc::clone(&release_lookup);
        let owner_entered = Arc::clone(&owner_entered);
        let release_owner = Arc::clone(&release_owner);
        let root_a_srv = root_a_str.clone();
        let linked_a_srv = linked_a_str.clone();
        async move {
            let router = Router::new().fallback(any(move |req: Request| {
                let lookup_entered = Arc::clone(&lookup_entered);
                let release_lookup = Arc::clone(&release_lookup);
                let owner_entered = Arc::clone(&owner_entered);
                let release_owner = Arc::clone(&release_owner);
                let root_a = root_a_srv.clone();
                let linked_a = linked_a_srv.clone();
                async move {
                    match req.uri().path() {
                        "/api/session/ses_close_lookup" => {
                            lookup_entered.notify_one();
                            release_lookup.notified().await;
                            Json(json!({
                                "data": {"id": "ses_close_lookup", "location": {"directory": root_a}}
                            }))
                            .into_response()
                        }
                        "/api/location" => {
                            owner_entered.notify_one();
                            release_owner.notified().await;
                            Json(json!({
                                "directory": root_a,
                                "project": {"id": "prj_close", "directory": root_a, "canonical": root_a}
                            }))
                            .into_response()
                        }
                        "/api/worktree" => {
                            Json(json!([{"directory": root_a}, {"directory": linked_a}])).into_response()
                        }
                        _ => StatusCode::NOT_FOUND.into_response(),
                    }
                }
            }));
            let _ = axum::serve(listener, router).await;
        }
    });

    let (app, ws_a) = build_bridge_test_app(&dir, &root_a, addr);
    let ws_b = crate::Workspace {
        id: Uuid::new_v4(),
        path: root_b.clone(),
        location: json!({"directory": root_b}),
        ..ws_a.clone()
    };
    app.inner.lock().unwrap().workspaces.push(ws_b.clone());
    let app_gen = app.inner.lock().unwrap().generation;
    let endpoint = app.native.endpoint().unwrap();
    let routes = Arc::new(Routes::default());
    let lanes = Arc::new(Lanes::default());
    let generation = routes.reset_locations();
    let sub = app.events.subscribe();

    // Part A: close ws_a while session-location lookup is blocked.
    let route_task = tokio::spawn({
        let app = Arc::clone(&app);
        let routes = Arc::clone(&routes);
        let lanes = Arc::clone(&lanes);
        let endpoint = Arc::clone(&endpoint);
        async move {
            let lease = Arc::new(BytesLease { lanes: Arc::downgrade(&lanes), bytes: 0 });
            route(
                &app,
                &routes,
                &lanes,
                "session:ses_close_lookup".into(),
                Arc::new(json!({
                    "type": "permission.asked",
                    "data": {"id": "perm_closed", "sessionID": "ses_close_lookup"}
                })),
                endpoint,
                (Instant::now(), 1),
                generation,
                app_gen,
                lease,
            )
            .await;
        }
    });
    timeout(Duration::from_secs(5), lookup_entered.notified()).await.unwrap();
    {
        let mut store = app.inner.lock().unwrap();
        let idx = store.workspaces.iter().position(|w| w.id == ws_a.id).unwrap();
        app.remove(&mut store, idx, false);
    }
    let _ = drain_hub(&app, &sub);
    release_lookup.notify_waiters();
    route_task.await.unwrap();
    assert!(!routes.held.lock().unwrap().has("ses_close_lookup", ws_a.id));
    assert!(
        drain_hub(&app, &sub).iter().all(|f| f["instanceId"] != ws_a.id.to_string()),
        "closed workspace must never receive late events or resyncs"
    );

    // Legitimate interruption for open ws_b still delivers cleanly.
    let lease_b = Arc::new(BytesLease { lanes: Arc::downgrade(&lanes), bytes: 0 });
    route(
        &app,
        &routes,
        &lanes,
        "session:ses_open_b".into(),
        Arc::new(json!({
            "type": "permission.asked",
            "location": {"directory": root_b_str},
            "data": {"id": "perm_open_b", "sessionID": "ses_open_b"}
        })),
        Arc::clone(&endpoint),
        (Instant::now(), 2),
        generation,
        app_gen,
        lease_b,
    )
    .await;
    let delivered_b = timeout(
        Duration::from_secs(5),
        next_frame(&app, &sub, |f| f["type"] == "instance.event" && f["event"]["data"]["id"] == "perm_open_b"),
    )
    .await
    .unwrap();
    assert_eq!(delivered_b["instanceId"], ws_b.id.to_string());

    // Part B: reopen a workspace on root_a and close it while worktree ownership check is blocked.
    let ws_a2 = crate::Workspace { id: Uuid::new_v4(), ..ws_a.clone() };
    app.inner.lock().unwrap().workspaces.push(ws_a2.clone());
    let deliver_task = tokio::spawn({
        let app = Arc::clone(&app);
        let routes = Arc::clone(&routes);
        let ws = ws_a2.clone();
        let endpoint = Arc::clone(&endpoint);
        let linked = linked_a_str.clone();
        async move {
            deliver(
                &app,
                &routes,
                ws,
                Arc::new(json!({
                    "type": "permission.asked",
                    "location": {"directory": linked},
                    "data": {"id": "perm_mid_owner", "sessionID": "ses_mid_owner"}
                })),
                endpoint,
                (Instant::now(), 3),
                Some(Arc::from(linked)),
                false,
                Some(Arc::from("ses_mid_owner")),
                app_gen,
            )
            .await;
        }
    });
    timeout(Duration::from_secs(5), owner_entered.notified()).await.unwrap();
    {
        let mut store = app.inner.lock().unwrap();
        let idx = store.workspaces.iter().position(|w| w.id == ws_a2.id).unwrap();
        app.remove(&mut store, idx, false);
    }
    let _ = drain_hub(&app, &sub);
    release_owner.notify_waiters();
    deliver_task.await.unwrap();
    assert!(!routes.held.lock().unwrap().has("ses_mid_owner", ws_a2.id));
    assert!(
        drain_hub(&app, &sub).iter().all(|f| f["instanceId"] != ws_a2.id.to_string()),
        "workspace closed mid-ownership resolution must not receive late events or resyncs"
    );

    let _ = routes.reset_locations();
    lanes.failed.cancel();
    http.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn moving_session_evicts_cached_form_location_and_routes_settlement_to_new_owner_only() {
    let dir = crate::shared::test_dir("bridge-c08-move-form");
    let root_a = dir.join("repo-a");
    let root_b = dir.join("repo-b");
    std::fs::create_dir_all(&root_a).unwrap();
    std::fs::create_dir_all(&root_b).unwrap();
    let root_a = dunce::canonicalize(&root_a).unwrap();
    let root_b = dunce::canonicalize(&root_b).unwrap();
    let root_a_str = root_a.to_string_lossy().into_owned();
    let root_b_str = root_b.to_string_lossy().into_owned();

    let current_dir = Arc::new(Mutex::new(root_a_str.clone()));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let http = tokio::spawn({
        let current_dir = Arc::clone(&current_dir);
        async move {
            let router = Router::new().fallback(any(move |req: Request| {
                let current_dir = Arc::clone(&current_dir);
                async move {
                    if req.uri().path() == "/api/session/ses_move" {
                        let dir = current_dir.lock().unwrap().clone();
                        return Json(json!({
                            "data": {"id": "ses_move", "location": {"directory": dir}}
                        }))
                        .into_response();
                    }
                    StatusCode::NOT_FOUND.into_response()
                }
            }));
            let _ = axum::serve(listener, router).await;
        }
    });

    let (app, ws_a) = build_bridge_test_app(&dir, &root_a, addr);
    let ws_b = crate::Workspace {
        id: Uuid::new_v4(),
        path: root_b.clone(),
        location: json!({"directory": root_b}),
        ..ws_a.clone()
    };
    app.inner.lock().unwrap().workspaces.push(ws_b.clone());
    let app_gen = app.inner.lock().unwrap().generation;
    let endpoint = app.native.endpoint().unwrap();
    let routes = Arc::new(Routes::default());
    let lanes = Arc::new(Lanes::default());
    let generation = routes.reset_locations();
    let sub = app.events.subscribe();

    let send = |event: Value, seq: i64| {
        let app = Arc::clone(&app);
        let routes = Arc::clone(&routes);
        let lanes = Arc::clone(&lanes);
        let endpoint = Arc::clone(&endpoint);
        async move {
            let key = lane(&event);
            let lease = Arc::new(BytesLease { lanes: Arc::downgrade(&lanes), bytes: 0 });
            route(
                &app,
                &routes,
                &lanes,
                key,
                Arc::new(event),
                endpoint,
                (Instant::now(), seq),
                generation,
                app_gen,
                lease,
            )
            .await;
        }
    };

    // 1. Form created on ws_a caches both session and form locations at root_a.
    send(
        json!({
            "type": "form.created",
            "location": {"directory": root_a_str},
            "data": {"form": {"id": "frm_move", "sessionID": "ses_move"}}
        }),
        1,
    )
    .await;
    let created = timeout(
        Duration::from_secs(5),
        next_frame(&app, &sub, |f| f["type"] == "instance.event" && f["event"]["type"] == "form.created"),
    )
    .await
    .unwrap();
    assert_eq!(created["instanceId"], ws_a.id.to_string());

    // 2. Move ses_move from root_a to root_b.
    *current_dir.lock().unwrap() = root_b_str.clone();
    send(
        json!({
            "type": "session.moved",
            "location": {"directory": root_a_str},
            "data": {"sessionID": "ses_move", "location": {"directory": root_b_str}}
        }),
        2,
    )
    .await;
    let mut moved_to = Vec::new();
    timeout(Duration::from_secs(5), async {
        while moved_to.len() < 2 {
            for frame in drain_hub(&app, &sub) {
                if frame["type"] == "instance.event" && frame["event"]["type"] == "session.moved" {
                    moved_to.push(frame["instanceId"].as_str().unwrap().to_owned());
                }
            }
            if moved_to.len() < 2 {
                sub.ready.notified().await;
            }
        }
    })
    .await
    .unwrap();
    assert!(moved_to.contains(&ws_a.id.to_string()));
    assert!(moved_to.contains(&ws_b.id.to_string()));
    assert!(!routes.held.lock().unwrap().has("ses_move", ws_a.id));
    assert!(routes.held.lock().unwrap().has("ses_move", ws_b.id));

    // 3. Locationless form.replied with sessionID must resolve root_b (not stale cached root_a).
    send(json!({"type": "form.replied", "data": {"id": "frm_move", "sessionID": "ses_move"}}), 3).await;
    let replied = timeout(
        Duration::from_secs(5),
        next_frame(&app, &sub, |f| f["type"] == "instance.event" && f["event"]["type"] == "form.replied"),
    )
    .await
    .unwrap();
    assert_eq!(replied["instanceId"], ws_b.id.to_string());
    assert!(drain_hub(&app, &sub).iter().all(|f| f["instanceId"] != ws_a.id.to_string()));

    // 4. Form created at root_b, then session moves back to root_a; locationless ID-only
    //    form.replied must NOT route silently to stale root_b — it pulses routing resync.
    send(
        json!({
            "type": "form.created",
            "location": {"directory": root_b_str},
            "data": {"form": {"id": "frm_anon", "sessionID": "ses_move"}}
        }),
        4,
    )
    .await;
    timeout(
        Duration::from_secs(5),
        next_frame(&app, &sub, |f| f["type"] == "instance.event" && f["event"]["data"]["form"]["id"] == "frm_anon"),
    )
    .await
    .unwrap();
    *current_dir.lock().unwrap() = root_a_str.clone();
    send(
        json!({
            "type": "session.moved",
            "location": {"directory": root_b_str},
            "data": {"sessionID": "ses_move", "location": {"directory": root_a_str}}
        }),
        5,
    )
    .await;
    timeout(Duration::from_secs(5), async {
        let mut count = 0usize;
        while count < 2 {
            for frame in drain_hub(&app, &sub) {
                if frame["type"] == "instance.event" && frame["event"]["type"] == "session.moved" {
                    count += 1;
                }
            }
            if count < 2 {
                sub.ready.notified().await;
            }
        }
    })
    .await
    .unwrap();
    let _ = drain_hub(&app, &sub);
    send(json!({"type": "form.replied", "data": {"id": "frm_anon"}}), 6).await;
    let resync_frames = drain_hub(&app, &sub);
    assert!(
        resync_frames.iter().any(|f| f["type"] == "instance.eventStatus"
            && f["instanceId"] == ws_a.id.to_string()
            && f["reason"] == "event routing failed"),
        "evicted form without sessionID must pulse resync for new owner: {resync_frames:?}"
    );
    assert!(
        resync_frames.iter().all(|f| f["type"] != "instance.event"),
        "evicted form must not silently deliver to stale pre-move owner: {resync_frames:?}"
    );

    let _ = routes.reset_locations();
    lanes.failed.cancel();
    http.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn daemon_replacement_clears_held_recipients_and_retires_in_flight_delivery() {
    let dir = crate::shared::test_dir("bridge-c08-daemon-replace");
    let root = dir.join("repo");
    let foreign = dir.join("foreign");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&foreign).unwrap();
    let root = dunce::canonicalize(&root).unwrap();
    let foreign = dunce::canonicalize(&foreign).unwrap();
    let root_str = root.to_string_lossy().into_owned();
    let foreign_str = foreign.to_string_lossy().into_owned();

    let (tx1, rx1) = mpsc::unbounded_channel::<String>();
    let rx1 = Arc::new(Mutex::new(Some(rx1)));
    let listener1 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr1 = listener1.local_addr().unwrap();
    let http1 = tokio::spawn(async move {
        let router = Router::new().route(
            "/api/event",
            get(move || async move {
                let rx = rx1.lock().unwrap().take();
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
        );
        let _ = axum::serve(listener1, router).await;
    });

    let (tx2, rx2) = mpsc::unbounded_channel::<String>();
    let rx2 = Arc::new(Mutex::new(Some(rx2)));
    let listener2 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr2 = listener2.local_addr().unwrap();
    let http2 = tokio::spawn(async move {
        let router = Router::new().route(
            "/api/event",
            get(move || async move {
                let rx = rx2.lock().unwrap().take();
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
        );
        let _ = axum::serve(listener2, router).await;
    });

    let (app, ws) = build_bridge_test_app(&dir, &root, addr1);
    let sub = app.events.subscribe();
    let routes = Arc::new(Routes::default());
    let shutdown = CancellationToken::new();
    let bridge = tokio::spawn(bridge_with_routes(app.clone(), shutdown.clone(), Arc::clone(&routes)));

    // 1. Daemon 1 connects and delivers an interruption -> routes.held records (ses_same, ws.id).
    let first_connected =
        timeout(Duration::from_secs(5), next_frame(&app, &sub, |f| f["event"]["type"] == "server.connected"))
            .await
            .unwrap();
    let first_daemon = first_connected["event"]["data"]["daemon"].as_str().unwrap().to_owned();
    let first_endpoint = app.native.endpoint().unwrap();
    let first_gen = app.inner.lock().unwrap().generation;

    tx1.send(
        json!({
            "type": "permission.asked",
            "location": {"directory": root_str},
            "data": {"id": "perm_d1", "sessionID": "ses_same"}
        })
        .to_string(),
    )
    .unwrap();
    timeout(
        Duration::from_secs(5),
        next_frame(&app, &sub, |f| f["type"] == "instance.event" && f["event"]["data"]["id"] == "perm_d1"),
    )
    .await
    .unwrap();
    assert!(routes.held.lock().unwrap().has("ses_same", ws.id));

    // 2. Replace the shared daemon with Daemon 2 exposing the same workspace path.
    app.native.replace_test_endpoint(addr2);
    // A late delivery carrying Daemon 1's retired endpoint must never publish or mutate held,
    // even if called before status transitions.
    deliver(
        &app,
        &routes,
        ws.clone(),
        Arc::new(json!({
            "type": "permission.asked",
            "location": {"directory": root_str},
            "data": {"id": "perm_stale_d1", "sessionID": "ses_stale_d1"}
        })),
        Arc::clone(&first_endpoint),
        (Instant::now(), 10),
        Some(Arc::from(root_str.clone())),
        false,
        Some(Arc::from("ses_stale_d1")),
        first_gen,
    )
    .await;
    assert!(!routes.held.lock().unwrap().has("ses_stale_d1", ws.id));

    // Wait for Daemon 2's server.connected (new daemon token).
    let second_connected = timeout(
        Duration::from_secs(10),
        next_frame(&app, &sub, |f| {
            f["event"]["type"] == "server.connected" && f["event"]["data"]["daemon"] != first_daemon
        }),
    )
    .await
    .unwrap();
    assert_ne!(second_connected["event"]["data"]["daemon"], first_daemon);
    assert!(
        !routes.held.lock().unwrap().has("ses_same", ws.id),
        "switching to a different daemon must clear previous daemon's held session recipients"
    );

    // 3. On Daemon 2, an event for ses_same in a foreign directory followed by an own event
    //    must NOT pulse a stale routing resync for ws.
    let _ = drain_hub(&app, &sub);
    tx2.send(
        json!({
            "type": "permission.asked",
            "location": {"directory": foreign_str},
            "data": {"id": "perm_foreign_d2", "sessionID": "ses_same"}
        })
        .to_string(),
    )
    .unwrap();
    tx2.send(
        json!({
            "type": "permission.asked",
            "location": {"directory": root_str},
            "data": {"id": "perm_own_d2", "sessionID": "ses_new_d2"}
        })
        .to_string(),
    )
    .unwrap();
    let mut saw_own = false;
    timeout(Duration::from_secs(5), async {
        while !saw_own {
            for frame in drain_hub(&app, &sub) {
                assert_ne!(
                    frame["reason"], "event routing failed",
                    "stale held recipient from Daemon 1 must not trigger resync on Daemon 2: {frame:?}"
                );
                assert_ne!(frame["event"]["data"]["id"], "perm_stale_d1");
                assert_ne!(frame["event"]["data"]["id"], "perm_foreign_d2");
                if frame["event"]["data"]["id"] == "perm_own_d2" {
                    saw_own = true;
                }
            }
            if !saw_own {
                sub.ready.notified().await;
            }
        }
    })
    .await
    .unwrap();

    shutdown.cancel();
    bridge.await.unwrap();
    http1.abort();
    http2.abort();
    let _ = std::fs::remove_dir_all(&dir);
}
