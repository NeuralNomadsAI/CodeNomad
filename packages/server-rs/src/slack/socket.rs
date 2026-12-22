//! Outbound Slack Socket Mode WebSocket transport and envelope parser.
//! Uses `tokio-tungstenite` with bounded message/frame limits and clean cancellation.
use std::time::Duration;

use futures_util::SinkExt;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async_with_config,
    tungstenite::{Message as WsMessage, protocol::WebSocketConfig},
};
use tokio_util::sync::CancellationToken;

use super::model::{validate_channel_id, validate_thread_ts, validate_user_id};

const WS_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const WS_WRITE_TIMEOUT: Duration = Duration::from_secs(5);
const WS_CLOSE_TIMEOUT: Duration = Duration::from_secs(5);
const WS_SHUTDOWN_CLOSE_TIMEOUT: Duration = Duration::from_millis(250);
const MAX_WS_MESSAGE_BYTES: usize = 1024 * 1024;
pub(super) const ACTION_PREFIX: &str = "c:";

pub(super) type SlackWs = WebSocketStream<MaybeTlsStream<TcpStream>>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum SocketError {
    Transient(String),
    Cancelled,
}

impl SocketError {
    pub(super) fn summary(&self) -> String {
        match self {
            Self::Transient(msg) => msg.clone(),
            Self::Cancelled => "connection cancelled".to_owned(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum SocketInboundEvent {
    ImMessage {
        team_id: Option<String>,
        channel_id: String,
        user_id: String,
        text: String,
        ts: String,
        thread_ts: Option<String>,
    },
    BlockAction {
        team_id: Option<String>,
        channel_id: String,
        user_id: String,
        message_ts: String,
        thread_ts: Option<String>,
        message_text: Option<String>,
        token: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum SocketFrame {
    Hello,
    Disconnect { reason: Option<String> },
    Event(SocketInboundEvent),
    Ignored,
}

#[derive(Deserialize)]
struct RawEnvelope {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    envelope_id: Option<String>,
    #[serde(default)]
    reason: Option<String>,
    #[serde(default)]
    payload: Option<Value>,
}

fn ws_config() -> WebSocketConfig {
    let mut cfg = WebSocketConfig::default();
    cfg.max_message_size = Some(MAX_WS_MESSAGE_BYTES);
    cfg.max_frame_size = Some(MAX_WS_MESSAGE_BYTES);
    cfg
}

pub(super) async fn connect(ws_url: &str, cancel: &CancellationToken) -> Result<SlackWs, SocketError> {
    let fut = tokio::time::timeout(WS_CONNECT_TIMEOUT, connect_async_with_config(ws_url, Some(ws_config()), false));
    let res = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err(SocketError::Cancelled),
        res = fut => res,
    };
    match res {
        Ok(Ok((ws, _))) => Ok(ws),
        Ok(Err(_)) => Err(SocketError::Transient("Could not connect to Slack Socket Mode WebSocket".to_owned())),
        Err(_) => Err(SocketError::Transient("Slack Socket Mode WebSocket connection timed out".to_owned())),
    }
}

async fn send_bounded(
    ws: &mut SlackWs,
    msg: WsMessage,
    cancel: &CancellationToken,
    err_msg: &'static str,
) -> Result<(), SocketError> {
    let fut = tokio::time::timeout(WS_WRITE_TIMEOUT, ws.send(msg));
    let res = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err(SocketError::Cancelled),
        res = fut => res,
    };
    match res {
        Ok(Ok(())) => Ok(()),
        Ok(Err(_)) | Err(_) => Err(SocketError::Transient(err_msg.to_owned())),
    }
}

pub(super) async fn send_ack(
    ws: &mut SlackWs,
    envelope_id: &str,
    cancel: &CancellationToken,
) -> Result<(), SocketError> {
    let ack = json!({ "envelope_id": envelope_id }).to_string();
    send_bounded(ws, WsMessage::Text(ack.into()), cancel, "Failed to acknowledge Slack Socket Mode envelope").await
}

pub(super) async fn send_ping(ws: &mut SlackWs, cancel: &CancellationToken) -> Result<(), SocketError> {
    send_bounded(ws, WsMessage::Ping(Vec::new().into()), cancel, "Failed to send Slack Socket Mode ping").await
}

pub(super) async fn send_pong(
    ws: &mut SlackWs,
    payload: bytes::Bytes,
    cancel: &CancellationToken,
) -> Result<(), SocketError> {
    send_bounded(ws, WsMessage::Pong(payload), cancel, "Slack Socket Mode connection closed").await
}

pub(super) async fn close_bounded(ws: &mut SlackWs, cancel: &CancellationToken) {
    if cancel.is_cancelled() {
        let _ = tokio::time::timeout(WS_SHUTDOWN_CLOSE_TIMEOUT, ws.close(None)).await;
        return;
    }
    let fut = tokio::time::timeout(WS_CLOSE_TIMEOUT, ws.close(None));
    tokio::select! {
        biased;
        _ = cancel.cancelled() => {}
        _ = fut => {}
    }
}

fn parse_optional_thread_ts(obj: &Value, own_ts: &str) -> Result<Option<String>, ()> {
    match obj.get("thread_ts") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(raw)) => {
            let valid = validate_thread_ts(raw).map_err(|_| ())?;
            Ok((valid != own_ts).then_some(valid))
        }
        Some(_) => Err(()),
    }
}

/// Parses a Socket Mode text frame into `(envelope_id_to_ack, frame)`.
/// Any valid JSON envelope carrying a non-empty `envelope_id` returns `Some(id)` so the
/// caller always acknowledges immediately regardless of payload handling outcome.
pub(super) fn parse_envelope(raw: &str, bot_user_id: Option<&str>) -> Option<(Option<String>, SocketFrame)> {
    let env: RawEnvelope = serde_json::from_str(raw).ok()?;
    let ack_id = env.envelope_id.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
    let frame = match env.kind.as_str() {
        "hello" => SocketFrame::Hello,
        "disconnect" => SocketFrame::Disconnect { reason: env.reason },
        "events_api" => env
            .payload
            .as_ref()
            .and_then(|p| parse_events_api(p, bot_user_id))
            .map(SocketFrame::Event)
            .unwrap_or(SocketFrame::Ignored),
        "interactive" => {
            env.payload.as_ref().and_then(parse_interactive).map(SocketFrame::Event).unwrap_or(SocketFrame::Ignored)
        }
        _ => SocketFrame::Ignored,
    };
    Some((ack_id, frame))
}

fn parse_events_api(payload: &Value, bot_user_id: Option<&str>) -> Option<SocketInboundEvent> {
    let event = payload.get("event")?;
    if event.get("type").and_then(Value::as_str) != Some("message") {
        return None;
    }
    if event.get("channel_type").and_then(Value::as_str) != Some("im") {
        return None;
    }
    // Ignore bot messages and message subtypes (edits, deletes, bot_message, etc.).
    if event.get("bot_id").is_some_and(|v| !v.is_null()) {
        return None;
    }
    if event.get("subtype").is_some_and(|v| !v.is_null()) {
        return None;
    }
    let user_id = validate_user_id(event.get("user").and_then(Value::as_str)?).ok()?;
    if bot_user_id.is_some_and(|bot| bot == user_id) {
        return None;
    }
    let channel_id = validate_channel_id(event.get("channel").and_then(Value::as_str)?).ok()?;
    let ts = validate_thread_ts(event.get("ts").and_then(Value::as_str)?).ok()?;
    let thread_ts = parse_optional_thread_ts(event, &ts).ok()?;
    let text = event.get("text").and_then(Value::as_str)?.to_owned();
    let team_id = payload
        .get("team_id")
        .and_then(Value::as_str)
        .or_else(|| event.get("team").and_then(Value::as_str))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    Some(SocketInboundEvent::ImMessage { team_id, channel_id, user_id, text, ts, thread_ts })
}

fn parse_interactive(payload: &Value) -> Option<SocketInboundEvent> {
    if payload.get("type").and_then(Value::as_str) != Some("block_actions") {
        return None;
    }
    let user_id = validate_user_id(payload.get("user")?.get("id").and_then(Value::as_str)?).ok()?;
    let channel_id = validate_channel_id(payload.get("channel")?.get("id").and_then(Value::as_str)?).ok()?;
    let message = payload.get("message")?;
    let message_ts = validate_thread_ts(message.get("ts").and_then(Value::as_str)?).ok()?;
    let thread_ts = parse_optional_thread_ts(message, &message_ts).ok()?;
    let message_text = message.get("text").and_then(Value::as_str).map(str::to_owned);
    let team_id = payload
        .get("team")
        .and_then(|t| t.get("id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let actions = payload.get("actions").and_then(Value::as_array)?;
    let action = actions
        .iter()
        .find(|a| a.get("action_id").and_then(Value::as_str).is_some_and(|id| id.starts_with(ACTION_PREFIX)))?;
    let action_id = action.get("action_id").and_then(Value::as_str)?;
    let suffix = action_id.strip_prefix(ACTION_PREFIX)?;
    let value = action.get("value").and_then(Value::as_str)?;
    if suffix.is_empty() || value != suffix {
        return None;
    }
    Some(SocketInboundEvent::BlockAction {
        team_id,
        channel_id,
        user_id,
        message_ts,
        thread_ts,
        message_text,
        token: value.to_owned(),
    })
}
