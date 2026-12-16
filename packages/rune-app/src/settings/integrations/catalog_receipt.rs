//! Adapts the catalog write receipt to the Plugins source tracker, which needs the server's exact spec.
use crate::backend::Backend;
use codenomad_client::{
    absolute_server_path,
    history::valid_id,
    settings::integrations::{IntegrationError as Error, IntegrationScope, valid_integration_id},
};
use serde_json::{Value, json};

pub(super) async fn install(
    backend: &Backend,
    workspace: &str,
    directory: &str,
    id: &str,
    scope: IntegrationScope,
) -> Result<String, Error> {
    if !valid_id(workspace)
        || !valid_integration_id(id)
        || !absolute_server_path(directory)
        || directory.len() > 32768
        || directory.trim() != directory
        || directory.chars().any(char::is_control)
    {
        return Err(Error::Failed);
    }
    let url = format!(
        "{}api/workspaces/{workspace}/integrations/{id}/install",
        backend.base
    );
    let payload = json!({"scope": scope.as_str()});
    let (status, body) = post(backend, &url, directory, &payload).await?;
    if (200..300).contains(&status) {
        let body = body
            .as_ref()
            .and_then(Value::as_object)
            .ok_or(Error::Failed)?;
        return body
            .get("spec")
            .and_then(Value::as_str)
            .filter(|spec| {
                !spec.is_empty()
                    && spec.len() <= 2048
                    && !spec.chars().any(char::is_control)
                    && body.len() == 3
                    && body.get("scope").and_then(Value::as_str) == Some(scope.as_str())
                    && body.get("reloadPending") == Some(&Value::Bool(true))
            })
            .map(str::to_owned)
            .ok_or(Error::Failed);
    }
    if matches!(status, 405 | 501) {
        return Err(Error::RouteUnsupported);
    }
    if let Some(code) = body
        .as_ref()
        .and_then(|value| value["code"].as_str())
        .filter(|code| !code.is_empty() && code.len() <= 32)
    {
        Err(Error::Code(code.to_owned()))
    } else if status == 404
        && body
            .as_ref()
            .and_then(|value| value["error"].as_str())
            .is_none_or(|error| {
                error.eq_ignore_ascii_case("not found") || error.starts_with("Route ")
            })
    {
        Err(Error::RouteUnsupported)
    } else {
        Err(Error::Failed)
    }
}

#[cfg(not(target_arch = "wasm32"))]
async fn post(
    backend: &Backend,
    url: &str,
    directory: &str,
    body: &Value,
) -> Result<(u16, Option<Value>), Error> {
    let response = backend
        .client
        .post(url)
        .query(&[("directory", directory)])
        .header("cache-control", "no-store")
        .json(body)
        .send()
        .await
        .map_err(|_| Error::Failed)?;
    let status = response.status().as_u16();
    Ok((
        status,
        codenomad_client::backend::read_json(response).await.ok(),
    ))
}

#[cfg(target_arch = "wasm32")]
mod web;
#[cfg(target_arch = "wasm32")]
use web::post;
