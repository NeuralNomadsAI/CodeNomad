//! In-memory and on-disk data models for the native Slack bridge store.
//! Separating `LoadedStore` (in-memory only, non-serializable) from `PersistedStore` (JSON DTO)
//! ensures neither `bot_token` nor `app_token` is ever written in plaintext on OS-protected hosts.
use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::{
    auth::Principal,
    direct::model::SourceRef,
    slack::{
        model::{PairedChannel, ThreadBinding, mask_app_token, mask_bot_token},
        secret::ProtectedToken,
    },
};

pub(super) const STORE_VERSION: u32 = 1;

#[derive(Clone, Debug)]
pub enum OutboundEvent {
    DirectMessage { thread_id: String, message_id: String },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct StoredPairing {
    #[serde(default)]
    pub(super) salt: String,
    pub(super) code_hash: String,
    pub(super) expires_at: u64,
    pub(super) remaining_attempts: u8,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MirroredMessage {
    pub channel_id: String,
    pub message_ts: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_ts: Option<String>,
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
    pub channel_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_ts: Option<String>,
    pub thread_id: String,
    pub direct_message_id: String,
    pub choice_id: String,
    pub choice_label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_ref: Option<SourceRef>,
}

/// On-disk JSON DTO. On platforms with OS credential protection (Windows DPAPI, macOS Keychain),
/// `bot_token` and `app_token` are never written (`None`); only `*_protected` fields are stored.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PersistedStore {
    pub(super) version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) bot_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) bot_token_protected: Option<ProtectedToken>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) app_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) app_token_protected: Option<ProtectedToken>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) team_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) team_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) bot_user_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) bot_id: Option<String>,
    #[serde(default)]
    pub(super) enabled: bool,
    #[serde(default)]
    pub(super) auto_mirror_new_threads: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) default_channel_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) active_pairing: Option<StoredPairing>,
    #[serde(default)]
    pub(super) paired_channels: Vec<PairedChannel>,
    #[serde(default)]
    pub(super) bindings: Vec<ThreadBinding>,
    #[serde(default)]
    pub(super) mirrored_messages: Vec<MirroredMessage>,
    #[serde(default)]
    pub(super) mirrored_direct_ids: Vec<(String, String)>,
    #[serde(default)]
    pub(super) callback_tokens: Vec<CallbackTarget>,
}

#[derive(Clone)]
pub(super) enum PersistedToken {
    Protected(ProtectedToken),
    /// Only used when `!secret.uses_os_protection()` (Linux owner-only `0600` file).
    PlaintextOwnerOnly(String),
}

/// In-memory secret state (intentionally does not derive `Serialize` or `Debug`).
#[derive(Clone, Default)]
pub(super) enum TokenState {
    #[default]
    None,
    Available {
        plaintext: String,
        persisted: PersistedToken,
    },
    /// Protected token exists on disk but could not be unlocked by the OS credential store.
    /// The original protected record is preserved untouched until unlocked, replaced, or deleted.
    Locked {
        reason: String,
        persisted: ProtectedToken,
    },
}

impl TokenState {
    pub(super) fn is_present(&self) -> bool {
        !matches!(self, Self::None)
    }

    pub(super) fn is_locked(&self) -> bool {
        matches!(self, Self::Locked { .. })
    }

    pub(super) fn plaintext(&self) -> Option<&str> {
        match self {
            Self::Available { plaintext, .. } => Some(plaintext.as_str()),
            Self::None | Self::Locked { .. } => None,
        }
    }

    pub(super) fn protected(&self) -> Option<&ProtectedToken> {
        match self {
            Self::Available { persisted: PersistedToken::Protected(p), .. } | Self::Locked { persisted: p, .. } => {
                Some(p)
            }
            Self::None | Self::Available { persisted: PersistedToken::PlaintextOwnerOnly(_), .. } => None,
        }
    }

    pub(super) fn lock_error(&self) -> Option<String> {
        match self {
            Self::Locked { reason, .. } => Some(reason.clone()),
            Self::None | Self::Available { .. } => None,
        }
    }

