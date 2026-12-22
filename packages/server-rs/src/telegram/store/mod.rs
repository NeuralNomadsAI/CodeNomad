//! Atomic owner-only persistence with OS-protected bot tokens, one-time pairing verification,
//! thread/chat bindings, mirrored message/callback indices, epoch fencing, and shutdown-linked
//! revocable Principals.
mod mirror;
mod types;

use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
};

use subtle::ConstantTimeEq;
use tokio::sync::{Notify, mpsc};
use tokio_util::sync::CancellationToken;

pub use types::{
    CallbackTarget, ConfigUpdate, InboundRoute, MirroredMessage, OutboundEvent, OutboundTarget, PairingOutcome,
    PollSnapshot, StoreError,
};
use types::{LoadedStore, PersistedStore, PersistedToken, RuntimeState, STORE_VERSION, StoredPairing, TokenState};

use super::{
    model::{
        MAX_OUTBOUND_QUEUE, MAX_PAIRED_CHATS, MAX_STORE_BYTES, PAIRING_MAX_ATTEMPTS, PAIRING_TTL_MS, PairedChat,
        PairingChallengeInfo, PairingPreview, TelegramStatus, validate_bot_token,
    },
    secret::{ProtectedToken, SecretBackend, SystemSecretBackend},
};
use crate::{
    auth::Principal,
    direct::bridge_common::{generate_pairing_code, hash_pairing_code},
    fs_util::private_io,
    shared::panic_guard::Lock,
};

pub(super) use crate::direct::bridge_common::random_callback_token;

const STORE_FILENAME: &str = "telegram-bridge.json";

/// Lock order: always acquire `store` before `runtime` whenever both are needed.
pub struct TelegramState {
    file: PathBuf,
    secret: Arc<dyn SecretBackend>,
    store: Lock<Option<LoadedStore>>,
    runtime: Lock<RuntimeState>,
    outbound_tx: mpsc::Sender<OutboundEvent>,
    outbound_rx: Lock<Option<mpsc::Receiver<OutboundEvent>>>,
    pub(super) wake: Notify,
    #[cfg(test)]
    pub(super) test_api_base: Lock<Option<String>>,
    #[cfg(test)]
    pub(super) test_poll_timeout_secs: Lock<Option<u64>>,
    #[cfg(test)]
    test_secret: Lock<Option<Arc<dyn SecretBackend>>>,
}

impl TelegramState {
    pub fn new(data_dir: &Path) -> Self {
        Self::with_secret_backend(data_dir, Arc::new(SystemSecretBackend))
    }

    pub(crate) fn with_secret_backend(data_dir: &Path, secret: Arc<dyn SecretBackend>) -> Self {
        let (outbound_tx, outbound_rx) = mpsc::channel(MAX_OUTBOUND_QUEUE);
        Self {
            file: data_dir.join(STORE_FILENAME),
            secret,
            store: Lock::new(None),
            runtime: Lock::new(RuntimeState::default()),
            outbound_tx,
            outbound_rx: Lock::new(Some(outbound_rx)),
            wake: Notify::new(),
            #[cfg(test)]
            test_api_base: Lock::new(None),
            #[cfg(test)]
            test_poll_timeout_secs: Lock::new(None),
            #[cfg(test)]
            test_secret: Lock::new(None),
        }
    }

    fn secret_backend(&self) -> Arc<dyn SecretBackend> {
        #[cfg(test)]
        if let Some(overridden) = self.test_secret.lock().unwrap().as_ref() {
            return overridden.clone();
        }
        self.secret.clone()
    }

    #[cfg(test)]
    pub fn set_test_secret_backend(&self, secret: Arc<dyn SecretBackend>) {
        let mut slot = self.store.lock().unwrap();
        *self.test_secret.lock().unwrap() = Some(secret);
        *slot = None;
    }

    fn data_dir(&self) -> &Path {
        self.file.parent().unwrap_or_else(|| Path::new("."))
    }

