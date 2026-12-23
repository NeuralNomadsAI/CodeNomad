//! Inbound Discord message and button interaction handlers:
//! one-time pairing completion, strict paired-channel + paired-user authorization,
//! bridge commands (`!threads`, `!unpair`), fail-closed routing, and Direct reply delivery.
use tokio_util::sync::CancellationToken;

use super::{
    api::{self, DiscordInteraction, DiscordMessage, InteractionResponse, SendMessageParams},
    forms,
    model::{
        DISCORD_TEXT_CHAR_LIMIT, PairedChannel, now_ms, parse_bridge_command, parse_pairing_command, sanitize_label,
        strip_bot_mention, truncate_chars,
    },
    store::{GatewaySnapshot, InboundRoute, PairingOutcome},
    worker::{CALLBACK_PREFIX, emit_status_updated},
};
use crate::{
    Shared,
    direct::{
        form_chat::latest_unanswered_question,
        model::{DeliveryStatus, MAX_TEXT_CHARS, Sender, sanitize_text},
        store::ReplyInput,
    },
};

pub(super) async fn handle_interaction(
    app: &Shared,
    snap: &GatewaySnapshot,
    ready_app_id: Option<&str>,
    inter: DiscordInteraction,
    stop: &CancellationToken,
) {
    // Type 3 = Message Component (button click).
    if inter.kind != 3 {
        return;
    }
    let Some(actor) = inter.actor() else {
        return;
    };
    if actor.bot {
        return;
    }
    let Some(channel_id) =
        inter.channel_id.as_deref().or_else(|| inter.message.as_ref().map(|m| m.channel_id.as_str()))
    else {
        return;
    };
    let Some(principal) = app.discord.principal_for_authorized_sender(channel_id, &actor.id) else {
        return;
    };
    let test_base = app.discord.test_api_base();
    let Some(raw_id) = inter.data.as_ref().and_then(|d| d.custom_id.as_deref()) else {
        let _ = api::respond_interaction(
            &inter.id,
            &inter.token,
            InteractionResponse::EphemeralMessage("Invalid action.".to_owned()),
            test_base.as_deref(),
            stop,
        )
        .await;
        return;
    };
    let Some(tok) = raw_id.strip_prefix(CALLBACK_PREFIX) else {
        let _ = api::respond_interaction(
            &inter.id,
            &inter.token,
            InteractionResponse::EphemeralMessage("Unknown action.".to_owned()),
            test_base.as_deref(),
            stop,
        )
        .await;
        return;
    };
    let (tok, action) = tok.split_once(':').map_or((tok, None), |(tok, action)| (tok, Some(action)));
    let Some(target) = app.discord.lookup_callback_token(tok) else {
        let _ = api::respond_interaction(
            &inter.id,
            &inter.token,
            InteractionResponse::EphemeralMessage("Action expired.".to_owned()),
            test_base.as_deref(),
            stop,
        )
        .await;
        return;
    };
    // Bind callback tokens strictly to the channel they were minted for.
    if target.channel_id != channel_id {
        return;
    }

    if action.is_none()
        && let Ok(thread) = app.direct.get_thread(&target.thread_id)
    {
        let expected_cid = format!("dc_choice_{}", target.token);
        let answered_by_other = thread.messages.iter().any(|m| {
            m.sender == Sender::User
                && m.in_reply_to.as_deref() == Some(target.direct_message_id.as_str())
                && m.client_message_id.as_deref() != Some(expected_cid.as_str())
                && m.delivery.as_ref().is_some_and(|d| d.status == DeliveryStatus::Delivered)
        });
        if answered_by_other {
            let _ = api::respond_interaction(
                &inter.id,
                &inter.token,
                InteractionResponse::UpdateClearComponents,
                test_base.as_deref(),
                stop,
            )
            .await;
            return;
        }
    }

    // Acknowledge immediately within Discord's 3-second deadline before calling OpenCode.
    let _ = api::respond_interaction(
        &inter.id,
        &inter.token,
        InteractionResponse::DeferredUpdateMessage,
        test_base.as_deref(),
        stop,
    )
    .await;

    let app_id = inter.application_id.as_deref().or(ready_app_id).or(snap.bot_id.as_deref());
    if let Some(action) = action {
        let message_id = inter.message.as_ref().map(|m| m.id.as_str());
        let notice = forms::press(app, &snap.bot_token, &principal, &target, action, message_id, stop).await;
        if let (Some(aid), Some(notice)) = (app_id, notice) {
            let _ = api::send_interaction_followup(aid, &inter.token, &notice, test_base.as_deref(), stop).await;
        }
        return;
    }

    let input = ReplyInput {
        thread_id: target.thread_id.clone(),
        text: target.choice_label.clone(),
        in_reply_to: Some(target.direct_message_id.clone()),
        choice_id: Some(target.choice_id.clone()),
        source_ref: target.source_ref.clone(),
        client_message_id: format!("dc_choice_{}", target.token),
        device_id: Some(format!("discord:{}", actor.id)),
    };
    match crate::direct::submit_user_reply(app, &principal, input).await {
        Ok(outcome) => {
            let delivered = outcome.message.delivery.as_ref().is_some_and(|d| d.status == DeliveryStatus::Delivered);
            if delivered {
                if let Some(msg) = inter.message.as_ref() {
                    let _ =
                        api::clear_message_components(&snap.bot_token, channel_id, &msg.id, test_base.as_deref(), stop)
                            .await;
                }
            } else if let Some(aid) = app_id {
                let _ = api::send_interaction_followup(
                    aid,
                    &inter.token,
                    "Could not deliver reply; try again.",
                    test_base.as_deref(),
                    stop,
                )
                .await;
            }
        }
        Err(_) => {
            if let Some(aid) = app_id {
                let _ = api::send_interaction_followup(
                    aid,
                    &inter.token,
                    "Could not deliver reply.",
                    test_base.as_deref(),
                    stop,
                )
                .await;
            }
        }
    }
}

