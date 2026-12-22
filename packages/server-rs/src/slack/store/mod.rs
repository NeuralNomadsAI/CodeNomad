//! Atomic owner-only persistence with dual OS-protected tokens (`xoxb-` and `xapp-`),
//! one-time pairing verification, thread/DM bindings, mirrored message/callback indices,
//! epoch fencing, and shutdown-linked revocable Principals.
mod mirror;
mod types;

use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
};

use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use tokio::sync::{Notify, mpsc};
use tokio_util::sync::CancellationToken;

pub use types::{
    CallbackTarget, ConfigUpdate, InboundRoute, MirroredMessage, OutboundEvent, OutboundTarget, PairingOutcome,
    SocketSnapshot, StoreError, VerifiedBot,
};
use types::{LoadedStore, PersistedStore, PersistedToken, RuntimeState, STORE_VERSION, StoredPairing, TokenState};

use super::{
    model::{
        MAX_OUTBOUND_QUEUE, MAX_PAIRED_CHANNELS, MAX_STORE_BYTES, PAIRING_MAX_ATTEMPTS, PAIRING_TTL_MS, PairedChannel,
        PairingChallengeInfo, PairingPreview, SlackStatus, validate_app_token, validate_bot_token,
    },
    secret::{
        ProtectedToken, SLACK_APP_TOKEN_SCOPE, SLACK_BOT_TOKEN_SCOPE, ScopedSecretBackend, SystemScopedSecretBackend,
    },
};
use crate::{
    auth::Principal,
    direct::{bridge_common::generate_pairing_code, secret::SecretScope},
    fs_util::private_io,
    shared::panic_guard::Lock,
};

pub(super) use crate::direct::bridge_common::random_callback_token;

const STORE_FILENAME: &str = "slack-bridge.json";

/// Lock order: always acquire `store` before `runtime` whenever both are needed.
pub struct SlackState {
    file: PathBuf,
    secret: Arc<dyn ScopedSecretBackend>,
    store: Lock<Option<LoadedStore>>,
    runtime: Lock<RuntimeState>,
    outbound_tx: mpsc::Sender<OutboundEvent>,
    outbound_rx: Lock<Option<mpsc::Receiver<OutboundEvent>>>,
    pub(super) wake: Notify,
    #[cfg(test)]
    pub(super) test_api_base: Lock<Option<String>>,
    #[cfg(test)]
    test_secret: Lock<Option<Arc<dyn ScopedSecretBackend>>>,
}

impl SlackState {
    pub fn new(data_dir: &Path) -> Self {
        Self::with_secret_backend(data_dir, Arc::new(SystemScopedSecretBackend))
    }

