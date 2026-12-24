//! Background supervisor for the native Telegram bridge:
//! 1. Immediate sequential outbound mirroring (Direct -> Telegram) with echo suppression.
//! 2. Cancellable long-polling loop (Telegram -> Direct) with one-time pairing, strict sender
//!    authorization, fail-closed routing, epoch fencing, and full Direct delivery/guard reuse.
use std::time::Duration;

use serde_json::json;
use tokio_util::sync::CancellationToken;

use super::{
    api::{self, ApiError, InlineButton, SendMessageParams, TgCallbackQuery, TgMessage, TgUpdate},
    forms,
    model::{
        PairedChat, TELEGRAM_TEXT_UTF16_LIMIT, is_command, now_ms, parse_pairing_command, parse_slash_command,
        sanitize_label, truncate_utf16,
    },
    store::{
        CallbackTarget, InboundRoute, MirroredMessage, OutboundEvent, PairingOutcome, PollSnapshot,
        random_callback_token,
    },
};
use crate::{
    Shared,
    direct::{
        form_chat::latest_unanswered_question,
        model::{DeliveryStatus, DirectMessage, DirectThread, MAX_TEXT_CHARS, MessageKind, Sender, sanitize_text},
        store::ReplyInput,
    },
};

pub(super) const CALLBACK_PREFIX: &str = "c:";
const BACKOFF_SECS: &[u64] = &[1, 2, 5, 15, 30];

pub(super) fn emit_status_updated(app: &Shared) {
    if let Ok(status) = app.telegram.status(now_ms()) {
        app.emit(json!({
            "type": "telegram.statusUpdated",
            "configured": status.configured,
            "enabled": status.enabled,
            "running": status.running,
            "pairedCount": status.paired_chats.len(),
        }));
    }
}

pub async fn run(app: Shared, stop: CancellationToken) -> bool {
    let Some(outbound_rx) = app.telegram.take_outbound_rx() else {
        return true;
    };
    app.telegram.attach_shutdown(stop.clone());
    let revoke_on_stop = {
        let app = app.clone();
        let stop = stop.clone();
        async move {
            stop.cancelled().await;
            app.telegram.revoke_all_principals();
        }
    };
    let outbound = outbound_loop(app.clone(), outbound_rx, stop.clone());
    let inbound = poll_loop(app.clone(), stop.clone());
    tokio::join!(revoke_on_stop, outbound, inbound);
    app.telegram.revoke_all_principals();
    true
}

