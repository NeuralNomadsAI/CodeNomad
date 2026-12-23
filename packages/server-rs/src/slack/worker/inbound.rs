//! Sequential inbound event processor for the native Slack Socket Mode bridge:
//! enforces one-time pairing, strict paired DM + user authorization, fail-closed thread
//! routing, Block Kit button actions, epoch fencing, and Direct reply delivery/guards.
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::{emit_status_updated, forms};
use crate::{
    Shared,
    direct::{
        form_chat::latest_unanswered_question,
        model::{DeliveryStatus, MAX_TEXT_CHARS, Sender, sanitize_text},
        store::ReplyInput,
    },
    slack::{
        api::{self, PostMessageParams},
        model::{
            PairedChannel, SLACK_TEXT_CHAR_LIMIT, is_threads_command, is_unpair_command, now_ms, parse_pairing_command,
            parse_raw_pairing_code, truncate_chars,
        },
        socket::SocketInboundEvent,
        store::{InboundRoute, PairingOutcome, SocketSnapshot},
    },
};

pub(super) async fn inbound_loop(
    app: Shared,
    mut rx: mpsc::Receiver<(SocketSnapshot, SocketInboundEvent)>,
    stop: CancellationToken,
) {
    loop {
        let item = tokio::select! {
            biased;
            _ = stop.cancelled() => break,
            msg = rx.recv() => match msg {
                Some(item) => item,
                None => break,
            },
        };
        let (snap, event) = item;
        if stop.is_cancelled() || app.slack.config_epoch() != snap.epoch {
            continue;
        }
        match event {
            SocketInboundEvent::ImMessage { team_id, channel_id, user_id, text, ts, thread_ts } => {
                if !team_id_matches(team_id.as_deref(), snap.team_id.as_deref()) {
                    continue;
                }
                handle_im_message(&app, &snap, team_id, channel_id, user_id, text, ts, thread_ts, &stop).await;
            }
            SocketInboundEvent::BlockAction {
                team_id,
                channel_id,
                user_id,
                message_ts,
                thread_ts,
                message_text,
                token,
            } => {
                if !team_id_matches(team_id.as_deref(), snap.team_id.as_deref()) {
                    continue;
                }
                handle_block_action(
                    &app,
                    &snap,
                    channel_id,
                    user_id,
                    message_ts,
                    thread_ts,
                    message_text,
                    token,
                    &stop,
                )
                .await;
            }
        }
    }
}

fn team_id_matches(event_team: Option<&str>, configured_team: Option<&str>) -> bool {
    match (event_team, configured_team) {
        (Some(ev), Some(cfg)) => ev == cfg,
        _ => true,
    }
}

