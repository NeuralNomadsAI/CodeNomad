use crate::history::Result;
use futures_lite::StreamExt;
use reqwest::Response;
use serde_json::Value;

#[derive(Debug)]
pub(crate) struct OversizedResponse;

impl std::fmt::Display for OversizedResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("oversized response")
    }
}

impl std::error::Error for OversizedResponse {}

pub async fn read_json(response: Response) -> Result<Value> {
    read_json_limited(response, 2 * 1024 * 1024).await
}

pub(crate) async fn read_json_limited(response: Response, limit: usize) -> Result<Value> {
    read_json_typed_limited(response, limit).await
}

pub(crate) async fn read_bytes_limited(response: Response, limit: usize) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut chunks = response.bytes_stream();
    while let Some(chunk) = chunks.next().await {
        let chunk = chunk?;
        if chunk.len() > limit.saturating_sub(bytes.len()) {
            return Err(OversizedResponse.into());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

pub(crate) async fn read_json_typed_limited<T: serde::de::DeserializeOwned>(
    response: Response,
    limit: usize,
) -> Result<T> {
    let bytes = read_bytes_limited(response, limit).await?;
    Ok(serde_json::from_slice(&bytes)?)
}

pub(crate) async fn read_error_text(response: Response) -> Result<String> {
    let bytes = read_bytes_limited(response, 8 * 1024)
        .await
        .map_err(|err| {
            if err.is::<OversizedResponse>() {
                "Response body too large".into()
            } else {
                err
            }
        })?;
    String::from_utf8(bytes).map_err(|_| "Invalid UTF-8 response".into())
}

/// Only an absent endpoint permits a fallback. A missing workspace stays an error.
pub(crate) async fn optional_route(
    response: Response,
    missing: fn(&str) -> bool,
) -> Result<Option<Response>> {
    match response.status() {
        reqwest::StatusCode::NOT_IMPLEMENTED => Ok(None),
        reqwest::StatusCode::NOT_FOUND => {
            let text = read_error_text(response).await?;
            if missing(&text) {
                return Ok(None);
            }
            if let Ok(value) = serde_json::from_str::<Value>(&text)
                && let Some(message) = value["error"]
                    .as_str()
                    .or_else(|| value["message"].as_str())
                    .filter(|msg| !msg.is_empty())
            {
                return Err(message.into());
            }
            Err("Resource not found".into())
        }
        _ => Ok(Some(response.error_for_status()?)),
    }
}

pub(crate) fn route_not_found(text: &str, single_keys: &[&str]) -> bool {
    let trimmed = text.trim();
    if trimmed.eq_ignore_ascii_case("404 not found") {
        return true;
    }
    let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
        return false;
    };
    let not_found = |key: &str| {
        value[key]
            .as_str()
            .is_some_and(|s| s.eq_ignore_ascii_case("Not Found"))
    };
    if value.as_object().is_some_and(|obj| obj.len() == 1) {
        return single_keys.iter().any(|key| not_found(key));
    }
    value["statusCode"].as_u64() == Some(404)
        && not_found("error")
        && value["message"]
            .as_str()
            .is_some_and(|msg| msg.starts_with("Route "))
}
