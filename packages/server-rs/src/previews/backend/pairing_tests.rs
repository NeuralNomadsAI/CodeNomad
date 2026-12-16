use std::sync::{Arc, Mutex};

use axum::http::{StatusCode as Status, header};
use reqwest::Client;
use serde_json::{Value, json};

use super::{credentials::saved_origin, routes, tests::relay_app};
use crate::settings::Kind;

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
