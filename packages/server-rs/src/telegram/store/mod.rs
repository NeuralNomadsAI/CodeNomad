//! Atomic owner-only persistence, one-time pairing verification, thread/chat bindings,
//! mirrored message/callback indices, epoch fencing, and shutdown-linked revocable Principals.
mod mirror;

use std::{
    collections::HashMap,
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
    MAX_OUTBOUND_QUEUE, MAX_PAIRED_CHATS, MAX_STORE_BYTES, PAIRING_MAX_ATTEMPTS, PAIRING_TTL_MS, PairedChat,
    PairingChallengeInfo, PairingPreview, TelegramStatus, ThreadBinding, mask_bot_token, validate_bot_token,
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

struct RuntimeState {
    config_epoch: u64,
    running: bool,
    last_error: Option<String>,
    last_poll_at: Option<u64>,
    shutdown: CancellationToken,
    principals: HashMap<i64, Principal>,
}

impl Default for RuntimeState {
    fn default() -> Self {
        Self {
            config_epoch: 1,
            running: false,
            last_error: None,
            last_poll_at: None,
            shutdown: CancellationToken::new(),
            principals: HashMap::new(),
        }
    }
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

/// Snapshot of active bot credentials for one poll cycle (intentionally does not derive `Debug`).
#[derive(Clone)]
pub struct PollSnapshot {
    pub epoch: u64,
    pub bot_token: String,
    pub bot_username: Option<String>,
    pub last_update_id: Option<i64>,
}

/// Snapshot of resolved outbound target and config epoch for one mirror send.
#[derive(Clone)]
pub struct OutboundTarget {
    pub epoch: u64,
    pub bot_token: String,
    pub chat_id: i64,
    pub message_thread_id: Option<i64>,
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

    pub(super) fn attach_shutdown(&self, stop: CancellationToken) {
        let mut rt = self.runtime.lock().unwrap();
        cancel_all_principals(&mut rt);
        rt.shutdown = stop;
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
                    let mut parsed: PersistedStore =
                        serde_json::from_slice(&bytes).map_err(|e| StoreError::Io(e.to_string()))?;
                    if parsed.version != STORE_VERSION {
                        return Err(StoreError::Io("unsupported telegram bridge store version".into()));
                    }
                    if let Some(ref token) = parsed.bot_token {
                        match validate_bot_token(token) {
                            Ok(valid) => parsed.bot_token = Some(valid),
                            Err(_) => return Err(StoreError::Io("persisted telegram bot token is malformed".into())),
                        }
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
        let prev_enabled = next.enabled;

        if let Some((token, bot_id, bot_username)) = update.bot_token {
            let bot_switched = next.bot_id.is_some_and(|prev| prev != bot_id);
            token_changed = next.bot_token.as_deref() != Some(token.as_str()) || bot_switched;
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
            if bot_switched {
                next.paired_chats.clear();
                next.bindings.clear();
                next.default_chat_id = None;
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
        let enabled_changed = doc.enabled != prev_enabled;
        if token_changed || enabled_changed {
            rt.config_epoch = rt.config_epoch.wrapping_add(1);
        }
        if token_changed || !doc.enabled {
            cancel_all_principals(&mut rt);
        }
        if token_changed || (enabled_changed && doc.enabled) {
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
        rt.config_epoch = rt.config_epoch.wrapping_add(1);
        cancel_all_principals(&mut rt);
        rt.running = false;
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

    pub fn try_complete_pairing_at_epoch(
        &self,
        expected_epoch: Option<u64>,
        normalized_code: &str,
        chat: PairedChat,
        now_ms: u64,
    ) -> Result<PairingOutcome, StoreError> {
        let mut slot = self.store.lock().unwrap();
        let doc = self.load_locked(&mut slot)?;
        if !doc.enabled || doc.bot_token.is_none() {
            return Ok(PairingOutcome::NoChallenge);
        }
        {
            let rt = self.runtime.lock().unwrap();
            if expected_epoch.is_some_and(|e| e != rt.config_epoch) || rt.shutdown.is_cancelled() {
                return Ok(PairingOutcome::NoChallenge);
            }
        }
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
        let child = rt.shutdown.child_token();
        rt.principals.insert(chat.chat_id, Principal(child));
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
