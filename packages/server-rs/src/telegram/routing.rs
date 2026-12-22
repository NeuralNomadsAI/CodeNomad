//! Outbound target resolution and fail-closed inbound routing for the native Telegram bridge.
use std::collections::HashSet;

use super::{
    model::{PairedChat, ThreadBinding},
    store::{InboundRoute, MirroredMessage},
};

/// Resolves where an outbound Direct message should mirror (`(chat_id, message_thread_id)`).
pub(super) fn resolve_outbound(
    enabled: bool,
    auto_mirror_new_threads: bool,
    default_chat_id: Option<i64>,
    paired_chats: &[PairedChat],
    bindings: &[ThreadBinding],
    thread_id: &str,
) -> Option<(i64, Option<i64>)> {
    if !enabled {
        return None;
    }
    if let Some(binding) = bindings.iter().find(|b| b.thread_id == thread_id)
        && paired_chats.iter().any(|c| c.chat_id == binding.chat_id)
    {
        return Some((binding.chat_id, binding.message_thread_id));
    }
    if auto_mirror_new_threads
        && let Some(default_chat) = default_chat_id
        && paired_chats.iter().any(|c| c.chat_id == default_chat)
    {
        return Some((default_chat, None));
    }
    None
}

/// Resolves an inbound Telegram message fail-closed to a canonical Direct thread.
///
/// Rules:
/// 1. An explicit `reply_to_message` pointing to something other than the forum topic root
///    (`Some(rid) != message_thread_id`) must match a recorded mirrored message in `chat_id`;
///    if unmatched (evicted, cleared on rotation, or non-CodeNomad message), it fails closed
///    as `Ambiguous` rather than falling through to another thread.
/// 2. A unique explicit binding for `(chat_id, Some(mtid))` routes to that dedicated topic thread;
///    a unique root binding `(chat_id, None)` routes only when no other thread shares that root.
/// 3. Without an explicit binding, plain text routes only when exactly one thread has been
///    mirrored in `(chat_id, message_thread_id)` (further verified against live Direct threads
///    by the worker).
pub(super) fn resolve_inbound(
    bindings: &[ThreadBinding],
    mirrored_messages: &[MirroredMessage],
    chat_id: i64,
    message_thread_id: Option<i64>,
    reply_to_tg_msg_id: Option<i64>,
) -> InboundRoute {
    if let Some(reply_id) = reply_to_tg_msg_id {
        if let Some(mirrored) = mirrored_messages.iter().rev().find(|m| {
            m.chat_id == chat_id && m.message_thread_id == message_thread_id && m.telegram_message_id == reply_id
        }) {
            return InboundRoute::ExactMessage {
                thread_id: mirrored.thread_id.clone(),
                in_reply_to: mirrored.is_agent.then(|| mirrored.direct_message_id.clone()),
                source_ref: mirrored.is_agent.then(|| mirrored.source_ref.clone()).flatten(),
            };
        }
        // Reject cross-topic replies even if `reply_id` matches a message in another topic or root,
        // and reject any unmatched reply target other than the topic's own root marker.
        if mirrored_messages.iter().any(|m| m.chat_id == chat_id && m.telegram_message_id == reply_id) {
            return InboundRoute::Ambiguous;
        }
        // Telegram sets `reply_to_message.message_id == message_thread_id` for plain messages
        // inside a forum topic; any other unmatched reply target must fail closed.
        if Some(reply_id) != message_thread_id {
            return InboundRoute::Ambiguous;
        }
    }

    let bound: Vec<&str> = bindings
        .iter()
        .filter(|b| b.chat_id == chat_id && b.message_thread_id == message_thread_id)
        .map(|b| b.thread_id.as_str())
        .collect();
    if bound.len() == 1 {
        if message_thread_id.is_some() {
            return InboundRoute::DedicatedBinding { thread_id: bound[0].to_owned() };
        }
        let other_mirrored = mirrored_messages
            .iter()
            .any(|m| m.chat_id == chat_id && m.message_thread_id.is_none() && m.thread_id != bound[0]);
        if !other_mirrored {
            return InboundRoute::DedicatedBinding { thread_id: bound[0].to_owned() };
        }
        return InboundRoute::Ambiguous;
    }
    if bound.len() > 1 {
        return InboundRoute::Ambiguous;
    }

    let mut distinct: HashSet<&str> = HashSet::new();
    for m in mirrored_messages {
        if m.chat_id == chat_id && m.message_thread_id == message_thread_id {
            distinct.insert(m.thread_id.as_str());
            if distinct.len() > 1 {
                return InboundRoute::Ambiguous;
            }
        }
    }
    if distinct.len() == 1 {
        InboundRoute::SoleMirroredThread { thread_id: distinct.into_iter().next().unwrap().to_owned() }
    } else {
        InboundRoute::Ambiguous
    }
}