    pub(crate) fn with_secret_backend(data_dir: &Path, secret: Arc<dyn ScopedSecretBackend>) -> Self {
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
            test_secret: Lock::new(None),
        }
    }

    fn secret_backend(&self) -> Arc<dyn ScopedSecretBackend> {
        #[cfg(test)]
        if let Some(overridden) = self.test_secret.lock().unwrap().as_ref() {
            return overridden.clone();
        }
        self.secret.clone()
    }

    #[cfg(test)]
    #[allow(dead_code)]
    pub fn set_test_secret_backend(&self, secret: Arc<dyn ScopedSecretBackend>) {
        let mut slot = self.store.lock().unwrap();
        *self.test_secret.lock().unwrap() = Some(secret);
        *slot = None;
    }

    #[cfg(test)]
    pub fn set_test_api_base(&self, base: Option<String>) {
        *self.test_api_base.lock().unwrap() = base;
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

    fn data_dir(&self) -> &Path {
        self.file.parent().unwrap_or_else(|| Path::new("."))
    }

    pub(super) fn attach_shutdown(&self, stop: CancellationToken) {
        let mut rt = self.runtime.lock().unwrap();
        cancel_all_principals(&mut rt);
        rt.shutdown = stop;
    }

    pub(super) fn take_outbound_rx(&self) -> Option<mpsc::Receiver<OutboundEvent>> {
        self.outbound_rx.lock().unwrap().take()
    }

    /// Non-blocking notification from `direct` whenever an agent message or non-bridge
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
                    return Err(StoreError::Io("slack bridge store exceeds size bound".into()));
                }
                let parsed: PersistedStore =
                    serde_json::from_slice(&bytes).map_err(|e| StoreError::Io(e.to_string()))?;
                if parsed.version != STORE_VERSION {
                    return Err(StoreError::Io("unsupported slack bridge store version".into()));
                }
                Ok(Some(parsed))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(StoreError::Io(e.to_string())),
        }
    }

    fn load_token_pair(
        &self,
        secret: &dyn ScopedSecretBackend,
        scope: &'static SecretScope,
        plaintext: Option<String>,
        protected: Option<ProtectedToken>,
        validate: fn(&str) -> Result<String, &'static str>,
        created_out: &mut Vec<(&'static SecretScope, ProtectedToken)>,
    ) -> Result<(TokenState, bool), StoreError> {
        if plaintext.is_some() && protected.is_some() {
            return Err(StoreError::Io(format!(
                "slack bridge store contains both plaintext and protected {}",
                scope.token_label
            )));
        }
        match (plaintext, protected) {
            (None, None) => Ok((TokenState::None, false)),
            (None, Some(prot)) => match secret.unprotect(scope, &prot) {
                Ok(plain) => {
                    Ok((TokenState::Available { plaintext: plain, persisted: PersistedToken::Protected(prot) }, false))
                }
                Err(err) => Ok((TokenState::Locked { reason: err.message().to_owned(), persisted: prot }, false)),
            },
            (Some(raw), None) => {
                let valid = validate(&raw)
                    .map_err(|_| StoreError::Io(format!("persisted {} is malformed", scope.token_label)))?;
                if secret.uses_os_protection() {
                    let prot = secret
                        .protect(scope, self.data_dir(), &valid)
                        .map_err(|err| StoreError::Secret(err.message().to_owned()))?;
                    created_out.push((scope, prot.clone()));
                    Ok((TokenState::Available { plaintext: valid, persisted: PersistedToken::Protected(prot) }, true))
                } else {
                    Ok((
                        TokenState::Available {
                            plaintext: valid.clone(),
                            persisted: PersistedToken::PlaintextOwnerOnly(valid),
                        },
                        false,
                    ))
                }
            }
            (Some(_), Some(_)) => unreachable!("dual-field case rejected above"),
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
                    let mut migrated_secrets = Vec::new();
                    let (bot_state, bot_migrated) = match self.load_token_pair(
                        secret.as_ref(),
                        &SLACK_BOT_TOKEN_SCOPE,
                        parsed.bot_token.clone(),
                        parsed.bot_token_protected.clone(),
                        validate_bot_token,
                        &mut migrated_secrets,
                    ) {
                        Ok(res) => res,
                        Err(err) => {
                            cleanup_secrets(secret.as_ref(), &migrated_secrets);
                            return Err(err);
                        }
                    };
                    let (app_state, app_migrated) = match self.load_token_pair(
                        secret.as_ref(),
                        &SLACK_APP_TOKEN_SCOPE,
                        parsed.app_token.clone(),
                        parsed.app_token_protected.clone(),
                        validate_app_token,
                        &mut migrated_secrets,
                    ) {
                        Ok(res) => res,
                        Err(err) => {
                            cleanup_secrets(secret.as_ref(), &migrated_secrets);
                            return Err(err);
                        }
                    };
                    let mut doc = LoadedStore::from_persisted(parsed, bot_state, app_state);
                    if (bot_migrated || app_migrated)
                        && let Err(err) = self.persist(&mut doc)
                    {
                        cleanup_secrets(secret.as_ref(), &migrated_secrets);
                        return Err(err);
                    }
                    doc
                }
            };
            *slot = Some(loaded);
        } else if let Some(doc) = slot.as_mut() {
            let was_locked = doc.is_locked();
            if let TokenState::Locked { persisted, .. } = &doc.bot_token {
                let prot = persisted.clone();
                doc.bot_token = match secret.unprotect(&SLACK_BOT_TOKEN_SCOPE, &prot) {
                    Ok(plaintext) => TokenState::Available { plaintext, persisted: PersistedToken::Protected(prot) },
                    Err(err) => TokenState::Locked { reason: err.message().to_owned(), persisted: prot },
                };
            }
            if let TokenState::Locked { persisted, .. } = &doc.app_token {
                let prot = persisted.clone();
                doc.app_token = match secret.unprotect(&SLACK_APP_TOKEN_SCOPE, &prot) {
                    Ok(plaintext) => TokenState::Available { plaintext, persisted: PersistedToken::Protected(prot) },
                    Err(err) => TokenState::Locked { reason: err.message().to_owned(), persisted: prot },
                };
            }
            if was_locked && !doc.is_locked() {
                unlocked_now = true;
            }
        }
        Ok((slot.as_mut().expect("loaded slack store"), unlocked_now))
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
                return Err(StoreError::Io("slack bridge store exceeds size bound".into()));
            }
        };
        if let Some(parent) = self.file.parent() {
            private_io::private_directory(parent).map_err(|e| StoreError::Io(e.to_string()))?;
        }
        private_io::write_private(&self.file, &bytes).map_err(|e| StoreError::Io(e.to_string()))
    }

    fn status_from(&self, doc: &LoadedStore, rt: &RuntimeState, now_ms: u64) -> SlackStatus {
        let active_pairing = doc.active_pairing.as_ref().and_then(|p| {
            (now_ms <= p.expires_at && p.remaining_attempts > 0)
                .then_some(PairingPreview { expires_at: p.expires_at, remaining_attempts: p.remaining_attempts })
        });
        SlackStatus {
            configured: doc.is_configured(),
            enabled: doc.enabled && doc.is_configured(),
            running: rt.running && !doc.is_locked(),
            team_id: doc.team_id.clone(),
            team_name: doc.team_name.clone(),
            bot_user_id: doc.bot_user_id.clone(),
            bot_id: doc.bot_id.clone(),
            masked_bot_token: doc.masked_bot_token(),
            masked_app_token: doc.masked_app_token(),
            auto_mirror_new_threads: doc.auto_mirror_new_threads,
            default_channel_id: doc.default_channel_id.clone(),
            active_pairing,
            paired_channels: doc.paired_channels.clone(),
            bindings: doc.bindings.clone(),
            last_error: doc.lock_error().or_else(|| rt.last_error.clone()),
            last_event_at: rt.last_event_at,
        }
    }

    pub fn status(&self, now_ms: u64) -> Result<SlackStatus, StoreError> {
        let mut slot = self.store.lock().unwrap();
        let doc = self.load_locked(&mut slot)?;
        let rt = self.runtime.lock().unwrap();
        Ok(self.status_from(doc, &rt, now_ms))
    }

    fn protect_or_plain(
        &self,
        secret: &dyn ScopedSecretBackend,
        scope: &'static SecretScope,
        token: String,
        newly_created: &mut Vec<(&'static SecretScope, ProtectedToken)>,
    ) -> Result<TokenState, StoreError> {
        if secret.uses_os_protection() {
            let protected = secret
                .protect(scope, self.data_dir(), &token)
                .map_err(|err| StoreError::Secret(err.message().to_owned()))?;
            newly_created.push((scope, protected.clone()));
            Ok(TokenState::Available { plaintext: token, persisted: PersistedToken::Protected(protected) })
        } else {
            Ok(TokenState::Available { plaintext: token.clone(), persisted: PersistedToken::PlaintextOwnerOnly(token) })
        }
    }

    pub fn update_config(&self, update: ConfigUpdate, now_ms: u64) -> Result<SlackStatus, StoreError> {
        let secret = self.secret_backend();
        let mut slot = self.store.lock().unwrap();
        let doc = self.load_locked(&mut slot)?;
        if update.bot.is_none()
            && let Some(reason) = doc.bot_token.lock_error()
        {
            return Err(StoreError::Secret(reason));
        }
        if update.app_token.is_none()
            && let Some(reason) = doc.app_token.lock_error()
        {
            return Err(StoreError::Secret(reason));
        }

        let mut next = doc.clone();
        let mut token_changed = false;
        let prev_enabled = next.enabled;
        let old_bot_protected = doc.bot_token.protected().cloned();
        let old_app_protected = doc.app_token.protected().cloned();
        let mut newly_created: Vec<(&'static SecretScope, ProtectedToken)> = Vec::new();
        let mut new_bot_protected: Option<ProtectedToken> = None;
        let mut new_app_protected: Option<ProtectedToken> = None;

        if let Some(bot) = update.bot {
            let bot_switched = next.team_id.as_deref().is_some_and(|prev| prev != bot.team_id)
                || next.bot_user_id.as_deref().is_some_and(|prev| prev != bot.bot_user_id);
            let was_locked = next.bot_token.is_locked();
            let same_plaintext = !was_locked && next.bot_token.plaintext() == Some(bot.token.as_str());
            if was_locked || !same_plaintext || bot_switched {
                token_changed = true;
            }
            if !same_plaintext {
                next.bot_token =
                    match self.protect_or_plain(secret.as_ref(), &SLACK_BOT_TOKEN_SCOPE, bot.token, &mut newly_created)
                    {
                        Ok(state) => {
                            new_bot_protected = state.protected().cloned();
                            state
                        }
                        Err(err) => {
                            cleanup_secrets(secret.as_ref(), &newly_created);
                            return Err(err);
                        }
                    };
            }
            next.team_id = Some(bot.team_id);
            next.team_name = bot.team_name;
            next.bot_user_id = Some(bot.bot_user_id);
            next.bot_id = bot.bot_id;
            if bot_switched {
                next.paired_channels.clear();
                next.bindings.clear();
                next.default_channel_id = None;
            }
        }

        if let Some(app_token) = update.app_token {
            let was_locked = next.app_token.is_locked();
            let same_plaintext = !was_locked && next.app_token.plaintext() == Some(app_token.as_str());
            if was_locked || !same_plaintext {
                token_changed = true;
            }
            if !same_plaintext {
                next.app_token =
                    match self.protect_or_plain(secret.as_ref(), &SLACK_APP_TOKEN_SCOPE, app_token, &mut newly_created)
                    {
                        Ok(state) => {
                            new_app_protected = state.protected().cloned();
                            state
                        }
                        Err(err) => {
                            cleanup_secrets(secret.as_ref(), &newly_created);
                            return Err(err);
                        }
                    };
            }
        }

        if next.bot_token.is_present() != next.app_token.is_present() {
            cleanup_secrets(secret.as_ref(), &newly_created);
            return Err(StoreError::Invalid("Configure both Slack bot token (xoxb-) and app-level token (xapp-)"));
        }

        if token_changed {
            next.mirrored_messages.clear();
            next.mirrored_direct_ids.clear();
            next.callback_tokens.clear();
            next.active_pairing = None;
        }
        if let Some(enabled) = update.enabled {
            if enabled && !next.is_configured() {
                cleanup_secrets(secret.as_ref(), &newly_created);
                return Err(StoreError::Invalid("Configure Slack tokens before enabling the bridge"));
            }
            next.enabled = enabled;
        }
        if let Some(auto) = update.auto_mirror_new_threads {
            next.auto_mirror_new_threads = auto;
        }
        if let Some(default_ch) = update.default_channel_id {
            if let Some(ref cid) = default_ch
                && !next.paired_channels.iter().any(|c| c.channel_id == *cid)
            {
                cleanup_secrets(secret.as_ref(), &newly_created);
                return Err(StoreError::Invalid("defaultChannelId must reference a paired Slack DM channel"));
            }
            next.default_channel_id = default_ch;
        }

        if let Err(err) = self.persist(&mut next) {
            cleanup_secrets(secret.as_ref(), &newly_created);
            return Err(err);
        }
        *doc = next;

        if let (Some(old), Some(created)) = (old_bot_protected, new_bot_protected)
            && old != created
            && let Err(err) = secret.delete(&SLACK_BOT_TOKEN_SCOPE, &old)
        {
            eprintln!("slack bridge previous bot secret cleanup failed: {}", err.message());
        }
        if let (Some(old), Some(created)) = (old_app_protected, new_app_protected)
            && old != created
            && let Err(err) = secret.delete(&SLACK_APP_TOKEN_SCOPE, &old)
        {
            eprintln!("slack bridge previous app secret cleanup failed: {}", err.message());
        }

        let mut rt = self.runtime.lock().unwrap();
        let enabled_changed = doc.enabled != prev_enabled;
        if token_changed || enabled_changed {
            rt.config_epoch = rt.config_epoch.wrapping_add(1);
        }
        if token_changed || !doc.enabled {
            cancel_all_principals(&mut rt);
            rt.running = false;
        }
        if token_changed || (enabled_changed && doc.enabled) {
            rt.last_error = None;
        }
        let status = self.status_from(doc, &rt, now_ms);
        drop(rt);
        drop(slot);
        if token_changed || enabled_changed {
            self.wake.notify_waiters();
        }
        Ok(status)
    }

    pub(in crate::slack) fn preflight_config_tokens(
        &self,
        has_bot: bool,
        has_app: bool,
        requested_enabled: Option<bool>,
    ) -> Result<(), StoreError> {
        let mut slot = self.store.lock().unwrap();
        let doc = self.load_locked(&mut slot)?;
        if !has_bot && let Some(reason) = doc.bot_token.lock_error() {
            return Err(StoreError::Secret(reason));
        }
        if !has_app && let Some(reason) = doc.app_token.lock_error() {
            return Err(StoreError::Secret(reason));
        }
        let will_have_bot = doc.bot_token.is_present() || has_bot;
        let will_have_app = doc.app_token.is_present() || has_app;
        if will_have_bot != will_have_app {
            return Err(StoreError::Invalid("Configure both Slack bot token (xoxb-) and app-level token (xapp-)"));
        }
        if requested_enabled == Some(true) && !(will_have_bot && will_have_app) {
            return Err(StoreError::Invalid("Configure Slack tokens before enabling the bridge"));
        }
        Ok(())
    }

    pub fn delete_config(&self) -> Result<(), StoreError> {
        let secret = self.secret_backend();
        let mut slot = self.store.lock().unwrap();
        let (old_bot, old_app) = if let Some(doc) = slot.as_ref() {
            (doc.bot_token.protected().cloned(), doc.app_token.protected().cloned())
        } else {
            let raw = self.read_raw_persisted().ok().flatten();
            (raw.as_ref().and_then(|r| r.bot_token_protected.clone()), raw.and_then(|r| r.app_token_protected))
        };
        let mut next = LoadedStore::default();
        self.persist(&mut next)?;
        *slot = Some(next);

        if let Some(old) = old_bot
            && let Err(err) = secret.delete(&SLACK_BOT_TOKEN_SCOPE, &old)
        {
            eprintln!("slack bridge bot secret cleanup failed: {}", err.message());
        }
        if let Some(old) = old_app
            && let Err(err) = secret.delete(&SLACK_APP_TOKEN_SCOPE, &old)
        {
            eprintln!("slack bridge app secret cleanup failed: {}", err.message());
        }

        let mut rt = self.runtime.lock().unwrap();
        rt.config_epoch = rt.config_epoch.wrapping_add(1);
        cancel_all_principals(&mut rt);
        rt.running = false;
        rt.last_error = None;
        rt.last_event_at = None;
        drop(rt);
        drop(slot);
        self.wake.notify_waiters();
        Ok(())
    }

    pub fn issue_pairing_code(&self, now_ms: u64) -> Result<(PairingChallengeInfo, SlackStatus), StoreError> {
        let mut slot = self.store.lock().unwrap();
        let doc = self.load_locked(&mut slot)?;
        doc.ensure_unlocked()?;
        if doc.plaintext_tokens().is_none() {
            return Err(StoreError::Invalid("Configure Slack tokens before creating a pairing code"));
        }
        let code = generate_pairing_code().map_err(|e| StoreError::Io(e.into()))?;
        let normalized = super::model::normalize_pairing_code(&code).expect("generated code normalizes");
        let salt = generate_pairing_salt().map_err(|e| StoreError::Io(e.into()))?;
        let expires_at = now_ms.saturating_add(PAIRING_TTL_MS);

        let mut next = doc.clone();
        next.active_pairing = Some(StoredPairing {
            code_hash: hash_salted_pairing_code(&salt, &normalized),
            salt,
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
        channel: PairedChannel,
        now_ms: u64,
    ) -> Result<PairingOutcome, StoreError> {
        let mut slot = self.store.lock().unwrap();
        let doc = self.load_locked(&mut slot)?;
        if !doc.enabled || doc.plaintext_tokens().is_none() {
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
        if now_ms > challenge.expires_at || challenge.remaining_attempts == 0 || challenge.salt.is_empty() {
            next.active_pairing = None;
            self.persist(&mut next)?;
            *doc = next;
            return Ok(PairingOutcome::InvalidOrExpired);
        }
        let candidate_hash = hash_salted_pairing_code(&challenge.salt, normalized_code);
        let matched = bool::from(candidate_hash.as_bytes().ct_eq(challenge.code_hash.as_bytes()));
        if !matched {
            let remaining = challenge.remaining_attempts.saturating_sub(1);
            next.active_pairing =
                if remaining == 0 { None } else { Some(StoredPairing { remaining_attempts: remaining, ..challenge }) };
            self.persist(&mut next)?;
            *doc = next;
            return Ok(PairingOutcome::InvalidOrExpired);
        }

        let existing_idx = next.paired_channels.iter().position(|c| c.channel_id == channel.channel_id);
        if existing_idx.is_none() && next.paired_channels.len() >= MAX_PAIRED_CHANNELS {
            return Ok(PairingOutcome::TooManyChannels);
        }
        next.active_pairing = None;
        if let Some(idx) = existing_idx {
            next.paired_channels[idx] = channel.clone();
        } else {
            next.paired_channels.push(channel.clone());
        }
        if next.default_channel_id.is_none() {
            next.default_channel_id = Some(channel.channel_id.clone());
        }
        self.persist(&mut next)?;
        *doc = next;

        let mut rt = self.runtime.lock().unwrap();
        if let Some(prev) = rt.principals.remove(&channel.channel_id) {
            prev.0.cancel();
        }
        let child = rt.shutdown.child_token();
        rt.principals.insert(channel.channel_id.clone(), Principal(child));
        Ok(PairingOutcome::Paired(channel))
    }

    pub fn unpair_channel(&self, channel_id: &str, now_ms: u64) -> Result<SlackStatus, StoreError> {
        let mut slot = self.store.lock().unwrap();
        let doc = self.load_locked(&mut slot)?;
        doc.ensure_unlocked()?;
        if !doc.paired_channels.iter().any(|c| c.channel_id == channel_id) {
            return Err(StoreError::NotFound("Paired Slack DM channel not found"));
        }
        let mut next = doc.clone();
        next.paired_channels.retain(|c| c.channel_id != channel_id);
        next.bindings.retain(|b| b.channel_id != channel_id);
        next.mirrored_messages.retain(|m| m.channel_id != channel_id);
        next.callback_tokens.retain(|c| c.channel_id != channel_id);
        if next.default_channel_id.as_deref() == Some(channel_id) {
            next.default_channel_id = next.paired_channels.first().map(|c| c.channel_id.clone());
        }
        self.persist(&mut next)?;
        *doc = next;

        let mut rt = self.runtime.lock().unwrap();
        if let Some(principal) = rt.principals.remove(channel_id) {
            principal.0.cancel();
        }
        Ok(self.status_from(doc, &rt, now_ms))
    }

    pub fn thread_creation_context(&self, channel_id: &str) -> Result<(u64, String), StoreError> {
        let mut slot = self.store.lock().unwrap();
        let doc = self.load_locked(&mut slot)?;
        doc.ensure_unlocked()?;
        let (bot_token, _) = doc
            .plaintext_tokens()
            .ok_or(StoreError::Invalid("Configure Slack tokens before creating a dedicated thread"))?;
        if !doc.paired_channels.iter().any(|c| c.channel_id == channel_id) {
            return Err(StoreError::Invalid("channelId must reference a paired Slack DM channel"));
        }
        let epoch = self.runtime.lock().unwrap().config_epoch;
        Ok((epoch, bot_token.to_owned()))
    }

    /// Resolves the exact `(channel_id, thread_ts)` for `POST /api/slack/test`.
    /// When `thread_id` is supplied, requires an explicit binding to a paired channel and
    /// never falls back to the DM root.
    pub fn resolve_test_target(
        &self,
        thread_id: Option<&str>,
        channel_id: Option<&str>,
    ) -> Result<OutboundTarget, StoreError> {
        let mut slot = self.store.lock().unwrap();
        let doc = self.load_locked(&mut slot)?;
        doc.ensure_unlocked()?;
        let (bot_token, _) =
            doc.plaintext_tokens().ok_or(StoreError::Invalid("Configure Slack tokens before testing"))?;
        if !doc.enabled {
            return Err(StoreError::Invalid("Enable the Slack bridge before sending a test message"));
        }
        let (target_channel, target_ts) = if let Some(tid) = thread_id {
            let binding = doc
                .bindings
                .iter()
                .find(|b| b.thread_id == tid)
                .ok_or(StoreError::NotFound("Direct thread is not bound to Slack"))?;
            if let Some(cid) = channel_id
                && cid != binding.channel_id
            {
                return Err(StoreError::Invalid("channelId does not match the bound Slack DM for this thread"));
            }
            if !doc.paired_channels.iter().any(|c| c.channel_id == binding.channel_id) {
                return Err(StoreError::Invalid("Bound Slack DM channel is no longer paired"));
            }
            (binding.channel_id.clone(), binding.thread_ts.clone())
        } else {
            let cid = channel_id
                .or(doc.default_channel_id.as_deref())
                .ok_or(StoreError::Invalid("Pair a Slack DM before testing"))?;
            if !doc.paired_channels.iter().any(|c| c.channel_id == cid) {
                return Err(StoreError::Invalid("channelId must reference a paired Slack DM channel"));
            }
            (cid.to_owned(), None)
        };
        let epoch = self.runtime.lock().unwrap().config_epoch;
        Ok(OutboundTarget { epoch, bot_token: bot_token.to_owned(), channel_id: target_channel, thread_ts: target_ts })
    }
}

fn cleanup_secrets(secret: &dyn ScopedSecretBackend, created: &[(&'static SecretScope, ProtectedToken)]) {
    for (scope, prot) in created {
        let _ = secret.delete(scope, prot);
    }
}

fn cancel_all_principals(rt: &mut RuntimeState) {
    for (_, principal) in rt.principals.drain() {
        principal.0.cancel();
    }
}

fn generate_pairing_salt() -> Result<String, &'static str> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| "Secure random source unavailable")?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

fn hash_salted_pairing_code(salt: &str, normalized: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(salt.as_bytes());
    hasher.update(normalized.as_bytes());
    let digest = hasher.finalize();
    digest.iter().map(|b| format!("{b:02x}")).collect()
}
