//! Provider account selection adapters, rotation at send admission and step ends, and the quota
//! failure observer.
mod before_send;
mod credentials;
mod native;
mod quota;
mod rotate;
mod service;

use serde_json::Value;

pub(crate) use before_send::before_send;
pub(super) use before_send::{Checked, after_step, before_restart, on_rate_refusal};
pub(super) use credentials::build_credential;
#[cfg(test)]
pub(super) use credentials::display_email;
pub(super) use native::{native_credentials, native_integration, native_provider, native_session, native_session_list};
pub(super) use quota::{ReadState, read_credential_quota};
#[cfg(test)]
pub(super) use quota::{definite_rejection, parse_codex_selection_quota, quota_outcome, quota_state};
pub(super) use rotate::{Activation, Leave, Rotation};
pub(super) use service::PendingGuard;
pub(crate) use service::{AccountService, ConnectionState, ManualGuard};

#[derive(Clone, Copy)]
pub(super) struct AdapterSpec {
    pub integration_id: &'static str,
    pub providers: Option<&'static [&'static str]>,
    pub methods: &'static [&'static str],
    pub reactive: bool,
}

const ADAPTERS: &[AdapterSpec] = &[
    AdapterSpec { integration_id: "openai", providers: None, methods: &["oauth"], reactive: false },
    AdapterSpec { integration_id: "opencode-go", providers: Some(&["opencode-go"]), methods: &["key"], reactive: true },
    AdapterSpec {
        integration_id: "opencode",
        providers: Some(&["opencode-go"]),
        methods: &["oauth", "key"],
        reactive: true,
    },
    AdapterSpec { integration_id: "anthropic", providers: None, methods: &["oauth"], reactive: true },
    AdapterSpec { integration_id: "google", providers: None, methods: &["oauth"], reactive: true },
    AdapterSpec { integration_id: "github-copilot", providers: None, methods: &["oauth"], reactive: false },
    AdapterSpec { integration_id: "zai-coding-plan", providers: None, methods: &["key"], reactive: false },
    AdapterSpec { integration_id: "zhipuai-coding-plan", providers: None, methods: &["key"], reactive: false },
    AdapterSpec { integration_id: "kimi-for-coding", providers: None, methods: &["key"], reactive: false },
    AdapterSpec { integration_id: "minimax-coding-plan", providers: None, methods: &["key"], reactive: false },
    AdapterSpec { integration_id: "minimax-cn-coding-plan", providers: None, methods: &["key"], reactive: false },
];

pub(super) fn adapter(integration_id: &str) -> Option<&'static AdapterSpec> {
    ADAPTERS.iter().find(|spec| spec.integration_id == integration_id)
}

pub(super) fn supports(integration_id: &str) -> bool {
    adapter(integration_id).is_some()
}

pub(crate) fn any_adapter_enabled_in_owner(owner: Option<&Value>) -> bool {
    let Some(owner) = owner.and_then(Value::as_object) else {
        return false;
    };
    any_adapter_enabled_in_owner_map(owner)
}

fn any_adapter_enabled_in_owner_map(owner: &serde_json::Map<String, Value>) -> bool {
    let Some(policy) = owner.get("autoSelect").and_then(Value::as_object) else {
        return false;
    };
    ADAPTERS.iter().any(|spec| policy.get(spec.integration_id).and_then(Value::as_bool) == Some(true))
}

pub(super) fn adapter_for_provider(provider: &Value) -> Option<&'static AdapterSpec> {
    let key = provider["integrationID"].as_str().or_else(|| provider["id"].as_str())?;
    let spec = adapter(key)?;
    let Some(allowed) = spec.providers else {
        return Some(spec);
    };
    let id = provider["id"].as_str();
    let canonical = provider["canonical"].as_str();
    let matches = id.is_some_and(|v| allowed.contains(&v)) || canonical.is_some_and(|v| allowed.contains(&v));
    matches.then_some(spec)
}

pub(super) fn accepts_method(spec: &AdapterSpec, method: &str) -> bool {
    spec.methods.contains(&method)
}
