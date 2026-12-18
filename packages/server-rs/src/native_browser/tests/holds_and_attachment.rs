use super::super::*;
use super::{app, target};
use axum::{
    middleware::from_fn_with_state,
    routing::{get, post},
};
use serde_json::json;
use std::sync::atomic::Ordering;
use tokio::{net::TcpListener, sync::mpsc};

#[test]
fn renew_keeps_independent_holders_and_expiry_retargets() {
    let mut registry = Registry::default();
    let first = Uuid::new_v4();
    let second = Uuid::new_v4();
    let now = Instant::now();
    let (tx, rx) = watch::channel(Vec::new());
    registry.put(first, target("w-a", "s"), now, false).unwrap();
    registry.sessions.insert("s".into(), tx);
    registry.put(second, target("w-b", "s"), now, false).unwrap();
    registry.put(first, target("w-a", "s"), now + Duration::from_secs(15), false).unwrap();
    registry.sync(now + Duration::from_secs(44));
    assert_eq!(&*rx.borrow(), &["w-b", "w-a"]);
    registry.sync(now + HOLD);
    assert_eq!(&*rx.borrow(), &["w-a"]);
    registry.views.remove(&first);
    registry.sync(now + HOLD);
    assert!(rx.borrow().is_empty());
    assert!(registry.sessions.is_empty());
}

#[test]
fn cap_counts_sessions_and_can_reuse_a_slot() {
    let mut registry = Registry::default();
    let now = Instant::now();
    let first = Uuid::new_v4();
    for index in 0..MAX_SESSIONS {
        let session = index.to_string();
        let id = if index == 0 { first } else { Uuid::new_v4() };
        registry.put(id, target("workspace", &session), now, false).unwrap();
        registry.sessions.insert(session, watch::channel(Vec::new()).0);
    }
    let duplicate = Uuid::new_v4();
    registry.put(duplicate, target("workspace", "0"), now, false).unwrap();
    assert!(registry.put(first, target("workspace", "new"), now, false).is_err());
    registry.views.remove(&duplicate);
    assert!(registry.put(first, target("workspace", "new"), now, false).is_ok());
}

#[test]
fn active_work_can_displace_an_idle_session_from_another_window() {
    let mut registry = Registry::default();
    let now = Instant::now();
    let idle_id = Uuid::new_v4();
    let mut idle = target("first-window", "idle");
    idle.idle = true;
    idle.has_preview = Some(true);
    registry.put(idle_id, idle, now, true).unwrap();
    registry.sessions.insert("idle".into(), watch::channel(Vec::new()).0);
    for index in 1..MAX_SESSIONS {
        let session = index.to_string();
        registry.put(Uuid::new_v4(), target("first-window", &session), now, true).unwrap();
        registry.sessions.insert(session, watch::channel(Vec::new()).0);
    }
    let mut other_idle = target("second-window", "new");
    other_idle.idle = true;
    assert!(registry.put(Uuid::new_v4(), other_idle, now, true).is_err());
    assert!(registry.put(Uuid::new_v4(), target("second-window", "new"), now, true).is_err());
    let mut closed = target("first-window", "idle");
    closed.idle = true;
    closed.has_preview = Some(false);
    registry.put(idle_id, closed, now, true).unwrap();
    registry.put(Uuid::new_v4(), target("second-window", "new"), now, true).unwrap();
    assert!(!registry.views.contains_key(&idle_id));
    assert!(!registry.sessions.contains_key("idle"));
}

