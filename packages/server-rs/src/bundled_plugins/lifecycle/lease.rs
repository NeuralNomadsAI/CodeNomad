use crate::App;
use serde_json::{Value, json};
use std::sync::Mutex;

/// This backend's extension agents lease: derived from the panel-script store at
/// start and again on every store change, never polled.
static AGENTS: Mutex<Option<String>> = Mutex::new(None);

fn agents_lease() -> String {
    AGENTS.lock().unwrap().clone().unwrap_or_default()
}

/// Seeds the initial extension agents lease at server startup without waking the sync task.
pub fn init_agents(lease: String) {
    *AGENTS.lock().unwrap() = Some(lease);
}

/// The panel-script store changed: derive the lease again and write it into every
/// retained `codenomad` lease now. Serialized, so the last change's reading
/// wins; an unchanged lease is left alone.
pub fn refresh_agents(lease: String) {
    {
        let mut agents = AGENTS.lock().unwrap();
        *agents = Some(lease);
    }
    crate::shared::plugin_lease_sync().notify_one();
}

/// Builds the combined JSON lease for the unified `codenomad` plugin, merging
/// `opencode` agent/skill files, `memory: true`, and `automation: true`. Returns
/// empty when none are requested.
fn codenomad_lease(agents_json: &str, memory: bool, automation: bool) -> String {
    let opencode = (!agents_json.is_empty())
        .then(|| serde_json::from_str::<Value>(agents_json).ok())
        .flatten()
        .and_then(|v| (v.get("version").and_then(Value::as_u64) == Some(1)).then(|| v.get("opencode").cloned()))
        .flatten()
        .filter(|v| v.as_object().is_some_and(|m| !m.is_empty()));
    if opencode.is_none() && !memory && !automation {
        return String::new();
    }
    let mut map = serde_json::Map::new();
    map.insert("version".into(), json!(1));
    if automation {
        map.insert("automation".into(), Value::Bool(true));
    }
    if memory {
        map.insert("memory".into(), Value::Bool(true));
    }
    if let Some(files) = opencode {
        map.insert("opencode".into(), files);
    }
    Value::Object(map).to_string()
}

fn automation_lease_requested(native_parent: bool, desktop_daemon: bool) -> bool {
    native_parent || desktop_daemon
}

/// `lease-request.ts` content per feature for this backend.
pub(super) fn content(app: &App, feature: &str) -> String {
    match feature {
        "codenomad" => codenomad_lease(
            &agents_lease(),
            crate::memory::lease_requested(app, crate::automation::published()),
            automation_lease_requested(crate::config::native_parent(), crate::config::desktop_daemon()),
        ),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codenomad_lease_combines_agents_memory_and_automation() {
        assert_eq!(codenomad_lease("", false, false), "");
        let agents = json!({"version":1,"opencode":{"agents/a.md":"---\ndescription: A\n---\nhi"}}).to_string();
        let all: Value = serde_json::from_str(&codenomad_lease(&agents, true, true)).unwrap();
        assert_eq!(all["version"], 1);
        assert_eq!(all["automation"], true);
        assert_eq!(all["memory"], true);
        assert_eq!(all["opencode"]["agents/a.md"], "---\ndescription: A\n---\nhi");
        let auto_only: Value = serde_json::from_str(&codenomad_lease("", false, true)).unwrap();
        assert_eq!(auto_only, json!({"version": 1, "automation": true}));
        let mem_only: Value = serde_json::from_str(&codenomad_lease("", true, false)).unwrap();
        assert_eq!(mem_only, json!({"version": 1, "memory": true}));
        assert!(!automation_lease_requested(false, false));
        assert!(automation_lease_requested(true, false));
        assert!(automation_lease_requested(false, true));
    }
}
