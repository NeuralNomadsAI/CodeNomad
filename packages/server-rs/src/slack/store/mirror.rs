//! Thread bindings, mirrored message/callback indices, runtime status hooks, and routing hooks
//! for `SlackState`.
use super::{
    CallbackTarget, InboundRoute, MirroredMessage, OutboundTarget, SlackState, SocketSnapshot, StoreError,
    cancel_all_principals,
};
use crate::{
    auth::Principal,
    slack::{
        model::{
            MAX_BINDINGS, MAX_CALLBACK_TOKENS, MAX_MIRRORED_DIRECT_IDS, MAX_MIRRORED_MESSAGES, SlackStatus,
            ThreadBinding,
        },
        routing,
    },
};

impl SlackState {
    pub fn set_binding(
        &self,
        thread_id: String,
        channel_id: String,
        thread_ts: Option<String>,
        thread_label: Option<String>,
        expected_epoch: Option<u64>,
        now_ms: u64,
    ) -> Result<SlackStatus, StoreError> {
        let mut slot = self.store.lock().unwrap();
        let doc = self.load_locked(&mut slot)?;
        doc.ensure_unlocked()?;
        if let Some(expected) = expected_epoch {
            let rt_epoch = self.runtime.lock().unwrap().config_epoch;
            if !doc.is_configured() || rt_epoch != expected {
                return Err(StoreError::Invalid("Slack configuration changed while binding thread"));
            }
        }
        if !doc.paired_channels.iter().any(|c| c.channel_id == channel_id) {
            return Err(StoreError::Invalid("channelId must reference a paired Slack DM channel"));
        }
        let mut next = doc.clone();
        let existing = next.bindings.iter().position(|b| b.thread_id == thread_id);
        if existing.is_none() && next.bindings.len() >= MAX_BINDINGS {
            next.bindings.remove(0);
        }
        let binding = ThreadBinding { thread_id, channel_id, thread_ts, thread_label, created_at: now_ms };
        if let Some(idx) = existing {
            next.bindings[idx] = binding;
        } else {
            next.bindings.push(binding);
        }
        self.persist(&mut next)?;
        *doc = next;

        let rt = self.runtime.lock().unwrap();
        Ok(self.status_from(doc, &rt, now_ms))
    }

    pub fn remove_binding(&self, thread_id: &str, now_ms: u64) -> Result<SlackStatus, StoreError> {
        let mut slot = self.store.lock().unwrap();
        let doc = self.load_locked(&mut slot)?;
        doc.ensure_unlocked()?;
        let mut next = doc.clone();
        next.bindings.retain(|b| b.thread_id != thread_id);
        self.persist(&mut next)?;
        *doc = next;

        let rt = self.runtime.lock().unwrap();
        Ok(self.status_from(doc, &rt, now_ms))
    }

    pub(in crate::slack) fn config_epoch(&self) -> u64 {
        self.runtime.lock().unwrap().config_epoch
    }

    pub(in crate::slack) fn socket_snapshot(&self) -> Result<Option<SocketSnapshot>, StoreError> {
        let mut slot = self.store.lock().unwrap();
        let (doc, _) = self.load_locked_raw(&mut slot)?;
        let rt = self.runtime.lock().unwrap();
        if !doc.enabled || rt.shutdown.is_cancelled() {
            return Ok(None);
        }
        let Some((bot_token, app_token)) = doc.plaintext_tokens() else {
            return Ok(None);
        };
        Ok(Some(SocketSnapshot {
            epoch: rt.config_epoch,
            bot_token: bot_token.to_owned(),
            app_token: app_token.to_owned(),
            team_id: doc.team_id.clone(),
            team_name: doc.team_name.clone(),
            bot_user_id: doc.bot_user_id.clone(),
        }))
    }

    pub(in crate::slack) fn has_active_pairing(&self, now_ms: u64) -> bool {
        let mut slot = self.store.lock().unwrap();
        let Ok(doc) = self.load_locked(&mut slot) else { return false };
        doc.active_pairing.as_ref().is_some_and(|p| now_ms <= p.expires_at && p.remaining_attempts > 0)
    }

