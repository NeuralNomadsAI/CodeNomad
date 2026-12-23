//! Panel-script RPC helpers over the bundled `codenomad.session-pruning` plugin.
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    time::Duration,
};

use axum::http::StatusCode as Status;
use serde_json::{Value, json};
use tokio::time::Instant;

use super::{
    Action, OwnedTarget, READY_CAP, enter_checkout, fetch_session, is_json_content_type, prepare_pruning,
    prove_ownership, read_session_directory, revalidate,
};
use crate::{
    App, Shared, Workspace,
    opencode::{self, Endpoint},
    worktrees::fence,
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
    let (directory, _, session) =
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
    let mut payload = input.clone();
    let mut root_permissions = None;
    if method == "imagesConversation" && matches!(payload.get("mode").and_then(Value::as_str), Some("open" | "new")) {
        root_permissions =
            crate::sessions::permission_mode::new_root(app, endpoint, &directory, true).await.map_err(|_| ())?;
        if let Some(block) = &root_permissions
            && let Some(obj) = payload.as_object_mut()
        {
            obj.insert("permissions".into(), block.clone());
        }
    }
    let output =
        panel_output(send_panel_rpc(app, endpoint, &directory, method, &payload, remaining()).await?, limit).await?;
    if let Some(block) = root_permissions
        && output["created"] == true
    {
        let created_id = output["sessionID"].as_str().filter(|id| opencode::valid_id(id)).ok_or(())?;
        let project = location_project(app, endpoint, &directory, timeout).await?;
        crate::sessions::permission_mode::confirm_root(
            app,
            endpoint,
            &directory,
            &project,
            created_id,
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
    body["project"]["id"].as_str().filter(|s| !s.is_empty()).map(str::to_owned).ok_or(())
}

/// A cold Location can lack the RPC registration on the first, ordinary dispatch.
pub(crate) async fn panel_images_lookup(
    app: &Shared,
    workspace: &Workspace,
    endpoint: &Arc<Endpoint>,
    session_id: Option<&str>,
    deadline: Instant,
    retry_granted: impl FnOnce() -> bool,
) -> Result<Value, ()> {
    const METHOD: &str = "imagesConversation";
    const LIMIT: usize = 64 * 1024;
    let remaining = || deadline.saturating_duration_since(Instant::now());
    let timeout = remaining();
    let (directory, target, _) = panel_target(app, workspace, endpoint, session_id, timeout).await?;
    let input = json!({"mode":"lookup"});
    let first = send_panel_rpc(app, endpoint, &directory, METHOD, &input, timeout).await?;
    if first.status() != Status::BAD_REQUEST {
        return panel_output(first, LIMIT).await;
    }
    if !crate::bundled_plugins::lifecycle::has_strict_ready_lease(app, endpoint) {
        return Err(());
    }
    let body_deadline = deadline.min(Instant::now() + Duration::from_millis(250));
    let body = tokio::time::timeout_at(body_deadline, opencode::read_json(first, 8 * 1024)).await.map_err(|_| ())??;
    if !opencode::native_rpc_absent(&body, Status::BAD_REQUEST) || body["type"] != "rpc.unavailable" {
        return Err(());
    }

    tokio::time::timeout_at(deadline, async {
        let mut displays = vec![fence::capture_display(&fence::identity(&workspace.path))];
        let is_current = |displays: &[Arc<AtomicBool>]| {
            app.native.current(endpoint) && app.workspace_current(workspace) && displays.iter().all(|d| d.load(Relaxed))
        };
        let target = match target {
            Some(target) => target,
            None => prove_ownership(app, workspace, endpoint, &directory).await?.ok_or(())?,
        };
        let _entered = enter_checkout(app, &target, None, &mut displays, is_current).await.map_err(|_| ())?;
        let recheck_location = || async {
            if let Some(id) = session_id {
                revalidate(app, workspace, endpoint, id, Action::Preview, &target, &displays, remaining).await?;
            } else {
                let fresh = prove_ownership(app, workspace, endpoint, &directory).await?.ok_or(())?;
                if !target.same_placement(&fresh) {
                    return Err(());
                }
            }
            Ok(())
        };
        recheck_location().await?;
        let ready_deadline = deadline.min(Instant::now() + READY_CAP);
        prepare_pruning(app, endpoint, &target.directory, ready_deadline, || is_current(&displays)).await?;
        recheck_location().await?;
        if !retry_granted() || !is_current(&displays) || remaining().is_zero() {
            return Err(());
        }
        let result =
            panel_output(send_panel_rpc(app, endpoint, &directory, METHOD, &input, remaining()).await?, LIMIT).await?;
        is_current(&displays).then_some(result).ok_or(())
    })
    .await
    .map_err(|_| ())?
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
) -> Result<(String, Option<OwnedTarget>, Option<Value>), ()> {
    if let Some(id) = session_id {
        let session = fetch_session(app, endpoint, id, timeout).await?;
        let directory = read_session_directory(&session, Action::Preview).map_err(|_| ())?;
        let target = prove_ownership(app, workspace, endpoint, &directory).await?.ok_or(())?;
        return Ok((directory, Some(target), Some(session)));
    }
    let directory = workspace.location["directory"]
        .as_str()
        .map_or_else(|| workspace.path.to_string_lossy().into_owned(), str::to_owned);
    Ok((directory, None, None))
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
