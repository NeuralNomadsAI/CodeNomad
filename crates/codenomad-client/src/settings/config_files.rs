use crate::{
    backend::{Backend, read_json_limited},
    history::Result,
};
use serde::Deserialize;

pub const MAX_CONTENT: usize = 1024 * 1024;

#[derive(Deserialize)]
pub struct File {
    pub id: String,
    pub label: String,
    pub path: String,
    pub language: String,
    #[serde(default)]
    pub exists: Option<bool>,
}

#[derive(Deserialize, Debug, PartialEq, Eq)]
pub struct Content {
    id: String,
    pub contents: String,
    pub exists: bool,
    pub version: Option<String>,
    pub path: Option<String>,
    #[serde(rename = "contentHash")]
    content_hash: Option<String>,
}

impl Content {
    pub fn has_exact_contents(&self, submitted: &[u8]) -> bool {
        self.exists
            && self
                .content_hash
                .as_deref()
                .is_some_and(|hash| hash == crate::speech::sha256_bytes_hex(submitted))
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn url(backend: &Backend, id: &str) -> Result<String> {
    if !valid_id(id) {
        return Err("Invalid configuration file identity".into());
    }
    Ok(format!("{}api/config-files/{id}/content", backend.base))
}

pub async fn list(backend: &Backend) -> Result<Vec<File>> {
    let request = backend
        .client
        .get(format!("{}api/config-files", backend.base));
    #[cfg(target_arch = "wasm32")]
    let request = request.fetch_cache_no_store();
    let response = request.send().await?.error_for_status()?;
    let files: Vec<File> = serde_json::from_value(read_json_limited(response, 64 * 1024).await?)?;
    let mut ids = std::collections::HashSet::new();
    if files.len() > 64
        || files.iter().any(|f| {
            !valid_id(&f.id)
                || !ids.insert(&f.id)
                || [&f.label, &f.path, &f.language]
                    .into_iter()
                    .any(|s| s.is_empty() || s.len() > 4096 || s.contains(char::is_control))
        })
    {
        return Err("Invalid configuration file list".into());
    }
    Ok(files)
}

pub async fn read(backend: &Backend, id: &str) -> Result<Content> {
    let request = backend.client.get(url(backend, id)?);
    #[cfg(target_arch = "wasm32")]
    let request = request.fetch_cache_no_store();
    let response = request.send().await?.error_for_status()?;
    // JSON control-character escaping can expand each byte up to six times.
    let data = read_json_limited(response, MAX_CONTENT * 6 + 16 * 1024).await?;
    let content: Content = serde_json::from_value(data)?;
    if content.id != id
        || content.contents.len() > MAX_CONTENT
        || !content.exists && !content.contents.is_empty()
        || content.path.as_deref().is_some_and(|path| {
            path.is_empty() || path.len() > 4096 || path.contains(char::is_control)
        })
        || content
            .version
            .as_deref()
            .is_some_and(|version| !valid_version(version))
        || content
            .content_hash
            .as_deref()
            .is_some_and(|hash| !valid_version(hash))
    {
        return Err("Invalid configuration file content".into());
    }
    Ok(content)
}

pub fn is_definitive_refusal(err: &(dyn std::error::Error + 'static)) -> bool {
    err.downcast_ref::<reqwest::Error>()
        .and_then(reqwest::Error::status)
        .is_some_and(|s| s.is_client_error() && s != reqwest::StatusCode::REQUEST_TIMEOUT)
}

fn valid_version(version: &str) -> bool {
    version.len() == 64 && version.bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub fn is_conflict(err: &(dyn std::error::Error + 'static)) -> bool {
    err.downcast_ref::<reqwest::Error>()
        .and_then(reqwest::Error::status)
        == Some(reqwest::StatusCode::CONFLICT)
}

#[derive(Debug)]
pub struct PartialWrite;

impl std::fmt::Display for PartialWrite {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str("Save failed. The configuration file may be partially written.")
    }
}

impl std::error::Error for PartialWrite {}

pub async fn save(
    backend: &Backend,
    id: &str,
    contents: &str,
    expected_version: Option<&str>,
) -> Result<Option<String>> {
    if contents.len() > MAX_CONTENT {
        return Err("Configuration file is too large".into());
    }
    let mut body = serde_json::json!({ "contents": contents });
    if let Some(version) = expected_version {
        body["expectedVersion"] = version.into();
    }
    let response = backend
        .client
        .put(url(backend, id)?)
        .json(&body)
        .send()
        .await?;
    if let Err(err) = response.error_for_status_ref() {
        if response.status().is_server_error()
            && read_json_limited(response, 4096)
                .await
                .ok()
                .is_some_and(|body| body["code"] == "config_file_partial_write")
        {
            return Err(PartialWrite.into());
        }
        return Err(err.into());
    }
    if response.status() != reqwest::StatusCode::NO_CONTENT {
        return Err("Unconfirmed configuration file save".into());
    }
    let version = response
        .headers()
        .get(reqwest::header::ETAG)
        .and_then(|header| header.to_str().ok())
        .and_then(|etag| etag.strip_prefix('"')?.strip_suffix('"'))
        .filter(|version| valid_version(version));
    if version.is_none() && expected_version.is_some() {
        return Err("Unconfirmed configuration file version".into());
    }
    Ok(version.map(str::to_owned))
}

#[test]
fn readback_compares_bytes_before_display_decoding() {
    let bytes = b"broken \xff";
    let displayed = String::from_utf8_lossy(bytes);
    let content: Content = serde_json::from_value(serde_json::json!({
        "id": "config",
        "contents": displayed,
        "exists": true,
        "contentHash": crate::speech::sha256_bytes_hex(bytes),
    }))
    .unwrap();
    assert!(!content.has_exact_contents(displayed.as_bytes()));
    assert!(content.has_exact_contents(bytes));
}
