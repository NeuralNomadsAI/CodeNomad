use super::Bind;
use crate::{
    auth,
    settings::document::{self, Location},
};

/// Resolve the native listener and configured HTTPS port only after the selected profile has been migrated.
pub fn open_settings(
    location: Location,
    https: &mut Option<auth::tls::Settings>,
    desktop: bool,
    from_config: bool,
) -> std::io::Result<crate::settings::Settings> {
    let settings = crate::settings::Settings::open(location)?;
    let config = &settings.location.config;
    if desktop
        && let Some(tls) = https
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
        }
    }
    Ok(settings)
}

/// Bind the priority listener first. If both want 9899, the other listener's
/// ordinary AddrInUse fallback handles the collision.
pub fn https_first(http: &Bind, https: Option<&auth::tls::Settings>, desktop: bool) -> bool {
    https.is_some_and(|tls| tls.bind.port != 0 && (!tls.bind.fallback || desktop && (http.fallback || http.port == 0)))
}
