use std::{
    path::PathBuf,
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use axum::{
    Router,
    body::Bytes,
    extract::{Path as RoutePath, State},
    http::{HeaderMap, StatusCode as Status, header},
    middleware::from_fn_with_state,
};
use serde_json::{Value, json};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::{
    start_route as start_handler, stop_route,
    tunnel::{TunnelSession, TunnelState},
};
use crate::{App, Shared, auth, files, opencode, settings};

#[path = "approval_tests.rs"]
mod approval;
mod bridge_and_previews;
mod concurrency;
mod lifecycle;
mod pairing_and_policy;
mod shutdown_and_rollback;

pub(super) struct FakeTunnel {
    hostname: String,
    url: String,
    state: Mutex<TunnelState>,
    closed_rx: Mutex<Option<oneshot::Receiver<Option<String>>>>,
    _keep_alive: Mutex<Option<oneshot::Sender<Option<String>>>>,
    closed_flag: Arc<AtomicBool>,
}

impl FakeTunnel {
    pub(super) fn live(route: &str) -> (Arc<Self>, Arc<AtomicBool>) {
        let (tx, rx) = oneshot::channel();
        let closed_flag = Arc::new(AtomicBool::new(false));
        let hostname = format!("{route}.tunnel.example");
        let url = format!("https://{hostname}");
        (
            Arc::new(Self {
                hostname,
                url,
                state: Mutex::new(TunnelState::Connected),
                closed_rx: Mutex::new(Some(rx)),
                _keep_alive: Mutex::new(Some(tx)),
                closed_flag: closed_flag.clone(),
            }),
            closed_flag,
        )
    }

    fn pair(route: &str) -> (Arc<Self>, oneshot::Sender<Option<String>>, Arc<AtomicBool>) {
        let (tx, rx) = oneshot::channel();
        let closed_flag = Arc::new(AtomicBool::new(false));
        let hostname = format!("{route}.tunnel.example");
        let url = format!("https://{hostname}");
        (
            Arc::new(Self {
                hostname,
                url,
                state: Mutex::new(TunnelState::Connected),
                closed_rx: Mutex::new(Some(rx)),
                _keep_alive: Mutex::new(None),
                closed_flag: closed_flag.clone(),
            }),
            tx,
            closed_flag,
        )
    }
}

impl TunnelSession for FakeTunnel {
    fn hostname(&self) -> &str {
        &self.hostname
    }

    fn url(&self) -> &str {
        &self.url
    }

    fn state(&self) -> TunnelState {
        *self.state.lock().unwrap()
    }

    fn take_closed(&self) -> Option<oneshot::Receiver<Option<String>>> {
        self.closed_rx.lock().unwrap().take()
    }

    fn close(&self) -> Pin<Box<dyn std::future::Future<Output = bool> + Send + '_>> {
        self.closed_flag.store(true, Ordering::SeqCst);
        *self.state.lock().unwrap() = TunnelState::Stopped;
        Box::pin(async { true })
    }
}

pub(super) fn build_test_app(dir: &PathBuf, origins: Vec<String>, disabled_by_admin: bool) -> Shared {
    build_test_app_with_port(dir, 0, origins, disabled_by_admin)
}

pub(super) fn build_test_app_with_port(
    dir: &PathBuf,
    port: u16,
    origins: Vec<String>,
    disabled_by_admin: bool,
) -> Shared {
    build_app(dir, port, origins, disabled_by_admin, false)
}

fn build_app(dir: &PathBuf, port: u16, origins: Vec<String>, disabled_by_admin: bool, approval: bool) -> Shared {
    let origin = origins.first().cloned().unwrap_or_default();
    let devices = auth::devices::open_for_test_with_policy(dir, origin, origins, disabled_by_admin);
    let auth = auth::Auth::new(auth::Settings {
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
    let settings =
        settings::Settings::new(settings::document::Location::resolve(dir.join("config.yaml").to_str().unwrap()));
    let native = opencode::Native::test_connection(([127, 0, 0, 1], 9).into());
    let build = || {
        App::new(
            auth,
            port,
            dir.clone(),
            dir.clone(),
            false,
            settings,
            if approval { json!({"capabilities":["remote-control"],"serverId":Uuid::new_v4()}) } else { Value::Null },
            native,
            PathBuf::new(),
            Some(devices),
            files::watch::Watches::new(tx),
        )
    };
    let app = if approval { crate::config::with_serve_for_test(build) } else { build() };
    let app = Arc::new(app);
    let remote_router = Router::new()
        .merge(auth::routes())
        .merge(auth::remote_routes())
        .merge(if approval { crate::meta::routes() } else { Router::new() })
        .merge(crate::previews::routes())
        .layer(from_fn_with_state((app.clone(), None), auth::remote::admit))
        .with_state(app.clone());
    app.remote_control.attach_router(remote_router);
    app
}

async fn response_json(resp: axum::response::Response) -> (Status, Value) {
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), 16 * 1024).await.unwrap();
    let value = if bytes.is_empty() { Value::Null } else { serde_json::from_slice(&bytes).unwrap() };
    (status, value)
}

async fn start_route(state: State<Shared>) -> axum::response::Response {
    start_handler(state, HeaderMap::new()).await
}
