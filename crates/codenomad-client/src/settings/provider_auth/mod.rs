//! Provider authentication catalog, connection flows (API key, OAuth, command, external),
//! and saved credential account management over the workspace OpenCode relay.
mod api;
mod forms;
mod parse;
#[cfg(test)]
mod tests;

pub use api::*;
pub use forms::*;

use serde_json::Value;
use std::collections::BTreeMap;

const MAX_ITEMS: usize = 2048;
const MAX_LABEL: usize = 256;
const MAX_ERROR_LEN: usize = 512;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuthError {
    Unsupported,
    Message(String),
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProviderSource {
    Api,
    Env,
    Config,
    Custom,
    Unknown,
}

impl ProviderSource {
    pub fn i18n_key(self) -> &'static str {
        match self {
            Self::Api => "settings.providers.source.api",
            Self::Env => "settings.providers.source.env",
            Self::Config => "settings.providers.source.config",
            Self::Custom => "settings.providers.source.custom",
            Self::Unknown => "settings.providers.source.unknown",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Connection {
    Credential {
        id: String,
        label: String,
        method: String,
        needs_auth: Option<String>,
    },
    Env {
        name: String,
        needs_auth: Option<String>,
    },
}

impl Connection {
    pub fn identity_key(&self) -> String {
        match self {
            Self::Credential { id, .. } => format!("credential:{id}"),
            Self::Env { name, .. } => format!("env:{name}"),
        }
    }

    pub fn credential_id(&self) -> Option<&str> {
        match self {
            Self::Credential { id, .. } => Some(id.as_str()),
            Self::Env { .. } => None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AccountSelection {
    pub supported: bool,
    pub enabled: bool,
    pub logins: BTreeMap<String, String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldOption {
    pub value: String,
    pub label: String,
    pub description: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FieldCondition {
    pub key: String,
    pub equal: bool,
    pub value: Value,
}

#[derive(Clone, Debug, PartialEq)]
pub enum FormFieldKind {
    String {
        required: bool,
        placeholder: Option<String>,
        default: Option<String>,
        format: Option<String>,
        // Parsed from native schema; client-side regex evaluation requires a regex dependency
        // outside codenomad-client's current Cargo.toml, so server validation remains authoritative.
        pattern: Option<String>,
        min_length: Option<usize>,
        max_length: Option<usize>,
        options: Vec<FieldOption>,
        custom: bool,
    },
    Number {
        integer: bool,
        required: bool,
        default: Option<f64>,
        min: Option<f64>,
        max: Option<f64>,
    },
    Boolean {
        required: bool,
        default: Option<bool>,
    },
    Multiselect {
        required: bool,
        default: Option<Vec<String>>,
        min_items: Option<usize>,
        max_items: Option<usize>,
        options: Vec<FieldOption>,
        custom: bool,
    },
    External {
        url: String,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct FormField {
    pub key: String,
    pub title: String,
    pub description: Option<String>,
    pub hidden: bool,
    pub when: Vec<FieldCondition>,
    pub kind: FormFieldKind,
}

#[derive(Clone, Debug, PartialEq)]
pub enum AuthMethod {
    Key {
        label: Option<String>,
        form: Vec<FormField>,
    },
    OAuth {
        id: String,
        label: String,
        form: Vec<FormField>,
    },
    Command {
        id: String,
        label: String,
        command: Vec<String>,
    },
    External {
        id: String,
        label: String,
        form: Vec<FormField>,
    },
}

impl AuthMethod {
    pub fn form(&self) -> &[FormField] {
        match self {
            Self::Key { form, .. } | Self::OAuth { form, .. } | Self::External { form, .. } => form,
            Self::Command { .. } => &[],
        }
    }

    pub fn display_label<'a>(&'a self, fallback_api: &'a str, fallback_oauth: &'a str) -> &'a str {
        match self {
            Self::Key { label, .. } => label
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or(fallback_api),
            Self::OAuth { label, .. } => {
                if label.is_empty() {
                    fallback_oauth
                } else {
                    label.as_str()
                }
            }
            Self::Command { label, .. } | Self::External { label, .. } => label.as_str(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderModel {
    pub id: String,
    pub name: String,
    pub provider_id: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ListedProvider {
    pub id: String,
    pub name: String,
    pub model_count: usize,
    pub models: Vec<ProviderModel>,
    pub source: ProviderSource,
    pub can_connect: bool,
    pub methods: Vec<AuthMethod>,
    pub connections: Vec<Connection>,
    pub account_selection: AccountSelection,
}

impl ListedProvider {
    pub fn is_configured(&self) -> bool {
        self.source != ProviderSource::Unknown
    }

    pub fn is_configurable(&self) -> bool {
        self.source == ProviderSource::Unknown && self.can_connect
    }

    pub fn active_connection(&self) -> Option<&Connection> {
        self.connections.first()
    }

    pub fn credential_count(&self) -> usize {
        self.connections
            .iter()
            .filter(|conn| matches!(conn, Connection::Credential { .. }))
            .count()
    }

    pub fn connection_display_label<'a>(&'a self, conn: &'a Connection) -> &'a str {
        match conn {
            Connection::Credential { id, label, .. } => {
                if label == "default" {
                    self.account_selection
                        .logins
                        .get(id)
                        .map(String::as_str)
                        .unwrap_or(label.as_str())
                } else {
                    label.as_str()
                }
            }
            Connection::Env { name, .. } => name.as_str(),
        }
    }

    pub fn method_summary_key(&self) -> &'static str {
        if self.methods.is_empty() {
            return self.source.i18n_key();
        }
        let mut has_key = false;
        let mut has_oauth = false;
        let mut has_command = false;
        for method in &self.methods {
            match method {
                AuthMethod::Key { .. } | AuthMethod::External { .. } => has_key = true,
                AuthMethod::OAuth { .. } => has_oauth = true,
                AuthMethod::Command { .. } => has_command = true,
            }
        }
        let kinds = usize::from(has_key) + usize::from(has_oauth) + usize::from(has_command);
        if kinds > 1 {
            "settings.providers.method.mixed"
        } else if has_oauth {
            "settings.providers.method.oauth"
        } else if has_command {
            "settings.providers.method.command"
        } else {
            "settings.providers.method.api"
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct CatalogSnapshot {
    pub directory: String,
    pub providers: Vec<ListedProvider>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OAuthMode {
    Auto,
    Code,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OAuthAttempt {
    pub attempt_id: String,
    pub url: String,
    pub instructions: String,
    pub mode: OAuthMode,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AttemptPoll {
    Pending(Option<String>),
    Complete,
    Failed(Option<String>),
    Expired,
}

fn valid_segment(value: &str) -> bool {
    !value.is_empty()
        && value != "."
        && value != ".."
        && value.len() <= 256
        && !value.contains(['/', '\\', '\0', '?', '#'])
        && !value.contains(char::is_control)
}
