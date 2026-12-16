use crate::backend::{Backend, read_json};
use serde_json::{Value, json};

use super::{Error, ListeningMode, Result, check_response, read_error_message};

pub const DEFAULT_DIRECT_HTTPS_PORT: u16 = 9898;
pub const MIN_DIRECT_HTTPS_PORT: u16 = 1024;
pub const MAX_DIRECT_HTTPS_PORT: u16 = 65535;

pub fn parse_direct_https_port(raw: &str) -> std::result::Result<Option<u16>, ()> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if !trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return Err(());
    }
    let port = trimmed.parse::<u16>().map_err(|_| ())?;
    if (MIN_DIRECT_HTTPS_PORT..=MAX_DIRECT_HTTPS_PORT).contains(&port) {
        Ok(Some(port))
    } else {
        Err(())
    }
}

pub(super) fn valid_direct_https_port(value: &Value) -> Option<u16> {
    value
        .as_u64()
        .filter(|p| {
            (u64::from(MIN_DIRECT_HTTPS_PORT)..=u64::from(MAX_DIRECT_HTTPS_PORT)).contains(p)
        })
        .map(|p| p as u16)
}

pub(super) fn parse_port_u16(value: &Value) -> Option<u16> {
    value
        .as_u64()
        .and_then(|p| u16::try_from(p).ok())
        .filter(|&p| p > 0)
}

/// Persists `server.listeningMode` through the Server config owner.
/// On an uncertain write, re-reads the authoritative server config instead of replaying.
/// Returns `Ok(Some(message))` when the server replied with an explicit 5xx message even though
/// the authoritative readback confirmed the target mode.
pub async fn set_listening_mode(backend: &Backend, mode: ListeningMode) -> Result<Option<String>> {
    let target = mode.as_str();
    patch_server_setting(backend, json!({"listeningMode": target}), |doc| {
        matches_listening_mode(doc, target)
    })
    .await
}

/// Persists `server.httpsPort` (`None` clears to default `9898`) through the Server config owner.
pub async fn set_https_port(backend: &Backend, port: Option<u16>) -> Result<Option<String>> {
    patch_server_setting(backend, json!({"httpsPort": port}), |doc| {
        matches_https_port(doc, port)
    })
    .await
}

async fn patch_server_setting(
    backend: &Backend,
    body: Value,
    matches: impl Fn(&Value) -> bool,
) -> Result<Option<String>> {
    let url = format!("{}api/storage/config/server", backend.base);
    let response = backend.client.patch(&url).json(&body).send().await;
    match response {
        Ok(resp) if resp.status().is_success() => {
            if let Ok(doc) = read_json(resp).await
                && doc.is_object()
            {
                return if matches(&doc) {
                    Ok(None)
                } else {
                    Err(Error::SaveFailed)
                };
            }
            confirm_server_setting(backend, &url, &matches, Error::SaveFailed).await
        }
        Ok(resp) if resp.status().is_server_error() => {
            let err = match read_error_message(resp).await {
                Some(message) => Error::Server(message),
                None => Error::SaveFailed,
            };
            confirm_server_setting(backend, &url, &matches, err).await
        }
        Ok(resp) => match read_error_message(resp).await {
            Some(message) => Err(Error::Server(message)),
            None => Err(Error::SaveFailed),
        },
        Err(_) => confirm_server_setting(backend, &url, &matches, Error::Transport).await,
    }
}

async fn confirm_server_setting(
    backend: &Backend,
    url: &str,
    matches: &impl Fn(&Value) -> bool,
    fallback: Error,
) -> Result<Option<String>> {
    let request = backend
        .client
        .get(url)
        .query(&[("authoritative", "1")])
        .header(reqwest::header::CACHE_CONTROL, "no-store");
    #[cfg(target_arch = "wasm32")]
    let request = request.fetch_cache_no_store();
    let Ok(resp) = request.send().await else {
        return Err(fallback);
    };
    let resp = match check_response(resp).await {
        Ok(resp) => resp,
        Err(Error::Server(message)) if !matches!(fallback, Error::Server(_)) => {
            return Err(Error::Server(message));
        }
        Err(_) => return Err(fallback),
    };
    let Ok(doc) = read_json(resp).await else {
        return Err(fallback);
    };
    if doc.is_object() && matches(&doc) {
        let warning = match fallback {
            Error::Server(message) => Some(message),
            _ => None,
        };
        Ok(warning)
    } else {
        Err(fallback)
    }
}

pub(super) fn matches_listening_mode(doc: &Value, target: &str) -> bool {
    match doc.get("listeningMode") {
        None | Some(Value::Null) => target == ListeningMode::Local.as_str(),
        Some(Value::String(value)) => value == target,
        Some(_) => false,
    }
}

pub(super) fn matches_https_port(doc: &Value, target: Option<u16>) -> bool {
    match target {
        None => doc.get("httpsPort").is_none_or(Value::is_null),
        Some(port) => doc.get("httpsPort").and_then(Value::as_u64) == Some(u64::from(port)),
    }
}
