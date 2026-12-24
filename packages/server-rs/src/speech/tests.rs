//! Parity tests for `/api/speech/*` routes: capabilities, direction resolution,
//! desktop engine & consent profile stores, transcription fallback/redaction/cancellation,
//! binary streaming synthesis cancellation, and Remote Control admission.
mod capabilities_and_desktop;
mod providers;
mod remote_control;
mod synthesize;
mod transcribe;

use std::{path::PathBuf, sync::Arc, time::Duration};

use axum::{Router, extract::Request};
use serde_json::Value;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use crate::{
    App, Shared,
    auth::{Principal, devices},
    opencode::Native,
    settings::{Settings, document::Location},
    speech,
};

struct Harness {
    dir: PathBuf,
    app: Shared,
}

impl Drop for Harness {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Harness {
    fn new(label: &str, config_yaml: Option<&str>, ingress: bool) -> Self {
        let dir = crate::shared::test_dir(label);
        let config_path = dir.join("config.yaml");
        if let Some(yaml) = config_yaml {
            std::fs::write(&config_path, yaml).unwrap();
        }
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
        let settings = Settings::new(Location::resolve(config_path.to_str().unwrap()));
        // Isolate desktop voice and speech env from host environment variables by default.
        settings.set_desktop_voice_env_for_test(None, "stable".into());
        settings.set_speech_env_for_test(None, None);
        let dev = if ingress {
            devices::open_ingress_for_test(&dir, "https://10.0.0.5:9898".into())
        } else {
            devices::open_for_test(&dir, "https://10.0.0.5:9898".into(), vec!["https://10.0.0.5:9898".into()])
        };
        let app = Arc::new(App::new(
            auth,
            0,
            dir.clone(),
            dir.clone(),
            false,
            settings,
            Value::Null,
            Native::connect("opencode").unwrap(),
            PathBuf::new(),
            Some(dev),
            crate::files::watch::Watches::new(tx),
        ));
        Self { dir, app }
    }

    fn local_router(&self, cancel: CancellationToken) -> Router {
        speech::routes()
            .layer(axum::middleware::from_fn(move |mut req: Request, next: axum::middleware::Next| {
                let c = cancel.clone();
                async move {
                    req.extensions_mut().insert(Principal(c));
                    next.run(req).await
                }
            }))
            .with_state(self.app.clone())
    }

    async fn serve_local(&self, cancel: CancellationToken) -> (String, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let router = self.local_router(cancel);
        let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        (format!("http://{addr}"), task)
    }
}

fn test_client() -> reqwest::Client {
    reqwest::Client::builder().no_proxy().build().unwrap()
}

struct DropSignal(Option<Arc<Notify>>);
impl Drop for DropSignal {
    fn drop(&mut self) {
        if let Some(n) = self.0.take() {
            n.notify_one();
        }
    }
}
