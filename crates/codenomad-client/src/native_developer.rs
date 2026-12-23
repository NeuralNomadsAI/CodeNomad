//! A desktop window answering the `developer.*` automation requests of a server it is connected to.
use std::time::Duration;

use serde_json::{Value, json};

use crate::{backend::Backend, history::Result};

/// Outlasts the server's ten-second long poll.
const POLL_TIMEOUT: Duration = Duration::from_secs(20);

/// `window` is the `runId` the server names in the commands meant for this window.
fn channel(backend: &Backend, window: &str, remote: bool) -> String {
    format!(
        "{}api/native-developer/channel?window={window}&remote={remote}",
        backend.base
    )
}

pub async fn next_developer_request(
    backend: &Backend,
    window: &str,
    remote: bool,
) -> Result<Option<Value>> {
    let response = backend
        .client
        .get(channel(backend, window, remote))
        .timeout(POLL_TIMEOUT)
        .send()
        .await?
        .error_for_status()?;
    if response.status() == reqwest::StatusCode::NO_CONTENT {
        return Ok(None);
    }
    Ok(Some(crate::backend::read_json(response).await?))
}

pub async fn answer_developer_request(
    backend: &Backend,
    request_id: &str,
    result: std::result::Result<Value, String>,
) -> Result<()> {
    let reply = match result {
        Ok(value) => json!({"type": "ok", "value": value}),
        Err(message) => json!({"type": "error", "message": message}),
    };
    backend
        .client
        .post(format!(
            "{}api/native-developer/channel/{request_id}/reply",
            backend.base
        ))
        .json(&reply)
        .send()
        .await?
        .error_for_status()?;
    Ok(())
}

pub async fn detach_developer_window(backend: &Backend, window: &str, remote: bool) -> Result<()> {
    backend
        .client
        .delete(channel(backend, window, remote))
        .send()
        .await?
        .error_for_status()?;
    Ok(())
}
