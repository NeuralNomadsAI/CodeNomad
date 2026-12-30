//! Binary live viewport frame transport and integration-bundled Rune panel discovery/install.
//!
//! Keeps `extensions/scripts.rs` focused on the core package store while enforcing the exact same
//! manifest, module, digest, and explicit-consent guarantees for panels bundled by active OpenCode
//! integrations and zero-base64 local RGBA frames on desktop loopback.

mod discovery;
mod install;
mod viewport;

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::{
    Failure, INVALID, LIMIT, Manifest, UNAVAILABLE, ZIP_LIMIT,
    scripts::{MANIFEST, MODULES, Record, is_module_name, valid_files, valid_manifest},
};

pub(super) use discovery::{discover_integration_panels, follow_integration_panels};
#[cfg(test)]
pub(super) use install::integration_install_with_timeout;
pub(super) use install::{integration_install, integrations_catalog};
pub(super) use viewport::viewport_frame;

/// Validates and hashes an integration-provided `{ manifest, files, description? }` panel bundle.
pub(super) fn parse_panel_bundle(value: &Value) -> Result<(Record, String), Failure> {
    let manifest_val = value.get("manifest").ok_or(MANIFEST)?;
    let mut manifest: Manifest = serde_json::from_value(manifest_val.clone()).map_err(|_| MANIFEST)?;
    manifest.name = manifest.name.trim().into();
    manifest.author = manifest.author.trim().into();
    manifest.license = manifest.license.trim().into();
    if !valid_manifest(&manifest) {
        return Err(MANIFEST);
    }
    let files_obj = value.get("files").and_then(Value::as_object).ok_or(INVALID)?;
    if files_obj.is_empty() || files_obj.len() > MODULES {
        return Err(INVALID);
    }
    let mut files = BTreeMap::new();
    let mut total = 0usize;
    for (name, content) in files_obj {
        if !is_module_name(name) {
            return Err(INVALID);
        }
        let text = content.as_str().ok_or(INVALID)?;
        total = total.saturating_add(text.len());
        if total > ZIP_LIMIT {
            return Err(LIMIT);
        }
        files.insert(name.clone(), text.to_owned());
    }
    if !valid_files(&manifest, &files) {
        return Err(INVALID);
    }
    let description = value
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .chars()
        .take(280)
        .collect::<String>();

    let mut hasher = Sha256::new();
    hasher.update(b"codenomad-panel-bundle-v1\0");
    let manifest_bytes = serde_json::to_vec(&manifest).map_err(|_| MANIFEST)?;
    hasher.update((manifest_bytes.len() as u64).to_le_bytes());
    hasher.update(&manifest_bytes);
    for (name, text) in &files {
        hasher.update((name.len() as u64).to_le_bytes());
        hasher.update(name.as_bytes());
        hasher.update((text.len() as u64).to_le_bytes());
        hasher.update(text.as_bytes());
    }
    let digest_hex = format!("{:x}", hasher.finalize());

    Ok((
        Record { manifest, files, digest: digest_hex, enabled: false, preferences: json!({}), plugin_id: None },
        description,
    ))
}

/// Whether a third-party plugin is forbidden from claiming a reserved `neuralnomads.*` manifest ID.
fn bundle_allowed_for_plugin(rpc_id: &str, manifest_id: &str) -> bool {
    rpc_id.starts_with("neuralnomads.") || !manifest_id.starts_with("neuralnomads.")
}

async fn read_bounded(mut resp: reqwest::Response, limit: usize) -> Result<Vec<u8>, Failure> {
    let mut bytes = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|_| UNAVAILABLE)? {
        if bytes.len().saturating_add(chunk.len()) > limit {
            return Err(LIMIT);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

pub(crate) async fn read_json_bounded(resp: reqwest::Response, limit: usize) -> Result<Value, Failure> {
    let bytes = read_bounded(resp, limit).await?;
    serde_json::from_slice(&bytes).map_err(|_| UNAVAILABLE)
}
