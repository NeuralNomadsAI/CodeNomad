//! Hardened Slack Web API HTTPS client (`https://slack.com/api`).
//! Uses one redirect-free HTTP client, explicit timeouts, bounded JSON responses (<= 1 MiB),
//! clean cancellation, and strict token redaction so `xoxb-` / `xapp-` tokens never leak.
use std::{sync::LazyLock, time::Duration};

use futures_util::StreamExt;
use reqwest::{Client, Response, StatusCode, Url, redirect::Policy};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::model::{
    SLACK_BUTTON_TEXT_LIMIT, SLACK_SECTION_CHAR_LIMIT, sanitize_label, split_section_chunks, truncate_chars,
};

const PRODUCTION_API_BASE: &str = "https://slack.com/api";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const SHORT_REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_API_RESPONSE_BYTES: usize = 1024 * 1024;
const MAX_ACTION_BUTTONS: usize = 25;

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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthTestInfo {
    pub team_id: String,
    pub team_name: Option<String>,
    pub bot_user_id: String,
    pub bot_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PostedMessage {
    pub channel: String,
    pub ts: String,
}

#[derive(Clone, Debug)]
pub struct ActionButton {
    pub label: String,
    pub token: String,
}

pub struct PostMessageParams<'a> {
    pub channel_id: &'a str,
    pub thread_ts: Option<&'a str>,
    pub text: &'a str,
    pub buttons: &'a [ActionButton],
}

#[derive(Deserialize)]
struct SlackEnvelope {
    ok: bool,
    #[serde(default)]
    error: Option<String>,
}

fn shared_client() -> Result<&'static Client, ApiError> {
    HTTP_CLIENT.as_ref().map_err(|_| ApiError::Transient("Slack HTTP client initialization failed".to_owned()))
}

fn resolve_base(test_override: Option<&str>) -> String {
    #[cfg(test)]
    if let Some(base) = test_override {
        return base.trim_end_matches('/').to_owned();
    }
    let _ = test_override;
    PRODUCTION_API_BASE.to_owned()
}

fn method_url(base: &str, method: &str) -> String {
    format!("{base}/{method}")
}

fn sanitize_transport_err(err: &reqwest::Error) -> ApiError {
    if err.is_timeout() {
        ApiError::Transient("Slack API request timed out".to_owned())
    } else if err.is_connect() {
        ApiError::Transient("Could not connect to Slack API".to_owned())
    } else {
        ApiError::Transient("Slack API transport error".to_owned())
    }
}

pub(super) fn sanitize_error_text(raw: Option<&str>, token: &str) -> String {
    let Some(text) = raw else {
        return "Slack API request failed".to_owned();
    };
    let mut redacted = text.to_owned();
    if !token.is_empty() {
        redacted = redacted.replace(token, "[redacted]");
        if let Some((_, suffix)) = token.split_once('-')
            && suffix.len() >= 8
        {
            redacted = redacted.replace(suffix, "[redacted]");
        }
    }
    let clean: String = redacted.chars().filter(|c| !c.is_control()).take(200).collect();
    if clean.is_empty() { "Slack API request failed".to_owned() } else { clean }
}

fn is_auth_error_code(code: &str) -> bool {
    matches!(
        code,
        "invalid_auth"
            | "not_authed"
            | "token_revoked"
            | "token_expired"
            | "account_inactive"
            | "missing_scope"
            | "not_allowed_token_type"
            | "ekm_access_denied"
    )
}

async fn read_json_object(response: Response, token: &str) -> Result<Value, ApiError> {
    let status = response.status();
    let mut stream = response.bytes_stream();
    let mut buf = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| sanitize_transport_err(&e))?;
        if buf.len().saturating_add(chunk.len()) > MAX_API_RESPONSE_BYTES {
            return Err(ApiError::Transient("Slack API response exceeded size limit".to_owned()));
        }
        buf.extend_from_slice(&chunk);
    }
    let value: Value = serde_json::from_slice(&buf).map_err(|_| {
        if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
            ApiError::Unauthorized("Slack rejected the token".to_owned())
        } else if status == StatusCode::TOO_MANY_REQUESTS {
            ApiError::Transient("Slack API rate limited the request".to_owned())
        } else {
            ApiError::Transient(format!("Slack API returned unreadable response (HTTP {})", status.as_u16()))
        }
    })?;
    let env: SlackEnvelope = serde_json::from_value(value.clone())
        .map_err(|_| ApiError::Transient("Slack API returned unexpected envelope shape".to_owned()))?;
    if env.ok {
        Ok(value)
    } else {
        let code = env.error.as_deref().unwrap_or("unknown_error");
        let clean = sanitize_error_text(Some(code), token);
        if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN || is_auth_error_code(code) {
            Err(ApiError::Unauthorized(format!("Slack rejected the token: {clean}")))
        } else if status == StatusCode::TOO_MANY_REQUESTS || code == "ratelimited" {
            Err(ApiError::Transient(format!("Slack API rate limited ({clean})")))
        } else if status.is_server_error() || matches!(code, "internal_error" | "fatal_error" | "service_unavailable") {
            Err(ApiError::Transient(format!("Slack API temporary error ({clean})")))
        } else {
            Err(ApiError::Rejected(format!("Slack API rejected request: {clean}")))
        }
    }
}

