use super::*;
use axum::{
    middleware::from_fn_with_state,
    routing::{get, post},
};
use serde_json::json;
use std::sync::atomic::Ordering;
use tokio::{net::TcpListener, sync::mpsc};

fn target(workspace: &str, session: &str) -> Target {
    Target { workspace_id: workspace.into(), session_id: session.into(), idle: false, has_preview: None }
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
    // The first window still owns the preview while it is off-site. The newer empty hold
    // must not receive the open, even though neither window exposes a readable page.
    let first_channel = format!("{first}/channel");
    let channel_address = format!("{second}/channel");
    let answer_probe = |address: String, value: Value| {
        let http = http.clone();
        async move {
            let request: Value = http.get(&address).send().await.unwrap().json().await.unwrap();
            assert_eq!(request["method"], "browser.probe");
            let reply = json!({"type":"ok","value":value});
            assert_eq!(
                http.post(&address).json(&json!({"id":request["id"], "reply":reply})).send().await.unwrap().status(),
                Status::NO_CONTENT,
            );
        }
    };
    let owner = async {
        answer_probe(first_channel.clone(), json!({"owns":true,"available":false,"hasPreview":true})).await;
        let request: Value = http.get(&first_channel).send().await.unwrap().json().await.unwrap();
        assert_eq!(request["params"]["command"]["action"], "open");
        assert_eq!(
            http.post(&first_channel)
                .json(&json!({"id":request["id"], "reply":{"type":"error","message":"fixture refused navigation"}}))
                .send()
                .await
                .unwrap()
                .status(),
            Status::NO_CONTENT,
        );
    };
    let open = async {
        let mut tab = tab::Tab::new("ses_test", &app.native_browser);
        let result = tab
            .run(
                &json!({"action":{"type":"tabs.open", "url":"https://example.test/"}}),
                &["first".into(), "second".into()],
            )
            .await;
        assert_eq!(result["message"], "fixture refused navigation");
    };
    tokio::join!(
        owner,
        answer_probe(channel_address.clone(), json!({"owns":true,"available":false,"hasPreview":false})),
        open
    );
    let list_duplicate = async {
        let mut tab = tab::Tab::new("ses_test", &app.native_browser);
        let result = tab.run(&json!({"action":{"type":"tabs.list"}}), &["first".into(), "second".into()]).await;
        assert_eq!(result["result"]["value"]["tabs"][0]["url"], "https://active.test/");
    };
    tokio::join!(
        answer_probe(
            first_channel,
            json!({"owns":true,"hasPreview":true,"activePreview":true,"available":true,
            "target":"first:1","registration":"first","url":"https://active.test/"})
        ),
        answer_probe(
            channel_address.clone(),
            json!({"owns":true,"hasPreview":true,"available":true,
            "target":"second:1","registration":"second","url":"https://other.test/"})
        ),
        list_duplicate,
    );
    assert_eq!(http.delete(first).send().await.unwrap().status(), Status::NO_CONTENT);
    let ready = json!({"owns":true,"available":true,"target":"secondary:1","registration":"secondary","url":"https://example.test/"});
    let view = async {
        for (index, expected) in [
            "browser.probe",
            "browser.execute",
            "browser.probe",
            "browser.probe",
            "browser.execute",
            "browser.probe",
            "browser.probe",
            "browser.probe",
        ]
        .into_iter()
        .enumerate()
        {
            let request: Value = http.get(&channel_address).send().await.unwrap().json().await.unwrap();
            assert_eq!(request["method"], expected);
            assert_eq!(request["params"]["workspaceIDs"], json!(["second"]));
            let value = if expected == "browser.probe" {
                let mut probe = ready.clone();
                probe["fileUpload"] = json!(matches!(index, 3 | 5 | 6));
                probe["proxied"] = json!(index == 6);
                probe
            } else {
                assert_eq!(request["params"]["target"], "secondary:1");
                match request["params"]["command"]["action"].as_str() {
                    Some("snapshot") => json!({"snapshot":"- heading \"Secondary\"","url":"https://example.test/"}),
                    Some("upload") => {
                        assert_eq!(
                            request["params"]["command"],
                            json!({"action":"upload","ref":"e1","files":[{"name":"CV.pdf","data":"YWJj"}]})
                        );
                        json!({"url":"https://example.test/"})
                    }
                    other => panic!("unexpected command {other:?}"),
                }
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
        let owners = ["second".into()];
        let snapshot = tab.run(&json!({"action":{"type":"snapshot"}}), &owners).await;
        assert_eq!(snapshot["result"]["value"]["content"], "- heading \"Secondary\"");
        let tab_id = snapshot["result"]["value"]["tab"]["id"].clone();
        let command = json!({
            "action":{"type":"files.upload","tabID":tab_id,"ref":"@e1","paths":["../CV.pdf"]},
            "files":[{"name":"CV.pdf","data":"YWJj"}]
        });
        assert_eq!(tab.run(&command, &owners).await["code"], "unsupported");
        let upload = tab.run(&command, &owners).await;
        assert_eq!(upload["result"]["value"]["id"], tab_id);
        for upload_hint in [true, false, false] {
            let drop = tab
                .run(&json!({"action":{"type":"files.drop","tabID":tab_id,"ref":"e1","paths":["CV.pdf"]}}), &owners)
                .await;
            assert_eq!(drop["code"], "unsupported");
            let message = drop["message"].as_str().unwrap();
            assert_eq!(message.contains("files.upload with that input's ref"), upload_hint);
            assert_eq!(message.contains("<input type=file>"), upload_hint);
            assert!(message.to_ascii_lowercase().contains("attach the file manually"));
        }
    };
    tokio::join!(view, run);
    assert_eq!(http.delete(second).send().await.unwrap().status(), Status::NO_CONTENT);
    assert_eq!(http.get(channel_address).send().await.unwrap().status(), Status::NOT_FOUND);
    stop.cancel();
    sweep.await.unwrap();
    server.await.unwrap().unwrap();
    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn helpers_match_opencode_check_state_url_glob_and_key_refusal_rules() {
    assert_eq!(tab::check_state(r#"- checkbox "Accept [e1] checked" [e1] unchecked"#, "e1"), Some("unchecked"));
    assert_eq!(tab::check_state(r#"- checkbox "Terms" [e2] checked"#, "e2"), Some("checked"));
    assert_eq!(tab::check_state(r#"- checkbox "Partial" [e3] checked=mixed"#, "e3"), Some("checked=mixed"));
    assert_eq!(tab::check_state(r#"- button "Submit" [e4]"#, "e4"), None);

    assert!(tab::matches_url("https://app.example.test/dashboard/1", "dashboard"));
    assert!(tab::matches_url("https://app.example.test/dashboard/1", "**/dashboard/*"));
    assert!(!tab::matches_url("https://app.example.test/settings", "**/dashboard/*"));

    for blocked in
        ["Control+C", "Meta+v", "Mod+x", "Shift+Insert", "Ctrl+Insert", "Shift+Delete", "Shift+F10", "ContextMenu"]
    {
        assert!(tab::key_refusal(blocked).is_some(), "expected refusal for {blocked}");
    }
    for allowed in ["Enter", "Shift+Tab", "Control+K", "ArrowDown", "Escape"] {
        assert!(tab::key_refusal(allowed).is_none(), "unexpected refusal for {allowed}");
    }
}

#[tokio::test]
async fn interactive_commands_wait_diagnostics_and_error_codes_match_dev_contract() {
    let executed = Arc::new(Mutex::new(Vec::<Value>::new()));
    let log = executed.clone();
    let checked = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let checked_flag = checked.clone();
    let webkit = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let webkit_flag = webkit.clone();
    let probe_url = Arc::new(Mutex::new(String::from("https://example.test/start")));
    let url_cell = probe_url.clone();
    let witness = Arc::new(Mutex::new(String::from("witness:1")));
    let witness_cell = witness.clone();

    crate::host::native_parent::tests::REQUEST.scope(
        Box::new(move |method, params| {
            if method == "browser.probe" {
                return Ok(json!({
                    "available": true,
                    "target": *witness_cell.lock().unwrap(),
                    "registration": "guest",
                    "url": *url_cell.lock().unwrap(),
                    "title": "Example",
                    "loading": false,
                    "canGoBack": true,
                    "canGoForward": false,
                }));
            }
            let cmd = params["command"].clone();
            log.lock().unwrap().push(cmd.clone());
            match cmd["action"].as_str().unwrap_or("") {
                "press" | "screenshot" | "type" if webkit_flag.load(Ordering::Relaxed) => {
                    Err("This browser action is not supported on this platform".into())
                }
                "click" if cmd["ref"] == "e_stale" => Err("Unknown or stale ref in this preview".into()),
                "click" if cmd["ref"] == "e_file" => Err("e_file opens a native file picker, which agent actions cannot use".into()),
                "click" if cmd["ref"] == "e_link" => {
                    *url_cell.lock().unwrap() = "https://example.test/next".into();
                    *witness_cell.lock().unwrap() = "witness:2".into();
                    Ok(json!({ "url": "https://example.test/start", "pageChanged": true }))
                }
                "click" if cmd["ref"] == "e_box" => {
                    checked_flag.store(true, Ordering::Relaxed);
                    Ok(json!({ "url": *url_cell.lock().unwrap() }))
                }
                "snapshot" if cmd["ref"] == "e_box" => {
                    let state = if checked_flag.load(Ordering::Relaxed) { "checked" } else { "unchecked" };
                    Ok(json!({ "snapshot": format!(r#"- checkbox "Agree" [e_box] {state}"#), "url": *url_cell.lock().unwrap() }))
                }
                "checked" if cmd["ref"] == "e_box" => {
                    Ok(json!({ "checked": checked_flag.load(Ordering::Relaxed), "url": *url_cell.lock().unwrap() }))
                }
                "evaluate" if cmd["script"] == "large" => Ok(json!({ "value": "a".repeat(100 * 1024) })),
                "evaluate" => Ok(json!({ "value": { "seen": cmd["ref"] }, "url": *url_cell.lock().unwrap() })),
                "hover" | "drag" | "type" | "select" | "scroll" | "press" => {
                    Ok(json!({ "url": *url_cell.lock().unwrap() }))
                }
                "back" | "forward" | "reload" => {
                    Ok(json!({ "url": *url_cell.lock().unwrap(), "registration": "guest", "target": *witness_cell.lock().unwrap() }))
                }
                "screenshot" => {
                    Ok(json!({ "image": { "mime": "image/png", "data": "iVBORw0KGgo=" }, "url": *url_cell.lock().unwrap() }))
                }
                "wait" => {
                    if cmd["text"] == "missing" {
                        Err("\"missing\" did not appear within 50 ms".into())
                    } else {
                        Ok(json!({ "found": true, "waitedMs": 1, "url": *url_cell.lock().unwrap() }))
                    }
                }
                "diagnostics" => Ok(json!({
                    "epoch": "1:1",
                    "events": [
                        {
                            "method": "Runtime.consoleAPICalled",
                            "params": { "executionContextId": 1, "type": "warning", "args": [{ "value": "heads up" }] }
                        },
                        {
                            "method": "Network.requestWillBeSent",
                            "params": {
                                "requestId": "req1",
                                "timestamp": 1.0,
                                "wallTime": 100.0,
                                "type": "Fetch",
                                "request": { "url": "https://example.test/api/data", "method": "GET", "headers": { "Authorization": "Bearer secret" } }
                            }
                        },
                        {
                            "method": "Network.responseReceived",
                            "params": {
                                "requestId": "req1",
                                "response": { "status": 200, "mimeType": "application/json", "headers": { "Content-Type": "application/json" } }
                            }
                        },
                        {
                            "method": "Network.loadingFinished",
                            "params": { "requestId": "req1", "timestamp": 1.05 }
                        }
                    ],
                    "next": 4,
                    "lost": { "messages": 0, "requests": 0 },
                    "lostRequests": [],
                    "more": false,
                    "contexts": [{ "id": 1, "page": true }],
                })),
                "response-body" => Ok(json!({ "body": "{\"ok\":true}", "base64Encoded": false })),
                other => Err(format!("unexpected test action {other}")),
            }
        }),
        async {
            let holds = Holds::default();
            holds.registry.lock().unwrap().put(Uuid::new_v4(), target("verified", "ses_test"), Instant::now(), false).unwrap();
            let mut tab = tab::Tab::new("ses_test", &holds);
            let owners = ["verified".into()];

            // Check & fill_form
            let res = tab.run(&json!({"action":{"type":"check","ref":"@e_box","checked":true}}), &owners).await;
            assert_eq!(res["type"], "success");
            assert!(checked.load(Ordering::Relaxed));

            let form = tab.run(&json!({"action":{"type":"fill_form","fields":[
                {"type":"text","ref":"e1","value":"Élodie"},
                {"type":"select","ref":"e2","values":["opt1"]},
                {"type":"check","ref":"e_box","checked":true}
            ]}}), &owners).await;
            assert_eq!(form["type"], "success");
            assert!(executed.lock().unwrap().iter().any(|cmd| cmd["action"] == "type" && cmd["text"] == "Élodie"));

            let evaluate = |script: &str| json!({"action":{
                "type":"evaluate","tabID":tab.state()["focusedTabID"],"script":script,"ref":"@e4"
            }, "generation":tab.state()["tabs"][0]["generation"]});
            let script = evaluate("el => el.id");
            let large = evaluate("large");
            let evaluated = tab.run(&script, &owners).await;
            assert_eq!(evaluated["result"]["value"]["tab"], tab.state()["tabs"][0]);
            assert_eq!(evaluated["result"]["value"]["value"], json!({ "seen": "e4" }));
            assert_eq!(tab.run(&large, &owners).await["code"], "operation_failed");
            let script_claim = tab.claim(&script, &evaluated).unwrap();

            // Interactive actions: hover, drag, fill, select, scroll, press, back, reload
            for action in [
                json!({"type":"hover","ref":"@e1"}),
                json!({"type":"drag","from":"e1","to":"e2"}),
                json!({"type":"fill","ref":"e1","text":"hi"}),
                json!({"type":"select","ref":"e2","values":["a"]}),
                json!({"type":"scroll","deltaX":0,"deltaY":120}),
                json!({"type":"press","key":"Enter"}),
                json!({"type":"back"}),
                json!({"type":"reload"}),
            ] {
                let out = tab.run(&json!({"action": action}), &owners).await;
                assert_eq!(out["type"], "success", "failed action {action}: {out}");
            }

            // Screenshot
            let shot = tab.run(&json!({"action":{"type":"screenshot"}}), &owners).await;
            assert_eq!(shot["type"], "success");
            assert_eq!(shot["result"]["files"][0]["mime"], "image/png");

            webkit.store(true, Ordering::Relaxed);
            for action in [json!({"type":"press","key":"Enter"}), json!({"type":"screenshot"})] {
                let refused = tab.run(&json!({"action":action}), &owners).await;
                assert_eq!(refused["code"], "unsupported");
                let message = refused["message"].as_str().unwrap();
                assert!(message.contains("not available in the CodeNomad browser"));
                assert!(message.contains("Windows Rune") && message.contains("Use snapshot or find"));
            }
            for action in [
                json!({"type":"fill","ref":"e1","text":"Grace"}),
                json!({"type":"fill_form","fields":[{"type":"text","ref":"e1","value":"Grace"}]}),
            ] {
                let refused = tab.run(&json!({"action":action}), &owners).await;
                assert_eq!(refused["code"], "unsupported");
                assert!(refused["message"].as_str().unwrap().ends_with("Native text entry requires Windows Rune (WebView2)."));
            }

            // Clipboard shortcut refusal
            let refused = tab.run(&json!({"action":{"type":"press","key":"Control+C"}}), &owners).await;
            assert_eq!(refused["code"], "operation_failed");
            assert!(refused["message"].as_str().unwrap().contains("not available in the CodeNomad browser"));
            assert!(refused["message"].as_str().unwrap().contains("fill or fill_form"));

            // Stale ref -> stale_ref
            let stale = tab.run(&json!({"action":{"type":"click","ref":"e_stale"}}), &owners).await;
            assert_eq!(stale["code"], "stale_ref");
            let picker = tab.run(&json!({"action":{"type":"click","ref":"e_file"}}), &owners).await;
            assert_eq!(picker["code"], "operation_failed");
            assert_eq!(picker["message"], "The native file picker is not available in the CodeNomad browser. Attach the file manually in the preview.");

            // Unhonored option -> unsupported
            let right_click = tab.run(&json!({"action":{"type":"click","ref":"e1","button":"right"}}), &owners).await;
            assert_eq!(right_click["code"], "unsupported");
            assert!(right_click["message"].as_str().unwrap().contains("click({tabID, ref})"));
            let interactive = tab.run(&json!({"action":{"type":"snapshot","interactive":true}}), &owners).await;
            assert_eq!(interactive["code"], "unsupported");
            assert!(interactive["message"].as_str().unwrap().contains("Use snapshot({tabID})"));
            let background = tab.run(&json!({"action":{"type":"tabs.open","url":"https://example.test/","focus":false}}), &owners).await;
            assert_eq!(background["code"], "unsupported");
            assert!(background["message"].as_str().unwrap().contains("The preview opens without switching conversations."));
            for action in [
                json!({"type":"preview","path":"index.html"}),
                json!({"type":"navigate.path","tabID":"tab_fixture","path":"index.html"}),
            ] {
                let path = tab.run(&json!({"action":action}), &owners).await;
                assert_eq!(path["code"], "preview_unavailable");
                assert!(path["message"].as_str().unwrap().contains("Pass a credential-free HTTP(S) URL"));
            }
            let close = tab.run(&json!({"action":{"type":"tabs.close"}}), &owners).await;
            assert_eq!(close["code"], "unsupported");
            assert_eq!(close["message"], "browser.tabs.close is not available in the CodeNomad browser. Use the preview's own close control.");

            // Wait conditions: url, load, text, condition_unmet
            assert_eq!(tab.run(&json!({"action":{"type":"wait","condition":"load","timeoutMs":50}}), &owners).await["type"], "success");
            assert_eq!(tab.run(&json!({"action":{"type":"wait","condition":"url","url":"**/start","timeoutMs":50}}), &owners).await["type"], "success");
            assert_eq!(tab.run(&json!({"action":{"type":"wait","condition":"text","text":"ready","timeoutMs":50}}), &owners).await["type"], "success");
            let unmet = tab.run(&json!({"action":{"type":"wait","condition":"text","text":"missing","timeoutMs":50}}), &owners).await;
            assert_eq!(unmet["code"], "condition_unmet");

            // Console & Network diagnostics
            let cons = tab.run(&json!({"action":{"type":"console","level":"warning","limit":10}}), &owners).await;
            assert_eq!(cons["type"], "success");
            assert_eq!(cons["result"]["value"]["messages"][0]["text"], "heads up");

            let net = tab.run(&json!({"action":{"type":"network.list","urlContains":"/api/"}}), &owners).await;
            assert_eq!(net["type"], "success");
            let req_id = net["result"]["value"]["requests"][0]["id"].as_str().unwrap().to_owned();
            let detail = tab.run(&json!({"action":{"type":"network.get","id":req_id,"includeResponseBody":true}}), &owners).await;
            assert_eq!(detail["type"], "success");
            assert_eq!(detail["result"]["value"]["responseBody"]["text"], "{\"ok\":true}");

            // Click following a link (#1762) succeeds and returns updated tab URL
            let followed = tab.run(&json!({"action":{"type":"click","ref":"e_link"}}), &owners).await;
            assert_eq!(followed["type"], "success");
            assert_eq!(followed["result"]["value"]["url"], "https://example.test/next");
            assert!(!tab.retains(script_claim));
            assert_eq!(tab.run(&script, &owners).await["code"], "document_changed");

            // Stale generation fails with document_changed
            let wrong_gen = tab.run(&json!({"action":{"type":"hover","ref":"e1"},"generation":1}), &owners).await;
            assert_eq!(wrong_gen["code"], "document_changed");
        },
    )
    .await;
}

#[test]
fn key_refusal_blocks_mod_insert_and_clipboard_chords() {
    for refused in [
        "Mod+Insert",
        "Control+Insert",
        "Ctrl+Insert",
        "Shift+Insert",
        "Mod+C",
        "Control+V",
        "Meta+X",
        "Shift+Delete",
        "Shift+F10",
        "ContextMenu",
    ] {
        assert!(tab::key_refusal(refused).is_some(), "expected {refused} to be refused");
    }
    for allowed in ["Enter", "Insert", "Mod+K", "Shift+Tab", "ArrowDown"] {
        assert!(tab::key_refusal(allowed).is_none(), "expected {allowed} to be allowed");
    }
}

#[tokio::test]
async fn same_url_open_and_navigate_advance_generation_and_missing_params_fail_operation() {
    let checked = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let checked_flag = checked.clone();
    crate::host::native_parent::tests::REQUEST
        .scope(
            Box::new(move |method, params| {
                if method == "browser.probe" {
                    return Ok(json!({
                        "available": true,
                        "target": "witness:1",
                        "registration": "guest",
                        "loading": false,
                        "url": "https://example.test/same",
                        "title": "Same"
                    }));
                }
                let cmd = &params["command"];
                match cmd["action"].as_str().unwrap_or("") {
                    "open" | "navigate" => Ok(json!({
                        "url": "https://example.test/same",
                        "registration": "guest",
                        "target": "witness:1"
                    })),
                    "snapshot" => {
                        let attr = if checked_flag.load(Ordering::Relaxed) { "checked" } else { "unchecked" };
                        Ok(json!({ "snapshot": format!("- checkbox \"Agree\" [e_box] {attr}"), "url": "https://example.test/same" }))
                    }
                    "checked" => {
                        Ok(json!({ "checked": checked_flag.load(Ordering::Relaxed), "url": "https://example.test/same" }))
                    }
                    "click" => {
                        checked_flag.fetch_xor(true, Ordering::Relaxed);
                        Ok(json!({ "url": "https://example.test/same" }))
                    }
                    other => Err(format!("unexpected test action {other}")),
                }
            }),
            async {
                let holds = Holds::default();
                holds.registry.lock().unwrap().put(Uuid::new_v4(), target("verified", "ses_test"), Instant::now(), false).unwrap();
                let mut tab = tab::Tab::new("ses_test", &holds);
                let owners = ["verified".into()];

                let first = tab.run(&json!({"action":{"type":"tabs.open","url":"https://example.test/same"}}), &owners).await;
                assert_eq!(first["type"], "success");
                let gen1 = first["result"]["value"]["generation"].as_u64().unwrap();

                // Re-opening the same URL must still advance generation.
                let second = tab.run(&json!({"action":{"type":"tabs.open","url":"https://example.test/same"}}), &owners).await;
                assert_eq!(second["type"], "success");
                let gen2 = second["result"]["value"]["generation"].as_u64().unwrap();
                assert!(gen2 > gen1, "expected same-URL tabs.open to advance generation: {gen1} -> {gen2}");

                // Same-URL navigate must also advance generation.
                let third = tab.run(&json!({"action":{"type":"navigate","url":"https://example.test/same"}}), &owners).await;
                assert_eq!(third["type"], "success");
                let gen3 = third["result"]["value"]["generation"].as_u64().unwrap();
                assert!(gen3 > gen2, "expected same-URL navigate to advance generation: {gen2} -> {gen3}");

                // Missing `checked` defaults to false (unchecking the currently checked box).
                let unchecked = tab.run(&json!({"action":{"type":"check","ref":"e_box"}}), &owners).await;
                assert_eq!(unchecked["type"], "success");
                assert!(!checked.load(Ordering::Relaxed));

                // Missing required parameters return operation_failed (not unsupported).
                for invalid in [
                    json!({"type":"click"}),
                    json!({"type":"hover"}),
                    json!({"type":"fill","ref":"e1"}),
                    json!({"type":"select","ref":"e1"}),
                    json!({"type":"drag","from":"e1"}),
                    json!({"type":"find"}),
                ] {
                    let res = tab.run(&json!({"action": invalid}), &owners).await;
                    assert_eq!(res["code"], "operation_failed", "expected operation_failed for {invalid}: {res}");
                }
            },
        )
        .await;
}

#[tokio::test]
async fn switching_preview_processes_reads_the_new_console_from_its_own_cursor() {
    let second = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let showing_second = second.clone();
    let host = move |method: &str, params: &Value| {
        let registration = if showing_second.load(Ordering::Relaxed) { "second" } else { "first" };
        if method == "browser.probe" || matches!(params["command"]["action"].as_str(), Some("navigate" | "open")) {
            return Ok(json!({"available":true, "registration":registration, "target":format!("{registration}:1")}));
        }
        assert_eq!(params["command"]["action"], "diagnostics");
        let after = params["command"]["after"].as_u64().unwrap();
        // Each desktop process starts numbering WebViews and their epochs independently.
        let events = if after == 0 {
            vec![json!({"method":"Log.entryAdded","params":{"entry":{"level":"info","text":registration}}})]
        } else {
            Vec::new()
        };
        Ok(json!({"epoch":"1:2","events":events,"next":after.max(1),"more":false}))
    };
    crate::host::native_parent::tests::REQUEST
        .scope(Box::new(host), async {
            let holds = Holds::default();
            holds.registry.lock().unwrap().put(Uuid::new_v4(), target("w", "s"), Instant::now(), false).unwrap();
            let mut tab = tab::Tab::new("s", &holds);
            let owners = ["w".into()];
            let console = json!({"action":{"type":"console"}});
            let first = tab.run(&console, &owners).await;
            assert_eq!(first["result"]["value"]["messages"][0]["text"], "first");
            second.store(true, Ordering::Relaxed);
            let next = tab.run(&console, &owners).await;
            let value = &next["result"]["value"];
            assert_ne!(first["result"]["value"]["tab"]["id"], value["tab"]["id"]);
            assert_eq!(value["messages"][0]["text"], "second");
            assert_eq!(value["messages"].as_array().unwrap().len(), 1);

            // Same source and epoch: navigation keeps the entry; opening clears it without replay.
            let navigate = json!({"action":{"type":"navigate","url":"https://example.test/next"}});
            assert_eq!(tab.run(&navigate, &owners).await["type"], "success");
            let navigated = tab.run(&console, &owners).await;
            assert_eq!(navigated["result"]["value"]["messages"], value["messages"]);
            let open = json!({"action":{"type":"tabs.open","url":"https://example.test/new"}});
            assert_eq!(tab.run(&open, &owners).await["type"], "success");
            assert_eq!(tab.run(&console, &owners).await["result"]["value"]["messages"], json!([]));
        })
        .await;
}

#[tokio::test]
async fn channel_accepts_large_screenshot_reply_above_default_body_limit() {
    let dir = std::env::temp_dir().join(format!("cn-nb-channel-limit-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = app(&dir, addr.port(), ([127, 0, 0, 1], 9).into());
    let server_app = app.clone();
    let server = tokio::spawn(async move {
        let routes = routes().layer(from_fn_with_state(server_app.clone(), crate::auth::admit)).with_state(server_app);
        axum::serve(listener, routes.into_make_service_with_connect_info::<std::net::SocketAddr>()).await.unwrap();
    });

    let http = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(10)).build().unwrap();
    let hold_id = Uuid::new_v4();
    let hold = format!("http://{addr}{PREFIX}{hold_id}");
    assert_eq!(
        http.put(&hold)
            .header(channel::HEADER, "1")
            .json(&json!({"workspaceId":"w-large","sessionId":"ses_large"}))
            .send()
            .await
            .unwrap()
            .status(),
        Status::NO_CONTENT,
    );
    let channel_url = format!("{hold}/channel");
    let window = app.native_browser.channel(hold_id).unwrap();
    // Simulate a ~3 MiB base64 PNG reply (> Axum's 2 MiB default limit, well under the 5 MiB PNG / 8 MiB snapshot limits).
    let large_payload = "A".repeat(3 * 1024 * 1024);
    let expected_len = large_payload.len();
    let responder = async {
        let request: Value = http.get(&channel_url).send().await.unwrap().json().await.unwrap();
        let response = http
            .post(&channel_url)
            .json(&json!({
                "id": request["id"],
                "reply": { "type": "ok", "value": { "data": large_payload } }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), Status::NO_CONTENT, "expected large channel reply to succeed");
    };
    let caller = async {
        let reply = window
            .call("browser.execute", json!({"command": {"action": "screenshot"}}), Duration::from_secs(5))
            .await
            .unwrap();
        assert_eq!(reply["data"].as_str().map(str::len), Some(expected_len));
    };
    tokio::join!(responder, caller);

    server.abort();
    let _ = std::fs::remove_dir_all(&dir);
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
