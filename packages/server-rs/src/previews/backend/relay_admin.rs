//! Server-admin relay gating and remote-browser response projection for saved backends.
use std::time::Duration;

use axum::{
    Json,
    http::{HeaderMap, Method, StatusCode as Status, header},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::{Generation, deny, endpoints::endpoint_error, refused};
use crate::Shared;

pub(super) fn is_local_server_admin_relay(method: &Method, path: &str, remote: bool) -> bool {
    !remote && !path.contains('\\') && !path.contains('%') && crate::auth_types::is_server_admin_route(method, path)
}

pub(super) fn project_remote_control_status(value: &mut Value) {
    let Some(obj) = value.as_object_mut() else {
        return;
    };
    obj.insert("manageable".into(), json!(false));
    for key in ["tunnelManageable", "serverId", "directOrigins", "directPairingId", "tunnelPairingId"] {
        obj.remove(key);
    }
}

pub(super) async fn project_remote_admin_response(
    app: &Shared,
    g: &Generation,
    principal: &CancellationToken,
    status: Status,
    mut headers: HeaderMap,
    response: reqwest::Response,
    is_status_route: bool,
) -> Response {
    if headers.contains_key(header::CONTENT_ENCODING) {
        return endpoint_error(Status::BAD_GATEWAY, "unreachable");
    }
    let value = tokio::select! {
        biased;
        _ = principal.cancelled() => return deny(),
        _ = g.signal.cancelled() => return refused(),
        result = tokio::time::timeout(
            Duration::from_secs(30),
            crate::extensions::scripts_integration::read_json_bounded(response, 256 * 1024),
        ) => match result {
            Ok(Ok(mut value)) if g.current(app) => {
                if is_status_route {
                    project_remote_control_status(&mut value);
                } else {
                    crate::auth_types::strip_server_admin_meta(&mut value);
                }
                value
            }
            _ => return endpoint_error(Status::BAD_GATEWAY, "unreachable"),
        },
    };
    for name in [
        header::CONTENT_ENCODING,
        header::CONTENT_DISPOSITION,
        header::CONTENT_RANGE,
        header::ACCEPT_RANGES,
        header::ETAG,
        header::LAST_MODIFIED,
    ] {
        headers.remove(name);
    }
    headers.insert(header::CONTENT_TYPE, axum::http::HeaderValue::from_static("application/json"));
    super::super::proxy::make(status, headers, Json(value).into_response().into_body())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Router,
        routing::{get, post},
    };
    use std::{path::PathBuf, sync::Arc};

    #[test]
    fn server_admin_relay_is_local_host_only_and_never_chained_remotely() {
        let device_id = "00000000-0000-0000-0000-000000000001";
        let device_path = format!("/api/remote-control/devices/{device_id}");
        for (method, path) in [
            (Method::GET, "/api/remote-control/devices"),
            (Method::DELETE, device_path.as_str()),
            (Method::PATCH, device_path.as_str()),
            (Method::POST, "/api/remote-control/pairings"),
            (Method::PUT, "/api/remote-control/previews"),
            (Method::GET, "/api/server/update"),
            (Method::POST, "/api/server/update"),
        ] {
            assert!(
                is_local_server_admin_relay(&method, path, false),
                "local host should relay {method} {path} to a paired server"
            );
            assert!(
                !is_local_server_admin_relay(&method, path, true),
                "remote caller must never chain {method} {path} through a host"
            );
        }
        assert!(super::super::relay::allowed(&Method::POST, "/api/server/restart"));
        assert!(!is_local_server_admin_relay(&Method::POST, "/api/server/restart", false));
        assert!(!is_local_server_admin_relay(&Method::POST, "/api/remote-control/start", false));
        assert!(!is_local_server_admin_relay(&Method::POST, "/api/remote-control/stop", false));
        assert!(!is_local_server_admin_relay(&Method::PUT, "/api/remote-control/direct", false));

        let mut status = json!({
            "manageable": true,
            "tunnelManageable": false,
            "serverId": "srv-b",
            "directOrigins": ["https://10.0.0.2:9898"],
            "directPairingId": "p1",
            "tunnelPairingId": "p2",
            "enabled": true,
            "state": "connected"
        });
        project_remote_control_status(&mut status);
        assert_eq!(status["manageable"], false);
        assert_eq!(status["enabled"], true);
        for key in ["tunnelManageable", "serverId", "directOrigins", "directPairingId", "tunnelPairingId"] {
            assert!(status.get(key).is_none(), "projected remote status must omit {key}");
        }
    }

    #[tokio::test]
    async fn remote_https_browser_gets_stripped_meta_and_status_through_backend_routes() {
        use rustls::pki_types::PrivatePkcs8KeyDer;
        use sha2::{Digest, Sha256};

        let key = rcgen::KeyPair::generate().unwrap();
        let cert = rcgen::CertificateParams::new(vec!["127.0.0.1".into()]).unwrap().self_signed(&key).unwrap();
        let der = cert.der().clone();
        let pin = format!("{:x}", Sha256::digest(der.as_ref()));
        let tls_cfg = rustls::ServerConfig::builder()
            .with_no_client_auth()
            .with_single_cert(vec![der], PrivatePkcs8KeyDer::from(key.serialize_der()).into())
            .unwrap();
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(tls_cfg));
        let peer = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let target = format!("https://{}", peer.local_addr().unwrap());
        let code = "c".repeat(32);
        let credential = "d".repeat(43);

        let upstream = Router::new()
            .route(
                "/api/remote-control/server-pair",
                post({
                    let code = code.clone();
                    let credential = credential.clone();
                    move |Json(body): Json<Value>| async move {
                        assert_eq!(body["code"], code);
                        Json(json!({ "credential": credential, "serverId": "srv-remote-b" }))
                    }
                }),
            )
            .route("/api/auth/status", get(|| async { Json(json!({ "authenticated": true })) }))
            .route(
                "/api/meta",
                get(|| async {
                    Json(json!({
                        "apiContract": 1,
                        "serverId": "srv-remote-b",
                        "serverVersion": "2.0.0",
                        "capabilities": ["workspaces", "server-self-update", "server-restart"],
                        "serverSelfUpdate": { "supported": true }
                    }))
                }),
            )
            .route(
                "/api/remote-control/status",
                get(|| async {
                    Json(json!({
                        "manageable": true,
                        "tunnelManageable": false,
                        "serverId": "srv-remote-b",
                        "directOrigins": ["https://10.0.0.2:9898"],
                        "directPairingId": "dp-1",
                        "tunnelPairingId": "tp-1",
                        "enabled": true,
                        "state": "connected"
                    }))
                }),
            )
            .route("/api/server/update", get(|| async { Json(json!({ "supported": true })) }))
            .route("/api/server/restart", post(|| async { Json(json!({ "ok": true, "restarting": true })) }));
        let tls_task = tokio::spawn(async move {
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

        let dir = crate::shared::test_dir("relay-admin-routes");
        let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
            dir.join("config.yaml").to_str().unwrap(),
        ));
        let profile = json!({
            "id": "saved-b",
            "name": "Server B",
            "baseUrl": target,
            "skipTlsVerify": false,
            "tlsPin": pin,
        });
        assert!(settings.patch(crate::settings::Kind::State, "ui", &json!({ "remoteServers": [profile] })).is_ok());

        let local_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let local_addr = local_listener.local_addr().unwrap();
        let remote_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let remote_addr = remote_listener.local_addr().unwrap();

        let auth = crate::auth::Auth::new(crate::auth::Settings {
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
        let app = Arc::new(crate::App::new(
            auth,
            local_addr.port(),
            dir.clone(),
            dir.clone(),
            false,
            settings,
            Value::Null,
            crate::opencode::Native::test_connection(([127, 0, 0, 1], 9).into()),
            PathBuf::new(),
            None,
            crate::files::watch::Watches::new(tx),
        ));

        let local_router = super::super::routes()
            .layer(axum::middleware::from_fn_with_state(app.clone(), crate::auth::admit))
            .with_state(app.clone());
        let remote_origin = format!("https://host-a.example:{}", remote_addr.port());
        let remote_channel = crate::auth::tls::Channel {
            origin: remote_origin.clone(),
            origins: Arc::from(vec![remote_origin.clone()]),
            ingress: true,
            socket: CancellationToken::new(),
            principal: Arc::new(std::sync::Mutex::new(None)),
        };
        let remote_router = super::super::routes()
            .layer(axum::middleware::from_fn(move |mut req: axum::extract::Request, next: axum::middleware::Next| {
                req.extensions_mut().insert(crate::auth::Principal(CancellationToken::new()));
                req.extensions_mut().insert(crate::auth::remote::BrowserDevice(uuid::Uuid::new_v4()));
                req.extensions_mut().insert(remote_channel.clone());
                next.run(req)
            }))
            .with_state(app.clone());

        let local_task = tokio::spawn(async move { axum::serve(local_listener, local_router).await.unwrap() });
        let remote_task = tokio::spawn(async move { axum::serve(remote_listener, remote_router).await.unwrap() });

        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let local_base = format!("http://{local_addr}");
        let remote_base = format!("http://{remote_addr}");

        // 1. Pair Server B from local host and capture generation proof.
        let connected = client
            .post(format!("{local_base}/api/remote-servers/saved-b/connect"))
            .header(header::ORIGIN, &local_base)
            .json(&json!({
                "expected": profile,
                "pairingLink": format!("{target}/remote-pair#{code}&tlsPin={pin}"),
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(connected.status(), Status::OK);
        let proof = connected.headers()[super::super::PROOF].to_str().unwrap().to_owned();

        // 2. Local caller receives unstripped `/api/backends/{id}/api/meta` and reaches `/api/server/update`.
        let local_meta: Value = client
            .get(format!("{local_base}/api/backends/saved-b/api/meta"))
            .header(super::super::PROOF, &proof)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(local_meta["serverSelfUpdate"]["supported"], true);
        assert!(local_meta["capabilities"].as_array().unwrap().iter().any(|c| c == "server-restart"));

        let local_upd = client
            .get(format!("{local_base}/api/backends/saved-b/api/server/update"))
            .header(super::super::PROOF, &proof)
            .send()
            .await
            .unwrap();
        assert_eq!(local_upd.status(), Status::OK);

        // 3. Remote HTTPS browser receives `/api/backends/{id}/api/meta` through `endpoints::metadata`,
        // keeping `server-restart` (true for Server B) while stripping self-update metadata.
        let remote_meta_res = client
            .get(format!("{remote_base}/api/backends/saved-b/api/meta"))
            .header(super::super::PROOF, &proof)
            .send()
            .await
            .unwrap();
        assert_eq!(remote_meta_res.status(), Status::OK);
        let remote_proof = remote_meta_res.headers()[super::super::PROOF].to_str().unwrap().to_owned();
        let remote_meta: Value = remote_meta_res.json().await.unwrap();
        assert!(remote_meta.get("serverSelfUpdate").is_none());
        let remote_caps = remote_meta["capabilities"].as_array().unwrap();
        assert!(!remote_caps.iter().any(|c| c == "server-self-update"));
        assert!(remote_caps.iter().any(|c| c == "server-restart"));
        assert!(remote_caps.iter().any(|c| c == "workspaces"));

        // 4. Remote HTTPS browser receives projected `/api/backends/{id}/api/remote-control/status`.
        let remote_status: Value = client
            .get(format!("{remote_base}/api/backends/saved-b/api/remote-control/status"))
            .header(super::super::PROOF, &remote_proof)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(remote_status["manageable"], false);
        assert_eq!(remote_status["enabled"], true);
        for key in ["tunnelManageable", "serverId", "directOrigins", "directPairingId", "tunnelPairingId"] {
            assert!(remote_status.get(key).is_none(), "remote relayed status leaked {key}");
        }

        // 5. Remote HTTPS browser can restart Server B through the relay, while ServerAdmin routes remain refused.
        let remote_restart = client
            .post(format!("{remote_base}/api/backends/saved-b/api/server/restart"))
            .header(header::ORIGIN, &remote_origin)
            .header(super::super::PROOF, &remote_proof)
            .send()
            .await
            .unwrap();
        assert_eq!(remote_restart.status(), Status::OK);
        let remote_restart_body: Value = remote_restart.json().await.unwrap();
        assert_eq!(remote_restart_body["restarting"], true);

        let remote_upd = client
            .get(format!("{remote_base}/api/backends/saved-b/api/server/update"))
            .header(super::super::PROOF, &remote_proof)
            .send()
            .await
            .unwrap();
        assert_eq!(remote_upd.status(), Status::NOT_FOUND);

        local_task.abort();
        remote_task.abort();
        tls_task.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