async fn post_cancellable(
    method: &str,
    token: &str,
    body: Option<&Value>,
    test_base: Option<&str>,
    cancel: &CancellationToken,
) -> Result<Value, ApiError> {
    let client = shared_client()?;
    let url = method_url(&resolve_base(test_base), method);
    let mut req = client.post(url).timeout(SHORT_REQUEST_TIMEOUT).bearer_auth(token);
    if let Some(payload) = body {
        req = req.json(payload);
    }
    let response = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err(ApiError::Cancelled),
        res = req.send() => res.map_err(|e| sanitize_transport_err(&e))?,
    };
    tokio::select! {
        biased;
        _ = cancel.cancelled() => Err(ApiError::Cancelled),
        res = read_json_object(response, token) => res,
    }
}

/// Verifies a Slack bot token (`xoxb-...`) via `POST /api/auth.test`.
pub async fn auth_test(
    bot_token: &str,
    test_base: Option<&str>,
    cancel: &CancellationToken,
) -> Result<AuthTestInfo, ApiError> {
    let raw = post_cancellable("auth.test", bot_token, None, test_base, cancel).await?;
    let team_id = raw
        .get("team_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ApiError::Transient("Slack auth.test omitted team_id".to_owned()))?
        .to_owned();
    let bot_user_id = raw
        .get("user_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ApiError::Transient("Slack auth.test omitted user_id".to_owned()))?
        .to_owned();
    let team_name = raw.get("team").and_then(Value::as_str).and_then(sanitize_label);
    let bot_id = raw.get("bot_id").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
    Ok(AuthTestInfo { team_id, team_name, bot_user_id, bot_id })
}

fn validate_socket_url(raw: &str, test_base: Option<&str>) -> Result<String, ApiError> {
    let trimmed = raw.trim();
    let url =
        Url::parse(trimmed).map_err(|_| ApiError::Transient("Slack returned an invalid Socket Mode URL".into()))?;
    if url.host_str().is_none() {
        return Err(ApiError::Transient("Slack Socket Mode URL omitted host".into()));
    }
    #[cfg(test)]
    if test_base.is_some()
        && url.scheme() == "ws"
        && matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"))
    {
        return Ok(trimmed.to_owned());
    }
    let _ = test_base;
    if url.scheme() != "wss" {
        return Err(ApiError::Transient("Slack Socket Mode URL must use wss://".into()));
    }
    Ok(trimmed.to_owned())
}

/// Calls `POST /api/apps.connections.open` with the Socket Mode app-level token (`xapp-...`)
/// and returns a validated WebSocket URL.
pub async fn open_socket_connection(
    app_token: &str,
    test_base: Option<&str>,
    cancel: &CancellationToken,
) -> Result<String, ApiError> {
    let raw = post_cancellable("apps.connections.open", app_token, None, test_base, cancel).await?;
    let ws_url = raw
        .get("url")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| ApiError::Transient("Slack apps.connections.open omitted url".to_owned()))?;
    validate_socket_url(ws_url, test_base)
}

fn build_choice_blocks(text: &str, buttons: &[ActionButton]) -> Vec<Value> {
    let mut blocks = Vec::new();
    for chunk in split_section_chunks(text, SLACK_SECTION_CHAR_LIMIT) {
        blocks.push(json!({
            "type": "section",
            "text": {
                "type": "plain_text",
                "text": chunk,
                "emoji": true
            }
        }));
    }
    let elements: Vec<Value> = buttons
        .iter()
        .take(MAX_ACTION_BUTTONS)
        .map(|btn| {
            json!({
                "type": "button",
                "action_id": format!("c:{}", btn.token),
                "value": btn.token,
                "text": {
                    "type": "plain_text",
                    "text": truncate_chars(&btn.label, SLACK_BUTTON_TEXT_LIMIT),
                    "emoji": true
                }
            })
        })
        .collect();
    if !elements.is_empty() {
        blocks.push(json!({
            "type": "actions",
            "elements": elements
        }));
    }
    blocks
}

/// Posts a message (optionally inside `thread_ts` and/or with Block Kit choice buttons)
/// via `POST /api/chat.postMessage`.
pub async fn post_message(
    bot_token: &str,
    params: PostMessageParams<'_>,
    test_base: Option<&str>,
    cancel: &CancellationToken,
) -> Result<PostedMessage, ApiError> {
    let mut body = json!({
        "channel": params.channel_id,
        "text": params.text,
        "unfurl_links": false,
        "unfurl_media": false,
    });
    if let Some(ts) = params.thread_ts {
        body["thread_ts"] = json!(ts);
    }
    if !params.buttons.is_empty() {
        body["blocks"] = Value::Array(build_choice_blocks(params.text, params.buttons));
    }
    let raw = post_cancellable("chat.postMessage", bot_token, Some(&body), test_base, cancel).await?;
    let ts = raw
        .get("ts")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ApiError::Transient("Slack chat.postMessage omitted ts".to_owned()))?
        .to_owned();
    let channel = raw
        .get("channel")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(params.channel_id)
        .to_owned();
    Ok(PostedMessage { channel, ts })
}

/// Updates an existing Slack message via `POST /api/chat.update` with the given buttons, or none.
pub async fn update_message(
    bot_token: &str,
    channel_id: &str,
    ts: &str,
    text: &str,
    buttons: &[ActionButton],
    test_base: Option<&str>,
    cancel: &CancellationToken,
) -> Result<(), ApiError> {
    let body = json!({
        "channel": channel_id,
        "ts": ts,
        "text": text,
        "blocks": if buttons.is_empty() { Vec::new() } else { build_choice_blocks(text, buttons) },
    });
    let _ = post_cancellable("chat.update", bot_token, Some(&body), test_base, cancel).await?;
    Ok(())
}