    pub(in crate::slack) fn is_channel_paired(&self, channel_id: &str) -> bool {
        let mut slot = self.store.lock().unwrap();
        let Ok(doc) = self.load_locked(&mut slot) else { return false };
        doc.paired_channels.iter().any(|c| c.channel_id == channel_id)
    }

    pub(in crate::slack) fn set_running(&self, running: bool) -> bool {
        let mut rt = self.runtime.lock().unwrap();
        let changed = rt.running != running;
        rt.running = running;
        changed
    }

    pub(in crate::slack) fn set_running_for_epoch(&self, expected_epoch: u64, running: bool) -> bool {
        let mut rt = self.runtime.lock().unwrap();
        if rt.config_epoch == expected_epoch {
            let changed = rt.running != running;
            rt.running = running;
            changed
        } else {
            false
        }
    }

    pub(in crate::slack) fn set_event_ok_for_epoch(&self, expected_epoch: u64, now_ms: u64) -> bool {
        let mut rt = self.runtime.lock().unwrap();
        if rt.config_epoch == expected_epoch {
            let cleared_error = rt.last_error.is_some();
            rt.last_event_at = Some(now_ms);
            rt.last_error = None;
            cleared_error
        } else {
            false
        }
    }

    pub(in crate::slack) fn set_last_error_for_epoch(&self, expected_epoch: u64, err: Option<String>) -> bool {
        let mut rt = self.runtime.lock().unwrap();
        if rt.config_epoch == expected_epoch {
            let changed = rt.last_error != err;
            rt.last_error = err;
            changed
        } else {
            false
        }
    }

    pub(in crate::slack) fn set_last_error(&self, err: Option<String>) -> bool {
        let mut rt = self.runtime.lock().unwrap();
        let changed = rt.last_error != err;
        rt.last_error = err;
        changed
    }

    pub(in crate::slack) fn revoke_all_principals(&self) {
        let mut rt = self.runtime.lock().unwrap();
        cancel_all_principals(&mut rt);
        rt.running = false;
    }

    pub(in crate::slack) fn principal_for_authorized_sender(
        &self,
        channel_id: &str,
        from_user_id: &str,
    ) -> Option<Principal> {
        let mut slot = self.store.lock().unwrap();
        let doc = self.load_locked(&mut slot).ok()?;
        if !doc.enabled || doc.plaintext_tokens().is_none() {
            return None;
        }
        let authorized =
            doc.paired_channels.iter().any(|c| c.channel_id == channel_id && c.paired_by_user_id == from_user_id);
        if !authorized {
            return None;
        }
        let mut rt = self.runtime.lock().unwrap();
        if rt.shutdown.is_cancelled() {
            return None;
        }
        let shutdown = rt.shutdown.clone();
        let entry = rt.principals.entry(channel_id.to_owned()).or_insert_with(|| Principal(shutdown.child_token()));
        if entry.live().is_err() {
            *entry = Principal(shutdown.child_token());
        }
        Some(entry.clone())
    }

    pub(in crate::slack) fn resolve_outbound_target(&self, thread_id: &str) -> Option<OutboundTarget> {
        let mut slot = self.store.lock().unwrap();
        let doc = self.load_locked(&mut slot).ok()?;
        let rt = self.runtime.lock().unwrap();
        if rt.shutdown.is_cancelled() {
            return None;
        }
        let (bot_token, _) = doc.plaintext_tokens()?;
        let (channel_id, thread_ts) = routing::resolve_outbound(
            doc.enabled,
            doc.auto_mirror_new_threads,
            doc.default_channel_id.as_deref(),
            &doc.paired_channels,
            &doc.bindings,
            thread_id,
        )?;
        Some(OutboundTarget { epoch: rt.config_epoch, bot_token: bot_token.to_owned(), channel_id, thread_ts })
    }

    pub(in crate::slack) fn is_direct_message_mirrored(&self, thread_id: &str, message_id: &str) -> bool {
        let mut slot = self.store.lock().unwrap();
        let Ok(doc) = self.load_locked(&mut slot) else { return false };
        doc.mirrored_direct_ids.iter().any(|(t, m)| t == thread_id && m == message_id)
    }

