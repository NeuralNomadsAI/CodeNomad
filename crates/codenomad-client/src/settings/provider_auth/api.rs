//! HTTP endpoints for provider authentication catalog, OAuth/command/key flows, and credentials.
use super::{
    AccountSelection, AttemptPoll, AuthError, CatalogSnapshot, Connection, ListedProvider,
    MAX_ERROR_LEN, MAX_LABEL, OAuthAttempt, OAuthMode,
    parse::{clean_token, parse_account_selection, parse_catalog, sanitize_str, sanitize_text},
    valid_segment,
};
use crate::{
    backend::{Backend, read_json},
    history::valid_id,
};
use serde_json::{Map, Value, json};

pub async fn load_catalog(
    backend: &Backend,
    workspace: &str,
    session: Option<&str>,
) -> std::result::Result<CatalogSnapshot, AuthError> {
    if !valid_id(workspace) || session.is_some_and(|id| !valid_id(id)) {
        return Err(AuthError::Failed);
    }
    let base = format!("{}workspaces/{workspace}/instance/api", backend.base);
    let location = if let Some(session) = session {
        Some(
            super::super::session_directory(backend, workspace, session)
                .await
                .map_err(|_| AuthError::Failed)?,
        )
    } else {
        None
    };
    let directory = location.as_deref();
    let base = base.as_str();
    let load = |kind| async move {
        let mut request = backend.client.get(format!("{base}/{kind}"));
        if let Some(directory) = directory {
            request = request.query(&[("location[directory]", directory)]);
        }
        let response = request.send().await.map_err(|_| AuthError::Failed)?;
        let status = response.status();
        if status.is_success() {
            return read_json(response).await.map_err(|_| AuthError::Failed);
        }
        if status.as_u16() == 403 {
            return Err(AuthError::Unsupported);
        }
        Err(classify_error(status, response).await)
    };
    use futures_lite::future::zip;
    let ((integrations, providers), (models, search)) = zip(
        zip(load("integration"), load("provider")),
        zip(load("model"), load("websearch/provider")),
    )
    .await;
    let (integrations, providers, models, search) = (integrations?, providers?, models?, search?);
    let received = integrations["location"]["directory"]
        .as_str()
        .filter(|path| crate::absolute_server_path(path))
        .ok_or(AuthError::Failed)?
        .to_owned();
    if [&providers, &models, &search]
        .iter()
        .any(|response| response["location"]["directory"] != received)
        || directory.is_some_and(|requested| !crate::same_server_path(requested, &received))
    {
        return Err(AuthError::Failed);
    }
    let mut listed = parse_catalog(
        &integrations["data"],
        &providers["data"],
        &models["data"],
        &search["data"],
    )
    .map_err(|_| AuthError::Failed)?;
    let needs_selection = |row: &ListedProvider| {
        let mut credentials = 0usize;
        let mut has_default = false;
        for conn in &row.connections {
            if let Connection::Credential { id, label, .. } = conn
                && !id.is_empty()
            {
                credentials += 1;
                if label == "default" {
                    has_default = true;
                }
            }
        }
        has_default || credentials > 1
    };
    let pending: Vec<(usize, String)> = listed
        .iter()
        .enumerate()
        .filter(|(_, row)| needs_selection(row))
        .map(|(idx, row)| (idx, row.id.clone()))
        .collect();
    if !pending.is_empty() && super::super::providers::accounts_available(backend).await {
        let dir = received.as_str();
        let selections = super::super::providers::run_bounded(
            pending.into_iter().map(|(idx, integration)| async move {
                let selection =
                    fetch_account_selection(backend, workspace, &integration, dir).await;
                (idx, selection)
            }),
            super::super::providers::ACCOUNT_LOOKUP_CONCURRENCY,
        )
        .await;
        for (idx, selection) in selections {
            if let Some(selection) = selection {
                listed[idx].account_selection = selection;
            }
        }
    }
    Ok(CatalogSnapshot {
        directory: received,
        providers: listed,
    })
}

