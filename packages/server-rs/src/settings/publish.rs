use super::{Kind, Settings, normalize::sanitize_server, remote_project_history};
use crate::App;
use serde_json::{Value, json};

impl Settings {
    /// Whether `ui.settings.respectGitignore` is enabled (defaults to `false`).
    pub fn respect_gitignore(&self) -> bool {
        self.raw_config_owner("ui")
            .ok()
            .and_then(|ui| ui.get("settings")?.get("respectGitignore")?.as_bool())
            .unwrap_or(false)
    }

    /// Whether `ui.settings.keepComputerAwake` is enabled (defaults to `false`).
    pub fn keep_computer_awake(&self) -> bool {
        self.raw_config_owner("ui")
            .ok()
            .and_then(|ui| ui.get("settings")?.get("keepComputerAwake")?.as_bool())
            .unwrap_or(false)
    }
}

fn keep_computer_awake_in_ui(ui: &Value) -> bool {
    ui.get("settings").and_then(|settings| settings.get("keepComputerAwake")).and_then(Value::as_bool).unwrap_or(false)
}

/// `SettingsService.publish` for an owner write.
pub(super) fn publish(app: &App, kind: Kind, name: &str, value: Value) {
    publish_with_order(app, kind, name, value, &[]);
}

pub(crate) fn publish_with_order(app: &App, kind: Kind, name: &str, value: Value, history_order: &[String]) {
    if kind == Kind::Config && name == "ui" {
        crate::search::invalidate_all();
        app.wake_lock.set_keep_awake(keep_computer_awake_in_ui(&value));
    }
    if kind == Kind::Config
        && name == "server"
        && let Some(map) = value.as_object()
    {
        app.releases.record_feed(crate::config::update_feed(map), &app.settings.location.config);
        if map.get("memoryEnabled") == Some(&Value::Bool(true)) {
            app.memory_sync.invalidate();
        }
    }
    let (event_type, value) = match kind {
        Kind::Config => ("storage.configChanged", sanitized(name, value, false)),
        Kind::State => (
            "storage.stateChanged",
            if matches!(name, "sessionFavorites" | "sessionPermissionBlocks") { json!({}) } else { value },
        ),
    };
    let event = json!({"type": event_type, "owner": name, "value": value});
    if kind == Kind::State
        && name == "ui"
        && !history_order.is_empty()
        && let Some(map) = event["value"].as_object()
    {
        #[derive(serde::Serialize)]
        struct OrderedEvent<'a> {
            #[serde(rename = "type")]
            event_type: &'a str,
            owner: &'a str,
            value: remote_project_history::OrderedStateOwner<'a>,
        }
        if let Ok(text) = serde_json::to_string(&OrderedEvent {
            event_type,
            owner: name,
            value: remote_project_history::OrderedStateOwner(map, history_order),
        }) {
            app.emit_serialized(event, text);
            return;
        }
    }
    app.emit(event);
}

pub(super) fn sanitized(name: &str, value: Value, include_memory: bool) -> Value {
    match value {
        Value::Object(mut server) if name == "server" => {
            if !include_memory {
                server.remove("memoryEnabled");
            }
            Value::Object(sanitize_server(server))
        }
        value => value,
    }
}