pub(super) async fn handle_message(
    app: &Shared,
    snap: &GatewaySnapshot,
    msg: DiscordMessage,
    stop: &CancellationToken,
) {
    if msg.author.bot || msg.webhook_id.is_some() || snap.bot_id.as_deref() == Some(msg.author.id.as_str()) {
        return;
    }
    let cleaned = strip_bot_mention(&msg.content, snap.bot_id.as_deref());
    if cleaned.is_empty() {
        return;
    }
    let token = &snap.bot_token;
    let test_base = app.discord.test_api_base();

    // 1. Check one-time pairing (`!pair <CODE>`, `/pair <CODE>`, `pair <CODE>`, or raw `CN-...` when active).
    let allow_raw = app.discord.has_active_pairing(now_ms());
    if let Some(normalized_code) = parse_pairing_command(cleaned, allow_raw) {
        let channel_type = if msg.guild_id.is_some() { "guild_text" } else { "dm" };
        let channel = PairedChannel {
            channel_id: msg.channel_id.clone(),
            channel_type: channel_type.to_owned(),
            guild_id: msg.guild_id.clone(),
            name: None,
            paired_by_user_id: msg.author.id.clone(),
            paired_by_username: sanitize_label(&msg.author.username),
            paired_at: now_ms(),
        };
        match app.discord.try_complete_pairing_at_epoch(Some(snap.epoch), &normalized_code, channel, now_ms()) {
            Ok(PairingOutcome::Paired(_)) => {
                emit_status_updated(app);
                let _ = api::send_message(
                    token,
                    SendMessageParams {
                        channel_id: &msg.channel_id,
                        content: "Paired with CodeNomad Direct channel.",
                        reply_to_message_id: Some(&msg.id),
                        buttons: &[],
                    },
                    test_base.as_deref(),
                    stop,
                )
                .await;
            }
            Ok(PairingOutcome::TooManyChannels) => {
                let _ = api::send_message(
                    token,
                    SendMessageParams {
                        channel_id: &msg.channel_id,
                        content: "Pairing limit reached. Unpair an existing channel in CodeNomad first.",
                        reply_to_message_id: Some(&msg.id),
                        buttons: &[],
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

    // 2. Enforce strict paired-channel AND paired-user authorization before reading or writing Direct state.
    let Some(principal) = app.discord.principal_for_authorized_sender(&msg.channel_id, &msg.author.id) else {
        return;
    };

    // 3. Handle paired bridge commands (`!unpair`, `/unpair`, `!threads`, `/threads`).
    if let Some(cmd) = parse_bridge_command(cleaned) {
        match cmd.as_str() {
            "threads" => {
                let summary = format_thread_list(app);
                let _ = api::send_message(
                    token,
                    SendMessageParams {
                        channel_id: &msg.channel_id,
                        content: &summary,
                        reply_to_message_id: Some(&msg.id),
                        buttons: &[],
                    },
                    test_base.as_deref(),
                    stop,
                )
                .await;
            }
            "unpair" => {
                if app.discord.unpair_channel(&msg.channel_id, now_ms()).is_ok() {
                    emit_status_updated(app);
                    let _ = api::send_message(
                        token,
                        SendMessageParams {
                            channel_id: &msg.channel_id,
                            content: "Unpaired from CodeNomad Direct channel.",
                            reply_to_message_id: Some(&msg.id),
                            buttons: &[],
                        },
                        test_base.as_deref(),
                        stop,
                    )
                    .await;
                }
            }
            _ => {}
        }
        return;
    }

    // 4. Route inbound reply fail-closed to a canonical Direct thread.
    let ref_msg_id = msg.message_reference.as_ref().and_then(|r| r.message_id.as_deref());
    let ref_channel_id = msg.message_reference.as_ref().and_then(|r| r.channel_id.as_deref());
    let route = verify_unique_active_target(
        app,
        &msg.channel_id,
        app.discord.resolve_inbound_route(&msg.channel_id, ref_channel_id, ref_msg_id),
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
                    channel_id: &msg.channel_id,
                    content: "Reply directly to a specific CodeNomad message so your answer reaches the right thread.",
                    reply_to_message_id: Some(&msg.id),
                    buttons: &[],
                },
                test_base.as_deref(),
                stop,
            )
            .await;
            return;
        }
    };

    if forms::typed(app, &principal, &thread_id, in_reply_to.as_deref(), cleaned, &msg.id, stop).await {
        return;
    }
    if in_reply_to.is_none()
        && let Ok(thread) = app.direct.get_thread(&thread_id)
        && let Some(q) = latest_unanswered_question(&thread)
    {
        in_reply_to = Some(q.id.clone());
        source_ref = q.source_ref.clone();
    }

    let Ok(clean_text) = sanitize_text(cleaned, MAX_TEXT_CHARS) else {
        let _ = api::send_message(
            token,
            SendMessageParams {
                channel_id: &msg.channel_id,
                content: "Message is empty or exceeds the maximum reply length.",
                reply_to_message_id: Some(&msg.id),
                buttons: &[],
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
        client_message_id: format!("dc_msg_{}_{}", msg.channel_id, msg.id),
        device_id: Some(format!("discord:{}", msg.author.id)),
    };
    match crate::direct::submit_user_reply(app, &principal, input).await {
        Ok(outcome) => {
            let delivered = outcome.message.delivery.as_ref().is_some_and(|d| d.status == DeliveryStatus::Delivered);
            if !delivered {
                let _ = api::send_message(
                    token,
                    SendMessageParams {
                        channel_id: &msg.channel_id,
                        content: "Could not deliver reply to the session. Check CodeNomad and try again.",
                        reply_to_message_id: Some(&msg.id),
                        buttons: &[],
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
                    channel_id: &msg.channel_id,
                    content: "Could not deliver reply to the thread.",
                    reply_to_message_id: Some(&msg.id),
                    buttons: &[],
                },
                test_base.as_deref(),
                stop,
            )
            .await;
        }
    }
}

/// Fail-closed verification that a non-reply route (`SoleMirroredThread` or `DedicatedBinding`)
/// still maps uniquely to `thread_id` among active Direct threads.
fn verify_unique_active_target(app: &Shared, channel_id: &str, route: InboundRoute) -> InboundRoute {
    let candidate = match &route {
        InboundRoute::SoleMirroredThread { thread_id } | InboundRoute::DedicatedBinding { thread_id } => {
            Some(thread_id.as_str())
        }
        InboundRoute::ExactMessage { .. } | InboundRoute::Ambiguous => None,
    };
    let Some(expected_tid) = candidate else {
        return route;
    };
    let Ok(summaries) = app.direct.list_summaries() else {
        return InboundRoute::Ambiguous;
    };
    let matching: Vec<&str> = summaries
        .iter()
        .filter(|s| app.discord.resolve_outbound_target(&s.id).is_some_and(|t| t.channel_id == channel_id))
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
    truncate_chars(&lines.join("\n"), DISCORD_TEXT_CHAR_LIMIT)
}