pub async fn connect_key(
    backend: &Backend,
    workspace: &str,
    directory: &str,
    integration_id: &str,
    key: &str,
    answer: Option<Value>,
) -> std::result::Result<(), AuthError> {
    let url = instance_url(
        backend,
        workspace,
        &["integration", integration_id, "connect", "key"],
    )?;
    let mut body = Map::new();
    body.insert("key".into(), Value::String(key.to_owned()));
    if let Some(answer) = answer {
        body.insert("answer".into(), answer);
    }
    let response = backend
        .client
        .post(url)
        .query(&[("location[directory]", directory)])
        .json(&Value::Object(body))
        .send()
        .await
        .map_err(|_| AuthError::Failed)?;
    check_empty_response(response).await
}

pub async fn connect_external(
    backend: &Backend,
    workspace: &str,
    directory: &str,
    integration_id: &str,
    method_id: &str,
    answer: Option<Value>,
) -> std::result::Result<(), AuthError> {
    let url = instance_url(
        backend,
        workspace,
        &["integration", integration_id, "connect", "external"],
    )?;
    let mut body = Map::new();
    body.insert("methodID".into(), Value::String(method_id.to_owned()));
    if let Some(answer) = answer {
        body.insert("answer".into(), answer);
    }
    let response = backend
        .client
        .post(url)
        .query(&[("location[directory]", directory)])
        .json(&Value::Object(body))
        .send()
        .await
        .map_err(|_| AuthError::Failed)?;
    check_empty_response(response).await
}

async fn cancel_on_close<T>(
    cancelled: &crate::Receiver<()>,
    task: impl std::future::Future<Output = T>,
) -> Option<T> {
    use std::future::Future;
    let mut task = std::pin::pin!(task);
    let mut rx = std::pin::pin!(cancelled.recv());
    std::future::poll_fn(|cx| {
        if rx.as_mut().poll(cx).is_ready() {
            return std::task::Poll::Ready(None);
        }
        task.as_mut().poll(cx).map(Some)
    })
    .await
}

pub async fn oauth_connect(
    backend: &Backend,
    workspace: &str,
    directory: &str,
    integration_id: &str,
    method_id: &str,
    answer: Option<Value>,
    cancelled: &crate::Receiver<()>,
) -> Option<std::result::Result<OAuthAttempt, AuthError>> {
    let url = match instance_url(
        backend,
        workspace,
        &["integration", integration_id, "connect", "oauth"],
    ) {
        Ok(url) => url,
        Err(err) => return Some(Err(err)),
    };
    let mut body = Map::new();
    body.insert("methodID".into(), Value::String(method_id.to_owned()));
    if let Some(answer) = answer {
        body.insert("answer".into(), answer);
    }
    let response = match cancel_on_close(
        cancelled,
        backend
            .client
            .post(url)
            .query(&[("location[directory]", directory)])
            .json(&Value::Object(body))
            .send(),
    )
    .await?
    {
        Ok(response) => response,
        Err(_) => return Some(Err(AuthError::Failed)),
    };
    // Once response headers arrive, decode the body and cancel any invalid-mode attemptID
    // outside `cancel_on_close` so closing the dialog cannot abort the cleanup DELETE.
    let value = match check_json_response(response).await {
        Ok(value) => value,
        Err(err) => return Some(Err(err)),
    };
    if let Err(err) = verify_response_location(&value, directory) {
        return Some(Err(err));
    }
    let data = &value["data"];
    let Some(attempt_id) = clean_token(&data["attemptID"]) else {
        return Some(Err(AuthError::Failed));
    };
    let auth_url = data["url"].as_str().unwrap_or_default().trim().to_owned();
    let instructions = sanitize_text(&data["instructions"]).unwrap_or_default();
    let mode = match data["mode"].as_str() {
        Some("code") => OAuthMode::Code,
        Some("auto") => OAuthMode::Auto,
        _ => {
            oauth_cancel(backend, workspace, directory, integration_id, &attempt_id).await;
            return Some(Err(AuthError::Failed));
        }
    };
    Some(Ok(OAuthAttempt {
        attempt_id,
        url: auth_url,
        instructions,
        mode,
    }))
}