    pub(super) fn to_persisted_pair(
        &self,
        uses_os_protection: bool,
        label: &str,
    ) -> Result<(Option<String>, Option<ProtectedToken>), StoreError> {
        match self {
            Self::None => Ok((None, None)),
            Self::Locked { persisted, .. } => Ok((None, Some(persisted.clone()))),
            Self::Available { persisted: PersistedToken::Protected(protected), .. } => {
                Ok((None, Some(protected.clone())))
            }
            Self::Available { persisted: PersistedToken::PlaintextOwnerOnly(raw), .. } => {
                if uses_os_protection {
                    return Err(StoreError::Secret(format!(
                        "Refusing to write plaintext {label} on a platform with OS credential protection."
                    )));
                }
                Ok((Some(raw.clone()), None))
            }
        }
    }
}

/// In-memory store state separated from `PersistedStore` so plaintext tokens cannot be serialized
/// accidentally on platforms that enforce OS credential protection.
#[derive(Clone)]
pub(super) struct LoadedStore {
    pub(super) version: u32,
    pub(super) bot_token: TokenState,
    pub(super) app_token: TokenState,
    pub(super) team_id: Option<String>,
    pub(super) team_name: Option<String>,
    pub(super) bot_user_id: Option<String>,
    pub(super) bot_id: Option<String>,
    pub(super) enabled: bool,
    pub(super) auto_mirror_new_threads: bool,
    pub(super) default_channel_id: Option<String>,
    pub(super) active_pairing: Option<StoredPairing>,
    pub(super) paired_channels: Vec<PairedChannel>,
    pub(super) bindings: Vec<ThreadBinding>,
    pub(super) mirrored_messages: Vec<MirroredMessage>,
    pub(super) mirrored_direct_ids: Vec<(String, String)>,
    pub(super) callback_tokens: Vec<CallbackTarget>,
}

impl Default for LoadedStore {
    fn default() -> Self {
        Self {
            version: STORE_VERSION,
            bot_token: TokenState::None,
            app_token: TokenState::None,
            team_id: None,
            team_name: None,
            bot_user_id: None,
            bot_id: None,
            enabled: false,
            auto_mirror_new_threads: false,
            default_channel_id: None,
            active_pairing: None,
            paired_channels: Vec::new(),
            bindings: Vec::new(),
            mirrored_messages: Vec::new(),
            mirrored_direct_ids: Vec::new(),
            callback_tokens: Vec::new(),
        }
    }
}

impl LoadedStore {
    pub(super) fn from_persisted(parsed: PersistedStore, bot_token: TokenState, app_token: TokenState) -> Self {
        Self {
            version: parsed.version,
            bot_token,
            app_token,
            team_id: parsed.team_id,
            team_name: parsed.team_name,
            bot_user_id: parsed.bot_user_id,
            bot_id: parsed.bot_id,
            enabled: parsed.enabled,
            auto_mirror_new_threads: parsed.auto_mirror_new_threads,
            default_channel_id: parsed.default_channel_id,
            active_pairing: parsed.active_pairing,
            paired_channels: parsed.paired_channels,
            bindings: parsed.bindings,
            mirrored_messages: parsed.mirrored_messages,
            mirrored_direct_ids: parsed.mirrored_direct_ids,
            callback_tokens: parsed.callback_tokens,
        }
    }

    pub(super) fn to_persisted(&self, uses_os_protection: bool) -> Result<PersistedStore, StoreError> {
        let (bot_token, bot_token_protected) =
            self.bot_token.to_persisted_pair(uses_os_protection, "Slack bot token")?;
        let (app_token, app_token_protected) =
            self.app_token.to_persisted_pair(uses_os_protection, "Slack app-level token")?;
        Ok(PersistedStore {
            version: self.version,
            bot_token,
            bot_token_protected,
            app_token,
            app_token_protected,
            team_id: self.team_id.clone(),
            team_name: self.team_name.clone(),
            bot_user_id: self.bot_user_id.clone(),
            bot_id: self.bot_id.clone(),
            enabled: self.enabled,
            auto_mirror_new_threads: self.auto_mirror_new_threads,
            default_channel_id: self.default_channel_id.clone(),
            active_pairing: self.active_pairing.clone(),
            paired_channels: self.paired_channels.clone(),
            bindings: self.bindings.clone(),
            mirrored_messages: self.mirrored_messages.clone(),
            mirrored_direct_ids: self.mirrored_direct_ids.clone(),
            callback_tokens: self.callback_tokens.clone(),
        })
    }

