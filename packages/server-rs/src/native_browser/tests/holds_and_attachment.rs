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
    registry.put(first, target("w-a", "s"), now).unwrap();
    registry.sessions.insert("s".into(), tx);
    registry.put(second, target("w-b", "s"), now).unwrap();
    registry.put(first, target("w-a", "s"), now + Duration::from_secs(15)).unwrap();
    registry.sync(now + Duration::from_secs(44));
    assert_eq!(&*rx.borrow(), &["w-b", "w-a"]);
    registry.sync(now + HOLD);
    assert_eq!(&*rx.borrow(), &["w-a"]);
    registry.views.remove(&first);
    registry.sync(now + HOLD);
    assert_eq!(&*rx.borrow(), &["w-a"], "a conversation that ran keeps its attachment between two turns");
    registry.sync(now + HOLD * 2);
    assert!(rx.borrow().is_empty());
    assert!(registry.sessions.is_empty());
}

#[test]
fn a_kept_attachment_gives_its_place_oldest_first_and_closes_with_its_project() {
    let mut registry = Registry::default();
    let now = Instant::now();
    let mut attached = Vec::new();
    let mut hold = |registry: &mut Registry, session: &str, idle: bool| {
        let id = Uuid::new_v4();
        let mut view = target("w", session);
        view.idle = idle;
        registry.put(id, view, now).unwrap();
        registry.sessions.entry(session.into()).or_insert_with(|| {
            let (tx, rx) = watch::channel(Vec::new());
            attached.push(rx);
            tx
        });
        registry.sync(now);
        id
    };
    let release = |registry: &mut Registry, id: Uuid| {
        registry.views.remove(&id);
        registry.sync(now);
    };
    let views: Vec<_> = (0..MAX_SESSIONS).map(|n| hold(&mut registry, &n.to_string(), false)).collect();
    release(&mut registry, views[0]);
    release(&mut registry, views[1]);
    assert_eq!(registry.sessions.len(), MAX_SESSIONS);
    let extra = hold(&mut registry, "extra", false);
    assert!(!registry.sessions.contains_key("0") && registry.sessions.contains_key("1"));
    // Two conversations taking turns do not take the place from each other while an older one is kept.
    release(&mut registry, extra);
    let back = hold(&mut registry, "0", false);
    assert!(!registry.sessions.contains_key("1") && registry.sessions.contains_key("extra"));
    release(&mut registry, back);
    // One that was only looked at is not kept.
    let seen = hold(&mut registry, "seen", true);
    release(&mut registry, seen);
    assert!(!registry.sessions.contains_key("seen"));
    registry.close_without_project(|_| false);
    assert_eq!(registry.sessions.len(), views.len() - 2, "views keep theirs, kept ones of a closed project go");
}

