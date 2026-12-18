//! Bundled OpenCode plugins: payloads (`artifact`), provisioning, readiness and their lifecycle.
pub mod artifact;
pub mod lifecycle;
pub mod provision;
pub mod readiness;

#[cfg(test)]
mod tests {
    mod provision_recovery;

    use super::{lifecycle, provision};
    use crate::{App, Shared, auth, files::watch::Watches, opencode, settings};
    use serde_json::json;
    use std::{fs, sync::Arc, time::Duration};
    use tokio_util::sync::CancellationToken;

    fn test_app(dir: &std::path::Path) -> Shared {
        let auth = auth::Auth::new(auth::Settings {
            username: "test".into(),
            password: None,
            file: None,
            cookie: "plugin_test".into(),
            token: false,
            managed_local: false,
            skip: true,
            idle: Duration::from_secs(60),
            absolute: Duration::from_secs(60),
        })
        .unwrap();
        let settings =
            settings::Settings::new(settings::document::Location::resolve(dir.join("config.yaml").to_str().unwrap()));
        let (tx, _) = tokio::sync::mpsc::channel(1);
        Arc::new(App::new(
            auth,
            0,
            dir.to_path_buf(),
            dir.to_path_buf(),
            false,
            settings,
            serde_json::Value::Null,
            opencode::Native::test_connection(([127, 0, 0, 1], 9).into()),
            std::path::PathBuf::new(),
            None,
            Watches::new(tx),
        ))
    }
}
