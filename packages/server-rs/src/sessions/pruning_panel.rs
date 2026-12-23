//! What panel scripts ask of a session: the bundled `codenomad.session-pruning` plugin's methods,
//! the image gallery and the Images conversation.
use std::{sync::Arc, time::Duration};

use axum::http::StatusCode as Status;
use serde_json::{Value, json};
use tokio::time::Instant;

use super::{Action, fetch_session, is_json_content_type, prove_ownership, read_session_directory};
use crate::{
    App, Workspace,
    opencode::{self, Endpoint},
    sessions::images_conversation::images_conversation,
};

/// One fixed method of the bundled pruning plugin for a panel script: at the directory of a
/// session this workspace owns when `session_id` names one, else at the workspace's own.
pub(crate) async fn panel_method(
    app: &App,
    workspace: &Workspace,
    endpoint: &Arc<Endpoint>,
    session_id: Option<&str>,
    method: &str,
    input: &Value,
    limit: usize,
    timeout: Duration,
) -> Result<Value, ()> {
    // One deadline for finding the folder, reading natively and asking the plugin.
    let deadline = Instant::now() + timeout;
    let remaining = || deadline.saturating_duration_since(Instant::now());
    let (directory, session) =
        tokio::time::timeout_at(deadline, panel_target(app, workspace, endpoint, session_id, timeout))
            .await
            .map_err(|_| ())??;
    // Read from the local database when that gives the plugin's answer, else ask the plugin.
    if matches!(method, "images" | "imageRead" | "imageReference")
        && let Some(session) = &session
    {
        let native = crate::sessions::history::native_images(app, endpoint, session, method, input, deadline);
        if let Some(output) = tokio::time::timeout_at(deadline, native).await.map_err(|_| ())? {
            return Ok(output);
        }
    }
    if remaining().is_zero() {
        return Err(());
    }
    panel_output(send_panel_rpc(app, endpoint, &directory, method, input, remaining()).await?, limit).await
}

/// The Images conversation of the folder a panel script is at, `session_id`'s when it names one:
/// `mode` is `lookup`, `open` or `new`.
pub(crate) async fn panel_images_conversation(
    app: &App,
    workspace: &Workspace,
    endpoint: &Arc<Endpoint>,
    session_id: Option<&str>,
    mode: &str,
    deadline: Instant,
) -> Result<Value, ()> {
    let timeout = deadline.saturating_duration_since(Instant::now());
    let prepared = async {
        let (directory, _) = panel_target(app, workspace, endpoint, session_id, timeout).await?;
        let permissions = if mode == "lookup" {
            None
        } else {
            crate::sessions::permission_mode::new_root(app, endpoint, &directory, true).await.map_err(|_| ())?
        };
        // OpenCode's own spelling of the folder is how it stores the folder's sessions.
        let (stored, project) = location(app, endpoint, &directory, timeout).await?;
        Ok::<_, ()>((directory, permissions, stored, project))
    };
    let (directory, permissions, stored, project) =
        tokio::time::timeout_at(deadline, prepared).await.map_err(|_| ())??;
    let output = images_conversation(app, endpoint, &stored, &project, mode, permissions.clone(), deadline).await;
    // Past the deadline too: a conversation just created must not be left without its ownership record.
    if let Some(block) = permissions
        && output["created"] == true
    {
        let created = output["sessionID"].as_str().ok_or(())?;
        crate::sessions::permission_mode::confirm_root(
            app,
            endpoint,
            &directory,
            &project,
            created,
            &block,
            false,
            || app.workspace_current(workspace),
        )
        .await
        .map_err(|_| ())?;
    }
    Ok(output)
}

/// The project OpenCode itself gives `directory`.
pub(crate) async fn location_project(
    app: &App,
    endpoint: &Endpoint,
    directory: &str,
    timeout: Duration,
) -> Result<String, ()> {
    location(app, endpoint, directory, timeout).await.map(|(_, project)| project)
}

/// OpenCode's own name of `directory`, and the project it gives it.
async fn location(app: &App, endpoint: &Endpoint, directory: &str, timeout: Duration) -> Result<(String, String), ()> {
    let url = endpoint.url.join("/api/location").map_err(|_| ())?;
    let response = app
        .native
        .client
        .get(url)
        .basic_auth("opencode", Some(&endpoint.password))
        .query(&[("location[directory]", directory)])
        .timeout(timeout)
        .send()
        .await
        .map_err(|_| ())?;
    if response.status() != Status::OK || !is_json_content_type(response.headers()) {
        return Err(());
    }
    let body: Value = serde_json::from_slice(&opencode::read_bytes(response, 128 * 1024).await?).map_err(|_| ())?;
    // OpenCode normalises the folder it echoes (separators, trailing one), so another spelling is compared by
    // folder identity. An OpenCode workspace is another place, even at the same path.
    let identity = |path: &str| crate::fs_util::host_identity(std::path::Path::new(path)).ok();
    let returned = body["directory"].as_str().ok_or(())?;
    let same = returned == directory || identity(returned).is_some_and(|id| identity(directory) == Some(id));
    if !same || !body["workspaceID"].is_null() {
        return Err(());
    }
    let project = body["project"]["id"].as_str().filter(|s| !s.is_empty()).ok_or(())?;
    Ok((returned.to_owned(), project.to_owned()))
}

pub(crate) async fn panel_session_directory(
    app: &App,
    workspace: &Workspace,
    endpoint: &Arc<Endpoint>,
    session_id: &str,
    deadline: Instant,
) -> Result<String, ()> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    let (directory, ..) =
        tokio::time::timeout_at(deadline, panel_target(app, workspace, endpoint, Some(session_id), remaining))
            .await
            .map_err(|_| ())??;
    (app.native.current(endpoint) && app.workspace_current(workspace)).then_some(directory).ok_or(())
}

async fn panel_target(
    app: &App,
    workspace: &Workspace,
    endpoint: &Arc<Endpoint>,
    session_id: Option<&str>,
    timeout: Duration,
) -> Result<(String, Option<Value>), ()> {
    if let Some(id) = session_id {
        let session = fetch_session(app, endpoint, id, timeout).await?;
        let directory = read_session_directory(&session, Action::Preview).map_err(|_| ())?;
        prove_ownership(app, workspace, endpoint, &directory).await?.ok_or(())?;
        return Ok((directory, Some(session)));
    }
    let directory = workspace.location["directory"]
        .as_str()
        .map_or_else(|| workspace.path.to_string_lossy().into_owned(), str::to_owned);
    Ok((directory, None))
}

async fn send_panel_rpc(
    app: &App,
    endpoint: &Endpoint,
    directory: &str,
    method: &str,
    payload: &Value,
    timeout: Duration,
) -> Result<reqwest::Response, ()> {
    let url = endpoint.url.join(&format!("/api/rpc/codenomad.session-pruning/{method}")).map_err(|_| ())?;
    app.native
        .client
        .post(url)
        .basic_auth("opencode", Some(&endpoint.password))
        .query(&[("location[directory]", directory)])
        .json(&json!({ "input": payload }))
        .timeout(timeout)
        .send()
        .await
        .map_err(|_| ())
}

async fn panel_output(response: reqwest::Response, limit: usize) -> Result<Value, ()> {
    if response.status() != Status::OK {
        return Err(());
    }
    let body: Value = serde_json::from_slice(&opencode::read_bytes(response, limit).await?).map_err(|_| ())?;
    body.get("output").cloned().ok_or(())
}
