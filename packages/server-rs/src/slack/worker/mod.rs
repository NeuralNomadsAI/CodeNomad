//! Background supervisor for the native Slack Socket Mode bridge:
//! 1. Immediate sequential outbound mirroring (Direct -> Slack) with echo/cross-bridge suppression.
//! 2. Outbound Socket Mode WebSocket supervisor that acknowledges every envelope immediately and
//!    forwards inbound events to `inbound::inbound_loop`.
mod inbound;

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::json;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_util::sync::CancellationToken;

use super::{
    api::{self, ActionButton, ApiError, PostMessageParams},
    model::{SLACK_TEXT_CHAR_LIMIT, now_ms, truncate_chars},
    socket::{self, SocketError, SocketFrame, SocketInboundEvent},
    store::{CallbackTarget, MirroredMessage, OutboundEvent, SocketSnapshot, random_callback_token},
};
use crate::{
    Shared,
    direct::model::{DeliveryStatus, DirectMessage, DirectThread, MessageKind, Sender},
};

const BACKOFF_SECS: &[u64] = &[1, 2, 5, 15, 30];
const INBOUND_QUEUE_CAPACITY: usize = 64;

pub(in crate::slack) fn emit_status_updated(app: &Shared) {
    if let Ok(status) = app.slack.status(now_ms()) {
        app.emit(json!({
            "type": "slack.statusUpdated",
            "configured": status.configured,
            "enabled": status.enabled,
            "running": status.running,
            "pairedCount": status.paired_channels.len(),
        }));
    }
}

pub async fn run(app: Shared, stop: CancellationToken) -> bool {
    let Some(outbound_rx) = app.slack.take_outbound_rx() else {
        return true;
    };
    app.slack.attach_shutdown(stop.clone());
    let (inbound_tx, inbound_rx) = mpsc::channel::<(SocketSnapshot, SocketInboundEvent)>(INBOUND_QUEUE_CAPACITY);

    let revoke_on_stop = {
        let app = app.clone();
        let stop = stop.clone();
        async move {
            stop.cancelled().await;
            app.slack.revoke_all_principals();
        }
    };
    let outbound = outbound_loop(app.clone(), outbound_rx, stop.clone());
    let inbound = inbound::inbound_loop(app.clone(), inbound_rx, stop.clone());
    let socket = socket_loop(app.clone(), inbound_tx, stop.clone());
    tokio::join!(revoke_on_stop, outbound, inbound, socket);
    app.slack.revoke_all_principals();
    true
}

async fn outbound_loop(app: Shared, mut rx: mpsc::Receiver<OutboundEvent>, stop: CancellationToken) {
    loop {
        let ev = tokio::select! {
            biased;
            _ = stop.cancelled() => break,
            msg = rx.recv() => match msg {
                Some(ev) => ev,
                None => break,
            },
        };
        match ev {
            OutboundEvent::DirectMessage { thread_id, message_id } => {
                mirror_direct_message(&app, &thread_id, &message_id, &stop).await;
            }
        }
    }
}

async fn mirror_direct_message(app: &Shared, thread_id: &str, message_id: &str, stop: &CancellationToken) {
    if stop.is_cancelled() || app.slack.is_direct_message_mirrored(thread_id, message_id) {
        return;
    }
    let Some(target) = app.slack.resolve_outbound_target(thread_id) else {
        return;
    };
    let Ok(thread) = app.direct.get_thread(thread_id) else {
        return;
    };
    let Some(message) = thread.messages.iter().find(|m| m.id == message_id) else {
        return;
    };
    // Suppress echo loops and involuntary cross-bridge fan-out for replies from any external bridge.
    if crate::direct::bridge_common::is_external_bridge_device(message.device_id.as_deref()) {
        return;
    }
    // Mirror user messages only once delivered so failed/pending local drafts do not spam Slack.
    if message.sender == Sender::User && message.delivery.as_ref().is_none_or(|d| d.status != DeliveryStatus::Delivered)
    {
        return;
    }

    let text = format_outbound_text(&thread, message);
    let mut callbacks = Vec::new();
    let mut buttons = Vec::new();
    if message.sender == Sender::Agent && message.kind.expects_reply() && !message.choices.is_empty() {
        for choice in &message.choices {
            let Ok(tok) = random_callback_token() else {
                continue;
            };
            buttons.push(ActionButton { label: choice.label.clone(), token: tok.clone() });
            callbacks.push(CallbackTarget {
                token: tok,
                channel_id: target.channel_id.clone(),
                thread_ts: target.thread_ts.clone(),
                thread_id: thread.id.clone(),
                direct_message_id: message.id.clone(),
                choice_id: choice.id.clone(),
                choice_label: choice.label.clone(),
                source_ref: message.source_ref.clone(),
            });
        }
    }

    let registered_tokens: Vec<String> = callbacks.iter().map(|c| c.token.clone()).collect();
    if !callbacks.is_empty() {
        match app.slack.register_callback_tokens(target.epoch, &target.channel_id, callbacks) {
            Ok(true) => {}
            Ok(false) | Err(_) => return,
        }
    }

    let test_base = app.slack.test_api_base();
    match api::post_message(
        &target.bot_token,
        PostMessageParams {
            channel_id: &target.channel_id,
            thread_ts: target.thread_ts.as_deref(),
            text: &text,
            buttons: &buttons,
        },
        test_base.as_deref(),
        stop,
    )
    .await
    {
        Ok(posted) => {
            let _ = app.slack.record_mirrored_message(
                target.epoch,
                MirroredMessage {
                    channel_id: target.channel_id,
                    message_ts: posted.ts,
                    thread_ts: target.thread_ts,
                    thread_id: thread.id.clone(),
                    direct_message_id: message.id.clone(),
                    is_agent: message.sender == Sender::Agent,
                    source_ref: message.source_ref.clone(),
                },
            );
        }
        Err(ApiError::Cancelled) => {
            app.slack.remove_callback_tokens(&registered_tokens);
        }
        Err(err) => {
            app.slack.remove_callback_tokens(&registered_tokens);
            app.slack.set_last_error_for_epoch(target.epoch, Some(err.summary()));
        }
    }
}

