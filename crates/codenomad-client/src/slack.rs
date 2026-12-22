//! Typed client contract for the host-only native Slack bridge (`/api/slack/*`),
//! shared across desktop, mobile, and WebAssembly (`wasm32`) clients.
use crate::backend::Backend;
use reqwest::{Response, StatusCode};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

const ROOT: &str = "/api/slack";
const MAX_RESPONSE_BYTES: usize = 256 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Unauthorized,
    Forbidden,
    NotFound,
    Invalid,
    BadGateway,
    Unavailable,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairedChannel {
    pub channel_id: String,
    pub team_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team_name: Option<String>,
    pub paired_by_user_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub paired_at: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadBinding {
    pub thread_id: String,
    pub channel_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_ts: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_label: Option<String>,
    pub created_at: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairingPreview {
    pub expires_at: u64,
    pub remaining_attempts: u8,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlackStatus {
    pub configured: bool,
    pub enabled: bool,
    pub running: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_user_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub masked_bot_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub masked_app_token: Option<String>,
    pub auto_mirror_new_threads: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_channel_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_pairing: Option<PairingPreview>,
    #[serde(default)]
    pub paired_channels: Vec<PairedChannel>,
    #[serde(default)]
    pub bindings: Vec<ThreadBinding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_event_at: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairingChallenge {
    pub code: String,
    pub expires_at: u64,
    pub status: SlackStatus,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateConfigRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bot_token: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app_token: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_mirror_new_threads: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_channel_id: Option<Option<String>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SetBindingRequest {
    pub channel_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thread_ts: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub create_thread: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thread_label: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TestMessageRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channel_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TestMessageResponse {
    pub ok: bool,
    pub channel_id: String,
    #[serde(default)]
    pub thread_ts: Option<String>,
    pub message_ts: String,
}

fn map_status(status: StatusCode) -> Result<(), Error> {
    match status {
        StatusCode::OK | StatusCode::NO_CONTENT => Ok(()),
        StatusCode::UNAUTHORIZED => Err(Error::Unauthorized),
        StatusCode::FORBIDDEN => Err(Error::Forbidden),
        StatusCode::NOT_FOUND => Err(Error::NotFound),
        StatusCode::BAD_REQUEST | StatusCode::PAYLOAD_TOO_LARGE => Err(Error::Invalid),
        StatusCode::BAD_GATEWAY => Err(Error::BadGateway),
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

fn valid_thread_id(id: &str) -> bool {
    id.strip_prefix("dth_").is_some_and(|rest| {
        (1..=60).contains(&rest.len())
            && rest
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    })
}

fn valid_channel_id(id: &str) -> bool {
    (4..=32).contains(&id.len())
        && id.starts_with('D')
        && id
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
}

fn valid_thread_ts(ts: &str) -> bool {
    if !(3..=32).contains(&ts.len()) {
        return false;
    }
    let Some((secs, frac)) = ts.split_once('.') else {
        return false;
    };
    !secs.is_empty()
        && !frac.is_empty()
        && secs.len() <= 16
        && frac.len() <= 12
        && secs.bytes().all(|b| b.is_ascii_digit())
        && frac.bytes().all(|b| b.is_ascii_digit())
}

pub async fn status(backend: &Backend) -> Result<SlackStatus, Error> {
    let url = format!("{}{ROOT}/status", backend.base.trim_end_matches('/'));
    let resp = backend
        .client
        .get(url)
        .send()
        .await
        .map_err(|_| Error::Unavailable)?;
    decode_json(resp).await
}

pub async fn update_config(
    backend: &Backend,
    request: &UpdateConfigRequest,
) -> Result<SlackStatus, Error> {
    if let Some(Some(ref cid)) = request.default_channel_id
        && !valid_channel_id(cid)
    {
        return Err(Error::Invalid);
    }
    let url = format!("{}{ROOT}/config", backend.base.trim_end_matches('/'));
    let resp = backend
        .client
        .put(url)
        .json(request)
        .send()
        .await
        .map_err(|_| Error::Unavailable)?;
    decode_json(resp).await
}

pub async fn delete_config(backend: &Backend) -> Result<(), Error> {
    let url = format!("{}{ROOT}/config", backend.base.trim_end_matches('/'));
    let resp = backend
        .client
        .delete(url)
        .send()
        .await
        .map_err(|_| Error::Unavailable)?;
    map_status(resp.status())
}

pub async fn create_pairing(backend: &Backend) -> Result<PairingChallenge, Error> {
    let url = format!("{}{ROOT}/pairing", backend.base.trim_end_matches('/'));
    let resp = backend
        .client
        .post(url)
        .send()
        .await
        .map_err(|_| Error::Unavailable)?;
    decode_json(resp).await
}

pub async fn cancel_pairing(backend: &Backend) -> Result<(), Error> {
    let url = format!("{}{ROOT}/pairing", backend.base.trim_end_matches('/'));
    let resp = backend
        .client
        .delete(url)
        .send()
        .await
        .map_err(|_| Error::Unavailable)?;
    map_status(resp.status())
}

pub async fn unpair_channel(backend: &Backend, channel_id: &str) -> Result<SlackStatus, Error> {
    if !valid_channel_id(channel_id) {
        return Err(Error::Invalid);
    }
    let url = format!(
        "{}{ROOT}/channels/{channel_id}",
        backend.base.trim_end_matches('/')
    );
    let resp = backend
        .client
        .delete(url)
        .send()
        .await
        .map_err(|_| Error::Unavailable)?;
    decode_json(resp).await
}

pub async fn set_binding(
    backend: &Backend,
    thread_id: &str,
    request: &SetBindingRequest,
) -> Result<SlackStatus, Error> {
    if !valid_thread_id(thread_id)
        || !valid_channel_id(&request.channel_id)
        || request
            .thread_ts
            .as_deref()
            .is_some_and(|ts| !valid_thread_ts(ts))
        || (request.create_thread == Some(true) && request.thread_ts.is_some())
    {
        return Err(Error::Invalid);
    }
    let url = format!(
        "{}{ROOT}/bindings/{thread_id}",
        backend.base.trim_end_matches('/')
    );
    let resp = backend
        .client
        .put(url)
        .json(request)
        .send()
        .await
        .map_err(|_| Error::Unavailable)?;
    decode_json(resp).await
}

pub async fn remove_binding(backend: &Backend, thread_id: &str) -> Result<SlackStatus, Error> {
    if !valid_thread_id(thread_id) {
        return Err(Error::Invalid);
    }
    let url = format!(
        "{}{ROOT}/bindings/{thread_id}",
        backend.base.trim_end_matches('/')
    );
    let resp = backend
        .client
        .delete(url)
        .send()
        .await
        .map_err(|_| Error::Unavailable)?;
    decode_json(resp).await
}

pub async fn send_test(
    backend: &Backend,
    request: &TestMessageRequest,
) -> Result<TestMessageResponse, Error> {
    if request
        .thread_id
        .as_deref()
        .is_some_and(|tid| !valid_thread_id(tid))
        || request
            .channel_id
            .as_deref()
            .is_some_and(|cid| !valid_channel_id(cid))
    {
        return Err(Error::Invalid);
    }
    let url = format!("{}{ROOT}/test", backend.base.trim_end_matches('/'));
    let resp = backend
        .client
        .post(url)
        .json(request)
        .send()
        .await
        .map_err(|_| Error::Unavailable)?;
    decode_json(resp).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_dto_round_trip_and_tri_state_default_channel_serialization() {
        let req = UpdateConfigRequest {
            bot_token: None,
            app_token: None,
            enabled: Some(true),
            auto_mirror_new_threads: Some(false),
            default_channel_id: Some(None),
        };
        let encoded = serde_json::to_value(&req).unwrap();
        assert_eq!(encoded["enabled"], true);
        assert_eq!(encoded["autoMirrorNewThreads"], false);
        assert!(encoded.get("botToken").is_none());
        assert!(encoded.get("appToken").is_none());
        assert_eq!(
            encoded.get("defaultChannelId"),
            Some(&serde_json::Value::Null)
        );

        let status: SlackStatus = serde_json::from_value(serde_json::json!({
            "configured": true,
            "enabled": true,
            "running": true,
            "teamId": "T01234567",
            "teamName": "Synthetic Workspace",
            "botUserId": "U0BOT1234",
            "botId": "B0BOT1234",
            "maskedBotToken": "xoxb-***",
            "maskedAppToken": "xapp-***",
            "autoMirrorNewThreads": false,
            "defaultChannelId": "D01234567",
            "activePairing": { "expiresAt": 1700000000000u64, "remainingAttempts": 8 },
            "pairedChannels": [{
                "channelId": "D01234567",
                "teamId": "T01234567",
                "teamName": "Synthetic Workspace",
                "pairedByUserId": "U0HUMAN99",
                "pairedAt": 1700000000000u64
            }],
            "bindings": [{
                "threadId": "dth_slack1",
                "channelId": "D01234567",
                "threadTs": "1700000000.000100",
                "threadLabel": "Orion",
                "createdAt": 1700000000000u64
            }],
            "lastEventAt": 1700000000500u64
        }))
        .unwrap();
        assert!(status.configured && status.enabled && status.running);
        assert_eq!(status.masked_bot_token.as_deref(), Some("xoxb-***"));
        assert_eq!(status.masked_app_token.as_deref(), Some("xapp-***"));
        assert_eq!(status.paired_channels.len(), 1);
        assert_eq!(
            status.bindings[0].thread_ts.as_deref(),
            Some("1700000000.000100")
        );
        assert_eq!(status.bindings[0].thread_label.as_deref(), Some("Orion"));

        let bind_create = SetBindingRequest {
            channel_id: "D01234567".into(),
            thread_ts: None,
            create_thread: Some(true),
            thread_label: Some("Orion".into()),
        };
        let encoded_bind = serde_json::to_value(&bind_create).unwrap();
        assert_eq!(encoded_bind["channelId"], "D01234567");
        assert_eq!(encoded_bind["createThread"], true);
        assert_eq!(encoded_bind["threadLabel"], "Orion");
        assert!(encoded_bind.get("threadTs").is_none());

        let test_req = TestMessageRequest {
            thread_id: Some("dth_slack1".into()),
            channel_id: None,
        };
        let encoded_test = serde_json::to_value(&test_req).unwrap();
        assert_eq!(encoded_test["threadId"], "dth_slack1");
        assert!(encoded_test.get("channelId").is_none());

        let test_resp: TestMessageResponse = serde_json::from_value(serde_json::json!({
            "ok": true,
            "channelId": "D01234567",
            "threadTs": "1700000000.000100",
            "messageTs": "1700000000.000200"
        }))
        .unwrap();
        assert!(test_resp.ok);
        assert_eq!(test_resp.channel_id, "D01234567");
        assert_eq!(test_resp.thread_ts.as_deref(), Some("1700000000.000100"));
        assert_eq!(test_resp.message_ts, "1700000000.000200");
    }

    #[test]
    fn client_side_validation_rejects_bad_ids_and_conflicting_binding() {
        let backend = Backend::unauthenticated("http://127.0.0.1:1").unwrap();

        let conflict = SetBindingRequest {
            channel_id: "D01234567".into(),
            thread_ts: Some("1700000000.000100".into()),
            create_thread: Some(true),
            thread_label: None,
        };
        assert_eq!(
            futures_lite::future::block_on(set_binding(&backend, "dth_slack1", &conflict))
                .unwrap_err(),
            Error::Invalid
        );

        let bad_channel = SetBindingRequest {
            channel_id: "../bad".into(),
            thread_ts: None,
            create_thread: None,
            thread_label: None,
        };
        assert_eq!(
            futures_lite::future::block_on(set_binding(&backend, "dth_slack1", &bad_channel))
                .unwrap_err(),
            Error::Invalid
        );

        let bad_ts = SetBindingRequest {
            channel_id: "D01234567".into(),
            thread_ts: Some("not-a-ts".into()),
            create_thread: None,
            thread_label: None,
        };
        assert_eq!(
            futures_lite::future::block_on(set_binding(&backend, "dth_slack1", &bad_ts))
                .unwrap_err(),
            Error::Invalid
        );

        assert_eq!(
            futures_lite::future::block_on(unpair_channel(&backend, "C1234567")).unwrap_err(),
            Error::Invalid
        );

        let bad_test = TestMessageRequest {
            thread_id: Some("../bad".into()),
            channel_id: None,
        };
        assert_eq!(
            futures_lite::future::block_on(send_test(&backend, &bad_test)).unwrap_err(),
            Error::Invalid
        );
    }
}
