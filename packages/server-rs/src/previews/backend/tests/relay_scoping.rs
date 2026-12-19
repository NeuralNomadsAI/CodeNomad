use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::http::{HeaderMap, StatusCode as Status, header};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use reqwest::{Client, Url};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::super::{PROOF, routes};
use super::ssh_relay_app;
use crate::settings::Kind;

#[tokio::test]
async fn remote_memory_relay_checks_writes_and_projects_large_replies() {
    const REVISION: &str = "x-codenomad-recent-folders-revision";
    use axum::{
        Extension, Json, Router,
        body::{Body, to_bytes},
        extract::Path,
        http::{Method, Request},
        routing::{any, get, patch},
    };
    use hyper::service::Service;
    use hyper_util::service::TowerToHyperService;

    let seen = Arc::new(Mutex::new(Vec::new()));
    let received = seen.clone();
    let instruction_writes = Arc::new(Mutex::new(Vec::new()));
    let received_instructions = instruction_writes.clone();
    let entries = "/workspaces/fixture/instance/api/experimental/session/ses_1/instructions/entries";
    let peer = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let peer_addr = peer.local_addr().unwrap();
    let upstream = Router::new()
        .route("/api/meta", get(|| async { Json(json!({"serverId":"fake-ssh","capabilities":[]})) }))
        .route("/api/auth/status", get(|| async { Json(json!({"authenticated":true})) }))
        .route(
            "/api/storage/config/{owner}",
            patch(move |Path(owner): Path<String>, Json(body): Json<Value>| {
                received.lock().unwrap().push((owner, body.clone()));
                async move {
                    if body.get("logLevel").is_some() {
                        Json(json!({"memoryEnabled":true, "padding": "x".repeat(8 * 1024 * 1024)}))
                    } else {
                        Json(body)
                    }
                }
            }),
        )
        .route(
            "/api/storage/state/ui",
            get(|| async { ([(REVISION, "snapshot")], Json(json!({}))) }).patch({
                let received = seen.clone();
                move |headers: HeaderMap, Json(body): Json<Value>| {
                    assert_eq!(headers[REVISION], "snapshot");
                    received.lock().unwrap().push(("state/ui".into(), body.clone()));
                    async move { Json(body) }
                }
            }),
        )
        .route(
            entries,
            get(|| async {
                Json(json!({"data":[
                    {"key":"codenomad.memory","value":"fixture memory"},
                    {"key":"codenomad.voice-mode","value":"x".repeat(8 * 1024 * 1024)}
                ]}))
            }),
        )
        .route(
            &format!("{entries}/{{key}}"),
            any(move |method: Method, Path(key): Path<String>| {
                received_instructions.lock().unwrap().push((method, key));
                async { Status::NO_CONTENT }
            }),
        );
    let peer_task = tokio::spawn(async move { axum::serve(peer, upstream).await.unwrap() });

    let directory = crate::shared::test_dir("ssh-relay-config");
    let (app, expected) = ssh_relay_app(&directory, 0, peer_addr);
    let host = routes().layer(Extension(crate::auth::Principal(CancellationToken::new()))).with_state(app.clone());
    let connect = Request::post("/api/remote-servers/build/connect")
        .header(header::HOST, "127.0.0.1:9090")
        .header(header::ORIGIN, "http://127.0.0.1:9090")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json!({"expected":expected}).to_string()))
        .unwrap();
    let connected = TowerToHyperService::new(host.clone()).call(connect).await.unwrap();
    assert_eq!(connected.status(), Status::OK);
    let proof = connected.headers()[PROOF].clone();

    let origin = "https://browser.example.test";
    let channel = crate::auth::tls::Channel {
        origin: origin.to_owned(),
        origins: Arc::from(vec![origin.to_owned()]),
        ingress: false,
        socket: CancellationToken::new(),
        principal: Arc::new(Mutex::new(None)),
    };
    let remote = TowerToHyperService::new(
        host.layer(Extension(crate::auth::remote::BrowserDevice(uuid::Uuid::new_v4()))).layer(Extension(channel)),
    );
    let locale = json!({"settings":{"locale":"fr"}});
    let memory = json!({"memoryEnabled":false});
    let log_level = json!({"logLevel":"INFO"});
    let recent = json!({"recentFolders":[]});
    let read = Request::get("/api/backends/build/api/storage/state/ui?authoritative=1")
        .header(header::ORIGIN, origin)
        .header(PROOF, &proof)
        .body(Body::empty())
        .unwrap();
    let snapshot = remote.call(read).await.unwrap();
    assert_eq!(snapshot.headers()[REVISION], "snapshot");
    for (opted_in, target_path, body, status) in [
        (false, "/api/storage/config/ui", locale.clone(), Status::OK),
        (false, "/api/storage/config/server", memory.clone(), Status::FORBIDDEN),
        (true, "/api/storage/config/ui", json!({"settings":null}), Status::FORBIDDEN),
        (true, "/api/storage/config/server", json!({"listeningMode":"all"}), Status::FORBIDDEN),
        (false, "/api/storage/config/server", json!({"listeningMode":"all","logLevel":"WARN"}), Status::FORBIDDEN),
        (true, "/api/storage/config/server", json!({"listeningMode":null}), Status::FORBIDDEN),
        (true, "/api/storage/config/server", json!({"sidecarsOverDirectHttps":true}), Status::FORBIDDEN),
        (true, "/api/storage/config/server", json!({"sidecarsOverDirectHttps":false}), Status::FORBIDDEN),
        (false, "/api/storage/config/server", json!({"serverId":"forged"}), Status::FORBIDDEN),
        (true, "/api/storage/config/server", json!({"serverId":null}), Status::FORBIDDEN),
        (
            false,
            "/api/storage/config/server?conditional=atomic-v1",
            json!({"serverId":"forged","logLevel":"WARN"}),
            Status::FORBIDDEN,
        ),
        (false, "/api/storage/state/ui", json!({"remoteServers":[]}), Status::FORBIDDEN),
        (true, "/api/storage/state/ui", json!({"remoteServers":null}), Status::FORBIDDEN),
        (
            false,
            "/api/storage/state/ui?conditional=atomic-v1",
            json!({"remoteServers":[{"id":"x"}],"recentFolders":[]}),
            Status::FORBIDDEN,
        ),
        (false, "/api/storage/state/ui", recent.clone(), Status::OK),
        (true, "/api/storage/config/server", memory.clone(), Status::OK),
        (false, "/api/storage/config/server", log_level.clone(), Status::OK),
        (true, "/api/storage/config/server", log_level.clone(), Status::OK),
    ] {
        let flag = opted_in.then_some(true);
        assert!(app.settings.patch(Kind::Config, "ui", &json!({"settings":{"multiBackend":flag}})).is_ok());
        let mut request = Request::patch(format!("/api/backends/build{target_path}"))
            .header(header::ORIGIN, origin)
            .header(header::CONTENT_TYPE, "application/json")
            .header(PROOF, &proof)
            .body(Body::from(body.to_string()))
            .unwrap();
        if body == recent {
            request.headers_mut().insert(REVISION, snapshot.headers()[REVISION].clone());
        }
        let before = seen.lock().unwrap().len();
        let response = remote.call(request).await.unwrap();
        assert_eq!(response.status(), status, "{target_path} {body}");
        if body == log_level {
            let bytes = to_bytes(response.into_body(), 9 * 1024 * 1024).await.unwrap();
            let saved: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(saved["padding"].as_str().unwrap().len(), 8 * 1024 * 1024);
            assert_eq!(saved.get("memoryEnabled").and_then(Value::as_bool), flag);
        }
        assert_eq!(seen.lock().unwrap().len(), before + usize::from(status == Status::OK), "{target_path} {body}");
    }
    assert_eq!(
        *seen.lock().unwrap(),
        [
            ("ui".into(), locale),
            ("state/ui".into(), recent),
            ("server".into(), memory),
            ("server".into(), log_level.clone()),
            ("server".into(), log_level)
        ]
    );
    assert!(app.settings.patch(Kind::Config, "ui", &json!({"settings":{"multiBackend":null}})).is_ok());
    let request = |method: Method, suffix: &str, body| {
        Request::builder()
            .method(method)
            .uri(format!("/api/backends/build{entries}{suffix}"))
            .header(header::ORIGIN, origin)
            .header(header::CONTENT_TYPE, "application/json")
            .header(PROOF, &proof)
            .body(body)
            .unwrap()
    };
    for method in [Method::PUT, Method::DELETE] {
        let body = || {
            if method == Method::PUT { Body::from(json!({"value":"fixture voice"}).to_string()) } else { Body::empty() }
        };
        let protected = remote.call(request(method.clone(), "/codenomad.memory", body())).await.unwrap();
        assert_eq!(protected.status(), Status::NOT_FOUND);
        let allowed = remote.call(request(method.clone(), "/codenomad.voice-mode", body())).await.unwrap();
        assert_eq!(allowed.status(), Status::NO_CONTENT);
    }
    assert_eq!(
        *instruction_writes.lock().unwrap(),
        [(Method::PUT, "codenomad.voice-mode".to_owned()), (Method::DELETE, "codenomad.voice-mode".to_owned())]
    );
    let projected = remote.call(request(Method::GET, "", Body::empty())).await.unwrap();
    assert_eq!(projected.status(), Status::OK);
    let projected: Value =
        serde_json::from_slice(&to_bytes(projected.into_body(), 9 * 1024 * 1024).await.unwrap()).unwrap();
    let rows = projected["data"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["key"], "codenomad.voice-mode");
    assert_eq!(rows[0]["value"].as_str().unwrap().len(), 8 * 1024 * 1024);
    assert!(app.previews.close().await);
    peer_task.abort();
    let _ = std::fs::remove_dir_all(directory);
}

