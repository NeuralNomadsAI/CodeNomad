use std::{
    sync::{Arc, atomic::Ordering::Relaxed},
    time::{Duration, Instant},
};

use serde_json::json;

use super::super::{
    delivery::{deliver, route},
    lanes::{BytesLease, Job, JobWork, LANE_JOBS, Lanes, ROUTING_TIMEOUT},
    routes::{Routes, lane},
    status,
};
use super::{build_bridge_test_app, drain_hub};

#[tokio::test]
async fn session_location_retries_once_on_transient_error_and_resyncs_on_persistent_failure() {
    use axum::{Json, Router, extract::Request, http::StatusCode, response::IntoResponse, routing::any};
    use std::sync::atomic::AtomicUsize;

    #[derive(Clone)]
    struct Stub {
        root: String,
        retry_calls: Arc<AtomicUsize>,
        fail_calls: Arc<AtomicUsize>,
        gone_calls: Arc<AtomicUsize>,
    }

    async fn fake_native(
        axum::extract::State(st): axum::extract::State<Stub>,
        req: Request,
    ) -> axum::response::Response {
        match req.uri().path() {
            "/api/session/ses_retry" => {
                let n = st.retry_calls.fetch_add(1, Relaxed);
                if n == 0 {
                    StatusCode::INTERNAL_SERVER_ERROR.into_response()
                } else {
                    Json(json!({"data": {"id": "ses_retry", "location": {"directory": st.root}}})).into_response()
                }
            }
            "/api/session/ses_fail" => {
                st.fail_calls.fetch_add(1, Relaxed);
                StatusCode::INTERNAL_SERVER_ERROR.into_response()
            }
            "/api/session/ses_gone" => {
                st.gone_calls.fetch_add(1, Relaxed);
                (
                    StatusCode::NOT_FOUND,
                    Json(json!({"_tag": "SessionNotFoundError", "sessionID": "ses_gone", "message": "Session not found"})),
                )
                    .into_response()
            }
            _ => StatusCode::NOT_FOUND.into_response(),
        }
    }

    let dir = crate::shared::test_dir("bridge-m7-session-location");
    let ws_root = dir.join("project");
    std::fs::create_dir_all(&ws_root).unwrap();
    let ws_root = dunce::canonicalize(&ws_root).unwrap();
    let root_str = ws_root.to_string_lossy().into_owned();

    let retry_calls = Arc::new(AtomicUsize::new(0));
    let fail_calls = Arc::new(AtomicUsize::new(0));
    let gone_calls = Arc::new(AtomicUsize::new(0));
    let stub = Stub {
        root: root_str,
        retry_calls: Arc::clone(&retry_calls),
        fail_calls: Arc::clone(&fail_calls),
        gone_calls: Arc::clone(&gone_calls),
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let http = tokio::spawn(async move {
        axum::serve(listener, Router::new().fallback(any(fake_native)).with_state(stub)).await.unwrap()
    });

    let (app, ws) = build_bridge_test_app(&dir, &ws_root, addr);
    let app_gen = app.inner.lock().unwrap().generation;
    let endpoint = app.native.endpoint().unwrap();
    let routes = Arc::new(Routes::default());
    let lanes = Arc::new(Lanes::default());
    let generation = routes.reset_locations();
    let sub = app.events.subscribe();

    // 1. Transient 500 on first lookup succeeds on retry and delivers the event.
    let lease = Arc::new(BytesLease { lanes: Arc::downgrade(&lanes), bytes: 0 });
    route(
        &app,
        &routes,
        &lanes,
        "session:ses_retry".into(),
        Arc::new(json!({"type": "session.text.delta", "data": {"sessionID": "ses_retry", "delta": "ok"}})),
        Arc::clone(&endpoint),
        (Instant::now(), 1),
        generation,
        app_gen,
        lease,
    )
    .await;
    tokio::time::sleep(Duration::from_millis(80)).await;
    assert_eq!(retry_calls.load(Relaxed), 2, "transient failure must retry once");
    let frames = drain_hub(&app, &sub);
    assert!(
        frames.iter().any(|f| f["type"] == "instance.event" && f["event"]["data"]["sessionID"] == "ses_retry"),
        "retried session event must be delivered: {frames:?}"
    );

    // 2. Definite 404 does NOT retry and does NOT pulse resync.
    let lease = Arc::new(BytesLease { lanes: Arc::downgrade(&lanes), bytes: 0 });
    route(
        &app,
        &routes,
        &lanes,
        "session:ses_gone".into(),
        Arc::new(json!({"type": "session.text.delta", "data": {"sessionID": "ses_gone", "delta": "x"}})),
        Arc::clone(&endpoint),
        (Instant::now(), 2),
        generation,
        app_gen,
        lease,
    )
    .await;
    assert_eq!(gone_calls.load(Relaxed), 1, "404 must not retry");
    assert!(drain_hub(&app, &sub).is_empty(), "404 must not pulse resync");

    // A deletion without a known placement still reaches open workspace projections.
    route(
        &app,
        &routes,
        &lanes,
        "session:ses_gone".into(),
        Arc::new(json!({"type": "session.deleted", "data": {"sessionID": "ses_gone"}})),
        Arc::clone(&endpoint),
        (Instant::now(), 3),
        generation,
        app_gen,
        Arc::new(BytesLease { lanes: Arc::downgrade(&lanes), bytes: 0 }),
    )
    .await;
    let frame = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if let Some(frame) = drain_hub(&app, &sub).into_iter().next() {
                return frame;
            }
            sub.ready.notified().await;
        }
    })
    .await
    .expect("an unlocated deletion reaches the subscriber");
    assert_eq!(frame["event"]["type"], "session.deleted");
    assert_eq!(frame["event"]["data"]["sessionID"], "ses_gone");
    assert_eq!(gone_calls.load(Relaxed), 2);
    let generation = routes.reset_locations();

    // 3. Persistent 500 retries once then pulses resync (error -> connected) for the workspace.
    let lease = Arc::new(BytesLease { lanes: Arc::downgrade(&lanes), bytes: 0 });
    route(
        &app,
        &routes,
        &lanes,
        "session:ses_fail".into(),
        Arc::new(json!({"type": "session.text.delta", "data": {"sessionID": "ses_fail", "delta": "x"}})),
        Arc::clone(&endpoint),
        (Instant::now(), 3),
        generation,
        app_gen,
        lease,
    )
    .await;
    assert_eq!(fail_calls.load(Relaxed), 2, "persistent 500 must retry once");
    let resync_frames = drain_hub(&app, &sub);
    assert_eq!(resync_frames.len(), 2, "expected error+connected resync pulse: {resync_frames:?}");
    assert_eq!(resync_frames[0]["type"], "instance.eventStatus");
    assert_eq!(resync_frames[0]["instanceId"], ws.id.to_string());
    assert_eq!(resync_frames[0]["status"], "error");
    assert_eq!(resync_frames[0]["reason"], "event routing failed");
    assert_eq!(resync_frames[1]["type"], "instance.eventStatus");
    assert_eq!(resync_frames[1]["status"], "connected");

    let _ = routes.reset_locations();
    http.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn locationless_move_reaches_the_old_workspace_after_resync() {
    let _serial = crate::git::test_git_serial().await;
    let dir = crate::shared::test_dir("bridge-move-after-resync");
    let source = dir.join("source");
    let dest = dir.join("dest");
    std::fs::create_dir(&source).unwrap();
    std::fs::create_dir(&dest).unwrap();
    let (app, old) = build_bridge_test_app(&dir, &source, "127.0.0.1:1".parse().unwrap());
    let new = crate::Workspace {
        id: uuid::Uuid::new_v4(),
        path: dest.clone(),
        location: json!({"directory": dest}),
        ..old.clone()
    };
    app.inner.lock().unwrap().workspaces.push(new.clone());
    let endpoint = app.native.endpoint().unwrap();
    let routes = Arc::new(Routes::default());
    let lanes = Arc::new(Lanes::default());
    let generation = routes.reset_locations();
    let sub = app.events.subscribe();
    routes.held.lock().unwrap().remember("ses_move", old.id);
    routes.request_routing_resync(&app, old.id, 1);
    assert!(routes.held.lock().unwrap().has("ses_move", old.id));
    drain_hub(&app, &sub);

    route(
        &app,
        &routes,
        &lanes,
        "session:ses_move".into(),
        Arc::new(json!({"type":"session.moved","data":{"sessionID":"ses_move","location":{"directory":dest}}})),
        endpoint,
        (Instant::now(), 1),
        generation,
        1,
        Arc::new(BytesLease { lanes: Arc::downgrade(&lanes), bytes: 0 }),
    )
    .await;
    let got = tokio::time::timeout(Duration::from_secs(8), async {
        let mut got = std::collections::HashSet::new();
        loop {
            for frame in drain_hub(&app, &sub) {
                if frame["event"]["type"] == "session.moved" {
                    got.insert(frame["instanceId"].as_str().unwrap().to_owned());
                }
            }
            if got.len() >= 2 {
                return got;
            }
            sub.ready.notified().await;
        }
    })
    .await
    .expect("both the old and new workspaces receive the move");
    assert_eq!(got, std::collections::HashSet::from([old.id.to_string(), new.id.to_string()]));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn delivery_retries_unavailable_inventory_and_resyncs_when_unreadable_or_previously_held() {
    use axum::{Json, Router, extract::Request, http::StatusCode, response::IntoResponse, routing::any};
    use std::sync::atomic::AtomicUsize;

    let _serial = crate::git::test_git_serial().await;

    #[derive(Clone)]
    struct Stub {
        root: String,
        linked: String,
        mode: Arc<AtomicUsize>, // 0 = fail first /api/location then succeed, 1 = always 500
        loc_calls: Arc<AtomicUsize>,
    }

    async fn fake_native(
        axum::extract::State(st): axum::extract::State<Stub>,
        req: Request,
    ) -> axum::response::Response {
        match req.uri().path() {
            "/api/location" => {
                let n = st.loc_calls.fetch_add(1, Relaxed);
                let m = st.mode.load(Relaxed);
                if m == 1 || (m == 0 && n == 0) {
                    StatusCode::INTERNAL_SERVER_ERROR.into_response()
                } else {
                    Json(json!({
                        "directory": st.root,
                        "project": {"id": "prj_m7", "directory": st.root, "canonical": st.root}
                    }))
                    .into_response()
                }
            }
            "/api/worktree" => Json(json!([{"directory": st.root}, {"directory": st.linked}])).into_response(),
            _ => StatusCode::NOT_FOUND.into_response(),
        }
    }

    let dir = crate::shared::test_dir("bridge-m7-delivery-resync");
    let root_dir = dir.join("main");
    let linked_dir = dir.join("linked");
    let foreign_dir = dir.join("foreign");
    std::fs::create_dir_all(&root_dir).unwrap();
    std::fs::create_dir_all(&foreign_dir).unwrap();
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
    git(&root_dir, &["init", "-q"]);
    git(&root_dir, &["config", "user.name", "test"]);
    git(&root_dir, &["config", "user.email", "test@example.com"]);
    git(&root_dir, &["commit", "--allow-empty", "-q", "-m", "init"]);
    git(&root_dir, &["worktree", "add", "--quiet", "--detach", linked_dir.to_str().unwrap()]);
    let root_dir = dunce::canonicalize(&root_dir).unwrap();
    let linked_dir = dunce::canonicalize(&linked_dir).unwrap();
    let foreign_dir = dunce::canonicalize(&foreign_dir).unwrap();

    let mode = Arc::new(AtomicUsize::new(0));
    let loc_calls = Arc::new(AtomicUsize::new(0));
    let stub = Stub {
        root: root_dir.to_string_lossy().into_owned(),
        linked: linked_dir.to_string_lossy().into_owned(),
        mode: Arc::clone(&mode),
        loc_calls: Arc::clone(&loc_calls),
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let http = tokio::spawn(async move {
        axum::serve(listener, Router::new().fallback(any(fake_native)).with_state(stub)).await.unwrap()
    });

    let (app, ws) = build_bridge_test_app(&dir, &root_dir, addr);
    let app_gen = app.inner.lock().unwrap().generation;
    let endpoint = app.native.endpoint().unwrap();
    let routes = Arc::new(Routes::default());
    let sub = app.events.subscribe();

    // 1. Transient 500 on first inventory lookup -> retries once -> delivers linked worktree event!
    deliver(
        &app,
        &routes,
        ws.clone(),
        Arc::new(json!({"type": "session.text.delta", "data": {"sessionID": "ses_wt", "delta": "hi"}})),
        Arc::clone(&endpoint),
        (Instant::now(), 1),
        Some(Arc::from(linked_dir.to_string_lossy().into_owned())),
        false,
        Some(Arc::from("ses_wt")),
        app_gen,
    )
    .await;
    assert_eq!(loc_calls.load(Relaxed), 2, "transient inventory error must retry once");
    let frames = drain_hub(&app, &sub);
    assert!(
        frames.iter().any(|f| f["type"] == "instance.event" && f["event"]["data"]["sessionID"] == "ses_wt"),
        "linked worktree event must be delivered after retry: {frames:?}"
    );

    // 2. Foreign directory for an unknown session is proven NotOwned -> silent drop (no resync).
    deliver(
        &app,
        &routes,
        ws.clone(),
        Arc::new(json!({"type": "session.text.delta", "data": {"sessionID": "ses_other", "delta": "x"}})),
        Arc::clone(&endpoint),
        (Instant::now(), 2),
        Some(Arc::from(foreign_dir.to_string_lossy().into_owned())),
        false,
        Some(Arc::from("ses_other")),
        app_gen,
    )
    .await;
    assert!(drain_hub(&app, &sub).is_empty(), "foreign unknown session must not pulse resync");

    // 3. Previously-held session (`ses_wt`) now refused without move -> pulses resync.
    deliver(
        &app,
        &routes,
        ws.clone(),
        Arc::new(json!({"type": "session.text.delta", "data": {"sessionID": "ses_wt", "delta": "x"}})),
        Arc::clone(&endpoint),
        (Instant::now(), 3),
        Some(Arc::from(foreign_dir.to_string_lossy().into_owned())),
        false,
        Some(Arc::from("ses_wt")),
        app_gen,
    )
    .await;
    let held_resync = drain_hub(&app, &sub);
    assert_eq!(held_resync.len(), 2, "previously held session refused must pulse resync: {held_resync:?}");
    assert_eq!(held_resync[0]["status"], "error");
    assert_eq!(held_resync[1]["status"], "connected");

    // 4. Persistent inventory failure on a fresh workspace/endpoint -> retries once & pulses resync.
    let unavail_calls = Arc::new(AtomicUsize::new(0));
    let unavail_stub = Stub {
        root: root_dir.to_string_lossy().into_owned(),
        linked: linked_dir.to_string_lossy().into_owned(),
        mode: Arc::new(AtomicUsize::new(1)),
        loc_calls: Arc::clone(&unavail_calls),
    };
    let unavail_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let unavail_addr = unavail_listener.local_addr().unwrap();
    let unavail_http = tokio::spawn(async move {
        axum::serve(unavail_listener, Router::new().fallback(any(fake_native)).with_state(unavail_stub)).await.unwrap()
    });
    let (unavail_app, unavail_ws) = build_bridge_test_app(&dir, &root_dir, unavail_addr);
    let unavail_app_gen = unavail_app.inner.lock().unwrap().generation;
    let unavail_endpoint = unavail_app.native.endpoint().unwrap();
    let unavail_routes = Arc::new(Routes::default());
    let unavail_sub = unavail_app.events.subscribe();
    deliver(
        &unavail_app,
        &unavail_routes,
        unavail_ws.clone(),
        Arc::new(json!({"type": "session.text.delta", "data": {"sessionID": "ses_unavail", "delta": "x"}})),
        Arc::clone(&unavail_endpoint),
        (Instant::now(), 4),
        Some(Arc::from(linked_dir.to_string_lossy().into_owned())),
        false,
        Some(Arc::from("ses_unavail")),
        unavail_app_gen,
    )
    .await;
    assert_eq!(unavail_calls.load(Relaxed), 2, "persistent unavailable inventory must retry once");
    let unavail_resync = drain_hub(&unavail_app, &unavail_sub);
    assert_eq!(unavail_resync.len(), 2, "unavailable inventory must pulse resync: {unavail_resync:?}");
    assert_eq!(unavail_resync[0]["status"], "error");
    assert_eq!(unavail_resync[1]["status"], "connected");
    let _ = unavail_routes.reset_locations();
    unavail_http.abort();

    // 5. `form.created` with `data.form.sessionID` followed IMMEDIATELY (no sleep!) by a foreign
    // `workspaceID` event on the same lane must stay FIFO-ordered so the foreign refusal sees the
    // newly recorded held recipient and pulses resync.
    let generation = routes.reset_locations();
    let lanes = Arc::new(Lanes::default());
    let lease1 = Arc::new(BytesLease { lanes: Arc::downgrade(&lanes), bytes: 0 });
    route(
        &app,
        &routes,
        &lanes,
        "session:ses_form".into(),
        Arc::new(json!({
            "type": "form.created",
            "location": {"directory": root_dir.to_string_lossy()},
            "data": {"form": {"id": "frm_1", "sessionID": "ses_form"}}
        })),
        Arc::clone(&endpoint),
        (Instant::now(), 5),
        generation,
        app_gen,
        lease1,
    )
    .await;
    let lease2 = Arc::new(BytesLease { lanes: Arc::downgrade(&lanes), bytes: 0 });
    route(
        &app,
        &routes,
        &lanes,
        "session:ses_form".into(),
        Arc::new(json!({
            "type": "session.text.delta",
            "location": {"directory": root_dir.to_string_lossy(), "workspaceID": "ws_remote"},
            "data": {"sessionID": "ses_form", "delta": "moved"}
        })),
        Arc::clone(&endpoint),
        (Instant::now(), 6),
        generation,
        app_gen,
        lease2,
    )
    .await;
    tokio::time::sleep(Duration::from_millis(80)).await;
    let fifo_frames = drain_hub(&app, &sub);
    assert_eq!(
        fifo_frames.len(),
        3,
        "expected form.created followed by error+connected resync in FIFO order: {fifo_frames:?}"
    );
    assert_eq!(fifo_frames[0]["type"], "instance.event");
    assert_eq!(fifo_frames[0]["event"]["type"], "form.created");
    assert_eq!(fifo_frames[1]["status"], "error");
    assert_eq!(fifo_frames[2]["status"], "connected");

    // 6a. After local SSE disconnect (`status = "error"`) BEFORE `connecting` bumps generation
    // (same endpoint, same `app_generation`), in-flight workers must not emit, resync, or mutate `held`.
    let err_gen = status(&app, "error", Some("Shared OpenCode event stream ended"));
    assert_eq!(err_gen, app_gen);
    let _ = drain_hub(&app, &sub);
    deliver(
        &app,
        &routes,
        ws.clone(),
        Arc::new(json!({"type": "session.text.delta", "data": {"sessionID": "ses_disc_local", "delta": "late"}})),
        Arc::clone(&endpoint),
        (Instant::now(), 7),
        Some(Arc::from(root_dir.to_string_lossy().into_owned())),
        false,
        Some(Arc::from("ses_disc_local")),
        app_gen,
    )
    .await;
    assert!(drain_hub(&app, &sub).is_empty(), "disconnected stream must not emit normal event");
    assert!(!routes.held.lock().unwrap().has("ses_disc_local", ws.id), "disconnected stream must not mutate held");
    deliver(
        &app,
        &routes,
        ws.clone(),
        Arc::new(json!({
            "type": "session.moved",
            "data": {"sessionID": "ses_disc_moved", "location": {"directory": root_dir.to_string_lossy()}}
        })),
        Arc::clone(&endpoint),
        (Instant::now(), 8),
        Some(Arc::from(foreign_dir.to_string_lossy().into_owned())),
        false,
        Some(Arc::from("ses_disc_moved")),
        app_gen,
    )
    .await;
    assert!(drain_hub(&app, &sub).is_empty(), "disconnected stream must not emit session.moved");
    assert!(!routes.held.lock().unwrap().has("ses_disc_moved", ws.id), "disconnected moved must not mutate held");

    // 6b. After SSE reconnect on the SAME endpoint (bumping app_generation), a stale worker
    // carrying the old `app_generation` must never emit resync pulses, emit native events,
    // or mutate `routes.held` on the new connection (including for `session.moved`).
    let _ = status(&app, "connecting", None);
    let live_gen = status(&app, "connected", None);
    assert_ne!(live_gen, app_gen);
    let _ = drain_hub(&app, &sub);
    let _ = routes.reset_locations();
    deliver(
        &app,
        &routes,
        ws.clone(),
        Arc::new(json!({"type": "session.text.delta", "data": {"sessionID": "ses_wt", "delta": "stale"}})),
        Arc::clone(&endpoint),
        (Instant::now(), 7),
        Some(Arc::from(foreign_dir.to_string_lossy().into_owned())),
        false,
        Some(Arc::from("ses_wt")),
        app_gen, // stale SSE generation!
    )
    .await;
    assert!(drain_hub(&app, &sub).is_empty(), "stale app_generation worker must not pulse resync");
    deliver(
        &app,
        &routes,
        ws.clone(),
        Arc::new(json!({"type": "session.text.delta", "data": {"sessionID": "ses_stale_local", "delta": "old"}})),
        Arc::clone(&endpoint),
        (Instant::now(), 8),
        Some(Arc::from(root_dir.to_string_lossy().into_owned())),
        false,
        Some(Arc::from("ses_stale_local")),
        app_gen, // stale SSE generation!
    )
    .await;
    assert!(drain_hub(&app, &sub).is_empty(), "stale app_generation worker must not emit normal event");
    assert!(!routes.held.lock().unwrap().has("ses_stale_local", ws.id), "stale worker must not mutate held");
    deliver(
        &app,
        &routes,
        ws.clone(),
        Arc::new(json!({
            "type": "session.moved",
            "data": {"sessionID": "ses_stale_moved", "location": {"directory": root_dir.to_string_lossy()}}
        })),
        Arc::clone(&endpoint),
        (Instant::now(), 9),
        Some(Arc::from(foreign_dir.to_string_lossy().into_owned())),
        false,
        Some(Arc::from("ses_stale_moved")),
        app_gen, // stale SSE generation!
    )
    .await;
    assert!(drain_hub(&app, &sub).is_empty(), "stale app_generation worker must not emit session.moved");
    assert!(
        !routes.held.lock().unwrap().has("ses_stale_moved", ws.id),
        "stale session.moved worker must not mutate held"
    );

    // 7. A pending trailing resync timer must NEVER publish `connected` after workspace stop.
    routes.request_routing_resync(&app, ws.id, live_gen); // leading pulse
    routes.request_routing_resync(&app, ws.id, live_gen); // arms trailing timer
    {
        let mut store = app.inner.lock().unwrap();
        let idx = store.workspaces.iter().position(|w| w.id == ws.id).unwrap();
        app.remove(&mut store, idx, false);
    }
    let _ = drain_hub(&app, &sub);
    Routes::pulse_routing_resync(&app, ws.id, live_gen);
    assert!(drain_hub(&app, &sub).is_empty(), "removed workspace must never receive late resync pulse");

    let _ = routes.reset_locations();
    http.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn pty_and_shell_locationless_events_deliver_to_owning_workspace_and_resync_unknown() {
    use axum::{Router, http::StatusCode, response::IntoResponse, routing::any};

    let dir = crate::shared::test_dir("bridge-m12-pty-shell");
    let ws_root = dir.join("project");
    let foreign_root = dir.join("foreign");
    std::fs::create_dir_all(&ws_root).unwrap();
    std::fs::create_dir_all(&foreign_root).unwrap();
    let ws_root = dunce::canonicalize(&ws_root).unwrap();
    let foreign_root = dunce::canonicalize(&foreign_root).unwrap();
    let root_str = ws_root.to_string_lossy().into_owned();
    let foreign_str = foreign_root.to_string_lossy().into_owned();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let http = tokio::spawn(async move {
        axum::serve(listener, Router::new().fallback(any(|| async { StatusCode::NOT_FOUND.into_response() })))
            .await
            .unwrap()
    });

    let (app, ws) = build_bridge_test_app(&dir, &ws_root, addr);
    let app_gen = app.inner.lock().unwrap().generation;
    let endpoint = app.native.endpoint().unwrap();
    let routes = Arc::new(Routes::default());
    let lanes = Arc::new(Lanes::default());
    let generation = routes.reset_locations();
    let sub = app.events.subscribe();

    // 1. Locationless pty.created (with info.cwd) -> pty.exited -> pty.deleted all deliver to owning workspace.
    for (idx, ev) in [
        json!({"type": "pty.created", "data": {"info": {"id": "pty-1", "cwd": root_str}}}),
        json!({"type": "pty.exited", "data": {"id": "pty-1", "exitCode": 0}}),
        json!({"type": "pty.deleted", "data": {"id": "pty-1"}}),
        json!({"type": "shell.created", "data": {"info": {"id": "sh-1", "cwd": root_str}}}),
        json!({"type": "shell.exited", "data": {"id": "sh-1", "exit": 0}}),
        json!({"type": "shell.deleted", "data": {"id": "sh-1"}}),
        // Foreign cwd shell must NOT deliver to this workspace.
        json!({"type": "shell.created", "data": {"info": {"id": "sh-foreign", "cwd": foreign_str}}}),
        json!({"type": "shell.exited", "data": {"id": "sh-foreign", "exit": 0}}),
    ]
    .into_iter()
    .enumerate()
    {
        let key = lane(&ev);
        let lease = Arc::new(BytesLease { lanes: Arc::downgrade(&lanes), bytes: 0 });
        route(
            &app,
            &routes,
            &lanes,
            key,
            Arc::new(ev),
            Arc::clone(&endpoint),
            (Instant::now(), idx as i64),
            generation,
            app_gen,
            lease,
        )
        .await;
    }
    let mut delivered = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        delivered.extend(drain_hub(&app, &sub));
        let count =
            delivered.iter().filter(|f| f["type"] == "instance.event" && f["instanceId"] == ws.id.to_string()).count();
        if count >= 6 || Instant::now() >= deadline {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let types: Vec<&str> = delivered
        .iter()
        .filter(|f| f["type"] == "instance.event" && f["instanceId"] == ws.id.to_string())
        .filter_map(|f| f["event"]["type"].as_str())
        .collect();
    let pty_types: Vec<&str> = types.iter().copied().filter(|t| t.starts_with("pty.")).collect();
    let shell_types: Vec<&str> = types.iter().copied().filter(|t| t.starts_with("shell.")).collect();
    assert_eq!(types.len(), 6, "unexpected events delivered: {types:?}");
    assert_eq!(pty_types, vec!["pty.created", "pty.exited", "pty.deleted"]);
    assert_eq!(shell_types, vec!["shell.created", "shell.exited", "shell.deleted"]);

    // 2. Uncached locationless shell.exited triggers a routing resync pulse instead of silent drop.
    let unknown = json!({"type": "shell.exited", "data": {"id": "sh-unknown", "exit": 1}});
    let lease = Arc::new(BytesLease { lanes: Arc::downgrade(&lanes), bytes: 0 });
    route(
        &app,
        &routes,
        &lanes,
        lane(&unknown),
        Arc::new(unknown),
        Arc::clone(&endpoint),
        (Instant::now(), 99),
        generation,
        app_gen,
        lease,
    )
    .await;
    let resync = drain_hub(&app, &sub);
    assert_eq!(resync.len(), 2, "unknown locationless shell event must pulse resync: {resync:?}");
    assert_eq!(resync[0]["status"], "error");
    assert_eq!(resync[1]["status"], "connected");

    let _ = routes.reset_locations();
    http.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn session_moved_behind_blocked_routing_job_revokes_active_publication_immediately() {
    use axum::{Json, Router, extract::Request, http::StatusCode, response::IntoResponse, routing::any};
    use tokio::sync::Notify;

    let dir = crate::shared::test_dir("bridge-move-ingress");
    let ws_root = dir.join("project");
    let foreign_root = dir.join("foreign");
    std::fs::create_dir_all(&ws_root).unwrap();
    std::fs::create_dir_all(&foreign_root).unwrap();
    let ws_root = dunce::canonicalize(&ws_root).unwrap();
    let foreign_root = dunce::canonicalize(&foreign_root).unwrap();
    let root_str = ws_root.to_string_lossy().into_owned();
    let foreign_str = foreign_root.to_string_lossy().into_owned();

    let lookup_entered = Arc::new(Notify::new());
    let release_lookup = Arc::new(Notify::new());
    let entered_srv = Arc::clone(&lookup_entered);
    let release_srv = Arc::clone(&release_lookup);
    let root_srv = root_str.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let http = tokio::spawn(async move {
        let router = Router::new().fallback(any(move |req: Request| {
            let entered = Arc::clone(&entered_srv);
            let release = Arc::clone(&release_srv);
            let root = root_srv.clone();
            async move {
                if req.uri().path() == "/api/session/ses_move" {
                    entered.notify_one();
                    release.notified().await;
                    return Json(json!({
                        "data": {"id": "ses_move", "location": {"directory": root}}
                    }))
                    .into_response();
                }
                StatusCode::NOT_FOUND.into_response()
            }
        }));
        let _ = axum::serve(listener, router).await;
    });

    let (app, _ws) = build_bridge_test_app(&dir, &ws_root, addr);
    let app_gen = app.inner.lock().unwrap().generation;
    let endpoint = app.native.endpoint().unwrap();
    let routes = Arc::new(Routes::default());
    let lanes = Arc::new(Lanes::default());
    let generation = routes.reset_locations();

    // 1. Enqueue a locationless delta for `ses_move` that blocks its per-session routing lane
    //    on `/api/session/ses_move`.
    let blocked_delta = json!({
        "type": "session.text.delta",
        "data": {"sessionID": "ses_move", "delta": "hi"}
    });
    assert!(lanes.enqueue_root(
        &app,
        &routes,
        lane(&blocked_delta),
        64,
        blocked_delta,
        Arc::clone(&endpoint),
        (Instant::now(), 1),
        generation,
        app_gen,
    ));
    tokio::time::timeout(Duration::from_secs(2), lookup_entered.notified())
        .await
        .expect("first routing job must block on /api/session/ses_move");

    // 2. Capture the placement snapshot right before `session.moved` arrives behind the
    //    blocked job. Because placement changes are recorded at ingress before lane queueing,
    //    the tracker must immediately flag `ses_move` without unblocking the lane.
    let rev_before = app.session_placement_snapshot();
    let wait_revoked = app.session_placement_changed.notified();
    let moved = json!({
        "type": "session.moved",
        "location": {"directory": root_str},
        "data": {"sessionID": "ses_move", "location": {"directory": foreign_str}}
    });
    assert!(lanes.enqueue_root(
        &app,
        &routes,
        lane(&moved),
        128,
        moved,
        Arc::clone(&endpoint),
        (Instant::now(), 2),
        generation,
        app_gen,
    ));
    tokio::time::timeout(Duration::from_millis(200), wait_revoked)
        .await
        .expect("session.moved at ingress must notify placement waiters even while lane is blocked");
    assert!(
        app.session_placement_changed_since(rev_before, &["ses_move".to_owned()]),
        "ses_move must be marked changed at ingress before the blocked routing job finishes"
    );
    assert!(
        !app.session_placement_changed_since(rev_before, &["ses_other".to_owned()]),
        "unrelated sessions must remain unaffected"
    );

    release_lookup.notify_waiters();
    lanes.closed.cancel();
    http.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn overflow_and_expiry_resync_only_the_affected_delivery_recipient() {
    let dir = crate::shared::test_dir("bridge-delivery-overflow");
    let (app, slow) = build_bridge_test_app(&dir, &dir, "127.0.0.1:1".parse().unwrap());
    let fast = crate::Workspace { id: uuid::Uuid::new_v4(), ..slow.clone() };
    app.inner.lock().unwrap().workspaces.push(fast.clone());
    let endpoint = app.native.endpoint().unwrap();
    let routes = Arc::new(Routes::default());
    let lanes = Arc::new(Lanes::default());
    let sub = app.events.subscribe();
    let enqueue = |workspace: &crate::Workspace, seq, age| {
        let received = (Instant::now() - age, 1);
        lanes.enqueue_job(
            &app,
            &routes,
            format!("deliver:{}:session:ses_a", workspace.id),
            Job {
                received_at: received.0,
                lease: Arc::new(BytesLease { lanes: Arc::downgrade(&lanes), bytes: 0 }),
                work: JobWork::Deliver {
                    workspace: workspace.clone(),
                    event: Arc::new(json!({"type":"config.updated","data":{"seq":seq}})),
                    endpoint: Arc::clone(&endpoint),
                    received,
                    directory: None,
                    foreign_workspace: false,
                    session_id: None,
                    app_generation: 1,
                },
            },
        )
    };
    for seq in 0..LANE_JOBS {
        assert!(enqueue(&slow, seq, Duration::ZERO));
    }
    assert!(!enqueue(&slow, LANE_JOBS, Duration::ZERO));
    assert!(enqueue(&fast, LANE_JOBS, ROUTING_TIMEOUT));
    assert!(enqueue(&fast, LANE_JOBS + 1, Duration::ZERO));

    let mut frames = Vec::new();
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            frames.extend(drain_hub(&app, &sub));
            if frames.len() >= LANE_JOBS + 5 {
                break;
            }
            sub.ready.notified().await;
        }
    })
    .await
    .expect("an overflow must recover without stopping the relay");
    let for_workspace = |id: uuid::Uuid| frames.iter().filter(move |frame| frame["instanceId"] == id.to_string());
    let received: Vec<_> = for_workspace(slow.id).collect();
    for (seq, event) in received[..LANE_JOBS].iter().enumerate() {
        assert_eq!(event["event"]["data"]["seq"], seq);
    }
    assert_eq!(received[LANE_JOBS]["status"], "error");
    assert_eq!(received[LANE_JOBS + 1]["status"], "connected");
    let received: Vec<_> = for_workspace(fast.id).collect();
    assert_eq!(received.len(), 3);
    assert_eq!(received[0]["status"], "error");
    assert_eq!(received[1]["status"], "connected");
    assert_eq!(received[2]["event"]["data"]["seq"], LANE_JOBS + 1);
    assert!(!lanes.closed.is_cancelled());
    assert!(enqueue(&slow, LANE_JOBS + 1, Duration::ZERO), "the affected lane remains usable");
    lanes.closed.cancel();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn root_lane_gap_recovers_pending_receipts_on_a_covered_workspace_without_reopening_upstream() {
    use axum::{
        Extension, Json, Router,
        response::sse::{Event, Sse},
        routing::get,
    };
    use futures_util::StreamExt;
    use std::{
        convert::Infallible,
        sync::{
            Mutex,
            atomic::{AtomicBool, AtomicUsize},
        },
    };
    use tokio::{
        sync::{Notify, mpsc},
        time::timeout,
    };
    use tokio_util::sync::CancellationToken;

    let _serial = crate::git::test_git_serial().await;
    timeout(Duration::from_secs(20), async {
        let dir = crate::shared::test_dir("bridge-root-overflow");
        let root = dunce::canonicalize(&dir).unwrap();
        let native_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (app, workspace) = build_bridge_test_app(&root, &root, native_listener.local_addr().unwrap());
        let (tx, rx) = mpsc::unbounded_channel::<serde_json::Value>();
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
                        }
                        Json(json!({"data":{"id":"ses_overflow","location":{"directory":root}}}))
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
        let bridge = tokio::spawn(crate::events::bridge(app.clone(), shutdown.clone()));
        tx.send(json!({"type":"server.connected","data":{}})).unwrap();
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
        let mut frames = std::pin::pin!(crate::events::upstream::events::<serde_json::Value, _, _>(
            Box::pin(response.bytes_stream()),
            || {},
        ));
        let workspace_id = workspace.id.to_string();
        loop {
            let frame = frames.next().await.unwrap().unwrap();
            if frame["instanceId"] == workspace_id && frame["status"] == "connected" {
                break;
            }
        }
        first_permission_read.notified().await;

        tx.send(json!({"type":"session.text.started","data":{"sessionID":"ses_overflow"}})).unwrap();
        entered.notified().await;
        let before = app.session_placement_snapshot();
        for seq in 0..LANE_JOBS {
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
        assert_eq!(delivered, LANE_JOBS);
        let recovered = frames.next().await.unwrap().unwrap();
        assert_eq!(recovered["instanceId"], workspace_id);
        assert_eq!(recovered["status"], "connected");
        tx.send(json!({"type":"config.updated","data":{}})).unwrap();
        assert_eq!(frames.next().await.unwrap().unwrap()["event"]["type"], "config.updated");

        // A pending ask creates a durable snapshot even though it has no decision receipt yet.
        let captured = || -> Option<serde_json::Value> {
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
        let _ = std::fs::remove_dir_all(&dir);
    })
    .await
    .expect("the gap must rescan the previously covered workspace and keep relaying upstream");
}
