//! Hardened Telegram Bot API HTTPS client (`https://api.telegram.org`).
//! Reuses one redirect-free HTTP client, enforces bounded JSON responses, clean cancellation,
//! and strict error sanitization so bot tokens never appear in logs or status fields.
use std::{sync::LazyLock, time::Duration};

use futures_util::StreamExt;
use reqwest::{Client, Response, StatusCode, redirect::Policy};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

const PRODUCTION_API_BASE: &str = "https://api.telegram.org";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const SHORT_REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_API_RESPONSE_BYTES: usize = 1024 * 1024;

static HTTP_CLIENT: LazyLock<Result<Client, String>> = LazyLock::new(|| {
    Client::builder()
        .redirect(Policy::none())
        .connect_timeout(CONNECT_TIMEOUT)
        .no_proxy()
        .build()
        .map_err(|e| e.to_string())
});

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ApiError {
    Unauthorized(String),
    Rejected(String),
    Transient(String),
    Cancelled,
}

impl ApiError {
    pub fn summary(&self) -> String {
        match self {
            Self::Unauthorized(msg) | Self::Rejected(msg) | Self::Transient(msg) => msg.clone(),
            Self::Cancelled => "request cancelled".to_owned(),
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct BotUser {
    pub id: i64,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub has_topics_enabled: bool,
}

#[derive(Clone, Debug, Deserialize)]
pub struct TgForumTopic {
    pub message_thread_id: i64,
    pub name: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct TgUser {
    pub id: i64,
    #[serde(default)]
    pub is_bot: bool,
    #[serde(default)]
    pub username: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct TgChat {
    pub id: i64,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub username: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct TgReplyRef {
    pub message_id: i64,
}

#[derive(Clone, Debug, Deserialize)]
pub struct TgMessage {
    pub message_id: i64,
    #[serde(default)]
    pub message_thread_id: Option<i64>,
    #[serde(default)]
    pub from: Option<TgUser>,
    pub chat: TgChat,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub reply_to_message: Option<Box<TgReplyRef>>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct TgCallbackQuery {
    pub id: String,
    pub from: TgUser,
    #[serde(default)]
    pub message: Option<TgMessage>,
    #[serde(default)]
    pub data: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct TgUpdate {
    pub update_id: i64,
    #[serde(default)]
    pub message: Option<TgMessage>,
    #[serde(default)]
    pub callback_query: Option<TgCallbackQuery>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct TgSentMessage {
    pub message_id: i64,
}

#[derive(Clone, Debug, Serialize)]
pub struct InlineButton {
    pub text: String,
    pub callback_data: String,
}

pub struct SendMessageParams<'a> {
    pub chat_id: i64,
    pub message_thread_id: Option<i64>,
    pub text: &'a str,
    pub reply_to_message_id: Option<i64>,
    pub inline_keyboard: Vec<Vec<InlineButton>>,
}

#[derive(Deserialize)]
struct BotApiEnvelope {
    ok: bool,
    #[serde(default)]
    result: Option<Value>,
    #[serde(default)]
    error_code: Option<u16>,
    #[serde(default)]
    description: Option<String>,
}

fn shared_client() -> Result<&'static Client, ApiError> {
    HTTP_CLIENT.as_ref().map_err(|_| ApiError::Transient("Telegram HTTP client initialization failed".to_owned()))
}

fn resolve_base(test_override: Option<&str>) -> String {
    #[cfg(test)]
    if let Some(base) = test_override {
        return base.trim_end_matches('/').to_owned();
    }
    let _ = test_override;
    PRODUCTION_API_BASE.to_owned()
}

fn method_url(base: &str, token: &str, method: &str) -> String {
    format!("{base}/bot{token}/{method}")
}

fn sanitize_transport_err(err: &reqwest::Error) -> ApiError {
    if err.is_timeout() {
        ApiError::Transient("Telegram API request timed out".to_owned())
    } else if err.is_connect() {
        ApiError::Transient("Could not connect to Telegram API".to_owned())
    } else {
        ApiError::Transient("Telegram API transport error".to_owned())
    }
}

fn sanitize_description(raw: Option<&str>, token: &str) -> String {
    let Some(text) = raw else {
        return "Telegram API request failed".to_owned();
    };
    let mut redacted = text.to_owned();
    if !token.is_empty() {
        redacted = redacted.replace(token, "[redacted]");
        let encoded_colon = token.replace(':', "%3A");
        redacted = redacted.replace(&encoded_colon, "[redacted]");
        let encoded_colon_lower = token.replace(':', "%3a");
        redacted = redacted.replace(&encoded_colon_lower, "[redacted]");
        if let Some((_, secret)) = token.split_once(':')
            && secret.len() >= 8
        {
            redacted = redacted.replace(secret, "[redacted]");
        }
    }
    let clean: String = redacted.chars().filter(|c| !c.is_control()).take(200).collect();
    if clean.is_empty() { "Telegram API request failed".to_owned() } else { clean }
}

async fn read_envelope<T: DeserializeOwned>(response: Response, token: &str) -> Result<T, ApiError> {
    let status = response.status();
    let mut stream = response.bytes_stream();
    let mut buf = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| sanitize_transport_err(&e))?;
        if buf.len().saturating_add(chunk.len()) > MAX_API_RESPONSE_BYTES {
            return Err(ApiError::Transient("Telegram API response exceeded size limit".to_owned()));
        }
        buf.extend_from_slice(&chunk);
    }
    let parsed: BotApiEnvelope = serde_json::from_slice(&buf).map_err(|_| {
        if status == StatusCode::UNAUTHORIZED {
            ApiError::Unauthorized("Telegram rejected the bot token".to_owned())
        } else {
            ApiError::Transient(format!("Telegram API returned unreadable response (HTTP {})", status.as_u16()))
        }
    })?;
    if parsed.ok {
        let raw = parsed.result.ok_or_else(|| ApiError::Transient("Telegram API omitted result payload".to_owned()))?;
        serde_json::from_value(raw)
            .map_err(|_| ApiError::Transient("Telegram API returned unexpected result shape".to_owned()))
    } else {
        let code = parsed.error_code.unwrap_or_else(|| status.as_u16());
        let desc = sanitize_description(parsed.description.as_deref(), token);
        if code == 401 || status == StatusCode::UNAUTHORIZED {
            Err(ApiError::Unauthorized(format!("Telegram rejected the bot token: {desc}")))
        } else if (400..500).contains(&code) && code != 429 {
            Err(ApiError::Rejected(format!("Telegram API rejected request ({code}): {desc}")))
        } else {
            Err(ApiError::Transient(format!("Telegram API temporary error ({code}): {desc}")))
        }
    }
}

async fn send_cancellable<T: DeserializeOwned>(
    request: reqwest::RequestBuilder,
    token: &str,
    cancel: &CancellationToken,
) -> Result<T, ApiError> {
    let response = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err(ApiError::Cancelled),
        res = request.send() => res.map_err(|e| sanitize_transport_err(&e))?,
    };
    tokio::select! {
        biased;
        _ = cancel.cancelled() => Err(ApiError::Cancelled),
        res = read_envelope(response, token) => res,
    }
}

pub async fn get_me(token: &str, test_base: Option<&str>) -> Result<BotUser, ApiError> {
    let client = shared_client()?;
    let url = method_url(&resolve_base(test_base), token, "getMe");
    let response =
        client.get(url).timeout(SHORT_REQUEST_TIMEOUT).send().await.map_err(|e| sanitize_transport_err(&e))?;
    read_envelope(response, token).await
}

/// Calls Telegram Bot API 10.5 `setMySettings` to enable private-chat topic mode and/or sidebar.
/// Unspecified settings remain unchanged on Telegram.
pub async fn set_my_settings(
    token: &str,
    has_topics_enabled: Option<bool>,
    has_topic_sidebar: Option<bool>,
    test_base: Option<&str>,
    cancel: &CancellationToken,
) -> Result<(), ApiError> {
    let client = shared_client()?;
    let url = method_url(&resolve_base(test_base), token, "setMySettings");
    let mut body = serde_json::Map::new();
    if let Some(enabled) = has_topics_enabled {
        body.insert("has_topics_enabled".to_owned(), json!(enabled));
    }
    if let Some(sidebar) = has_topic_sidebar {
        body.insert("has_topic_sidebar".to_owned(), json!(sidebar));
    }
    let _: Value =
        send_cancellable(client.post(url).timeout(SHORT_REQUEST_TIMEOUT).json(&Value::Object(body)), token, cancel)
            .await?;
    Ok(())
}

/// Creates a named forum/private topic (`1..=128` chars) via Telegram `createForumTopic`.
pub async fn create_forum_topic(
    token: &str,
    chat_id: i64,
    name: &str,
    test_base: Option<&str>,
    cancel: &CancellationToken,
) -> Result<TgForumTopic, ApiError> {
    let client = shared_client()?;
    let url = method_url(&resolve_base(test_base), token, "createForumTopic");
    let body = json!({
        "chat_id": chat_id,
        "name": name,
    });
    send_cancellable(client.post(url).timeout(SHORT_REQUEST_TIMEOUT).json(&body), token, cancel).await
}

pub async fn get_updates(
    token: &str,
    offset: Option<i64>,
    poll_timeout_secs: u64,
    test_base: Option<&str>,
    cancel: &CancellationToken,
) -> Result<Vec<TgUpdate>, ApiError> {
    let client = shared_client()?;
    let url = method_url(&resolve_base(test_base), token, "getUpdates");
    let mut body = json!({
        "timeout": poll_timeout_secs,
        "limit": 50,
        "allowed_updates": ["message", "callback_query"],
    });
    if let Some(off) = offset {
        body["offset"] = json!(off);
    }
    let request_timeout = Duration::from_secs(poll_timeout_secs.saturating_add(15));
    send_cancellable(client.post(url).timeout(request_timeout).json(&body), token, cancel).await
}

pub async fn send_message(
    token: &str,
    params: SendMessageParams<'_>,
    test_base: Option<&str>,
    cancel: &CancellationToken,
) -> Result<TgSentMessage, ApiError> {
    let client = shared_client()?;
    let url = method_url(&resolve_base(test_base), token, "sendMessage");
    let mut body = json!({
        "chat_id": params.chat_id,
        "text": params.text,
        "link_preview_options": { "is_disabled": true },
    });
    if let Some(mtid) = params.message_thread_id {
        body["message_thread_id"] = json!(mtid);
    }
    if let Some(reply_id) = params.reply_to_message_id {
        body["reply_parameters"] = json!({
            "message_id": reply_id,
            "allow_sending_without_reply": true,
        });
    }
    if !params.inline_keyboard.is_empty() {
        body["reply_markup"] = json!({
            "inline_keyboard": params.inline_keyboard,
        });
    }
    send_cancellable(client.post(url).timeout(SHORT_REQUEST_TIMEOUT).json(&body), token, cancel).await
}

pub async fn answer_callback_query(
    token: &str,
    callback_query_id: &str,
    text: Option<&str>,
    test_base: Option<&str>,
    cancel: &CancellationToken,
) -> Result<(), ApiError> {
    let client = shared_client()?;
    let url = method_url(&resolve_base(test_base), token, "answerCallbackQuery");
    let mut body = json!({ "callback_query_id": callback_query_id });
    if let Some(t) = text {
        body["text"] = json!(t);
    }
    let _: Value = send_cancellable(client.post(url).timeout(SHORT_REQUEST_TIMEOUT).json(&body), token, cancel).await?;
    Ok(())
}

pub async fn edit_message(
    token: &str,
    chat_id: i64,
    message_id: i64,
    text: &str,
    inline_keyboard: Vec<Vec<InlineButton>>,
    test_base: Option<&str>,
    cancel: &CancellationToken,
) -> Result<(), ApiError> {
    let client = shared_client()?;
    let url = method_url(&resolve_base(test_base), token, "editMessageText");
    let body = json!({
        "chat_id": chat_id,
        "message_id": message_id,
        "text": text,
        "link_preview_options": { "is_disabled": true },
        "reply_markup": { "inline_keyboard": inline_keyboard },
    });
    let _: Value = send_cancellable(client.post(url).timeout(SHORT_REQUEST_TIMEOUT).json(&body), token, cancel).await?;
    Ok(())
}

pub async fn clear_inline_keyboard(
    token: &str,
    chat_id: i64,
    message_id: i64,
    test_base: Option<&str>,
    cancel: &CancellationToken,
) -> Result<(), ApiError> {
    let client = shared_client()?;
    let url = method_url(&resolve_base(test_base), token, "editMessageReplyMarkup");
    let body = json!({
        "chat_id": chat_id,
        "message_id": message_id,
        "reply_markup": { "inline_keyboard": [] },
    });
    let _: Value = send_cancellable(client.post(url).timeout(SHORT_REQUEST_TIMEOUT).json(&body), token, cancel).await?;
    Ok(())
}
