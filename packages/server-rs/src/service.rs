//! Running as a user service: graceful stop on Ctrl+C, SIGTERM (Unix), Windows
//! console/logoff/shutdown events, and `POST /api/host/shutdown` from any signed-in client.
use std::time::Duration;

use axum::{
    Json, Router,
    http::header,
    response::{IntoResponse, Response},
    routing::post,
};
use serde_json::json;
use tokio_util::sync::CancellationToken;

use crate::{Shared, host::relaunch::ShutdownIntent};

pub const SHUTDOWN_PATH: &str = "/api/host/shutdown";

/// A signal during a stop already under way, from stdin or a first signal, exits 1 at once
/// (`createServerShutdownHandler`).
pub fn stop_on_terminate(stop: CancellationToken, intent: ShutdownIntent) {
    let trigger = |stop: &CancellationToken, intent: &ShutdownIntent| {
        intent.request_shutdown();
        if stop.is_cancelled() {
            std::process::exit(1);
        }
        stop.cancel();
    };
    #[cfg(unix)]
    tokio::spawn({
        let stop = stop.clone();
        let intent = intent.clone();
        async move {
            use tokio::signal::unix::{SignalKind, signal};
            if let Ok(mut term) = signal(SignalKind::terminate()) {
                while term.recv().await.is_some() {
                    trigger(&stop, &intent);
                }
            }
        }
    });
    #[cfg(windows)]
    {
        use tokio::signal::windows::{ctrl_close, ctrl_logoff, ctrl_shutdown};
        if let Ok(mut sig) = ctrl_close() {
            let stop = stop.clone();
            let intent = intent.clone();
            tokio::spawn(async move {
                if sig.recv().await.is_some() {
                    intent.request_shutdown();
                    stop.cancel();
                }
            });
        }
        if let Ok(mut sig) = ctrl_logoff() {
            let stop = stop.clone();
            let intent = intent.clone();
            tokio::spawn(async move {
                if sig.recv().await.is_some() {
                    intent.request_shutdown();
                    stop.cancel();
                }
            });
        }
        if let Ok(mut sig) = ctrl_shutdown() {
            let stop = stop.clone();
            let intent = intent.clone();
            tokio::spawn(async move {
                if sig.recv().await.is_some() {
                    intent.request_shutdown();
                    stop.cancel();
                }
            });
        }
    }
    tokio::spawn(async move {
        while tokio::signal::ctrl_c().await.is_ok() {
            trigger(&stop, &intent);
        }
    });
}

/// Both listeners mount it behind their sign-in, so every request here comes from a signed-in client.
pub fn shutdown_routes(shutdown: CancellationToken, intent: ShutdownIntent) -> Router<Shared> {
    Router::new().route(SHUTDOWN_PATH, post(move || stop_after_reply(shutdown.clone(), intent.clone())))
}

async fn stop_after_reply(shutdown: CancellationToken, intent: ShutdownIntent) -> Response {
    intent.request_shutdown();
    crate::host::log_file::info("app", "Shutdown requested via API");
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(250)).await;
        shutdown.cancel();
    });
    ([(header::CACHE_CONTROL, "no-store")], Json(json!({ "ok": true, "stopping": true }))).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{App, auth, files, opencode, settings};
    use axum::{http::StatusCode as Status, middleware::from_fn_with_state};
    use serde_json::Value;
    use std::{path::Path, sync::Arc};

    fn test_app(dir: &Path, port: u16) -> Shared {
        let auth_svc = auth::Auth::new(auth::Settings {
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

    #[tokio::test]
    async fn the_attach_token_stops_a_password_protected_server() {
        let dir = crate::shared::test_dir("host-shutdown-attach");
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = test_app(&dir, addr.port());
        let runtime_path = dir.join(crate::host::daemon::RUNTIME_FILE);
        std::fs::write(&runtime_path, b"{}").unwrap();
        let token = app.auth.install_attach_token(runtime_path).unwrap().unwrap();

        let stop = CancellationToken::new();
        let intent = ShutdownIntent::new();
        let router = auth::routes()
            .merge(auth::local_routes())
            .merge(shutdown_routes(stop.clone(), intent))
            .layer(from_fn_with_state(app.clone(), auth::admit))
            .with_state(app);
        let server = tokio::spawn(crate::shared::serve_local(listener, router, stop.clone(), || {}));
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let base = format!("http://{addr}");

        let anonymous =
            client.post(format!("{base}{SHUTDOWN_PATH}")).header(header::ORIGIN, &base).send().await.unwrap();
        assert_eq!(anonymous.status(), Status::UNAUTHORIZED);
        let session = client
            .post(format!("{base}/api/auth/token"))
            .header(header::ORIGIN, &base)
            .json(&json!({ "token": token }))
            .send()
            .await
            .unwrap();
        let cookie = session.headers()[header::SET_COOKIE].to_str().unwrap().split(';').next().unwrap().to_owned();
        let stopped = client
            .post(format!("{base}{SHUTDOWN_PATH}"))
            .header(header::ORIGIN, &base)
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap();
        assert_eq!(stopped.status(), Status::OK);
        server.await.unwrap().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
