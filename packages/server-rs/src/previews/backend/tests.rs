use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::http::{HeaderMap, StatusCode as Status, header};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use reqwest::{Client, Url};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::{
    EXPECTED_SERVER, Generation, IDENTITY_CHALLENGE, Lane, PROOF,
    credentials::{Destination, credentials_path, normalize, saved_origin},
    identity_answer, proof, routes, sound_proof, ssh,
};
use crate::settings::Kind;

#[tokio::test]
async fn pinned_profile_pairs_and_refuses_a_replacement_leaf_on_relay() {
    use axum::{
        Json, Router,
        routing::{get, post},
    };
    use rustls::pki_types::PrivatePkcs8KeyDer;
    use sha2::{Digest, Sha256};

    // Both leaves present the same key. The pin must identify the certificate, not the key.
    let key = rcgen::KeyPair::generate().unwrap();
    let accept = |cert: rcgen::Certificate| {
        let der = cert.der().clone();
        let pin = format!("{:x}", Sha256::digest(der.as_ref()));
        let cfg = rustls::ServerConfig::builder()
            .with_no_client_auth()
            .with_single_cert(vec![der], PrivatePkcs8KeyDer::from(key.serialize_der()).into())
            .unwrap();
        (tokio_rustls::TlsAcceptor::from(Arc::new(cfg)), pin)
    };
    let leaf =
        |name: &str| accept(rcgen::CertificateParams::new(vec![name.to_owned()]).unwrap().self_signed(&key).unwrap());
    let (original, pin) = leaf("original.test");
    let (replacement, new_pin) = leaf("replacement.test");
    let root_key = rcgen::KeyPair::generate().unwrap();
    let mut params = rcgen::CertificateParams::default();
    params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    let root = params.self_signed(&root_key).unwrap();
    let (supplied, _) = accept(
        rcgen::CertificateParams::new(vec!["127.0.0.1".into()]).unwrap().signed_by(&key, &root, &root_key).unwrap(),
    );
    let ca = reqwest::Certificate::from_pem(root.pem().as_bytes()).unwrap();
    let peer = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let peer_address = peer.local_addr().unwrap();
    let target = format!("https://{peer_address}");
    let (rotate, acceptor) = tokio::sync::watch::channel(original);
    let code = "c".repeat(32);
    let credential = "d".repeat(43);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let captured = seen.clone();
    let installation_id = Arc::new(Mutex::new("pinned-peer"));
    let observed_id = installation_id.clone();
    let preview = uuid::Uuid::new_v4();
    let upstream = Router::new()
        .route(
            "/api/previews",
            post(move || async move {
                Json(json!({
                    "token": preview, "sessionId": "ses_preview", "targetUrl": "http://localhost:3000/",
                    "proxyUrl": format!("/previews/{preview}/"), "createdAt": "now"
                }))
            }),
        )
        .route(
            &format!("/previews/{preview}/"),
            get(|headers: HeaderMap| async move {
                assert!(!headers.contains_key(header::COOKIE));
                "pinned content"
            }),
        )
        .route(
            "/api/remote-control/server-pair",
            post({
                let code = code.clone();
                let credential = credential.clone();
                move |headers: HeaderMap, Json(body): Json<Value>| async move {
                    assert_eq!(headers["x-codenomad-server-pairing"], "1");
                    let status = if body["code"] == code { Status::OK } else { Status::UNAUTHORIZED };
                    let credential = if headers[header::HOST].as_bytes().starts_with(b"localhost:") {
                        "e".repeat(43)
                    } else {
                        credential
                    };
                    (status, Json(json!({"credential":credential})))
                }
            }),
        )
        .route("/api/auth/status", get(|| async { Json(json!({"authenticated":true})) }))
        .route(
            "/api/meta",
            get(move || {
                let id = *observed_id.lock().unwrap();
                async move { Json(json!({"serverId":id, "apiContract":1})) }
            }),
        )
        .route(
            "/api/workspaces",
            get(move |headers: HeaderMap| {
                let credential = credential.clone();
                async move {
                    assert_eq!(headers["x-codenomad-server-request"], "1");
                    assert_eq!(headers[header::COOKIE], format!("__Host-codenomad_device={credential}"));
                    Json(json!([]))
                }
            }),
        )
        .layer(axum::middleware::from_fn(move |req: axum::extract::Request, next: axum::middleware::Next| {
            let cookie = req.headers().get(header::COOKIE).and_then(|v| v.to_str().ok()).map(str::to_owned);
            captured.lock().unwrap().push((req.uri().path().to_owned(), cookie));
            next.run(req)
        }));
    let tls = tokio::spawn(async move {
        while let Ok((socket, _)) = peer.accept().await {
            let acceptor = acceptor.borrow().clone();
            let service = hyper_util::service::TowerToHyperService::new(upstream.clone());
            tokio::spawn(async move {
                if let Ok(stream) = acceptor.accept(socket).await {
                    let _ = hyper::server::conn::http1::Builder::new()
                        .serve_connection(hyper_util::rt::TokioIo::new(stream), service)
                        .await;
                }
            });
        }
    });

    let directory = crate::shared::test_dir("pinned-relay");
    let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
        directory.join("config.yaml").to_str().unwrap(),
    ));
    let profile = json!({"id":"pinned","name":"pinned","baseUrl":target,"skipTlsVerify":false,"tlsPin":pin});
    assert!(settings.patch(Kind::State, "ui", &json!({"remoteServers":[profile]})).is_ok());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let app = relay_app(directory.clone(), settings, address.port());
    let router = routes()
        .merge(super::super::remote::routes())
        .layer(axum::middleware::from_fn(move |request, next: axum::middleware::Next| {
            super::super::proxy::TEST_ROOT_CERTIFICATE.scope(ca.clone(), next.run(request))
        }))
        .layer(axum::middleware::from_fn_with_state(app.clone(), crate::auth::admit))
        .with_state(app.clone());
    let host = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let base = format!("http://{address}");
    let client = Client::builder().no_proxy().build().unwrap();
    let probe = client.post(format!("{base}/api/remote-servers/probe")).header(header::ORIGIN, &base);
    let probe_body = json!({"baseUrl":target, "tlsPin":pin});
    let status: Value = probe.try_clone().unwrap().json(&probe_body).send().await.unwrap().json().await.unwrap();
    assert_eq!(status["ok"], true);
    let connect = client.post(format!("{base}/api/remote-servers/pinned/connect")).header(header::ORIGIN, &base);
    seen.lock().unwrap().clear();
    for link in [
        format!("{target}/remote-pair#truncated"),
        format!("https://other.example/remote-pair#{code}"),
        format!("{target}/remote-pair#{code}&tlsPin=invalid"),
    ] {
        let rejected =
            connect.try_clone().unwrap().json(&json!({"expected":profile,"pairingLink":link})).send().await.unwrap();
        assert_eq!(rejected.status(), Status::CONFLICT);
        assert_eq!(rejected.json::<Value>().await.unwrap()["error"], "pairing_link_invalid");
    }
    assert!(seen.lock().unwrap().is_empty());
    let pairing = json!({
        "expected": profile,
        "pairingLink": format!("{target}/remote-pair#{code}&tlsPin={pin}"),
    });
    let connected = connect.try_clone().unwrap().json(&pairing).send().await.unwrap();
    assert_eq!(connected.status(), Status::OK);
    assert_eq!(super::credentials::read_credential_file(&app).unwrap()["servers"]["pinned"]["tlsPin"], pin);
    let request =
        client.get(format!("{base}/api/backends/pinned/api/workspaces")).header(PROOF, &connected.headers()[PROOF]);
    assert_eq!(request.try_clone().unwrap().send().await.unwrap().status(), Status::OK);

    let issued: Value = client
        .post(format!("{base}/api/backends/pinned/preview-capabilities"))
        .header(header::ORIGIN, &base)
        .header(PROOF, &connected.headers()[PROOF])
        .json(&json!({"sessionId":"ses_preview","url":"http://localhost:3000/"}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let content = Url::parse(issued["contentUrl"].as_str().unwrap()).unwrap();
    let preview_request = client
        .get(format!("http://127.0.0.1:{}{}", content.port().unwrap(), content.path()))
        .header(header::HOST, &content[url::Position::BeforeHost..url::Position::AfterPort]);
    assert_eq!(preview_request.try_clone().unwrap().send().await.unwrap().text().await.unwrap(), "pinned content");
    let from_guest = |origin: &str| preview_request.try_clone().unwrap().header(header::ORIGIN, origin);
    let isolated = from_guest(&content.origin().ascii_serialization()).send().await.unwrap();
    assert_eq!(isolated.status(), Status::OK);
    assert_eq!(from_guest("null").send().await.unwrap().status(), Status::NOT_FOUND);
    rotate.send(replacement).unwrap();
    assert!(!preview_request.send().await.unwrap().status().is_success());
    app.previews.remote.close();
    for rejected in [
        request.try_clone().unwrap().send().await.unwrap(),
        connect.try_clone().unwrap().json(&json!({"expected":profile})).send().await.unwrap(),
    ] {
        assert_eq!(rejected.status(), Status::BAD_GATEWAY);
        assert_eq!(rejected.json::<Value>().await.unwrap()["error"], "tls_pin_mismatch");
    }
    let status: Value = probe.json(&probe_body).send().await.unwrap().json().await.unwrap();
    assert_eq!(status["errorCode"], "tls_pin_mismatch");
    let new_link = |code: &str| {
        json!({
            "expected": profile,
            "expectedServerId": "pinned-peer",
            "pairingLink": format!("{target}/remote-pair#{code}&tlsPin={new_pin}"),
        })
    };
    let bad_code = "x".repeat(32);
    let rejected = connect.try_clone().unwrap().json(&new_link(&bad_code)).send().await.unwrap();
    assert_eq!(rejected.status(), Status::CONFLICT);
    assert_eq!(rejected.json::<Value>().await.unwrap()["error"], "pairing_expired");
    assert_eq!(saved_origin(&app, "pinned").unwrap().tls_pin.unwrap().as_str(), pin);
    assert_eq!(super::credentials::read_credential_file(&app).unwrap()["servers"]["pinned"]["tlsPin"], pin);
    let connected = connect.json(&new_link(&code)).send().await.unwrap();
    assert_eq!(connected.status(), Status::OK);
    let direct_proof = connected.headers()[PROOF].clone();
    assert_eq!(saved_origin(&app, "pinned").unwrap().tls_pin.unwrap().as_str(), new_pin);
    assert_eq!(super::credentials::read_credential_file(&app).unwrap()["servers"]["pinned"]["tlsPin"], new_pin);
    assert_eq!(request.send().await.unwrap().status(), Status::NOT_FOUND);
    let workspace =
        client.get(format!("{base}/api/backends/pinned/api/workspaces")).header(PROOF, &connected.headers()[PROOF]);
    assert_eq!(workspace.send().await.unwrap().status(), Status::OK);

    // A legacy SSH profile has a known server/host key and an old device cookie.
    // A pairing candidate uses neither the old cookie nor another request's TLS policy.
    let forwarded =
        json!({"id":"forwarded","baseUrl":target,"skipTlsVerify":false,"tlsPin":new_pin,"ssh":{"host":"fixture"}});
    let current_profile = json!({"id":"pinned","baseUrl":target,"skipTlsVerify":false,"tlsPin":new_pin});
    assert!(app.settings.patch(Kind::State, "ui", &json!({"remoteServers":[current_profile,forwarded]})).is_ok());
    let dest = saved_origin(&app, "forwarded").unwrap();
    let forward = Arc::new(ssh::tests::fixture(dest.origin.clone(), "ready", Some(peer_address)));
    forward.attach(Client::builder()).await.unwrap();
    let old_cookie = format!("__Host-codenomad_device={}", "o".repeat(43));
    let old = json!({
        "origin":dest.scope(), "tlsPin":new_pin, "serverId":"pinned-peer",
        "sshKey": URL_SAFE_NO_PAD.encode(forward.host_key().unwrap()),
        "legacyIdentity":true, "secret":{"kind":"device","cookie":old_cookie}
    });
    let mut credentials = super::credentials::read_credential_file(&app).unwrap();
    credentials["servers"]["forwarded"] = old.clone();
    std::fs::write(credentials_path(&app), credentials.to_string()).unwrap();
    let credential: super::credentials::Credential = serde_json::from_value(old.clone()).unwrap();
    let signal = CancellationToken::new();
    app.previews.owners.generations.lock().unwrap().insert(
        "forwarded".into(),
        Arc::new(Generation {
            id: "forwarded".into(),
            origin: dest.origin.clone(),
            skip_tls: false,
            tls_pin: dest.tls_pin.clone(),
            proof: "p".repeat(43),
            server: "pinned-peer".into(),
            identity: credential.digest(),
            transfers: Mutex::new(signal.child_token()),
            signal,
            cookie: Mutex::new(credential.cookie()),
            ssh: dest.ssh.clone(),
            forward: Mutex::new(Some(forward.clone())),
        }),
    );
    app.previews.owners.tunnels.lock().unwrap().insert("forwarded".into(), (dest, forward.clone()));
    let connect = client.post(format!("{base}/api/remote-servers/forwarded/connect")).header(header::ORIGIN, &base);
    let pair = |fragment: &str| json!({"expected":forwarded, "pairingLink":format!("{target}/remote-pair#{fragment}")});
    seen.lock().unwrap().clear();
    let refused =
        connect.try_clone().unwrap().json(&pair(&format!("{bad_code}&tlsPin={new_pin}"))).send().await.unwrap();
    assert_eq!(refused.json::<Value>().await.unwrap()["error"], "pairing_expired", "{:?}", seen.lock().unwrap());
    {
        let calls = seen.lock().unwrap();
        assert_eq!(
            calls.iter().map(|(path, _)| path.as_str()).collect::<Vec<_>>(),
            ["/api/auth/status", "/api/meta", "/api/remote-control/server-pair"]
        );
        assert!(calls.iter().all(|(_, cookie)| cookie.is_none()));
    }
    let refused = connect.try_clone().unwrap().json(&pair(&code)).send().await.unwrap();
    assert_eq!(refused.json::<Value>().await.unwrap()["error"], "tls_error");
    rotate.send(supplied).unwrap();
    *installation_id.lock().unwrap() = "different-installation";
    let refused = connect.try_clone().unwrap().json(&pair(&code)).send().await.unwrap();
    assert_eq!(refused.json::<Value>().await.unwrap()["error"], "unknown_server");
    *installation_id.lock().unwrap() = "pinned-peer";
    let refused = connect.try_clone().unwrap().json(&pair(&bad_code)).send().await.unwrap();
    assert_eq!(refused.json::<Value>().await.unwrap()["error"], "pairing_expired");
    assert_eq!(super::credentials::read_credential_file(&app).unwrap()["servers"]["forwarded"], old);
    assert_eq!(saved_origin(&app, "forwarded").unwrap().tls_pin.unwrap().as_str(), new_pin);
    seen.lock().unwrap().clear();
    let connected = connect.json(&pair(&code)).send().await.unwrap();
    assert_eq!(connected.status(), Status::OK);
    assert!(saved_origin(&app, "forwarded").unwrap().tls_pin.is_none());
    let saved = super::credentials::read_credential_file(&app).unwrap();
    assert!(saved["servers"]["forwarded"].get("tlsPin").is_none());
    assert_eq!(
        saved["servers"]["forwarded"]["secret"]["cookie"],
        format!("__Host-codenomad_device={}", "d".repeat(43))
    );
    let calls = seen.lock().unwrap();
    assert!(calls.iter().all(|(_, cookie)| cookie.as_deref() != Some(&old_cookie)));
    assert!(
        calls
            .iter()
            .skip(3)
            .any(|(_, cookie)| cookie.as_deref() == saved["servers"]["forwarded"]["secret"]["cookie"].as_str())
    );
    drop(calls);

    // Both the redeemed credential and its installation must qualify before changing
    // an existing origin or publishing a newly staged row.
    let replacement_origin = format!("https://localhost:{}", peer_address.port());
    let old_destination = saved_origin(&app, "pinned").unwrap();
    let old_credential = saved["servers"]["pinned"].clone();
    let (candidate, candidate_pin) = leaf("localhost");
    rotate.send(candidate).unwrap();
    let stage = |id: &str, code: &str| {
        let expected = (id == "pinned").then(|| current_profile.clone());
        json!({
            "expected": expected,
            "stagedProfile": {"name": "Moved", "baseUrl": replacement_origin},
            "pairingLink": format!("{replacement_origin}/remote-pair#{code}&tlsPin={candidate_pin}"),
        })
    };
    let staged =
        |id: &str| client.post(format!("{base}/api/remote-servers/{id}/connect")).header(header::ORIGIN, &base);
    for id in ["pinned", "fresh"] {
        let bad = staged(id).json(&stage(id, &bad_code)).send().await.unwrap();
        assert_eq!(bad.json::<Value>().await.unwrap()["error"], "pairing_expired");
    }
    assert!(saved_origin(&app, "fresh").is_none());
    *installation_id.lock().unwrap() = "";
    let bad = staged("pinned").json(&stage("pinned", &code)).send().await.unwrap();
    assert_eq!(bad.json::<Value>().await.unwrap()["error"], "unknown_server");
    *installation_id.lock().unwrap() = "moved-installation";
    assert!(saved_origin(&app, "pinned").unwrap() == old_destination);
    assert_eq!(super::credentials::read_credential_file(&app).unwrap()["servers"]["pinned"], old_credential);
    assert!(app.previews.owners.exact(&app, "pinned", direct_proof.to_str().unwrap()).is_some());

    assert_eq!(staged("pinned").json(&stage("pinned", &code)).send().await.unwrap().status(), Status::OK);
    let moved = saved_origin(&app, "pinned").unwrap();
    assert_eq!(moved.origin.origin().ascii_serialization(), replacement_origin);
    assert_eq!(moved.tls_pin.unwrap().as_str(), candidate_pin);
    let saved = super::credentials::read_credential_file(&app).unwrap();
    assert_eq!(saved["servers"]["pinned"]["origin"], replacement_origin);
    assert_eq!(saved["servers"]["pinned"]["serverId"], "moved-installation");
    assert_eq!(saved["servers"]["pinned"]["secret"]["cookie"], format!("__Host-codenomad_device={}", "e".repeat(43)));
    assert!(app.previews.owners.exact(&app, "pinned", direct_proof.to_str().unwrap()).is_none());
    assert_eq!(staged("fresh").json(&stage("fresh", &code)).send().await.unwrap().status(), Status::OK);
    assert_eq!(saved_origin(&app, "fresh").unwrap().origin.origin().ascii_serialization(), replacement_origin);
    assert!(app.previews.close().await);
    host.abort();
    tls.abort();
    let _ = host.await;
    let _ = tls.await;
    drop(app);
    let _ = std::fs::remove_dir_all(directory);
}

fn relay_app(directory: std::path::PathBuf, settings: crate::settings::Settings, port: u16) -> crate::Shared {
    let (tx, _) = tokio::sync::mpsc::channel(1);
    Arc::new(crate::App::new(
        crate::auth::Auth::new(crate::auth::Settings {
            username: "test".into(),
            password: None,
            file: None,
            cookie: "cn".into(),
            token: false,
            managed_local: false,
            skip: true,
            idle: Duration::from_secs(60),
            absolute: Duration::from_secs(60),
        })
        .unwrap(),
        port,
        directory.clone(),
        directory.clone(),
        false,
        settings,
        json!({"serverId":"host-fixture"}),
        crate::opencode::Native::test_connection(([127, 0, 0, 1], 9).into()),
        std::path::PathBuf::new(),
        None,
        crate::files::watch::Watches::new(tx),
    ))
}

fn ssh_relay_app(directory: &std::path::Path, port: u16, peer: std::net::SocketAddr) -> (crate::Shared, Value) {
    let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
        directory.join("config.yaml").to_str().unwrap(),
    ));
    let expected = json!({"baseUrl":"http://far.example:9987","skipTlsVerify":false,"ssh":{"host":"fixture"}});
    let profile = json!({"id":"build","baseUrl":expected["baseUrl"],"ssh":expected["ssh"]});
    assert!(settings.patch(Kind::State, "ui", &json!({"remoteServers":[profile]})).is_ok());
    let app = relay_app(directory.to_owned(), settings, port);
    let dest = saved_origin(&app, "build").unwrap();
    let forward = Arc::new(ssh::tests::fixture(dest.origin.clone(), "ready", Some(peer)));
    app.previews.owners.tunnels.lock().unwrap().insert("build".into(), (dest, forward));
    (app, expected)
}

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
            super::relay::relay_request(&client, &method, target, "fixture", &headers, false).build().unwrap();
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
async fn ssh_connect_browse_and_forget_own_one_exact_forward() {
    let directory = crate::shared::test_dir("ssh-relay");
    let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
        directory.join("config.yaml").to_str().unwrap(),
    ));
    assert!(settings.patch(Kind::Config, "ui", &json!({"settings":{"multiBackend":true}})).is_ok());
    let server = json!({"id":"build","baseUrl":"http://far.example:9987","ssh":{"host":"fixture"}});
    assert!(settings.patch(Kind::State, "ui", &json!({"remoteServers":[server]})).is_ok());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let app = relay_app(directory.clone(), settings, address.port());
    let dest = saved_origin(&app, "build").unwrap();
    let forward = Arc::new(ssh::tests::fake(dest.origin.clone(), "ready"));
    app.previews.owners.tunnels.lock().unwrap().insert("build".into(), (dest.clone(), forward.clone()));
    let router = routes()
        .merge(crate::auth::routes())
        .layer(axum::middleware::from_fn_with_state(app.clone(), crate::auth::admit))
        .with_state(app.clone());
    let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let base = format!("http://{address}");
    let client = Client::builder().no_proxy().build().unwrap();
    let host = format!("{base}/api/remote-servers/build");
    let identity = client.get(format!("{base}/api/auth/status"));
    let challenge = "x".repeat(43);
    let confirmed = identity.try_clone().unwrap().header(IDENTITY_CHALLENGE, &challenge).send().await.unwrap();
    assert_eq!(confirmed.headers()[IDENTITY_CHALLENGE], identity_answer(&challenge, "host-fixture"));
    assert_eq!(identity.header(EXPECTED_SERVER, "other-fixture").send().await.unwrap().status(), Status::NOT_FOUND);
    let connect = client.post(format!("{host}/connect")).header(header::ORIGIN, &base);
    let wrong = json!({"expected":{"baseUrl":"http://another.example","skipTlsVerify":false,"ssh":{"host":"fixture"}}});
    assert_eq!(connect.try_clone().unwrap().json(&wrong).send().await.unwrap().status(), Status::NOT_FOUND);
    let expected =
        json!({"expected":{"baseUrl":"http://far.example:9987","skipTlsVerify":false,"ssh":{"host":"fixture"}}});
    let mut wrong_identity = expected.clone();
    wrong_identity["expectedServerId"] = json!("another-installation");
    wrong_identity["username"] = json!("fixture");
    wrong_identity["password"] = json!("synthetic-only");
    let stale = connect.try_clone().unwrap().json(&wrong_identity).send().await.unwrap();
    assert_eq!(stale.status(), Status::NOT_FOUND);
    assert_eq!(stale.json::<Value>().await.unwrap()["error"], "unknown_server");
    let forward = Arc::new(ssh::tests::fake(dest.origin.clone(), "ready"));
    app.previews.owners.tunnels.lock().unwrap().insert("build".into(), (dest.clone(), forward.clone()));
    let connected = connect.try_clone().unwrap().json(&expected).send().await.unwrap();
    assert_eq!(connected.status(), Status::OK);
    let proof = connected.headers()[PROOF].clone();
    {
        use axum::{
            Extension,
            body::{Body, to_bytes},
            http::Request,
        };
        use hyper::service::Service;
        use tokio_util::sync::CancellationToken;

        let origin = "https://browser.example.test";
        let channel = crate::auth::tls::Channel {
            origin: origin.to_owned(),
            origins: Arc::from(vec![origin.to_owned()]),
            ingress: false,
            socket: CancellationToken::new(),
            principal: Arc::new(std::sync::Mutex::new(None)),
        };
        let remote = hyper_util::service::TowerToHyperService::new(
            routes()
                .layer(Extension(crate::auth::remote::BrowserDevice(uuid::Uuid::new_v4())))
                .layer(Extension(crate::auth::Principal(CancellationToken::new())))
                .layer(Extension(channel))
                .with_state(app.clone()),
        );
        let get = |path| Request::builder().uri(path).header(PROOF, &proof).body(Body::empty()).unwrap();
        let owner = "/api/backends/build/api/storage/config/server";
        let entries =
            "/api/backends/build/workspaces/fixture/instance/api/experimental/session/ses_1/instructions/entries";
        for opted_in in [false, true] {
            let flag = opted_in.then_some(true);
            assert!(app.settings.patch(Kind::Config, "ui", &json!({"settings":{"multiBackend":flag}})).is_ok());
            let response = remote.call(get(owner)).await.unwrap();
            assert_eq!(response.status(), Status::OK);
            let value: Value = serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.unwrap()).unwrap();
            assert_eq!(value.get("memoryEnabled").and_then(Value::as_bool), flag);
            assert_eq!(value["logLevel"], "INFO");
            let response = remote.call(get(entries)).await.unwrap();
            assert_eq!(response.status(), Status::OK);
            let listing: Value = serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.unwrap()).unwrap();
            let rows = listing["data"].as_array().unwrap();
            assert_eq!(rows.len(), if opted_in { 2 } else { 1 });
            assert_eq!(rows.last().unwrap()["key"], "codenomad.voice-mode");
        }
    }
    let browse =
        client.post(format!("{host}/browse")).header(header::ORIGIN, &base).json(&json!({})).send().await.unwrap();
    assert_eq!(browse.status(), Status::OK);
    assert_eq!(browse.json::<Value>().await.unwrap()["listing"]["absolute"], "/");
    let relay = format!("{base}/api/backends/build/api");
    let metadata = client
        .get(format!("{relay}/meta"))
        .header(header::ORIGIN, &base)
        .header(PROOF, "bootstrap")
        .send()
        .await
        .unwrap();
    assert_eq!(metadata.status(), Status::OK);
    assert_eq!(metadata.headers()[PROOF], proof);
    let workspace = client.get(format!("{relay}/workspaces")).header(PROOF, proof.clone());
    assert_eq!(workspace.try_clone().unwrap().send().await.unwrap().status(), Status::OK);
    for route in ["git-stage/literal", "git-unstage/literal", "git-discard/confirmed"] {
        let response = client
            .post(format!("{relay}/workspaces/fixture/worktrees/root/{route}"))
            .header(PROOF, proof.clone())
            .header(header::ORIGIN, &base)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), Status::OK, "saved-server relay forwards {route}");
        assert_eq!(response.text().await.unwrap(), "saved-host");
    }
    let bound = client
        .get(format!("{base}/api/backends/build/workspaces/fixture/instance/api/session/ses_1"))
        .header(PROOF, proof.clone())
        .header("x-codenomad-session-placement", "1")
        .send()
        .await
        .unwrap();
    assert_eq!(bound.status(), Status::OK);
    assert_eq!(bound.headers()["x-codenomad-history-placement"], "fixture");
    assert_eq!(bound.json::<Value>().await.unwrap()["data"]["id"], "ses_1");
    // A Rune window holds a saved server's session and names its own channel through the relay.
    let hold = client
        .get(format!("{relay}/native-browser/holds/{}/channel", uuid::Uuid::new_v4()))
        .header(PROOF, proof.clone())
        .header("x-codenomad-preview-channel", "1")
        .send()
        .await
        .unwrap();
    assert_eq!(hold.text().await.unwrap(), "held");
    let refused_admin =
        client.post(format!("{relay}/remote-control/start")).header(PROOF, proof.clone()).send().await.unwrap();
    assert_eq!(refused_admin.status(), Status::NOT_FOUND);
    forward.until.cancel();
    forward.closed().await;
    let renewed = Arc::new(ssh::tests::fake(dest.origin.clone(), "ready"));
    app.previews.owners.tunnels.lock().unwrap().insert("build".into(), (dest.clone(), renewed.clone()));
    assert_eq!(workspace.try_clone().unwrap().send().await.unwrap().status(), Status::OK);
    assert_eq!(
        app.previews.owners.exact(&app, "build", proof.to_str().unwrap()).unwrap().proof,
        proof.to_str().unwrap()
    );
    renewed.until.cancel();
    renewed.closed().await;
    let replacement = Arc::new(ssh::tests::fake(dest.origin.clone(), "replacement"));
    app.previews.owners.tunnels.lock().unwrap().insert("build".into(), (dest.clone(), replacement.clone()));
    let response = workspace.try_clone().unwrap().send().await.unwrap();
    assert!(!response.status().is_success());
    replacement.closed().await;
    assert!(app.previews.owners.exact(&app, "build", proof.to_str().unwrap()).is_none());
    let forward = Arc::new(ssh::tests::fake(dest.origin.clone(), "ready"));
    app.previews.owners.tunnels.lock().unwrap().insert("build".into(), (dest, forward.clone()));
    let connected = connect.json(&expected).send().await.unwrap();
    assert_eq!(connected.status(), Status::OK);
    let forgotten = client.get(format!("{relay}/workspaces")).header(PROOF, connected.headers()[PROOF].clone());
    assert_eq!(
        client.post(format!("{host}/forget")).header(header::ORIGIN, &base).send().await.unwrap().status(),
        Status::OK
    );
    tokio::time::timeout(Duration::from_secs(8), forward.closed()).await.unwrap();
    assert_eq!(forgotten.send().await.unwrap().status(), Status::NOT_FOUND);
    let dest = saved_origin(&app, "build").unwrap();
    let legacy = Arc::new(ssh::tests::fake(dest.origin.clone(), "legacy"));
    legacy.attach(reqwest::Client::builder()).await.unwrap();
    let key = URL_SAFE_NO_PAD.encode(legacy.host_key().unwrap());
    let bound_secret = json!({"servers":{"build":{
        "origin":dest.scope(), "serverId":"fake-ssh", "sshKey":key, "legacyIdentity":true,
    "secret":{"kind":"password","username":"fixture","password":"old-synthetic","cookie":"codenomad_session=synthetic-fixture"}
    }}});
    let mut unbound_secret = bound_secret.clone();
    unbound_secret["servers"]["build"].as_object_mut().unwrap().remove("serverId");
    std::fs::write(credentials_path(&app), unbound_secret.to_string()).unwrap();
    let mut recovering = expected.clone();
    recovering["expectedServerId"] = json!("fake-ssh");
    let connect = client.post(format!("{host}/connect")).header(header::ORIGIN, &base);
    assert_eq!(connect.try_clone().unwrap().json(&recovering).send().await.unwrap().status(), Status::NOT_FOUND);
    assert_eq!(connect.try_clone().unwrap().json(&json!({})).send().await.unwrap().status(), Status::CONFLICT);
    app.previews.owners.tunnels.lock().unwrap().insert("build".into(), (dest.clone(), legacy.clone()));
    let mut explicit = expected.clone();
    explicit["username"] = json!("fixture");
    explicit["password"] = json!("synthetic-only");
    assert_eq!(connect.try_clone().unwrap().json(&explicit).send().await.unwrap().status(), Status::CONFLICT);
    legacy.closed().await;
    std::fs::write(credentials_path(&app), bound_secret.to_string()).unwrap();
    let legacy = Arc::new(ssh::tests::fake(dest.origin.clone(), "legacy"));
    app.previews.owners.tunnels.lock().unwrap().insert("build".into(), (dest, legacy.clone()));
    recovering["username"] = json!("fixture");
    recovering["password"] = json!("synthetic-only");
    let receipt = connect.json(&recovering).send().await.unwrap();
    assert_eq!(receipt.status(), Status::OK);
    let response =
        client.get(format!("{relay}/workspaces")).header(PROOF, &receipt.headers()[PROOF]).send().await.unwrap();
    assert_eq!(response.status(), Status::OK);
    assert!(app.previews.close().await);
    assert!(legacy.finished());
    task.abort();
    let _ = task.await;
    drop(app);
    let _ = std::fs::remove_dir_all(directory);
}

