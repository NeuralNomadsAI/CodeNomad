use super::{admit, catalog::CATALOG, in_catalog, policy::host_matches_origin};
use crate::{
    App,
    auth::{self, devices, tls},
    files, opencode, settings,
};
use axum::{
    Extension,
    extract::{Request, State},
    http::{HeaderValue, Method, StatusCode as Status, header},
    middleware::from_fn_with_state,
    response::IntoResponse,
    routing::any,
};
use futures_util::StreamExt;
use serde_json::json;
use std::{path::PathBuf, sync::Arc, time::Duration};
use tokio_tungstenite::tungstenite::{client::IntoClientRequest, handshake::derive_accept_key};
use tokio_util::sync::CancellationToken;

fn admitted(method: &str, path: &str) -> bool {
    let effective = if method == "HEAD" { "GET" } else { method };
    CATALOG.iter().any(|(methods, pat)| methods.split(' ').any(|m| m == effective) && pat.is_match(path))
}

#[test]
fn remote_catalog_admits_opencode_service_update_and_logs() {
    assert!(admitted("GET", "/api/opencode/update"));
    assert!(admitted("POST", "/api/opencode/update"));
    assert!(admitted("POST", "/api/opencode/service"));
    assert!(!admitted("GET", "/api/opencode/service"));
    assert!(admitted("GET", "/api/opencode/logs"));
    assert!(!admitted("POST", "/api/opencode/logs"));
}

#[test]
fn remote_catalog_admits_mission_content_reads_and_v3_writes() {
    let m = "/api/workspaces/ws-1/missions";
    assert!(admitted("GET", "/api/missions/playbooks") && admitted("GET", "/api/missions/v3/playbooks"));
    assert!(admitted("HEAD", &format!("{m}/msn_abc123/content")));
    for p in
        ["/msn_abc123/content", "/v3", "/v3/summaries", "/v3/msn_abc123", "/v3/msn_abc123/map", "/v3/msn_abc123/text"]
    {
        assert!(admitted("GET", &format!("{m}{p}")));
    }
    assert!(["", "/msn_abc123", "/msn_abc123/tasks"].iter().all(|p| !admitted("GET", &format!("{m}{p}"))));
    assert!(!admitted("POST", &format!("{m}/msn_abc123/content")));
    assert!(!admitted("GET", &format!("{m}/msn_abc123/content/extra")));
    assert!(admitted("POST", &format!("{m}/v3")) && admitted("PATCH", &format!("{m}/v3/msn_abc123")));
    assert!(admitted("DELETE", &format!("{m}/v3/msn_abc123")));
    assert!(admitted("POST", &format!("{m}/v3/msn_abc123/control")));
}

#[test]
fn remote_catalog_limits_mission_calendar_controls_to_pause_and_resume_posts() {
    let calendars = "/api/workspaces/ws-1/missions/calendars";
    for id in ["cal_Ab-12", "msn_abc123", "a-b", &"x".repeat(100)] {
        for action in ["pause", "resume"] {
            let path = format!("{calendars}/{id}/{action}");
            assert!(in_catalog(&Method::POST, &path), "POST {path}");
            for method in [Method::GET, Method::HEAD, Method::PUT, Method::PATCH, Method::DELETE] {
                assert!(!in_catalog(&method, &path), "{method} {path}");
            }
        }
    }
    for tail in ["", "/cal_1", "/cal_1/run", "/cal_1/pause/", "/cal_1/resume/extra", "/ab/pause", "/a.b/resume"] {
        assert!(!in_catalog(&Method::POST, &format!("{calendars}{tail}")), "POST {calendars}{tail}");
    }
    assert!(!in_catalog(&Method::POST, &format!("{calendars}/{}/pause", "x".repeat(101))));
    for method in [Method::PUT, Method::DELETE] {
        assert!(!in_catalog(&method, &format!("{calendars}/cal_1")));
    }
}

#[test]
fn remote_catalog_admits_only_post_with_a_full_amend_head() {
    let route = "/api/workspaces/ws-1/worktrees/root/git-commit-amend";
    for size in [40, 64] {
        let path = format!("{route}/{}", "a".repeat(size));
        assert!(admitted("POST", &path));
        assert!(!admitted("GET", &path));
    }
    assert!(!admitted("POST", route));
    assert!(!admitted("POST", &format!("{route}/HEAD")));
    assert!(!admitted("POST", &format!("{route}/{}/extra", "a".repeat(40))));
}

