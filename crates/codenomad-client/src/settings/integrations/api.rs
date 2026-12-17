use super::{
    AttachOutcome, BindingState, DetachOutcome, HostOffer, InstallOutcome, IntegrationError,
    IntegrationResult, IntegrationScope, IntegrationsSnapshot,
    events::{valid_directory, valid_integration_id, valid_offer_id, valid_session_id},
    parse::{parse_binding, parse_hosts, parse_snapshot},
    transport::{get_request, parse_ok_json, send_get, send_post_json},
};
use crate::{
    backend::{Backend, read_json},
    history::valid_id,
};
use serde_json::{Value, json};

pub async fn resolve_directory(
    backend: &Backend,
    workspace: &str,
    session: Option<&str>,
) -> IntegrationResult<String> {
    if !valid_id(workspace) || session.is_some_and(|id| !valid_id(id)) {
        return Err(IntegrationError::Failed);
    }
    if let Some(session) = session {
        return super::super::session_directory(backend, workspace, session)
            .await
            .map_err(|_| IntegrationError::Failed);
    }
    let projects = backend
        .projects()
        .await
        .map_err(|_| IntegrationError::Failed)?;
    projects
        .into_iter()
        .find(|project| project.id == workspace)
        .map(|project| project.path)
        .filter(|path| crate::absolute_server_path(path))
        .ok_or(IntegrationError::Failed)
}

pub async fn load(
    backend: &Backend,
    workspace: &str,
    directory: &str,
) -> IntegrationResult<IntegrationsSnapshot> {
    load_catalog(backend, workspace, directory, false).await
}

pub async fn load_display(
    backend: &Backend,
    workspace: &str,
    directory: &str,
) -> IntegrationResult<IntegrationsSnapshot> {
    load_catalog(backend, workspace, directory, true).await
}

async fn load_catalog(
    backend: &Backend,
    workspace: &str,
    directory: &str,
    reuse_catalog: bool,
) -> IntegrationResult<IntegrationsSnapshot> {
    if !valid_id(workspace) || !valid_directory(directory) {
        return Err(IntegrationError::Failed);
    }
    let url = format!("{}api/workspaces/{workspace}/integrations", backend.base);
    let query = &[("directory", directory)];
    let mut request = get_request(backend, &url, query);
    if reuse_catalog {
        request = request.header("prefer", "codenomad-cached-catalog");
    }
    let response = request.send().await.map_err(|_| IntegrationError::Failed)?;
    let value = parse_ok_json(response).await?;
    parse_snapshot(&value, directory)
}

pub async fn install_catalog(
    backend: &Backend,
    workspace: &str,
    directory: &str,
    integration_id: &str,
    scope: IntegrationScope,
) -> IntegrationResult<()> {
    if !valid_id(workspace) || !valid_directory(directory) || !valid_integration_id(integration_id)
    {
        return Err(IntegrationError::Failed);
    }
    let url = format!(
        "{}api/workspaces/{workspace}/integrations/{integration_id}/install",
        backend.base
    );
    let value = send_post_json(
        backend,
        &url,
        &[("directory", directory)],
        &json!({ "scope": scope.as_str() }),
    )
    .await?;
    let Some(map) = value.as_object() else {
        return Err(IntegrationError::Failed);
    };
    let valid = map.len() == 3
        && map.get("scope").and_then(Value::as_str) == Some(scope.as_str())
        && map
            .get("spec")
            .and_then(Value::as_str)
            .is_some_and(|spec| !spec.is_empty())
        && map.get("reloadPending") == Some(&Value::Bool(true));
    if valid {
        Ok(())
    } else {
        Err(IntegrationError::Failed)
    }
}

