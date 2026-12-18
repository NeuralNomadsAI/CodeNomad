use std::{sync::Arc, time::Duration};

use serde_json::{Value, json};

use super::{credentials::saved_origin, ssh};
use crate::settings::Kind;

mod generation_scope;
mod pinned_tls_pairing;
mod relay_scoping;
mod ssh_forward;

pub(super) fn relay_app(
    directory: std::path::PathBuf,
    settings: crate::settings::Settings,
    port: u16,
) -> crate::Shared {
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