#[test]
fn remote_catalog_admits_raw_file_content_routes() {
    assert!(admitted("GET", "/api/filesystem/files/content"));
    assert!(admitted("GET", "/api/workspaces/ws-1/files/content"));
    assert!(admitted("GET", "/api/workspaces/ws-1/files/content-search"));
    assert!(admitted("PUT", "/api/workspaces/ws-1/files/content"));
    assert!(!admitted("POST", "/api/filesystem/files/content"));
    assert!(!admitted("POST", "/api/workspaces/ws-1/files/content-search"));
    assert!(!admitted("DELETE", "/api/workspaces/ws-1/files/content"));
    assert!(!admitted("DELETE", "/api/workspaces/ws-1/files/content-search"));
    assert!(admitted("GET", "/api/workspaces/ws-1/permission/saved"));
    assert!(!admitted("POST", "/api/workspaces/ws-1/permission/saved"));
    assert!(!admitted("PUT", "/api/workspaces/ws-1/permission/saved"));
    assert!(!admitted("PATCH", "/api/workspaces/ws-1/permission/saved"));
    assert!(!admitted("DELETE", "/api/workspaces/ws-1/permission/saved"));
    assert!(admitted("GET", "/api/workspaces/ws-1/sessions/ses_1/context/usage"));
    assert!(!admitted("POST", "/api/workspaces/ws-1/sessions/ses_1/context/usage"));
    assert!(!admitted("PUT", "/api/workspaces/ws-1/sessions/ses_1/context/usage"));
    assert!(!admitted("PATCH", "/api/workspaces/ws-1/sessions/ses_1/context/usage"));
    assert!(!admitted("DELETE", "/api/workspaces/ws-1/sessions/ses_1/context/usage"));
    assert!(!admitted("GET", "/api/workspaces/ws-1/sessions/ses_1/context/raw"));
    assert!(admitted("GET", "/api/workspaces/ws-1/sessions/ses_1/export"));
    assert!(!admitted("POST", "/api/workspaces/ws-1/sessions/ses_1/export"));
    assert!(!admitted("PUT", "/api/workspaces/ws-1/sessions/ses_1/export"));
    assert!(!admitted("PATCH", "/api/workspaces/ws-1/sessions/ses_1/export"));
    assert!(!admitted("DELETE", "/api/workspaces/ws-1/sessions/ses_1/export"));
    assert!(admitted("POST", "/api/workspaces/ws-1/sessions/import"));
    assert!(!admitted("GET", "/api/workspaces/ws-1/sessions/import"));
    assert!(admitted("GET", "/api/workspaces/ws-1/sessions/ses_1/jobs"));
    assert!(!admitted("POST", "/api/workspaces/ws-1/sessions/ses_1/jobs"));
    assert!(!admitted("PUT", "/api/workspaces/ws-1/sessions/ses_1/jobs"));
    assert!(!admitted("PATCH", "/api/workspaces/ws-1/sessions/ses_1/jobs"));
    assert!(!admitted("DELETE", "/api/workspaces/ws-1/sessions/ses_1/jobs"));
    assert!(admitted("POST", "/api/workspaces/ws-1/sessions/ses_1/jobs/cancel"));
}

