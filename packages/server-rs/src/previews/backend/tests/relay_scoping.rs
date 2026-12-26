use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::http::{HeaderMap, StatusCode as Status, header};
use reqwest::Client;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::super::{PROOF, routes};
use super::ssh_relay_app;

#[tokio::test]
async fn saved_relay_forwards_a_paired_browsers_writes_except_saved_servers_and_identity() {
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
            "/api/workspaces/fixture/files/media",
            get(|req: Request<Body>| async move {
                assert_eq!(req.uri().query(), Some("path=film.mp4"));
                assert_eq!(req.headers()[header::RANGE], "bytes=6-9");
                (Status::PARTIAL_CONTENT, [(header::CONTENT_RANGE, "bytes 6-9/10")], "tail")
            }),
        )
        .route(
            "/api/storage/config/{owner}",
            patch(move |Path(owner): Path<String>, Json(body): Json<Value>| {
                received.lock().unwrap().push((owner, body.clone()));
                async move { Json(body) }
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
        .route(entries, get(|| async { Json(json!({"data":[{"key":"codenomad.memory","value":"fixture memory"}]})) }))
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
    let multi_backend = json!({"settings":{"multiBackend":null}});
    let memory = json!({"memoryEnabled":false});
    let exposed = json!({"listeningMode":"all","httpsPort":10443,"sidecarsOverDirectHttps":true});
    let recent = json!({"recentFolders":[]});
    let read = Request::get("/api/backends/build/api/storage/state/ui?authoritative=1")
        .header(header::ORIGIN, origin)
        .header(PROOF, &proof)
        .body(Body::empty())
        .unwrap();
    let snapshot = remote.call(read).await.unwrap();
    assert_eq!(snapshot.headers()[REVISION], "snapshot");
    // The browser's video element only carries the proof in its URL. Keep it on this hop.
    let media = Request::get(format!(
        "/api/backends/build/api/workspaces/fixture/files/media?path=film.mp4&__codenomad_authority={}",
        proof.to_str().unwrap()
    ))
    .header(header::ORIGIN, origin)
    .header(header::RANGE, "bytes=6-9")
    .body(Body::empty())
    .unwrap();
    let media = remote.call(media).await.unwrap();
    assert_eq!(media.status(), Status::PARTIAL_CONTENT);
    assert_eq!(media.headers()[header::CONTENT_RANGE], "bytes 6-9/10");
    assert_eq!(media.headers()[header::CONTENT_LENGTH], "4");
    assert_eq!(to_bytes(media.into_body(), 4).await.unwrap().as_ref(), b"tail");
    for (target_path, body, status) in [
        ("/api/storage/config/ui", multi_backend.clone(), Status::OK),
        ("/api/storage/config/server", memory.clone(), Status::OK),
        ("/api/storage/config/server", exposed.clone(), Status::OK),
        ("/api/storage/config/server", json!({"serverId":"forged"}), Status::FORBIDDEN),
        ("/api/storage/config/%73erver", json!({"serverId":null}), Status::FORBIDDEN),
        (
            "/api/storage/config/server?conditional=atomic-v1",
            json!({"serverId":"forged","logLevel":"WARN"}),
            Status::FORBIDDEN,
        ),
        ("/api/storage/state/ui", json!({"remoteServers":[]}), Status::FORBIDDEN),
        (
            "/api/storage/state/ui?conditional=atomic-v1",
            json!({"remoteServers":[{"id":"x"}],"recentFolders":[]}),
            Status::FORBIDDEN,
        ),
        ("/api/storage/state/ui", recent.clone(), Status::OK),
    ] {
        let mut request = Request::patch(format!("/api/backends/build{target_path}"))
            .header(header::ORIGIN, origin)
            .header(header::CONTENT_TYPE, "application/json")
            .header(PROOF, &proof)
            .body(Body::from(body.to_string()))
            .unwrap();
        if body == recent {
            request.headers_mut().insert(REVISION, snapshot.headers()[REVISION].clone());
        }
        let response = remote.call(request).await.unwrap();
        assert_eq!(response.status(), status, "{target_path} {body}");
    }
    assert_eq!(
        *seen.lock().unwrap(),
        [
            ("ui".into(), multi_backend),
            ("server".into(), memory),
            ("server".into(), exposed),
            ("state/ui".into(), recent)
        ]
    );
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
        let body = if method == Method::PUT {
            Body::from(json!({"value":"fixture memory"}).to_string())
        } else {
            Body::empty()
        };
        let response = remote.call(request(method, "/codenomad.memory", body)).await.unwrap();
        assert_eq!(response.status(), Status::NO_CONTENT);
    }
    assert_eq!(
        *instruction_writes.lock().unwrap(),
        [(Method::PUT, "codenomad.memory".to_owned()), (Method::DELETE, "codenomad.memory".to_owned())]
    );
    let listed = remote.call(request(Method::GET, "", Body::empty())).await.unwrap();
    assert_eq!(listed.status(), Status::OK);
    let listed: Value = serde_json::from_slice(&to_bytes(listed.into_body(), 4096).await.unwrap()).unwrap();
    assert_eq!(listed["data"][0]["key"], "codenomad.memory");
    assert!(app.previews.close().await);
    peer_task.abort();
    let _ = std::fs::remove_dir_all(directory);
}

/// Nothing in the relay names this route or its headers: a new feature works through it as it is.
#[tokio::test]
async fn a_feature_added_tomorrow_passes_the_relay_with_its_headers() {
    use axum::{Json, Router, routing::get};
    const ASK: &str = "x-codenomad-tomorrow";
    const ANSWER: &str = "x-codenomad-tomorrow-answer";

    let (sent, mut seen) = tokio::sync::mpsc::unbounded_channel();
    let peer = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let peer_addr = peer.local_addr().unwrap();
    let upstream = Router::new()
        .route("/api/meta", get(|| async { Json(json!({"serverId":"fake-ssh","capabilities":[]})) }))
        .route("/api/auth/status", get(|| async { Json(json!({"authenticated":true})) }))
        .route(
            "/api/tomorrow/{name}",
            axum::routing::any(move |headers: HeaderMap| {
                sent.send(headers).unwrap();
                async { ([(ANSWER, "yes"), (PROOF, "private")], Json(json!([]))) }
            }),
        );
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
    let proof = &connected.headers()[PROOF];
    let response = client
        .put(format!("{base}/api/backends/build/api/tomorrow/a%20name"))
        .header(header::ORIGIN, &base)
        .header(PROOF, proof)
        .header(ASK, "1")
        .header("prefer", "cached")
        .header(header::COOKIE, "local=private")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), Status::OK);
    assert_eq!(response.headers()[ANSWER], "yes");
    assert!(!response.headers().contains_key(PROOF));
    let received = seen.try_recv().unwrap();
    assert_eq!((&received[ASK], &received["prefer"]), (&"1".parse().unwrap(), &"cached".parse().unwrap()));
    assert!(!received.contains_key(PROOF));
    assert!(received.get(header::COOKIE).is_none_or(|cookie| !cookie.to_str().unwrap().contains("local=")));
    assert!(app.previews.close().await);
    task.abort();
    peer_task.abort();
    let _ = std::fs::remove_dir_all(directory);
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
