//! An application window answering the `developer.*` and `preview.*` requests of a server it is connected to.
use std::time::Duration;

use serde_json::{Value, json};

use crate::{backend::Backend, history::Result};

/// Outlasts the server's ten-second long poll.
const POLL_TIMEOUT: Duration = Duration::from_secs(20);

/// `window` is the `runId` the server names in the commands meant for this window; `computer` names
/// this computer to a server running on another one.
fn channel(backend: &Backend, window: &str, computer: Option<&str>) -> Result<reqwest::Url> {
    let mut url = reqwest::Url::parse(&backend.base)?.join("api/native-developer/channel")?;
    url.query_pairs_mut()
        .append_pair("window", window)
        .extend_pairs(computer.map(|name| ("computer", name)));
    Ok(url)
}

pub async fn next_developer_request(
    backend: &Backend,
    window: &str,
    computer: Option<&str>,
    desktop_update: bool,
) -> Result<Option<Value>> {
    let mut url = channel(backend, window, computer)?;
    if desktop_update {
        url.query_pairs_mut().append_pair("desktopUpdate", "true");
    }
    let response = backend
        .client
        .get(url)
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
    timeout: Duration,
) -> Result<()> {
    let reply = match result {
        Ok(value) => json!({"type": "ok", "value": value}),
        Err(message) => json!({"type": "error", "message": message}),
    };
    post_reply(backend, request_id, reply, timeout).await
}

/// Keep a desktop install pending. Only the final reply can authorize the handoff.
pub async fn report_download(backend: &Backend, request_id: &str, timeout: Duration) -> Result<()> {
    post_reply(backend, request_id, json!({"type": "downloading"}), timeout).await
}

async fn post_reply(
    backend: &Backend,
    request_id: &str,
    reply: Value,
    timeout: Duration,
) -> Result<()> {
    backend
        .client
        .post(format!(
            "{}api/native-developer/channel/{request_id}/reply",
            backend.base
        ))
        .timeout(timeout)
        .json(&reply)
        .send()
        .await?
        .error_for_status()?;
    Ok(())
}

pub async fn detach_developer_window(
    backend: &Backend,
    window: &str,
    computer: Option<&str>,
) -> Result<()> {
    backend
        .client
        .delete(channel(backend, window, computer)?)
        .send()
        .await?
        .error_for_status()?;
    Ok(())
}
