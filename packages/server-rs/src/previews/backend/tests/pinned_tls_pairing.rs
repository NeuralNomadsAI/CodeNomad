use std::sync::{Arc, Mutex};

use axum::http::{HeaderMap, StatusCode as Status, header};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use reqwest::{Client, Url};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::super::{
    Generation, PROOF,
    credentials::{credentials_path, recall_key, saved_origin},
    routes, ssh,
};
use super::relay_app;
use crate::settings::Kind;

#[tokio::test]
async fn a_damaged_record_does_not_hide_a_good_key() {
    let directory = crate::shared::test_dir("pinned-recall");
    let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
        directory.join("config.yaml").to_str().unwrap(),
    ));
    let app = relay_app(directory.clone(), settings, 1);
    let (pin, first, second) = ("a".repeat(64), "b".repeat(64), "c".repeat(64));
    let records = json!({"servers":{
        "damaged": {"tlsPin": pin, "tlsKey": "cut"},
        "first": {"tlsPin": pin, "tlsKey": first},
        "second": {"tlsPin": pin, "tlsKey": second},
    }});
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(credentials_path(&app), records.to_string()).unwrap();
    let recalled = |id| {
        let pin = codenomad_tls_pin::TlsPin::try_from(pin.clone()).unwrap();
        recall_key(&app, id, &pin);
        pin.key()
    };
    // The asked server's own record comes first, then the first usable one.
    assert_eq!(recalled(Some("second")), Some(second));
    assert_eq!(recalled(Some("damaged")), Some(first.clone()));
    assert_eq!(recalled(None), Some(first));
    let _ = std::fs::remove_dir_all(directory);
}

#[tokio::test]
async fn pinned_profile_follows_the_server_key_and_refuses_another_on_relay() {
    use axum::{
        Json, Router,
        routing::{get, post},
    };
    use rustls::pki_types::PrivatePkcs8KeyDer;
    use sha2::{Digest, Sha256};

    // A renewed leaf keeps the server's key; a replacement has another.
    let key = rcgen::KeyPair::generate().unwrap();
    let other = rcgen::KeyPair::generate().unwrap();
    let accept = |cert: rcgen::Certificate, key: &rcgen::KeyPair| {
        let der = cert.der().clone();
        let pin = format!("{:x}", Sha256::digest(der.as_ref()));
        let cfg = rustls::ServerConfig::builder()
            .with_no_client_auth()
            .with_single_cert(vec![der], PrivatePkcs8KeyDer::from(key.serialize_der()).into())
            .unwrap();
        (tokio_rustls::TlsAcceptor::from(Arc::new(cfg)), pin)
    };
    let leaf = |name: &str, key: &rcgen::KeyPair| {
        accept(rcgen::CertificateParams::new(vec![name.to_owned()]).unwrap().self_signed(key).unwrap(), key)
    };
    let (original, pin) = leaf("original.test", &key);
    let (renewed, _) = leaf("renewed.test", &key);
    let (replacement, new_pin) = leaf("replacement.test", &other);
    let root_key = rcgen::KeyPair::generate().unwrap();
    let mut params = rcgen::CertificateParams::default();
    params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    let root = params.self_signed(&root_key).unwrap();
    let issuer = rcgen::Issuer::new(params, root_key);
    let (supplied, _) = accept(
        rcgen::CertificateParams::new(vec!["127.0.0.1".into()]).unwrap().signed_by(&key, &issuer).unwrap(),
        &key,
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
        .merge(super::super::super::remote::routes())
        .layer(axum::middleware::from_fn(move |request, next: axum::middleware::Next| {
            super::super::super::proxy::TEST_ROOT_CERTIFICATE.scope(ca.clone(), next.run(request))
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
    assert_eq!(super::super::credentials::read_credential_file(&app).unwrap()["servers"]["pinned"]["tlsPin"], pin);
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
    let mut stored = super::super::credentials::read_credential_file(&app).unwrap();
    let taught = stored["servers"]["pinned"]["tlsKey"].clone();
    assert!(taught.is_string());
    // A wrong or null stored key is replaced by the one the pinned leaf shows.
    for wrong in [json!("0".repeat(64)), Value::Null] {
        stored["servers"]["pinned"]["tlsKey"] = wrong;
        std::fs::write(super::super::credentials::credentials_path(&app), stored.to_string()).unwrap();
        let again = connect.try_clone().unwrap().json(&json!({"expected":profile})).send().await.unwrap();
        assert_eq!(again.status(), Status::OK);
        let repaired = super::super::credentials::read_credential_file(&app).unwrap();
        assert_eq!(repaired["servers"]["pinned"]["tlsKey"], taught);
    }
    rotate.send(renewed).unwrap();
    assert_eq!(request.try_clone().unwrap().send().await.unwrap().status(), Status::OK);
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
    assert_eq!(super::super::credentials::read_credential_file(&app).unwrap()["servers"]["pinned"]["tlsPin"], pin);
    let connected = connect.json(&new_link(&code)).send().await.unwrap();
    assert_eq!(connected.status(), Status::OK);
    let direct_proof = connected.headers()[PROOF].clone();
    assert_eq!(saved_origin(&app, "pinned").unwrap().tls_pin.unwrap().as_str(), new_pin);
    assert_eq!(super::super::credentials::read_credential_file(&app).unwrap()["servers"]["pinned"]["tlsPin"], new_pin);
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
    let mut credentials = super::super::credentials::read_credential_file(&app).unwrap();
    credentials["servers"]["forwarded"] = old.clone();
    std::fs::write(credentials_path(&app), credentials.to_string()).unwrap();
    let credential: super::super::credentials::Credential = serde_json::from_value(old.clone()).unwrap();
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
    assert_eq!(super::super::credentials::read_credential_file(&app).unwrap()["servers"]["forwarded"], old);
    assert_eq!(saved_origin(&app, "forwarded").unwrap().tls_pin.unwrap().as_str(), new_pin);
    seen.lock().unwrap().clear();
    let connected = connect.json(&pair(&code)).send().await.unwrap();
    assert_eq!(connected.status(), Status::OK);
    assert!(saved_origin(&app, "forwarded").unwrap().tls_pin.is_none());
    let saved = super::super::credentials::read_credential_file(&app).unwrap();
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
    let (candidate, candidate_pin) = leaf("localhost", &key);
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
    assert_eq!(super::super::credentials::read_credential_file(&app).unwrap()["servers"]["pinned"], old_credential);
    assert!(app.previews.owners.exact(&app, "pinned", direct_proof.to_str().unwrap()).is_some());

    assert_eq!(staged("pinned").json(&stage("pinned", &code)).send().await.unwrap().status(), Status::OK);
    let moved = saved_origin(&app, "pinned").unwrap();
    assert_eq!(moved.origin.origin().ascii_serialization(), replacement_origin);
    assert_eq!(moved.tls_pin.unwrap().as_str(), candidate_pin);
    let saved = super::super::credentials::read_credential_file(&app).unwrap();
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