#[test]
fn queued_operations_keep_their_revocable_destination_generation() {
    let lane = Lane::default();
    let a = Destination {
        origin: Url::parse("http://a.test/").unwrap(),
        skip: false,
        tls_pin: None,
        ssh: Some("a".into()),
    };
    let b = Destination { origin: Url::parse("http://b.test/").unwrap(), ..a.clone() };
    let staged = lane.admit(None).unwrap();
    lane.revoke(|target| target == Some(&a));
    assert!(staged.is_cancelled());
    let first = lane.admit(Some(&a)).unwrap();
    let queued = lane.admit(Some(&a)).unwrap();
    lane.revoke(|target| target == Some(&b));
    assert!(first.is_cancelled() && queued.is_cancelled());
    let removed = lane.admit(Some(&a)).unwrap();
    lane.revoke(|target| target.is_none());
    assert!(removed.is_cancelled());
    let fresh = lane.admit(None).unwrap();
    let forgetting = lane.forget();
    assert!(fresh.is_cancelled() && lane.admit(Some(&a)).is_none());
    drop(forgetting);
    assert!(!lane.admit(Some(&a)).unwrap().is_cancelled());
}

#[test]
fn saved_origins_and_proofs_retain_their_exact_scope() {
    assert_eq!(normalize("HTTPS://127.0.0.1:3000/").unwrap().as_str(), "https://127.0.0.1:3000/");
    for input in [
        "https://localhost/.",
        "https://localhost?",
        "https://localhost#",
        "https://user@localhost",
        "https://localhost\\path",
        "https://*.localhost",
        "file:///C:/test",
    ] {
        assert!(normalize(input).is_none(), "{input}");
    }
    assert!(sound_proof(&"x".repeat(43)));
    assert!(!sound_proof("bootstrap"));
    let mut headers = HeaderMap::new();
    headers.append(PROOF, "bootstrap".parse().unwrap());
    headers.append(PROOF, "other".parse().unwrap());
    assert_eq!(proof(&headers), None);
}