#[allow(clippy::too_many_arguments)]
async fn handle_im_message(
    app: &Shared,
    snap: &SocketSnapshot,
    team_id: Option<String>,
    channel_id: String,
    user_id: String,
    text: String,
    ts: String,
    thread_ts: Option<String>,
    stop: &CancellationToken,
) {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return;
    }
    let test_base = app.slack.test_api_base();
    let now = now_ms();

    // 1. Check one-time pairing (`pair <CODE>`, `/pair <CODE>`, or raw `<CODE>` when active challenge exists).
    let pairing_code = parse_pairing_command(trimmed).or_else(|| {
        if !app.slack.has_active_pairing(now) {
            return None;
        }
        let code = parse_raw_pairing_code(trimmed)?;
        // For already-paired DMs, only treat raw text as a pairing code when it matches the generated
        // `CN` 12-character format so normal chat replies during a pairing window don't burn attempts.
        if !app.slack.is_channel_paired(&channel_id) || (code.starts_with("CN") && code.len() == 12) {
            Some(code)
        } else {
            None
        }
    });

    if let Some(normalized_code) = pairing_code {
        let resolved_team = team_id.or_else(|| snap.team_id.clone()).unwrap_or_default();
        let paired = PairedChannel {
            channel_id: channel_id.clone(),
            team_id: resolved_team,
            team_name: snap.team_name.clone(),
            paired_by_user_id: user_id.clone(),
            label: None,
            paired_at: now,
        };
        match app.slack.try_complete_pairing_at_epoch(Some(snap.epoch), &normalized_code, paired, now) {
            Ok(PairingOutcome::Paired(_)) => {
                emit_status_updated(app);
                let _ = api::post_message(
                    &snap.bot_token,
                    PostMessageParams {
                        channel_id: &channel_id,
                        thread_ts: thread_ts.as_deref(),
                        text: "Paired with CodeNomad Direct channel.",
                        buttons: &[],
                    },
                    test_base.as_deref(),
                    stop,
                )
                .await;
                return;
            }
            Ok(PairingOutcome::TooManyChannels) => {
                let _ = api::post_message(
                    &snap.bot_token,
                    PostMessageParams {
                        channel_id: &channel_id,
                        thread_ts: thread_ts.as_deref(),
                        text: "Pairing limit reached. Unpair an existing Slack DM in CodeNomad first.",
                        buttons: &[],
                    },
                    test_base.as_deref(),
                    stop,
                )
                .await;
                return;
            }
            Ok(PairingOutcome::NoChallenge | PairingOutcome::InvalidOrExpired) | Err(_) => {
                if parse_pairing_command(trimmed).is_some() || !app.slack.is_channel_paired(&channel_id) {
                    return;
                }
            }
        }
    }

    // 2. Enforce strict paired-DM AND paired-user authorization before reading or writing Direct state.
    let Some(principal) = app.slack.principal_for_authorized_sender(&channel_id, &user_id) else {
        return;
    };

    // 3. Handle paired commands (`unpair`, `/unpair`, `/threads`).
    if is_unpair_command(trimmed) {
        if app.slack.unpair_channel(&channel_id, now_ms()).is_ok() {
            emit_status_updated(app);
            let _ = api::post_message(
                &snap.bot_token,
                PostMessageParams {
                    channel_id: &channel_id,
                    thread_ts: thread_ts.as_deref(),
                    text: "Unpaired from CodeNomad Direct channel.",
                    buttons: &[],
                },
                test_base.as_deref(),
                stop,
            )
            .await;
        }
        return;
    }
    if is_threads_command(trimmed) {
        let summary = format_thread_list(app);
        let _ = api::post_message(
            &snap.bot_token,
            PostMessageParams {
                channel_id: &channel_id,
                thread_ts: thread_ts.as_deref(),
                text: &summary,
                buttons: &[],
            },
            test_base.as_deref(),
            stop,
        )
        .await;
        return;
    }

    // 4. Route inbound reply fail-closed to a canonical Direct thread.
    let route = verify_unique_active_target(
        app,
        &channel_id,
        thread_ts.as_deref(),
        app.slack.resolve_inbound_route(&channel_id, thread_ts.as_deref()),
    );
    let (thread_id, mut in_reply_to, mut source_ref) = match route {
        InboundRoute::ExactMessage { thread_id, in_reply_to, source_ref } => (thread_id, in_reply_to, source_ref),
        InboundRoute::DedicatedBinding { thread_id } | InboundRoute::SoleMirroredThread { thread_id } => {
            (thread_id, None, None)
        }
        InboundRoute::Ambiguous => {
            let _ = api::post_message(
                &snap.bot_token,
                PostMessageParams {
                    channel_id: &channel_id,
                    thread_ts: thread_ts.as_deref(),
                    text: "Reply inside the agent's Slack thread so your answer reaches the right Direct thread.",
                    buttons: &[],
                },
                test_base.as_deref(),
                stop,
            )
            .await;
            return;
        }
    };

    let reply_ts = thread_ts.as_deref();
    if forms::typed(app, &principal, &thread_id, in_reply_to.as_deref(), trimmed, reply_ts, stop).await {
        return;
    }
    if in_reply_to.is_none()
        && let Ok(thread) = app.direct.get_thread(&thread_id)
        && let Some(q) = latest_unanswered_question(&thread)
    {
        in_reply_to = Some(q.id.clone());
        source_ref = q.source_ref.clone();
    }

    let Ok(clean_text) = sanitize_text(trimmed, MAX_TEXT_CHARS) else {
        let _ = api::post_message(
            &snap.bot_token,
            PostMessageParams {
                channel_id: &channel_id,
                thread_ts: thread_ts.as_deref(),
                text: "Message is empty or exceeds the maximum reply length.",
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
        client_message_id: format!("sl_msg_{channel_id}_{ts}"),
        device_id: Some(format!("slack:{user_id}")),
    };
    match crate::direct::submit_user_reply(app, &principal, input).await {
        Ok(outcome) => {
            let delivered = outcome.message.delivery.as_ref().is_some_and(|d| d.status == DeliveryStatus::Delivered);
            if !delivered {
                let _ = api::post_message(
                    &snap.bot_token,
                    PostMessageParams {
                        channel_id: &channel_id,
                        thread_ts: thread_ts.as_deref(),
                        text: "Could not deliver reply to the session. Check CodeNomad and try again.",
                        buttons: &[],
                    },
                    test_base.as_deref(),
                    stop,
                )
                .await;
            }
        }
        Err(_) => {
            let _ = api::post_message(
                &snap.bot_token,
                PostMessageParams {
                    channel_id: &channel_id,
                    thread_ts: thread_ts.as_deref(),
                    text: "Could not deliver reply to the thread.",
                    buttons: &[],
                },
                test_base.as_deref(),
                stop,
            )
            .await;
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn handle_block_action(
    app: &Shared,
    snap: &SocketSnapshot,
    channel_id: String,
    user_id: String,
    message_ts: String,
    thread_ts: Option<String>,
    message_text: Option<String>,
    token: String,
    stop: &CancellationToken,
) {
    let Some(principal) = app.slack.principal_for_authorized_sender(&channel_id, &user_id) else {
        return;
    };
    let (tok, action) = token.split_once(':').map_or((token.as_str(), None), |(tok, action)| (tok, Some(action)));
    let Some(target) = app.slack.lookup_callback_token(tok) else {
        return;
    };
    // Strictly verify the callback token's `(channel_id, thread_ts)` binding.
    if target.channel_id != channel_id || target.thread_ts != thread_ts {
        return;
    }
    if let Some(action) = action {
        forms::press(app, &snap.bot_token, &principal, &target, action, &message_ts, stop).await;
        return;
    }

    let test_base = app.slack.test_api_base();
    let updated_text = message_text.unwrap_or_else(|| target.choice_label.clone());

    if let Ok(thread) = app.direct.get_thread(&target.thread_id) {
        let expected_cid = format!("sl_choice_{}", target.token);
        let answered_by_other = thread.messages.iter().any(|m| {
            m.sender == Sender::User
                && m.in_reply_to.as_deref() == Some(target.direct_message_id.as_str())
                && m.client_message_id.as_deref() != Some(expected_cid.as_str())
                && m.delivery.as_ref().is_some_and(|d| d.status == DeliveryStatus::Delivered)
        });
        if answered_by_other {
            let _ = api::update_message(
                &snap.bot_token,
                &channel_id,
                &message_ts,
                &updated_text,
                &[],
                test_base.as_deref(),
                stop,
            )
            .await;
            return;
        }
    }

    let input = ReplyInput {
        thread_id: target.thread_id.clone(),
        text: target.choice_label.clone(),
        in_reply_to: Some(target.direct_message_id.clone()),
        choice_id: Some(target.choice_id.clone()),
        source_ref: target.source_ref.clone(),
        client_message_id: format!("sl_choice_{}", target.token),
        device_id: Some(format!("slack:{user_id}")),
    };
    if let Ok(outcome) = crate::direct::submit_user_reply(app, &principal, input).await
        && outcome.message.delivery.as_ref().is_some_and(|d| d.status == DeliveryStatus::Delivered)
    {
        let _ = api::update_message(
            &snap.bot_token,
            &channel_id,
            &message_ts,
            &updated_text,
            &[],
            test_base.as_deref(),
            stop,
        )
        .await;
    }
}

/// Fail-closed verification that a non-exact reply (`SoleMirroredThread`, or DM-root
/// `DedicatedBinding`) still maps uniquely to `thread_id` among active Direct threads.
fn verify_unique_active_target(
    app: &Shared,
    channel_id: &str,
    thread_ts: Option<&str>,
    route: InboundRoute,
) -> InboundRoute {
    let candidate = match &route {
        InboundRoute::SoleMirroredThread { thread_id } => Some(thread_id.as_str()),
        InboundRoute::DedicatedBinding { thread_id } if thread_ts.is_none() => Some(thread_id.as_str()),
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
            app.slack
                .resolve_outbound_target(&s.id)
                .is_some_and(|t| t.channel_id == channel_id && t.thread_ts.as_deref() == thread_ts)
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
    truncate_chars(&lines.join("\n"), SLACK_TEXT_CHAR_LIMIT)
}
