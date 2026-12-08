//! Binary live viewport frame transport and integration-bundled Rune panel discovery/install.
//!
//! Keeps `extensions/scripts.rs` focused on the core package store while enforcing the exact same
//! manifest, module, digest, and explicit-consent guarantees for panels bundled by active OpenCode
//! integrations and zero-base64 local RGBA frames on desktop loopback.

use std::{
    collections::{BTreeMap, HashSet},
    sync::LazyLock,
    time::Duration,
};

use axum::{
    Extension,
    body::Body,
    extract::{Path, Query, Request, State},
    http::{HeaderValue, StatusCode as Status, header},
    response::{IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use futures_util::future::join_all;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::time::Instant;

use super::{
    CONFLICT, DISABLED, Failure, INVALID, LIMIT, MISSING, Manifest, UNAVAILABLE, ZIP_LIMIT, digest, payload, response,
    scripts::{
        CALL_TIMEOUT, MANIFEST, MODULE, MODULES, Record, granted, has_entry, store, valid_integration_id,
        valid_manifest,
    },
};
use crate::{
    Shared,
    auth::Principal,
    plugin_controls::{
        engine,
        snapshot::{ControlLocation, RuntimeState},
    },
};

const MAX_RGBA_BYTES: usize = 16 * 1024 * 1024;
const MAX_ENCODED_FRAME_BYTES: usize = 12 * 1024 * 1024;
const MAX_FRAME_DIM: u32 = 4096;
// As many as the store holds panels, so a follow-up never leaves an installed one out.
const MAX_INTEGRATION_PROBES: usize = 32;
const BUNDLE_PROBE_TIMEOUT: Duration = Duration::from_secs(4);

static LOCAL_FRAME_FETCH: LazyLock<reqwest::Client> = LazyLock::new(|| {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("static loopback frame client")
});

fn valid_local_rgba_path(path: &str) -> bool {
    path.starts_with("/api/")
        && path.len() <= 128
        && !path.contains("..")
        && path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'_' | b'-' | b'.' | b'?' | b'=' | b'&'))
}

fn valid_frame_token(token: &str) -> bool {
    !token.is_empty() && token.len() <= 128 && token.bytes().all(|b| b.is_ascii_graphic())
}

