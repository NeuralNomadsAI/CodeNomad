//! Atomic owner-only persistence, one-time pairing verification, thread/chat bindings,
//! mirrored message/callback indices, and per-chat revocable Principals for Telegram.
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::Read,
    path::{Path, PathBuf},
};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use tokio::sync::{Notify, mpsc};
use tokio_util::sync::CancellationToken;

use super::model::{
    MAX_BINDINGS, MAX_CALLBACK_TOKENS, MAX_MIRRORED_DIRECT_IDS, MAX_MIRRORED_MESSAGES, MAX_OUTBOUND_QUEUE,
    MAX_PAIRED_CHATS, MAX_STORE_BYTES, PAIRING_MAX_ATTEMPTS, PAIRING_TTL_MS, PairedChat, PairingChallengeInfo,
    PairingPreview, TelegramStatus, ThreadBinding, mask_bot_token,
};
use crate::{auth::Principal, direct::model::SourceRef, fs_util::private_io, shared::panic_guard::Lock};

const STORE_VERSION: u32 = 1;
const STORE_FILENAME: &str = "telegram-bridge.json";
const PAIRING_ALPHABET: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

#[derive(Clone, Debug)]
pub enum OutboundEvent {
    DirectMessage { thread_id: String, message_id: String },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredPairing {
    code_hash: String,
    expires_at: u64,
    remaining_attempts: u8,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MirroredMessage {
    pub chat_id: i64,
    pub telegram_message_id: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_thread_id: Option<i64>,
    pub thread_id: String,
    pub direct_message_id: String,
    #[serde(default)]
    pub is_agent: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_ref: Option<SourceRef>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CallbackTarget {
    pub token: String,
    pub chat_id: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_thread_id: Option<i64>,
    pub thread_id: String,
    pub direct_message_id: String,
    pub choice_id: String,
    pub choice_label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_ref: Option<SourceRef>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedStore {
    version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    bot_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    bot_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    bot_username: Option<String>,
    #[serde(default)]
    enabled: bool,
    #[serde(default = "default_true")]
    auto_mirror_new_threads: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    default_chat_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    active_pairing: Option<StoredPairing>,
    #[serde(default)]
    paired_chats: Vec<PairedChat>,
    #[serde(default)]
    bindings: Vec<ThreadBinding>,
    #[serde(default)]
    mirrored_messages: Vec<MirroredMessage>,
    #[serde(default)]
    mirrored_direct_ids: Vec<(String, String)>,
    #[serde(default)]
    callback_tokens: Vec<CallbackTarget>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_update_id: Option<i64>,
}

fn default_true() -> bool {
    true
}

impl Default for PersistedStore {
    fn default() -> Self {
        Self {
            version: STORE_VERSION,
            bot_token: None,
            bot_id: None,
            bot_username: None,
            enabled: false,
            auto_mirror_new_threads: true,
            default_chat_id: None,
            active_pairing: None,
            paired_chats: Vec::new(),
            bindings: Vec::new(),
            mirrored_messages: Vec::new(),
            mirrored_direct_ids: Vec::new(),
            callback_tokens: Vec::new(),
            last_update_id: None,
        }
    }
}

#[derive(Default)]
struct RuntimeState {
    running: bool,
    last_error: Option<String>,
    last_poll_at: Option<u64>,
    principals: HashMap<i64, Principal>,
}

#[derive(Debug)]
pub enum StoreError {
    Invalid(&'static str),
    NotFound(&'static str),
    Io(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PairingOutcome {
    Paired(PairedChat),
    NoChallenge,
    InvalidOrExpired,
    TooManyChats,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InboundRoute {
    ExactMessage { thread_id: String, in_reply_to: Option<String>, source_ref: Option<SourceRef> },
    DedicatedBinding { thread_id: String },
    SoleMirroredThread { thread_id: String },
    Ambiguous,
}

#[derive(Clone, Debug)]
pub struct PollSnapshot {
    pub bot_token: String,
    pub last_update_id: Option<i64>,
}

pub struct ConfigUpdate {
    pub bot_token: Option<(String, i64, Option<String>)>,
    pub enabled: Option<bool>,
    pub auto_mirror_new_threads: Option<bool>,
    pub default_chat_id: Option<Option<i64>>,
}

/// Lock order: always acquire `store` before `runtime` whenever both are needed.
pub struct TelegramState {
    file: PathBuf,
    store: Lock<Option<PersistedStore>>,
    runtime: Lock<RuntimeState>,
    outbound_tx: mpsc::Sender<OutboundEvent>,
    outbound_rx: Lock<Option<mpsc::Receiver<OutboundEvent>>>,
    pub(super) wake: Notify,
    #[cfg(test)]
    pub(super) test_api_base: Lock<Option<String>>,
    #[cfg(test)]
    pub(super) test_poll_timeout_secs: Lock<Option<u64>>,
}

impl TelegramState {
    pub fn new(data_dir: &Path) -> Self {
        let (outbound_tx, outbound_rx) = mpsc::channel(MAX_OUTBOUND_QUEUE);
        Self {
            file: data_dir.join(STORE_FILENAME),
            store: Lock::new(None),
            runtime: Lock::new(RuntimeState::default()),
            outbound_tx,
            outbound_rx: Lock::new(Some(outbound_rx)),
            wake: Notify::new(),
            #[cfg(test)]
            test_api_base: Lock::new(None),
            #[cfg(test)]
            test_poll_timeout_secs: Lock::new(None),
        }
    }

    #[cfg(test)]
    pub fn set_test_api_base(&self, base: Option<String>, poll_timeout_secs: Option<u64>) {
        *self.test_api_base.lock().unwrap() = base;
        *self.test_poll_timeout_secs.lock().unwrap() = poll_timeout_secs;
    }

    pub(super) fn test_api_base(&self) -> Option<String> {
        #[cfg(test)]
        {
            self.test_api_base.lock().unwrap().clone()
        }
        #[cfg(not(test))]
        {
            None
        }
    }

    pub(super) fn poll_timeout_secs(&self) -> u64 {
        #[cfg(test)]
        if let Some(secs) = *self.test_poll_timeout_secs.lock().unwrap() {
            return secs;
        }
        25
    }

    pub(super) fn take_outbound_rx(&self) -> Option<mpsc::Receiver<OutboundEvent>> {
        self.outbound_rx.lock().unwrap().take()
    }

    /// Non-blocking notification from `direct` whenever an agent message or non-Telegram
    /// human reply is persisted. Never blocks or fails the caller.
    pub fn notify_direct_message(&self, thread_id: String, message_id: String) {
        let _ = self.outbound_tx.try_send(OutboundEvent::DirectMessage { thread_id, message_id });
    }

    fn load_locked<'a>(&self, slot: &'a mut Option<PersistedStore>) -> Result<&'a mut PersistedStore, StoreError> {
        if slot.is_none() {
            let loaded = match fs::File::open(&self.file) {
                Ok(file) => {
                    let mut bytes = Vec::new();
                    file.take((MAX_STORE_BYTES + 1) as u64)
                        .read_to_end(&mut bytes)
                        .map_err(|e| StoreError::Io(e.to_string()))?;
                    if bytes.len() > MAX_STORE_BYTES {
                        return Err(StoreError::Io("telegram bridge store exceeds size bound".into()));
                    }
                    let parsed: PersistedStore =
                        serde_json::from_slice(&bytes).map_err(|e| StoreError::Io(e.to_string()))?;
                    if parsed.version != STORE_VERSION {
                        return Err(StoreError::Io("unsupported telegram bridge store version".into()));
                    }
                    parsed
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => PersistedStore::default(),
                Err(e) => return Err(StoreError::Io(e.to_string())),
            };
            *slot = Some(loaded);
        }
        Ok(slot.as_mut().expect("loaded telegram store"))
    }

    fn persist(&self, doc: &mut PersistedStore) -> Result<(), StoreError> {
        let bytes = loop {
            let encoded = serde_json::to_vec(doc).map_err(|e| StoreError::Io(e.to_string()))?;
            if encoded.len() <= MAX_STORE_BYTES {
                break encoded;
            }
            if !doc.mirrored_direct_ids.is_empty() {
                let drop = (doc.mirrored_direct_ids.len() / 4).max(1);
                doc.mirrored_direct_ids.drain(..drop);
            } else if !doc.mirrored_messages.is_empty() {
                let drop = (doc.mirrored_messages.len() / 4).max(1);
                doc.mirrored_messages.drain(..drop);
            } else if !doc.callback_tokens.is_empty() {
                let drop = (doc.callback_tokens.len() / 4).max(1);
                doc.callback_tokens.drain(..drop);
            } else {
                return Err(StoreError::Io("telegram bridge store exceeds size bound".into()));
            }
        };
        if let Some(parent) = self.file.parent() {
            private_io::private_directory(parent).map_err(|e| StoreError::Io(e.to_string()))?;
        }
        private_io::write_private(&self.file, &bytes).map_err(|e| StoreError::Io(e.to_string()))
    }

    fn status_from(&self, doc: &PersistedStore, rt: &RuntimeState, now_ms: u64) -> TelegramStatus {
        let active_pairing = doc.active_pairing.as_ref().and_then(|p| {
            (now_ms <= p.expires_at && p.remaining_attempts > 0)
                .then_some(PairingPreview { expires_at: p.expires_at, remaining_attempts: p.remaining_attempts })
        });
        TelegramStatus {
            configured: doc.bot_token.is_some(),
            enabled: doc.enabled && doc.bot_token.is_some(),
            running: rt.running,
            bot_id: doc.bot_id,
            bot_username: doc.bot_username.clone(),
            masked_token: doc.bot_token.as_deref().map(mask_bot_token),
            auto_mirror_new_threads: doc.auto_mirror_new_threads,
            default_chat_id: doc.default_chat_id,
            active_pairing,
            paired_chats: doc.paired_chats.clone(),
            bindings: doc.bindings.clone(),
            last_error: rt.last_error.clone(),
            last_poll_at: rt.last_poll_at,
        }
    }

    pub fn status(&self, now_ms: u64) -> Result<TelegramStatus, StoreError> {
        let mut slot = self.store.lock().unwrap();
        let doc = self.load_locked(&mut slot)?;
        let rt = self.runtime.lock().unwrap();
        Ok(self.status_from(doc, &rt, now_ms))
    }

    pub fn update_config(&self, update: ConfigUpdate, now_ms: u64) -> Result<TelegramStatus, StoreError> {
        let mut slot = self.store.lock().unwrap();
        let doc = self.load_locked(&mut slot)?;
        let mut next = doc.clone();
        let mut token_changed = false;

        if let Some((token, bot_id, bot_username)) = update.bot_token {
            token_changed = next.bot_token.as_deref() != Some(token.as_str());
            next.bot_token = Some(token);
            next.bot_id = Some(bot_id);
            next.bot_username = bot_username;
            if token_changed {
                next.last_update_id = None;
                next.mirrored_messages.clear();
                next.mirrored_direct_ids.clear();
                next.callback_tokens.clear();
                next.active_pairing = None;
            }
        }
        if let Some(enabled) = update.enabled {
            if enabled && next.bot_token.is_none() {
                return Err(StoreError::Invalid("Configure a Telegram bot token before enabling the bridge"));
            }
            next.enabled = enabled;
        }
        if let Some(auto) = update.auto_mirror_new_threads {
            next.auto_mirror_new_threads = auto;
        }
        if let Some(default_chat) = update.default_chat_id {
            if let Some(cid) = default_chat
                && !next.paired_chats.iter().any(|c| c.chat_id == cid)
            {
                return Err(StoreError::Invalid("defaultChatId must reference a paired Telegram chat"));
            }
            next.default_chat_id = default_chat;
        }

        self.persist(&mut next)?;
        *doc = next;

        let mut rt = self.runtime.lock().unwrap();
        if token_changed || !doc.enabled {
            cancel_all_principals(&mut rt);
        }
        if token_changed {
            rt.last_error = None;
        }
        let status = self.status_from(doc, &rt, now_ms);
        drop(rt);
        drop(slot);
        self.wake.notify_waiters();
        Ok(status)
    }

    pub fn delete_config(&self) -> Result<(), StoreError> {
        let mut slot = self.store.lock().unwrap();
        let doc = self.load_locked(&mut slot)?;
        let mut next = PersistedStore::default();
        self.persist(&mut next)?;
        *doc = next;

        let mut rt = self.runtime.lock().unwrap();
        cancel_all_principals(&mut rt);
        rt.last_error = None;
        rt.last_poll_at = None;
        drop(rt);
        drop(slot);
        self.wake.notify_waiters();
        Ok(())
    }

    pub fn issue_pairing_code(&self, now_ms: u64) -> Result<(PairingChallengeInfo, TelegramStatus), StoreError> {
        let mut slot = self.store.lock().unwrap();
        let doc = self.load_locked(&mut slot)?;
        if doc.bot_token.is_none() {
            return Err(StoreError::Invalid("Configure a Telegram bot token before creating a pairing code"));
        }
        let code = generate_pairing_code().map_err(|e| StoreError::Io(e.into()))?;
        let normalized = super::model::normalize_pairing_code(&code).expect("generated code normalizes");
        let expires_at = now_ms.saturating_add(PAIRING_TTL_MS);

        let mut next = doc.clone();
        next.active_pairing = Some(StoredPairing {
            code_hash: sha256_hex(&normalized),
            expires_at,
            remaining_attempts: PAIRING_MAX_ATTEMPTS,
        });
        self.persist(&mut next)?;
        *doc = next;

        let rt = self.runtime.lock().unwrap();
        let status = self.status_from(doc, &rt, now_ms);
        Ok((PairingChallengeInfo { code, expires_at }, status))
    }

    pub fn cancel_pairing(&self) -> Result<(), StoreError> {
        let mut slot = self.store.lock().unwrap();
        let doc = self.load_locked(&mut slot)?;
        if doc.active_pairing.is_none() {
            return Ok(());
        }
        let mut next = doc.clone();
        next.active_pairing = None;
        self.persist(&mut next)?;
        *doc = next;
        Ok(())
    }

    pub fn try_complete_pairing(
        &self,
        normalized_code: &str,
        chat: PairedChat,
        now_ms: u64,
    ) -> Result<PairingOutcome, StoreError> {
        let mut slot = self.store.lock().unwrap();
        let doc = self.load_locked(&mut slot)?;
        let Some(challenge) = doc.active_pairing.clone() else {
            return Ok(PairingOutcome::NoChallenge);
        };
        let mut next = doc.clone();
        if now_ms > challenge.expires_at || challenge.remaining_attempts == 0 {
            next.active_pairing = None;
            self.persist(&mut next)?;
            *doc = next;
            return Ok(PairingOutcome::InvalidOrExpired);
        }
        let candidate_hash = sha256_hex(normalized_code);
        let matched = bool::from(candidate_hash.as_bytes().ct_eq(challenge.code_hash.as_bytes()));
        if !matched {
            let remaining = challenge.remaining_attempts.saturating_sub(1);
            next.active_pairing =
                if remaining == 0 { None } else { Some(StoredPairing { remaining_attempts: remaining, ..challenge }) };
            self.persist(&mut next)?;
            *doc = next;
            return Ok(PairingOutcome::InvalidOrExpired);
        }

        let existing_idx = next.paired_chats.iter().position(|c| c.chat_id == chat.chat_id);
        if existing_idx.is_none() && next.paired_chats.len() >= MAX_PAIRED_CHATS {
            return Ok(PairingOutcome::TooManyChats);
        }
        next.active_pairing = None;
        if let Some(idx) = existing_idx {
            next.paired_chats[idx] = chat.clone();
        } else {
            next.paired_chats.push(chat.clone());
        }
        if next.default_chat_id.is_none() {
            next.default_chat_id = Some(chat.chat_id);
        }
        self.persist(&mut next)?;
        *doc = next;

        let mut rt = self.runtime.lock().unwrap();
        if let Some(prev) = rt.principals.remove(&chat.chat_id) {
            prev.0.cancel();
        }
        rt.principals.insert(chat.chat_id, Principal(CancellationToken::new()));
        Ok(PairingOutcome::Paired(chat))
    }

    pub fn unpair_chat(&self, chat_id: i64, now_ms: u64) -> Result<TelegramStatus, StoreError> {
        let mut slot = self.store.lock().unwrap();
        let doc = self.load_locked(&mut slot)?;
        if !doc.paired_chats.iter().any(|c| c.chat_id == chat_id) {
            return Err(StoreError::NotFound("Paired Telegram chat not found"));
        }
        let mut next = doc.clone();
        next.paired_chats.retain(|c| c.chat_id != chat_id);
        next.bindings.retain(|b| b.chat_id != chat_id);
        next.mirrored_messages.retain(|m| m.chat_id != chat_id);
        next.callback_tokens.retain(|c| c.chat_id != chat_id);
        if next.default_chat_id == Some(chat_id) {
            next.default_chat_id = next.paired_chats.first().map(|c| c.chat_id);
        }
        self.persist(&mut next)?;
        *doc = next;

        let mut rt = self.runtime.lock().unwrap();
        if let Some(principal) = rt.principals.remove(&chat_id) {
            principal.0.cancel();
        }
        Ok(self.status_from(doc, &rt, now_ms))
    }

    pub fn set_binding(
        &self,
        thread_id: String,
        chat_id: i64,
        message_thread_id: Option<i64>,
        now_ms: u64,
    ) -> Result<TelegramStatus, StoreError> {
        let mut slot = self.store.lock().unwrap();
        let doc = self.load_locked(&mut slot)?;
        if !doc.paired_chats.iter().any(|c| c.chat_id == chat_id) {
            return Err(StoreError::Invalid("chatId must reference a paired Telegram chat"));
        }
        let mut next = doc.clone();
        let existing = next.bindings.iter().position(|b| b.thread_id == thread_id);
        if existing.is_none() && next.bindings.len() >= MAX_BINDINGS {
            next.bindings.remove(0);
        }
        let binding = ThreadBinding { thread_id, chat_id, message_thread_id, created_at: now_ms };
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
        let mut next = doc.clone();
        next.bindings.retain(|b| b.thread_id != thread_id);
        self.persist(&mut next)?;
        *doc = next;

        let rt = self.runtime.lock().unwrap();
        Ok(self.status_from(doc, &rt, now_ms))
    }

    pub(super) fn poll_snapshot(&self) -> Result<Option<PollSnapshot>, StoreError> {
        let mut slot = self.store.lock().unwrap();
        let doc = self.load_locked(&mut slot)?;
        if !doc.enabled {
            return Ok(None);
        }
        let Some(ref bot_token) = doc.bot_token else {
            return Ok(None);
        };
        Ok(Some(PollSnapshot { bot_token: bot_token.clone(), last_update_id: doc.last_update_id }))
    }

    pub(super) fn advance_update_offset(&self, update_id: i64) -> Result<(), StoreError> {
        let mut slot = self.store.lock().unwrap();
        let doc = self.load_locked(&mut slot)?;
        if doc.last_update_id.is_some_and(|cur| cur >= update_id) {
            return Ok(());
        }
        let mut next = doc.clone();
        next.last_update_id = Some(update_id);
        self.persist(&mut next)?;
        *doc = next;
        Ok(())
    }

    pub(super) fn set_running(&self, running: bool) {
        self.runtime.lock().unwrap().running = running;
    }

    pub(super) fn set_poll_ok(&self, now_ms: u64) {
        let mut rt = self.runtime.lock().unwrap();
        rt.last_poll_at = Some(now_ms);
        rt.last_error = None;
    }

    pub(super) fn set_last_error(&self, err: Option<String>) {
        self.runtime.lock().unwrap().last_error = err;
    }

    pub(super) fn revoke_all_principals(&self) {
        let mut rt = self.runtime.lock().unwrap();
        cancel_all_principals(&mut rt);
        rt.running = false;
    }

    /// Verifies that the bridge is enabled and `(chat_id, from_user_id)` is an authorized paired
    /// sender, returning a live `Principal` bound to that chat (revoked immediately on unpair,
    /// disable, token change, or server shutdown).
    pub(super) fn principal_for_authorized_sender(&self, chat_id: i64, from_user_id: i64) -> Option<Principal> {
        let mut slot = self.store.lock().unwrap();
        let doc = self.load_locked(&mut slot).ok()?;
        if !doc.enabled || doc.bot_token.is_none() {
            return None;
        }
        let authorized = doc.paired_chats.iter().any(|c| c.chat_id == chat_id && c.paired_by_user_id == from_user_id);
        if !authorized {
            return None;
        }
        let mut rt = self.runtime.lock().unwrap();
        let entry = rt.principals.entry(chat_id).or_insert_with(|| Principal(CancellationToken::new()));
        if entry.live().is_err() {
            *entry = Principal(CancellationToken::new());
        }
        Some(entry.clone())
    }

    pub(super) fn resolve_outbound_target(&self, thread_id: &str) -> Option<(String, i64, Option<i64>)> {
        let mut slot = self.store.lock().unwrap();
        let doc = self.load_locked(&mut slot).ok()?;
        if !doc.enabled {
            return None;
        }
        let token = doc.bot_token.clone()?;
        if let Some(binding) = doc.bindings.iter().find(|b| b.thread_id == thread_id)
            && doc.paired_chats.iter().any(|c| c.chat_id == binding.chat_id)
        {
            return Some((token, binding.chat_id, binding.message_thread_id));
        }
        if doc.auto_mirror_new_threads
            && let Some(default_chat) = doc.default_chat_id
            && doc.paired_chats.iter().any(|c| c.chat_id == default_chat)
        {
            return Some((token, default_chat, None));
        }
        None
    }

    pub(super) fn is_direct_message_mirrored(&self, thread_id: &str, message_id: &str) -> bool {
        let mut slot = self.store.lock().unwrap();
        let Ok(doc) = self.load_locked(&mut slot) else { return false };
        doc.mirrored_direct_ids.iter().any(|(t, m)| t == thread_id && m == message_id)
    }

    pub(super) fn register_callback_tokens(&self, items: Vec<CallbackTarget>) -> Result<(), StoreError> {
        if items.is_empty() {
            return Ok(());
        }
        let mut slot = self.store.lock().unwrap();
        let doc = self.load_locked(&mut slot)?;
        let mut next = doc.clone();
        next.callback_tokens.extend(items);
        if next.callback_tokens.len() > MAX_CALLBACK_TOKENS {
            let excess = next.callback_tokens.len() - MAX_CALLBACK_TOKENS;
            next.callback_tokens.drain(..excess);
        }
        self.persist(&mut next)?;
        *doc = next;
        Ok(())
    }

    pub(super) fn remove_callback_tokens(&self, tokens: &[String]) {
        if tokens.is_empty() {
            return;
        }
        let mut slot = self.store.lock().unwrap();
        let Ok(doc) = self.load_locked(&mut slot) else { return };
        let mut next = doc.clone();
        next.callback_tokens.retain(|c| !tokens.iter().any(|t| t == &c.token));
        if self.persist(&mut next).is_ok() {
            *doc = next;
        }
    }

    pub(super) fn lookup_callback_token(&self, token: &str) -> Option<CallbackTarget> {
        let mut slot = self.store.lock().unwrap();
        let doc = self.load_locked(&mut slot).ok()?;
        doc.callback_tokens.iter().find(|c| c.token == token).cloned()
    }

    pub(super) fn record_mirrored_message(&self, entry: MirroredMessage) -> Result<(), StoreError> {
        let mut slot = self.store.lock().unwrap();
        let doc = self.load_locked(&mut slot)?;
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

    pub(super) fn resolve_inbound_route(
        &self,
        chat_id: i64,
        message_thread_id: Option<i64>,
        reply_to_tg_msg_id: Option<i64>,
    ) -> InboundRoute {
        let mut slot = self.store.lock().unwrap();
        let Ok(doc) = self.load_locked(&mut slot) else { return InboundRoute::Ambiguous };

        if let Some(reply_id) = reply_to_tg_msg_id
            && let Some(mirrored) =
                doc.mirrored_messages.iter().rev().find(|m| m.chat_id == chat_id && m.telegram_message_id == reply_id)
        {
            return InboundRoute::ExactMessage {
                thread_id: mirrored.thread_id.clone(),
                in_reply_to: mirrored.is_agent.then(|| mirrored.direct_message_id.clone()),
                source_ref: mirrored.is_agent.then(|| mirrored.source_ref.clone()).flatten(),
            };
        }

        // Check unique explicit binding for `(chat_id, message_thread_id)`.
        let bound: Vec<&str> = doc
            .bindings
            .iter()
            .filter(|b| b.chat_id == chat_id && b.message_thread_id == message_thread_id)
            .map(|b| b.thread_id.as_str())
            .collect();
        if bound.len() == 1 {
            // A topic binding is dedicated to that thread.
            // For the chat root (`None`), ensure no other auto-mirrored thread shares it.
            if message_thread_id.is_some() {
                return InboundRoute::DedicatedBinding { thread_id: bound[0].to_owned() };
            }
            let other_mirrored = doc
                .mirrored_messages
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

        // No explicit binding: allow plain text without swipe-reply ONLY when exactly one thread
        // has been mirrored in this `(chat_id, message_thread_id)` scope (further verified
        // against active Direct threads by the worker).
        let mut distinct: HashSet<&str> = HashSet::new();
        for m in &doc.mirrored_messages {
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
}

pub(super) fn random_callback_token() -> Result<String, &'static str> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| "Secure random source unavailable")?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

fn generate_pairing_code() -> Result<String, &'static str> {
    let mut entropy = [0u8; 10];
    getrandom::fill(&mut entropy).map_err(|_| "Secure random source unavailable")?;
    let chars: Vec<char> = entropy.iter().map(|b| PAIRING_ALPHABET[(*b as usize) & 31] as char).collect();
    let left: String = chars[..5].iter().collect();
    let right: String = chars[5..].iter().collect();
    Ok(format!("CN-{left}-{right}"))
}

fn sha256_hex(input: &str) -> String {
    let digest = Sha256::digest(input.as_bytes());
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn cancel_all_principals(rt: &mut RuntimeState) {
    for (_, principal) in rt.principals.drain() {
        principal.0.cancel();
    }
}
