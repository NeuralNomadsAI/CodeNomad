//! `tools.codenomad.memory`, over the same `service::execute` as the Preferences.
use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;

use super::model::{Code, MemoryError, fail};
use super::service::{self, Target};
use crate::Shared;

const DEFINITION: &str = include_str!("tool.json");
const MAX_RESULT: usize = 512 * 1024;

pub fn definition() -> Value {
    serde_json::from_str(DEFINITION).expect("the shared tool definition")
}

/// The result as JSON, or the words of its error.
pub async fn call(app: &Shared, session: &str, input: &Value, cancel: CancellationToken) -> Result<String, String> {
    let Some(operation) = operation(input) else {
        return Err("Invalid memory input. Use list; read with query or title; save with title, type and text; delete with id and revision. Always supply scope.".to_owned());
    };
    let mutation = matches!(operation["action"].as_str(), Some("save" | "delete"));
    let (task_app, target) = (app.clone(), Target::Session(session.to_owned()));
    // Its own task: a link that closes must not stop Git halfway. Cancelled before its journal is written, a change
    // is not made; after that, it is.
    let done = tokio::spawn(async move { service::execute(&task_app, &operation, target, Some(&cancel)).await });
    let result = done.await.unwrap_or_else(|_| Err(fail(Code::Unreadable, "Memory operation failed")));
    let text = result.map_err(|error| message(error, mutation))?.to_string();
    if text.len() > MAX_RESULT {
        return Err("The memory result is too large. Read one entry by its exact id or title.".to_owned());
    }
    Ok(text)
}

/// Adapts tool input: `save` takes content flat, and `read` accepts `title` as an alias for `query`.
fn operation(input: &Value) -> Option<Value> {
    let mut operation = input.as_object()?.clone();
    match operation.get("action")?.as_str()? {
        "save" => {
            let mut content = Map::new();
            for key in ["title", "type", "text"] {
                if let Some(value) = operation.remove(key) {
                    content.insert(key.to_owned(), value);
                }
            }
            if operation.insert("content".to_owned(), content.into()).is_some() {
                return None;
            }
        }
        "read" if !operation.contains_key("query") => {
            if let Some(title) = operation.remove("title") {
                operation.insert("query".to_owned(), title);
            }
        }
        _ => {}
    }
    let operation = Value::Object(operation);
    service::parse_operation(&operation).is_some().then_some(operation)
}

fn message(error: MemoryError, mutation: bool) -> String {
    match error.code {
        Code::Full => format!(
            "Memory is full. Merge or delete entries before saving. Current titles: {}",
            json!(error.titles.unwrap_or_default())
        ),
        Code::Disabled => "Memory is disabled. The user can enable agent memory in CodeNomad Preferences.".to_owned(),
        Code::Conflict => "Memory conflict. Verify the owning CodeNomad backend and read the current entry before changing it.".to_owned(),
        Code::Invalid => "Invalid memory operation. Read the entry first; edits and deletes require its current id and revision. Titles allow 60 characters; text allows 2000.".to_owned(),
        _ if mutation => "Memory mutation could not be confirmed. Do not replay it automatically. List/read memory to verify the result before deciding on another write.".to_owned(),
        _ => "Memory is unavailable. Verify the owning CodeNomad backend and retry the read when available.".to_owned(),
    }
}
