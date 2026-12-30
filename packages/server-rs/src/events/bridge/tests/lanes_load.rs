use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};

use axum::{Json, Router, extract::Request, http::StatusCode, response::IntoResponse, routing::any};
use serde_json::{Value, json};
use tokio::{sync::Notify, time::timeout};
use uuid::Uuid;

use super::super::{
    delivery::route,
    lanes::{BytesLease, Lanes},
    routes::{Routes, lane},
};
use super::{build_bridge_test_app, drain_hub};

async fn collect_until(app: &crate::App, sub: &crate::events::Sub, mut on_frame: impl FnMut(Value) -> bool) {
    loop {
        for frame in drain_hub(app, sub) {
            if on_frame(frame) {
                return;
            }
        }
        sub.ready.notified().await;
    }
}

#[tokio::test]
async fn single_workspace_concurrent_load_delivers_inline_with_zero_loss_and_preserves_unique_actions() {
    let dir = crate::shared::test_dir("bridge-b07-inline-load");
    let ws_root = dir.join("project");
    std::fs::create_dir_all(&ws_root).unwrap();
    let ws_root = dunce::canonicalize(&ws_root).unwrap();
    let root_str = ws_root.to_string_lossy().into_owned();

    let (app, ws) = build_bridge_test_app(&dir, &ws_root, "127.0.0.1:1".parse().unwrap());
    let app_gen = app.inner.lock().unwrap().generation;
    let endpoint = app.native.endpoint().unwrap();
    let routes = Arc::new(Routes::default());
    let lanes = Arc::new(Lanes::default());
    let generation = routes.reset_locations();
    let sub = app.events.subscribe();

    const SESSIONS: usize = 16;
    const DELTAS_PER_SESSION: usize = 16;

    // Seed located start event, 16 locationless deltas, one unique permission.asked,
    // text.ended, and execution.succeeded per session (16 * 20 = 320 events).
    for s in 0..SESSIONS {
        let sid = format!("ses_load_{s:02}");
        let start = json!({
            "type": "session.text.started",
            "location": {"directory": root_str},
            "data": {"sessionID": sid, "assistantMessageID": "msg_1", "ordinal": 0}
        });
        let raw: Arc<str> = Arc::from(start.to_string());
        assert!(lanes.enqueue_root_with_raw(
            &app,
            &routes,
            lane(&start),
            raw.len(),
            start,
            Some(raw),
            Arc::clone(&endpoint),
            (Instant::now(), (s as i64) * 100),
            generation,
            app_gen,
        ));
    }

    for step in 0..DELTAS_PER_SESSION {
        for s in 0..SESSIONS {
            let sid = format!("ses_load_{s:02}");
            let delta = json!({
                "type": "session.text.delta",
                "data": {
                    "sessionID": sid,
                    "assistantMessageID": "msg_1",
                    "ordinal": 0,
                    "delta": format!("[{s:02}:{step:02}]")
                }
            });
            let raw: Arc<str> = Arc::from(delta.to_string());
            assert!(lanes.enqueue_root_with_raw(
                &app,
                &routes,
                lane(&delta),
                raw.len(),
                delta,
                Some(raw),
                Arc::clone(&endpoint),
                (Instant::now(), (step as i64) * 100 + s as i64),
                generation,
                app_gen,
            ));
        }
    }

    for s in 0..SESSIONS {
        let sid = format!("ses_load_{s:02}");
        let unique_events = [
            json!({
                "type": "permission.asked",
                "data": {"id": format!("perm_{s:02}"), "sessionID": sid}
            }),
            json!({
                "type": "session.text.ended",
                "data": {"sessionID": sid, "assistantMessageID": "msg_1", "ordinal": 0}
            }),
            json!({
                "type": "session.execution.succeeded",
                "data": {"sessionID": sid}
            }),
        ];
        for (offset, ev) in unique_events.into_iter().enumerate() {
            let raw: Arc<str> = Arc::from(ev.to_string());
            assert!(lanes.enqueue_root_with_raw(
                &app,
                &routes,
                lane(&ev),
                raw.len(),
                ev,
                Some(raw),
                Arc::clone(&endpoint),
                (Instant::now(), 10_000 + (s as i64) * 10 + offset as i64),
                generation,
                app_gen,
            ));
        }
    }

    let mut deltas: HashMap<String, String> = HashMap::new();
    let mut permissions: HashMap<String, String> = HashMap::new();
    let mut text_ended = 0usize;
    let mut succeeded = 0usize;
    let mut max_deliver_lanes = lanes.active_deliver_lanes();

    timeout(Duration::from_secs(10), async {
        collect_until(&app, &sub, |frame| {
            max_deliver_lanes = max_deliver_lanes.max(lanes.active_deliver_lanes());
            if frame["type"] != "instance.event" || frame["instanceId"] != ws.id.to_string() {
                return false;
            }
            let ev = &frame["event"];
            let kind = ev["type"].as_str().unwrap_or_default();
            let sid = ev["data"]["sessionID"].as_str().unwrap_or_default().to_owned();
            match kind {
                "session.text.delta" => {
                    deltas.entry(sid).or_default().push_str(ev["data"]["delta"].as_str().unwrap());
                }
                "permission.asked" => {
                    permissions.insert(sid, ev["data"]["id"].as_str().unwrap().to_owned());
                }
                "session.text.ended" => text_ended += 1,
                "session.execution.succeeded" => succeeded += 1,
                _ => {}
            }
            succeeded == SESSIONS
        })
        .await;
    })
    .await
    .expect("all 16 concurrent sessions must drain without loss");

    assert_eq!(max_deliver_lanes, 0, "single-workspace load must deliver inline without spawning deliver lanes");
    assert_eq!(lanes.active_deliver_lanes(), 0);
    assert_eq!(text_ended, SESSIONS);
    assert_eq!(succeeded, SESSIONS);
    assert_eq!(permissions.len(), SESSIONS);
    for s in 0..SESSIONS {
        let sid = format!("ses_load_{s:02}");
        let expected: String = (0..DELTAS_PER_SESSION).map(|step| format!("[{s:02}:{step:02}]")).collect();
        assert_eq!(deltas.get(&sid).map(String::as_str), Some(expected.as_str()), "missing/reordered deltas for {sid}");
        assert_eq!(permissions.get(&sid).map(String::as_str), Some(format!("perm_{s:02}").as_str()));
        assert!(routes.held.lock().unwrap().has(&sid, ws.id));
    }

    lanes.failed.cancel();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn transition_from_multi_to_single_workspace_preserves_strict_fifo_behind_active_deliver_lane() {
    let _serial = crate::git::test_git_serial().await;

    let dir = crate::shared::test_dir("bridge-b07-fifo-transition");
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

    let owner_entered = Arc::new(Notify::new());
    let release_owner = Arc::new(Notify::new());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let http = tokio::spawn({
        let owner_entered = Arc::clone(&owner_entered);
        let release_owner = Arc::clone(&release_owner);
        let root_a_srv = root_a_str.clone();
        let linked_a_srv = linked_a_str.clone();
        async move {
            let router = Router::new().fallback(any(move |req: Request| {
                let owner_entered = Arc::clone(&owner_entered);
                let release_owner = Arc::clone(&release_owner);
                let root_a = root_a_srv.clone();
                let linked_a = linked_a_srv.clone();
                async move {
                    match req.uri().path() {
                        "/api/location" => {
                            owner_entered.notify_one();
                            release_owner.notified().await;
                            Json(json!({
                                "directory": root_a,
                                "project": {"id": "prj_fifo", "directory": root_a, "canonical": root_a}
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

    // 1. With two workspaces open, E1 fans out onto `deliver:<ws_a>:session:ses_fifo` and blocks
    //    inside linked-worktree ownership verification.
    let e1 = json!({
        "type": "session.text.delta",
        "location": {"directory": linked_a_str},
        "data": {"sessionID": "ses_fifo", "assistantMessageID": "msg_1", "ordinal": 0, "delta": "first"}
    });
    let lease1 = Arc::new(BytesLease { lanes: Arc::downgrade(&lanes), bytes: 0 });
    route(
        &app,
        &routes,
        &lanes,
        lane(&e1),
        Arc::new(e1),
        Arc::clone(&endpoint),
        (Instant::now(), 1),
        generation,
        app_gen,
        lease1,
    )
    .await;
    timeout(Duration::from_secs(5), owner_entered.notified()).await.unwrap();
    assert!(lanes.active_deliver_lanes() >= 1, "multi-workspace fan-out must hold an active deliver lane");

    // 2. Close ws_b so only ws_a remains open while E1 is still blocked on its deliver lane.
    {
        let mut store = app.inner.lock().unwrap();
        let idx = store.workspaces.iter().position(|w| w.id == ws_b.id).unwrap();
        app.remove(&mut store, idx, false);
    }
    let _ = drain_hub(&app, &sub);

    // 3. Route E2 and E3 (on root_a, which resolves immediately without hitting `/api/location`).
    //    Because `deliver:<ws_a>:session:ses_fifo` is still active, E2 and E3 must enqueue behind
    //    E1 instead of running inline and overtaking E1.
    for (seq, ev) in [
        (
            2,
            json!({
                "type": "session.text.delta",
                "location": {"directory": root_a_str},
                "data": {"sessionID": "ses_fifo", "assistantMessageID": "msg_1", "ordinal": 1, "delta": "second"}
            }),
        ),
        (
            3,
            json!({
                "type": "session.text.ended",
                "location": {"directory": root_a_str},
                "data": {"sessionID": "ses_fifo", "assistantMessageID": "msg_1", "ordinal": 0}
            }),
        ),
    ] {
        let lease = Arc::new(BytesLease { lanes: Arc::downgrade(&lanes), bytes: 0 });
        route(
            &app,
            &routes,
            &lanes,
            lane(&ev),
            Arc::new(ev),
            Arc::clone(&endpoint),
            (Instant::now(), seq),
            generation,
            app_gen,
            lease,
        )
        .await;
    }

    assert!(
        drain_hub(&app, &sub).iter().all(|f| f["type"] != "instance.event"),
        "E2/E3 must not overtake blocked E1 on the same session lane"
    );

    // 4. Release E1 and verify strict E1 -> E2 -> E3 FIFO delivery order.
    release_owner.notify_waiters();
    let mut order: Vec<String> = Vec::new();
    timeout(Duration::from_secs(5), async {
        collect_until(&app, &sub, |frame| {
            if frame["type"] == "instance.event" && frame["instanceId"] == ws_a.id.to_string() {
                let ev = &frame["event"];
                match ev["type"].as_str() {
                    Some("session.text.delta") => order.push(ev["data"]["delta"].as_str().unwrap().to_owned()),
                    Some("session.text.ended") => {
                        order.push("ended".to_owned());
                        return true;
                    }
                    _ => {}
                }
            }
            false
        })
        .await;
    })
    .await
    .expect("E1, E2, E3 must all deliver after release");
    assert_eq!(order, ["first", "second", "ended"]);

    // 5. Once the deliver lane drains to zero, a subsequent single-workspace event runs inline
    //    without creating any new deliver lane.
    timeout(Duration::from_secs(5), async {
        while lanes.active_deliver_lanes() != 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("deliver lanes must settle to zero once drained");

    let e4 = json!({
        "type": "session.text.delta",
        "location": {"directory": root_a_str},
        "data": {"sessionID": "ses_fifo", "assistantMessageID": "msg_2", "ordinal": 0, "delta": "inline"}
    });
    let lease4 = Arc::new(BytesLease { lanes: Arc::downgrade(&lanes), bytes: 0 });
    route(
        &app,
        &routes,
        &lanes,
        lane(&e4),
        Arc::new(e4),
        Arc::clone(&endpoint),
        (Instant::now(), 4),
        generation,
        app_gen,
        lease4,
    )
    .await;
    assert_eq!(lanes.active_deliver_lanes(), 0, "post-drain single-workspace event must execute inline");
    let frames = drain_hub(&app, &sub);
    assert!(
        frames.iter().any(|f| f["event"]["data"]["delta"] == "inline"),
        "inline event must be delivered before route() returns: {frames:?}"
    );

    let _ = routes.reset_locations();
    lanes.failed.cancel();
    http.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn snapshot_workspaces_reuses_arc_until_inventory_changes() {
    let test_workspace = |path: &str| crate::Workspace {
        id: Uuid::new_v4(),
        request_id: None,
        path: std::path::PathBuf::from(path),
        name: None,
        status: "ready",
        proxy_path: "/ws".into(),
        binary_id: std::path::PathBuf::from("opencode"),
        binary_label: "opencode".into(),
        created_at: "2026-12-30T01:00:00Z".into(),
        updated_at: "2026-12-30T01:00:00Z".into(),
        location: json!({ "directory": path }),
        temporary: None,
    };

    let lanes = Lanes::default();
    let e1 = lanes.snapshot_workspaces(&[]);
    let e2 = lanes.snapshot_workspaces(&[]);
    assert!(e1.is_empty());
    assert!(Arc::ptr_eq(&e1, &e2));

    let mut ws_a = test_workspace("C:/proj/a");
    let ws_b = test_workspace("C:/proj/b");
    let s1 = lanes.snapshot_workspaces(std::slice::from_ref(&ws_a));
    let s2 = lanes.snapshot_workspaces(std::slice::from_ref(&ws_a));
    assert!(Arc::ptr_eq(&s1, &s2));
    assert!(Arc::ptr_eq(&s1[0], &s2[0]));

    // Constant-length (1 -> 1) in-place mutation must invalidate via PartialEq.
    ws_a.updated_at = "2026-12-30T01:20:00Z".into();
    let s3 = lanes.snapshot_workspaces(std::slice::from_ref(&ws_a));
    assert!(!Arc::ptr_eq(&s2, &s3));
    assert_eq!(s3[0].updated_at, "2026-12-30T01:20:00Z");

    // Growth (1 -> 2) and steady-state reuse.
    let both = [ws_a.clone(), ws_b.clone()];
    let s4 = lanes.snapshot_workspaces(&both);
    let s5 = lanes.snapshot_workspaces(&both);
    assert!(!Arc::ptr_eq(&s3, &s4));
    assert_eq!(s4.len(), 2);
    assert!(Arc::ptr_eq(&s4, &s5));

    // Constant-length (2 -> 2) reordering must also refresh the snapshot.
    let reordered = [ws_b, ws_a.clone()];
    let s6 = lanes.snapshot_workspaces(&reordered);
    assert!(!Arc::ptr_eq(&s5, &s6));
    assert_eq!(s6[0].id, reordered[0].id);
    assert_eq!(s6[1].id, reordered[1].id);

    // Explicit clear drops cached workspaces immediately even while the stream is idle.
    let (w0, w1) = (Arc::downgrade(&s6[0]), Arc::downgrade(&s6[1]));
    drop((s1, s2, s3, s4, s5, s6));
    lanes.clear_workspaces_cache();
    assert!(w0.upgrade().is_none() && w1.upgrade().is_none(), "clear must release cached workspaces immediately");

    // Empty inventory update also drops any previously cached workspace.
    let s7 = lanes.snapshot_workspaces(std::slice::from_ref(&ws_a));
    let weak_a = Arc::downgrade(&s7[0]);
    drop(s7);
    let cleared = lanes.snapshot_workspaces(&[]);
    assert!(cleared.is_empty());
    assert!(weak_a.upgrade().is_none(), "closed workspace must not remain retained in cache");
}