fn header_value_u64(value: u64) -> HeaderValue {
    HeaderValue::from_str(&value.to_string()).expect("decimal header")
}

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
        if !MODULE.is_match(name) {
            return Err(INVALID);
        }
        let text = content.as_str().ok_or(INVALID)?;
        total = total.saturating_add(text.len());
        if total > ZIP_LIMIT {
            return Err(LIMIT);
        }
        files.insert(name.clone(), text.to_owned());
    }
    if !has_entry(&files) {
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

    Ok((Record { manifest, files, digest: digest_hex, enabled: false, preferences: json!({}) }, description))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ViewportFrameRequest {
    instance_id: String,
    digest: String,
    #[serde(rename = "sessionID")]
    session_id: Option<String>,
    #[serde(default)]
    input: Value,
    #[serde(default)]
    prefer_rgba: bool,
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

pub(super) async fn read_json_bounded(resp: reqwest::Response, limit: usize) -> Result<Value, Failure> {
    let bytes = read_bounded(resp, limit).await?;
    serde_json::from_slice(&bytes).map_err(|_| UNAVAILABLE)
}

/// Binary viewport frame endpoint (`POST /api/panel-scripts/{id}/viewport-frame`).
/// Avoids JSON base64 overhead on desktop loopback by fetching raw RGBA directly from the host's
/// authenticated loopback endpoint when advertised by the trusted OpenCode integration plugin.
pub(super) async fn viewport_frame(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let work = async {
        let p: ViewportFrameRequest = payload(req, 16 * 1024).await?;
        let record = granted(&app, &id, &p.digest)?;
        if !record.manifest.permissions.iter().any(|held| held == "integration.viewport") {
            return Err(DISABLED);
        }
        let Some(sid) = p.session_id.as_deref() else {
            return Ok(Status::NO_CONTENT.into_response());
        };
        let integration = p.input["integration"].as_str().filter(|id| valid_integration_id(id)).ok_or(INVALID)?;
        let workspace = app.workspace(&p.instance_id).map_err(|_| MISSING)?;
        let deadline = Instant::now() + CALL_TIMEOUT;
        let endpoint = app.native.acquire(deadline).await.map_err(|_| UNAVAILABLE)?;
        let route = format!("neuralnomads.{integration}/viewportFrame");
        let mut rpc_input = if p.input.is_object() { p.input.clone() } else { json!({}) };
        if let Some(obj) = rpc_input.as_object_mut() {
            obj.insert("sessionID".into(), json!(sid));
            if p.prefer_rgba && !obj.contains_key("format") {
                obj.insert("format".into(), json!("rgba_local"));
            }
        }
        let dir = crate::sessions::pruning::panel_session_directory(&app, &workspace, &endpoint, sid, deadline)
            .await
            .map_err(|()| UNAVAILABLE)?;
        granted(&app, &id, &p.digest)?;
        let resp = tokio::time::timeout_at(deadline, app.native.rpc(&endpoint, &route, &dir, &rpc_input).send())
            .await
            .map_err(|_| UNAVAILABLE)?
            .map_err(|_| UNAVAILABLE)?;
        if !resp.status().is_success() {
            return Ok(Status::NO_CONTENT.into_response());
        }
        let body = read_json_bounded(resp, 16 * 1024 * 1024).await?;
        let out = body.get("output").unwrap_or(&body);
        if out["status"] == "unavailable" {
            return Ok(Status::NO_CONTENT.into_response());
        }
        let width = out["width"].as_u64().unwrap_or(0) as u32;
        let height = out["height"].as_u64().unwrap_or(0) as u32;
        let frame_seq = out["frame_seq"].as_u64().unwrap_or(0);

        // Path 1: zero-base64 loopback raw RGBA8 fetch from trusted local host.
        if p.prefer_rgba
            && let Some(local) = out.get("local_rgba").and_then(Value::as_object)
            && let Some(port) = local.get("port").and_then(Value::as_u64).and_then(|v| u16::try_from(v).ok())
            && port >= 1024
            && let Some(path) = local.get("path").and_then(Value::as_str).filter(|s| valid_local_rgba_path(s))
            && let Some(token) = local.get("token").and_then(Value::as_str).filter(|s| valid_frame_token(s))
        {
            let url = format!("http://127.0.0.1:{port}{path}");
            let raw_resp =
                LOCAL_FRAME_FETCH.get(&url).header("x-usd-frame-token", token).send().await.map_err(|_| UNAVAILABLE)?;
            if raw_resp.status().is_success() {
                let hdr_w = raw_resp
                    .headers()
                    .get("x-width")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.parse::<u32>().ok())
                    .unwrap_or(width);
                let hdr_h = raw_resp
                    .headers()
                    .get("x-height")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.parse::<u32>().ok())
                    .unwrap_or(height);
                let hdr_seq = raw_resp
                    .headers()
                    .get("x-frame-seq")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.parse::<u64>().ok())
                    .unwrap_or(frame_seq);
                let bytes = read_bounded(raw_resp, MAX_RGBA_BYTES).await?;
                let expected = (hdr_w as usize).checked_mul(hdr_h as usize).and_then(|n| n.checked_mul(4));
                if hdr_w > 0
                    && hdr_h > 0
                    && hdr_w <= MAX_FRAME_DIM
                    && hdr_h <= MAX_FRAME_DIM
                    && expected == Some(bytes.len())
                {
                    granted(&app, &id, &p.digest)?;
                    let mut out_resp = Response::new(Body::from(bytes));
                    let h = out_resp.headers_mut();
                    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/octet-stream"));
                    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
                    h.insert("x-frame-format", HeaderValue::from_static("rgba8"));
                    h.insert("x-frame-width", header_value_u64(u64::from(hdr_w)));
                    h.insert("x-frame-height", header_value_u64(u64::from(hdr_h)));
                    h.insert("x-frame-seq", header_value_u64(hdr_seq));
                    return Ok(out_resp);
                }
            }
        }

        // Path 2: decode base64 once on server-rs and send binary PNG/JPEG to the Rune client.
        if let Some(b64) = out["data_base64"].as_str() {
            if b64.len() > MAX_ENCODED_FRAME_BYTES.div_ceil(3) * 4 {
                return Err(LIMIT);
            }
            let bytes = STANDARD.decode(b64).map_err(|_| UNAVAILABLE)?;
            let mime = match out["mime"].as_str() {
                Some("image/png") => "image/png",
                Some("image/jpeg") => "image/jpeg",
                Some("image/webp") => "image/webp",
                _ => "application/octet-stream",
            };
            granted(&app, &id, &p.digest)?;
            let mut out_resp = Response::new(Body::from(bytes));
            let h = out_resp.headers_mut();
            h.insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
            h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            h.insert("x-frame-format", HeaderValue::from_static("encoded"));
            h.insert("x-frame-width", header_value_u64(u64::from(width)));
            h.insert("x-frame-height", header_value_u64(u64::from(height)));
            h.insert("x-frame-seq", header_value_u64(frame_seq));
            return Ok(out_resp);
        }

        Ok::<Response, Failure>(Status::NO_CONTENT.into_response())
    };
    tokio::select! {
        biased;
        _ = principal.0.cancelled() => crate::auth::unauthorized().into_response(),
        result = work => match result {
            Ok(resp) => resp,
            Err(err) => response(Err(err)),
        },
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct IntegrationsQuery {
    instance_id: String,
}

/// Discovers Rune panel bundles advertised by active RPC-capable OpenCode integrations.
pub(super) async fn discover_integration_panels(
    app: &Shared,
    principal: &Principal,
    instance_id: Option<&str>,
) -> Vec<Value> {
    integration_bundles(app, principal, instance_id, None, None)
        .await
        .into_iter()
        .map(|(integration_id, record, description)| {
            json!({
                "integrationId": integration_id,
                "manifest": record.manifest,
                "description": description,
                "digest": record.digest,
            })
        })
        .collect()
}

/// Brings each installed panel that an active integration also ships up to that integration's version:
/// installing the integration's update is consent to its panel's, as long as the same author and repository
/// ask for no new permission. It replaces the installed one in place, enabled state and preferences kept;
/// anything else waits for an explicit review in Extensions.
pub(super) async fn follow_integration_panels(app: Shared, principal: Principal, target: (String, ControlLocation)) {
    if principal.0.is_cancelled() {
        return;
    }
    // The store's reads and writes run off the server's single async thread.
    let store = app.clone();
    let Ok(Ok(installed)) = tokio::task::spawn_blocking(move || super::scripts::installed(&store)).await else {
        return;
    };
    // Only integrations whose own panel is installed are asked.
    let wanted: HashSet<String> =
        installed.iter().filter_map(|row| row.manifest.id.strip_prefix("neuralnomads.")).map(str::to_owned).collect();
    if wanted.is_empty() {
        return;
    }
    let (instance_id, location) = target;
    // Abandoned when the session that asked goes away.
    let bundles = tokio::select! {
        biased;
        _ = principal.0.cancelled() => return,
        bundles = integration_bundles(&app, &principal, Some(&instance_id), Some(location), Some(&wanted)) => bundles,
    };
    for (integration_id, record, _description) in bundles {
        let Some(current) = installed.iter().find(|row| row.manifest.id == record.manifest.id) else {
            continue;
        };
        if !may_follow(&integration_id, current, &record) {
            continue;
        }
        // A brief store contention (another write) is retried; a change meanwhile (another update, a removal)
        // wins, since the replacement requires the digest read above.
        for _ in 0..5 {
            if principal.0.is_cancelled() {
                break;
            }
            let (store, update, seen, session) =
                (app.clone(), record.clone(), current.digest.clone(), principal.0.clone());
            // The session is checked again where the write happens, after any wait for the blocking pool.
            let write = move || {
                if session.is_cancelled() { Ok(()) } else { super::scripts::follow(&store, update, &seen) }
            };
            // Only a store lock held by another write is worth another try; anything else ends it.
            match tokio::task::spawn_blocking(write).await {
                Ok(Err(failure)) if failure == super::scripts::BUSY => {}
                _ => break,
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }
}

/// Whether `update`, shipped by `integration_id`, may replace the installed `current` without a new review:
/// that integration's own panel, from the same author and repository, newer, runnable by the store, and asking
/// for no new permission.
fn may_follow(integration_id: &str, current: &Record, update: &Record) -> bool {
    let newer =
        match (semver::Version::parse(&current.manifest.version), semver::Version::parse(&update.manifest.version)) {
            (Ok(current), Ok(update)) => update > current,
            _ => false,
        };
    update.manifest.id == format!("neuralnomads.{integration_id}")
        && newer
        && current.manifest.author == update.manifest.author
        && current.manifest.repository == update.manifest.repository
        && update.manifest.permissions.iter().all(|permission| current.manifest.permissions.contains(permission))
        && super::scripts::runnable(update)
}

/// The panel bundles of the active integrations at `location` (by default the workspace's root), each
/// validated and hashed; only those named in `only` when given.
async fn integration_bundles(
    app: &Shared,
    principal: &Principal,
    instance_id: Option<&str>,
    location: Option<ControlLocation>,
    only: Option<&HashSet<String>>,
) -> Vec<(String, Record, String)> {
    let workspace = match instance_id {
        Some(id) => app.workspace(id).ok(),
        None => app.any_workspace(),
    };
    let Some(workspace) = workspace else {
        return Vec::new();
    };
    let ws_id = workspace.id.to_string();
    let location =
        location.unwrap_or_else(|| ControlLocation::new(workspace.path.to_string_lossy().into_owned(), None));
    let Ok((snapshot, _ws, endpoint, _pin)) =
        engine::read_bound(app, &ws_id, &location, Some(&principal.0), None).await
    else {
        return Vec::new();
    };
    // The location as the read validated and normalized it, so bundles come from the instance it read.
    let dir = snapshot.location.directory.clone();
    let mut seen = HashSet::new();
    let integration_ids: Vec<String> = snapshot
        .runtime
        .iter()
        .filter(|entry| {
            matches!(entry.state, RuntimeState::Active)
                && (entry.features.rpc == Some(true) || entry.features.server == Some(true))
        })
        .filter_map(|entry| entry.id.as_deref()?.strip_prefix("neuralnomads."))
        .filter(|id| valid_integration_id(id) && only.is_none_or(|only| only.contains(*id)))
        .filter(|id| seen.insert((*id).to_owned()))
        .take(MAX_INTEGRATION_PROBES)
        .map(str::to_owned)
        .collect();

    let probes = integration_ids.into_iter().map(|integration_id| {
        let (app, endpoint, dir) = (app.clone(), endpoint.clone(), dir.clone());
        async move {
            let route = format!("neuralnomads.{integration_id}/panelBundle");
            // The whole answer within the probe's time, so one slow integration never holds the others.
            let out = tokio::time::timeout(BUNDLE_PROBE_TIMEOUT, async {
                let resp = app.native.rpc(&endpoint, &route, &dir, &json!({})).send().await.ok()?;
                if !resp.status().is_success() {
                    return None;
                }
                read_json_bounded(resp, 4 * 1024 * 1024).await.ok()
            })
            .await
            .ok()??;
            let (record, description) = parse_panel_bundle(out.get("output").unwrap_or(&out)).ok()?;
            Some((integration_id, record, description))
        }
    });
    join_all(probes).await.into_iter().flatten().collect()
}

/// Lists Rune panel packages bundled by active OpenCode integrations for the workspace.
/// Code is never executed or newly installed from here: entries appear for review alongside the catalogue
/// (an installed panel follows its integration's updates, see `follow_integration_panels`).
pub(super) async fn integrations_catalog(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    query: Result<Query<IntegrationsQuery>, axum::extract::rejection::QueryRejection>,
) -> Response {
    let work = async {
        let Query(q) = query.map_err(|_| INVALID)?;
        let _ = app.workspace(&q.instance_id).map_err(|_| MISSING)?;
        Ok(json!(discover_integration_panels(&app, &principal, Some(&q.instance_id)).await))
    };
    tokio::select! {
        biased;
        _ = principal.0.cancelled() => crate::auth::unauthorized().into_response(),
        result = work => response(result),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct IntegrationInstall {
    instance_id: String,
    integration_id: String,
    id: String,
    digest: String,
    manifest: Manifest,
    #[serde(default)]
    installed: Option<String>,
    acknowledged: bool,
}

/// Installs an explicitly reviewed panel bundled by an active OpenCode integration (disabled).
pub(super) async fn integration_install(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    req: Request,
) -> Response {
    let work = async {
        let p: IntegrationInstall = payload(req, 16 * 1024).await?;
        if !p.acknowledged
            || !valid_integration_id(&p.integration_id)
            || !digest(&p.digest)
            || p.installed.as_deref().is_some_and(|value| !digest(value))
        {
            return Err(INVALID);
        }
        let workspace = app.workspace(&p.instance_id).map_err(|_| MISSING)?;
        let deadline = Instant::now() + CALL_TIMEOUT;
        let endpoint = app.native.acquire(deadline).await.map_err(|_| UNAVAILABLE)?;
        let route = format!("neuralnomads.{}/panelBundle", p.integration_id);
        let dir = workspace.path.to_string_lossy();
        let remaining = deadline.saturating_duration_since(Instant::now());
        let resp = tokio::time::timeout(remaining, app.native.rpc(&endpoint, &route, &dir, &json!({})).send())
            .await
            .map_err(|_| UNAVAILABLE)?
            .map_err(|_| UNAVAILABLE)?;
        if !resp.status().is_success() {
            return Err(UNAVAILABLE);
        }
        let body = read_json_bounded(resp, 4 * 1024 * 1024).await?;
        let out = body.get("output").unwrap_or(&body);
        let (record, _description) = parse_panel_bundle(out)?;
        if principal.0.is_cancelled() {
            return Err(DISABLED);
        }
        if record.manifest.id != p.id || record.digest != p.digest || record.manifest != p.manifest {
            return Err(CONFLICT);
        }
        store(&app, record, Some(p.installed.as_deref()))
    };
    tokio::select! {
        biased;
        _ = principal.0.cancelled() => crate::auth::unauthorized().into_response(),
        result = work => response(result),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_hashes_integration_panel_bundle_deterministically() {
        let bundle = json!({
            "manifest": {
                "id": "neuralnomads.usd",
                "name": "USD RTX",
                "version": "0.1.0",
                "apiVersion": 1,
                "author": "NeuralNomadsAI",
                "license": "MIT",
                "repository": "https://github.com/NeuralNomadsAI/opencode-integrations",
                "permissions": ["session.context", "integration.viewport"]
            },
            "description": "USD RTX Composer viewport",
            "files": {
                "init.js": "module.exports = { render() { return null; } };"
            }
        });
        let (first, desc) = parse_panel_bundle(&bundle).unwrap();
        let (second, _) = parse_panel_bundle(&bundle).unwrap();
        assert_eq!(first.digest, second.digest);
        assert_eq!(desc, "USD RTX Composer viewport");
        assert!(!first.enabled, "integration panels must start disabled");
    }

    #[test]
    fn follows_an_integration_update_only_from_the_same_publisher_without_new_permissions() {
        let bundle = |version: &str, author: &str, permissions: Value| {
            parse_panel_bundle(&json!({
                "manifest": {
                    "id": "neuralnomads.usd",
                    "name": "USD RTX",
                    "version": version,
                    "apiVersion": 1,
                    "author": author,
                    "license": "MIT",
                    "repository": "https://github.com/NeuralNomadsAI/opencode-integrations",
                    "permissions": permissions
                },
                "files": { "init.js": format!("module.exports = {{ render() {{ return '{version}'; }} }};") }
            }))
            .unwrap()
            .0
        };
        let usual = json!(["session.context", "integration.viewport"]);
        let installed = bundle("0.1.0", "NeuralNomadsAI", usual.clone());
        let newer = bundle("0.2.2", "NeuralNomadsAI", usual.clone());
        assert!(may_follow("usd", &installed, &newer));
        assert!(may_follow("usd", &installed, &bundle("0.2.2", "NeuralNomadsAI", json!(["session.context"]))));
        assert!(!may_follow("fyrox", &installed, &newer), "another integration's panel");
        assert!(!may_follow("usd", &installed, &bundle("0.1.0", "NeuralNomadsAI", usual.clone())), "same version");
        assert!(!may_follow("usd", &newer, &installed), "never a downgrade");
        assert!(!may_follow("usd", &installed, &bundle("0.2.2", "Someone else", usual)), "another author");
        assert!(
            !may_follow(
                "usd",
                &installed,
                &bundle("0.2.2", "NeuralNomadsAI", json!(["session.context", "integration.viewport", "panel.notes"]))
            ),
            "a new permission needs a review"
        );
    }

    #[test]
    fn rejects_invalid_bundle_files_and_unsafe_local_rgba_paths() {
        let bad = json!({
            "manifest": {
                "id": "neuralnomads.usd",
                "name": "USD RTX",
                "version": "0.1.0",
                "apiVersion": 1,
                "author": "NeuralNomadsAI",
                "license": "MIT",
                "repository": "https://github.com/NeuralNomadsAI/opencode-integrations",
                "permissions": ["session.context", "integration.viewport"]
            },
            "files": {
                "../escape.js": "bad"
            }
        });
        assert!(parse_panel_bundle(&bad).is_err());
        assert!(valid_local_rgba_path("/api/link/frame.rgba"));
        assert!(valid_local_rgba_path("/api/link/frame.rgba?before=true"));
        assert!(!valid_local_rgba_path("/etc/passwd"));
        assert!(!valid_local_rgba_path("/api/../secret"));
        assert!(!valid_local_rgba_path("/api/foo@evil.com"));
    }
}