pub async fn oauth_status(
    backend: &Backend,
    workspace: &str,
    directory: &str,
    integration_id: &str,
    attempt_id: &str,
) -> std::result::Result<AttemptPoll, AuthError> {
    let url = instance_url(
        backend,
        workspace,
        &[
            "integration",
            integration_id,
            "connect",
            "oauth",
            attempt_id,
        ],
    )?;
    let response = backend
        .client
        .get(url)
        .query(&[("location[directory]", directory)])
        .send()
        .await
        .map_err(|_| AuthError::Failed)?;
    let value = check_json_response(response).await?;
    verify_response_location(&value, directory)?;
    parse_attempt_poll(&value["data"])
}

pub async fn oauth_complete(
    backend: &Backend,
    workspace: &str,
    directory: &str,
    integration_id: &str,
    attempt_id: &str,
    code: &str,
) -> std::result::Result<(), AuthError> {
    let url = instance_url(
        backend,
        workspace,
        &[
            "integration",
            integration_id,
            "connect",
            "oauth",
            attempt_id,
            "complete",
        ],
    )?;
    let response = backend
        .client
        .post(url)
        .query(&[("location[directory]", directory)])
        .json(&json!({ "code": code }))
        .send()
        .await
        .map_err(|_| AuthError::Failed)?;
    check_empty_response(response).await
}

pub async fn oauth_cancel(
    backend: &Backend,
    workspace: &str,
    directory: &str,
    integration_id: &str,
    attempt_id: &str,
) {
    let Ok(url) = instance_url(
        backend,
        workspace,
        &[
            "integration",
            integration_id,
            "connect",
            "oauth",
            attempt_id,
        ],
    ) else {
        return;
    };
    let _ = backend
        .client
        .delete(url)
        .query(&[("location[directory]", directory)])
        .send()
        .await;
}

pub async fn command_connect(
    backend: &Backend,
    workspace: &str,
    directory: &str,
    integration_id: &str,
    method_id: &str,
    cancelled: &crate::Receiver<()>,
) -> Option<std::result::Result<String, AuthError>> {
    let url = match instance_url(
        backend,
        workspace,
        &["integration", integration_id, "connect", "command"],
    ) {
        Ok(url) => url,
        Err(err) => return Some(Err(err)),
    };
    let response = match cancel_on_close(
        cancelled,
        backend
            .client
            .post(url)
            .query(&[("location[directory]", directory)])
            .json(&json!({ "methodID": method_id }))
            .send(),
    )
    .await?
    {
        Ok(response) => response,
        Err(_) => return Some(Err(AuthError::Failed)),
    };
    let value = match check_json_response(response).await {
        Ok(value) => value,
        Err(err) => return Some(Err(err)),
    };
    if let Err(err) = verify_response_location(&value, directory) {
        return Some(Err(err));
    }
    Some(clean_token(&value["data"]["attemptID"]).ok_or(AuthError::Failed))
}

pub async fn command_status(
    backend: &Backend,
    workspace: &str,
    directory: &str,
    integration_id: &str,
    attempt_id: &str,
) -> std::result::Result<AttemptPoll, AuthError> {
    let url = instance_url(
        backend,
        workspace,
        &[
            "integration",
            integration_id,
            "connect",
            "command",
            attempt_id,
        ],
    )?;
    let response = backend
        .client
        .get(url)
        .query(&[("location[directory]", directory)])
        .send()
        .await
        .map_err(|_| AuthError::Failed)?;
    let value = check_json_response(response).await?;
    verify_response_location(&value, directory)?;
    parse_attempt_poll(&value["data"])
}

