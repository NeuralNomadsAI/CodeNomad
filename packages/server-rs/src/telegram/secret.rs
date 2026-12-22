//! Telegram-scoped adapter over the shared OS-protected Direct bridge credential store
//! (`crate::direct::secret`). Keeps Telegram's exact DPAPI entropy and macOS Keychain service
//! identifier stable so existing protected stores remain readable without migration.
use std::path::Path;

use crate::direct::secret::{ScopedSecretBackend, SecretScope, SystemScopedSecretBackend};

pub use crate::direct::secret::{ProtectedToken, SecretError};

pub const MACOS_KEYCHAIN_SERVICE: &str = "ai.neuralnomads.codenomad.telegram";

pub const TELEGRAM_SECRET_SCOPE: SecretScope = SecretScope {
    dpapi_entropy: b"codenomad.telegram.bot-token.v1",
    macos_service: MACOS_KEYCHAIN_SERVICE,
    account_prefix: "bot-token:",
    token_label: "Telegram bot token",
    validate: super::model::validate_bot_token,
};

pub trait SecretBackend: Send + Sync {
    fn uses_os_protection(&self) -> bool;
    fn protect(&self, data_dir: &Path, plaintext: &str) -> Result<ProtectedToken, SecretError>;
    fn unprotect(&self, protected: &ProtectedToken) -> Result<String, SecretError>;
    fn delete(&self, protected: &ProtectedToken) -> Result<(), SecretError>;
}

pub struct SystemSecretBackend;

impl SecretBackend for SystemSecretBackend {
    fn uses_os_protection(&self) -> bool {
        SystemScopedSecretBackend.uses_os_protection()
    }

    fn protect(&self, data_dir: &Path, plaintext: &str) -> Result<ProtectedToken, SecretError> {
        SystemScopedSecretBackend.protect(&TELEGRAM_SECRET_SCOPE, data_dir, plaintext)
    }

    fn unprotect(&self, protected: &ProtectedToken) -> Result<String, SecretError> {
        SystemScopedSecretBackend.unprotect(&TELEGRAM_SECRET_SCOPE, protected)
    }

    fn delete(&self, protected: &ProtectedToken) -> Result<(), SecretError> {
        SystemScopedSecretBackend.delete(&TELEGRAM_SECRET_SCOPE, protected)
    }
}
