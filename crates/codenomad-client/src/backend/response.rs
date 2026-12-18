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
