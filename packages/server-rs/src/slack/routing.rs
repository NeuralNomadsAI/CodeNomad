//! Outbound target resolution and fail-closed inbound routing for the native Slack bridge.
use std::collections::HashSet;

use super::{
    model::{PairedChannel, ThreadBinding},
    store::{InboundRoute, MirroredMessage},
};

/// Resolves where an outbound Direct message should mirror (`(channel_id, thread_ts)`).
pub(super) fn resolve_outbound(
    enabled: bool,
    auto_mirror_new_threads: bool,
    default_channel_id: Option<&str>,
    paired_channels: &[PairedChannel],
    bindings: &[ThreadBinding],
    thread_id: &str,
) -> Option<(String, Option<String>)> {
    if !enabled {
        return None;
    }
    if let Some(binding) = bindings.iter().find(|b| b.thread_id == thread_id)
        && paired_channels.iter().any(|c| c.channel_id == binding.channel_id)
    {
        return Some((binding.channel_id.clone(), binding.thread_ts.clone()));
    }
    if auto_mirror_new_threads
        && let Some(default_channel) = default_channel_id
        && paired_channels.iter().any(|c| c.channel_id == default_channel)
    {
        return Some((default_channel.to_owned(), None));
    }
    None
}

/// Resolves an inbound Slack DM message fail-closed to a canonical Direct thread.
///
/// Rules:
/// 1. Replies inside a Slack thread (`thread_ts == Some(ts)`) route strictly to a binding for
///    `(channel_id, Some(ts))` or mirrored messages inside that Slack thread (or whose root
///    `message_ts == ts`). Never leaks across Slack threads or falls back to DM root.
/// 2. Plain DM replies without `thread_ts` route only if `(channel_id, None)` has a unique root
///    binding (with no other Direct threads mirrored at DM root) or a sole mirrored root thread;
///    otherwise fail closed as `Ambiguous`.
pub(super) fn resolve_inbound(
    bindings: &[ThreadBinding],
    mirrored_messages: &[MirroredMessage],
    channel_id: &str,
    thread_ts: Option<&str>,
) -> InboundRoute {
    if let Some(ts) = thread_ts {
        let bound: Vec<&str> = bindings
            .iter()
            .filter(|b| b.channel_id == channel_id && b.thread_ts.as_deref() == Some(ts))
            .map(|b| b.thread_id.as_str())
            .collect();
        if bound.len() == 1 {
            return InboundRoute::DedicatedBinding { thread_id: bound[0].to_owned() };
        }
        if bound.len() > 1 {
            return InboundRoute::Ambiguous;
        }

        // No explicit binding for this Slack thread; check mirrored messages belonging to `ts`
        // (either posted inside `thread_ts == Some(ts)` or the root message with `message_ts == ts`).
        let mut distinct: HashSet<&str> = HashSet::new();
        let mut exact_root: Option<&MirroredMessage> = None;
        for m in mirrored_messages {
            if m.channel_id != channel_id {
                continue;
            }
            let in_this_thread = m.thread_ts.as_deref() == Some(ts);
            let is_thread_root = m.thread_ts.is_none() && m.message_ts == ts;
            if in_this_thread || is_thread_root {
                distinct.insert(m.thread_id.as_str());
                if distinct.len() > 1 {
                    return InboundRoute::Ambiguous;
                }
                if is_thread_root {
                    exact_root = Some(m);
                }
            }
        }
        if distinct.len() == 1 {
            if let Some(root_msg) = exact_root {
                return InboundRoute::ExactMessage {
                    thread_id: root_msg.thread_id.clone(),
                    in_reply_to: root_msg.is_agent.then(|| root_msg.direct_message_id.clone()),
                    source_ref: root_msg.is_agent.then(|| root_msg.source_ref.clone()).flatten(),
                };
            }
            return InboundRoute::SoleMirroredThread { thread_id: distinct.into_iter().next().unwrap().to_owned() };
        }
        return InboundRoute::Ambiguous;
    }

    // Plain DM without `thread_ts`: only route when `(channel_id, None)` is unambiguous.
    let bound: Vec<&str> = bindings
        .iter()
        .filter(|b| b.channel_id == channel_id && b.thread_ts.is_none())
        .map(|b| b.thread_id.as_str())
        .collect();
    if bound.len() == 1 {
        let other_mirrored = mirrored_messages
            .iter()
            .any(|m| m.channel_id == channel_id && m.thread_ts.is_none() && m.thread_id != bound[0]);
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
        if m.channel_id == channel_id && m.thread_ts.is_none() {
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
