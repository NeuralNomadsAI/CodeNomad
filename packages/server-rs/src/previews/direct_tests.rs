//! A session preview's capability token admits its content on a direct HTTPS listener too.
use std::{path::PathBuf, sync::Arc, time::Duration};

use axum::{
    Json,
    extract::{OriginalUri, State},
    http::{HeaderMap, StatusCode as Status, header},
    middleware::from_fn_with_state,
    response::IntoResponse,
    routing::get,
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::{
    App,
    auth::{self, devices, remote, tls},
    files, opencode, settings,
};

struct TempDir(PathBuf);
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const ALIAS: &str = "https://internal.vpn.example.com";

async fn direct_alias() -> (TempDir, tls::Listener, crate::Shared, reqwest::Client) {
    let dir = TempDir(std::env::temp_dir().join(format!("cn-direct-preview-{}", uuid::Uuid::new_v4())));
    std::fs::create_dir_all(&dir.0).unwrap();
    let tls = tls::Listener::open(
        tls::Settings {
            bind: crate::host::Bind { ip: "127.0.0.1".parse().unwrap(), port: 0, fallback: false },
            name: "localhost".to_owned(),
            dir: dir.0.join("tls"),
            files: Default::default(),
            sans: String::new(),
        },
        &[ALIAS.to_owned()],
    )
    .await
    .unwrap();
    let devices_lock = devices::open(&dir.0, Some(&tls)).unwrap();
    let auth = auth::Auth::new(auth::Settings {
        username: "codenomad".into(),
        password: Some("local-secret-password".into()),
        file: None,
        cookie: auth::DEFAULT_COOKIE.into(),
        token: false,
        managed_local: false,
        skip: false,
        idle: Duration::from_secs(60),
        absolute: Duration::from_secs(60),
    })
    .unwrap();
    let (tx, _rx) = tokio::sync::mpsc::channel(4);
    let app = Arc::new(App::new(
        auth,
        0,
        dir.0.clone(),
        dir.0.clone(),
        false,
        settings::Settings::new(settings::document::Location::resolve(dir.0.join("config.yaml").to_str().unwrap())),
        Value::Null,
        opencode::Native::test_connection(([127, 0, 0, 1], 9).into()),
        PathBuf::new(),
        Some(devices_lock),
        files::watch::Watches::new(tx),
    ));
    let ca = std::fs::read(dir.0.join("tls/ca-cert.pem")).unwrap();
    let ca = reqwest::Certificate::from_pem(&ca).unwrap();
    let client = reqwest::Client::builder().no_proxy().add_root_certificate(ca).build().unwrap();
    (dir, tls, app, client)
}

#[tokio::test]
async fn direct_https_preview_content_admits_its_token_while_previews_are_on() {
    let (_dir, tls, app, client) = direct_alias().await;
    let base = tls.origin.clone();
    let own_host = base.strip_prefix("https://").unwrap();
    // The previewed page, and a preview of it created locally.
    let target = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let target_port = target.local_addr().unwrap().port();
    let page = axum::Router::new().fallback(|OriginalUri(uri): OriginalUri, headers: HeaderMap| async move {
        assert!(!headers.contains_key("x-forwarded-prefix"));
        if uri.path_and_query().is_some_and(|p| p.as_str() == "//docs/chapter%231%3F%25.html?mode=read") {
            (Status::OK, "preview page")
        } else {
            (Status::NOT_FOUND, "unexpected preview target")
        }
    });
    let target_server = tokio::spawn(async move { axum::serve(target, page).await.unwrap() });
    let local = axum::http::Request::builder()
        .method(axum::http::Method::POST)
        .uri("/api/previews")
        .header(header::CONTENT_TYPE, "application/json")
        .body(axum::body::Body::from(format!(
            r#"{{"sessionId":"ses_direct","url":"http://127.0.0.1:{target_port}//docs/chapter%231%3F%25.html?mode=read"}}"#
        )))
        .unwrap();
    let created = crate::previews::create(State(app.clone()), local).await.unwrap().0;
    let proxy_url = created["proxyUrl"].as_str().unwrap().to_owned();
    let request = axum::http::Request::builder().uri(proxy_url.as_str()).body(axum::body::Body::empty()).unwrap();
    let local_content = super::content(State(app.clone()), request).await;
    assert_eq!(local_content.status(), Status::OK);

    let router = auth::routes()
        .merge(auth::remote_routes())
        .merge(crate::previews::routes())
        .layer(from_fn_with_state((app.clone(), None), remote::admit))
        .with_state(app.clone());
    let server = tokio::spawn(tls.serve(router, CancellationToken::new()));
    let read = |host: &str| client.get(format!("{base}{proxy_url}")).header(header::HOST, host);
    let with_proxy_headers = |mut request: reqwest::RequestBuilder| {
        for name in auth::AUTHORITY_HEADERS {
            request = request.header(name, "untrusted");
        }
        request.header("X-Forwarded-Prefix", "/untrusted")
    };
    let forwarded = |host: &str| with_proxy_headers(read(host));

    let alias_host = ALIAS.strip_prefix("https://").unwrap();
    for req in [read(own_host), forwarded(alias_host).header(header::ORIGIN, ALIAS)] {
        let admitted = req.send().await.unwrap();
        assert_eq!(admitted.status(), Status::OK);
        assert_eq!(admitted.text().await.unwrap(), "preview page");
    }
    assert_eq!(forwarded(own_host).send().await.unwrap().status(), Status::NOT_FOUND);
    assert_eq!(
        forwarded(alias_host).header(header::ORIGIN, "https://wrong.example.com").send().await.unwrap().status(),
        Status::NOT_FOUND
    );

    // With remote previews off, the direct listener refuses new content requests.
    let disabled =
        devices::set_previews(State(app.clone()), axum::body::Bytes::from_static(br#"{"enabled":false}"#)).await;
    assert_eq!(disabled.status(), Status::OK);
    assert_eq!(forwarded(alias_host).send().await.unwrap().status(), Status::NOT_FOUND);

    server.abort();
    target_server.abort();
}

#[tokio::test]
async fn paired_browser_on_alias_can_use_saved_server_with_current_relay_proof() {
    use super::backend::PROOF;

    let (_dir, tls, app, client) = direct_alias().await;
    let base = tls.origin.clone();
    let saved = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let saved_origin = format!("http://{}", saved.local_addr().unwrap());
    assert!(
        app.settings
            .patch(settings::Kind::State, "ui", &json!({"remoteServers":[{"id":"build","baseUrl":saved_origin}]}))
            .is_ok()
    );
    let saved_server = tokio::spawn(async move {
        let routes = axum::Router::new()
            .route("/api/meta", get(|| async { Json(json!({"serverId":"saved-server"})) }))
            .route(
                "/api/workspaces",
                get(|headers: HeaderMap| async move {
                    assert!(!headers.contains_key(PROOF));
                    Status::NO_CONTENT
                }),
            )
            .route("/api/panel-scripts", get(|| async { Json(json!([])) }))
            .route(
                "/api/panel-scripts/neuralnomads.usd/viewport-frame",
                axum::routing::post(|| async {
                    let mut headers = HeaderMap::new();
                    headers
                        .insert(header::CONTENT_TYPE, axum::http::HeaderValue::from_static("application/octet-stream"));
                    headers.insert("x-frame-format", axum::http::HeaderValue::from_static("rgba8"));
                    headers.insert("x-frame-width", axum::http::HeaderValue::from_static("2"));
                    headers.insert("x-frame-height", axum::http::HeaderValue::from_static("2"));
                    headers.insert("x-frame-seq", axum::http::HeaderValue::from_static("7"));
                    headers.insert("x-unlisted", axum::http::HeaderValue::from_static("drop"));
                    (headers, vec![0u8; 16])
                }),
            )
            .route(
                "/api/panel-scripts/neuralnomads.usd/call",
                axum::routing::post(|| async {
                    Json(json!({
                        "status": "ready",
                        "width": 800,
                        "direct_stream": {"port": 49152, "token": "secret"},
                        "local_rgba": {"port": 49153, "path": "/api/frame", "token": "secret2"},
                    }))
                }),
            );
        axum::serve(saved, routes).await.unwrap();
    });
    let router = auth::routes()
        .merge(auth::remote_routes())
        .merge(crate::previews::routes())
        .route(
            "/api/meta",
            get(|headers: HeaderMap| async move {
                assert!(auth::AUTHORITY_HEADERS.iter().all(|name| !headers.contains_key(*name)));
                assert!(!headers.contains_key("x-forwarded-prefix"));
                Status::NO_CONTENT
            }),
        )
        .layer(from_fn_with_state((app.clone(), None), remote::admit))
        .with_state(app.clone());
    let server = tokio::spawn(tls.serve(router, CancellationToken::new()));
    let alias_host = ALIAS.strip_prefix("https://").unwrap();
    let pair = devices::issue(State(app.clone()), json!({"origin":ALIAS}).to_string().into()).await;
    assert_eq!(pair.status(), Status::OK);
    let offer = axum::body::to_bytes(pair.into_body(), 4096).await.unwrap();
    let offer: Value = serde_json::from_slice(&offer).unwrap();
    let code = offer["url"].as_str().unwrap().split_once('#').unwrap().1;
    let paired = client
        .post(format!("{base}/api/remote-control/pair"))
        .header(header::HOST, alias_host)
        .header(header::ORIGIN, ALIAS)
        .json(&json!({"code":code}))
        .send()
        .await
        .unwrap();
    assert_eq!(paired.status(), Status::OK);
    let cookie = paired.headers()[header::SET_COOKIE].to_str().unwrap().split(';').next().unwrap();
    let read = |path| {
        client
            .get(format!("{base}{path}"))
            .header(header::HOST, alias_host)
            .header(header::ORIGIN, ALIAS)
            .header(header::COOKIE, cookie)
            .header("Forwarded", "proto=https")
            .header("X-Forwarded-Prefix", "/proxy")
    };
    let metadata = read("/api/backends/build/api/meta").header(PROOF, "bootstrap").send().await.unwrap();
    assert_eq!(metadata.status(), Status::OK);
    let proof = &metadata.headers()[PROOF];
    let workspaces = || read("/api/backends/build/api/workspaces");
    assert_eq!(workspaces().header(PROOF, proof).send().await.unwrap().status(), Status::NO_CONTENT);
    assert_eq!(workspaces().send().await.unwrap().status(), Status::NOT_FOUND);
    assert_eq!(
        workspaces().header(PROOF, proof).header(PROOF, proof).send().await.unwrap().status(),
        Status::NOT_FOUND
    );
    let ordinary_read = read("/api/meta").header(PROOF, proof).header("x-codenomad-remote-control", "untrusted");
    assert_eq!(ordinary_read.send().await.unwrap().status(), Status::NO_CONTENT);

    let scripts = read("/api/backends/build/api/panel-scripts").header(PROOF, proof).send().await.unwrap();
    assert_eq!(scripts.status(), Status::OK);
    assert_eq!(scripts.json::<Value>().await.unwrap(), json!([]));

    let frame = client
        .post(format!("{base}/api/backends/build/api/panel-scripts/neuralnomads.usd/viewport-frame"))
        .header(header::HOST, alias_host)
        .header(header::ORIGIN, ALIAS)
        .header(header::COOKIE, cookie)
        .header("Forwarded", "proto=https")
        .header("X-Forwarded-Prefix", "/proxy")
        .header(PROOF, proof)
        .json(&json!({"digest":"a".repeat(64),"instanceId":"ws","sessionID":"ses_1","input":{"integration":"usd"}}))
        .send()
        .await
        .unwrap();
    assert_eq!(frame.status(), Status::OK);
    assert_eq!(frame.headers().get("x-frame-format").and_then(|v| v.to_str().ok()), Some("rgba8"));
    assert_eq!(frame.headers().get("x-frame-width").and_then(|v| v.to_str().ok()), Some("2"));
    assert_eq!(frame.headers().get("x-frame-height").and_then(|v| v.to_str().ok()), Some("2"));
    assert_eq!(frame.headers().get("x-frame-seq").and_then(|v| v.to_str().ok()), Some("7"));
    assert!(!frame.headers().contains_key("x-unlisted"));
    assert_eq!(frame.bytes().await.unwrap().len(), 16);

    let call = client
        .post(format!("{base}/api/backends/build/api/panel-scripts/neuralnomads.usd/call"))
        .header(header::HOST, alias_host)
        .header(header::ORIGIN, ALIAS)
        .header(header::COOKIE, cookie)
        .header("Forwarded", "proto=https")
        .header("X-Forwarded-Prefix", "/proxy")
        .header(PROOF, proof)
        .json(&json!({
            "digest": "a".repeat(64),
            "instanceId": "ws",
            "sessionID": "ses_1",
            "method": "viewport.state",
            "input": {"integration": "usd"}
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(call.status(), Status::OK);
    assert_eq!(call.json::<Value>().await.unwrap(), json!({"status": "ready", "width": 800}));

    server.abort();
    saved_server.abort();
}

#[tokio::test]
async fn disabling_previews_disconnects_live_direct_https_stream_while_tunnel_stop_keeps_it() {
    let (_dir, tls, app, client) = direct_alias().await;
    let base = tls.origin.clone();
    let own_host = base.strip_prefix("https://").unwrap();
    let (chunk_tx, chunk_rx) = tokio::sync::mpsc::channel::<&'static str>(4);
    let chunk_rx = Arc::new(tokio::sync::Mutex::new(Some(chunk_rx)));
    let target = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let target_port = target.local_addr().unwrap().port();
    let page = axum::Router::new().fallback({
        let chunk_rx = chunk_rx.clone();
        move || {
            let chunk_rx = chunk_rx.clone();
            async move {
                let Some(mut rx) = chunk_rx.lock().await.take() else {
                    return (Status::OK, "local ok").into_response();
                };
                let stream = async_stream::stream! {
                    while let Some(part) = rx.recv().await {
                        yield Ok::<_, std::io::Error>(axum::body::Bytes::from_static(part.as_bytes()));
                    }
                };
                (Status::OK, [(header::CONTENT_TYPE, "text/event-stream")], axum::body::Body::from_stream(stream))
                    .into_response()
            }
        }
    });
    let target_server = tokio::spawn(async move { axum::serve(target, page).await.unwrap() });
    let local = axum::http::Request::builder()
        .method(axum::http::Method::POST)
        .uri("/api/previews")
        .header(header::CONTENT_TYPE, "application/json")
        .body(axum::body::Body::from(format!(
            r#"{{"sessionId":"ses_direct_stream","url":"http://127.0.0.1:{target_port}/events"}}"#
        )))
        .unwrap();
    let created = crate::previews::create(State(app.clone()), local).await.unwrap().0;
    let proxy_url = created["proxyUrl"].as_str().unwrap().to_owned();

    let router = auth::routes()
        .merge(auth::remote_routes())
        .merge(crate::previews::routes())
        .layer(from_fn_with_state((app.clone(), None), remote::admit))
        .with_state(app.clone());
    let server = tokio::spawn(tls.serve(router, CancellationToken::new()));

    chunk_tx.send("data: first\n\n").await.unwrap();
    let mut response = client.get(format!("{base}{proxy_url}")).header(header::HOST, own_host).send().await.unwrap();
    assert_eq!(response.status(), Status::OK);
    let first = tokio::time::timeout(Duration::from_secs(5), response.chunk()).await.unwrap().unwrap().unwrap();
    assert_eq!(&first[..], b"data: first\n\n");

    // Tunnel stop revokes only ingress transfers; direct HTTPS keeps streaming.
    app.previews.revoke_tunnel_devices();
    chunk_tx.send("data: after-tunnel-stop\n\n").await.unwrap();
    let second = tokio::time::timeout(Duration::from_secs(5), response.chunk()).await.unwrap().unwrap().unwrap();
    assert_eq!(&second[..], b"data: after-tunnel-stop\n\n");

    // Disabling Web previews must disconnect the live direct HTTPS transfer of a local preview.
    let disabled =
        devices::set_previews(State(app.clone()), axum::body::Bytes::from_static(br#"{"enabled":false}"#)).await;
    assert_eq!(disabled.status(), Status::OK);
    let ended = tokio::time::timeout(Duration::from_secs(2), response.chunk()).await;
    assert!(
        matches!(ended, Ok(Ok(None)) | Ok(Err(_))),
        "expected direct HTTPS preview stream to close when Web previews are disabled, got {ended:?}"
    );

    // Local preview token remains usable for local viewers.
    let local_req = axum::http::Request::builder().uri(proxy_url.as_str()).body(axum::body::Body::empty()).unwrap();
    let local_res = super::content(State(app.clone()), local_req).await;
    assert_eq!(local_res.status(), Status::OK);

    drop(chunk_tx);
    server.abort();
    target_server.abort();
}

#[tokio::test(start_paused = true)]
async fn previews_sweep_parks_when_idle_and_re_parks_after_pruning() {
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

    let dir = TempDir(crate::shared::test_dir("previews-sweep-idle"));
    let auth_svc = auth::Auth::new(auth::Settings {
        username: "codenomad".into(),
        password: None,
        file: None,
        cookie: auth::DEFAULT_COOKIE.into(),
        token: false,
        managed_local: false,
        skip: true,
        idle: Duration::from_secs(60),
        absolute: Duration::from_secs(60),
    })
    .unwrap();
    let (tx, _rx) = tokio::sync::mpsc::channel(4);
    let app = Arc::new(App::new(
        auth_svc,
        0,
        dir.0.clone(),
        dir.0.clone(),
        false,
        settings::Settings::new(settings::document::Location::resolve(dir.0.join("config.yaml").to_str().unwrap())),
        Value::Null,
        opencode::Native::test_connection(([127, 0, 0, 1], 9).into()),
        PathBuf::new(),
        None,
        files::watch::Watches::new(tx),
    ));
    let stop = CancellationToken::new();
    let ticks = Arc::new(AtomicUsize::new(0));
    let task = tokio::spawn({
        let app = Arc::clone(&app);
        let stop = stop.clone();
        let ticks = Arc::clone(&ticks);
        async move {
            super::sweep_with_hook(app, stop, move || {
                ticks.fetch_add(1, SeqCst);
            })
            .await
        }
    });
    let yield_few = || async {
        for _ in 0..4 {
            tokio::task::yield_now().await;
        }
    };

    // Idle with no live previews and no backend owners: 60 s causes zero ticks.
    yield_few().await;
    tokio::time::advance(Duration::from_secs(60)).await;
    yield_few().await;
    assert_eq!(ticks.load(SeqCst), 0, "idle previews sweep must not wake on a 1 s timer");

    // Insert a live preview and notify: sweep arms its 1 s cadence.
    let token = uuid::Uuid::new_v4();
    let until = CancellationToken::new();
    app.previews.live.lock().unwrap().insert(
        token,
        super::Preview {
            target: reqwest::Url::parse("http://127.0.0.1:4173/").unwrap(),
            until: until.clone(),
            source_device: None,
            source_device_id: None,
            relay_done: None,
        },
    );
    app.previews.notify_sweep();
    yield_few().await;
    tokio::time::advance(Duration::from_secs(1)).await;
    yield_few().await;
    let active_ticks = ticks.load(SeqCst);
    assert!(active_ticks >= 1, "active preview must wake sweep");

    // Cancel the preview: next 1 s tick prunes it, then sweep parks again with zero ticks over 60 s.
    until.cancel();
    tokio::time::advance(Duration::from_secs(1)).await;
    yield_few().await;
    assert!(app.previews.live.lock().unwrap().is_empty());
    let settled = ticks.load(SeqCst);

    tokio::time::advance(Duration::from_secs(60)).await;
    yield_few().await;
    assert_eq!(ticks.load(SeqCst), settled, "sweep must return to zero ticks once previews are pruned");

    stop.cancel();
    assert!(task.await.unwrap());
}
