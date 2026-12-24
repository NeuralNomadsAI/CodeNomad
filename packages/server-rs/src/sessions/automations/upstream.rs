//! Bounded HTTP requests to OpenCode's `/api/experimental/automation` endpoints and response helpers.

use axum::{
    http::{Method, StatusCode as Status, header::CACHE_CONTROL},
    response::Response,
};
use serde_json::Value;
use tokio::time::{Instant, timeout_at};

use crate::{App, opencode::Endpoint};

const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;

pub(super) fn no_store(mut response: Response) -> Response {
    response.headers_mut().insert(CACHE_CONTROL, "no-store".parse().unwrap());
    response
}

async fn read_bounded(mut response: reqwest::Response, limit: usize) -> Result<Vec<u8>, ()> {
    if response.content_length().is_some_and(|len| len > limit as u64) {
        return Err(());
    }
    let mut out = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| ())? {
        if out.len().saturating_add(chunk.len()) > limit {
            return Err(());
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

pub(super) async fn automation_request(
    app: &App,
    endpoint: &Endpoint,
    method: Method,
    path: &str,
    directory: &str,
    query: &[(&str, &str)],
    deadline: Instant,
) -> Result<(Status, Option<Value>), ()> {
    send(request(app, endpoint, method, path, directory, query)?, deadline).await
}

pub(super) fn request(
    app: &App,
    endpoint: &Endpoint,
    method: Method,
    path: &str,
    directory: &str,
    query: &[(&str, &str)],
) -> Result<reqwest::RequestBuilder, ()> {
    let mut url = endpoint.url.join(path).map_err(|_| ())?;
    {
        let mut pairs = url.query_pairs_mut();
        pairs.append_pair("directory", directory);
        for (k, v) in query {
            pairs.append_pair(k, v);
        }
    }
    let encoded_dir = percent_encoding::utf8_percent_encode(directory, percent_encoding::NON_ALPHANUMERIC).to_string();
    Ok(app
        .native
        .client
        .request(method, url)
        .basic_auth("opencode", Some(&endpoint.password))
        .header("x-opencode-directory", encoded_dir))
}

pub(super) async fn send(req: reqwest::RequestBuilder, deadline: Instant) -> Result<(Status, Option<Value>), ()> {
    let response = timeout_at(deadline, req.send()).await.map_err(|_| ())?.map_err(|_| ())?;
    let status = response.status();
    let bytes =
        timeout_at(deadline, read_bounded(response, MAX_RESPONSE_BYTES)).await.map_err(|_| ())?.map_err(|_| ())?;
    let parsed = if bytes.is_empty() { None } else { serde_json::from_slice::<Value>(&bytes).ok() };
    Ok((status, parsed))
}

pub(super) fn upstream_error_message(body: Option<&Value>) -> Option<String> {
    let body = body?;
    body["message"]
        .as_str()
        .or_else(|| body["error"].as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}
