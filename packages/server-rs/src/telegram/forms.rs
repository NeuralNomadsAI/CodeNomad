//! Question forms in Telegram: the shared dialogue drawn as one message with inline buttons.
use tokio_util::sync::CancellationToken;

use super::{
    api::{self, ApiError, InlineButton, SendMessageParams},
    model::TELEGRAM_TEXT_UTF16_LIMIT,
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

const CHAT: Chat = Chat { name: "telegram", text_limit: TELEGRAM_TEXT_UTF16_LIMIT };

fn keyboard(token: &str, screen: &Screen) -> Vec<Vec<InlineButton>> {
    let button = |b: &form_chat::Button| InlineButton {
        text: b.label.clone(),
        callback_data: format!("{CALLBACK_PREFIX}{token}:{}", b.action),
    };
    screen.buttons.iter().map(|b| vec![button(b)]).collect()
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
        if !app.telegram.is_direct_message_mirrored(&thread.id, &message.id) {
            post(app, target, thread, message, &screen, stop).await;
        }
    } else if let Some(sent) = app.telegram.mirrored_message(&thread.id, &message.id) {
        let base = app.telegram.test_api_base();
        let (chat, id) = (sent.chat_id, sent.telegram_message_id);
        let _ = api::edit_message(&target.bot_token, chat, id, &screen.text, Vec::new(), base.as_deref(), stop).await;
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
            chat_id: target.chat_id,
            message_thread_id: target.message_thread_id,
            thread_id: thread.id.clone(),
            direct_message_id: message.id.clone(),
            choice_id: String::new(),
            choice_label: String::new(),
            source_ref: None,
        };
        if !matches!(app.telegram.register_callback_tokens(target.epoch, target.chat_id, vec![callback]), Ok(true)) {
            return false;
        }
    }
    let params = SendMessageParams {
        chat_id: target.chat_id,
        message_thread_id: target.message_thread_id,
        text: &screen.text,
        reply_to_message_id: None,
        inline_keyboard: keyboard(&token, screen),
    };
    match api::send_message(&target.bot_token, params, app.telegram.test_api_base().as_deref(), stop).await {
        Ok(sent) => {
            let entry = MirroredMessage {
                chat_id: target.chat_id,
                telegram_message_id: sent.message_id,
                message_thread_id: target.message_thread_id,
                thread_id: thread.id.clone(),
                direct_message_id: message.id.clone(),
                is_agent: true,
                source_ref: None,
            };
            let _ = app.telegram.record_mirrored_message(target.epoch, entry);
            true
        }
        Err(err) => {
            app.telegram.remove_callback_tokens(&[token]);
            if err != ApiError::Cancelled {
                app.telegram.set_last_error_for_epoch(target.epoch, Some(err.summary()));
            }
            false
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn press(
    app: &Shared,
    bot_token: &str,
    principal: &Principal,
    callback: &CallbackTarget,
    action: &str,
    callback_id: &str,
    message_id: i64,
    stop: &CancellationToken,
) {
    let base = app.telegram.test_api_base();
    let Ok(thread) = app.direct.get_thread(&callback.thread_id) else { return };
    let card = thread.messages.iter().find(|m| m.id == callback.direct_message_id).and_then(|m| m.form.as_ref());
    let Some(form) = card else { return };
    let turn = form_chat::press(app, principal, CHAT, &thread, form, action).await;
    let _ = api::answer_callback_query(bot_token, callback_id, turn.notice.as_deref(), base.as_deref(), stop).await;
    if let Some(screen) = &turn.screen {
        let keys = keyboard(&callback.token, screen);
        let chat = callback.chat_id;
        let edited = api::edit_message(bot_token, chat, message_id, &screen.text, keys, base.as_deref(), stop).await;
        if edited.is_err() {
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
    reply_to: i64,
    stop: &CancellationToken,
) -> bool {
    let Ok(thread) = app.direct.get_thread(thread_id) else { return false };
    let shown = |id: &str| app.telegram.mirrored_message(thread_id, id).is_some();
    let Some((message, form)) = form_chat::awaiting_text(app, CHAT, &thread, in_reply_to, shown) else { return false };
    let Some(target) = app.telegram.resolve_outbound_target(thread_id) else { return false };
    let turn = form_chat::type_text(app, principal, CHAT, &thread, form, text).await;
    let base = app.telegram.test_api_base();
    if let Some(notice) = &turn.notice {
        let params = SendMessageParams {
            chat_id: target.chat_id,
            message_thread_id: target.message_thread_id,
            text: notice,
            reply_to_message_id: Some(reply_to),
            inline_keyboard: Vec::new(),
        };
        let _ = api::send_message(&target.bot_token, params, base.as_deref(), stop).await;
    } else if let Some(screen) = &turn.screen {
        // The next question goes below the answer instead of changing a message above it.
        let old = app.telegram.mirrored_message(thread_id, &message.id);
        if !post(app, &target, &thread, message, screen, stop).await {
            form_chat::undo(app, CHAT, form, turn);
        } else if let Some(old) = old {
            let (chat, id) = (old.chat_id, old.telegram_message_id);
            let _ = api::clear_inline_keyboard(&target.bot_token, chat, id, base.as_deref(), stop).await;
        }
    }
    true
}
