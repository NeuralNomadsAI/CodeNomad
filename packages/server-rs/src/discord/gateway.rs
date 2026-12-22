//! Outbound Discord Gateway v10 WebSocket client (`tokio-tungstenite`).
//! Implements Hello/Heartbeat/ACK watchdog, Identify/Resume, Reconnect (op 7), Invalid Session
//! (op 9), sequence tracking, and fatal close-code classification without leaking credentials.
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::time::Instant;
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async_with_config,
    tungstenite::{
        Message as WsMessage,
        client::IntoClientRequest,
        protocol::{CloseFrame, WebSocketConfig, frame::coding::CloseCode},
    },
};
use tokio_util::sync::CancellationToken;
use url::Url;

use super::api::{DiscordInteraction, DiscordMessage, sanitize_description, validate_gateway_url};

/// Non-privileged intents: `GUILD_MESSAGES (1 << 9) | DIRECT_MESSAGES (1 << 12)`.
pub(super) const GATEWAY_INTENTS: u32 = (1 << 9) | (1 << 12);

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const HELLO_TIMEOUT: Duration = Duration::from_secs(15);
const SEND_TIMEOUT: Duration = Duration::from_secs(10);
const CLOSE_TIMEOUT: Duration = Duration::from_millis(150);
const MAX_WS_MESSAGE_BYTES: usize = 4 * 1024 * 1024;
const MIN_HEARTBEAT_INTERVAL_MS: u64 = if cfg!(test) { 20 } else { 1_000 };
const MAX_HEARTBEAT_INTERVAL_MS: u64 = 120_000;

type GatewayWs = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

#[derive(Clone, Debug)]
pub(super) struct ResumeState {
    pub(super) session_id: String,
    pub(super) resume_gateway_url: String,
    pub(super) seq: Option<u64>,
    pub(super) application_id: Option<String>,
}

pub(super) enum GatewayEvent {
    Ready { application_id: Option<String> },
    Resumed,
    HeartbeatAck,
    MessageCreate(DiscordMessage),
    InteractionCreate(DiscordInteraction),
}

pub(super) enum GatewayExit {
    Cancelled,
    Reconnect { resumable: bool, reason: Option<String> },
    Unauthorized(String),
    Fatal(String),
}

#[derive(Deserialize)]
struct GatewayPayload {
    op: u8,
    #[serde(default)]
    d: Value,
    #[serde(default)]
    s: Option<u64>,
    #[serde(default)]
    t: Option<String>,
}

#[derive(Deserialize)]
struct HelloData {
    heartbeat_interval: u64,
}

#[derive(Deserialize)]
struct ReadyApplication {
    id: String,
}

#[derive(Deserialize)]
struct ReadyData {
    session_id: String,
    #[serde(default)]
    resume_gateway_url: Option<String>,
    #[serde(default)]
    application: Option<ReadyApplication>,
}

fn ws_config() -> WebSocketConfig {
    let mut cfg = WebSocketConfig::default();
    cfg.max_message_size = Some(MAX_WS_MESSAGE_BYTES);
    cfg.max_frame_size = Some(MAX_WS_MESSAGE_BYTES);
    cfg
}

pub(super) fn gateway_ws_url(base: &str) -> Result<String, String> {
    let valid = validate_gateway_url(base).map_err(|e| e.summary())?;
    let mut url = Url::parse(&valid).map_err(|_| "Invalid Discord gateway URL".to_owned())?;
    let has_v = url.query_pairs().any(|(k, _)| k == "v");
    let has_enc = url.query_pairs().any(|(k, _)| k == "encoding");
    if !has_v {
        url.query_pairs_mut().append_pair("v", "10");
    }
    if !has_enc {
        url.query_pairs_mut().append_pair("encoding", "json");
    }
    Ok(url.into())
}

