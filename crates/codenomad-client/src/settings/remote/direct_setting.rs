//! Host-only `server` settings the desktop applies at its next launch.
use super::{Error, ListeningMode, Result, check_response, read_error_message};
use crate::backend::{Backend, read_json};
use serde_json::{Value, json};

pub const DEFAULT_HTTPS_PORT: u16 = 9898;

/// A port the desktop accepts in `server.httpsPort`.
pub(super) fn https_port(value: u64) -> Option<u16> {
    u16::try_from(value).ok().filter(|port| *port >= 1024)
}

/// Field input: empty restores the default (`Some(None)`); anything else must be a valid port.
pub fn parse_https_port(input: &str) -> Option<Option<u16>> {
    match input.trim() {
        "" => Some(None),
        value => value.parse().ok().and_then(https_port).map(Some),
    }
}

/// A host-only `server` setting the desktop applies at its next launch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DirectSetting {
    ListeningMode(ListeningMode),
    /// `None` restores [`DEFAULT_HTTPS_PORT`].
    HttpsPort(Option<u16>),
}

impl DirectSetting {
    pub(super) fn patch(self) -> Value {
        match self {
            Self::ListeningMode(mode) => json!({"listeningMode": mode.as_str()}),
            Self::HttpsPort(port) => json!({"httpsPort": port}),
        }
    }

    pub(super) fn saved_in(self, doc: &Value) -> bool {
        match self {
            Self::ListeningMode(mode) => matches_listening_mode(doc, mode.as_str()),
            Self::HttpsPort(port) => match doc.get("httpsPort") {
                None | Some(Value::Null) => port.is_none(),
                Some(value) => port.is_some() && value.as_u64() == port.map(u64::from),
            },
        }
    }
}

/// Persists a [`DirectSetting`] through the Server config owner.
/// On an uncertain write, re-reads the authoritative server config instead of replaying.
/// Returns `Ok(Some(message))` when the server replied with an explicit 5xx message even though
/// the authoritative readback confirmed the target value.
pub async fn set_direct_setting(
    backend: &Backend,
    setting: DirectSetting,
) -> Result<Option<String>> {
    let url = format!("{}api/storage/config/server", backend.base);
    let response = backend
        .client
        .patch(&url)
        .json(&setting.patch())
        .send()
        .await;
    match response {
        Ok(resp) if resp.status().is_success() => {
            if let Ok(doc) = read_json(resp).await
                && doc.is_object()
            {
                return if setting.saved_in(&doc) {
                    Ok(None)
                } else {
                    Err(Error::SaveFailed)
                };
            }
            confirm_direct_setting(backend, &url, setting, Error::SaveFailed).await
        }
        Ok(resp) if resp.status().is_server_error() => {
            let err = match read_error_message(resp).await {
                Some(message) => Error::Server(message),
                None => Error::SaveFailed,
            };
            confirm_direct_setting(backend, &url, setting, err).await
        }
        Ok(resp) => match read_error_message(resp).await {
            Some(message) => Err(Error::Server(message)),
            None => Err(Error::SaveFailed),
        },
        Err(_) => confirm_direct_setting(backend, &url, setting, Error::Transport).await,
    }
}

async fn confirm_direct_setting(
    backend: &Backend,
    url: &str,
    setting: DirectSetting,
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
    if doc.is_object() && setting.saved_in(&doc) {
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
