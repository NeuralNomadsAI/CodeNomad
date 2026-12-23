//! Running as a user service: graceful stop on Ctrl+C, SIGTERM (Unix), Windows
//! console/logoff/shutdown events, and loopback human-authenticated `POST /api/host/shutdown`.
use std::net::SocketAddr;

use axum::{
    Json, Router,
    extract::{ConnectInfo, Request, State},
    http::{HeaderValue, StatusCode as Status, header},
    response::{IntoResponse, Response},
    routing::post,
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::{Shared, auth};

pub const SHUTDOWN_PATH: &str = "/api/host/shutdown";
pub const SHUTDOWN_TOKEN_HEADER: &str = "x-codenomad-shutdown-token";

/// A signal during a stop already under way, from stdin or a first signal, exits 1 at once
/// (`createServerShutdownHandler`).
pub fn stop_on_terminate(stop: CancellationToken) {
    let trigger = |stop: &CancellationToken| {
        if stop.is_cancelled() {
            std::process::exit(1);
        }
        stop.cancel();
    };
    #[cfg(unix)]
    tokio::spawn({
        let stop = stop.clone();
        async move {
            use tokio::signal::unix::{SignalKind, signal};
            if let Ok(mut term) = signal(SignalKind::terminate()) {
                while term.recv().await.is_some() {
                    trigger(&stop);
                }
            }
        }
    });
    #[cfg(windows)]
    {
        use tokio::signal::windows::{ctrl_close, ctrl_logoff, ctrl_shutdown};
        if let Ok(mut sig) = ctrl_close() {
            let stop = stop.clone();
            tokio::spawn(async move {
                if sig.recv().await.is_some() {
                    stop.cancel();
                }
            });
        }
        if let Ok(mut sig) = ctrl_logoff() {
            let stop = stop.clone();
            tokio::spawn(async move {
                if sig.recv().await.is_some() {
                    stop.cancel();
                }
            });
        }
        if let Ok(mut sig) = ctrl_shutdown() {
            let stop = stop.clone();
            tokio::spawn(async move {
                if sig.recv().await.is_some() {
                    stop.cancel();
                }
            });
        }
    }
    tokio::spawn(async move {
        while tokio::signal::ctrl_c().await.is_ok() {
            trigger(&stop);
        }
    });
}

/// Mounted only on the local HTTP listener and gated behind `--allow-local-shutdown`.
pub fn shutdown_routes(shutdown: CancellationToken, enabled: bool) -> Router<Shared> {
    Router::new().route(
        SHUTDOWN_PATH,
        post(move |state: State<Shared>, req: Request| handle_shutdown(state, req, shutdown.clone(), enabled)),
    )
}

fn json_reply(status: Status, close: bool, body: Value) -> Response {
    let mut res = (status, [(header::CACHE_CONTROL, "no-store")], Json(body)).into_response();
    if close {
        res.headers_mut().insert(header::CONNECTION, HeaderValue::from_static("close"));
    }
    res
}

fn has_valid_shutdown_token(app: &crate::App, headers: &axum::http::HeaderMap) -> bool {
    let mut values = headers.get_all(SHUTDOWN_TOKEN_HEADER).iter();
    let Some(first) = values.next() else {
        return false;
    };
    if values.next().is_some() {
        return false;
    }
    first.to_str().ok().is_some_and(|token| app.auth.verify_shutdown_token(token))
}

async fn handle_shutdown(
    State(app): State<Shared>,
    req: Request,
    shutdown: CancellationToken,
    enabled: bool,
) -> Response {
    let loopback =
        req.extensions().get::<ConnectInfo<SocketAddr>>().is_some_and(|peer| peer.0.ip().to_canonical().is_loopback());
    let remote_channel = req.extensions().get::<auth::tls::Channel>().is_some();
    let forwarded = ["x-codenomad-server-request", "via"].iter().any(|name| req.headers().contains_key(*name));
    if !loopback || remote_channel || forwarded {
        return json_reply(
            Status::FORBIDDEN,
            true,
            json!({ "error": "Local loopback required", "code": "loopback_required" }),
        );
    }
    let human = req.extensions().get::<auth::Principal>().is_some_and(|principal| app.auth.human(principal));
    let shutdown_token_ok = has_valid_shutdown_token(&app, req.headers());
    if !human && !shutdown_token_ok {
        return json_reply(
            Status::UNAUTHORIZED,
            false,
            json!({ "error": "Human session required", "code": "human_required" }),
        );
    }
    if !enabled {
        return json_reply(
            Status::CONFLICT,
            false,
            json!({ "error": "Local shutdown is unavailable", "code": "shutdown_unavailable" }),
        );
    }
    crate::host::log_file::info("app", "Local shutdown requested via API");
    shutdown.cancel();
    json_reply(Status::OK, true, json!({ "ok": true, "stopping": true }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{App, files, opencode, settings};
    use axum::middleware::from_fn_with_state;
    use std::{path::Path, sync::Arc, time::Duration};

    fn test_app(dir: &Path, port: u16, skip: bool) -> Shared {
        let auth_svc = auth::Auth::new(auth::Settings {
            username: "codenomad".into(),
            password: (!skip).then(|| "local-secret-password".into()),
            file: None,
            cookie: auth::DEFAULT_COOKIE.into(),
            token: false,
            managed_local: false,
            skip,
            idle: Duration::from_secs(60),
            absolute: Duration::from_secs(60),
        })
        .unwrap();
        let (tx, _rx) = tokio::sync::mpsc::channel(4);
        Arc::new(App::new(
            auth_svc,
            port,
            dir.to_path_buf(),
            dir.to_path_buf(),
            false,
            settings::Settings::new(settings::document::Location::resolve(dir.join("config.yaml").to_str().unwrap())),
            Value::Null,
            opencode::Native::test_connection(([127, 0, 0, 1], 9).into()),
            std::path::PathBuf::new(),
            None,
            files::watch::Watches::new(tx),
        ))
    }

    fn loopback_request(principal: Option<auth::Principal>) -> Request {
        let mut req =
            Request::post(SHUTDOWN_PATH).extension(ConnectInfo("127.0.0.1:41234".parse::<SocketAddr>().unwrap()));
        if let Some(principal) = principal {
            req = req.extension(principal);
        }
        req.body(axum::body::Body::empty()).unwrap()
    }

    #[tokio::test]
    async fn shutdown_refuses_non_loopback_remote_non_human_and_disabled() {
        let dir = crate::shared::test_dir("host-shutdown-guards");
        let app = test_app(&dir, 0, false);
        let stop = CancellationToken::new();

        // Missing peer ConnectInfo -> 403.
        let missing_peer = Request::post(SHUTDOWN_PATH)
            .extension(auth::Principal(CancellationToken::new()))
            .body(axum::body::Body::empty())
            .unwrap();
        assert_eq!(
            handle_shutdown(State(app.clone()), missing_peer, stop.clone(), true).await.status(),
            Status::FORBIDDEN
        );

        // Non-loopback peer -> 403.
        let lan = Request::post(SHUTDOWN_PATH)
            .extension(ConnectInfo("192.0.2.10:1234".parse::<SocketAddr>().unwrap()))
            .extension(auth::Principal(CancellationToken::new()))
            .body(axum::body::Body::empty())
            .unwrap();
        assert_eq!(handle_shutdown(State(app.clone()), lan, stop.clone(), true).await.status(), Status::FORBIDDEN);

        // Remote/TLS Channel extension even on loopback -> 403.
        let remote = Request::post(SHUTDOWN_PATH)
            .extension(ConnectInfo("127.0.0.1:41234".parse::<SocketAddr>().unwrap()))
            .extension(auth::tls::Channel {
                origin: String::new(),
                origins: Arc::new([]),
                ingress: true,
                socket: CancellationToken::new(),
                principal: Default::default(),
            })
            .extension(auth::Principal(CancellationToken::new()))
            .body(axum::body::Body::empty())
            .unwrap();
        assert_eq!(handle_shutdown(State(app.clone()), remote, stop.clone(), true).await.status(), Status::FORBIDDEN);

        // Proxy/paired-server headers -> 403.
        for name in ["x-codenomad-server-request", "via"] {
            let proxied = Request::post(SHUTDOWN_PATH)
                .header(name, "1")
                .extension(ConnectInfo("127.0.0.1:41234".parse::<SocketAddr>().unwrap()))
                .extension(auth::Principal(CancellationToken::new()))
                .body(axum::body::Body::empty())
                .unwrap();
            assert_eq!(
                handle_shutdown(State(app.clone()), proxied, stop.clone(), true).await.status(),
                Status::FORBIDDEN
            );
        }

        // Missing or revoked principal -> 401.
        assert_eq!(
            handle_shutdown(State(app.clone()), loopback_request(None), stop.clone(), true).await.status(),
            Status::UNAUTHORIZED
        );
        let revoked = CancellationToken::new();
        revoked.cancel();
        assert_eq!(
            handle_shutdown(State(app.clone()), loopback_request(Some(auth::Principal(revoked))), stop.clone(), true)
                .await
                .status(),
            Status::UNAUTHORIZED
        );

        // `--dangerously-skip-auth` has no human session -> 401.
        let skip_app = test_app(&dir, 0, true);
        assert_eq!(
            handle_shutdown(
                State(skip_app),
                loopback_request(Some(auth::Principal(CancellationToken::new()))),
                stop.clone(),
                true
            )
            .await
            .status(),
            Status::UNAUTHORIZED
        );

        // Disabled flag with valid loopback human session -> 409.
        assert_eq!(
            handle_shutdown(
                State(app),
                loopback_request(Some(auth::Principal(CancellationToken::new()))),
                stop.clone(),
                false
            )
            .await
            .status(),
            Status::CONFLICT
        );
        assert!(!stop.is_cancelled());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn shutdown_drains_local_listener_gracefully_for_human_session() {
        let dir = crate::shared::test_dir("host-shutdown-drain");
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = test_app(&dir, addr.port(), false);
        let stop = CancellationToken::new();
        let router = auth::routes()
            .merge(auth::local_routes())
            .merge(shutdown_routes(stop.clone(), true))
            .layer(from_fn_with_state(app.clone(), auth::admit))
            .with_state(app);
        let server = tokio::spawn(crate::shared::serve_local(listener, router, stop.clone(), || {}));
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let base = format!("http://{addr}");

        // Unauthenticated caller is refused before dispatch.
        let anon = client.post(format!("{base}{SHUTDOWN_PATH}")).header(header::ORIGIN, &base).send().await.unwrap();
        assert_eq!(anon.status(), Status::UNAUTHORIZED);
        assert!(!stop.is_cancelled());

        // Login as human, then request local shutdown.
        let login = client
            .post(format!("{base}/api/auth/login"))
            .header(header::ORIGIN, &base)
            .json(&json!({"username":"codenomad","password":"local-secret-password"}))
            .send()
            .await
            .unwrap();
        assert_eq!(login.status(), Status::OK);
        let cookie = login.headers()[header::SET_COOKIE].to_str().unwrap().split(';').next().unwrap().to_owned();

        let res = client
            .post(format!("{base}{SHUTDOWN_PATH}"))
            .header(header::ORIGIN, &base)
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), Status::OK);
        assert_eq!(res.headers().get(header::CACHE_CONTROL).and_then(|v| v.to_str().ok()), Some("no-store"));
        assert_eq!(res.json::<Value>().await.unwrap(), json!({"ok": true, "stopping": true}));

        assert!(stop.is_cancelled());
        server.await.unwrap().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn shutdown_token_stops_password_protected_daemon_and_cannot_authenticate_api() {
        let dir = crate::shared::test_dir("host-shutdown-token");
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = test_app(&dir, addr.port(), false);
        let runtime_path = dir.join(crate::host::daemon::RUNTIME_FILE);
        std::fs::write(&runtime_path, b"{}").unwrap();
        let shutdown_token = app.auth.install_shutdown_token(runtime_path.clone()).unwrap();

        let stop = CancellationToken::new();
        let router = auth::routes()
            .merge(auth::local_routes())
            .merge(shutdown_routes(stop.clone(), true))
            .route("/api/meta", axum::routing::get(|| async { Json(json!({"ok": true})) }))
            .layer(from_fn_with_state(app.clone(), auth::admit))
            .with_state(app.clone());
        let server = tokio::spawn(crate::shared::serve_local(listener, router, stop.clone(), || {}));
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let base = format!("http://{addr}");

        // Shutdown token never grants access to any other API route.
        let meta =
            client.get(format!("{base}/api/meta")).header(SHUTDOWN_TOKEN_HEADER, &shutdown_token).send().await.unwrap();
        assert_eq!(meta.status(), Status::UNAUTHORIZED);

        // Wrong or duplicate shutdown token headers are rejected.
        let wrong = client
            .post(format!("{base}{SHUTDOWN_PATH}"))
            .header(header::ORIGIN, &base)
            .header(SHUTDOWN_TOKEN_HEADER, "wrong-secret")
            .send()
            .await
            .unwrap();
        assert_eq!(wrong.status(), Status::UNAUTHORIZED);
        let dup = client
            .post(format!("{base}{SHUTDOWN_PATH}"))
            .header(header::ORIGIN, &base)
            .header(SHUTDOWN_TOKEN_HEADER, &shutdown_token)
            .header(SHUTDOWN_TOKEN_HEADER, &shutdown_token)
            .send()
            .await
            .unwrap();
        assert_eq!(dup.status(), Status::UNAUTHORIZED);
        assert!(!stop.is_cancelled());

        // Non-loopback or remote requests with a valid shutdown token are still refused (403).
        let remote_req = Request::post(SHUTDOWN_PATH)
            .header(SHUTDOWN_TOKEN_HEADER, &shutdown_token)
            .extension(ConnectInfo("192.0.2.10:1234".parse::<SocketAddr>().unwrap()))
            .body(axum::body::Body::empty())
            .unwrap();
        assert_eq!(
            handle_shutdown(State(app.clone()), remote_req, stop.clone(), true).await.status(),
            Status::FORBIDDEN
        );

        // Removing runtime.json invalidates shutdownToken; restoring it re-enables shutdown.
        std::fs::remove_file(&runtime_path).unwrap();
        let missing_runtime = client
            .post(format!("{base}{SHUTDOWN_PATH}"))
            .header(header::ORIGIN, &base)
            .header(SHUTDOWN_TOKEN_HEADER, &shutdown_token)
            .send()
            .await
            .unwrap();
        assert_eq!(missing_runtime.status(), Status::UNAUTHORIZED);
        assert!(!stop.is_cancelled());

        std::fs::write(&runtime_path, b"{}").unwrap();
        let ok = client
            .post(format!("{base}{SHUTDOWN_PATH}"))
            .header(header::ORIGIN, &base)
            .header(SHUTDOWN_TOKEN_HEADER, &shutdown_token)
            .send()
            .await
            .unwrap();
        assert_eq!(ok.status(), Status::OK);
        assert_eq!(ok.json::<Value>().await.unwrap(), json!({"ok": true, "stopping": true}));
        assert!(stop.is_cancelled());

        app.auth.clear_shutdown_token();
        assert!(!app.auth.verify_shutdown_token(&shutdown_token));
        server.await.unwrap().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
