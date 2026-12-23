//! Thread bindings, mirrored message/callback indices, poll/offset state, and routing hooks
//! for `TelegramState`.
use super::{
    CallbackTarget, InboundRoute, MirroredMessage, OutboundTarget, PollSnapshot, StoreError, TelegramState,
    cancel_all_principals,
};
use crate::{
    auth::Principal,
    telegram::{
        model::{
            MAX_BINDINGS, MAX_CALLBACK_TOKENS, MAX_MIRRORED_DIRECT_IDS, MAX_MIRRORED_MESSAGES, TelegramStatus,
            ThreadBinding,
        },
        routing,
    },
};

impl TelegramState {
    pub fn set_binding(
        &self,
        thread_id: String,
        chat_id: i64,
        message_thread_id: Option<i64>,
        topic_name: Option<String>,
        expected_epoch: Option<u64>,
        now_ms: u64,
    ) -> Result<TelegramStatus, StoreError> {
        let mut slot = self.store.lock().unwrap();
        let doc = self.load_locked(&mut slot)?;
        doc.ensure_unlocked()?;
        if let Some(expected) = expected_epoch {
            let rt_epoch = self.runtime.lock().unwrap().config_epoch;
            if !doc.is_configured() || rt_epoch != expected {
                return Err(StoreError::Invalid("Telegram configuration changed while binding topic"));
            }
        }
        if !doc.paired_chats.iter().any(|c| c.chat_id == chat_id) {
            return Err(StoreError::Invalid("chatId must reference a paired Telegram chat"));
        }
        let mut next = doc.clone();
        let existing = next.bindings.iter().position(|b| b.thread_id == thread_id);
        if existing.is_none() && next.bindings.len() >= MAX_BINDINGS {
            next.bindings.remove(0);
        }
        let binding = ThreadBinding { thread_id, chat_id, message_thread_id, topic_name, created_at: now_ms };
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

    pub fn remove_binding(&self, thread_id: &str, now_ms: u64) -> Result<TelegramStatus, StoreError> {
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

    pub(in crate::telegram) fn config_epoch(&self) -> u64 {
        self.runtime.lock().unwrap().config_epoch
    }

    pub(in crate::telegram) fn poll_snapshot(&self) -> Result<Option<PollSnapshot>, StoreError> {
        let mut slot = self.store.lock().unwrap();
        let (doc, _) = self.load_locked_raw(&mut slot)?;
        let rt = self.runtime.lock().unwrap();
        if !doc.enabled || rt.shutdown.is_cancelled() {
            return Ok(None);
        }
        let Some(bot_token) = doc.plaintext_token() else {
            return Ok(None);
        };
        Ok(Some(PollSnapshot {
            epoch: rt.config_epoch,
            bot_token: bot_token.to_owned(),
            bot_username: doc.bot_username.clone(),
            last_update_id: doc.last_update_id,
        }))
    }

    pub(in crate::telegram) fn advance_update_offset(
        &self,
        expected_epoch: u64,
        update_id: i64,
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
        if doc.last_update_id.is_some_and(|cur| cur >= update_id) {
            return Ok(());
        }
        let mut next = doc.clone();
        next.last_update_id = Some(update_id);
        self.persist(&mut next)?;
        *doc = next;
        Ok(())
    }

    pub(in crate::telegram) fn set_running(&self, running: bool) {
        self.runtime.lock().unwrap().running = running;
    }

    pub(in crate::telegram) fn set_running_for_epoch(&self, expected_epoch: u64, running: bool) {
        let mut rt = self.runtime.lock().unwrap();
        if rt.config_epoch == expected_epoch {
            rt.running = running;
        }
    }

    pub(in crate::telegram) fn set_poll_ok_for_epoch(&self, expected_epoch: u64, now_ms: u64) {
        let mut rt = self.runtime.lock().unwrap();
        if rt.config_epoch == expected_epoch {
            rt.last_poll_at = Some(now_ms);
            rt.last_error = None;
        }
    }

    pub(in crate::telegram) fn set_last_error_for_epoch(&self, expected_epoch: u64, err: Option<String>) {
        let mut rt = self.runtime.lock().unwrap();
        if rt.config_epoch == expected_epoch {
            rt.last_error = err;
        }
    }

    pub(in crate::telegram) fn set_last_error(&self, err: Option<String>) {
        self.runtime.lock().unwrap().last_error = err;
    }

    pub(in crate::telegram) fn revoke_all_principals(&self) {
        let mut rt = self.runtime.lock().unwrap();
        cancel_all_principals(&mut rt);
        rt.running = false;
    }

    pub(in crate::telegram) fn principal_for_authorized_sender(
        &self,
        chat_id: i64,
        from_user_id: i64,
    ) -> Option<Principal> {
        let mut slot = self.store.lock().unwrap();
        let doc = self.load_locked(&mut slot).ok()?;
        if !doc.enabled || doc.plaintext_token().is_none() {
            return None;
        }
        let authorized = doc.paired_chats.iter().any(|c| c.chat_id == chat_id && c.paired_by_user_id == from_user_id);
        if !authorized {
            return None;
        }
        let mut rt = self.runtime.lock().unwrap();
        if rt.shutdown.is_cancelled() {
            return None;
        }
        let shutdown = rt.shutdown.clone();
        let entry = rt.principals.entry(chat_id).or_insert_with(|| Principal(shutdown.child_token()));
        if entry.live().is_err() {
            *entry = Principal(shutdown.child_token());
        }
        Some(entry.clone())
    }

    pub(in crate::telegram) fn resolve_outbound_target(&self, thread_id: &str) -> Option<OutboundTarget> {
        let mut slot = self.store.lock().unwrap();
        let doc = self.load_locked(&mut slot).ok()?;
        let rt = self.runtime.lock().unwrap();
        if rt.shutdown.is_cancelled() {
            return None;
        }
        let bot_token = doc.plaintext_token()?.to_owned();
        let (chat_id, message_thread_id) = routing::resolve_outbound(
            doc.enabled,
            doc.auto_mirror_new_threads,
            doc.default_chat_id,
            &doc.paired_chats,
            &doc.bindings,
            thread_id,
        )?;
        Some(OutboundTarget { epoch: rt.config_epoch, bot_token, chat_id, message_thread_id })
    }

    pub(in crate::telegram) fn is_direct_message_mirrored(&self, thread_id: &str, message_id: &str) -> bool {
        let mut slot = self.store.lock().unwrap();
        let Ok(doc) = self.load_locked(&mut slot) else { return false };
        doc.mirrored_direct_ids.iter().any(|(t, m)| t == thread_id && m == message_id)
    }

    /// The last message showing `message_id`.
    pub(in crate::telegram) fn mirrored_message(&self, thread_id: &str, message_id: &str) -> Option<MirroredMessage> {
        let mut slot = self.store.lock().unwrap();
        let doc = self.load_locked(&mut slot).ok()?;
        let shows = |m: &&MirroredMessage| m.thread_id == thread_id && m.direct_message_id == message_id;
        doc.mirrored_messages.iter().rev().find(shows).cloned()
    }

    pub(in crate::telegram) fn register_callback_tokens(
        &self,
        expected_epoch: u64,
        chat_id: i64,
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
        if !doc.enabled || !doc.paired_chats.iter().any(|c| c.chat_id == chat_id) {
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

    pub(in crate::telegram) fn remove_callback_tokens(&self, tokens: &[String]) {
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

    pub(in crate::telegram) fn lookup_callback_token(&self, token: &str) -> Option<CallbackTarget> {
        let mut slot = self.store.lock().unwrap();
        let doc = self.load_locked(&mut slot).ok()?;
        doc.callback_tokens.iter().find(|c| c.token == token).cloned()
    }

    pub(in crate::telegram) fn record_mirrored_message(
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
        if !doc.enabled || !doc.paired_chats.iter().any(|c| c.chat_id == entry.chat_id) {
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
        next.mirrored_messages
            .retain(|m| !(m.chat_id == entry.chat_id && m.telegram_message_id == entry.telegram_message_id));
        next.mirrored_messages.push(entry);
        if next.mirrored_messages.len() > MAX_MIRRORED_MESSAGES {
            let excess = next.mirrored_messages.len() - MAX_MIRRORED_MESSAGES;
            next.mirrored_messages.drain(..excess);
        }
        self.persist(&mut next)?;
        *doc = next;
        Ok(())
    }

    pub(in crate::telegram) fn resolve_inbound_route(
        &self,
        chat_id: i64,
        message_thread_id: Option<i64>,
        reply_to_tg_msg_id: Option<i64>,
    ) -> InboundRoute {
        let mut slot = self.store.lock().unwrap();
        let Ok(doc) = self.load_locked(&mut slot) else { return InboundRoute::Ambiguous };
        routing::resolve_inbound(&doc.bindings, &doc.mirrored_messages, chat_id, message_thread_id, reply_to_tg_msg_id)
    }
}
