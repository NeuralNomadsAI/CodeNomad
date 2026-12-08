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
    let leaf = |name: &str| {
        let cert = rcgen::CertificateParams::new(vec![name.to_owned()]).unwrap().self_signed(&key).unwrap();
        let der = cert.der().clone();
        let pin = format!("{:x}", Sha256::digest(der.as_ref()));
        let cfg = rustls::ServerConfig::builder()
            .with_no_client_auth()
            .with_single_cert(vec![der], PrivatePkcs8KeyDer::from(key.serialize_der()).into())
            .unwrap();
        (tokio_rustls::TlsAcceptor::from(Arc::new(cfg)), pin)
    };
    let (original, pin) = leaf("original.test");
    let (replacement, new_pin) = leaf("replacement.test");
    let peer = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let target = format!("https://{}", peer.local_addr().unwrap());
    let (rotate, acceptor) = tokio::sync::watch::channel(original);
    let code = "c".repeat(32);
    let credential = "d".repeat(43);
    let upstream = Router::new()
        .route(
            "/api/remote-control/server-pair",
            post({
                let code = code.clone();
                let credential = credential.clone();
                move |headers: HeaderMap, Json(body): Json<Value>| async move {
                    assert_eq!(headers["x-codenomad-server-pairing"], "1");
                    let status = if body["code"] == code { Status::OK } else { Status::UNAUTHORIZED };
                    (status, Json(json!({"credential":credential})))
                }
            }),
        )
        .route("/api/auth/status", get(|| async { Json(json!({"authenticated":true})) }))
        .route("/api/meta", get(|| async { Json(json!({"serverId":"pinned-peer", "apiContract":1})) }))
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
        );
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
    let router =
        routes().layer(axum::middleware::from_fn_with_state(app.clone(), crate::auth::admit)).with_state(app.clone());
    let host = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let base = format!("http://{address}");
    let client = Client::builder().no_proxy().build().unwrap();
    let probe = client.post(format!("{base}/api/remote-servers/probe")).header(header::ORIGIN, &base);
    let probe_body = json!({"baseUrl":target, "tlsPin":pin});
    let status: Value = probe.try_clone().unwrap().json(&probe_body).send().await.unwrap().json().await.unwrap();
    assert_eq!(status["ok"], true);
    let connect = client.post(format!("{base}/api/remote-servers/pinned/connect")).header(header::ORIGIN, &base);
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

    rotate.send(replacement).unwrap();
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
    assert_eq!(saved_origin(&app, "pinned").unwrap().tls_pin.unwrap().as_str(), pin);
    assert_eq!(super::credentials::read_credential_file(&app).unwrap()["servers"]["pinned"]["tlsPin"], pin);
    let connected = connect.json(&new_link(&code)).send().await.unwrap();
    assert_eq!(connected.status(), Status::OK);
    assert_eq!(saved_origin(&app, "pinned").unwrap().tls_pin.unwrap().as_str(), new_pin);
    assert_eq!(super::credentials::read_credential_file(&app).unwrap()["servers"]["pinned"]["tlsPin"], new_pin);
    assert_eq!(request.send().await.unwrap().status(), Status::NOT_FOUND);
    let workspace =
        client.get(format!("{base}/api/backends/pinned/api/workspaces")).header(PROOF, &connected.headers()[PROOF]);
    assert_eq!(workspace.send().await.unwrap().status(), Status::OK);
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
    let refused_admin = client.get(format!("{relay}/opencode/logs")).header(PROOF, proof.clone()).send().await.unwrap();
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
    let first = lane.admit(&a).unwrap();
    let queued = lane.admit(&a).unwrap();
    lane.revoke(|target| target == &b);
    assert!(first.is_cancelled() && queued.is_cancelled());
    let fresh = lane.admit(&a).unwrap();
    let forgetting = lane.forget();
    assert!(fresh.is_cancelled() && lane.admit(&a).is_none());
    drop(forgetting);
    assert!(!lane.admit(&a).unwrap().is_cancelled());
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