#[tokio::test]
async fn saved_relay_scopes_calendar_selection_and_git_truncation_to_their_gets() {
    use axum::{Json, Router, http::Uri, routing::get};
    const CALENDAR: &str = "/api/workspaces/fixture/missions/calendars";
    const STATUS: &str = "/api/workspaces/fixture/worktrees/root/git-status";
    const MISSION: &str = "x-codenomad-calendar-mission";
    const TRUNCATED: &str = "x-codenomad-git-status-truncated";
    const LIMIT: &str = "x-codenomad-git-status-limit";

    let (sent, mut seen) = tokio::sync::mpsc::unbounded_channel();
    let peer = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let peer_addr = peer.local_addr().unwrap();
    let upstream = Router::new()
        .route("/api/meta", get(|| async { Json(json!({"serverId":"fake-ssh","capabilities":[]})) }))
        .route("/api/auth/status", get(|| async { Json(json!({"authenticated":true})) }))
        .fallback(move |uri: Uri, headers: HeaderMap| {
            assert!(!headers.contains_key("x-codenomad-calendar-other"));
            sent.send(headers.get(MISSION).cloned()).unwrap();
            async move {
                let mut reply = HeaderMap::new();
                reply.insert("x-codenomad-git-status-other", "private".parse().unwrap());
                if uri != STATUS {
                    reply.insert(TRUNCATED, "1".parse().unwrap());
                    reply.insert(LIMIT, "8192".parse().unwrap());
                }
                (reply, Json(json!([])))
            }
        });
    let peer_task = tokio::spawn(async move { axum::serve(peer, upstream).await.unwrap() });

    let directory = crate::shared::test_dir("relay-inventories");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (app, expected) = ssh_relay_app(&directory, address.port(), peer_addr);
    let host =
        routes().layer(axum::middleware::from_fn_with_state(app.clone(), crate::auth::admit)).with_state(app.clone());
    let task = tokio::spawn(async move { axum::serve(listener, host).await.unwrap() });
    let base = format!("http://{address}");
    let client = Client::builder().no_proxy().timeout(Duration::from_secs(10)).build().unwrap();
    let connected = client
        .post(format!("{base}/api/remote-servers/build/connect"))
        .header(header::ORIGIN, &base)
        .json(&json!({"expected":expected}))
        .send()
        .await
        .unwrap();
    assert_eq!(connected.status(), Status::OK);
    let relay = format!("{base}/api/backends/build");
    let get = |path: &str| client.get(format!("{relay}{path}")).header(PROOF, &connected.headers()[PROOF]);
    let target = URL_SAFE_NO_PAD.encode("msn_root");
    for request in [
        get(CALENDAR),
        get(STATUS).header(MISSION, &target),
        get("/api/workspaces/fixture/missions/creation/git-status").header(MISSION, &target),
        get("/workspaces/fixture/instance/api/missions/calendars").header(MISSION, &target),
        client.head(format!("{relay}{CALENDAR}")).header(PROOF, &connected.headers()[PROOF]).header(MISSION, &target),
        client.head(format!("{relay}{STATUS}?hideWhitespace=1")).header(PROOF, &connected.headers()[PROOF]),
    ] {
        let response = request.send().await.unwrap();
        assert_eq!(response.status(), Status::OK);
        assert_eq!(seen.try_recv().unwrap(), None);
        assert!(!response.headers().contains_key(TRUNCATED));
        assert!(!response.headers().contains_key(LIMIT));
    }
    let calendar =
        get(CALENDAR).header(MISSION, &target).header("x-codenomad-calendar-other", "private").send().await.unwrap();
    assert_eq!(calendar.status(), Status::OK);
    let selection = seen.try_recv().unwrap();
    let git = get(&format!("{STATUS}?hideWhitespace=1")).send().await.unwrap();
    assert_eq!(git.status(), Status::OK);
    assert!(!git.headers().contains_key("x-codenomad-git-status-other"));
    let field = |name| git.headers().get(name).map(|v| v.to_str().unwrap());
    let actual = (selection.as_ref().map(|v| v.to_str().unwrap()), field(TRUNCATED), field(LIMIT));
    assert!(app.previews.close().await);
    task.abort();
    peer_task.abort();
    let _ = std::fs::remove_dir_all(directory);
    assert_eq!(actual, (Some(target.as_str()), Some("1"), Some("8192")));
}