#[tokio::test]
async fn multi_origin_pairing_binds_cookie_to_selected_origin_and_refuses_foreign_host_or_origin() {
    let dir = crate::shared::test_dir("multi-origin-remote");
    let first = "https://192.168.1.20:9898";
    let second = "https://10.0.0.5:9898";
    let origins = vec![first.to_owned(), second.to_owned(), "https://127.0.0.1:9898".to_owned()];
    let devices = devices::open_for_test(&dir, first.to_owned(), origins.clone());
    let auth = auth::Auth::new(auth::Settings {
        username: "fixture".into(),
        password: None,
        file: None,
        cookie: "fixture".into(),
        token: false,
        managed_local: false,
        skip: true,
        idle: Duration::from_secs(60),
        absolute: Duration::from_secs(60),
    })
    .unwrap();
    let (tx, _rx) = tokio::sync::mpsc::channel(1);
    let target = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let target_port = target.local_addr().unwrap().port();
    let page = axum::Router::new().route(
        "/",
        any(|mut request: Request| async move {
            let Some(key) = request.headers().get(header::SEC_WEBSOCKET_KEY) else {
                return "docs sidecar".into_response();
            };
            let accept = derive_accept_key(key.as_bytes());
            let upgrade = hyper::upgrade::on(&mut request);
            tokio::spawn(async move {
                if let Ok(stream) = upgrade.await {
                    let mut stream = hyper_util::rt::TokioIo::new(stream);
                    let _ = tokio::io::copy(&mut stream, &mut tokio::io::sink()).await;
                }
            });
            (
                Status::SWITCHING_PROTOCOLS,
                [
                    (header::CONNECTION, "upgrade"),
                    (header::UPGRADE, "websocket"),
                    (header::SEC_WEBSOCKET_ACCEPT, accept.as_str()),
                ],
            )
                .into_response()
        }),
    );
    let target_server = tokio::spawn(async move { axum::serve(target, page).await.unwrap() });
    let settings =
        settings::Settings::new(settings::document::Location::resolve(dir.join("config.yaml").to_str().unwrap()));
    std::fs::write(
        &settings.location.config,
        format!(
            "server:\n  sidecars:\n    - {{ id: docs, name: Docs, kind: port, port: {target_port}, insecure: true }}\n"
        ),
    )
    .unwrap();
    let native = opencode::Native::test_connection(([127, 0, 0, 1], 9).into());
    let app = Arc::new(App::new(
        auth,
        0,
        dir.clone(),
        dir.clone(),
        false,
        settings,
        serde_json::Value::Null,
        native,
        PathBuf::new(),
        Some(devices),
        files::watch::Watches::new(tx),
    ));

    // 1. Local status lists both non-loopback directOrigins and excludes loopback.
    let status = devices::status(State(app.clone()), None).await.0;
    assert_eq!(status["directOrigins"], json!([first, second]));

    // 2. Local pairing link issued for the second origin targets that exact origin.
    let issued =
        devices::issue(State(app.clone()), axum::body::Bytes::from(format!(r#"{{"origin":"{second}"}}"#))).await;
    assert_eq!(issued.status(), Status::OK);
    let body = axum::body::to_bytes(issued.into_body(), 4096).await.unwrap();
    let link: serde_json::Value = serde_json::from_slice(&body).unwrap();
    let url = link["url"].as_str().unwrap();
    let code = url.strip_prefix(&format!("{second}/remote-pair#")).expect(url);

    // 3. Spin up the real `admit` + `auth::remote_routes` stack over a loopback socket.
    let channel = tls::Channel {
        origin: first.to_owned(),
        origins: Arc::from(origins),
        ingress: false,
        socket: CancellationToken::new(),
        principal: Arc::new(std::sync::Mutex::new(None)),
    };
    let router = auth::remote_routes()
        .merge(crate::meta::routes())
        .merge(crate::sidecars::proxy::routes(Arc::new(crate::host::ui::Source::Absent)))
        .layer(from_fn_with_state((app.clone(), None), admit))
        .layer(Extension(channel))
        .with_state(app.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let base = format!("http://{addr}");

    // Unknown Host -> 421 Misdirected Request.
    let rogue =
        client.get(format!("{base}/api/auth/status")).header(header::HOST, "evil.invalid:9898").send().await.unwrap();
    assert_eq!(rogue.status(), Status::MISDIRECTED_REQUEST);

    // Foreign Origin on the second Host -> 403 Cross-origin request rejected.
    let cross = client
        .post(format!("{base}/api/remote-control/pair"))
        .header(header::HOST, "10.0.0.5:9898")
        .header(header::ORIGIN, first)
        .json(&json!({"code": code}))
        .send()
        .await
        .unwrap();
    assert_eq!(cross.status(), Status::FORBIDDEN);

    // Exchanging the code issued for `second` on `first` fails (401).
    let wrong_iface = client
        .post(format!("{base}/api/remote-control/pair"))
        .header(header::HOST, "192.168.1.20:9898")
        .header(header::ORIGIN, first)
        .json(&json!({"code": code}))
        .send()
        .await
        .unwrap();
    assert_eq!(wrong_iface.status(), Status::UNAUTHORIZED);

    // Exchanging on `second` succeeds and binds the device cookie to `second`.
    let paired = client
        .post(format!("{base}/api/remote-control/pair"))
        .header(header::HOST, "10.0.0.5:9898")
        .header(header::ORIGIN, second)
        .json(&json!({"code": code}))
        .send()
        .await
        .unwrap();
    assert_eq!(paired.status(), Status::OK);
    let cookie = paired.headers()[header::SET_COOKIE].to_str().unwrap().split(';').next().unwrap().to_owned();
    let pair_body: serde_json::Value = paired.json().await.unwrap();
    let device = pair_body["device"]["id"].as_str().unwrap().to_owned();

    // Cookie authenticates on `second`...
    let ok_status: serde_json::Value = client
        .get(format!("{base}/api/auth/status"))
        .header(header::HOST, "10.0.0.5:9898")
        .header(header::COOKIE, &cookie)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(ok_status["authenticated"], true);

    // ...but is rejected on `first`!
    let rejected_status: serde_json::Value = client
        .get(format!("{base}/api/auth/status"))
        .header(header::HOST, "192.168.1.20:9898")
        .header(header::COOKIE, &cookie)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(rejected_status["authenticated"], false);

    let get = |path| client.get(format!("{base}{path}")).header(header::HOST, "10.0.0.5:9898");
    let sidecar = || get("/sidecars/docs/").header(header::COOKIE, &cookie);
    let allows_sidecars = || async {
        get("/api/meta")
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap()
            .json::<serde_json::Value>()
            .await
            .unwrap()["sidecarsAllowed"]
            .as_bool()
            .unwrap()
    };
    assert!(!allows_sidecars().await);
    assert_eq!(sidecar().send().await.unwrap().status(), Status::NOT_FOUND);
    let path = &app.settings.location.config;
    let off = std::fs::read_to_string(path).unwrap();
    std::fs::write(path, format!("{off}  sidecarsOverDirectHttps: true\n")).unwrap();
    assert!(allows_sidecars().await);
    assert_eq!(sidecar().send().await.unwrap().text().await.unwrap(), "docs sidecar");
    assert_eq!(get("/sidecars/docs/").send().await.unwrap().status(), Status::NOT_FOUND);
    assert_eq!(sidecar().header(header::ORIGIN, first).send().await.unwrap().status(), Status::FORBIDDEN);
    assert_eq!(sidecar().header("x-codenomad-server-request", "1").send().await.unwrap().status(), Status::NOT_FOUND);
    let websocket = |origin: Option<&'static str>| {
        let mut request = format!("ws://{addr}/sidecars/docs/").into_client_request().unwrap();
        request.headers_mut().insert(header::HOST, HeaderValue::from_static("10.0.0.5:9898"));
        request.headers_mut().insert(header::COOKIE, cookie.parse().unwrap());
        if let Some(origin) = origin {
            request.headers_mut().insert(header::ORIGIN, HeaderValue::from_static(origin));
        }
        tokio_tungstenite::connect_async(request)
    };
    assert!(websocket(None).await.is_err());
    assert!(matches!(
        websocket(Some(first)).await,
        Err(tokio_tungstenite::tungstenite::Error::Http(response)) if response.status() == Status::FORBIDDEN
    ));
    let (mut socket, reply) = websocket(Some(second)).await.unwrap();
    assert_eq!(reply.status(), Status::SWITCHING_PROTOCOLS);
    std::fs::write(path, off).unwrap();
    assert!(!allows_sidecars().await);
    assert_eq!(sidecar().send().await.unwrap().status(), Status::NOT_FOUND);
    assert!(matches!(
        websocket(Some(second)).await,
        Err(tokio_tungstenite::tungstenite::Error::Http(response)) if response.status() == Status::NOT_FOUND
    ));

    assert_eq!(devices::revoke(State(app.clone()), axum::extract::Path(device)).await.status(), Status::NO_CONTENT);
    assert!(tokio::time::timeout(Duration::from_secs(2), socket.next()).await.is_ok());
    server.abort();
    target_server.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn host_header_matching_normalizes_case_and_default_https_port() {
    assert!(host_matches_origin("https://example.com", "example.com"));
    assert!(host_matches_origin("https://example.com", "EXAMPLE.COM"));
    assert!(host_matches_origin("https://example.com", "example.com:443"));
    assert!(host_matches_origin("https://example.com", "EXAMPLE.COM:443"));
    assert!(host_matches_origin("https://[::1]", "[::1]:443"));
    assert!(host_matches_origin("https://[2001:db8::1]", "[2001:DB8::1]:443"));
    assert!(host_matches_origin("https://example.com:8443", "EXAMPLE.COM:8443"));
    assert!(!host_matches_origin("https://example.com:8443", "example.com:8443:443"));
    assert!(!host_matches_origin("https://example.com:8443", "example.com"));
    assert!(!host_matches_origin("https://example.com", "example.com:8443"));
    assert!(!host_matches_origin("https://example.com", "other.example:443"));
}