#[tokio::test]
async fn http_admission_distinguishes_remote_invalid_unavailable_and_capacity() {
    let local = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let remote = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = local.local_addr().unwrap();
    let remote_addr = remote.local_addr().unwrap();
    let dir = crate::shared::test_dir("browser-holds-admission");
    let app = app(&dir, addr.port(), addr);
    let local_routes = routes().layer(from_fn_with_state(app.clone(), crate::auth::admit)).with_state(app.clone());
    let remote_origin = "https://relay.example.test";
    let remote_routes = routes()
        .layer(from_fn_with_state((app.clone(), None), crate::auth::remote::admit))
        .layer(Extension(crate::auth::tls::Channel {
            origin: remote_origin.into(),
            origins: Arc::from([remote_origin.into()]),
            ingress: true,
            socket: CancellationToken::new(),
            principal: Arc::default(),
        }))
        .with_state(app.clone());
    let stop = CancellationToken::new();
    let server = tokio::spawn(crate::shared::serve_local(local, local_routes, stop.clone(), || {}));
    let remote_server = tokio::spawn(async move { axum::serve(remote, remote_routes).await.unwrap() });
    let sweep = tokio::spawn(Holds::run(app.clone(), stop.clone()));
    let http = reqwest::Client::builder().no_proxy().build().unwrap();
    let url = |id: &str| format!("http://{addr}{PREFIX}{id}");
    let id = Uuid::new_v4().to_string();
    let valid = json!({"workspaceId":"workspace","sessionId":"session"});
    let status = async |req: reqwest::RequestBuilder| req.send().await.unwrap().status();

    for method in [reqwest::Method::PUT, reqwest::Method::DELETE] {
        assert_eq!(
            status(
                http.request(method, format!("http://{remote_addr}{PREFIX}bad"))
                    .header("host", "relay.example.test")
                    .header("origin", remote_origin)
                    .json(&valid)
            )
            .await,
            Status::UNAUTHORIZED
        );
    }
    for header in ["forwarded", "x-forwarded-for", "via", "x-codenomad-server-request"] {
        assert_eq!(status(http.put(url(&id)).header(header, "proxy").json(&valid)).await, Status::FORBIDDEN);
    }
    assert_eq!(status(http.put(url("bad")).json(&valid)).await, Status::BAD_REQUEST);
    assert_eq!(status(http.delete(url("bad"))).await, Status::BAD_REQUEST);
    for body in [
        json!({"workspaceId":"workspace","sessionId":""}),
        json!({"workspaceId":1,"sessionId":"session"}),
        json!({"workspaceId":"😀".repeat(129),"sessionId":"session"}),
        Value::Null,
    ] {
        assert_eq!(status(http.put(url(&id)).json(&body)).await, Status::BAD_REQUEST);
    }
    assert_eq!(status(http.put(url(&id)).json(&valid)).await, Status::CONFLICT);
    app.native_browser.fixture_host.store(true, Ordering::Relaxed);
    for index in 0..MAX_SESSIONS {
        let hold = if index == 0 { id.clone() } else { Uuid::new_v4().to_string() };
        assert_eq!(
            status(http.put(url(&hold)).json(&json!({"workspaceId":"w", "sessionId":format!("s-{index}")}))).await,
            Status::NO_CONTENT
        );
    }
    let overflow = url(&Uuid::new_v4().to_string());
    assert_eq!(status(http.put(&overflow).json(&valid)).await, Status::CONFLICT);
    assert_eq!(status(http.delete(url(&id))).await, Status::NO_CONTENT);
    assert_eq!(status(http.put(overflow).json(&valid)).await, Status::NO_CONTENT);
    stop.cancel();
    sweep.await.unwrap();
    server.await.unwrap().unwrap();
    remote_server.abort();
    let _ = remote_server.await;
    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn a_failed_attachment_lookup_misses_without_a_diagnostic() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let dir = crate::shared::test_dir("browser-lookup-quiet");
    let app = app(&dir, addr.port(), addr);
    let daemon =
        Router::new().route("/api/session/ses_broken", get(|| async { axum::http::StatusCode::INTERNAL_SERVER_ERROR }));
    let daemon = tokio::spawn(async move { axum::serve(listener, daemon).await.unwrap() });
    let source = EventSource { endpoint: app.native.endpoint().unwrap(), ended: CancellationToken::new() };
    let capture = crate::diagnostics::TestCapture::new();
    assert_eq!(capture.scope(attachment::directory(&app, &source, "ses_broken")).await, None);
    assert_eq!(capture.take(), Vec::<String>::new());
    daemon.abort();
    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn rpc_dispatch_deduplicates_and_retargets_only_while_an_owner_holds() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let dir = crate::shared::test_dir("browser-holds-rpc");
    let root = dunce::canonicalize(&dir).unwrap();
    let app = app(&root, addr.port(), addr);
    let workspace = || crate::Workspace {
        id: Uuid::new_v4(),
        request_id: None,
        path: root.clone(),
        name: None,
        status: "running",
        proxy_path: String::new(),
        binary_id: Default::default(),
        binary_label: String::new(),
        created_at: String::new(),
        updated_at: String::new(),
        location: json!({"directory":root}),
        temporary: None,
    };
    let (a, b) = (workspace(), workspace());
    app.inner.lock().unwrap().workspaces.extend([a.clone(), b.clone()]);
    let (calls, mut trace) = mpsc::unbounded_channel::<(String, Value)>();
    let daemon = Router::new()
        .route("/api/info", get(|| async { Json(json!({"version":crate::opencode::admission::MINIMUM_VERSION})) }))
        .route(
            "/api/session/ses_browser",
            get(move || {
                let record = json!({"data":{"id":"ses_browser","location":{"directory":root}}});
                async move { Json(record) }
            }),
        )
        .route(
            "/api/rpc/experimental.browser/{method}",
            post(move |Path(method): Path<String>, Json(body): Json<Value>| {
                let calls = calls.clone();
                async move {
                    calls.send((method.clone(), body["input"].clone())).unwrap();
                    match method.as_str() {
                        "attach" => std::future::pending::<Json<Value>>().await,
                        "command" => Json(json!({"output":{"action":{"type":"tabs.list"}}})),
                        _ => Json(json!({})),
                    }
                }
            }),
        );
    let daemon = tokio::spawn(async move { axum::serve(listener, daemon).await.unwrap() });
    let stop = CancellationToken::new();
    let sweep = tokio::spawn(Holds::run(app.clone(), stop.clone()));
    let endpoint = app.native.endpoint().unwrap();
    let _source = app.native_browser.event_source(endpoint.clone());
    let (first, second) = (Uuid::new_v4(), Uuid::new_v4());
    app.native_browser.acquire(&app, first, target(&a.id.to_string(), "ses_browser"), false).unwrap();
    app.native_browser.acquire(&app, second, target(&b.id.to_string(), "ses_browser"), false).unwrap();
    let next = async |trace: &mut mpsc::UnboundedReceiver<(String, Value)>| {
        tokio::time::timeout(Duration::from_secs(8), trace.recv()).await.unwrap().unwrap()
    };
    let (method, attach) = next(&mut trace).await;
    assert_eq!(method, "attach");
    assert_eq!(attach["version"], 4);
    let control = |kind, request| json!({"type":kind,"connectionID":attach["connectionID"],"requestID":request});
    app.native_browser.control(&endpoint, &control("attached", ""));
    app.native_browser.control(&endpoint, &control("command", "r1"));
    app.native_browser.control(&endpoint, &control("command", "r1"));
    for method in ["state", "command", "state", "result"] {
        let call = next(&mut trace).await;
        assert_eq!(call.0, method);
        if method == "result" {
            assert_eq!(call.1["outcome"]["result"]["value"], json!({"tabs":[],"focusedTabID":null}));
        }
    }
    app.native_browser.release(second);
    let (method, retarget) = next(&mut trace).await;
    assert_eq!(method, "attach");
    assert_ne!(retarget["connectionID"], attach["connectionID"]);
    app.native_browser.release(first);
    stop.cancel();
    sweep.await.unwrap();
    assert!(app.native_browser.connections.lock().unwrap().is_empty());
    assert!(app.native_browser.registry.lock().unwrap().sessions.is_empty());
    daemon.abort();
    let _ = daemon.await;
    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn replaced_attachment_frees_session_slot_and_reattaches_on_new_hold() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let dir = crate::shared::test_dir("browser-holds-replaced");
    let root = dunce::canonicalize(&dir).unwrap();
    let app = app(&root, addr.port(), addr);
    let workspace = crate::Workspace {
        id: Uuid::new_v4(),
        request_id: None,
        path: root.clone(),
        name: None,
        status: "running",
        proxy_path: String::new(),
        binary_id: Default::default(),
        binary_label: String::new(),
        created_at: String::new(),
        updated_at: String::new(),
        location: json!({"directory":root}),
        temporary: None,
    };
    let workspace_id = workspace.id.to_string();
    app.inner.lock().unwrap().workspaces.push(workspace);
    let attach_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (attach_tx, mut attach_rx) = mpsc::unbounded_channel::<usize>();
    let daemon = Router::new()
        .route("/api/info", get(|| async { Json(json!({"version":crate::opencode::admission::MINIMUM_VERSION})) }))
        .route(
            "/api/session/ses_replaced",
            get({
                let root = root.clone();
                move || {
                    let record = json!({"data":{"id":"ses_replaced","location":{"directory":root}}});
                    async move { Json(record) }
                }
            }),
        )
        .route(
            "/api/rpc/experimental.browser/{method}",
            post({
                let attach_calls = attach_calls.clone();
                let attach_tx = attach_tx.clone();
                move |Path(method): Path<String>, Json(_body): Json<Value>| {
                    let attach_calls = attach_calls.clone();
                    let attach_tx = attach_tx.clone();
                    async move {
                        if method == "attach" {
                            let n = attach_calls.fetch_add(1, Ordering::SeqCst) + 1;
                            let _ = attach_tx.send(n);
                            if n == 1 {
                                return Json(json!({"output":"replaced"}));
                            }
                            return std::future::pending::<Json<Value>>().await;
                        }
                        Json(json!({}))
                    }
                }
            }),
        );
    let daemon = tokio::spawn(async move { axum::serve(listener, daemon).await.unwrap() });
    let _source = app.native_browser.event_source(app.native.endpoint().unwrap());

    let hold1 = Uuid::new_v4();
    app.native_browser.acquire(&app, hold1, target(&workspace_id, "ses_replaced"), true).unwrap();
    assert_eq!(tokio::time::timeout(Duration::from_secs(5), attach_rx.recv()).await.unwrap(), Some(1));

    // Wait briefly for the replaced worker to exit and retire its session slot.
    let mut retired = false;
    for _ in 0..40 {
        if !app.native_browser.registry.lock().unwrap().sessions.contains_key("ses_replaced") {
            retired = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(retired, "replaced attachment worker must release its session slot");

    // A routine renewal of the same hold must not fight the new attacher in a respawn loop.
    app.native_browser.acquire(&app, hold1, target(&workspace_id, "ses_replaced"), true).unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(attach_calls.load(Ordering::SeqCst), 1, "routine renewal must not respawn a replaced worker");

    // All MAX_SESSIONS slots must now be available to other sessions.
    let mut extra_holds = Vec::new();
    for i in 0..MAX_SESSIONS {
        let id = Uuid::new_v4();
        app.native_browser
            .acquire(&app, id, target(&workspace_id, &format!("ses_other_{i}")), true)
            .expect("replaced session must not consume a MAX_SESSIONS slot");
        extra_holds.push(id);
    }
    // Free one slot and verify a fresh window hold can re-attach `ses_replaced`.
    app.native_browser.release(extra_holds.pop().unwrap());
    let hold2 = Uuid::new_v4();
    app.native_browser.acquire(&app, hold2, target(&workspace_id, "ses_replaced"), true).unwrap();
    assert_eq!(tokio::time::timeout(Duration::from_secs(5), attach_rx.recv()).await.unwrap(), Some(2));

    for id in extra_holds {
        app.native_browser.release(id);
    }
    app.native_browser.release(hold1);
    app.native_browser.release(hold2);
    daemon.abort();
    drop(app);
    let _ = std::fs::remove_dir_all(dir);
}
