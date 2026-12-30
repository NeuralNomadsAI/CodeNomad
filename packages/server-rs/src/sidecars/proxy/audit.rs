use super::*;
use crate::sidecars::{create, load, refresh, remove, update};
use axum::extract::Path;
use tokio::net::TcpListener;

struct Fixture(Shared);

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0.data);
    }
}

fn fixture() -> Fixture {
    let dir = crate::shared::test_dir("sidecar");
    let auth = auth::Auth::new(auth::Settings {
        username: "test".into(),
        password: None,
        file: None,
        cookie: "test".into(),
        token: false,
        managed_local: false,
        skip: true,
        idle: Duration::from_secs(60),
        absolute: Duration::from_secs(60),
    })
    .unwrap();
    let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
        dir.join("config.yaml").to_str().unwrap(),
    ));
    let (tx, _) = tokio::sync::mpsc::channel(1);
    Fixture(Arc::new(crate::App::new(
        auth,
        0,
        dir.clone(),
        dir,
        false,
        settings,
        serde_json::Value::Null,
        crate::opencode::Native::test_connection(([127, 0, 0, 1], 9).into()),
        Default::default(),
        None,
        crate::files::watch::Watches::new(tx),
    )))
}

fn headers() -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
    headers
}

async fn register(app: &Shared, port: u16, mode: &str) {
    let input = json!({"name":"Docs","port":port,"prefixMode":mode,"insecure":true});
    let response = create(State(app.clone()), headers(), input.to_string().into()).await.unwrap();
    assert_eq!(response.status(), Status::CREATED);
}

#[tokio::test]
async fn audit_prefs_sidecar_rename_notifies_other_clients() {
    let app = &fixture().0;
    let service = TcpListener::bind("127.0.0.1:0").await.unwrap();
    register(app, service.local_addr().unwrap().port(), "strip").await;
    let sub = app.events.subscribe();
    let input = json!({"name":"Manual","insecure":true});
    let saved = update(State(app.clone()), Path("docs".into()), headers(), input.to_string().into()).await.unwrap();
    assert_eq!(saved.0.name, "Manual");
    while let crate::events::Next::Frame(frame) = app.events.pop(&sub) {
        let event: serde_json::Value = serde_json::from_str(&frame).unwrap();
        if event["type"] == "sidecar.updated" && event["sidecar"]["name"] == "Manual" {
            return;
        }
    }
    panic!("a rename with an unchanged running status was not published");
}

#[tokio::test]
async fn audit_prefs_sidecar_old_probe_cannot_mark_new_port_running() {
    let app = &fixture().0;
    let stopped = tokio::net::TcpSocket::new_v4().unwrap();
    stopped.bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let live = TcpListener::bind("127.0.0.1:0").await.unwrap();
    register(app, live.local_addr().unwrap().port(), "strip").await;
    let mut old = std::pin::pin!(refresh(app, "docs"));
    assert!(futures_util::poll!(old.as_mut()).is_pending());
    let input = json!({"port":stopped.local_addr().unwrap().port(),"insecure":true});
    let saved = update(State(app.clone()), Path("docs".into()), headers(), input.to_string().into()).await.unwrap();
    assert_eq!(saved.0.status, "stopped");
    old.await;
    assert_eq!(app.sidecars.lock().unwrap()[0].status, "stopped");
}

#[tokio::test]
async fn audit_prefs_sidecar_delete_preserves_newer_config_entry() {
    use crate::settings::{Kind, patch_owner};
    let app = &fixture().0;
    let service = TcpListener::bind("127.0.0.1:0").await.unwrap();
    register(app, service.local_addr().unwrap().port(), "strip").await;
    let mut entries = app.settings.owner(Kind::Config, "server")["sidecars"].clone();
    entries.as_array_mut().unwrap().push(json!({"id":"api","kind":"port","name":"API","port":8000}));
    patch_owner(app, Kind::Config, "server", json!({"sidecars":entries})).map_err(|e| e.message()).unwrap();
    assert_eq!(remove(State(app.clone()), Path("docs".into())).await.unwrap(), Status::NO_CONTENT);
    let persisted = load(&app.settings.owner(Kind::Config, "server"));
    assert!(!persisted.iter().any(|entry| entry.id == "docs"));
    assert!(persisted.iter().any(|entry| entry.id == "api"), "unrelated registration lost");
}