#[test]
fn detach_cancels_existing_transfers_only() {
    let signal = CancellationToken::new();
    let g = Generation {
        id: "fixture".into(),
        origin: normalize("https://127.0.0.1:3000").unwrap(),
        skip_tls: false,
        tls_pin: None,
        proof: "x".repeat(43),
        server: "fixture".into(),
        identity: [0; 32],
        transfers: Mutex::new(signal.child_token()),
        signal,
        cookie: Mutex::new(None),
        ssh: None,
        forward: Mutex::new(None),
    };
    let first = g.preview_lifetime();
    g.detach();
    assert!(first.is_cancelled());
    let second = g.preview_lifetime();
    assert!(!second.is_cancelled());
    g.signal.cancel();
    assert!(second.is_cancelled());
}

#[tokio::test]
async fn first_staged_pairing_succeeds_on_fresh_state_without_poisoning_credentials() {
    first_staged_pairing(false).await;
}

#[tokio::test]
async fn first_staged_pairing_survives_reconciliation_during_exchange() {
    first_staged_pairing(true).await;
}

async fn first_staged_pairing(reconcile_during_exchange: bool) {
    use axum::{
        Json, Router,
        routing::{get, post},
    };
    use rustls::pki_types::PrivatePkcs8KeyDer;
    use sha2::{Digest, Sha256};

    let key = rcgen::KeyPair::generate().unwrap();
    let cert = rcgen::CertificateParams::new(vec!["127.0.0.1".into()]).unwrap().self_signed(&key).unwrap();
    let der = cert.der().clone();
    let pin = format!("{:x}", Sha256::digest(der.as_ref()));
    let cfg = rustls::ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(vec![der], PrivatePkcs8KeyDer::from(key.serialize_der()).into())
        .unwrap();
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(cfg));
    let peer = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let target = format!("https://{}", peer.local_addr().unwrap());
    let code = "c".repeat(32);
    let credential = "d".repeat(43);
    let sweep = Arc::new(Mutex::new(None::<crate::Shared>));
    let upstream = Router::new()
        .route(
            "/api/remote-control/server-pair",
            post({
                let code = code.clone();
                let credential = credential.clone();
                let sweep = sweep.clone();
                move |Json(body): Json<Value>| async move {
                    let status = if body["code"] == code { Status::OK } else { Status::UNAUTHORIZED };
                    if let Some(app) = sweep.lock().unwrap().take() {
                        app.previews.owners.reconcile(&app);
                    }
                    (status, Json(json!({"credential": credential})))
                }
            }),
        )
        .route("/api/auth/status", get(|| async { Json(json!({"authenticated": true})) }))
        .route("/api/meta", get(|| async { Json(json!({"serverId": "fresh-peer", "apiContract": 1})) }));
    let tls = tokio::spawn(async move {
        while let Ok((socket, _)) = peer.accept().await {
            let acceptor = acceptor.clone();
            let service = hyper_util::service::TowerToHyperService::new(upstream.clone());
            tokio::spawn(async move {
                if let Ok(stream) = acceptor.accept(socket).await {
                    let _ = hyper::server::conn::http1::Builder::new()
                        .serve_connection(hyper_util::rt::TokioIo::new(stream), service)
                        .await;
                }
            });
        }
    });

    for (label, seed_ui) in [("absent-state", false), ("missing-remote-servers-key", true)] {
        let directory = crate::shared::test_dir(label);
        let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
            directory.join("config.yaml").to_str().unwrap(),
        ));
        if seed_ui {
            assert!(settings.patch(Kind::State, "ui", &json!({"recentFolders": []})).is_ok());
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let app = relay_app(directory.clone(), settings, address.port());
        if reconcile_during_exchange {
            *sweep.lock().unwrap() = Some(app.clone());
        }
        let router = routes()
            .layer(axum::middleware::from_fn_with_state(app.clone(), crate::auth::admit))
            .with_state(app.clone());
        let host = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let base = format!("http://{address}");
        let client = Client::builder().no_proxy().build().unwrap();
        let response = client
            .post(format!("{base}/api/remote-servers/first/connect"))
            .header(header::ORIGIN, &base)
            .json(&json!({
                "stagedProfile": {"name": "First", "baseUrl": target},
                "pairingLink": format!("{target}/remote-pair#{code}&tlsPin={pin}"),
            }))
            .send()
            .await
            .expect(label);
        let status = response.status();
        assert!(app.previews.owners.credentials.lock().is_ok(), "{label}: credentials lock must not poison");
        let saved = saved_origin(&app, "first");
        app.previews.owners.reconcile(&app);
        assert!(app.previews.close().await);
        host.abort();
        let _ = host.await;
        drop(app);
        let _ = std::fs::remove_dir_all(directory);
        assert_eq!(status, Status::OK, "{label}");
        let saved = saved.expect(label);
        assert_eq!(saved.origin.origin().ascii_serialization(), target, "{label}");
        assert_eq!(saved.tls_pin.as_ref().map(|p| p.as_str()), Some(pin.as_str()), "{label}");
    }
    tls.abort();
    let _ = tls.await;
}