    /// The last message showing `message_id`.
    pub(in crate::slack) fn mirrored_message(&self, thread_id: &str, message_id: &str) -> Option<MirroredMessage> {
        let mut slot = self.store.lock().unwrap();
        let doc = self.load_locked(&mut slot).ok()?;
        let shows = |m: &&MirroredMessage| m.thread_id == thread_id && m.direct_message_id == message_id;
        doc.mirrored_messages.iter().rev().find(shows).cloned()
    }

    pub(in crate::slack) fn register_callback_tokens(
        &self,
        expected_epoch: u64,
        channel_id: &str,
        items: Vec<CallbackTarget>,
    ) -> Result<bool, StoreError> {
        if items.is_empty() {
            return Ok(true);
        }
        let mut slot = self.store.lock().unwrap();
        let doc = self.load_locked(&mut slot)?;
        doc.ensure_unlocked()?;
        {
            let rt = self.runtime.lock().unwrap();
            if rt.config_epoch != expected_epoch || rt.shutdown.is_cancelled() {
                return Ok(false);
            }
        }
        if !doc.enabled || !doc.paired_channels.iter().any(|c| c.channel_id == channel_id) {
            return Ok(false);
        }
        let mut next = doc.clone();
        next.callback_tokens.extend(items);
        if next.callback_tokens.len() > MAX_CALLBACK_TOKENS {
            let excess = next.callback_tokens.len() - MAX_CALLBACK_TOKENS;
            next.callback_tokens.drain(..excess);
        }
        self.persist(&mut next)?;
        *doc = next;
        Ok(true)
    }

    pub(in crate::slack) fn remove_callback_tokens(&self, tokens: &[String]) {
        if tokens.is_empty() {
            return;
        }
        let mut slot = self.store.lock().unwrap();
        let Ok(doc) = self.load_locked(&mut slot) else { return };
        if doc.is_locked() {
            return;
        }
        let mut next = doc.clone();
        next.callback_tokens.retain(|c| !tokens.iter().any(|t| t == &c.token));
        if self.persist(&mut next).is_ok() {
            *doc = next;
        }
    }

    pub(in crate::slack) fn lookup_callback_token(&self, token: &str) -> Option<CallbackTarget> {
        let mut slot = self.store.lock().unwrap();
        let doc = self.load_locked(&mut slot).ok()?;
        doc.callback_tokens.iter().find(|c| c.token == token).cloned()
    }

    pub(in crate::slack) fn record_mirrored_message(
        &self,
        expected_epoch: u64,
        entry: MirroredMessage,
    ) -> Result<(), StoreError> {
        let mut slot = self.store.lock().unwrap();
        let doc = self.load_locked(&mut slot)?;
        doc.ensure_unlocked()?;
        {
            let rt = self.runtime.lock().unwrap();
            if rt.config_epoch != expected_epoch || rt.shutdown.is_cancelled() {
                return Ok(());
            }
        }
        if !doc.enabled || !doc.paired_channels.iter().any(|c| c.channel_id == entry.channel_id) {
            return Ok(());
        }
        let mut next = doc.clone();
        let key = (entry.thread_id.clone(), entry.direct_message_id.clone());
        if !next.mirrored_direct_ids.iter().any(|k| k == &key) {
            next.mirrored_direct_ids.push(key);
            if next.mirrored_direct_ids.len() > MAX_MIRRORED_DIRECT_IDS {
                let excess = next.mirrored_direct_ids.len() - MAX_MIRRORED_DIRECT_IDS;
                next.mirrored_direct_ids.drain(..excess);
            }
        }
        next.mirrored_messages.retain(|m| !(m.channel_id == entry.channel_id && m.message_ts == entry.message_ts));
        next.mirrored_messages.push(entry);
        if next.mirrored_messages.len() > MAX_MIRRORED_MESSAGES {
            let excess = next.mirrored_messages.len() - MAX_MIRRORED_MESSAGES;
            next.mirrored_messages.drain(..excess);
        }
        self.persist(&mut next)?;
        *doc = next;
        Ok(())
    }

    pub(in crate::slack) fn resolve_inbound_route(&self, channel_id: &str, thread_ts: Option<&str>) -> InboundRoute {
        let mut slot = self.store.lock().unwrap();
        let Ok(doc) = self.load_locked(&mut slot) else { return InboundRoute::Ambiguous };
        routing::resolve_inbound(&doc.bindings, &doc.mirrored_messages, channel_id, thread_ts)
    }
}