#[tokio::test]
async fn an_attachment_outlives_its_views_and_is_never_reopened_without_one() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let dir = crate::shared::test_dir("browser-holds-kept");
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
    let (calls, mut trace) = mpsc::unbounded_channel::<(String, Value)>();
    let ended = CancellationToken::new();
    let end = ended.clone();
    let daemon = Router::new()
        .route("/api/info", get(|| async { Json(json!({"version":crate::opencode::admission::MINIMUM_VERSION})) }))
        .route(
            "/api/session/ses_kept",
            get(move || {
                let record = json!({"data":{"id":"ses_kept","location":{"directory":root}}});
                async move { Json(record) }
            }),
        )
        .route(
            "/api/rpc/experimental.browser/{method}",
            post(move |Path(method): Path<String>, Json(body): Json<Value>| {
                let (calls, end) = (calls.clone(), end.clone());
                async move {
                    calls.send((method.clone(), body["input"].clone())).unwrap();
                    match method.as_str() {
                        // What OpenCode answers once it closed the attachment of a deleted or moved conversation.
                        "attach" => {
                            end.cancelled().await;
                            Json(json!({"output":"closed"}))
                        }
                        "command" => Json(json!({"output":{"action":{"type":"tabs.list"}}})),
                        _ => Json(json!({})),
                    }
                }
            }),
        );
    let daemon = tokio::spawn(async move { axum::serve(listener, daemon).await.unwrap() });
    let endpoint = app.native.endpoint().unwrap();
    let _source = app.native_browser.event_source(endpoint.clone());
    let next = async |trace: &mut mpsc::UnboundedReceiver<(String, Value)>| {
        tokio::time::timeout(Duration::from_secs(8), trace.recv()).await.unwrap().unwrap()
    };
    let view = || {
        let id = Uuid::new_v4();
        app.native_browser.acquire(&app, id, target(&workspace_id, "ses_kept")).unwrap();
        let window = app.native_browser.channel(id).unwrap();
        tokio::spawn(async move { window.serve(|_, _| Ok(json!({"owns":true, "available":false}))).await });
        id
    };
    let first = view();
    let (method, attach) = next(&mut trace).await;
    assert_eq!(method, "attach");
    let control = |request: &str| json!({"type":"command","connectionID":attach["connectionID"],"requestID":request});
    app.native_browser.release(first);
    assert!(app.native_browser.registry.lock().unwrap().sessions.contains_key("ses_kept"));

    // A call that precedes the lease is served by the view that arrives.
    app.native_browser.control(&endpoint, &control("r1"));
    assert_eq!(next(&mut trace).await.0, "command");
    let second = view();
    assert_eq!(next(&mut trace).await.0, "state");
    let (method, result) = next(&mut trace).await;
    assert_eq!((method.as_str(), &result["outcome"]["type"]), ("result", &json!("success")));
    app.native_browser.release(second);
    assert!(trace.try_recv().is_err(), "the same attachment serves both");

    // With no view at all, the call is refused, and the attachment closes without a new one.
    app.native_browser.control(&endpoint, &control("r2"));
    assert_eq!(next(&mut trace).await.0, "command");
    let (method, result) = next(&mut trace).await;
    assert_eq!(method, "result");
    assert!(result["outcome"].to_string().contains("No connected project on this computer"));
    let closed = async || {
        tokio::time::timeout(Duration::from_secs(8), async {
            while app.native_browser.registry.lock().unwrap().sessions.contains_key("ses_kept") {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("the attachment closes");
    };
    closed().await;
    assert!(trace.try_recv().is_err());

    let third = view();
    assert_eq!(next(&mut trace).await.0, "attach");
    app.native_browser.release(third);
    ended.cancel();
    closed().await;
    assert!(trace.try_recv().is_err(), "an attachment OpenCode closed stays closed without a view");
    daemon.abort();
    drop(app);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn cap_counts_sessions_and_can_reuse_a_slot() {
    let mut registry = Registry::default();
    let now = Instant::now();
    let first = Uuid::new_v4();
    for index in 0..MAX_SESSIONS {
        let session = index.to_string();
        let id = if index == 0 { first } else { Uuid::new_v4() };
        registry.put(id, target("workspace", &session), now).unwrap();
        registry.sessions.insert(session, watch::channel(Vec::new()).0);
    }
    let duplicate = Uuid::new_v4();
    registry.put(duplicate, target("workspace", "0"), now).unwrap();
    assert!(registry.put(first, target("workspace", "new"), now).is_err());
    registry.views.remove(&duplicate);
    assert!(registry.put(first, target("workspace", "new"), now).is_ok());
}

#[test]
fn active_work_can_displace_an_idle_session_from_another_window() {
    let mut registry = Registry::default();
    let now = Instant::now();
    let idle_id = Uuid::new_v4();
    let mut idle = target("first-window", "idle");
    idle.idle = true;
    idle.has_preview = Some(true);
    registry.put(idle_id, idle, now).unwrap();
    registry.sessions.insert("idle".into(), watch::channel(Vec::new()).0);
    for index in 1..MAX_SESSIONS {
        let session = index.to_string();
        registry.put(Uuid::new_v4(), target("first-window", &session), now).unwrap();
        registry.sessions.insert(session, watch::channel(Vec::new()).0);
    }
    let mut other_idle = target("second-window", "new");
    other_idle.idle = true;
    assert!(registry.put(Uuid::new_v4(), other_idle, now).is_err());
    assert!(registry.put(Uuid::new_v4(), target("second-window", "new"), now).is_err());
    let mut closed = target("first-window", "idle");
    closed.idle = true;
    closed.has_preview = Some(false);
    registry.put(idle_id, closed, now).unwrap();
    registry.put(Uuid::new_v4(), target("second-window", "new"), now).unwrap();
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
    let hold_as_window = |url: &str| http.put(url).header(channel::HEADER, "1");
    for index in 0..MAX_SESSIONS {
        let hold = if index == 0 { id.clone() } else { Uuid::new_v4().to_string() };
        let body = json!({"workspaceId":"w", "sessionId":format!("s-{index}")});
        assert_eq!(status(hold_as_window(&url(&hold)).json(&body)).await, Status::NO_CONTENT);
    }
    let overflow = url(&Uuid::new_v4().to_string());
    assert_eq!(status(hold_as_window(&overflow).json(&valid)).await, Status::CONFLICT);
    assert_eq!(status(http.delete(url(&id))).await, Status::NO_CONTENT);
    assert_eq!(status(hold_as_window(&overflow).json(&valid)).await, Status::NO_CONTENT);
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
async fn one_connection_serves_whichever_tabs_stay_and_a_closed_tab_fails_its_own_commands() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let dir = crate::shared::test_dir("browser-holds-rpc");
    let root = dunce::canonicalize(&dir).unwrap();
    let holds = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let holds_addr = holds.local_addr().unwrap();
    let app = app(&root, holds_addr.port(), addr);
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
    let action = Arc::new(Mutex::new(json!({"type":"tabs.list"})));
    let asked = action.clone();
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
                let (calls, asked) = (calls.clone(), asked.clone());
                async move {
                    calls.send((method.clone(), body["input"].clone())).unwrap();
                    match method.as_str() {
                        "attach" => std::future::pending::<Json<Value>>().await,
                        "command" => Json(json!({"output":{"action":*asked.lock().unwrap()}})),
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
    let router = routes().layer(from_fn_with_state(app.clone(), crate::auth::admit)).with_state(app.clone());
    let server = tokio::spawn(crate::shared::serve_local(holds, router, stop.clone(), || {}));
    // Each window reports its page at once; a command it receives waits for `finish`.
    let (executed, mut commands) = mpsc::unbounded_channel::<&str>();
    let finish = Arc::new(tokio::sync::Notify::new());
    let window = |workspace: &crate::Workspace, name: &'static str| {
        let id = Uuid::new_v4();
        app.native_browser.acquire(&app, id, target(&workspace.id.to_string(), "ses_browser")).unwrap();
        let (executed, finish) = (executed.clone(), finish.clone());
        let address = format!("http://{holds_addr}{PREFIX}{id}/channel");
        tokio::spawn(async move {
            let http = reqwest::Client::builder().no_proxy().build().unwrap();
            loop {
                let response = http.get(&address).send().await.unwrap();
                if response.status() == Status::NO_CONTENT {
                    continue;
                }
                if response.status() != Status::OK {
                    break;
                }
                let request: Value = response.json().await.unwrap();
                let value = if request["method"] == "browser.probe" {
                    json!({"owns":true,"available":true,"target":format!("{name}:1"),"registration":name})
                } else {
                    executed.send(name).unwrap();
                    finish.notified().await;
                    json!({})
                };
                let reply = json!({"id":request["id"], "reply":{"type":"ok","value":value}});
                http.post(&address).json(&reply).send().await.unwrap();
            }
        });
        id
    };
    let next = async |trace: &mut mpsc::UnboundedReceiver<(String, Value)>| {
        tokio::time::timeout(Duration::from_secs(8), trace.recv()).await.unwrap().unwrap()
    };
    // The agent works in A; B, the latest, is the one the connection first leans on.
    crate::last_tab::note(&app, "ses_browser", &a.id.to_string());
    let (first, second) = (window(&a, "a"), window(&b, "b"));
    let (method, attach) = next(&mut trace).await;
    assert_eq!(method, "attach");
    assert_eq!(attach["version"], 4);
    let control = |kind, request| json!({"type":kind,"connectionID":attach["connectionID"],"requestID":request});
    // The next call of each kind, all on the first connection.
    let expect = async |trace: &mut mpsc::UnboundedReceiver<(String, Value)>, method: &str| {
        let (called, input) = next(trace).await;
        assert_eq!((called.as_str(), &input["connectionID"]), (method, &attach["connectionID"]));
        input
    };
    app.native_browser.control(&endpoint, &control("attached", ""));
    app.native_browser.control(&endpoint, &control("command", "r1"));
    app.native_browser.control(&endpoint, &control("command", "r1"));
    expect(&mut trace, "state").await;
    expect(&mut trace, "command").await;
    expect(&mut trace, "state").await;
    let listed = expect(&mut trace, "result").await;
    let form = listed["outcome"]["result"]["value"]["tabs"][0]["id"].clone();

    // B closes while A runs a command: the answer arrives, then the pages are published again.
    *action.lock().unwrap() = json!({"type":"click","tabID":form,"ref":"e1"});
    app.native_browser.control(&endpoint, &control("command", "r2"));
    expect(&mut trace, "command").await;
    assert_eq!(commands.recv().await, Some("a"));
    app.native_browser.release(second);
    finish.notify_one();
    expect(&mut trace, "state").await;
    assert_eq!(expect(&mut trace, "result").await["outcome"]["type"], "success");
    expect(&mut trace, "state").await;

    // A closes under the agent: its commands fail, and none reaches the tab that stays.
    let third = window(&b, "b");
    app.native_browser.control(&endpoint, &control("command", "r3"));
    expect(&mut trace, "command").await;
    assert_eq!(commands.recv().await, Some("a"));
    app.native_browser.release(first);
    expect(&mut trace, "state").await;
    assert_eq!(expect(&mut trace, "result").await["outcome"]["type"], "failure");
    expect(&mut trace, "state").await;
    app.native_browser.control(&endpoint, &control("command", "r4"));
    expect(&mut trace, "command").await;
    expect(&mut trace, "state").await;
    let refused = expect(&mut trace, "result").await;
    assert!(refused["outcome"]["message"].as_str().unwrap().starts_with("No matching tab"));
    assert!(commands.try_recv().is_err());
    app.native_browser.release(third);
    stop.cancel();
    sweep.await.unwrap();
    assert!(app.native_browser.connections.lock().unwrap().is_empty());
    assert!(app.native_browser.registry.lock().unwrap().sessions.is_empty());
    server.abort();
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
    app.native_browser.acquire(&app, hold1, target(&workspace_id, "ses_replaced")).unwrap();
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
    app.native_browser.acquire(&app, hold1, target(&workspace_id, "ses_replaced")).unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(attach_calls.load(Ordering::SeqCst), 1, "routine renewal must not respawn a replaced worker");

    // All MAX_SESSIONS slots must now be available to other sessions.
    let mut extra_holds = Vec::new();
    for i in 0..MAX_SESSIONS {
        let id = Uuid::new_v4();
        app.native_browser
            .acquire(&app, id, target(&workspace_id, &format!("ses_other_{i}")))
            .expect("replaced session must not consume a MAX_SESSIONS slot");
        extra_holds.push(id);
    }
    // Free one slot and verify a fresh window hold can re-attach `ses_replaced`.
    app.native_browser.release(extra_holds.pop().unwrap());
    let hold2 = Uuid::new_v4();
    app.native_browser.acquire(&app, hold2, target(&workspace_id, "ses_replaced")).unwrap();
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