pub async fn command_cancel(
    backend: &Backend,
    workspace: &str,
    directory: &str,
    integration_id: &str,
    attempt_id: &str,
) {
    let Ok(url) = instance_url(
        backend,
        workspace,
        &[
            "integration",
            integration_id,
            "connect",
            "command",
            attempt_id,
        ],
    ) else {
        return;
    };
    let _ = backend
        .client
        .delete(url)
        .query(&[("location[directory]", directory)])
        .send()
        .await;
}

const LOCATION_CONTEXT_HEADER: &str = "x-codenomad-location";

fn encode_location_header(directory: &str) -> String {
    let raw = json!({ "directory": directory }).to_string();
    let mut out = String::with_capacity(raw.len() * 2);
    for byte in raw.bytes() {
        let unreserved = byte.is_ascii_alphanumeric()
            || matches!(
                byte,
                b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')'
            );
        if unreserved {
            out.push(byte as char);
        } else {
            use std::fmt::Write;
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

pub(super) fn verify_response_location(
    value: &Value,
    expected_directory: &str,
) -> std::result::Result<(), AuthError> {
    let Some(loc) = value.get("location") else {
        return Err(AuthError::Failed);
    };
    let Some(dir) = loc["directory"]
        .as_str()
        .filter(|path| crate::absolute_server_path(path))
    else {
        return Err(AuthError::Failed);
    };
    if !crate::same_server_path(dir, expected_directory) {
        return Err(AuthError::Failed);
    }
    Ok(())
}

pub async fn activate_credential(
    backend: &Backend,
    workspace: &str,
    directory: &str,
    credential_id: &str,
) -> std::result::Result<(), AuthError> {
    let url = instance_url(
        backend,
        workspace,
        &["credential", credential_id, "activate"],
    )?;
    let response = backend
        .client
        .post(url)
        .header(LOCATION_CONTEXT_HEADER, encode_location_header(directory))
        .send()
        .await
        .map_err(|_| AuthError::Failed)?;
    check_empty_response(response).await
}

pub fn credential_label(label: &str) -> Option<&str> {
    let trimmed = label.trim();
    (!trimmed.is_empty()
        && trimmed.encode_utf16().take(MAX_LABEL + 1).count() <= MAX_LABEL
        && !trimmed.contains(char::is_control))
    .then_some(trimmed)
}

pub async fn rename_credential(
    backend: &Backend,
    workspace: &str,
    directory: &str,
    credential_id: &str,
    label: &str,
) -> std::result::Result<(), AuthError> {
    let trimmed = credential_label(label).ok_or(AuthError::Failed)?;
    let url = instance_url(backend, workspace, &["credential", credential_id])?;
    let response = backend
        .client
        .patch(url)
        .header(LOCATION_CONTEXT_HEADER, encode_location_header(directory))
        .json(&json!({ "label": trimmed }))
        .send()
        .await
        .map_err(|_| AuthError::Failed)?;
    check_empty_response(response).await
}

pub async fn remove_credential(
    backend: &Backend,
    workspace: &str,
    directory: &str,
    credential_id: &str,
) -> std::result::Result<(), AuthError> {
    let url = instance_url(backend, workspace, &["credential", credential_id])?;
    let response = backend
        .client
        .delete(url)
        .header(LOCATION_CONTEXT_HEADER, encode_location_header(directory))
        .send()
        .await
        .map_err(|_| AuthError::Failed)?;
    check_empty_response(response).await
}

pub async fn set_account_auto_select(
    backend: &Backend,
    workspace: &str,
    directory: &str,
    integration_id: &str,
    enabled: bool,
) -> std::result::Result<AccountSelection, AuthError> {
    if !valid_id(workspace) || !valid_segment(integration_id) {
        return Err(AuthError::Failed);
    }
    let mut url = reqwest::Url::parse(&format!(
        "{}api/workspaces/{workspace}/provider-accounts",
        backend.base
    ))
    .map_err(|_| AuthError::Failed)?;
    url.path_segments_mut()
        .map_err(|_| AuthError::Failed)?
        .push(integration_id);
    let response = backend
        .client
        .put(url)
        .json(&json!({ "directory": directory, "enabled": enabled }))
        .send()
        .await
        .map_err(|_| AuthError::Failed)?;
    let value = check_json_response(response).await?;
    parse_account_selection(&value).ok_or(AuthError::Failed)
}

fn instance_url(
    backend: &Backend,
    workspace: &str,
    segments: &[&str],
) -> std::result::Result<reqwest::Url, AuthError> {
    if !valid_id(workspace) || segments.iter().any(|s| !valid_segment(s)) {
        return Err(AuthError::Failed);
    }
    let mut url = reqwest::Url::parse(&format!(
        "{}workspaces/{workspace}/instance/api",
        backend.base
    ))
    .map_err(|_| AuthError::Failed)?;
    {
        let mut path = url.path_segments_mut().map_err(|_| AuthError::Failed)?;
        for seg in segments {
            path.push(seg);
        }
    }
    Ok(url)
}

async fn check_empty_response(response: reqwest::Response) -> std::result::Result<(), AuthError> {
    let status = response.status();
    if matches!(status.as_u16(), 200 | 204) {
        return Ok(());
    }
    Err(classify_error(status, response).await)
}

async fn check_json_response(response: reqwest::Response) -> std::result::Result<Value, AuthError> {
    let status = response.status();
    if status.is_success() {
        return read_json(response).await.map_err(|_| AuthError::Failed);
    }
    Err(classify_error(status, response).await)
}

pub(super) fn classify_error_body(status: u16, body: Option<&Value>) -> AuthError {
    if matches!(status, 405 | 501) {
        return AuthError::Unsupported;
    }
    if let Some(body) = body {
        let is_server_rs_route_404 = status == 404
            && body.as_object().is_some_and(|obj| {
                obj.len() == 1
                    && obj
                        .get("error")
                        .and_then(Value::as_str)
                        .is_some_and(|s| s.eq_ignore_ascii_case("not found"))
            });
        if is_server_rs_route_404 {
            return AuthError::Unsupported;
        }
        let message = body["data"]["message"]
            .as_str()
            .or_else(|| body["error"]["data"]["message"].as_str())
            .or_else(|| body["error"]["message"].as_str())
            .or_else(|| body["message"].as_str())
            .or_else(|| body["error"].as_str());
        if let Some(msg) = message.and_then(|s| sanitize_str(s, MAX_ERROR_LEN)) {
            if status == 404 && msg.starts_with("Route ") && msg.ends_with(" not found") {
                return AuthError::Unsupported;
            }
            return AuthError::Message(msg);
        }
    }
    if status == 404 {
        return AuthError::Unsupported;
    }
    AuthError::Failed
}

async fn classify_error(status: reqwest::StatusCode, response: reqwest::Response) -> AuthError {
    let code = status.as_u16();
    if matches!(code, 405 | 501) {
        return AuthError::Unsupported;
    }
    let body = read_json(response).await.ok();
    classify_error_body(code, body.as_ref())
}

fn parse_attempt_poll(data: &Value) -> std::result::Result<AttemptPoll, AuthError> {
    match data["status"].as_str() {
        Some("pending") => Ok(AttemptPoll::Pending(sanitize_text(&data["message"]))),
        Some("complete") => Ok(AttemptPoll::Complete),
        Some("failed") => Ok(AttemptPoll::Failed(sanitize_text(&data["message"]))),
        Some("expired") => Ok(AttemptPoll::Expired),
        _ => Err(AuthError::Failed),
    }
}

async fn fetch_account_selection(
    backend: &Backend,
    workspace: &str,
    integration: &str,
    directory: &str,
) -> Option<AccountSelection> {
    if !valid_segment(integration) {
        return None;
    }
    let mut url = reqwest::Url::parse(&format!(
        "{}api/workspaces/{workspace}/provider-accounts",
        backend.base
    ))
    .ok()?;
    url.path_segments_mut().ok()?.push(integration);
    let response = backend
        .client
        .get(url)
        .query(&[("directory", directory)])
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?;
    let snapshot = read_json(response).await.ok()?;
    parse_account_selection(&snapshot)
}
