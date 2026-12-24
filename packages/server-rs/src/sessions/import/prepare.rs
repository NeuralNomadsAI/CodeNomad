//! What an exported conversation keeps when it is imported. `info` is rebuilt from the fields
//! that describe the conversation itself, so nothing else the file says (permissions, agent,
//! model, project, folder, parent, metadata, archive date) reaches OpenCode. Messages stay as
//! history, without what would steer a later turn or name something to load.

use axum::http::StatusCode as Status;
use serde_json::{Map, Value, json};

use crate::{Error, opencode, opencode_wire::is_carrier_session, sessions::export::coded_error};

const INFO: [&str; 5] = ["id", "title", "cost", "tokens", "outcome"];
const TIME: [&str; 5] = ["created", "updated", "busy", "idle", "viewed"];
/// The message types that are the conversation itself.
const HISTORY: [&str; 7] = ["assistant", "compaction", "idle", "shell", "skill", "synthetic", "user"];
/// Left out: they select an agent or a model, or speak for the machine the file comes from.
const SETTINGS: [&str; 4] = ["agent-switched", "location-switched", "model-switched", "system"];
/// The largest instant a JavaScript date holds.
const MAX_MILLIS: u64 = 8_640_000_000_000_000;

pub(super) struct Conversation {
    pub(super) id: String,
    info: Value,
    messages: Vec<Value>,
}

fn invalid() -> Error {
    coded_error(Status::BAD_REQUEST, "Not an exported conversation", "invalid")
}

fn pick<const N: usize>(source: &mut Map<String, Value>, keys: [&str; N]) -> Map<String, Value> {
    keys.into_iter().filter_map(|key| source.remove_entry(key)).collect()
}

/// A tool call as history: finished, with no job to wait on and no file left elsewhere.
fn finished(part: &mut Value) -> bool {
    if part["type"] != "tool" {
        return true;
    }
    // This server would resume or settle a call still pending.
    if !matches!(part["state"]["status"].as_str(), Some("completed" | "error")) {
        return false;
    }
    let Some(state) = part.get_mut("state").and_then(Value::as_object_mut) else { return false };
    // An older list of files, which the app still opens by address.
    state.remove("attachments");
    if let Some(metadata) = state.get_mut("metadata").and_then(Value::as_object_mut) {
        // OpenCode finds the saved run of a Code Mode call by it after a restart.
        metadata.remove("jobID");
    }
    if let Some(content) = state.get_mut("content").and_then(Value::as_array_mut) {
        for item in content.iter_mut().filter(|item| item["type"] == "file") {
            // Anything but the bytes themselves names a local file, a remote address or a stored blob.
            let bytes = item["uri"].as_str().and_then(|uri| uri.get(..5));
            if !bytes.is_some_and(|scheme| scheme.eq_ignore_ascii_case("data:")) {
                let mime = item["mime"].as_str().unwrap_or("file");
                let name = item["name"].as_str().map(|name| format!(": {name}")).unwrap_or_default();
                *item = json!({ "type": "text", "text": format!("[Attached {mime}{name}]") });
            }
        }
    }
    true
}

/// The message as it is imported, `None` when it is left out. An unknown type is refused: what it
/// does on this server cannot be told.
fn history(mut message: Value) -> Result<Option<Value>, Error> {
    let kind = message["type"].as_str().ok_or_else(invalid)?.to_owned();
    if SETTINGS.contains(&kind.as_str()) {
        return Ok(None);
    }
    let fields = message.as_object_mut().filter(|_| HISTORY.contains(&kind.as_str())).ok_or_else(invalid)?;
    // A provider's compaction replays its own window, system text included, in place of a summary.
    // The last two names are those of older exports, which OpenCode still reads.
    if kind == "compaction"
        && ["native", "providerState", "providerContext"].iter().any(|key| fields.contains_key(*key))
    {
        return Ok(None);
    }
    // OpenCode takes orders from `metadata`: system-role reminders, local files to read,
    // instructions already given.
    let mut metadata = match fields.remove("metadata") {
        Some(Value::Object(metadata)) => metadata,
        _ => Map::new(),
    };
    let kept = match kind.as_str() {
        // A background shell's result is in the conversation already.
        "shell" => pick(&mut metadata, ["background"]),
        "compaction" => pick(&mut metadata, ["keepID", "recent"]),
        _ => Map::new(),
    };
    if !kept.is_empty() {
        fields.insert("metadata".into(), Value::Object(kept));
    }
    if kind == "user"
        && let Some(files) = fields.get_mut("files").and_then(Value::as_array_mut)
    {
        // The bytes are in the file: no address is kept, which could name a blob stored here.
        for file in files.iter_mut().filter_map(Value::as_object_mut) {
            file.remove("uri");
            file.remove("url");
            file.insert("source".into(), json!({ "type": "inline" }));
        }
    }
    if kind == "assistant" {
        // A revert would restore the project's files from the snapshot.
        fields.remove("snapshot");
        if let Some(content) = fields.get_mut("content").and_then(Value::as_array_mut) {
            content.retain_mut(finished);
        }
    }
    Ok(Some(message))
}

pub(super) fn read(bytes: &[u8]) -> Result<Conversation, Error> {
    let Ok(Value::Object(mut file)) = serde_json::from_slice(bytes) else { return Err(invalid()) };
    let Some(Value::Object(mut source)) = file.remove("info") else { return Err(invalid()) };
    let Some(Value::Array(messages)) = file.remove("messages") else { return Err(invalid()) };
    let id = source
        .get("id")
        .and_then(Value::as_str)
        .filter(|id| id.starts_with("ses") && id.len() <= 512 && opencode::valid_id(id))
        .ok_or_else(invalid)?
        .to_owned();
    let mut time = match source.remove("time") {
        Some(Value::Object(time)) => time,
        _ => return Err(invalid()),
    };
    // CodeNomad identifies the conversation by this date: refuse it before anything is written.
    if !time.get("created").and_then(Value::as_u64).is_some_and(|created| created <= MAX_MILLIS) {
        return Err(invalid());
    }
    let mut info = pick(&mut source, INFO);
    info.insert("time".into(), Value::Object(pick(&mut time, TIME)));
    let info = Value::Object(info);
    // Schedule carriers are never ordinary conversations.
    if is_carrier_session(&id, &info) {
        return Err(invalid());
    }
    let messages = messages.into_iter().filter_map(|message| history(message).transpose()).collect::<Result<_, _>>()?;
    Ok(Conversation { id, info, messages })
}

impl Conversation {
    /// The body of OpenCode's import, placed in `directory` with the rules a new conversation
    /// takes there (`None`: OpenCode's own).
    pub(super) fn request(mut self, project: &str, directory: &str, permissions: Option<&Value>) -> Value {
        let location = json!({ "directory": directory });
        self.info["projectID"] = json!(project);
        self.info["location"] = location.clone();
        if let Some(permissions) = permissions {
            self.info["permissions"] = permissions.clone();
        }
        json!({ "info": self.info, "messages": self.messages, "location": location })
    }
}