fn jitter_delay(interval_ms: u64) -> Duration {
    let mut byte = [0u8; 1];
    let frac = if getrandom::fill(&mut byte).is_ok() {
        // Uniform in [0.15, 0.85] so initial heartbeat fires well inside the first interval.
        0.15 + (byte[0] as f64 / 255.0) * 0.70
    } else {
        0.5
    };
    let ms = ((interval_ms as f64) * frac).round().max(10.0) as u64;
    Duration::from_millis(ms)
}

async fn send_payload(ws: &mut GatewayWs, payload: Value, cancel: &CancellationToken) -> Result<(), GatewayExit> {
    let text = serde_json::to_string(&payload).map_err(|_| GatewayExit::Reconnect {
        resumable: true,
        reason: Some("Failed to encode gateway frame".into()),
    })?;
    tokio::select! {
        biased;
        _ = cancel.cancelled() => Err(GatewayExit::Cancelled),
        res = tokio::time::timeout(SEND_TIMEOUT, ws.send(WsMessage::Text(text.into()))) => match res {
            Ok(Ok(())) => Ok(()),
            Ok(Err(_)) => Err(GatewayExit::Reconnect {
                resumable: true,
                reason: Some("Discord gateway write failed".to_owned()),
            }),
            Err(_) => Err(GatewayExit::Reconnect {
                resumable: true,
                reason: Some("Discord gateway write timed out".to_owned()),
            }),
        },
    }
}

async fn close_quietly(ws: &mut GatewayWs, code: CloseCode, reason: &'static str) {
    let frame = CloseFrame { code, reason: reason.into() };
    let _ = tokio::time::timeout(CLOSE_TIMEOUT, ws.close(Some(frame))).await;
}

fn classify_close_code(code: u16, reason: Option<&str>, token: &str) -> GatewayExit {
    let desc = sanitize_description(reason.filter(|r| !r.is_empty()), &[token]);
    match code {
        4004 => GatewayExit::Unauthorized(format!("Discord gateway authentication failed (4004): {desc}")),
        4010 => GatewayExit::Fatal(format!("Discord gateway invalid shard (4010): {desc}")),
        4011 => GatewayExit::Fatal(format!("Discord gateway requires sharding (4011): {desc}")),
        4012 => GatewayExit::Fatal(format!("Discord gateway invalid API version (4012): {desc}")),
        4013 => GatewayExit::Fatal(format!("Discord gateway invalid intents (4013): {desc}")),
        4014 => GatewayExit::Fatal(format!("Discord gateway disallowed intents (4014): {desc}")),
        4003 | 4007 | 4009 | 1000 | 1001 => GatewayExit::Reconnect {
            resumable: false,
            reason: Some(format!("Discord gateway closed ({code}): {desc}")),
        },
        other => GatewayExit::Reconnect {
            resumable: true,
            reason: Some(format!("Discord gateway disconnected ({other}): {desc}")),
        },
    }
}