async fn outbound_loop(app: Shared, mut rx: tokio::sync::mpsc::Receiver<OutboundEvent>, stop: CancellationToken) {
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
    let Some(target) = app.telegram.resolve_outbound_target(thread_id) else {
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
    if app.telegram.is_direct_message_mirrored(thread_id, message_id) {
        return;
    }
    // Suppress echo loops and involuntary cross-bridge fan-out for replies from any external bridge.
    if crate::direct::bridge_common::is_external_bridge_device(message.device_id.as_deref()) {
        return;
    }
    // Mirror user messages only once delivered so failed/pending local drafts do not spam Telegram.
    if message.sender == Sender::User && message.delivery.as_ref().is_none_or(|d| d.status != DeliveryStatus::Delivered)
    {
        return;
    }

    let text = format_outbound_text(&thread, message);
    let mut callbacks = Vec::new();
    let mut keyboard = Vec::new();
    if message.sender == Sender::Agent && message.kind.expects_reply() && !message.choices.is_empty() {
        for choice in &message.choices {
            let Ok(tok) = random_callback_token() else {
                continue;
            };
            let callback_data = format!("{CALLBACK_PREFIX}{tok}");
            if callback_data.len() > 64 {
                continue;
            }
            keyboard.push(vec![InlineButton { text: choice.label.clone(), callback_data }]);
            callbacks.push(CallbackTarget {
                token: tok,
                chat_id: target.chat_id,
                message_thread_id: target.message_thread_id,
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
        match app.telegram.register_callback_tokens(target.epoch, target.chat_id, callbacks) {
            Ok(true) => {}
            Ok(false) | Err(_) => return,
        }
    }

    let test_base = app.telegram.test_api_base();
    match api::send_message(
        &target.bot_token,
        SendMessageParams {
            chat_id: target.chat_id,
            message_thread_id: target.message_thread_id,
            text: &text,
            reply_to_message_id: None,
            inline_keyboard: keyboard,
        },
        test_base.as_deref(),
        stop,
    )
    .await
    {
        Ok(sent) => {
            let _ = app.telegram.record_mirrored_message(
                target.epoch,
                MirroredMessage {
                    chat_id: target.chat_id,
                    telegram_message_id: sent.message_id,
                    message_thread_id: target.message_thread_id,
                    thread_id: thread.id.clone(),
                    direct_message_id: message.id.clone(),
                    is_agent: message.sender == Sender::Agent,
                    source_ref: message.source_ref.clone(),
                },
            );
        }
        Err(ApiError::Cancelled) => {
            app.telegram.remove_callback_tokens(&registered_tokens);
        }
        Err(err) => {
            app.telegram.remove_callback_tokens(&registered_tokens);
            app.telegram.set_last_error_for_epoch(target.epoch, Some(err.summary()));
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
    truncate_utf16(&format!("{header}\n{}", message.readable_text()), TELEGRAM_TEXT_UTF16_LIMIT)
}

async fn poll_loop(app: Shared, stop: CancellationToken) {
    let mut consecutive_errors = 0usize;
    loop {
        if stop.is_cancelled() {
            break;
        }
        // Register wakeup BEFORE reading `poll_snapshot()` and reuse `&mut wake` across every
        // select branch in this cycle so concurrent config updates can never lose a wakeup.
        let wake = app.telegram.wake.notified();
        tokio::pin!(wake);
        wake.as_mut().enable();

        let snap = match app.telegram.poll_snapshot() {
            Ok(Some(s)) => s,
            Ok(None) => {
                app.telegram.set_running(false);
                app.telegram.set_last_error(None);
                tokio::select! {
                    biased;
                    _ = stop.cancelled() => break,
                    _ = &mut wake => continue,
                }
            }
            Err(err) => {
                eprintln!("telegram bridge storage read failed: {err:?}");
                app.telegram.set_running(false);
                app.telegram.set_last_error(Some(err.public_message()));
                tokio::select! {
                    biased;
                    _ = stop.cancelled() => break,
                    _ = &mut wake => continue,
                    _ = tokio::time::sleep(Duration::from_secs(5)) => continue,
                }
            }
        };

        app.telegram.set_running_for_epoch(snap.epoch, true);
        let cycle_cancel = stop.child_token();
        let test_base = app.telegram.test_api_base();
        let poll_timeout = app.telegram.poll_timeout_secs();
        let offset = snap.last_update_id.map(|id| id.saturating_add(1));

        let poll_res = tokio::select! {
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
            res = api::get_updates(&snap.bot_token, offset, poll_timeout, test_base.as_deref(), &cycle_cancel) => res,
        };

        match poll_res {
            Ok(updates) => {
                consecutive_errors = 0;
                app.telegram.set_poll_ok_for_epoch(snap.epoch, now_ms());
                for update in updates {
                    if stop.is_cancelled() || app.telegram.config_epoch() != snap.epoch {
                        break;
                    }
                    let update_id = update.update_id;
                    handle_update(&app, &snap, update, &stop).await;
                    if !stop.is_cancelled() {
                        let _ = app.telegram.advance_update_offset(snap.epoch, update_id);
                    }
                }
            }
            Err(ApiError::Cancelled) => {
                continue;
            }
            Err(ApiError::Unauthorized(msg)) => {
                if app.telegram.config_epoch() != snap.epoch {
                    consecutive_errors = 0;
                    continue;
                }
                app.telegram.set_last_error_for_epoch(snap.epoch, Some(msg));
                app.telegram.set_running_for_epoch(snap.epoch, false);
                emit_status_updated(&app);
                // Pause until config changes (reuse pre-enabled `&mut wake` so no wakeup is lost).
                tokio::select! {
                    biased;
                    _ = stop.cancelled() => break,
                    _ = &mut wake => {
                        consecutive_errors = 0;
                    }
                }
            }
            Err(err) => {
                if app.telegram.config_epoch() != snap.epoch {
                    consecutive_errors = 0;
                    continue;
                }
                app.telegram.set_last_error_for_epoch(snap.epoch, Some(err.summary()));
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
        }
    }
    app.telegram.set_running(false);
}

async fn handle_update(app: &Shared, snap: &PollSnapshot, update: TgUpdate, stop: &CancellationToken) {
    if let Some(cb) = update.callback_query {
        handle_callback_query(app, snap, cb, stop).await;
        return;
    }
    if let Some(msg) = update.message {
        handle_message(app, snap, msg, stop).await;
    }
}

async fn handle_callback_query(app: &Shared, snap: &PollSnapshot, cb: TgCallbackQuery, stop: &CancellationToken) {
    if cb.from.is_bot {
        return;
    }
    let Some(msg) = cb.message else {
        return;
    };
    let chat_id = msg.chat.id;
    let Some(principal) = app.telegram.principal_for_authorized_sender(chat_id, cb.from.id) else {
        return;
    };
    let token = &snap.bot_token;
    let test_base = app.telegram.test_api_base();
    let Some(raw_data) = cb.data.as_deref() else {
        let _ = api::answer_callback_query(token, &cb.id, Some("Invalid action"), test_base.as_deref(), stop).await;
        return;
    };
    let Some(tok) = raw_data.strip_prefix(CALLBACK_PREFIX) else {
        let _ = api::answer_callback_query(token, &cb.id, Some("Unknown action"), test_base.as_deref(), stop).await;
        return;
    };
    let (tok, action) = tok.split_once(':').map_or((tok, None), |(tok, action)| (tok, Some(action)));
    let Some(target) = app.telegram.lookup_callback_token(tok) else {
        let _ = api::answer_callback_query(token, &cb.id, Some("Action expired"), test_base.as_deref(), stop).await;
        return;
    };
    // Bind callback tokens strictly to the chat they were minted for.
    if target.chat_id != chat_id {
        return;
    }
    if let Some(action) = action {
        forms::press(app, token, &principal, &target, action, &cb.id, msg.message_id, stop).await;
        return;
    }
    // Avoid sending a second conflicting choice if another choice was already delivered for this question.
    if let Ok(thread) = app.direct.get_thread(&target.thread_id) {
        let expected_cid = format!("tg_choice_{}", target.token);
        let answered_by_other = thread.messages.iter().any(|m| {
            m.sender == Sender::User
                && m.in_reply_to.as_deref() == Some(target.direct_message_id.as_str())
                && m.client_message_id.as_deref() != Some(expected_cid.as_str())
                && m.delivery.as_ref().is_some_and(|d| d.status == DeliveryStatus::Delivered)
        });
        if answered_by_other {
            let _ =
                api::answer_callback_query(token, &cb.id, Some("Already answered"), test_base.as_deref(), stop).await;
            let _ = api::clear_inline_keyboard(token, chat_id, msg.message_id, test_base.as_deref(), stop).await;
            return;
        }
    }

    let input = ReplyInput {
        thread_id: target.thread_id.clone(),
        text: target.choice_label.clone(),
        in_reply_to: Some(target.direct_message_id.clone()),
        choice_id: Some(target.choice_id.clone()),
        source_ref: target.source_ref.clone(),
        client_message_id: format!("tg_choice_{}", target.token),
        device_id: Some(format!("telegram:{chat_id}")),
    };
    match crate::direct::submit_user_reply(app, &principal, input).await {
        Ok(outcome) => {
            let delivered = outcome.message.delivery.as_ref().is_some_and(|d| d.status == DeliveryStatus::Delivered);
            if delivered {
                let _ = api::answer_callback_query(token, &cb.id, Some("Sent"), test_base.as_deref(), stop).await;
                let _ = api::clear_inline_keyboard(token, chat_id, msg.message_id, test_base.as_deref(), stop).await;
            } else {
                let _ = api::answer_callback_query(
                    token,
                    &cb.id,
                    Some("Could not deliver reply; try again"),
                    test_base.as_deref(),
                    stop,
                )
                .await;
            }
        }
        Err(_) => {
            let _ =
                api::answer_callback_query(token, &cb.id, Some("Could not deliver reply"), test_base.as_deref(), stop)
                    .await;
        }
    }
}

async fn handle_message(app: &Shared, snap: &PollSnapshot, msg: TgMessage, stop: &CancellationToken) {
    let Some(from) = msg.from else {
        return;
    };
    if from.is_bot {
        return;
    }
    let Some(raw_text) = msg.text.as_deref() else {
        return;
    };
    let trimmed = raw_text.trim();
    if trimmed.is_empty() {
        return;
    }
    let token = &snap.bot_token;
    let bot_username = snap.bot_username.as_deref();
    let test_base = app.telegram.test_api_base();

    // 1. Check one-time pairing command (`/pair <CODE>` or `/start <CODE>`).
    if let Some(normalized_code) = parse_pairing_command(trimmed, bot_username) {
        let chat = PairedChat {
            chat_id: msg.chat.id,
            chat_type: msg.chat.kind.clone(),
            title: msg.chat.title.as_deref().and_then(sanitize_label),
            username: msg.chat.username.as_deref().or(from.username.as_deref()).and_then(sanitize_label),
            paired_by_user_id: from.id,
            paired_at: now_ms(),
        };
        match app.telegram.try_complete_pairing_at_epoch(Some(snap.epoch), &normalized_code, chat, now_ms()) {
            Ok(PairingOutcome::Paired(_)) => {
                emit_status_updated(app);
                let _ = api::send_message(
                    token,
                    SendMessageParams {
                        chat_id: msg.chat.id,
                        message_thread_id: msg.message_thread_id,
                        text: "Paired with CodeNomad Direct channel.",
                        reply_to_message_id: Some(msg.message_id),
                        inline_keyboard: Vec::new(),
                    },
                    test_base.as_deref(),
                    stop,
                )
                .await;
            }
            Ok(PairingOutcome::TooManyChats) => {
                let _ = api::send_message(
                    token,
                    SendMessageParams {
                        chat_id: msg.chat.id,
                        message_thread_id: msg.message_thread_id,
                        text: "Pairing limit reached. Unpair an existing chat in CodeNomad first.",
                        reply_to_message_id: Some(msg.message_id),
                        inline_keyboard: Vec::new(),
                    },
                    test_base.as_deref(),
                    stop,
                )
                .await;
            }
            Ok(PairingOutcome::NoChallenge | PairingOutcome::InvalidOrExpired) | Err(_) => {}
        }
        return;
    }

    // 2. Enforce strict paired-chat AND paired-user authorization before reading or writing Direct state.
    let Some(principal) = app.telegram.principal_for_authorized_sender(msg.chat.id, from.id) else {
        return;
    };

    // 3. Handle paired slash commands (respecting `@botname` in multi-bot groups).
    if is_command(trimmed) {
        if let Some(cmd) = parse_slash_command(trimmed, bot_username) {
            match cmd.as_str() {
                "/threads" => {
                    let summary = format_thread_list(app);
                    let _ = api::send_message(
                        token,
                        SendMessageParams {
                            chat_id: msg.chat.id,
                            message_thread_id: msg.message_thread_id,
                            text: &summary,
                            reply_to_message_id: Some(msg.message_id),
                            inline_keyboard: Vec::new(),
                        },
                        test_base.as_deref(),
                        stop,
                    )
                    .await;
                }
                "/unpair" => {
                    if app.telegram.unpair_chat(msg.chat.id, now_ms()).is_ok() {
                        emit_status_updated(app);
                        let _ = api::send_message(
                            token,
                            SendMessageParams {
                                chat_id: msg.chat.id,
                                message_thread_id: msg.message_thread_id,
                                text: "Unpaired from CodeNomad Direct channel.",
                                reply_to_message_id: Some(msg.message_id),
                                inline_keyboard: Vec::new(),
                            },
                            test_base.as_deref(),
                            stop,
                        )
                        .await;
                    }
                }
                _ => {}
            }
        }
        return;
    }

    // 4. Route inbound reply fail-closed to a canonical Direct thread.
    let reply_to_tg = msg.reply_to_message.as_ref().map(|r| r.message_id);
    let route = verify_unique_active_target(
        app,
        msg.chat.id,
        msg.message_thread_id,
        app.telegram.resolve_inbound_route(msg.chat.id, msg.message_thread_id, reply_to_tg),
    );
    let (thread_id, mut in_reply_to, mut source_ref) = match route {
        InboundRoute::ExactMessage { thread_id, in_reply_to, source_ref } => (thread_id, in_reply_to, source_ref),
        InboundRoute::DedicatedBinding { thread_id } | InboundRoute::SoleMirroredThread { thread_id } => {
            (thread_id, None, None)
        }
        InboundRoute::Ambiguous => {
            let _ = api::send_message(
                token,
                SendMessageParams {
                    chat_id: msg.chat.id,
                    message_thread_id: msg.message_thread_id,
                    text: "Reply directly to a specific CodeNomad message so your answer reaches the right thread.",
                    reply_to_message_id: Some(msg.message_id),
                    inline_keyboard: Vec::new(),
                },
                test_base.as_deref(),
                stop,
            )
            .await;
            return;
        }
    };

    if forms::typed(app, &principal, &thread_id, in_reply_to.as_deref(), trimmed, msg.message_id, stop).await {
        return;
    }
    // For topic/single-thread replies without explicit swipe-reply, target the latest unanswered
    // question/decision (and its sourceRef) when one exists, matching Rune's thread composer.
    if in_reply_to.is_none()
        && let Ok(thread) = app.direct.get_thread(&thread_id)
        && let Some(q) = latest_unanswered_question(&thread)
    {
        in_reply_to = Some(q.id.clone());
        source_ref = q.source_ref.clone();
    }

    let Ok(clean_text) = sanitize_text(trimmed, MAX_TEXT_CHARS) else {
        let _ = api::send_message(
            token,
            SendMessageParams {
                chat_id: msg.chat.id,
                message_thread_id: msg.message_thread_id,
                text: "Message is empty or exceeds the maximum reply length.",
                reply_to_message_id: Some(msg.message_id),
                inline_keyboard: Vec::new(),
            },
            test_base.as_deref(),
            stop,
        )
        .await;
        return;
    };

    let input = ReplyInput {
        thread_id,
        text: clean_text,
        in_reply_to,
        choice_id: None,
        source_ref,
        client_message_id: format!("tg_msg_{}_{}", msg.chat.id, msg.message_id),
        device_id: Some(format!("telegram:{}", msg.chat.id)),
    };
    match crate::direct::submit_user_reply(app, &principal, input).await {
        Ok(outcome) => {
            let delivered = outcome.message.delivery.as_ref().is_some_and(|d| d.status == DeliveryStatus::Delivered);
            if !delivered {
                let _ = api::send_message(
                    token,
                    SendMessageParams {
                        chat_id: msg.chat.id,
                        message_thread_id: msg.message_thread_id,
                        text: "Could not deliver reply to the session. Check CodeNomad and try again.",
                        reply_to_message_id: Some(msg.message_id),
                        inline_keyboard: Vec::new(),
                    },
                    test_base.as_deref(),
                    stop,
                )
                .await;
            }
        }
        Err(_) => {
            let _ = api::send_message(
                token,
                SendMessageParams {
                    chat_id: msg.chat.id,
                    message_thread_id: msg.message_thread_id,
                    text: "Could not deliver reply to the thread.",
                    reply_to_message_id: Some(msg.message_id),
                    inline_keyboard: Vec::new(),
                },
                test_base.as_deref(),
                stop,
            )
            .await;
        }
    }
}

/// Fail-closed verification that a non-swipe reply (`SoleMirroredThread`, or chat-root
/// `DedicatedBinding`) still maps uniquely to `thread_id` among active Direct threads.
fn verify_unique_active_target(
    app: &Shared,
    chat_id: i64,
    message_thread_id: Option<i64>,
    route: InboundRoute,
) -> InboundRoute {
    let candidate = match &route {
        InboundRoute::SoleMirroredThread { thread_id } => Some(thread_id.as_str()),
        InboundRoute::DedicatedBinding { thread_id } if message_thread_id.is_none() => Some(thread_id.as_str()),
        _ => None,
    };
    let Some(expected_tid) = candidate else {
        return route;
    };
    let Ok(summaries) = app.direct.list_summaries() else {
        return InboundRoute::Ambiguous;
    };
    let matching: Vec<&str> = summaries
        .iter()
        .filter(|s| {
            app.telegram
                .resolve_outbound_target(&s.id)
                .is_some_and(|t| t.chat_id == chat_id && t.message_thread_id == message_thread_id)
        })
        .map(|s| s.id.as_str())
        .collect();
    if matching.len() == 1 && matching[0] == expected_tid { route } else { InboundRoute::Ambiguous }
}

fn format_thread_list(app: &Shared) -> String {
    let Ok(threads) = app.direct.list_summaries() else {
        return "Direct threads are unavailable.".to_owned();
    };
    if threads.is_empty() {
        return "No active Direct threads.".to_owned();
    }
    let mut lines = vec!["Direct threads:".to_owned()];
    for t in threads.iter().take(20) {
        let marker = if t.needs_reply {
            "[needs reply]"
        } else if t.unread_count > 0 {
            "[unread]"
        } else {
            ""
        };
        if marker.is_empty() {
            lines.push(format!("- {}", t.title));
        } else {
            lines.push(format!("- {} {marker}", t.title));
        }
    }
    truncate_utf16(&lines.join("\n"), TELEGRAM_TEXT_UTF16_LIMIT)
}
