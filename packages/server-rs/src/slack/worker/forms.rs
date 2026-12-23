//! Question forms in Slack: the shared dialogue drawn as one message with Block Kit buttons.
use tokio_util::sync::CancellationToken;

use super::emit_status_updated;
use crate::{
    Shared,
    auth::Principal,
    direct::{
        form_chat::{self, Chat, Screen},
        model::{DirectMessage, DirectThread, FormCard, FormStatus},
    },
    slack::{
        api::{self, ActionButton, ApiError, PostMessageParams},
        model::SLACK_TEXT_CHAR_LIMIT,
        store::{CallbackTarget, MirroredMessage, OutboundTarget, random_callback_token},
    },
};

const CHAT: Chat = Chat { name: "slack", text_limit: SLACK_TEXT_CHAR_LIMIT };

fn buttons(token: &str, screen: &Screen) -> Vec<ActionButton> {
    let button =
        |b: &form_chat::Button| ActionButton { label: b.label.clone(), token: format!("{token}:{}", b.action) };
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
        if !app.slack.is_direct_message_mirrored(&thread.id, &message.id) {
            post(app, target, thread, message, &screen, stop).await;
        }
    } else if let Some(sent) = app.slack.mirrored_message(&thread.id, &message.id) {
        let base = app.slack.test_api_base();
        let (channel, ts) = (&sent.channel_id, &sent.message_ts);
        let _ = api::update_message(&target.bot_token, channel, ts, &screen.text, &[], base.as_deref(), stop).await;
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
            thread_ts: target.thread_ts.clone(),
            thread_id: thread.id.clone(),
            direct_message_id: message.id.clone(),
            choice_id: String::new(),
            choice_label: String::new(),
            source_ref: None,
        };
        if !matches!(app.slack.register_callback_tokens(target.epoch, &target.channel_id, vec![callback]), Ok(true)) {
            return false;
        }
    }
    let params = PostMessageParams {
        channel_id: &target.channel_id,
        thread_ts: target.thread_ts.as_deref(),
        text: &screen.text,
        buttons: &buttons(&token, screen),
    };
    match api::post_message(&target.bot_token, params, app.slack.test_api_base().as_deref(), stop).await {
        Ok(posted) => {
            let entry = MirroredMessage {
                channel_id: target.channel_id.clone(),
                message_ts: posted.ts,
                thread_ts: target.thread_ts.clone(),
                thread_id: thread.id.clone(),
                direct_message_id: message.id.clone(),
                is_agent: true,
                source_ref: None,
            };
            let _ = app.slack.record_mirrored_message(target.epoch, entry);
            true
        }
        Err(err) => {
            app.slack.remove_callback_tokens(&[token]);
            if err != ApiError::Cancelled && app.slack.set_last_error_for_epoch(target.epoch, Some(err.summary())) {
                emit_status_updated(app);
            }
            false
        }
    }
}

pub(super) async fn press(
    app: &Shared,
    bot_token: &str,
    principal: &Principal,
    callback: &CallbackTarget,
    action: &str,
    message_ts: &str,
    stop: &CancellationToken,
) {
    let base = app.slack.test_api_base();
    let Ok(thread) = app.direct.get_thread(&callback.thread_id) else { return };
    let card = thread.messages.iter().find(|m| m.id == callback.direct_message_id).and_then(|m| m.form.as_ref());
    let Some(form) = card else { return };
    let channel = &callback.channel_id;
    let turn = form_chat::press(app, principal, CHAT, &thread, form, action).await;
    if let Some(notice) = &turn.notice {
        let thread_ts = callback.thread_ts.as_deref();
        let params = PostMessageParams { channel_id: channel, thread_ts, text: notice, buttons: &[] };
        let _ = api::post_message(bot_token, params, base.as_deref(), stop).await;
    }
    if let Some(screen) = &turn.screen {
        let (keys, text) = (buttons(&callback.token, screen), &screen.text);
        if api::update_message(bot_token, channel, message_ts, text, &keys, base.as_deref(), stop).await.is_err() {
            form_chat::undo(app, CHAT, form, turn);
        }
    }
}

/// Handles a message typed as the answer of a question; `false` leaves it to the conversation.
pub(super) async fn typed(
    app: &Shared,
    principal: &Principal,
    thread_id: &str,
    in_reply_to: Option<&str>,
    text: &str,
    reply_thread_ts: Option<&str>,
    stop: &CancellationToken,
) -> bool {
    let Ok(thread) = app.direct.get_thread(thread_id) else { return false };
    let shown = |id: &str| app.slack.mirrored_message(thread_id, id).is_some();
    let Some((message, form)) = form_chat::awaiting_text(app, CHAT, &thread, in_reply_to, shown) else { return false };
    let Some(target) = app.slack.resolve_outbound_target(thread_id) else { return false };
    let shown = form_chat::screen(app, CHAT, &thread, form);
    let turn = form_chat::type_text(app, principal, CHAT, &thread, form, text).await;
    let base = app.slack.test_api_base();
    if let Some(notice) = &turn.notice {
        let params = PostMessageParams {
            channel_id: &target.channel_id,
            thread_ts: reply_thread_ts,
            text: notice,
            buttons: &[],
        };
        let _ = api::post_message(&target.bot_token, params, base.as_deref(), stop).await;
    } else if let Some(screen) = &turn.screen {
        // The next question goes below the answer instead of changing a message above it.
        let old = app.slack.mirrored_message(thread_id, &message.id);
        if !post(app, &target, &thread, message, screen, stop).await {
            form_chat::undo(app, CHAT, form, turn);
        } else if let Some(old) = old {
            let (channel, ts) = (&old.channel_id, &old.message_ts);
            let _ = api::update_message(&target.bot_token, channel, ts, &shown.text, &[], base.as_deref(), stop).await;
        }
    }
    true
}
