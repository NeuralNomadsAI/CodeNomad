use std::sync::Arc;

use axum::http::StatusCode as Status;
use serde_json::Value;

use super::super::{Endpoint, plans};
use super::{
    AdapterSpec,
    credentials::{SelectionCredential, build_credential},
};
use crate::{App, shared::now_ms};

async fn native_get(app: &App, endpoint: &Endpoint, url: reqwest::Url) -> Result<Value, ()> {
    let response = app
        .native
        .client_for(endpoint)
        .get(url)
        .basic_auth("opencode", Some(&endpoint.password))
        .send()
        .await
        .map_err(|_| ())?;
    if response.status() != Status::OK {
        return Err(());
    }
    crate::opencode_wire::read_json(response, 8 * 1024 * 1024).await.map_err(|_| ())
}

pub(in crate::provider_usage) async fn native_session(
    app: &App,
    endpoint: &Arc<Endpoint>,
    session_id: &str,
) -> Result<Value, ()> {
    if matches!(session_id, "" | "." | "..") {
        return Err(());
    }
    let url = endpoint.url.join(&format!("/api/session/{}", plans::encode(session_id))).map_err(|_| ())?;
    let payload = native_get(app, endpoint, url).await?;
    if !app.native.current(endpoint) || payload["data"]["id"] != session_id {
        return Err(());
    }
    Ok(payload["data"].clone())
}

/// The `data` rows of a list under a conversation, such as its messages or its inbox.
pub(in crate::provider_usage) async fn native_session_list(
    app: &App,
    endpoint: &Arc<Endpoint>,
    session_id: &str,
    route: &str,
) -> Result<Vec<Value>, ()> {
    let url = endpoint.url.join(&format!("/api/session/{}/{route}", plans::encode(session_id))).map_err(|_| ())?;
    let mut payload = native_get(app, endpoint, url).await?;
    match payload["data"].take() {
        Value::Array(rows) => Ok(rows),
        _ => Err(()),
    }
}

pub(in crate::provider_usage) async fn native_provider(
    app: &App,
    endpoint: &Arc<Endpoint>,
    provider_id: &str,
    directory: &str,
) -> Result<Value, ()> {
    if matches!(provider_id, "" | "." | "..") {
        return Err(());
    }
    let mut url = endpoint.url.join(&format!("/api/provider/{}", plans::encode(provider_id))).map_err(|_| ())?;
    url.query_pairs_mut().append_pair("location[directory]", directory);
    let payload = native_get(app, endpoint, url).await?;
    if !app.native.current(endpoint)
        || payload["location"]["directory"] != directory
        || payload["location"].get("workspaceID").is_some()
        || payload["data"]["id"] != provider_id
    {
        return Err(());
    }
    Ok(payload["data"].clone())
}

pub(in crate::provider_usage) async fn native_integration(
    app: &App,
    endpoint: &Arc<Endpoint>,
    integration_id: &str,
    directory: &str,
) -> Result<Value, ()> {
    if matches!(integration_id, "" | "." | "..") {
        return Err(());
    }
    let mut url = endpoint.url.join(&format!("/api/integration/{}", plans::encode(integration_id))).map_err(|_| ())?;
    url.query_pairs_mut().append_pair("location[directory]", directory);
    let payload = native_get(app, endpoint, url).await?;
    if !app.native.current(endpoint)
        || payload["location"]["directory"] != directory
        || payload["location"].get("workspaceID").is_some()
        || payload["data"]["id"] != integration_id
    {
        return Err(());
    }
    Ok(payload["data"].clone())
}

pub(in crate::provider_usage) async fn native_credentials(
    app: &App,
    endpoint: &Arc<Endpoint>,
) -> Result<Vec<Value>, ()> {
    let url = endpoint.url.join("/api/credential").map_err(|_| ())?;
    let payload = native_get(app, endpoint, url).await?;
    if !app.native.current(endpoint) {
        return Err(());
    }
    payload["data"].as_array().cloned().ok_or(())
}

pub(super) async fn active_credential(
    app: &App,
    endpoint: &Arc<Endpoint>,
    spec: &AdapterSpec,
    credential_id: &str,
) -> Option<SelectionCredential> {
    let entries = native_credentials(app, endpoint).await.ok()?;
    let entry = entries
        .iter()
        .find(|e| e["integrationID"] == spec.integration_id && e["id"] == credential_id && e["active"] == true)?;
    build_credential(spec, entry, now_ms())
}

pub(super) async fn active_identity(
    app: &App,
    endpoint: &Arc<Endpoint>,
    spec: &AdapterSpec,
    credential_id: &str,
) -> Option<String> {
    active_credential(app, endpoint, spec, credential_id).await.map(|c| c.identity)
}
