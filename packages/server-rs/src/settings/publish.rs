use super::{Kind, Settings, normalize::sanitize_server, remote_project_history};
use crate::App;
use serde_json::{Value, json};

fn ui_setting_bool(ui: &serde_json::Map<String, Value>, key: &str) -> bool {
    ui.get("settings").and_then(|settings| settings.get(key)).and_then(Value::as_bool).unwrap_or(false)
}

impl Settings {
    /// Whether `ui.settings.respectGitignore` is enabled (defaults to `false`).
    pub fn respect_gitignore(&self) -> bool {
        self.raw_config_owner("ui").ok().is_some_and(|ui| ui_setting_bool(&ui, "respectGitignore"))
    }

    /// Whether `ui.settings.keepComputerAwake` is enabled (defaults to `false`).
    pub fn keep_computer_awake(&self) -> bool {
        self.raw_config_owner("ui").ok().is_some_and(|ui| ui_setting_bool(&ui, "keepComputerAwake"))
    }
}

/// `SettingsService.publish` for an owner write.
pub(super) fn publish(app: &App, kind: Kind, name: &str, value: Value) {
    publish_with_order(app, kind, name, value, &[]);
}

pub(crate) fn publish_with_order(app: &App, kind: Kind, name: &str, value: Value, history_order: &[String]) {
    if kind == Kind::Config && name == "ui" {
        crate::search::invalidate_all();
        app.wake_lock.set_keep_awake(value.as_object().is_some_and(|ui| ui_setting_bool(ui, "keepComputerAwake")));
    }
    if kind == Kind::Config
        && name == "server"
        && let Some(map) = value.as_object()
    {
        app.releases.record_feed(crate::config::update_feed(map), &app.settings.location.config);
        if map.get("memoryEnabled") == Some(&Value::Bool(true)) {
            app.instructions.invalidate();
        }
    }
    let (event_type, value) = match kind {
        Kind::Config => {
            let mut value = sanitized(name, value);
            // The event names the owner; memory clients follow `memory.changed`.
            if name == "server"
                && let Some(server) = value.as_object_mut()
            {
                server.remove("memoryEnabled");
            }
            ("storage.configChanged", value)
        }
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

pub(super) fn sanitized(name: &str, value: Value) -> Value {
    match value {
        Value::Object(server) if name == "server" => Value::Object(sanitize_server(server)),
        value => value,
    }
}