#[tokio::test]
async fn audit_prefs_sidecar_registered_id_is_routable() {
    let app = &fixture().0;
    let service = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let name = "a".repeat(101);
    let input = json!({"name":name,"port":service.local_addr().unwrap().port(),"insecure":true});
    let saved = match create(State(app.clone()), headers(), input.to_string().into()).await {
        Err((Status::BAD_REQUEST, _)) => return,
        other => other.unwrap(),
    };
    let bytes = to_bytes(saved.into_body(), 4096).await.unwrap();
    let item: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    let server = tokio::spawn(async move {
        axum::serve(service, Router::new().fallback(|| async { "docs" })).await.unwrap();
    });
    let path = format!("{}/", base(item["id"].as_str().unwrap()));
    let response = forward(app, &path).await;
    server.abort();
    assert_eq!(response, "docs");
}

async fn forward(app: &Shared, path: &str) -> String {
    let request = axum::http::Request::builder().uri(path).body(Body::empty()).unwrap();
    let ui = axum::Extension(Arc::new(crate::host::ui::Source::Absent));
    let response = relay(State(app.clone()), ui, request).await;
    let bytes = to_bytes(response.into_body(), 4096).await.unwrap();
    String::from_utf8(bytes.to_vec()).unwrap()
}

async fn echoed_path(mode: &str, path: &str) -> String {
    let app = &fixture().0;
    let service = TcpListener::bind("127.0.0.1:0").await.unwrap();
    register(app, service.local_addr().unwrap().port(), mode).await;
    let server = tokio::spawn(async move {
        let router = Router::new().fallback(|uri: axum::http::Uri| async move { uri.to_string() });
        axum::serve(service, router).await.unwrap();
    });
    let response = forward(app, path).await;
    server.abort();
    response
}

#[tokio::test]
async fn audit_prefs_sidecar_preserve_root_keeps_trailing_slash() {
    assert_eq!(echoed_path("preserve", "/sidecars/docs/").await, "/sidecars/docs/");
}

#[tokio::test]
async fn audit_prefs_sidecar_encoded_filename_keeps_query() {
    assert_eq!(echoed_path("strip", "/sidecars/docs/a%23b.txt?v=1").await, "/a%23b.txt?v=1");
}

fn network_redirect(location: &'static str) -> HeaderValue {
    let doc = serde_json::from_value(json!({"sidecars":[
        {"id":"docs","kind":"port","name":"Docs","port":3000}
    ]}))
    .unwrap();
    let mut headers = HeaderMap::new();
    headers.insert(header::LOCATION, HeaderValue::from_static(location));
    rewrite_location(&mut headers, &load(&doc)[0], "http://127.0.0.1:3000");
    headers.remove(header::LOCATION).unwrap()
}

#[test]
fn audit_prefs_sidecar_network_redirect_keeps_destination() {
    assert_eq!(network_redirect("//static.example.org/docs"), "//static.example.org/docs");
}

#[test]
fn audit_prefs_sidecar_same_origin_network_redirect_stays_proxied() {
    assert_eq!(network_redirect("//127.0.0.1:3000/login"), "/sidecars/docs/login");
}

#[test]
fn sidecar_upgrade_id_csp_and_uri_helpers_preserve_parity() {
    for (path, expected) in [
        ("/sidecars/app", Some("app")),
        ("/sidecars/app/", Some("app")),
        ("/sidecars/app/ws/1", Some("app")),
        ("/sidecars/", None),
        ("/sidecars//ws", None),
        ("/sidecars", None),
        ("/other/app", None),
        ("/sidecars/app/a\nb", None),
    ] {
        assert_eq!(upgrade_id(path), expected, "{path:?}");
    }
    assert_eq!(
        strip_frame_ancestors(b"default-src 'self', img-src data:; script-src 'self'"),
        Some(HeaderValue::from_static("default-src 'self', img-src data:; script-src 'self'"))
    );
    assert_eq!(strip_frame_ancestors(b"a, , b"), Some(HeaderValue::from_static("a, b")));
    assert_eq!(strip_frame_ancestors(b"FRAME-ANCESTORS 'none'"), None);
    assert!(matches!(decode_uri("/api/v1"), Some(Cow::Borrowed("/api/v1"))));

    let mut source = HeaderMap::new();
    source.append(header::CONNECTION, "Keep-Alive, X-Custom-Hop".parse().unwrap());
    source.append("x-custom-hop", "1".parse().unwrap());
    let target = Url::parse("http://127.0.0.1:3000/x").unwrap();
    assert!(!request_headers(&source, &target, "codenomad_session", false).contains_key("x-custom-hop"));
    assert!(request_headers(&source, &target, "codenomad_session", true).contains_key("x-custom-hop"));
}