#[test]
fn outline_tools_relay_forwards_only_one_supported_option_on_outline_posts() {
    use axum::http::Method;
    const HEADER: &str = "x-codenomad-outline-tools";
    const OUTLINE: &str = "/api/workspaces/fixture/session-history/outline";
    let client = Client::builder().no_proxy().build().unwrap();
    let origin = Url::parse("https://saved.example.test").unwrap();
    let forwarded = |method: Method, path: &str, values: &[&str]| {
        let mut headers = HeaderMap::new();
        for value in values {
            headers.append(HEADER, value.parse().unwrap());
        }
        headers.insert("x-codenomad-outline-other", "1".parse().unwrap());
        let target = origin.join(path).unwrap();
        let request =
            super::super::relay::relay_request(&client, &method, target, "fixture", &headers, false).build().unwrap();
        assert!(!request.headers().contains_key("x-codenomad-outline-other"));
        request.headers().get_all(HEADER).iter().map(|v| v.to_str().unwrap().to_owned()).collect::<Vec<_>>()
    };
    assert_eq!(forwarded(Method::POST, OUTLINE, &["1"]), ["1"]);
    for values in [&[][..], &["2"], &["1", "1"], &["1", "2"], &["1, 1"]] {
        assert!(forwarded(Method::POST, OUTLINE, values).is_empty());
    }
    assert!(forwarded(Method::GET, OUTLINE, &["1"]).is_empty());
    for path in [
        "/api/workspaces/fixture/session-history/outlinePreview",
        "/api/workspaces/fixture/session-history/window",
        "/api/workspaces/fixture/extra/session-history/outline",
        "/api/workspaces//session-history/outline",
    ] {
        assert!(forwarded(Method::POST, path, &["1"]).is_empty());
    }
}

