use super::Bind;
use crate::{
    auth,
    settings::document::{self, Location},
};

/// Resolve the native listener and configured HTTPS port only after the selected profile has been migrated.
pub fn open_settings(
    location: Location,
    https: &mut Option<auth::tls::Settings>,
    http: &mut Bind,
    from_config: bool,
) -> std::io::Result<(crate::settings::Settings, bool)> {
    let settings = crate::settings::Settings::open(location)?;
    let config = &settings.location.config;
    let mut https_port_from_config = false;
    if let Some(tls) = https
        && config.is_file()
        && let Ok(doc) = document::read(config)
        && let Some(server) = doc.get("server")
    {
        if from_config && server.get("listeningMode").and_then(serde_json::Value::as_str) == Some("all") {
            tls.bind.ip = [0, 0, 0, 0].into();
        }
        if tls.bind.fallback
            && let Some(port) =
                server.get("httpsPort").and_then(serde_json::Value::as_u64).filter(|p| (1024..=65535).contains(p))
        {
            tls.bind.port = port as u16;
            https_port_from_config = true;
            if http.fallback && http.port == tls.bind.port && (tls.bind.ip == http.ip || tls.bind.ip.is_unspecified()) {
                http.port = 0;
            }
        }
    }
    Ok((settings, https_port_from_config))
}