pub async fn install_host(
    backend: &Backend,
    workspace: &str,
    directory: &str,
    integration_id: &str,
) -> IntegrationResult<InstallOutcome> {
    if !valid_id(workspace) || !valid_directory(directory) || !valid_integration_id(integration_id)
    {
        return Err(IntegrationError::Failed);
    }
    let url = format!(
        "{}api/workspaces/{workspace}/integrations/{integration_id}/install-host",
        backend.base
    );
    let value = send_post_json(backend, &url, &[("directory", directory)], &json!({})).await?;
    match value.get("outcome").and_then(Value::as_str) {
        Some("installed") => Ok(InstallOutcome::Installed),
        Some("updated") => Ok(InstallOutcome::Updated),
        Some("unchanged") => Ok(InstallOutcome::Unchanged),
        Some("refused") => Ok(InstallOutcome::Refused),
        Some("failed") => Ok(InstallOutcome::Failed),
        _ => Err(IntegrationError::Failed),
    }
}

pub async fn read_binding(
    backend: &Backend,
    workspace: &str,
    directory: &str,
    integration_id: &str,
    session_id: &str,
) -> BindingState {
    if !valid_id(workspace)
        || !valid_directory(directory)
        || !valid_integration_id(integration_id)
        || !valid_session_id(session_id)
    {
        return BindingState::Unknown;
    }
    let url = format!(
        "{}api/workspaces/{workspace}/integrations/{integration_id}/binding",
        backend.base
    );
    let Ok(response) = send_get(
        backend,
        &url,
        &[("directory", directory), ("sessionID", session_id)],
    )
    .await
    else {
        return BindingState::Unknown;
    };
    if !response.status().is_success() {
        return BindingState::Unknown;
    }
    match read_json(response).await {
        Ok(value) => parse_binding(&value),
        Err(_) => BindingState::Unknown,
    }
}

pub async fn list_hosts(
    backend: &Backend,
    workspace: &str,
    directory: &str,
    integration_id: &str,
) -> IntegrationResult<Vec<HostOffer>> {
    if !valid_id(workspace) || !valid_directory(directory) || !valid_integration_id(integration_id)
    {
        return Err(IntegrationError::Failed);
    }
    let url = format!(
        "{}api/workspaces/{workspace}/integrations/{integration_id}/hosts",
        backend.base
    );
    let response = send_get(backend, &url, &[("directory", directory)]).await?;
    let value = parse_ok_json(response).await?;
    parse_hosts(&value)
}

pub async fn attach_host(
    backend: &Backend,
    workspace: &str,
    directory: &str,
    integration_id: &str,
    session_id: &str,
    offer_id: &str,
) -> IntegrationResult<AttachOutcome> {
    if !valid_id(workspace)
        || !valid_directory(directory)
        || !valid_integration_id(integration_id)
        || !valid_session_id(session_id)
        || !valid_offer_id(offer_id)
    {
        return Err(IntegrationError::Failed);
    }
    let url = format!(
        "{}api/workspaces/{workspace}/integrations/{integration_id}/attach",
        backend.base
    );
    let value = send_post_json(
        backend,
        &url,
        &[("directory", directory)],
        &json!({ "sessionID": session_id, "offerID": offer_id }),
    )
    .await?;
    match value.get("outcome").and_then(Value::as_str) {
        Some("attached") => Ok(AttachOutcome::Attached),
        Some("busy") => Ok(AttachOutcome::Busy),
        Some("gone") => Ok(AttachOutcome::Gone),
        Some("refused") => Ok(AttachOutcome::Refused),
        _ => Err(IntegrationError::Failed),
    }
}

pub async fn detach_host(
    backend: &Backend,
    workspace: &str,
    directory: &str,
    integration_id: &str,
    session_id: &str,
) -> IntegrationResult<DetachOutcome> {
    if !valid_id(workspace)
        || !valid_directory(directory)
        || !valid_integration_id(integration_id)
        || !valid_session_id(session_id)
    {
        return Err(IntegrationError::Failed);
    }
    let url = format!(
        "{}api/workspaces/{workspace}/integrations/{integration_id}/detach",
        backend.base
    );
    let value = send_post_json(
        backend,
        &url,
        &[("directory", directory)],
        &json!({ "sessionID": session_id }),
    )
    .await?;
    match value.get("outcome").and_then(Value::as_str) {
        Some("detached") => Ok(DetachOutcome::Detached),
        Some("none") => Ok(DetachOutcome::None),
        _ => Err(IntegrationError::Failed),
    }
}
