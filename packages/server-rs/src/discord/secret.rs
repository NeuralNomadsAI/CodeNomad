//! Discord-scoped adapter over the shared OS-protected Direct bridge credential store
//! (`crate::direct::secret`). Keeps Discord's DPAPI entropy and macOS Keychain service
//! identifier isolated from other messaging bridges.
use std::path::Path;

use crate::direct::secret::{ScopedSecretBackend, SecretScope, SystemScopedSecretBackend};

pub use crate::direct::secret::{ProtectedToken, SecretError};

pub const MACOS_KEYCHAIN_SERVICE: &str = "ai.neuralnomads.codenomad.discord";

pub const DISCORD_SECRET_SCOPE: SecretScope = SecretScope {
    dpapi_entropy: b"codenomad.discord.bot-token.v1",
    macos_service: MACOS_KEYCHAIN_SERVICE,
    account_prefix: "bot-token:",
    token_label: "Discord bot token",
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
        SystemScopedSecretBackend.protect(&DISCORD_SECRET_SCOPE, data_dir, plaintext)
    }

    fn unprotect(&self, protected: &ProtectedToken) -> Result<String, SecretError> {
        SystemScopedSecretBackend.unprotect(&DISCORD_SECRET_SCOPE, protected)
    }

    fn delete(&self, protected: &ProtectedToken) -> Result<(), SecretError> {
        SystemScopedSecretBackend.delete(&DISCORD_SECRET_SCOPE, protected)
    }
}
