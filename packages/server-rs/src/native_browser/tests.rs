use super::*;
use tokio::sync::mpsc;

mod devices;
mod holds_and_attachment;
mod tab_contract;
mod targets;
mod window_channels;

fn target(workspace: &str, session: &str) -> Target {
    Target {
        workspace_id: workspace.into(),
        session_id: session.into(),
        idle: false,
        has_preview: None,
        desktop: Default::default(),
        local: true,
    }
}

/// Holds a window for `target`'s conversation, which answers as `host` says.
fn window(holds: &Holds, target: Target, host: impl Fn(&str, &Value) -> Result<Value, String> + Send + 'static) {
    let id = Uuid::new_v4();
    holds.registry.lock().unwrap().put(id, target, Instant::now()).unwrap();
    let window = holds.channel(id).unwrap();
    tokio::spawn(async move { window.serve(host).await });
}

fn app(dir: &std::path::Path, port: u16, native: std::net::SocketAddr) -> Shared {
    let auth = crate::auth::Auth::new(crate::auth::Settings {
        username: "fixture".into(),
        password: None,
        file: None,
        cookie: "fixture".into(),
        token: false,
        skip: true,
        managed_local: false,
        idle: HOLD,
        absolute: HOLD,
    })
    .unwrap();
    let (tx, _) = mpsc::channel(1);
    Arc::new(crate::App::new(
        auth,
        port,
        dir.to_owned(),
        dir.to_owned(),
        false,
        crate::settings::Settings::new(crate::settings::document::Location::resolve(
            dir.join("config.yaml").to_str().unwrap(),
        )),
        Value::Null,
        crate::opencode::Native::test_connection(native),
        Default::default(),
        None,
        crate::files::watch::Watches::new(tx),
    ))
}
