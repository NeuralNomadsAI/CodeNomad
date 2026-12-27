//! Administration of the selected computer's desktop app or standalone server.
use crate::backend::{Backend, read_json_limited, read_json_typed_limited};
use serde::Deserialize;
use std::time::Duration;

const MAX_BODY_BYTES: usize = 16 * 1024;
pub const INSTALL_TIMEOUT: Duration = Duration::from_secs(180);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    Unavailable(Option<String>),
    InProgress,
    UpdateFailed,
    Server(String),
    Transport,
    InvalidResponse,
}

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateTarget {
    Desktop,
    Server,
}

impl UpdateTarget {
    fn path(self) -> &'static str {
        match self {
            Self::Desktop => "api/desktop/update",
            Self::Server => "api/server/update",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCheck {
    pub supported: bool,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub feed: Option<String>,
    #[serde(default)]
    pub current_version: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub next_version: Option<String>,
    #[serde(default)]
    pub tag: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateApply {
    pub outcome: String,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub from: Option<String>,
    #[serde(default)]
    pub to: Option<String>,
    #[serde(default)]
    pub tag: Option<String>,
    #[serde(default)]
    pub restarting: bool,
}

async fn map_error(response: reqwest::Response) -> Error {
    let status = response.status();
    let body = read_json_limited(response, 4096).await.ok();
    let code = body
        .as_ref()
        .and_then(|v| v["code"].as_str())
        .map(str::to_owned);
    let msg = body
        .as_ref()
        .and_then(|v| v["error"].as_str())
        .map(str::to_owned);
    if status == reqwest::StatusCode::CONFLICT {
        if code.as_deref() == Some("update_in_progress") {
            return Error::InProgress;
        }
        return Error::Unavailable(code.or(msg));
    }
    if matches!(
        status,
        reqwest::StatusCode::NOT_FOUND | reqwest::StatusCode::METHOD_NOT_ALLOWED
    ) {
        return Error::Unavailable(code);
    }
    if code.as_deref() == Some("update_failed") {
        return Error::UpdateFailed;
    }
    match msg {
        Some(message) if !message.trim().is_empty() => Error::Server(message),
        _ => Error::Transport,
    }
}

pub async fn check_update(backend: &Backend, target: UpdateTarget) -> Result<UpdateCheck> {
    let request = backend
        .client
        .get(format!("{}{}", backend.base, target.path()));
    #[cfg(not(target_arch = "wasm32"))]
    let request = request.timeout(Duration::from_secs(30));
    #[cfg(target_arch = "wasm32")]
    let request = request.fetch_cache_no_store();
    let response = request.send().await.map_err(|_| Error::Transport)?;
    if !response.status().is_success() {
        return Err(map_error(response).await);
    }
    let value = read_json_limited(response, MAX_BODY_BYTES)
        .await
        .map_err(|_| Error::InvalidResponse)?;
    serde_json::from_value(value).map_err(|_| Error::InvalidResponse)
}

pub async fn apply_update(
    backend: &Backend,
    target: UpdateTarget,
    offer: Option<&UpdateCheck>,
) -> Result<UpdateApply> {
    let request = backend
        .client
        .post(format!("{}{}", backend.base, target.path()));
    let request = match target {
        #[cfg(not(target_arch = "wasm32"))]
        UpdateTarget::Server => request.timeout(INSTALL_TIMEOUT),
        #[cfg(target_arch = "wasm32")]
        UpdateTarget::Server => request,
        UpdateTarget::Desktop => {
            let offer = offer
                .filter(|o| o.supported && o.status.as_deref() == Some("available"))
                .ok_or(Error::InvalidResponse)?;
            let (feed, version) = offer
                .feed
                .as_deref()
                .zip(offer.next_version.as_deref())
                .ok_or(Error::InvalidResponse)?;
            // Match the saved-server relay's window for a long write.
            request
                .timeout(Duration::from_secs(30 * 60))
                .json(&serde_json::json!({"feed":feed, "version":version}))
        }
    };
    let response = request.send().await.map_err(|_| Error::Transport)?;
    apply_reply(target, response).await
}

async fn apply_reply(target: UpdateTarget, response: reqwest::Response) -> Result<UpdateApply> {
    if !response.status().is_success() {
        let status = response.status();
        let error = map_error(response).await;
        // A saved server or an intermediate proxy can give up before the PC replies.
        // A definite update_failed from the PC still reaches the user immediately.
        if target == UpdateTarget::Desktop
            && status.is_server_error()
            && error != Error::UpdateFailed
        {
            return Err(Error::Transport);
        }
        return Err(error);
    }
    // The host can restart after the headers but before the full receipt reaches us.
    read_json_typed_limited(response, MAX_BODY_BYTES)
        .await
        .map_err(|_| match target {
            UpdateTarget::Desktop => Error::Transport,
            UpdateTarget::Server => Error::InvalidResponse,
        })
}

pub async fn restart(backend: &Backend) -> Result<()> {
    post(backend, "api/server/restart").await
}

/// The server replies before it stops.
pub async fn shutdown(backend: &Backend) -> Result<()> {
    post(backend, "api/host/shutdown").await
}

async fn post(backend: &Backend, path: &str) -> Result<()> {
    let request = backend.client.post(format!("{}{path}", backend.base));
    #[cfg(not(target_arch = "wasm32"))]
    let request = request.timeout(Duration::from_secs(15));
    let response = request.send().await.map_err(|_| Error::Transport)?;
    if !response.status().is_success() {
        return Err(map_error(response).await);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::remote::Status;
    use serde_json::json;

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_lost_desktop_receipt_needs_a_version_check_but_a_definite_failure_does_not() {
        let reply = |target, status: u16, body: &'static str| {
            let response = hyper::Response::builder()
                .status(status)
                .body(body)
                .unwrap();
            futures_lite::future::block_on(apply_reply(target, response.into())).unwrap_err()
        };
        let desktop = UpdateTarget::Desktop;
        assert_eq!(
            reply(desktop, 200, r#"{"outcome":"install"#),
            Error::Transport
        );
        assert_eq!(
            reply(desktop, 504, r#"{"error":"timeout"}"#),
            Error::Transport
        );
        assert_eq!(
            reply(desktop, 502, r#"{"code":"update_failed"}"#),
            Error::UpdateFailed
        );
        assert_eq!(
            reply(UpdateTarget::Server, 504, r#"{"error":"timeout"}"#),
            Error::Server("timeout".into())
        );
    }

    #[test]
    fn deserializes_update_check_and_apply_responses() {
        let check: UpdateCheck = serde_json::from_value(json!({
            "supported": true,
            "feed": "stable",
            "currentVersion": "2.0.0",
            "status": "available",
            "nextVersion": "2.0.1",
            "tag": "v2.0.1"
        }))
        .unwrap();
        assert!(check.supported);
        assert_eq!(check.status.as_deref(), Some("available"));
        assert_eq!(check.next_version.as_deref(), Some("2.0.1"));

        let apply: UpdateApply = serde_json::from_value(json!({
            "outcome": "upgraded",
            "from": "2.0.0",
            "to": "2.0.1",
            "tag": "v2.0.1",
            "restarting": true
        }))
        .unwrap();
        assert_eq!(apply.outcome, "upgraded");
        assert!(apply.restarting);
    }

    #[test]
    fn tunnel_manageable_defaults_to_true_and_respects_false() {
        let legacy: Status = serde_json::from_value(json!({
            "enabled": true,
            "manageable": true,
            "state": "connected"
        }))
        .unwrap();
        assert!(legacy.can_manage_tunnel());

        let remote_admin: Status = serde_json::from_value(json!({
            "enabled": true,
            "manageable": true,
            "tunnelManageable": false,
            "state": "connected"
        }))
        .unwrap();
        assert!(!remote_admin.can_manage_tunnel());
    }
}