#[tokio::test]
async fn auto_named_paired_profile_prefers_remote_system_hostname_while_explicit_name_is_preserved() {
    use axum::{
        Json, Router,
        routing::{get, post},
    };
    use rustls::pki_types::PrivatePkcs8KeyDer;
    use sha2::{Digest, Sha256};

    let key = rcgen::KeyPair::generate().unwrap();
    let cert = rcgen::CertificateParams::new(vec!["127.0.0.1".into()]).unwrap().self_signed(&key).unwrap();
    let der = cert.der().clone();
    let pin = format!("{:x}", Sha256::digest(der.as_ref()));
    let server_config = rustls::ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(vec![der], PrivatePkcs8KeyDer::from(key.serialize_der()).into())
        .unwrap();
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(server_config));
    let peer = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let target = format!("https://{}", peer.local_addr().unwrap());
    let code = "a".repeat(32);
    let credential = "c".repeat(43);
    let seen_host_name = Arc::new(Mutex::new(None::<String>));
    let upstream = Router::new()
        .route(
            "/api/remote-control/server-pair",
            post({
                let code = code.clone();
                let credential = credential.clone();
                let seen_host_name = seen_host_name.clone();
                move |Json(body): Json<Value>| async move {
                    *seen_host_name.lock().unwrap() = body["hostName"].as_str().map(str::to_owned);
                    let status = if body["code"] == code { Status::OK } else { Status::UNAUTHORIZED };
                    (status, Json(json!({"credential": credential})))
                }
            }),
        )
        .route("/api/auth/status", get(|| async { Json(json!({"authenticated": true})) }))
        .route(
            "/api/meta",
            get(|| async {
                Json(json!({
                    "serverId": "proxmox-peer",
                    "apiContract": 1,
                    "system": { "platform": "linux", "arch": "x64", "hostname": "codenomad-2" }
                }))
            }),
        );
    let tls = tokio::spawn(async move {
        while let Ok((socket, _)) = peer.accept().await {
            let acceptor = acceptor.clone();
            let service = hyper_util::service::TowerToHyperService::new(upstream.clone());
            tokio::spawn(async move {
                if let Ok(stream) = acceptor.accept(socket).await {
                    let _ = hyper::server::conn::http1::Builder::new()
                        .serve_connection(hyper_util::rt::TokioIo::new(stream), service)
                        .await;
                }
            });
        }
    });

    let directory = crate::shared::test_dir("auto-name-hostname");
    let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
        directory.join("config.yaml").to_str().unwrap(),
    ));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let app = relay_app(directory.clone(), settings, address.port());
    let router =
        routes().layer(axum::middleware::from_fn_with_state(app.clone(), crate::auth::admit)).with_state(app.clone());
    let host = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let base = format!("http://{address}");
    let client = Client::builder().no_proxy().build().unwrap();

    // Auto-named server picks up remote system.hostname.
    let res_auto = client
        .post(format!("{base}/api/remote-servers/auto/connect"))
        .header(header::ORIGIN, &base)
        .json(&json!({
            "stagedProfile": {"name": "codenomad-ab97.opentunnel.xyz", "baseUrl": target, "autoName": true},
            "pairingLink": format!("{target}/remote-pair#{code}&tlsPin={pin}"),
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(res_auto.status(), Status::OK);

    // Explicitly named server preserves custom name.
    let res_custom = client
        .post(format!("{base}/api/remote-servers/custom/connect"))
        .header(header::ORIGIN, &base)
        .json(&json!({
            "stagedProfile": {"name": "My Proxmox", "baseUrl": target, "autoName": false},
            "pairingLink": format!("{target}/remote-pair#{code}&tlsPin={pin}"),
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(res_custom.status(), Status::OK);

    let ui = app.settings.private_state_owner("ui").unwrap();
    let rows = ui["remoteServers"].as_array().unwrap();
    assert_eq!(rows.iter().find(|r| r["id"] == "auto").unwrap()["name"], "codenomad-2");
    assert_eq!(rows.iter().find(|r| r["id"] == "custom").unwrap()["name"], "My Proxmox");
    assert!(!seen_host_name.lock().unwrap().as_deref().unwrap_or_default().is_empty());

    app.previews.owners.reconcile(&app);
    assert!(app.previews.close().await);
    host.abort();
    let _ = host.await;
    tls.abort();
    let _ = tls.await;
    drop(app);
    let _ = std::fs::remove_dir_all(directory);
}
