//! Hardened Discord REST API v10 HTTPS client (`https://discord.com/api/v10`).
//! Reuses one redirect-free HTTP client, enforces bounded JSON responses, explicit timeouts,
//! clean cancellation, and strict error sanitization so bot/interaction tokens never leak.
use std::{sync::LazyLock, time::Duration};

use futures_util::StreamExt;
use reqwest::{
    Client, Response, StatusCode,
    header::{AUTHORIZATION, USER_AGENT},
    redirect::Policy,
};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::model::{
    DISCORD_BUTTON_LABEL_LIMIT, DISCORD_BUTTONS_PER_ROW, DISCORD_MAX_BUTTON_ROWS, truncate_chars, validate_snowflake,
};

const PRODUCTION_API_BASE: &str = "https://discord.com/api/v10";
const BOT_USER_AGENT: &str = "DiscordBot (https://codenomad.dev, 1.0)";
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
pub struct DiscordBotUser {
    pub id: String,
    pub username: String,
    #[serde(default)]
    pub bot: Option<bool>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct GatewayBotInfo {
    pub url: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct DiscordUser {
    pub id: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub bot: bool,
}

#[derive(Clone, Debug, Deserialize)]
pub struct DiscordMessageRef {
    #[serde(default)]
    pub message_id: Option<String>,
    #[serde(default)]
    pub channel_id: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct DiscordMessage {
    pub id: String,
    pub channel_id: String,
    #[serde(default)]
    pub guild_id: Option<String>,
    pub author: DiscordUser,
    #[serde(default)]
    pub webhook_id: Option<String>,
    #[serde(default)]
    pub content: String,
    #[serde(default)]
    pub message_reference: Option<DiscordMessageRef>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct DiscordInteractionMember {
    #[serde(default)]
    pub user: Option<DiscordUser>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct DiscordInteractionData {
    #[serde(default)]
    pub custom_id: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct DiscordInteractionMessage {
    pub id: String,
    pub channel_id: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct DiscordInteraction {
    pub id: String,
    pub token: String,
    #[serde(rename = "type")]
    pub kind: u8,
    #[serde(default)]
    pub application_id: Option<String>,
    #[serde(default)]
    pub channel_id: Option<String>,
    #[serde(default)]
    pub user: Option<DiscordUser>,
    #[serde(default)]
    pub member: Option<DiscordInteractionMember>,
    #[serde(default)]
    pub message: Option<DiscordInteractionMessage>,
    #[serde(default)]
    pub data: Option<DiscordInteractionData>,
}

impl DiscordInteraction {
    pub fn actor(&self) -> Option<&DiscordUser> {
        self.user.as_ref().or_else(|| self.member.as_ref().and_then(|m| m.user.as_ref()))
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct SentDiscordMessage {
    pub id: String,
}

#[derive(Clone, Debug)]
pub struct ActionButton {
    pub label: String,
    pub custom_id: String,
}

pub struct SendMessageParams<'a> {
    pub channel_id: &'a str,
    pub content: &'a str,
    pub reply_to_message_id: Option<&'a str>,
    pub buttons: &'a [ActionButton],
}

pub enum InteractionResponse {
    /// Type 6: acknowledges a component interaction without modifying the message immediately.
    DeferredUpdateMessage,
    /// Type 7: acknowledges and clears action buttons in one call.
    UpdateClearComponents,
    /// Type 4 + ephemeral flag (64): short private notice to the interacting user.
    EphemeralMessage(String),
}

#[derive(Deserialize)]
struct DiscordErrorBody {
    #[serde(default)]
    code: Option<u64>,
    #[serde(default)]
    message: Option<String>,
}

fn shared_client() -> Result<&'static Client, ApiError> {
    HTTP_CLIENT.as_ref().map_err(|_| ApiError::Transient("Discord HTTP client initialization failed".to_owned()))
}

fn resolve_base(test_override: Option<&str>) -> String {
    #[cfg(test)]
    if let Some(base) = test_override {
        return base.trim_end_matches('/').to_owned();
    }
    let _ = test_override;
    PRODUCTION_API_BASE.to_owned()
}

pub(super) fn validate_gateway_url(raw: &str) -> Result<String, ApiError> {
    let parsed = url::Url::parse(raw.trim())
        .map_err(|_| ApiError::Transient("Discord returned an invalid gateway URL".to_owned()))?;
    match parsed.scheme() {
        "wss" => Ok(raw.trim().to_owned()),
        #[cfg(test)]
        "ws" if matches!(parsed.host_str(), Some("127.0.0.1" | "localhost" | "::1")) => Ok(raw.trim().to_owned()),
        _ => Err(ApiError::Transient("Discord gateway URL must use wss://".to_owned())),
    }
}

fn validate_path_token(raw: &str, err: &'static str) -> Result<(), ApiError> {
    if raw.is_empty()
        || raw.len() > 512
        || !raw.bytes().all(|b| b.is_ascii_graphic() && !matches!(b, b'/' | b'\\' | b'?' | b'#' | b'%'))
    {
        return Err(ApiError::Rejected(err.to_owned()));
    }
    Ok(())
}

fn sanitize_transport_err(err: &reqwest::Error) -> ApiError {
    if err.is_timeout() {
        ApiError::Transient("Discord API request timed out".to_owned())
    } else if err.is_connect() {
        ApiError::Transient("Could not connect to Discord API".to_owned())
    } else {
        ApiError::Transient("Discord API transport error".to_owned())
    }
}

pub(super) fn sanitize_description(raw: Option<&str>, secrets: &[&str]) -> String {
    let Some(text) = raw else {
        return "Discord API request failed".to_owned();
    };
    let mut redacted = text.to_owned();
    for secret in secrets {
        if !secret.is_empty() {
            redacted = redacted.replace(secret, "[redacted]");
            for segment in secret.split('.') {
                if segment.len() >= 8 {
                    redacted = redacted.replace(segment, "[redacted]");
                }
            }
        }
    }
    let clean: String = redacted.chars().filter(|c| !c.is_control()).take(200).collect();
    if clean.is_empty() { "Discord API request failed".to_owned() } else { clean }
}

async fn read_bounded(response: Response) -> Result<(StatusCode, Vec<u8>), ApiError> {
    let status = response.status();
    let mut stream = response.bytes_stream();
    let mut buf = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| sanitize_transport_err(&e))?;
        if buf.len().saturating_add(chunk.len()) > MAX_API_RESPONSE_BYTES {
            return Err(ApiError::Transient("Discord API response exceeded size limit".to_owned()));
        }
        buf.extend_from_slice(&chunk);
    }
    Ok((status, buf))
}

fn map_error_response(status: StatusCode, buf: &[u8], secrets: &[&str]) -> ApiError {
    let parsed: Option<DiscordErrorBody> = serde_json::from_slice(buf).ok();
    let desc = sanitize_description(parsed.as_ref().and_then(|p| p.message.as_deref()), secrets);
    let code = status.as_u16();
    if status == StatusCode::UNAUTHORIZED {
        ApiError::Unauthorized(format!("Discord rejected the bot token: {desc}"))
    } else if status.is_client_error() && status != StatusCode::TOO_MANY_REQUESTS {
        let suffix = parsed.and_then(|p| p.code).map(|c| format!(" [code {c}]")).unwrap_or_default();
        ApiError::Rejected(format!("Discord API rejected request ({code}{suffix}): {desc}"))
    } else {
        ApiError::Transient(format!("Discord API temporary error ({code}): {desc}"))
    }
}

async fn send_json<T: DeserializeOwned>(
    request: reqwest::RequestBuilder,
    secrets: &[&str],
    cancel: &CancellationToken,
) -> Result<T, ApiError> {
    let response = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err(ApiError::Cancelled),
        res = request.send() => res.map_err(|e| sanitize_transport_err(&e))?,
    };
    let (status, buf) = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err(ApiError::Cancelled),
        res = read_bounded(response) => res?,
    };
    if !status.is_success() {
        return Err(map_error_response(status, &buf, secrets));
    }
    serde_json::from_slice(&buf)
        .map_err(|_| ApiError::Transient("Discord API returned unexpected JSON shape".to_owned()))
}

async fn send_no_content(
    request: reqwest::RequestBuilder,
    secrets: &[&str],
    cancel: &CancellationToken,
) -> Result<(), ApiError> {
    let response = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err(ApiError::Cancelled),
        res = request.send() => res.map_err(|e| sanitize_transport_err(&e))?,
    };
    let (status, buf) = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err(ApiError::Cancelled),
        res = read_bounded(response) => res?,
    };
    if !status.is_success() {
        return Err(map_error_response(status, &buf, secrets));
    }
    Ok(())
}

fn with_bot_headers(builder: reqwest::RequestBuilder, token: &str) -> reqwest::RequestBuilder {
    builder.header(AUTHORIZATION, format!("Bot {token}")).header(USER_AGENT, BOT_USER_AGENT)
}

pub async fn get_current_user(
    token: &str,
    test_base: Option<&str>,
    cancel: &CancellationToken,
) -> Result<DiscordBotUser, ApiError> {
    let client = shared_client()?;
    let url = format!("{}/users/@me", resolve_base(test_base));
    let user: DiscordBotUser =
        send_json(with_bot_headers(client.get(url).timeout(SHORT_REQUEST_TIMEOUT), token), &[token], cancel).await?;
    validate_snowflake(&user.id, "Discord returned an invalid bot user ID")
        .map_err(|m| ApiError::Transient(m.to_owned()))?;
    if user.bot == Some(false) {
        return Err(ApiError::Rejected("Discord token must belong to a bot application".to_owned()));
    }
    Ok(user)
}

pub async fn get_gateway_bot(
    token: &str,
    test_base: Option<&str>,
    cancel: &CancellationToken,
) -> Result<GatewayBotInfo, ApiError> {
    let client = shared_client()?;
    let url = format!("{}/gateway/bot", resolve_base(test_base));
    let mut info: GatewayBotInfo =
        send_json(with_bot_headers(client.get(url).timeout(SHORT_REQUEST_TIMEOUT), token), &[token], cancel).await?;
    info.url = validate_gateway_url(&info.url)?;
    Ok(info)
}

fn button_rows(buttons: &[ActionButton]) -> Value {
    let rows = buttons.chunks(DISCORD_BUTTONS_PER_ROW).take(DISCORD_MAX_BUTTON_ROWS).map(|chunk| {
        let components: Vec<Value> = chunk
            .iter()
            .map(|btn| {
                json!({
                    "type": 2,
                    "style": 2,
                    "label": truncate_chars(&btn.label, DISCORD_BUTTON_LABEL_LIMIT),
                    "custom_id": btn.custom_id,
                })
            })
            .collect();
        json!({ "type": 1, "components": components })
    });
    rows.collect()
}

pub async fn send_message(
    token: &str,
    params: SendMessageParams<'_>,
    test_base: Option<&str>,
    cancel: &CancellationToken,
) -> Result<SentDiscordMessage, ApiError> {
    let channel_id =
        validate_snowflake(params.channel_id, "Invalid Discord channelId").map_err(|m| ApiError::Rejected(m.into()))?;
    let client = shared_client()?;
    let url = format!("{}/channels/{channel_id}/messages", resolve_base(test_base));
    let mut body = json!({
        "content": params.content,
        "allowed_mentions": { "parse": [] },
    });
    if let Some(reply_id) = params.reply_to_message_id {
        body["message_reference"] = json!({
            "message_id": reply_id,
            "fail_if_not_exists": false,
        });
    }
    if !params.buttons.is_empty() {
        body["components"] = button_rows(params.buttons);
    }
    let sent: SentDiscordMessage = send_json(
        with_bot_headers(client.post(url).timeout(SHORT_REQUEST_TIMEOUT).json(&body), token),
        &[token],
        cancel,
    )
    .await?;
    validate_snowflake(&sent.id, "Discord returned an invalid message ID")
        .map_err(|m| ApiError::Transient(m.to_owned()))?;
    Ok(sent)
}

pub async fn respond_interaction(
    interaction_id: &str,
    interaction_token: &str,
    response: InteractionResponse,
    test_base: Option<&str>,
    cancel: &CancellationToken,
) -> Result<(), ApiError> {
    let id = validate_snowflake(interaction_id, "Invalid Discord interaction ID")
        .map_err(|m| ApiError::Rejected(m.into()))?;
    validate_path_token(interaction_token, "Invalid Discord interaction token")?;
    let client = shared_client()?;
    let url = format!("{}/interactions/{id}/{interaction_token}/callback", resolve_base(test_base));
    let body = match response {
        InteractionResponse::DeferredUpdateMessage => json!({ "type": 6 }),
        InteractionResponse::UpdateClearComponents => json!({ "type": 7, "data": { "components": [] } }),
        InteractionResponse::EphemeralMessage(content) => {
            json!({ "type": 4, "data": { "content": content, "flags": 64 } })
        }
    };
    send_no_content(
        client.post(url).header(USER_AGENT, BOT_USER_AGENT).timeout(SHORT_REQUEST_TIMEOUT).json(&body),
        &[interaction_token],
        cancel,
    )
    .await
}

pub async fn clear_message_components(
    token: &str,
    channel_id: &str,
    message_id: &str,
    test_base: Option<&str>,
    cancel: &CancellationToken,
) -> Result<(), ApiError> {
    patch_message(token, channel_id, message_id, json!({ "components": [] }), test_base, cancel).await
}

pub async fn edit_message(
    token: &str,
    channel_id: &str,
    message_id: &str,
    content: &str,
    buttons: &[ActionButton],
    test_base: Option<&str>,
    cancel: &CancellationToken,
) -> Result<(), ApiError> {
    let body = json!({
        "content": content,
        "components": button_rows(buttons),
        "allowed_mentions": { "parse": [] },
    });
    patch_message(token, channel_id, message_id, body, test_base, cancel).await
}

async fn patch_message(
    token: &str,
    channel_id: &str,
    message_id: &str,
    body: Value,
    test_base: Option<&str>,
    cancel: &CancellationToken,
) -> Result<(), ApiError> {
    let cid = validate_snowflake(channel_id, "Invalid Discord channelId").map_err(|m| ApiError::Rejected(m.into()))?;
    let mid = validate_snowflake(message_id, "Invalid Discord messageId").map_err(|m| ApiError::Rejected(m.into()))?;
    let client = shared_client()?;
    let url = format!("{}/channels/{cid}/messages/{mid}", resolve_base(test_base));
    send_no_content(
        with_bot_headers(client.patch(url).timeout(SHORT_REQUEST_TIMEOUT).json(&body), token),
        &[token],
        cancel,
    )
    .await
}

pub async fn send_interaction_followup(
    application_id: &str,
    interaction_token: &str,
    content: &str,
    test_base: Option<&str>,
    cancel: &CancellationToken,
) -> Result<(), ApiError> {
    let app_id = validate_snowflake(application_id, "Invalid Discord application ID")
        .map_err(|m| ApiError::Rejected(m.into()))?;
    validate_path_token(interaction_token, "Invalid Discord interaction token")?;
    let client = shared_client()?;
    let url = format!("{}/webhooks/{app_id}/{interaction_token}", resolve_base(test_base));
    let body = json!({ "content": content, "flags": 64 });
    send_no_content(
        client.post(url).header(USER_AGENT, BOT_USER_AGENT).timeout(SHORT_REQUEST_TIMEOUT).json(&body),
        &[interaction_token],
        cancel,
    )
    .await
}
