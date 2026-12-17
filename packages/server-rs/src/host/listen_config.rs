//! Desktop listener choices saved in `config.yaml` (`server.listeningMode`, `server.httpsPort`).
use serde_json::Value;

use super::Bind;
use crate::{
    auth,
    settings::document::{self, Location},
};

/// A preferred HTTP port gives way to the HTTPS port it would shadow.
pub(super) fn yield_http_port(http: &mut Bind, https: Option<&auth::tls::Settings>) {
    if http.fallback
        && https
            .is_some_and(|tls| tls.bind.port == http.port && (tls.bind.ip == http.ip || tls.bind.ip.is_unspecified()))
    {
        http.port = 0;
    }
}

/// Resolve the native listener only after the selected profile has been migrated.
/// `server.httpsPort` stays a preferred port: a busy one falls back like the 9898 default.
pub fn open_settings(
    location: Location,
    https: &mut Option<auth::tls::Settings>,
    http: &mut Bind,
    from_config: bool,
) -> std::io::Result<crate::settings::Settings> {
    let settings = crate::settings::Settings::open(location)?;
    let config = &settings.location.config;
    if from_config
        && let Some(tls) = https
        && config.is_file()
        && let Ok(doc) = document::read(config)
        && let Some(server) = doc.get("server")
    {
        if server.get("listeningMode").and_then(Value::as_str) == Some("all") {
            tls.bind.ip = [0, 0, 0, 0].into();
        }
        if let Some(port) = server.get("httpsPort").and_then(Value::as_u64)
            && (1024..=65535).contains(&port)
            && tls.bind.fallback
        {
            tls.bind.port = port as u16;
        }
        yield_http_port(http, Some(tls));
    }
    Ok(settings)
}
