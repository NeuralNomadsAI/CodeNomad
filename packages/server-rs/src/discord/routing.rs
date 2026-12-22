//! Outbound target resolution and fail-closed inbound routing for the native Discord bridge.
use std::collections::HashSet;

use super::{
    model::{PairedChannel, ThreadBinding},
    store::{InboundRoute, MirroredMessage},
};

/// Resolves where an outbound Direct message should mirror (`channel_id`).
pub(super) fn resolve_outbound(
    enabled: bool,
    auto_mirror_new_threads: bool,
    default_channel_id: Option<&str>,
    paired_channels: &[PairedChannel],
    bindings: &[ThreadBinding],
    thread_id: &str,
) -> Option<String> {
    if !enabled {
        return None;
    }
    if let Some(binding) = bindings.iter().find(|b| b.thread_id == thread_id)
        && paired_channels.iter().any(|c| c.channel_id == binding.channel_id)
    {
        return Some(binding.channel_id.clone());
    }
    if auto_mirror_new_threads
        && let Some(default_channel) = default_channel_id
        && paired_channels.iter().any(|c| c.channel_id == default_channel)
    {
        return Some(default_channel.to_owned());
    }
    None
}

/// Resolves an inbound Discord message fail-closed to a canonical Direct thread.
///
/// Rules:
/// 1. An explicit `message_reference` must target the same `channel_id` and match a recorded
///    mirrored message in that channel; cross-channel or unknown references fail closed as
///    `Ambiguous` rather than falling through to another thread.
/// 2. A unique explicit binding for `channel_id` routes to that thread only when no other thread
///    has been mirrored in `channel_id`.
/// 3. Without an explicit binding, plain text routes only when exactly one thread has been
///    mirrored in `channel_id` (further verified against live Direct threads by the worker).
pub(super) fn resolve_inbound(
    bindings: &[ThreadBinding],
    mirrored_messages: &[MirroredMessage],
    channel_id: &str,
    ref_channel_id: Option<&str>,
    reply_to_discord_msg_id: Option<&str>,
) -> InboundRoute {
    if let Some(reply_id) = reply_to_discord_msg_id {
        if ref_channel_id.is_some_and(|rcid| rcid != channel_id) {
            return InboundRoute::Ambiguous;
        }
        if let Some(mirrored) =
            mirrored_messages.iter().rev().find(|m| m.channel_id == channel_id && m.discord_message_id == reply_id)
        {
            return InboundRoute::ExactMessage {
                thread_id: mirrored.thread_id.clone(),
                in_reply_to: mirrored.is_agent.then(|| mirrored.direct_message_id.clone()),
                source_ref: mirrored.is_agent.then(|| mirrored.source_ref.clone()).flatten(),
            };
        }
        return InboundRoute::Ambiguous;
    }

    let bound: Vec<&str> =
        bindings.iter().filter(|b| b.channel_id == channel_id).map(|b| b.thread_id.as_str()).collect();
    if bound.len() == 1 {
        let other_mirrored = mirrored_messages.iter().any(|m| m.channel_id == channel_id && m.thread_id != bound[0]);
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
        if m.channel_id == channel_id {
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