    #[cfg(test)]
    pub(in crate::telegram) fn secret_backend_for_test(&self) -> Arc<dyn SecretBackend> {
        self.secret_backend()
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

    fn read_raw_persisted(&self) -> Result<Option<PersistedStore>, StoreError> {
        match fs::File::open(&self.file) {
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
                Ok(Some(parsed))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(StoreError::Io(e.to_string())),
        }
    }

    fn load_locked<'a>(&self, slot: &'a mut Option<LoadedStore>) -> Result<&'a mut LoadedStore, StoreError> {
        let (doc, unlocked_now) = self.load_locked_raw(slot)?;
        if unlocked_now {
            self.wake.notify_waiters();
        }
        Ok(doc)
    }

    fn load_locked_raw<'a>(
        &self,
        slot: &'a mut Option<LoadedStore>,
    ) -> Result<(&'a mut LoadedStore, bool), StoreError> {
        let secret = self.secret_backend();
        let mut unlocked_now = false;
        if slot.is_none() {
            let loaded = match self.read_raw_persisted()? {
                None => LoadedStore::default(),
                Some(parsed) => {
                    if parsed.bot_token.is_some() && parsed.bot_token_protected.is_some() {
                        return Err(StoreError::Io(
                            "telegram bridge store contains both plaintext and protected bot tokens".into(),
                        ));
                    }
                    match (parsed.bot_token.clone(), parsed.bot_token_protected.clone()) {
                        (None, None) => LoadedStore::from_persisted(parsed, TokenState::None),
                        (None, Some(protected)) => {
                            let token_state = match secret.unprotect(&protected) {
                                Ok(plaintext) => {
                                    TokenState::Available { plaintext, persisted: PersistedToken::Protected(protected) }
                                }
                                Err(err) => {
                                    TokenState::Locked { reason: err.message().to_owned(), persisted: protected }
                                }
                            };
                            LoadedStore::from_persisted(parsed, token_state)
                        }
                        (Some(raw), None) => {
                            let valid = validate_bot_token(&raw)
                                .map_err(|_| StoreError::Io("persisted telegram bot token is malformed".into()))?;
                            if secret.uses_os_protection() {
                                let protected = secret
                                    .protect(self.data_dir(), &valid)
                                    .map_err(|err| StoreError::Secret(err.message().to_owned()))?;
                                let mut migrated = LoadedStore::from_persisted(
                                    parsed,
                                    TokenState::Available {
                                        plaintext: valid,
                                        persisted: PersistedToken::Protected(protected.clone()),
                                    },
                                );
                                if let Err(err) = self.persist(&mut migrated) {
                                    let _ = secret.delete(&protected);
                                    return Err(err);
                                }
                                migrated
                            } else {
                                LoadedStore::from_persisted(
                                    parsed,
                                    TokenState::Available {
                                        plaintext: valid.clone(),
                                        persisted: PersistedToken::PlaintextOwnerOnly(valid),
                                    },
                                )
                            }
                        }
                        (Some(_), Some(_)) => unreachable!("dual-field case rejected above"),
                    }
                }
            };
            *slot = Some(loaded);
        } else if let Some(doc) = slot.as_mut()
            && let TokenState::Locked { persisted, .. } = &doc.token
        {
            let persisted = persisted.clone();
            match secret.unprotect(&persisted) {
                Ok(plaintext) => {
                    doc.token = TokenState::Available { plaintext, persisted: PersistedToken::Protected(persisted) };
                    unlocked_now = true;
                }
                Err(err) => {
                    doc.token = TokenState::Locked { reason: err.message().to_owned(), persisted };
                }
            }
        }
        Ok((slot.as_mut().expect("loaded telegram store"), unlocked_now))
    }

    fn persist(&self, doc: &mut LoadedStore) -> Result<(), StoreError> {
        let uses_os_protection = self.secret_backend().uses_os_protection();
        let bytes = loop {
            let wire = doc.to_persisted(uses_os_protection)?;
            let encoded = serde_json::to_vec(&wire).map_err(|e| StoreError::Io(e.to_string()))?;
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

    fn status_from(&self, doc: &LoadedStore, rt: &RuntimeState, now_ms: u64) -> TelegramStatus {
        let active_pairing = doc.active_pairing.as_ref().and_then(|p| {
            (now_ms <= p.expires_at && p.remaining_attempts > 0)
                .then_some(PairingPreview { expires_at: p.expires_at, remaining_attempts: p.remaining_attempts })
        });
        TelegramStatus {
            configured: doc.is_configured(),
            enabled: doc.enabled && doc.is_configured(),
            running: rt.running && !doc.is_locked(),
            bot_id: doc.bot_id,
            bot_username: doc.bot_username.clone(),
            bot_topics_enabled: doc.bot_topics_enabled,
            masked_token: doc.masked_token(),
            auto_mirror_new_threads: doc.auto_mirror_new_threads,
            default_chat_id: doc.default_chat_id,
            active_pairing,
            paired_chats: doc.paired_chats.clone(),
            bindings: doc.bindings.clone(),
            last_error: doc.lock_error().or_else(|| rt.last_error.clone()),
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
        let secret = self.secret_backend();
        let mut slot = self.store.lock().unwrap();
        let doc = self.load_locked(&mut slot)?;
        if update.bot_token.is_none() {
            doc.ensure_unlocked()?;
        }

        let mut next = doc.clone();
        let mut token_changed = false;
        let prev_enabled = next.enabled;
        let old_protected = doc.protected_token().cloned();
        let mut newly_created_protected: Option<ProtectedToken> = None;

        if let Some((token, bot_id, bot_username)) = update.bot_token {
            let bot_switched = next.bot_id.is_some_and(|prev| prev != bot_id);
            let was_locked = next.is_locked();
            let same_plaintext = !was_locked && next.plaintext_token() == Some(token.as_str());
            token_changed = was_locked || !same_plaintext || bot_switched;
            if !same_plaintext {
                if secret.uses_os_protection() {
                    let protected = secret
                        .protect(self.data_dir(), &token)
                        .map_err(|err| StoreError::Secret(err.message().to_owned()))?;
                    newly_created_protected = Some(protected.clone());
                    next.token =
                        TokenState::Available { plaintext: token, persisted: PersistedToken::Protected(protected) };
                } else {
                    next.token = TokenState::Available {
                        plaintext: token.clone(),
                        persisted: PersistedToken::PlaintextOwnerOnly(token),
                    };
                }
            }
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
                next.bot_topics_enabled = false;
            }
        }
        if let Some(topics_enabled) = update.bot_topics_enabled {
            next.bot_topics_enabled = topics_enabled;
        }
        if let Some(enabled) = update.enabled {
            if enabled && !next.is_configured() {
                if let Some(created) = newly_created_protected {
                    let _ = secret.delete(&created);
                }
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
                if let Some(created) = newly_created_protected {
                    let _ = secret.delete(&created);
                }
                return Err(StoreError::Invalid("defaultChatId must reference a paired Telegram chat"));
            }
            next.default_chat_id = default_chat;
        }

        if let Err(err) = self.persist(&mut next) {
            if let Some(created) = newly_created_protected {
                let _ = secret.delete(&created);
            }
            return Err(err);
        }
        *doc = next;

        if let (Some(old), Some(created)) = (old_protected, newly_created_protected)
            && old != created
            && let Err(err) = secret.delete(&old)
        {
            eprintln!("telegram bridge previous secret cleanup failed: {}", err.message());
        }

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
        let secret = self.secret_backend();
        let mut slot = self.store.lock().unwrap();
        let old_protected = if let Some(doc) = slot.as_ref() {
            doc.protected_token().cloned()
        } else {
            self.read_raw_persisted().ok().flatten().and_then(|raw| raw.bot_token_protected)
        };
        let mut next = LoadedStore::default();
        self.persist(&mut next)?;
        *slot = Some(next);

        if let Some(old) = old_protected
            && let Err(err) = secret.delete(&old)
        {
            eprintln!("telegram bridge secret cleanup failed: {}", err.message());
        }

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
        doc.ensure_unlocked()?;
        if doc.plaintext_token().is_none() {
            return Err(StoreError::Invalid("Configure a Telegram bot token before creating a pairing code"));
        }
        let code = generate_pairing_code().map_err(|e| StoreError::Io(e.into()))?;
        let normalized = super::model::normalize_pairing_code(&code).expect("generated code normalizes");
        let expires_at = now_ms.saturating_add(PAIRING_TTL_MS);

        let mut next = doc.clone();
        next.active_pairing = Some(StoredPairing {
            code_hash: hash_pairing_code(&normalized),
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
        doc.ensure_unlocked()?;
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
        if !doc.enabled || doc.plaintext_token().is_none() {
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
        let candidate_hash = hash_pairing_code(normalized_code);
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
        doc.ensure_unlocked()?;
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

    pub fn topic_creation_context(&self, chat_id: i64) -> Result<(u64, String, bool, bool), StoreError> {
        let mut slot = self.store.lock().unwrap();
        let doc = self.load_locked(&mut slot)?;
        doc.ensure_unlocked()?;
        let token = doc
            .plaintext_token()
            .ok_or(StoreError::Invalid("Configure a Telegram bot token before creating a topic"))?
            .to_owned();
        let chat = doc
            .paired_chats
            .iter()
            .find(|c| c.chat_id == chat_id)
            .ok_or(StoreError::Invalid("chatId must reference a paired Telegram chat"))?;
        let epoch = self.runtime.lock().unwrap().config_epoch;
        Ok((epoch, token, chat.chat_type == "private", doc.bot_topics_enabled))
    }

    pub fn mark_bot_topics_enabled(&self, expected_epoch: u64, enabled: bool) -> Result<(), StoreError> {
        let mut slot = self.store.lock().unwrap();
        let doc = self.load_locked(&mut slot)?;
        doc.ensure_unlocked()?;
        let rt_epoch = self.runtime.lock().unwrap().config_epoch;
        if !doc.is_configured() || rt_epoch != expected_epoch {
            return Err(StoreError::Invalid("Telegram configuration changed while updating topic settings"));
        }
        if doc.bot_topics_enabled == enabled {
            return Ok(());
        }
        let mut next = doc.clone();
        next.bot_topics_enabled = enabled;
        self.persist(&mut next)?;
        *doc = next;
        Ok(())
    }

    /// Resolves the exact `(chat_id, message_thread_id)` for `POST /api/telegram/test`.
    /// When `thread_id` is supplied, requires an explicit binding for that thread to a paired chat
    /// and never falls back to the root chat so test messages cannot leak outside a chosen topic.
    pub fn resolve_test_target(
        &self,
        thread_id: Option<&str>,
        chat_id: Option<i64>,
    ) -> Result<OutboundTarget, StoreError> {
        let mut slot = self.store.lock().unwrap();
        let doc = self.load_locked(&mut slot)?;
        doc.ensure_unlocked()?;
        let token = doc
            .plaintext_token()
            .ok_or(StoreError::Invalid("Configure a Telegram bot token before testing"))?
            .to_owned();
        if !doc.enabled {
            return Err(StoreError::Invalid("Enable the Telegram bridge before sending a test message"));
        }
        let (target_chat, target_topic) = if let Some(tid) = thread_id {
            let binding = doc
                .bindings
                .iter()
                .find(|b| b.thread_id == tid)
                .ok_or(StoreError::NotFound("Direct thread is not bound to Telegram"))?;
            if let Some(cid) = chat_id
                && cid != binding.chat_id
            {
                return Err(StoreError::Invalid("chatId does not match the bound Telegram chat for this thread"));
            }
            if !doc.paired_chats.iter().any(|c| c.chat_id == binding.chat_id) {
                return Err(StoreError::Invalid("Bound Telegram chat is no longer paired"));
            }
            (binding.chat_id, binding.message_thread_id)
        } else {
            let cid =
                chat_id.or(doc.default_chat_id).ok_or(StoreError::Invalid("Pair a Telegram chat before testing"))?;
            if !doc.paired_chats.iter().any(|c| c.chat_id == cid) {
                return Err(StoreError::Invalid("chatId must reference a paired Telegram chat"));
            }
            (cid, None)
        };
        let epoch = self.runtime.lock().unwrap().config_epoch;
        Ok(OutboundTarget { epoch, bot_token: token, chat_id: target_chat, message_thread_id: target_topic })
    }
}

fn cancel_all_principals(rt: &mut RuntimeState) {
    for (_, principal) in rt.principals.drain() {
        principal.0.cancel();
    }
}
