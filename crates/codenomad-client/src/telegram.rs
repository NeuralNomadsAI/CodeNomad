//! Typed client contract for the host-only native Telegram bridge (`/api/telegram/*`),
//! shared across desktop, mobile, and WebAssembly (`wasm32`) clients.
use crate::backend::Backend;
use reqwest::{Response, StatusCode};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

const ROOT: &str = "/api/telegram";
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
pub struct PairedChat {
    pub chat_id: i64,
    pub chat_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    pub paired_by_user_id: i64,
    pub paired_at: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadBinding {
    pub thread_id: String,
    pub chat_id: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_thread_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic_name: Option<String>,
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
pub struct TelegramStatus {
    pub configured: bool,
    pub enabled: bool,
    pub running: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_username: Option<String>,
    #[serde(default)]
    pub bot_topics_enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub masked_token: Option<String>,
    pub auto_mirror_new_threads: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_chat_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_pairing: Option<PairingPreview>,
    #[serde(default)]
    pub paired_chats: Vec<PairedChat>,
    #[serde(default)]
    pub bindings: Vec<ThreadBinding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_poll_at: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairingChallenge {
    pub code: String,
    pub expires_at: u64,
    pub status: TelegramStatus,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateConfigRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bot_token: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_mirror_new_threads: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_chat_id: Option<Option<i64>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SetBindingRequest {
    pub chat_id: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_thread_id: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub create_topic: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub topic_name: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TestMessageRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TestMessageResponse {
    pub ok: bool,
    pub chat_id: i64,
    #[serde(default)]
    pub message_thread_id: Option<i64>,
    pub message_id: i64,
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

pub async fn status(backend: &Backend) -> Result<TelegramStatus, Error> {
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
) -> Result<TelegramStatus, Error> {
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

pub async fn unpair_chat(backend: &Backend, chat_id: i64) -> Result<TelegramStatus, Error> {
    if chat_id == 0 {
        return Err(Error::Invalid);
    }
    let url = format!(
        "{}{ROOT}/chats/{chat_id}",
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
) -> Result<TelegramStatus, Error> {
    if !valid_thread_id(thread_id)
        || request.chat_id == 0
        || request.message_thread_id.is_some_and(|id| id <= 0)
        || (request.create_topic == Some(true) && request.message_thread_id.is_some())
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

pub async fn remove_binding(backend: &Backend, thread_id: &str) -> Result<TelegramStatus, Error> {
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
        || request.chat_id == Some(0)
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
    fn wire_dto_round_trip_and_tri_state_default_chat_serialization() {
        let req = UpdateConfigRequest {
            bot_token: None,
            enabled: Some(true),
            auto_mirror_new_threads: Some(false),
            default_chat_id: Some(None),
        };
        let encoded = serde_json::to_value(&req).unwrap();
        assert_eq!(encoded["enabled"], true);
        assert_eq!(encoded["autoMirrorNewThreads"], false);
        assert!(encoded.get("botToken").is_none());
        assert_eq!(encoded.get("defaultChatId"), Some(&serde_json::Value::Null));

        let status: TelegramStatus = serde_json::from_value(serde_json::json!({
            "configured": true,
            "enabled": true,
            "running": true,
            "botId": 123456,
            "botUsername": "synth_bot",
            "maskedToken": "123456:***",
            "autoMirrorNewThreads": true,
            "defaultChatId": -1001234567,
            "activePairing": { "expiresAt": 1700000000000u64, "remainingAttempts": 9 },
            "pairedChats": [{
                "chatId": -1001234567,
                "chatType": "supergroup",
                "title": "Team",
                "pairedByUserId": 42,
                "pairedAt": 1700000000000u64
            }],
            "bindings": [{
                "threadId": "dth_abc123",
                "chatId": -1001234567,
                "messageThreadId": 7,
                "createdAt": 1700000000000u64
            }]
        }))
        .unwrap();
        assert!(status.configured && status.enabled && status.running);
        assert!(!status.bot_topics_enabled);
        assert_eq!(status.paired_chats.len(), 1);
        assert_eq!(status.bindings[0].message_thread_id, Some(7));
        assert_eq!(status.bindings[0].topic_name, None);
        assert!(valid_thread_id("dth_abc123"));
        assert!(!valid_thread_id("../bad"));

        let status_topics: TelegramStatus = serde_json::from_value(serde_json::json!({
            "configured": true,
            "enabled": true,
            "running": false,
            "botTopicsEnabled": true,
            "autoMirrorNewThreads": false,
            "pairedChats": [],
            "bindings": [{
                "threadId": "dth_topic1",
                "chatId": 9001,
                "messageThreadId": 101,
                "topicName": "Orion",
                "createdAt": 1700000000000u64
            }]
        }))
        .unwrap();
        assert!(status_topics.bot_topics_enabled);
        assert_eq!(
            status_topics.bindings[0].topic_name.as_deref(),
            Some("Orion")
        );

        let bind_create = SetBindingRequest {
            chat_id: 9001,
            message_thread_id: None,
            create_topic: Some(true),
            topic_name: Some("Orion".into()),
        };
        let encoded_bind = serde_json::to_value(&bind_create).unwrap();
        assert_eq!(encoded_bind["chatId"], 9001);
        assert_eq!(encoded_bind["createTopic"], true);
        assert_eq!(encoded_bind["topicName"], "Orion");
        assert!(encoded_bind.get("messageThreadId").is_none());

        let test_req = TestMessageRequest {
            thread_id: Some("dth_topic1".into()),
            chat_id: None,
        };
        let encoded_test = serde_json::to_value(&test_req).unwrap();
        assert_eq!(encoded_test["threadId"], "dth_topic1");
        assert!(encoded_test.get("chatId").is_none());

        let test_resp: TestMessageResponse = serde_json::from_value(serde_json::json!({
            "ok": true,
            "chatId": 9001,
            "messageThreadId": 101,
            "messageId": 55
        }))
        .unwrap();
        assert!(test_resp.ok);
        assert_eq!(test_resp.chat_id, 9001);
        assert_eq!(test_resp.message_thread_id, Some(101));
        assert_eq!(test_resp.message_id, 55);
    }

    #[test]
    fn client_side_validation_rejects_conflicting_topic_binding_and_invalid_test_target() {
        let backend = Backend::unauthenticated("http://127.0.0.1:1").unwrap();
        let conflict = SetBindingRequest {
            chat_id: 9001,
            message_thread_id: Some(101),
            create_topic: Some(true),
            topic_name: None,
        };
        let err = futures_lite::future::block_on(set_binding(&backend, "dth_topic1", &conflict))
            .unwrap_err();
        assert_eq!(err, Error::Invalid);

        let bad_test_thread = TestMessageRequest {
            thread_id: Some("../bad".into()),
            chat_id: None,
        };
        assert_eq!(
            futures_lite::future::block_on(send_test(&backend, &bad_test_thread)).unwrap_err(),
            Error::Invalid
        );

        let zero_chat = TestMessageRequest {
            thread_id: None,
            chat_id: Some(0),
        };
        assert_eq!(
            futures_lite::future::block_on(send_test(&backend, &zero_chat)).unwrap_err(),
            Error::Invalid
        );
    }
}