    pub(super) fn is_configured(&self) -> bool {
        self.bot_token.is_present() && self.app_token.is_present()
    }

    pub(super) fn is_locked(&self) -> bool {
        self.bot_token.is_locked() || self.app_token.is_locked()
    }

    pub(super) fn plaintext_tokens(&self) -> Option<(&str, &str)> {
        Some((self.bot_token.plaintext()?, self.app_token.plaintext()?))
    }

    pub(super) fn lock_error(&self) -> Option<String> {
        self.bot_token.lock_error().or_else(|| self.app_token.lock_error())
    }

    pub(super) fn ensure_unlocked(&self) -> Result<(), StoreError> {
        if let Some(reason) = self.lock_error() {
            return Err(StoreError::Secret(reason));
        }
        Ok(())
    }

    pub(super) fn masked_bot_token(&self) -> Option<String> {
        match &self.bot_token {
            TokenState::None => None,
            TokenState::Available { plaintext, .. } => Some(mask_bot_token(plaintext)),
            TokenState::Locked { .. } => Some("xoxb-***".to_owned()),
        }
    }

    pub(super) fn masked_app_token(&self) -> Option<String> {
        match &self.app_token {
            TokenState::None => None,
            TokenState::Available { plaintext, .. } => Some(mask_app_token(plaintext)),
            TokenState::Locked { .. } => Some("xapp-***".to_owned()),
        }
    }
}

pub(super) struct RuntimeState {
    pub(super) config_epoch: u64,
    pub(super) running: bool,
    pub(super) last_error: Option<String>,
    pub(super) last_event_at: Option<u64>,
    pub(super) shutdown: CancellationToken,
    pub(super) principals: HashMap<String, Principal>,
}

impl Default for RuntimeState {
    fn default() -> Self {
        Self {
            config_epoch: 1,
            running: false,
            last_error: None,
            last_event_at: None,
            shutdown: CancellationToken::new(),
            principals: HashMap::new(),
        }
    }
}

#[derive(Debug)]
pub enum StoreError {
    Invalid(&'static str),
    NotFound(&'static str),
    Secret(String),
    Io(String),
}

impl StoreError {
    pub fn public_message(&self) -> String {
        match self {
            Self::Invalid(msg) | Self::NotFound(msg) => (*msg).to_owned(),
            Self::Secret(msg) => msg.clone(),
            Self::Io(_) => "Slack bridge storage unavailable".to_owned(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PairingOutcome {
    Paired(PairedChannel),
    NoChallenge,
    InvalidOrExpired,
    TooManyChannels,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InboundRoute {
    ExactMessage { thread_id: String, in_reply_to: Option<String>, source_ref: Option<SourceRef> },
    DedicatedBinding { thread_id: String },
    SoleMirroredThread { thread_id: String },
    Ambiguous,
}

/// Snapshot of active credentials for one Socket Mode session (intentionally no `Debug`).
#[derive(Clone)]
pub struct SocketSnapshot {
    pub epoch: u64,
    pub bot_token: String,
    pub app_token: String,
    pub team_id: Option<String>,
    pub team_name: Option<String>,
    pub bot_user_id: Option<String>,
}

/// Snapshot of resolved outbound target and config epoch for one mirror send.
#[derive(Clone)]
pub struct OutboundTarget {
    pub epoch: u64,
    pub bot_token: String,
    pub channel_id: String,
    pub thread_ts: Option<String>,
}

pub struct VerifiedBot {
    pub token: String,
    pub team_id: String,
    pub team_name: Option<String>,
    pub bot_user_id: String,
    pub bot_id: Option<String>,
}

#[derive(Default)]
pub struct ConfigUpdate {
    pub bot: Option<VerifiedBot>,
    pub app_token: Option<String>,
    pub enabled: Option<bool>,
    pub auto_mirror_new_threads: Option<bool>,
    pub default_channel_id: Option<Option<String>>,
}