#[tokio::test]
async fn saved_relay_preserves_etag_revalidation_for_opencode_catalog_routes() {
    use axum::{Json, Router, body::Body, response::IntoResponse, routing::get};

    const MODEL: &str = "/workspaces/fixture/instance/api/model";
    const AGENT: &str = "/workspaces/fixture/instance/api/agent";
    const PROVIDER: &str = "/workspaces/fixture/instance/api/provider";
    const CONFIG: &str = "/workspaces/fixture/instance/api/config";
    const SESSION: &str = "/workspaces/fixture/instance/api/session";
    const TAG: &str = r#"W/"models-v1""#;

    let peer = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let peer_addr = peer.local_addr().unwrap();
    let upstream = Router::new()
        .route("/api/meta", get(|| async { Json(json!({"serverId":"fake-ssh","capabilities":[]})) }))
        .route("/api/auth/status", get(|| async { Json(json!({"authenticated":true})) }))
        .route(
            MODEL,
            get(|headers: HeaderMap| async move {
                let mut reply = HeaderMap::new();
                reply.insert(header::ETAG, TAG.parse().unwrap());
                reply.insert(header::CACHE_CONTROL, "no-cache".parse().unwrap());
                reply.insert(header::VARY, "Accept-Encoding, Authorization, X-OpenCode-Directory".parse().unwrap());
                if headers.get(header::IF_NONE_MATCH).and_then(|v| v.to_str().ok()) == Some(TAG) {
                    (Status::NOT_MODIFIED, reply, Body::empty()).into_response()
                } else {
                    (Status::OK, reply, Json(json!({"models":["m1"]}))).into_response()
                }
            }),
        )
        .route(
            AGENT,
            get(|| async {
                let mut reply = HeaderMap::new();
                reply.insert(header::ETAG, TAG.parse().unwrap());
                reply.insert(header::CACHE_CONTROL, "no-cache".parse().unwrap());
                reply.insert(header::VARY, "*".parse().unwrap());
                (Status::OK, reply, Json(json!([]))).into_response()
            }),
        )
        .route(
            PROVIDER,
            get(|| async {
                let mut reply = HeaderMap::new();
                reply.insert(header::ETAG, TAG.parse().unwrap());
                reply.insert(header::CACHE_CONTROL, "no-cache".parse().unwrap());
                reply.insert(header::VARY, "Accept-Encoding".parse().unwrap());
                (Status::INTERNAL_SERVER_ERROR, reply, Json(json!({"error":"boom"}))).into_response()
            }),
        )
        .route(
            CONFIG,
            get(|| async {
                let mut reply = HeaderMap::new();
                reply.insert(header::ETAG, TAG.parse().unwrap());
                reply.insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
                reply.insert(header::VARY, "Accept-Encoding".parse().unwrap());
                (Status::OK, reply, Json(json!({}))).into_response()
            }),
        )
        .route(
            SESSION,
            get(|| async {
                let mut reply = HeaderMap::new();
                reply.insert(header::ETAG, TAG.parse().unwrap());
                reply.insert(header::CACHE_CONTROL, "no-cache".parse().unwrap());
                reply.insert(header::VARY, "Accept-Encoding".parse().unwrap());
                (Status::OK, reply, Json(json!([]))).into_response()
            }),
        );
    let peer_task = tokio::spawn(async move { axum::serve(peer, upstream).await.unwrap() });

    let directory = crate::shared::test_dir("relay-etag");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (app, expected) = ssh_relay_app(&directory, address.port(), peer_addr);
    let host =
        routes().layer(axum::middleware::from_fn_with_state(app.clone(), crate::auth::admit)).with_state(app.clone());
    let task = tokio::spawn(async move { axum::serve(listener, host).await.unwrap() });
    let base = format!("http://{address}");
    let client = Client::builder().no_proxy().timeout(Duration::from_secs(10)).build().unwrap();
    let connected = client
        .post(format!("{base}/api/remote-servers/build/connect"))
        .header(header::ORIGIN, &base)
        .json(&json!({"expected":expected}))
        .send()
        .await
        .unwrap();
    assert_eq!(connected.status(), Status::OK);
    let proof = connected.headers()[PROOF].clone();
    let relay = format!("{base}/api/backends/build");

    let first = client.get(format!("{relay}{MODEL}")).header(PROOF, &proof).send().await.unwrap();
    assert_eq!(first.status(), Status::OK);
    assert_eq!(first.headers()[header::ETAG], TAG);
    assert_eq!(first.headers()[header::CACHE_CONTROL], "private, no-cache");
    assert_eq!(
        first.headers()[header::VARY],
        "Accept-Encoding, Authorization, X-OpenCode-Directory, X-CodeNomad-Backend-Authority, Origin"
    );
    assert_eq!(first.json::<Value>().await.unwrap(), json!({"models":["m1"]}));

    let head = client.head(format!("{relay}{MODEL}")).header(PROOF, &proof).send().await.unwrap();
    assert_eq!(head.status(), Status::OK);
    assert_eq!(head.headers()[header::ETAG], TAG);
    assert_eq!(head.headers()[header::CACHE_CONTROL], "private, no-cache");
    assert!(head.bytes().await.unwrap().is_empty());

    let revalidated = client
        .get(format!("{relay}{MODEL}"))
        .header(PROOF, &proof)
        .header(header::IF_NONE_MATCH, TAG)
        .send()
        .await
        .unwrap();
    assert_eq!(revalidated.status(), Status::NOT_MODIFIED);
    assert_eq!(revalidated.headers()[header::ETAG], TAG);
    assert_eq!(revalidated.headers()[header::CACHE_CONTROL], "private, no-cache");
    assert_eq!(
        revalidated.headers()[header::VARY],
        "Accept-Encoding, Authorization, X-OpenCode-Directory, X-CodeNomad-Backend-Authority, Origin"
    );
    assert!(revalidated.bytes().await.unwrap().is_empty());

    // Wildcard Vary stays `*` on the wire even after the outer CORS layer runs.
    let star = client.get(format!("{relay}{AGENT}")).header(PROOF, &proof).send().await.unwrap();
    assert_eq!(star.status(), Status::OK);
    assert_eq!(star.headers()[header::CACHE_CONTROL], "private, no-cache");
    assert_eq!(star.headers()[header::VARY], "*");

    // Error responses, upstream no-store, and non-catalog routes stay Cache-Control: no-store.
    for (path, expected_status) in
        [(PROVIDER, Status::INTERNAL_SERVER_ERROR), (CONFIG, Status::OK), (SESSION, Status::OK)]
    {
        let res = client.get(format!("{relay}{path}")).header(PROOF, &proof).send().await.unwrap();
        assert_eq!(res.status(), expected_status, "{path}");
        assert_eq!(res.headers()[header::CACHE_CONTROL], "no-store", "{path}");
        assert_eq!(res.headers()[header::VARY], "Origin", "{path}");
    }

    assert!(app.previews.close().await);
    task.abort();
    peer_task.abort();
    let _ = std::fs::remove_dir_all(directory);
}
