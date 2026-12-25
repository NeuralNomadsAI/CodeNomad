//! What panel scripts ask of a session: the image gallery and the Images conversation.
use std::{path::PathBuf, sync::Arc, time::Duration};

use axum::http::StatusCode as Status;
use serde_json::Value;
use tokio::time::Instant;

use super::{Action, fetch_session, is_json_content_type, prove_ownership, read_session_directory};
use crate::{
    App, Shared, Workspace,
    opencode::{self, Endpoint},
    sessions::images_conversation::images_conversation,
    worktrees::exclude::{self, Exclusion},
};

/// `images`, `imageRead` or `imageReference` in a session this workspace owns.
pub(crate) async fn panel_method(
    app: &App,
    workspace: &Workspace,
    endpoint: &Arc<Endpoint>,
    session_id: &str,
    method: &str,
    input: &Value,
    deadline: Instant,
) -> Result<Value, ()> {
    let read = async {
        let timeout = deadline.saturating_duration_since(Instant::now());
        let (_, session) = panel_target(app, workspace, endpoint, Some(session_id), timeout).await?;
        let session = session.ok_or(())?;
        crate::sessions::history::native_images(app, endpoint, &session, method, input, deadline).await.ok_or(())
    };
    tokio::time::timeout_at(deadline, read).await.map_err(|_| ())?
}
/// The Images conversation of the folder a panel script is at, `session_id`'s when it names one:
/// `mode` is `lookup`, `open` or `new`.
pub(crate) async fn panel_images_conversation(
    app: &Shared,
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
        let location = location(app, endpoint, &directory, timeout).await?;
        Ok::<_, ()>((permissions, location))
    };
    let (permissions, location) = tokio::time::timeout_at(deadline, prepared).await.map_err(|_| ())??;
    let mut found = images_conversation(app, endpoint, workspace, &location, mode, permissions, deadline).await;
    if found["status"] == "found" {
        let folder = PathBuf::from(&location.0);
        if mode != "lookup" {
            // Not awaited: Git neither delays nor fails the opening.
            tokio::spawn(exclude_design_images(folder));
        } else if session_id.is_some() && found["sessionID"].as_str() == session_id {
            // The Design conversation is displayed: its panel shows the outcome.
            let excluded = tokio::spawn(exclude_design_images(folder));
            if let Ok(Ok(outcome)) = tokio::time::timeout_at(deadline, excluded).await {
                found["gitExclusion"] = outcome.into();
            }
        }
    }
    Ok(found)
}

/// Keeps the Design agent's images of `folder` out of Git, answering `gitExclusion`.
async fn exclude_design_images(folder: PathBuf) -> &'static str {
    match exclude::add(&folder, &folder, ".codenomad/design/").await {
        Ok(Exclusion::Listed) => "excluded",
        Ok(Exclusion::NotRepository) => "not-repository",
        Ok(Exclusion::Unavailable) | Err(_) => "unavailable",
    }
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
