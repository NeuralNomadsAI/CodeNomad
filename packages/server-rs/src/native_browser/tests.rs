use super::*;
use axum::{
    middleware::from_fn_with_state,
    routing::{get, post},
};
use serde_json::json;
use std::sync::atomic::Ordering;
use tokio::{net::TcpListener, sync::mpsc};

fn target(workspace: &str, session: &str) -> Target {
    Target { workspace_id: workspace.into(), session_id: session.into() }
}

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

fn app(dir: &std::path::Path, port: u16, native: std::net::SocketAddr) -> Shared {
    let auth = crate::auth::Auth::new(crate::auth::Settings {
        username: "fixture".into(),
        password: None,
        file: None,
        cookie: "fixture".into(),
        token: false,
        skip: true,
        managed_local: false,
        idle: HOLD,
        absolute: HOLD,
    })
    .unwrap();
    let (tx, _) = mpsc::channel(1);
    Arc::new(crate::App::new(
        auth,
        port,
        dir.to_owned(),
        dir.to_owned(),
        false,
        crate::settings::Settings::new(crate::settings::document::Location::resolve(
            dir.join("config.yaml").to_str().unwrap(),
        )),
        Value::Null,
        crate::opencode::Native::test_connection(native),
        Default::default(),
        None,
        crate::files::watch::Watches::new(tx),
        None,
    ))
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
            Status::FORBIDDEN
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
    let capture = crate::automation::diagnostics::TestCapture::new();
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
async fn browser_dispatch_targets_verified_workspaces_and_does_not_retarget_stale_commands() {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let captured = calls.clone();
    crate::host::native_parent::tests::REQUEST.scope(Box::new(move |method, params| {
        captured.lock().unwrap().push((method.to_owned(), params.clone()));
        Ok(if method == "browser.probe" {
            json!({"available":true, "target":"witness:1", "registration":"guest", "url":"https://example.test/"})
        } else {
            json!({"url":"https://example.test/", "registration":"guest"})
        })
    }), async {
        let holds = Holds::default();
        holds.registry.lock().unwrap().put(Uuid::new_v4(), target("verified", "ses_test"), Instant::now(), false).unwrap();
        let mut tab = tab::Tab::new("ses_test", &holds);
        let owners = ["verified".into()];
        let opened = tab.run(&json!({"action":{"type":"tabs.open", "url":"https://example.test/"}}), &owners).await;
        assert_eq!(opened["type"], "success");
        let stale = tab.run(&json!({"action":{"type":"snapshot"}, "generation":0}), &owners).await;
        assert_eq!(stale["code"], "document_changed");
        let wrong_tab = tab.run(&json!({"action":{"type":"navigate", "tabID":"retired", "url":"https://example.test/"}}), &owners).await;
        assert_eq!(wrong_tab["type"], "failure");
        let unsafe_url = tab.run(&json!({"action":{"type":"tabs.open", "url":"https://user:password@example.test/"}}), &owners).await;
        assert_eq!(unsafe_url["code"], "unsupported");
    }).await;
    let calls = calls.lock().unwrap();
    assert!(calls.iter().all(|(_, params)| params["workspaceIDs"] == json!(["verified"])));
    let executes: Vec<_> = calls.iter().filter(|(method, _)| method == "browser.execute").collect();
    assert_eq!(executes.len(), 1);
    assert_eq!(
        executes[0].1,
        json!({"sessionID":"ses_test","workspaceIDs":["verified"],"command":{"action":"open","url":"https://example.test/"}})
    );
}

#[tokio::test]
async fn leased_secondary_window_serves_the_session_after_the_first_leaves() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let dir = crate::shared::test_dir("browser-holds-secondary-window");
    let app = app(&dir, addr.port(), addr);
    app.native_browser.fixture_host.store(true, Ordering::Relaxed);
    let stop = CancellationToken::new();
    let router = routes().layer(from_fn_with_state(app.clone(), crate::auth::admit)).with_state(app.clone());
    let server = tokio::spawn(crate::shared::serve_local(listener, router, stop.clone(), || {}));
    let sweep = tokio::spawn(Holds::run(app.clone(), stop.clone()));
    let http = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(8)).build().unwrap();
    let lease = |id| format!("http://{addr}{PREFIX}{id}");
    let first = lease(Uuid::new_v4());
    let second = lease(Uuid::new_v4());
    for (hold, workspace) in [(&first, "first"), (&second, "second")] {
        assert_eq!(
            http.put(hold)
                .header(channel::HEADER, "1")
                .json(&json!({"workspaceId":workspace,"sessionId":"ses_test"}))
                .send()
                .await
                .unwrap()
                .status(),
            Status::NO_CONTENT,
        );
    }
    assert_eq!(http.delete(first).send().await.unwrap().status(), Status::NO_CONTENT);
    let channel_address = format!("{second}/channel");
    let ready = json!({"owns":true,"available":true,"target":"secondary:1","registration":"secondary","url":"https://example.test/"});
    let view = async {
        for expected in ["browser.probe", "browser.execute"] {
            let request: Value = http.get(&channel_address).send().await.unwrap().json().await.unwrap();
            assert_eq!(request["method"], expected);
            assert_eq!(request["params"]["workspaceIDs"], json!(["second"]));
            let value = if expected == "browser.probe" {
                ready.clone()
            } else {
                assert_eq!(request["params"]["target"], "secondary:1");
                json!({"snapshot":"- heading \"Secondary\"","url":"https://example.test/"})
            };
            assert_eq!(
                http.post(&channel_address)
                    .json(&json!({"id":request["id"], "reply":{"type":"ok","value":value}}))
                    .send()
                    .await
                    .unwrap()
                    .status(),
                Status::NO_CONTENT,
            );
        }
    };
    let run = async {
        let mut tab = tab::Tab::new("ses_test", &app.native_browser);
        tab.run(&json!({"action":{"type":"snapshot"}}), &["second".into()]).await
    };
    let (_, outcome) = tokio::join!(view, run);
    assert_eq!(outcome["result"]["value"]["content"], "- heading \"Secondary\"");
    assert_eq!(http.delete(second).send().await.unwrap().status(), Status::NO_CONTENT);
    assert_eq!(http.get(channel_address).send().await.unwrap().status(), Status::NOT_FOUND);
    stop.cancel();
    sweep.await.unwrap();
    server.await.unwrap().unwrap();
    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}