/// Runs one Discord Gateway WebSocket session until cancelled, disconnected, or fatal error.
/// Updates `resume_state` in place so the caller can attempt `Resume (op 6)` on transient drops.
pub(super) async fn run_session<F>(
    gateway_url: &str,
    token: &str,
    resume_state: &mut Option<ResumeState>,
    cancel: &CancellationToken,
    mut on_event: F,
) -> GatewayExit
where
    F: FnMut(GatewayEvent),
{
    let ws_url = match gateway_ws_url(gateway_url) {
        Ok(u) => u,
        Err(reason) => return GatewayExit::Reconnect { resumable: false, reason: Some(reason) },
    };
    let request = match ws_url.into_client_request() {
        Ok(r) => r,
        Err(_) => {
            return GatewayExit::Reconnect {
                resumable: false,
                reason: Some("Invalid Discord gateway request".to_owned()),
            };
        }
    };

    let (mut ws, _) = tokio::select! {
        biased;
        _ = cancel.cancelled() => return GatewayExit::Cancelled,
        res = tokio::time::timeout(CONNECT_TIMEOUT, connect_async_with_config(request, Some(ws_config()), false)) => {
            match res {
                Ok(Ok(pair)) => pair,
                Ok(Err(_)) => {
                    return GatewayExit::Reconnect {
                        resumable: false,
                        reason: Some("Could not connect to Discord gateway".to_owned()),
                    };
                }
                Err(_) => {
                    return GatewayExit::Reconnect {
                        resumable: false,
                        reason: Some("Discord gateway connection timed out".to_owned()),
                    };
                }
            }
        }
    };

    let mut seq = resume_state.as_ref().and_then(|r| r.seq);
    let mut heartbeat_interval: Option<Duration> = None;
    let mut next_heartbeat: Option<Instant> = None;
    let hello_deadline = Instant::now() + HELLO_TIMEOUT;
    let mut awaiting_ack = false;
    let mut identified = false;

    loop {
        let sleep_fut = async {
            match next_heartbeat {
                Some(deadline) => tokio::time::sleep_until(deadline).await,
                None if heartbeat_interval.is_none() => tokio::time::sleep_until(hello_deadline).await,
                None => std::future::pending::<()>().await,
            }
        };

        tokio::select! {
            biased;
            _ = cancel.cancelled() => {
                close_quietly(&mut ws, CloseCode::Normal, "shutdown").await;
                return GatewayExit::Cancelled;
            }
            _ = sleep_fut => {
                if heartbeat_interval.is_none() {
                    close_quietly(&mut ws, CloseCode::Library(4000), "hello timeout").await;
                    return GatewayExit::Reconnect {
                        resumable: false,
                        reason: Some("Discord gateway Hello timed out".to_owned()),
                    };
                }
                if awaiting_ack {
                    close_quietly(&mut ws, CloseCode::Library(4000), "heartbeat ack timeout").await;
                    return GatewayExit::Reconnect {
                        resumable: resume_state.is_some(),
                        reason: Some("Discord gateway heartbeat ACK timed out".to_owned()),
                    };
                }
                if let Err(exit) = send_payload(&mut ws, json!({ "op": 1, "d": seq }), cancel).await {
                    return exit;
                }
                awaiting_ack = true;
                if let Some(interval) = heartbeat_interval {
                    next_heartbeat = Some(Instant::now() + interval);
                }
            }
            frame = ws.next() => {
                let msg = match frame {
                    Some(Ok(m)) => m,
                    Some(Err(_)) => {
                        return GatewayExit::Reconnect {
                            resumable: resume_state.is_some(),
                            reason: Some("Discord gateway transport error".to_owned()),
                        };
                    }
                    None => {
                        return GatewayExit::Reconnect {
                            resumable: resume_state.is_some(),
                            reason: Some("Discord gateway closed unexpectedly".to_owned()),
                        };
                    }
                };
                match msg {
                    WsMessage::Text(text) => {
                        let Ok(payload) = serde_json::from_str::<GatewayPayload>(&text) else {
                            continue;
                        };
                        if let Some(s) = payload.s {
                            seq = Some(s);
                            if let Some(rs) = resume_state.as_mut() {
                                rs.seq = Some(s);
                            }
                        }
                        match payload.op {
                            // Hello (op 10): schedule jittered heartbeat and send Identify or Resume.
                            10 => {
                                let Ok(hello) = serde_json::from_value::<HelloData>(payload.d) else {
                                    close_quietly(&mut ws, CloseCode::Protocol, "invalid hello").await;
                                    return GatewayExit::Reconnect {
                                        resumable: false,
                                        reason: Some("Discord gateway sent malformed Hello".to_owned()),
                                    };
                                };
                                let clamped = hello
                                    .heartbeat_interval
                                    .clamp(MIN_HEARTBEAT_INTERVAL_MS, MAX_HEARTBEAT_INTERVAL_MS);
                                heartbeat_interval = Some(Duration::from_millis(clamped));
                                next_heartbeat = Some(Instant::now() + jitter_delay(clamped));
                                awaiting_ack = false;
                                if !identified {
                                    identified = true;
                                    let auth_frame = if let Some(rs) = resume_state.as_ref() {
                                        json!({
                                            "op": 6,
                                            "d": {
                                                "token": token,
                                                "session_id": rs.session_id,
                                                "seq": rs.seq,
                                            }
                                        })
                                    } else {
                                        json!({
                                            "op": 2,
                                            "d": {
                                                "token": token,
                                                "intents": GATEWAY_INTENTS,
                                                "properties": {
                                                    "os": std::env::consts::OS,
                                                    "browser": "CodeNomad",
                                                    "device": "CodeNomad",
                                                }
                                            }
                                        })
                                    };
                                    if let Err(exit) = send_payload(&mut ws, auth_frame, cancel).await {
                                        return exit;
                                    }
                                }
                            }
                            // Server-requested Heartbeat (op 1): reply immediately.
                            1 => {
                                if let Err(exit) = send_payload(&mut ws, json!({ "op": 1, "d": seq }), cancel).await {
                                    return exit;
                                }
                            }
                            // Heartbeat ACK (op 11).
                            11 => {
                                awaiting_ack = false;
                                on_event(GatewayEvent::HeartbeatAck);
                            }
                            // Reconnect (op 7).
                            7 => {
                                close_quietly(&mut ws, CloseCode::Library(4000), "reconnect requested").await;
                                return GatewayExit::Reconnect { resumable: resume_state.is_some(), reason: None };
                            }
                            // Invalid Session (op 9).
                            9 => {
                                let resumable = payload.d.as_bool().unwrap_or(false) && resume_state.is_some();
                                if !resumable {
                                    *resume_state = None;
                                }
                                let close_code = if resumable { CloseCode::Library(4000) } else { CloseCode::Normal };
                                close_quietly(&mut ws, close_code, "invalid session").await;
                                return GatewayExit::Reconnect {
                                    resumable,
                                    reason: Some("Discord gateway invalidated session".to_owned()),
                                };
                            }
                            // Dispatch (op 0).
                            0 => {
                                match payload.t.as_deref() {
                                    Some("READY") => {
                                        if let Ok(ready) = serde_json::from_value::<ReadyData>(payload.d) {
                                            let resume_url = ready
                                                .resume_gateway_url
                                                .as_deref()
                                                .and_then(|u| validate_gateway_url(u).ok())
                                                .unwrap_or_else(|| gateway_url.to_owned());
                                            let app_id = ready.application.map(|a| a.id);
                                            *resume_state = Some(ResumeState {
                                                session_id: ready.session_id,
                                                resume_gateway_url: resume_url,
                                                seq,
                                                application_id: app_id.clone(),
                                            });
                                            on_event(GatewayEvent::Ready { application_id: app_id });
                                        }
                                    }
                                    Some("RESUMED") => {
                                        on_event(GatewayEvent::Resumed);
                                    }
                                    Some("MESSAGE_CREATE") => {
                                        if let Ok(message) = serde_json::from_value::<DiscordMessage>(payload.d) {
                                            on_event(GatewayEvent::MessageCreate(message));
                                        }
                                    }
                                    Some("INTERACTION_CREATE") => {
                                        if let Ok(interaction) = serde_json::from_value::<DiscordInteraction>(payload.d) {
                                            on_event(GatewayEvent::InteractionCreate(interaction));
                                        }
                                    }
                                    _ => {}
                                }
                            }
                            _ => {}
                        }
                    }
                    WsMessage::Ping(data) => {
                        let _ = tokio::time::timeout(SEND_TIMEOUT, ws.send(WsMessage::Pong(data))).await;
                    }
                    WsMessage::Close(frame) => {
                        let exit = match frame {
                            Some(cf) => classify_close_code(cf.code.into(), Some(cf.reason.as_ref()), token),
                            None => GatewayExit::Reconnect {
                                resumable: resume_state.is_some(),
                                reason: Some("Discord gateway closed connection".to_owned()),
                            },
                        };
                        if matches!(exit, GatewayExit::Reconnect { resumable: false, .. }) {
                            *resume_state = None;
                        }
                        return exit;
                    }
                    WsMessage::Binary(_) | WsMessage::Pong(_) | WsMessage::Frame(_) => {}
                }
            }
        }
    }
}
