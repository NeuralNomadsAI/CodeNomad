//! Commands sent to the preview of a conversation through the native host.
use std::time::Duration;

use serde_json::{Value, json};

use crate::host::native_parent;

pub(crate) async fn native_preview(
    method: &str,
    session: &str,
    mut params: Value,
    timeout: Duration,
) -> Result<Value, String> {
    params["sessionID"] = json!(session);
    native_parent::request(method, params, timeout).await
}

pub(crate) async fn preview_command(
    session: &str,
    command: Value,
    target: Option<&str>,
    owners: &[String],
    timeout: Duration,
) -> Result<Value, String> {
    let mut params = json!({"command": command, "workspaceIDs": owners});
    if command["action"] != "open" {
        params["target"] = json!(target.ok_or("A current browser target is required")?);
    }
    native_preview("browser.execute", session, params, timeout).await
}
