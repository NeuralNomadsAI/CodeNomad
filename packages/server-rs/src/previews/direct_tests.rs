//! A session preview's capability token admits its content on a direct HTTPS listener too.
use std::{path::PathBuf, sync::Arc, time::Duration};

use axum::{
    extract::State,
    http::{StatusCode as Status, header},
    middleware::from_fn_with_state,
};
use serde_json::Value;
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

#[tokio::test]
async fn direct_https_preview_content_admits_its_token_while_previews_are_on() {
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
    let base = tls.origin.clone();
    let own_host = base.strip_prefix("https://").unwrap();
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
        opencode::Native::connect("opencode").unwrap(),
        PathBuf::new(),
        Some(devices_lock),
        files::watch::Watches::new(tx),
    ));

    // The previewed page, and a preview of it created locally.
    let target = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let target_port = target.local_addr().unwrap().port();
    let page = axum::Router::new().route("/app", axum::routing::get(|| async { "preview page" }));
    let target_server = tokio::spawn(async move { axum::serve(target, page).await.unwrap() });
    let local = axum::http::Request::builder()
        .method(axum::http::Method::POST)
        .uri("/api/previews")
        .header(header::CONTENT_TYPE, "application/json")
        .body(axum::body::Body::from(format!(
            r#"{{"sessionId":"ses_direct","url":"http://127.0.0.1:{target_port}/app"}}"#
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
    let ca = std::fs::read(dir.0.join("tls/ca-cert.pem")).unwrap();
    let ca = reqwest::Certificate::from_pem(&ca).unwrap();
    let client = reqwest::Client::builder().no_proxy().add_root_certificate(ca).build().unwrap();
    let read = |host: &str| client.get(format!("{base}{proxy_url}")).header(header::HOST, host);
    let forwarded = |host: &str| {
        read(host)
            .header("x-forwarded-host", "wrong.example.com")
            .header("x-forwarded-for", "127.0.0.1")
            .header("x-forwarded-proto", "http")
            .header("x-codenomad-backend-authority", "untrusted")
    };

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
