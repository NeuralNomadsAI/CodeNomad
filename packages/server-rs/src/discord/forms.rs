//! Question forms in Discord: the shared dialogue drawn as one message with buttons.
use tokio_util::sync::CancellationToken;

use super::{
    api::{self, ActionButton, ApiError, SendMessageParams},
    model::DISCORD_TEXT_CHAR_LIMIT,
    store::{CallbackTarget, MirroredMessage, OutboundTarget, random_callback_token},
    worker::CALLBACK_PREFIX,
};
use crate::{
    Shared,
    auth::Principal,
    direct::{
        form_chat::{self, Chat, Screen},
        model::{DirectMessage, DirectThread, FormCard, FormStatus},
    },
};

const CHAT: Chat = Chat { name: "discord", text_limit: DISCORD_TEXT_CHAR_LIMIT };

fn buttons(token: &str, screen: &Screen) -> Vec<ActionButton> {
    let button = |b: &form_chat::Button| ActionButton {
        label: b.label.clone(),
        custom_id: format!("{CALLBACK_PREFIX}{token}:{}", b.action),
    };
    screen.buttons.iter().map(button).collect()
}

/// Sends a new question, or closes the message of a settled one.
pub(super) async fn mirror(
    app: &Shared,
    target: &OutboundTarget,
    thread: &DirectThread,
    message: &DirectMessage,
    form: &FormCard,
    stop: &CancellationToken,
) {
    let screen = form_chat::screen(app, CHAT, thread, form);
    if form.status == FormStatus::Pending {
        if !app.discord.is_direct_message_mirrored(&thread.id, &message.id) {
            post(app, target, thread, message, &screen, stop).await;
        }
    } else if let Some(sent) = app.discord.mirrored_message(&thread.id, &message.id) {
        let base = app.discord.test_api_base();
        let (channel, id) = (&sent.channel_id, &sent.discord_message_id);
        let _ = api::edit_message(&target.bot_token, channel, id, &screen.text, &[], base.as_deref(), stop).await;
    }
}

/// Whether the chat now shows the question.
async fn post(
    app: &Shared,
    target: &OutboundTarget,
    thread: &DirectThread,
    message: &DirectMessage,
    screen: &Screen,
    stop: &CancellationToken,
) -> bool {
    let Ok(token) = random_callback_token() else { return false };
    if !screen.buttons.is_empty() {
        let callback = CallbackTarget {
            token: token.clone(),
            channel_id: target.channel_id.clone(),
            thread_id: thread.id.clone(),
            direct_message_id: message.id.clone(),
            choice_id: String::new(),
            choice_label: String::new(),
            source_ref: None,
        };
        if !matches!(app.discord.register_callback_tokens(target.epoch, &target.channel_id, vec![callback]), Ok(true)) {
            return false;
        }
    }
    let params = SendMessageParams {
        channel_id: &target.channel_id,
        content: &screen.text,
        reply_to_message_id: None,
        buttons: &buttons(&token, screen),
    };
    match api::send_message(&target.bot_token, params, app.discord.test_api_base().as_deref(), stop).await {
        Ok(sent) => {
            let entry = MirroredMessage {
                channel_id: target.channel_id.clone(),
                discord_message_id: sent.id,
                thread_id: thread.id.clone(),
                direct_message_id: message.id.clone(),
                is_agent: true,
                source_ref: None,
            };
            let _ = app.discord.record_mirrored_message(target.epoch, entry);
            true
        }
        Err(err) => {
            app.discord.remove_callback_tokens(&[token]);
            if err != ApiError::Cancelled {
                app.discord.set_last_error_for_epoch(target.epoch, Some(err.summary()));
            }
            false
        }
    }
}

/// Applies a press already acknowledged to Discord, and returns the notice to show.
pub(super) async fn press(
    app: &Shared,
    bot_token: &str,
    principal: &Principal,
    callback: &CallbackTarget,
    action: &str,
    message_id: Option<&str>,
    stop: &CancellationToken,
) -> Option<String> {
    let thread = app.direct.get_thread(&callback.thread_id).ok()?;
    let form = thread.messages.iter().find(|m| m.id == callback.direct_message_id)?.form.as_ref()?;
    let turn = form_chat::press(app, principal, CHAT, &thread, form, action).await;
    let notice = turn.notice.clone();
    if let (Some(screen), Some(id)) = (&turn.screen, message_id) {
        let (keys, channel) = (buttons(&callback.token, screen), &callback.channel_id);
        let base = app.discord.test_api_base();
        if api::edit_message(bot_token, channel, id, &screen.text, &keys, base.as_deref(), stop).await.is_err() {
            form_chat::undo(app, CHAT, form, turn);
        }
    }
    notice
}

/// Handles a message typed as the answer of a question; `false` leaves it to the conversation.
pub(super) async fn typed(
    app: &Shared,
    principal: &Principal,
    thread_id: &str,
    in_reply_to: Option<&str>,
    text: &str,
    reply_to: &str,
    stop: &CancellationToken,
) -> bool {
    let Ok(thread) = app.direct.get_thread(thread_id) else { return false };
    let shown = |id: &str| app.discord.mirrored_message(thread_id, id).is_some();
    let Some((message, form)) = form_chat::awaiting_text(app, CHAT, &thread, in_reply_to, shown) else { return false };
    let Some(target) = app.discord.resolve_outbound_target(thread_id) else { return false };
    let turn = form_chat::type_text(app, principal, CHAT, &thread, form, text).await;
    let base = app.discord.test_api_base();
    if let Some(notice) = &turn.notice {
        let params = SendMessageParams {
            channel_id: &target.channel_id,
            content: notice,
            reply_to_message_id: Some(reply_to),
            buttons: &[],
        };
        let _ = api::send_message(&target.bot_token, params, base.as_deref(), stop).await;
    } else if let Some(screen) = &turn.screen {
        // The next question goes below the answer instead of changing a message above it.
        let old = app.discord.mirrored_message(thread_id, &message.id);
        if !post(app, &target, &thread, message, screen, stop).await {
            form_chat::undo(app, CHAT, form, turn);
        } else if let Some(old) = old {
            let (channel, id) = (&old.channel_id, &old.discord_message_id);
            let _ = api::clear_message_components(&target.bot_token, channel, id, base.as_deref(), stop).await;
        }
    }
    true
}