fn format_outbound_text(thread: &DirectThread, message: &DirectMessage) -> String {
    let header = match (message.sender, message.kind) {
        (Sender::User, _) => format!("[{} · You]", thread.title),
        (Sender::Agent, MessageKind::Question) => format!("[{} · Question]", thread.title),
        (Sender::Agent, MessageKind::Decision) => format!("[{} · Decision]", thread.title),
        (Sender::Agent, _) => format!("[{}]", thread.title),
    };
    truncate_chars(&format!("{header}\n{}", message.text), SLACK_TEXT_CHAR_LIMIT)
}

async fn socket_loop(
    app: Shared,
    inbound_tx: mpsc::Sender<(SocketSnapshot, SocketInboundEvent)>,
    stop: CancellationToken,
) {
    let mut consecutive_errors = 0usize;
    loop {
        if stop.is_cancelled() {
            break;
        }
        // Register wakeup BEFORE reading `socket_snapshot()` and reuse `&mut wake` across every
        // select branch in this cycle so concurrent config updates can never lose a wakeup.
        let wake = app.slack.wake.notified();
        tokio::pin!(wake);
        wake.as_mut().enable();

        let snap = match app.slack.socket_snapshot() {
            Ok(Some(s)) => s,
            Ok(None) => {
                if app.slack.set_running(false) {
                    emit_status_updated(&app);
                }
                app.slack.set_last_error(None);
                tokio::select! {
                    biased;
                    _ = stop.cancelled() => break,
                    _ = &mut wake => continue,
                }
            }
            Err(err) => {
                eprintln!("slack bridge storage read failed: {err:?}");
                if app.slack.set_running(false) {
                    emit_status_updated(&app);
                }
                app.slack.set_last_error(Some(err.public_message()));
                tokio::select! {
                    biased;
                    _ = stop.cancelled() => break,
                    _ = &mut wake => continue,
                    _ = tokio::time::sleep(Duration::from_secs(5)) => continue,
                }
            }
        };

        let cycle_cancel = stop.child_token();
        let test_base = app.slack.test_api_base();
        let open_res = tokio::select! {
            biased;
            _ = stop.cancelled() => {
                cycle_cancel.cancel();
                break;
            }
            _ = &mut wake => {
                cycle_cancel.cancel();
                consecutive_errors = 0;
                continue;
            }
            res = api::open_socket_connection(&snap.app_token, test_base.as_deref(), &cycle_cancel) => res,
        };

        let ws_url = match open_res {
            Ok(url) => url,
            Err(ApiError::Cancelled) => continue,
            Err(ApiError::Unauthorized(msg)) => {
                if app.slack.config_epoch() != snap.epoch {
                    consecutive_errors = 0;
                    continue;
                }
                app.slack.set_last_error_for_epoch(snap.epoch, Some(msg));
                app.slack.set_running_for_epoch(snap.epoch, false);
                emit_status_updated(&app);
                tokio::select! {
                    biased;
                    _ = stop.cancelled() => break,
                    _ = &mut wake => {
                        consecutive_errors = 0;
                    }
                }
                continue;
            }
            Err(err) => {
                if app.slack.config_epoch() != snap.epoch {
                    consecutive_errors = 0;
                    continue;
                }
                if app.slack.set_running_for_epoch(snap.epoch, false) {
                    emit_status_updated(&app);
                }
                app.slack.set_last_error_for_epoch(snap.epoch, Some(err.summary()));
                let wait = BACKOFF_SECS[consecutive_errors.min(BACKOFF_SECS.len() - 1)];
                consecutive_errors = consecutive_errors.saturating_add(1);
                tokio::select! {
                    biased;
                    _ = stop.cancelled() => break,
                    _ = &mut wake => {
                        consecutive_errors = 0;
                    }
                    _ = tokio::time::sleep(Duration::from_secs(wait)) => {}
                }
                continue;
            }
        };

        let conn_res = tokio::select! {
            biased;
            _ = stop.cancelled() => {
                cycle_cancel.cancel();
                break;
            }
            _ = &mut wake => {
                cycle_cancel.cancel();
                consecutive_errors = 0;
                continue;
            }
            res = socket::connect(&ws_url, &cycle_cancel) => res,
        };

        let mut ws = match conn_res {
            Ok(ws) => ws,
            Err(SocketError::Cancelled) => continue,
            Err(err) => {
                if app.slack.config_epoch() != snap.epoch {
                    consecutive_errors = 0;
                    continue;
                }
                if app.slack.set_running_for_epoch(snap.epoch, false) {
                    emit_status_updated(&app);
                }
                app.slack.set_last_error_for_epoch(snap.epoch, Some(err.summary()));
                let wait = BACKOFF_SECS[consecutive_errors.min(BACKOFF_SECS.len() - 1)];
                consecutive_errors = consecutive_errors.saturating_add(1);
                tokio::select! {
                    biased;
                    _ = stop.cancelled() => break,
                    _ = &mut wake => {
                        consecutive_errors = 0;
                    }
                    _ = tokio::time::sleep(Duration::from_secs(wait)) => {}
                }
                continue;
            }
        };

        // Read loop for one Socket Mode WebSocket connection.
        let mut clean_reconnect = false;
        let mut disconnect_error: Option<String> = None;
        loop {
            let next_msg = tokio::select! {
                biased;
                _ = stop.cancelled() => {
                    let _ = ws.close(None).await;
                    app.slack.set_running(false);
                    return;
                }
                _ = &mut wake => {
                    let _ = ws.close(None).await;
                    consecutive_errors = 0;
                    clean_reconnect = true;
                    break;
                }
                msg = ws.next() => msg,
            };

            match next_msg {
                Some(Ok(WsMessage::Text(text))) => {
                    let Some((ack_id, frame)) = socket::parse_envelope(&text, snap.bot_user_id.as_deref()) else {
                        continue;
                    };
                    if let Some(envelope_id) = ack_id
                        && let Err(err) = socket::send_ack(&mut ws, &envelope_id).await
                    {
                        disconnect_error = Some(err.summary());
                        break;
                    }
                    match frame {
                        SocketFrame::Hello => {
                            consecutive_errors = 0;
                            app.slack.set_event_ok_for_epoch(snap.epoch, now_ms());
                            if app.slack.set_running_for_epoch(snap.epoch, true) {
                                emit_status_updated(&app);
                            }
                        }
                        SocketFrame::Disconnect { reason } => {
                            let _ = ws.close(None).await;
                            if reason.as_deref() == Some("link_disabled") {
                                disconnect_error = Some("Slack Socket Mode link disabled for this app".to_owned());
                            } else {
                                clean_reconnect = true;
                                tokio::select! {
                                    biased;
                                    _ = stop.cancelled() => {
                                        app.slack.set_running(false);
                                        return;
                                    }
                                    _ = &mut wake => {}
                                    _ = tokio::time::sleep(Duration::from_millis(50)) => {}
                                }
                            }
                            break;
                        }
                        SocketFrame::Event(event) => {
                            app.slack.set_event_ok_for_epoch(snap.epoch, now_ms());
                            let send_res = tokio::select! {
                                biased;
                                _ = stop.cancelled() => return,
                                _ = &mut wake => {
                                    clean_reconnect = true;
                                    break;
                                }
                                res = inbound_tx.send((snap.clone(), event)) => res,
                            };
                            if send_res.is_err() {
                                return;
                            }
                        }
                        SocketFrame::Ignored => {}
                    }
                }
                Some(Ok(WsMessage::Ping(payload))) => {
                    if ws.send(WsMessage::Pong(payload)).await.is_err() {
                        disconnect_error = Some("Slack Socket Mode connection closed".to_owned());
                        break;
                    }
                }
                Some(Ok(WsMessage::Close(_))) | None => {
                    disconnect_error = Some("Slack Socket Mode connection closed".to_owned());
                    break;
                }
                Some(Ok(_)) => {}
                Some(Err(_)) => {
                    disconnect_error = Some("Slack Socket Mode transport error".to_owned());
                    break;
                }
            }
        }

        if clean_reconnect || app.slack.config_epoch() != snap.epoch {
            consecutive_errors = 0;
            continue;
        }
        if app.slack.set_running_for_epoch(snap.epoch, false) {
            emit_status_updated(&app);
        }
        if let Some(err_msg) = disconnect_error {
            app.slack.set_last_error_for_epoch(snap.epoch, Some(err_msg));
        }
        let wait = BACKOFF_SECS[consecutive_errors.min(BACKOFF_SECS.len() - 1)];
        consecutive_errors = consecutive_errors.saturating_add(1);
        tokio::select! {
            biased;
            _ = stop.cancelled() => break,
            _ = &mut wake => {
                consecutive_errors = 0;
            }
            _ = tokio::time::sleep(Duration::from_secs(wait)) => {}
        }
    }
    app.slack.set_running(false);
}
