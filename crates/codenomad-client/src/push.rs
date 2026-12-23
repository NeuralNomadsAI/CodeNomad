//! Typed Web Push (VAPID) client contract for `/api/push/*`, shared across desktop,
//! mobile (Android/iOS), and WebAssembly (`wasm32`) clients.
use crate::backend::Backend;
use reqwest::{Response, StatusCode};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

const ROOT: &str = "/api/push";
const MAX_RESPONSE_BYTES: usize = 256 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Unauthorized,
    Forbidden,
    NotFound,
    Invalid,
    Unavailable,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PushPreferences {
    pub direct_messages: bool,
    pub needs_input: bool,
    pub session_done: bool,
}

impl Default for PushPreferences {
    fn default() -> Self {
        Self {
            direct_messages: true,
            needs_input: true,
            session_done: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PushStatus {
    pub enabled: bool,
    pub vapid_public_key: String,
    pub subscribed: bool,
    pub preferences: PushPreferences,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PushSubscriptionKeys {
    pub p256dh: String,
    pub auth: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PushSubscriptionInfo {
    pub endpoint: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expiration_time: Option<u64>,
    pub keys: PushSubscriptionKeys,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PushSubscribeRequest {
    pub subscription: PushSubscriptionInfo,
    pub preferences: PushPreferences,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PushAlertKind {
    DirectMessage,
    NeedsInput,
    SessionDone,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PushRouteTarget {
    pub kind: PushAlertKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// The project folder of the conversation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub directory: Option<String>,
}

pub fn valid_route_token(token: &str) -> bool {
    (16..=128).contains(&token.len())
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

fn map_status(status: StatusCode) -> Result<(), Error> {
    match status {
        StatusCode::OK | StatusCode::NO_CONTENT => Ok(()),
        StatusCode::UNAUTHORIZED => Err(Error::Unauthorized),
        StatusCode::FORBIDDEN => Err(Error::Forbidden),
        StatusCode::NOT_FOUND => Err(Error::NotFound),
        StatusCode::BAD_REQUEST | StatusCode::PAYLOAD_TOO_LARGE => Err(Error::Invalid),
        _ => Err(Error::Unavailable),
    }
}

async fn decode_json<T: DeserializeOwned>(response: Response) -> Result<T, Error> {
    map_status(response.status())?;
    let mut stream = response.bytes_stream();
    let mut bytes = Vec::new();
    while let Some(chunk) = futures_lite::StreamExt::next(&mut stream).await {
        let chunk = chunk.map_err(|_| Error::Unavailable)?;
        if bytes.len().saturating_add(chunk.len()) > MAX_RESPONSE_BYTES {
            return Err(Error::Unavailable);
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| Error::Unavailable)
}

pub async fn status(backend: &Backend) -> Result<PushStatus, Error> {
    let url = format!("{}{ROOT}/status", backend.base.trim_end_matches('/'));
    let response = backend
        .client
        .get(url)
        .send()
        .await
        .map_err(|_| Error::Unavailable)?;
    decode_json(response).await
}

pub async fn subscribe(
    backend: &Backend,
    request: &PushSubscribeRequest,
) -> Result<PushStatus, Error> {
    let url = format!("{}{ROOT}/subscription", backend.base.trim_end_matches('/'));
    let response = backend
        .client
        .put(url)
        .json(request)
        .send()
        .await
        .map_err(|_| Error::Unavailable)?;
    decode_json(response).await
}

pub async fn unsubscribe(backend: &Backend) -> Result<(), Error> {
    let url = format!("{}{ROOT}/subscription", backend.base.trim_end_matches('/'));
    let response = backend
        .client
        .delete(url)
        .send()
        .await
        .map_err(|_| Error::Unavailable)?;
    map_status(response.status())
}

pub async fn resolve_route(
    backend: &Backend,
    token: &str,
) -> Result<Option<PushRouteTarget>, Error> {
    if !valid_route_token(token) {
        return Err(Error::Invalid);
    }
    let url = format!(
        "{}{ROOT}/routes/{token}",
        backend.base.trim_end_matches('/')
    );
    let response = backend
        .client
        .get(url)
        .send()
        .await
        .map_err(|_| Error::Unavailable)?;
    if response.status() == StatusCode::NOT_FOUND {
        return Ok(None);
    }
    decode_json(response).await.map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn route_token_validation_rejects_traversal_and_short_tokens() {
        assert!(valid_route_token("0123456789abcdef_XYZ-123"));
        assert!(!valid_route_token("short"));
        assert!(!valid_route_token("../etc/passwd/0123456789"));
        assert!(!valid_route_token("token with spaces 1234567890"));
    }

    #[test]
    fn push_status_and_route_target_round_trip_json() {
        let status: PushStatus = serde_json::from_value(serde_json::json!({
            "enabled": true,
            "vapidPublicKey": "BPubKeyExample",
            "subscribed": true,
            "preferences": { "directMessages": true, "needsInput": true, "sessionDone": false }
        }))
        .unwrap();
        assert!(status.subscribed);
        assert!(status.preferences.direct_messages);

        let route: PushRouteTarget = serde_json::from_value(serde_json::json!({
            "kind": "direct_message",
            "threadId": "dth_abcdef0123456789",
            "sessionId": "ses_1"
        }))
        .unwrap();
        assert_eq!(route.kind, PushAlertKind::DirectMessage);
        assert_eq!(route.thread_id.as_deref(), Some("dth_abcdef0123456789"));
    }

    #[test]
    fn map_status_distinguishes_unauthorized_forbidden_and_not_found() {
        assert_eq!(map_status(StatusCode::OK), Ok(()));
        assert_eq!(map_status(StatusCode::NO_CONTENT), Ok(()));
        assert_eq!(
            map_status(StatusCode::UNAUTHORIZED),
            Err(Error::Unauthorized)
        );
        assert_eq!(map_status(StatusCode::FORBIDDEN), Err(Error::Forbidden));
        assert_eq!(map_status(StatusCode::NOT_FOUND), Err(Error::NotFound));
        assert_eq!(map_status(StatusCode::BAD_REQUEST), Err(Error::Invalid));
    }
}
