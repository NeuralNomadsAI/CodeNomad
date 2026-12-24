//! Background supervisor for the native Discord bridge:
//! 1. Immediate sequential outbound mirroring (Direct -> Discord) with echo suppression.
//! 2. Cancellable Gateway WebSocket loop (Discord -> Direct) with Resume/Reconnect, heartbeat
//!    watchdog, one-time pairing, strict sender authorization, fail-closed routing, epoch fencing,
//!    and full Direct delivery/guard reuse.
use std::time::Duration;

use serde_json::json;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::{
    api::{self, ActionButton, ApiError, DiscordInteraction, DiscordMessage, SendMessageParams},
    forms,
    gateway::{self, GatewayEvent, GatewayExit, ResumeState},
    inbound::{handle_interaction, handle_message},
    model::{DISCORD_BUTTONS_PER_ROW, DISCORD_MAX_BUTTON_ROWS, DISCORD_TEXT_CHAR_LIMIT, now_ms, truncate_chars},
    store::{CallbackTarget, GatewaySnapshot, MirroredMessage, OutboundEvent, random_callback_token},
};
use crate::{
    Shared,
    direct::model::{DeliveryStatus, DirectMessage, DirectThread, MessageKind, Sender},
};

pub(super) const CALLBACK_PREFIX: &str = "c:";
const MAX_INBOUND_QUEUE: usize = 128;
#[cfg(not(test))]
const BACKOFF_SECS: &[u64] = &[1, 2, 5, 15, 30];

enum InboundPayload {
    Message(DiscordMessage),
    Interaction(DiscordInteraction),
}

struct InboundJob {
    snap: GatewaySnapshot,
    application_id: Option<String>,
    payload: InboundPayload,
}

pub(super) fn emit_status_updated(app: &Shared) {
    if let Ok(status) = app.discord.status(now_ms()) {
        app.emit(json!({
            "type": "discord.statusUpdated",
            "configured": status.configured,
            "enabled": status.enabled,
            "running": status.running,
            "pairedCount": status.paired_channels.len(),
        }));
    }
}

