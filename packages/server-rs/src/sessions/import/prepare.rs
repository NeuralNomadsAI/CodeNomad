//! What an exported conversation keeps when it is imported. `info` is rebuilt from the fields
//! that describe the conversation itself, so nothing else the file says (permissions, agent,
//! model, project, folder, parent, metadata, archive date) reaches OpenCode.

use axum::http::StatusCode as Status;
use serde_json::{Map, Value, json};

use crate::{Error, opencode, sessions::export::coded_error};

const INFO: [&str; 5] = ["id", "title", "cost", "tokens", "outcome"];
const TIME: [&str; 5] = ["created", "updated", "busy", "idle", "viewed"];
/// Both speak to the model for the machine the file comes from: its instructions, and the
/// folder it moved to, which OpenCode also reads back to compare files.
const FOREIGN_MESSAGES: [&str; 2] = ["system", "location-switched"];

pub(super) struct Conversation {
    pub(super) id: String,
    info: Map<String, Value>,
    messages: Vec<Value>,
}

fn invalid() -> Error {
    coded_error(Status::BAD_REQUEST, "Not an exported conversation", "invalid")
}

fn pick<const N: usize>(source: &mut Map<String, Value>, keys: [&str; N]) -> Map<String, Value> {
    keys.into_iter().filter_map(|key| source.remove_entry(key)).collect()
}

pub(super) fn read(bytes: &[u8]) -> Result<Conversation, Error> {
    let Ok(Value::Object(mut file)) = serde_json::from_slice(bytes) else { return Err(invalid()) };
    let Some(Value::Object(mut source)) = file.remove("info") else { return Err(invalid()) };
    let Some(Value::Array(mut messages)) = file.remove("messages") else { return Err(invalid()) };
    let id = source
        .get("id")
        .and_then(Value::as_str)
        .filter(|id| id.starts_with("ses") && id.len() <= 512 && opencode::valid_id(id))
        // Reserved for schedule carriers, which are never ordinary conversations.
        .filter(|id| !id.starts_with("ses_cn_schedule_"))
        .ok_or_else(invalid)?
        .to_owned();
    if messages.iter().any(|message| !message["type"].is_string()) {
        return Err(invalid());
    }
    messages.retain(|message| !FOREIGN_MESSAGES.iter().any(|kind| message["type"] == *kind));
    let mut time = match source.remove("time") {
        Some(Value::Object(time)) => time,
        _ => return Err(invalid()),
    };
    let mut info = pick(&mut source, INFO);
    info.insert("time".into(), Value::Object(pick(&mut time, TIME)));
    Ok(Conversation { id, info, messages })
}

impl Conversation {
    /// The body of OpenCode's import, placed in `directory` with the rules a new conversation
    /// takes there (`None`: OpenCode's own).
    pub(super) fn request(mut self, project: &str, directory: &str, permissions: Option<&Value>) -> Value {
        let location = json!({ "directory": directory });
        self.info.insert("projectID".into(), json!(project));
        self.info.insert("location".into(), location.clone());
        if let Some(permissions) = permissions {
            self.info.insert("permissions".into(), permissions.clone());
        }
        json!({ "info": self.info, "messages": self.messages, "location": location })
    }
}
