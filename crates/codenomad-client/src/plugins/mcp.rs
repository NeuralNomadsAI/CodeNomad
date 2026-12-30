//! OpenCode V2 MCP server status, connect/disconnect, and OAuth actions.
use super::{
    ActionError, MAX_ITEMS, MAX_RESPONSE_BYTES, REQUEST_TIMEOUT, classify_action_error,
    route_unavailable,
};
use crate::{
    backend::{Backend, read_json_limited},
    history::{Result, valid_id},
    settings::provider_auth::{self, AuthError, OAuthAttempt, OAuthMode},
};
use futures_lite::future::or;
use serde_json::Value;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum McpState {
    Running,
    Pending,
    Stopped,
    NeedsAuth(Option<String>),
    NeedsClientRegistration(Option<String>),
    Error(Option<String>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpServer {
    pub name: String,
    pub title: Option<String>,
    pub integration_id: Option<String>,
    pub status: McpState,
}

impl McpServer {
    pub fn display_name(&self) -> &str {
        self.title
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(&self.name)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpSnapshot {
    pub directory: String,
    pub servers: Vec<McpServer>,
}

pub async fn load_mcp(backend: &Backend, directory: Option<&str>) -> Result<Option<McpSnapshot>> {
    if !valid_id(&backend.workspace) {
        return Err("Invalid workspace identifier".into());
    }
    let resolved = if let Some(dir) = directory.or(backend.session_directory.as_deref()) {
        if !crate::absolute_server_path(dir) {
            return Err("Invalid MCP Location".into());
        }
        Some(dir.to_owned())
    } else if valid_id(&backend.session) {
        let dir = backend.prompt_directory().await?;
        if !crate::absolute_server_path(&dir) {
            return Err("Invalid MCP session Location".into());
        }
        Some(dir)
    } else {
        None
    };
    let mut request = backend
        .client
        .get(format!(
            "{}workspaces/{}/instance/api/mcp",
            backend.base, backend.workspace
        ))
        .timeout(REQUEST_TIMEOUT);
    if let Some(dir) = resolved.as_deref() {
        request = request.query(&[("location[directory]", dir)]);
    }
    #[cfg(target_arch = "wasm32")]
    let request = request.fetch_cache_no_store();
    let response = request.send().await?;
    let Some(response) = route_unavailable(response).await? else {
        return Ok(None);
    };
    let value = read_json_limited(response, MAX_RESPONSE_BYTES).await?;
    Ok(Some(parse_mcp_snapshot(&value, resolved.as_deref())?))
}

pub async fn toggle_mcp(
    backend: &Backend,
    directory: &str,
    server: &str,
    connect: bool,
) -> std::result::Result<(), ActionError> {
    if !valid_id(&backend.workspace)
        || !crate::absolute_server_path(directory)
        || !valid_server_name(server)
    {
        return Err(ActionError::Failed);
    }
    let mut url = reqwest::Url::parse(&format!(
        "{}workspaces/{}/instance/api/experimental/mcp",
        backend.base, backend.workspace
    ))
    .map_err(|_| ActionError::Failed)?;
    url.path_segments_mut()
        .map_err(|_| ActionError::Failed)?
        .extend([server, if connect { "connect" } else { "disconnect" }]);
    let response = backend
        .client
        .post(url)
        .query(&[("location[directory]", directory)])
        .timeout(REQUEST_TIMEOUT)
        .send()
        .await
        .map_err(|_| ActionError::Failed)?;
    if !response.status().is_success() {
        return Err(classify_action_error(response).await);
    }
    Ok(())
}

/// Discovers the OAuth method registered for an MCP server's `integrationID` and starts an
/// OpenCode V2 integration OAuth attempt.
pub async fn start_mcp_oauth(
    backend: &Backend,
    directory: &str,
    integration_id: &str,
    cancelled: &crate::Receiver<()>,
) -> Option<std::result::Result<OAuthAttempt, AuthError>> {
    if !valid_id(&backend.workspace)
        || !crate::absolute_server_path(directory)
        || !valid_integration_id(integration_id)
    {
        return Some(Err(AuthError::Failed));
    }
    let mut url = match reqwest::Url::parse(&format!(
        "{}workspaces/{}/instance/api/integration",
        backend.base, backend.workspace
    )) {
        Ok(url) => url,
        Err(_) => return Some(Err(AuthError::Failed)),
    };
    if url.path_segments_mut().is_err() {
        return Some(Err(AuthError::Failed));
    }
    url.path_segments_mut().unwrap().push(integration_id);
    let request = backend
        .client
        .get(url)
        .query(&[("location[directory]", directory)])
        .timeout(REQUEST_TIMEOUT);
    #[cfg(target_arch = "wasm32")]
    let request = request.fetch_cache_no_store();
    let response = match or(async { Some(request.send().await) }, async {
        let _ = cancelled.recv().await;
        None
    })
    .await?
    {
        Ok(response) => response,
        Err(_) => return Some(Err(AuthError::Failed)),
    };
    let status = response.status();
    if !status.is_success() {
        if matches!(status.as_u16(), 403 | 404 | 405 | 501) {
            return Some(Err(AuthError::Unsupported));
        }
        return Some(Err(AuthError::Failed));
    }
    let value = match read_json_limited(response, MAX_RESPONSE_BYTES).await {
        Ok(value) => value,
        Err(_) => return Some(Err(AuthError::Failed)),
    };
    let dir = value["location"]["directory"]
        .as_str()
        .filter(|p| crate::absolute_server_path(p));
    if !dir.is_some_and(|d| super::location_matches(directory, d)) {
        return Some(Err(AuthError::Failed));
    }
    let Some(method_id) = select_mcp_oauth_method(&value["data"]) else {
        return Some(Err(AuthError::Failed));
    };
    let attempt = match provider_auth::oauth_connect(
        backend,
        &backend.workspace,
        directory,
        integration_id,
        &method_id,
        None,
        cancelled,
    )
    .await?
    {
        Ok(attempt) => attempt,
        Err(err) => return Some(Err(err)),
    };
    if attempt.mode != OAuthMode::Auto || !provider_auth::is_http_url(&attempt.url) {
        provider_auth::oauth_cancel(
            backend,
            &backend.workspace,
            directory,
            integration_id,
            &attempt.attempt_id,
        )
        .await;
        return Some(Err(AuthError::Failed));
    }
    Some(Ok(attempt))
}

fn select_mcp_oauth_method(integration: &Value) -> Option<String> {
    let methods = integration["methods"].as_array()?;
    methods.iter().find_map(|method| {
        if method["type"].as_str() != Some("oauth") {
            return None;
        }
        if method["form"]
            .as_array()
            .is_some_and(|fields| !fields.is_empty())
        {
            return None;
        }
        method["id"]
            .as_str()
            .filter(|id| !id.is_empty() && !id.chars().any(char::is_control))
            .map(str::to_owned)
    })
}

fn valid_integration_id(value: &str) -> bool {
    !value.is_empty()
        && value != "."
        && value != ".."
        && value.len() <= 256
        && !value.contains(['/', '\\', '\0', '?', '#'])
        && !value.chars().any(char::is_control)
}

pub(crate) fn valid_server_name(name: &str) -> bool {
    !name.is_empty()
        && crate::within_utf16_units(name, 256)
        && !name.contains('\\')
        && !name.chars().any(char::is_control)
        && !name
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
}

pub(crate) fn parse_mcp_snapshot(value: &Value, requested: Option<&str>) -> Result<McpSnapshot> {
    let dir = value["location"]["directory"]
        .as_str()
        .filter(|p| crate::absolute_server_path(p))
        .ok_or("Invalid MCP Location")?;
    if let Some(req) = requested
        && !super::location_matches(req, dir)
    {
        return Err("MCP Location mismatch".into());
    }
    let Some(items) = value["data"].as_array() else {
        return Err("Invalid MCP server list".into());
    };
    if items.len() > MAX_ITEMS {
        return Err("Too many MCP servers".into());
    }
    let mut servers = Vec::with_capacity(items.len());
    for item in items {
        let name = item["name"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or("Missing MCP server name")?;
        let status_error = || {
            item["status"]["error"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        };
        let status = match item["status"]["status"].as_str() {
            Some("connected") => McpState::Running,
            Some("pending") => McpState::Pending,
            Some("disabled") => McpState::Stopped,
            Some("needs_auth") => McpState::NeedsAuth(status_error()),
            Some("needs_client_registration") => McpState::NeedsClientRegistration(status_error()),
            Some("failed") => McpState::Error(status_error()),
            Some(_) => McpState::Stopped,
            None => return Err("Missing MCP server status".into()),
        };
        let title = item["title"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let integration_id = item["integrationID"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        servers.push(McpServer {
            name: name.to_owned(),
            title,
            integration_id,
            status,
        });
    }
    Ok(McpSnapshot {
        directory: dir.to_owned(),
        servers,
    })
}