pub async fn run(app: Shared, stop: CancellationToken) -> bool {
    let Some(outbound_rx) = app.discord.take_outbound_rx() else {
        return true;
    };
    app.discord.attach_shutdown(stop.clone());
    let (inbound_tx, inbound_rx) = mpsc::channel(MAX_INBOUND_QUEUE);
    let revoke_on_stop = {
        let app = app.clone();
        let stop = stop.clone();
        async move {
            stop.cancelled().await;
            app.discord.revoke_all_principals();
        }
    };
    let outbound = outbound_loop(app.clone(), outbound_rx, stop.clone());
    let gateway_task = gateway_loop(app.clone(), inbound_tx, stop.clone());
    let inbound_task = inbound_dispatch_loop(app.clone(), inbound_rx, stop.clone());
    tokio::join!(revoke_on_stop, outbound, gateway_task, inbound_task);
    app.discord.revoke_all_principals();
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
    if stop.is_cancelled() {
        return;
    }
    let Some(target) = app.discord.resolve_outbound_target(thread_id) else {
        return;
    };
    let Ok(thread) = app.direct.get_thread(thread_id) else {
        return;
    };
    let Some(message) = thread.messages.iter().find(|m| m.id == message_id) else {
        return;
    };
    if let Some(form) = &message.form {
        forms::mirror(app, &target, &thread, message, form, stop).await;
        return;
    }
    if app.discord.is_direct_message_mirrored(thread_id, message_id) {
        return;
    }
    // Suppress echo loops and involuntary cross-bridge fan-out for replies from any external bridge.
    if crate::direct::bridge_common::is_external_bridge_device(message.device_id.as_deref()) {
        return;
    }
    // Mirror user messages only once delivered so failed/pending local drafts do not spam Discord.
    if message.sender == Sender::User && message.delivery.as_ref().is_none_or(|d| d.status != DeliveryStatus::Delivered)
    {
        return;
    }

    let content = format_outbound_text(&thread, message);
    let max_buttons = DISCORD_MAX_BUTTON_ROWS * DISCORD_BUTTONS_PER_ROW;
    let mut callbacks = Vec::new();
    let mut buttons = Vec::new();
    if message.sender == Sender::Agent && message.kind.expects_reply() && !message.choices.is_empty() {
        for choice in message.choices.iter().take(max_buttons) {
            let Ok(tok) = random_callback_token() else {
                continue;
            };
            let custom_id = format!("{CALLBACK_PREFIX}{tok}");
            if custom_id.len() > 100 {
                continue;
            }
            buttons.push(ActionButton { label: choice.label.clone(), custom_id });
            callbacks.push(CallbackTarget {
                token: tok,
                channel_id: target.channel_id.clone(),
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
        match app.discord.register_callback_tokens(target.epoch, &target.channel_id, callbacks) {
            Ok(true) => {}
            Ok(false) | Err(_) => return,
        }
    }

    let test_base = app.discord.test_api_base();
    match api::send_message(
        &target.bot_token,
        SendMessageParams {
            channel_id: &target.channel_id,
            content: &content,
            reply_to_message_id: None,
            buttons: &buttons,
        },
        test_base.as_deref(),
        stop,
    )
    .await
    {
        Ok(sent) => {
            let _ = app.discord.record_mirrored_message(
                target.epoch,
                MirroredMessage {
                    channel_id: target.channel_id,
                    discord_message_id: sent.id,
                    thread_id: thread.id.clone(),
                    direct_message_id: message.id.clone(),
                    is_agent: message.sender == Sender::Agent,
                    source_ref: message.source_ref.clone(),
                },
            );
        }
        Err(ApiError::Cancelled) => {
            app.discord.remove_callback_tokens(&registered_tokens);
        }
        Err(err) => {
            app.discord.remove_callback_tokens(&registered_tokens);
            app.discord.set_last_error_for_epoch(target.epoch, Some(err.summary()));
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
    truncate_chars(&format!("{header}\n{}", message.readable_text()), DISCORD_TEXT_CHAR_LIMIT)
}

fn backoff_duration(consecutive_errors: usize) -> Duration {
    #[cfg(test)]
    {
        let _ = consecutive_errors;
        Duration::from_millis(50)
    }
    #[cfg(not(test))]
    {
        let secs = BACKOFF_SECS[consecutive_errors.min(BACKOFF_SECS.len() - 1)];
        Duration::from_secs(secs)
    }
}

async fn gateway_loop(app: Shared, inbound_tx: mpsc::Sender<InboundJob>, stop: CancellationToken) {
    let mut consecutive_errors = 0usize;
    let mut resume_state: Option<ResumeState> = None;
    let mut resume_epoch: Option<u64> = None;

    loop {
        if stop.is_cancelled() {
            break;
        }
        // Register wakeup BEFORE reading `gateway_snapshot()` and reuse `&mut wake` across every
        // select branch in this cycle so concurrent config updates can never lose a wakeup.
        let wake = app.discord.wake.notified();
        tokio::pin!(wake);
        wake.as_mut().enable();

        let snap = match app.discord.gateway_snapshot() {
            Ok(Some(s)) => s,
            Ok(None) => {
                resume_state = None;
                resume_epoch = None;
                let changed = app.discord.set_running(false);
                app.discord.set_last_error(None);
                if changed {
                    emit_status_updated(&app);
                }
                tokio::select! {
                    biased;
                    _ = stop.cancelled() => break,
                    _ = &mut wake => continue,
                }
            }
            Err(err) => {
                eprintln!("discord bridge storage read failed: {err:?}");
                resume_state = None;
                resume_epoch = None;
                let changed = app.discord.set_running(false);
                app.discord.set_last_error(Some(err.public_message()));
                if changed {
                    emit_status_updated(&app);
                }
                tokio::select! {
                    biased;
                    _ = stop.cancelled() => break,
                    _ = &mut wake => continue,
                    _ = tokio::time::sleep(Duration::from_secs(5)) => continue,
                }
            }
        };

        if resume_epoch != Some(snap.epoch) {
            resume_state = None;
            resume_epoch = Some(snap.epoch);
        }

        let cycle_cancel = stop.child_token();
        let test_base = app.discord.test_api_base();
        let gateway_url = if let Some(rs) = resume_state.as_ref() {
            rs.resume_gateway_url.clone()
        } else if let Some(test_ws) = app.discord.test_gateway_url() {
            test_ws
        } else {
            let fetch_res = tokio::select! {
                biased;
                _ = stop.cancelled() => {
                    cycle_cancel.cancel();
                    break;
                }
                _ = &mut wake => {
                    cycle_cancel.cancel();
                    resume_state = None;
                    consecutive_errors = 0;
                    continue;
                }
                res = api::get_gateway_bot(&snap.bot_token, test_base.as_deref(), &cycle_cancel) => res,
            };
            match fetch_res {
                Ok(info) => info.url,
                Err(ApiError::Cancelled) => continue,
                Err(ApiError::Unauthorized(msg)) => {
                    if app.discord.config_epoch() != snap.epoch {
                        consecutive_errors = 0;
                        continue;
                    }
                    app.discord.set_last_error_for_epoch(snap.epoch, Some(msg));
                    app.discord.set_running_for_epoch(snap.epoch, false);
                    emit_status_updated(&app);
                    tokio::select! {
                        biased;
                        _ = stop.cancelled() => break,
                        _ = &mut wake => { consecutive_errors = 0; }
                    }
                    continue;
                }
                Err(err) => {
                    if app.discord.config_epoch() != snap.epoch {
                        consecutive_errors = 0;
                        continue;
                    }
                    app.discord.set_last_error_for_epoch(snap.epoch, Some(err.summary()));
                    if app.discord.set_running_for_epoch(snap.epoch, false) {
                        emit_status_updated(&app);
                    }
                    let wait = backoff_duration(consecutive_errors);
                    consecutive_errors = consecutive_errors.saturating_add(1);
                    tokio::select! {
                        biased;
                        _ = stop.cancelled() => break,
                        _ = &mut wake => { consecutive_errors = 0; }
                        _ = tokio::time::sleep(wait) => {}
                    }
                    continue;
                }
            }
        };

        let mut became_ready = false;
        let mut current_app_id = resume_state.as_ref().and_then(|r| r.application_id.clone());
        let exit = tokio::select! {
            biased;
            _ = stop.cancelled() => {
                cycle_cancel.cancel();
                break;
            }
            _ = &mut wake => {
                cycle_cancel.cancel();
                resume_state = None;
                consecutive_errors = 0;
                continue;
            }
            res = gateway::run_session(&gateway_url, &snap.bot_token, &mut resume_state, &cycle_cancel, |event| {
                match event {
                    GatewayEvent::Ready { application_id } => {
                        became_ready = true;
                        current_app_id = application_id;
                        app.discord.set_running_for_epoch(snap.epoch, true);
                        app.discord.set_event_ok_for_epoch(snap.epoch, now_ms());
                        emit_status_updated(&app);
                    }
                    GatewayEvent::Resumed => {
                        became_ready = true;
                        app.discord.set_running_for_epoch(snap.epoch, true);
                        app.discord.set_event_ok_for_epoch(snap.epoch, now_ms());
                        emit_status_updated(&app);
                    }
                    GatewayEvent::HeartbeatAck => {
                        app.discord.set_event_ok_for_epoch(snap.epoch, now_ms());
                    }
                    GatewayEvent::MessageCreate(msg) => {
                        let _ = inbound_tx.try_send(InboundJob {
                            snap: snap.clone(),
                            application_id: current_app_id.clone(),
                            payload: InboundPayload::Message(msg),
                        });
                    }
                    GatewayEvent::InteractionCreate(inter) => {
                        let _ = inbound_tx.try_send(InboundJob {
                            snap: snap.clone(),
                            application_id: current_app_id.clone(),
                            payload: InboundPayload::Interaction(inter),
                        });
                    }
                }
            }) => res,
        };

        if app.discord.config_epoch() != snap.epoch {
            resume_state = None;
            consecutive_errors = 0;
            continue;
        }

        match exit {
            GatewayExit::Cancelled => continue,
            GatewayExit::Unauthorized(msg) | GatewayExit::Fatal(msg) => {
                resume_state = None;
                app.discord.set_last_error_for_epoch(snap.epoch, Some(msg));
                app.discord.set_running_for_epoch(snap.epoch, false);
                emit_status_updated(&app);
                tokio::select! {
                    biased;
                    _ = stop.cancelled() => break,
                    _ = &mut wake => { consecutive_errors = 0; }
                }
            }
            GatewayExit::Reconnect { resumable, reason } => {
                // If this cycle never reached READY/RESUMED (e.g. a retired `resume_gateway_url`
                // refused or dropped the handshake), clear `resume_state` so the next attempt
                // fetches a fresh Gateway URL via `GET /gateway/bot` and sends `Identify`.
                if !resumable || !became_ready {
                    resume_state = None;
                }
                let changed = app.discord.set_running_for_epoch(snap.epoch, false);
                if let Some(msg) = reason {
                    app.discord.set_last_error_for_epoch(snap.epoch, Some(msg));
                }
                if changed {
                    emit_status_updated(&app);
                }
                let wait = if became_ready && resumable {
                    consecutive_errors = 0;
                    Duration::from_millis(if cfg!(test) { 20 } else { 250 })
                } else {
                    let d = backoff_duration(consecutive_errors);
                    consecutive_errors = consecutive_errors.saturating_add(1);
                    d
                };
                tokio::select! {
                    biased;
                    _ = stop.cancelled() => break,
                    _ = &mut wake => {
                        resume_state = None;
                        consecutive_errors = 0;
                    }
                    _ = tokio::time::sleep(wait) => {}
                }
            }
        }
    }
    if app.discord.set_running(false) {
        emit_status_updated(&app);
    }
}

async fn inbound_dispatch_loop(app: Shared, mut rx: mpsc::Receiver<InboundJob>, stop: CancellationToken) {
    loop {
        let job = tokio::select! {
            biased;
            _ = stop.cancelled() => break,
            msg = rx.recv() => match msg {
                Some(j) => j,
                None => break,
            },
        };
        if stop.is_cancelled() || app.discord.config_epoch() != job.snap.epoch {
            continue;
        }
        match job.payload {
            InboundPayload::Message(msg) => handle_message(&app, &job.snap, msg, &stop).await,
            InboundPayload::Interaction(inter) => {
                handle_interaction(&app, &job.snap, job.application_id.as_deref(), inter, &stop).await;
            }
        }
    }
}
