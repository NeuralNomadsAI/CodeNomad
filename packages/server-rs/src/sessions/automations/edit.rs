//! `PATCH .../automations/{automation}`: the person's changes to a prompt on a timer, saved in place.
//!
//! OpenCode takes no precondition on an update, so the values the person started from are compared with the
//! stored ones just before writing.

use std::time::Duration;

use axum::{
    Extension, Json,
    extract::{Path, State},
    http::{Method, StatusCode as Status},
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use tokio::time::Instant;

use crate::{Shared, auth::Principal};

use super::{
    mutations::{Admitted, admit},
    ownership::{is_current, same_directory},
    projection::project_automation,
    upstream::{no_store, request, send, upstream_error_message},
};

const EDIT_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    At,
    Every,
    Cron,
}

impl Kind {
    fn as_str(self) -> &'static str {
        match self {
            Self::At => "at",
            Self::Every => "every",
            Self::Cron => "cron",
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Schedule {
    #[serde(rename = "type")]
    kind: Kind,
    value: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Base {
    name: String,
    schedule: Schedule,
    prompt: String,
    expires: Option<f64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Edit {
    /// What the person started from.
    base: Base,
    name: Option<String>,
    schedule: Option<Schedule>,
    prompt: Option<String>,
    /// Empty removes the expiry.
    expires: Option<String>,
}

impl Edit {
    fn valid(&self) -> bool {
        let filled = |text: &str, limit: usize| !text.trim().is_empty() && text.chars().count() <= limit;
        self.name.as_deref().is_none_or(|name| filled(name, 1024))
            && self.schedule.as_ref().is_none_or(|schedule| filled(&schedule.value, 256))
            && self.prompt.as_deref().is_none_or(|prompt| filled(prompt, 64 * 1024))
            && self.expires.as_deref().is_none_or(|expires| expires.len() <= 128)
    }
}

/// Whether the projected automation still is what the person started from.
fn unchanged(base: &Base, current: &Value) -> bool {
    let kind = base.schedule.kind.as_str();
    current["editable"] == true
        && current["name"] == base.name.as_str()
        && current["trigger"]["type"] == kind
        && current["trigger"][kind] == base.schedule.value.as_str()
        && current["action"]["prompt"] == base.prompt.as_str()
        && current["expires"].as_f64() == base.expires
}

/// OpenCode keeps what an update leaves out, so only what the person changed is sent.
fn changes(edit: Edit, record: &Value) -> Value {
    let mut patch = Map::new();
    if let Some(name) = edit.name {
        patch.insert("name".into(), json!(name));
    }
    if let Some(schedule) = edit.schedule {
        let kind = schedule.kind.as_str();
        // The zone the automation runs in, so a new wall-clock time keeps its meaning.
        let zone = if record["trigger"]["tz"].is_string() { &record["trigger"]["tz"] } else { &record["tz"] };
        let mut trigger = Map::new();
        trigger.insert("type".into(), json!(kind));
        trigger.insert(kind.into(), json!(schedule.value));
        trigger.insert("tz".into(), zone.clone());
        patch.insert("trigger".into(), Value::Object(trigger));
    }
    if let Some(prompt) = edit.prompt {
        let mut action = json!({ "type": "prompt", "prompt": prompt });
        if !record["action"]["to"].is_null() {
            action["to"] = record["action"]["to"].clone();
        }
        patch.insert("action".into(), action);
    }
    if let Some(expires) = edit.expires {
        let expires = if expires.trim().is_empty() { json!(false) } else { json!(expires.trim()) };
        patch.insert("expires".into(), expires);
    }
    Value::Object(patch)
}

fn refusal(status: Status, message: &str) -> Response {
    no_store((status, Json(json!({ "status": "error", "error": message }))).into_response())
}

async fn save(app: Shared, wid: String, session_id: String, automation_id: String, edit: Edit) -> Response {
    if !edit.valid() {
        return refusal(Status::BAD_REQUEST, "Invalid automation request");
    }
    let deadline = Instant::now() + EDIT_TIMEOUT;
    let Admitted { owned, current, record } = match admit(&app, &wid, &session_id, &automation_id, deadline).await {
        Ok(admitted) => admitted,
        Err(response) => return response,
    };
    if !app.native.capabilities().automation_update {
        return refusal(Status::NOT_IMPLEMENTED, "Editing automations is not supported by this OpenCode runtime");
    }
    if !unchanged(&edit.base, &current.automation) {
        let changed = json!({ "status": "error", "code": "changed", "error": "The automation changed meanwhile" });
        return no_store((Status::CONFLICT, Json(changed)).into_response());
    }

    let failed = || refusal(Status::BAD_GATEWAY, "Could not update the automation");
    let path = format!("/api/experimental/automation/{automation_id}");
    let Ok(patch) = request(&app, &owned.endpoint, Method::PATCH, &path, &current.directory, &[]) else {
        return failed();
    };
    let Ok((status, body)) = send(patch.json(&changes(edit, &record)), deadline).await else {
        return failed();
    };
    if status == Status::NOT_FOUND {
        return refusal(Status::NOT_FOUND, "Automation not found");
    }
    if !status.is_success() {
        return match upstream_error_message(body.as_ref()) {
            Some(message) => no_store(
                (Status::BAD_GATEWAY, Json(json!({ "status": "error", "error": message, "upstream": true })))
                    .into_response(),
            ),
            None => failed(),
        };
    }
    if !is_current(&app, &wid, &owned) {
        return failed();
    }
    if let Some(updated) = body.as_ref().and_then(|body| project_automation(&body["data"]))
        && updated.automation["id"] == automation_id.as_str()
        && updated.session_id == current.session_id
        && updated.project_id == current.project_id
        && same_directory(&updated.directory, &current.directory)
    {
        return no_store(Json(json!({ "status": "ok", "automation": updated.automation })).into_response());
    }
    no_store(Json(json!({ "status": "ok" })).into_response())
}

pub(crate) async fn edit(
    State(app): State<Shared>,
    Path((wid, session_id, automation_id)): Path<(String, String, String)>,
    Extension(p): Extension<Principal>,
    Json(edit): Json<Edit>,
) -> Response {
    if p.live().is_err() {
        return no_store(crate::auth::unauthorized().into_response());
    }
    save(app, wid, session_id, automation_id, edit).await
}
