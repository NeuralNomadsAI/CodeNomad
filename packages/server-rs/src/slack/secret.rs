//! Slack-scoped adapters over the shared OS-protected Direct bridge credential store
//! (`crate::direct::secret`). Both the bot token (`xoxb-...`) and Socket Mode app-level token
//! (`xapp-...`) have dedicated DPAPI entropy and macOS Keychain account namespaces.
use crate::direct::secret::SecretScope;

#[cfg(test)]
pub use crate::direct::secret::SecretError;
pub use crate::direct::secret::{ProtectedToken, ScopedSecretBackend, SystemScopedSecretBackend};

pub const MACOS_KEYCHAIN_SERVICE: &str = "ai.neuralnomads.codenomad.slack";

pub const SLACK_BOT_TOKEN_SCOPE: SecretScope = SecretScope {
    dpapi_entropy: b"codenomad.slack.bot-token.v1",
    macos_service: MACOS_KEYCHAIN_SERVICE,
    account_prefix: "bot-token:",
    token_label: "Slack bot token",
    validate: super::model::validate_bot_token,
};

pub const SLACK_APP_TOKEN_SCOPE: SecretScope = SecretScope {
    dpapi_entropy: b"codenomad.slack.app-token.v1",
    macos_service: MACOS_KEYCHAIN_SERVICE,
    account_prefix: "app-token:",
    token_label: "Slack app-level token",
    validate: super::model::validate_app_token,
};
