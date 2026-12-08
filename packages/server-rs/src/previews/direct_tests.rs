//! A session preview's capability token admits its content on a direct HTTPS listener too.
use std::{path::PathBuf, sync::Arc, time::Duration};

use axum::{
    Extension,
    extract::{OriginalUri, State},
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

const ORIGIN: &str = "https://192.168.1.20:9898";
const HOST: &str = "192.168.1.20:9898";

#[tokio::test]
async fn direct_https_preview_content_admits_its_token_while_previews_are_on() {
    let dir = TempDir(std::env::temp_dir().join(format!("cn-direct-preview-{}", uuid::Uuid::new_v4())));
    std::fs::create_dir_all(&dir.0).unwrap();
    let devices_lock = devices::open_for_test(&dir.0, ORIGIN.into(), vec![ORIGIN.to_owned()]);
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

    // The previewed page, and a preview of it created locally.
    let target = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let target_port = target.local_addr().unwrap().port();
    let page = axum::Router::new().fallback(|OriginalUri(uri): OriginalUri| async move {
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

    let channel = tls::Channel {
        origin: ORIGIN.to_owned(),
        origins: Arc::from(vec![ORIGIN.to_owned()]),
        ingress: false,
        socket: CancellationToken::new(),
        principal: Arc::new(std::sync::Mutex::new(None)),
    };
    let router = auth::routes()
        .merge(auth::remote_routes())
        .merge(crate::previews::routes())
        .layer(from_fn_with_state((app.clone(), None), remote::admit))
        .layer(Extension(channel))
        .with_state(app.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let read = || client.get(format!("http://{addr}{proxy_url}")).header(header::HOST, HOST).send();

    let admitted = read().await.unwrap();
    assert_eq!(admitted.status(), Status::OK);
    assert_eq!(admitted.text().await.unwrap(), "preview page");

    // With remote previews off, the direct listener refuses new content requests.
    let disabled =
        devices::set_previews(State(app.clone()), axum::body::Bytes::from_static(br#"{"enabled":false}"#)).await;
    assert_eq!(disabled.status(), Status::OK);
    assert_eq!(read().await.unwrap().status(), Status::NOT_FOUND);

    server.abort();
    target_server.abort();
}
