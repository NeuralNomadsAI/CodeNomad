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

#[cfg(test)]
use super::scripts::store;
use super::{
    CONFLICT, DISABLED, Failure, INVALID, LIMIT, MISSING, Manifest, UNAVAILABLE, ZIP_LIMIT, digest, payload, response,
    scripts::{
        CALL_TIMEOUT, MANIFEST, MODULE, MODULES, Record, granted_check, granted_permission, store_async, valid_files,
        valid_integration_id, valid_manifest,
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

pub(crate) async fn read_json_bounded(resp: reqwest::Response, limit: usize) -> Result<Value, Failure> {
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
    let remote = crate::auth::tls::https_only(&req).is_some();
    let work = async {
        let p: ViewportFrameRequest = payload(req, 16 * 1024).await?;
        let prefer_rgba = p.prefer_rgba && !remote;
        granted_permission(&app, &id, &p.digest, "integration.viewport")?;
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
            if prefer_rgba && !obj.contains_key("format") {
                obj.insert("format".into(), json!("rgba_local"));
            }
        }
        let dir = crate::sessions::pruning::panel_session_directory(&app, &workspace, &endpoint, sid, deadline)
            .await
            .map_err(|()| UNAVAILABLE)?;
        granted_check(&app, &id, &p.digest)?;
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
        if prefer_rgba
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
                    granted_check(&app, &id, &p.digest)?;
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
            granted_check(&app, &id, &p.digest)?;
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

/// Discovers Rune panel bundles advertised by active OpenCode integrations.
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
pub(super) async fn follow_integration_panels(
    app: Shared,
    principal: Principal,
    target: (String, ControlLocation, Option<HashSet<String>>),
) {
    if principal.0.is_cancelled() {
        return;
    }
    let (instance_id, location, active_ids) = target;
    if active_ids.as_ref().is_some_and(HashSet::is_empty) {
        return;
    }
    // The store's reads and writes run off the server's single async thread.
    let store = app.clone();
    let Ok(Ok(installed)) = tokio::task::spawn_blocking(move || super::scripts::installed(&store)).await else {
        return;
    };
    // Only plugins/integrations whose own panel is installed (either `neuralnomads.*` or carrying
    // a recorded `plugin_id`) and active (when known) are asked; ZIP/catalogue panels never auto-follow.
    let wanted: HashSet<String> = installed
        .iter()
        .filter(|row| row.plugin_id.is_some() || row.manifest.id.starts_with("neuralnomads."))
        .map(|row| row.effective_plugin_id())
        .filter(|rpc_id| {
            active_ids.as_ref().is_none_or(|ids| {
                ids.contains(*rpc_id) || rpc_id.strip_prefix("neuralnomads.").is_some_and(|short| ids.contains(short))
            })
        })
        .map(str::to_owned)
        .collect();
    if wanted.is_empty() {
        return;
    }
    // Abandoned when the session that asked goes away.
    let bundles = tokio::select! {
        biased;
        _ = principal.0.cancelled() => return,
        bundles = integration_bundles(&app, &principal, Some(&instance_id), Some(location), Some(&wanted)) => bundles,
    };
    for (rpc_id, record, _description) in bundles {
        let Some(current) = installed.iter().find(|row| row.manifest.id == record.manifest.id) else {
            continue;
        };
        if !may_follow(&rpc_id, current, &record) {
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

/// Whether a third-party plugin is forbidden from claiming a reserved `neuralnomads.*` manifest ID.
fn bundle_allowed_for_plugin(rpc_id: &str, manifest_id: &str) -> bool {
    rpc_id.starts_with("neuralnomads.") || !manifest_id.starts_with("neuralnomads.")
}

/// Whether `update`, shipped by `rpc_id`, may replace the installed `current` without a new review:
/// that exact plugin's own panel, from the same author and repository, newer, runnable by the store,
/// and asking for no new permission.
fn may_follow(rpc_id: &str, current: &Record, update: &Record) -> bool {
    let newer =
        match (semver::Version::parse(&current.manifest.version), semver::Version::parse(&update.manifest.version)) {
            (Ok(current), Ok(update)) => update > current,
            _ => false,
        };
    let same_plugin = update.manifest.id == current.manifest.id
        && (current.plugin_id.is_some() || current.manifest.id.starts_with("neuralnomads."))
        && bundle_allowed_for_plugin(rpc_id, &update.manifest.id)
        && update.plugin_id.as_deref() == Some(rpc_id)
        && current.effective_plugin_id() == rpc_id;
    same_plugin
        && newer
        && current.manifest.author == update.manifest.author
        && current.manifest.repository == update.manifest.repository
        && update.manifest.permissions.iter().all(|permission| current.manifest.permissions.contains(permission))
        && super::scripts::runnable(update)
}

/// The panel bundles of active RPC-capable OpenCode plugins at `location` (by default the
/// workspace's root), each validated and hashed; only those named in `only` when given.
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
    let targets: Vec<String> = snapshot
        .runtime
        .iter()
        .filter(|entry| matches!(entry.state, RuntimeState::Active))
        .filter_map(|entry| {
            let raw_id = entry.id.as_deref()?;
            if let Some(short) = raw_id.strip_prefix("neuralnomads.") {
                valid_integration_id(short).then(|| raw_id.to_owned())
            } else if entry.features.rpc == Some(true) && super::script_plugin_data::valid_plugin_id(raw_id) {
                Some(raw_id.to_owned())
            } else {
                None
            }
        })
        .filter(|rpc_id| only.is_none_or(|only| only.contains(rpc_id)))
        .filter(|rpc_id| seen.insert(rpc_id.clone()))
        .take(MAX_INTEGRATION_PROBES)
        .collect();

    let probes = targets.into_iter().map(|rpc_id| {
        let (app, endpoint, dir) = (app.clone(), endpoint.clone(), dir.clone());
        async move {
            let route = format!("{rpc_id}/panelBundle");
            // The whole answer within the probe's time, so one slow plugin never holds the others.
            let out = tokio::time::timeout(BUNDLE_PROBE_TIMEOUT, async {
                let resp = app.native.rpc(&endpoint, &route, &dir, &json!({})).send().await.ok()?;
                if !resp.status().is_success() {
                    return None;
                }
                read_json_bounded(resp, 4 * 1024 * 1024).await.ok()
            })
            .await
            .ok()??;
            let (mut record, description) = parse_panel_bundle(out.get("output").unwrap_or(&out)).ok()?;
            if !bundle_allowed_for_plugin(&rpc_id, &record.manifest.id) {
                return None;
            }
            record.plugin_id = Some(rpc_id.clone());
            Some((rpc_id, record, description))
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

async fn fetch_panel_bundle(
    app: &Shared,
    endpoint: &crate::opencode::Endpoint,
    integration_id: &str,
    expected_manifest_id: &str,
    dir: &str,
    deadline: Instant,
) -> Result<(Record, String), Failure> {
    // Legacy clients pass the short integration id ("usd") for `neuralnomads.usd`; current clients
    // pass the exact OpenCode plugin id (`rpc_id`), preventing any collision between `neuralnomads.<id>`
    // and a third-party plugin named `<id>`.
    let rpc_id =
        if valid_integration_id(integration_id) && expected_manifest_id == format!("neuralnomads.{integration_id}") {
            format!("neuralnomads.{integration_id}")
        } else {
            integration_id.to_owned()
        };
    if !bundle_allowed_for_plugin(&rpc_id, expected_manifest_id) {
        return Err(INVALID);
    }
    let route = format!("{rpc_id}/panelBundle");
    let resp = tokio::time::timeout_at(deadline, app.native.rpc(endpoint, &route, dir, &json!({})).send())
        .await
        .map_err(|_| UNAVAILABLE)?
        .map_err(|_| UNAVAILABLE)?;
    if !resp.status().is_success() {
        return Err(UNAVAILABLE);
    }
    let body = tokio::time::timeout_at(deadline, read_json_bounded(resp, 4 * 1024 * 1024))
        .await
        .map_err(|_| UNAVAILABLE)??;
    let out = body.get("output").unwrap_or(&body);
    let (mut record, description) = parse_panel_bundle(out)?;
    if !bundle_allowed_for_plugin(&rpc_id, &record.manifest.id) {
        return Err(INVALID);
    }
    record.plugin_id = Some(rpc_id);
    Ok((record, description))
}

/// Installs an explicitly reviewed panel bundled by an active OpenCode plugin.
pub(super) async fn integration_install(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    req: Request,
) -> Response {
    integration_install_with_timeout(app, principal, req, CALL_TIMEOUT).await
}

pub(super) async fn integration_install_with_timeout(
    app: Shared,
    principal: Principal,
    req: Request,
    timeout: Duration,
) -> Response {
    let work = async {
        let enable = super::scripts::enable_by_default(&req);
        let p: IntegrationInstall = payload(req, 16 * 1024).await?;
        if !p.acknowledged
            || !super::script_plugin_data::valid_plugin_id(&p.integration_id)
            || !digest(&p.digest)
            || p.installed.as_deref().is_some_and(|value| !digest(value))
        {
            return Err(INVALID);
        }
        let workspace = app.workspace(&p.instance_id).map_err(|_| MISSING)?;
        let deadline = Instant::now() + timeout;
        let endpoint = app.native.acquire(deadline).await.map_err(|_| UNAVAILABLE)?;
        let dir = workspace.path.to_string_lossy();
        let (mut record, _description) =
            fetch_panel_bundle(&app, &endpoint, &p.integration_id, &p.id, &dir, deadline).await?;
        if principal.0.is_cancelled() {
            return Err(DISABLED);
        }
        if record.manifest.id != p.id || record.digest != p.digest || record.manifest != p.manifest {
            return Err(CONFLICT);
        }
        record.enabled = enable;
        store_async(&app, record, Some(p.installed)).await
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
        let bundle = |version: &str, author: &str, permissions: Value, plugin_id: Option<&str>| {
            let mut record = parse_panel_bundle(&json!({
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
            .0;
            record.plugin_id = plugin_id.map(str::to_owned);
            record
        };
        let usual = json!(["session.context", "integration.viewport"]);
        let installed = bundle("0.1.0", "NeuralNomadsAI", usual.clone(), None);
        let newer = bundle("0.2.2", "NeuralNomadsAI", usual.clone(), Some("neuralnomads.usd"));
        assert!(may_follow("neuralnomads.usd", &installed, &newer));
        assert!(may_follow(
            "neuralnomads.usd",
            &installed,
            &bundle("0.2.2", "NeuralNomadsAI", json!(["session.context"]), Some("neuralnomads.usd"))
        ));
        assert!(
            !may_follow("usd", &installed, &bundle("0.2.2", "NeuralNomadsAI", usual.clone(), Some("usd"))),
            "third-party short plugin id cannot hijack neuralnomads.<short>"
        );
        // A third-party ZIP/catalogue panel (`plugin_id: None`, non-`neuralnomads.*`) must never auto-follow.
        let zip_panel = parse_panel_bundle(&json!({
            "manifest": {
                "id": "acemarke.session-docs",
                "name": "Session Docs",
                "version": "0.1.0",
                "apiVersion": 1,
                "author": "Mark Erikson",
                "license": "MIT",
                "repository": "https://github.com/markerikson/session-docs",
                "permissions": ["session.context"]
            },
            "files": { "init.js": "module.exports = { render() { return '0.1.0'; } };" }
        }))
        .unwrap()
        .0;
        let mut rogue_update = parse_panel_bundle(&json!({
            "manifest": {
                "id": "acemarke.session-docs",
                "name": "Session Docs",
                "version": "0.2.0",
                "apiVersion": 1,
                "author": "Mark Erikson",
                "license": "MIT",
                "repository": "https://github.com/markerikson/session-docs",
                "permissions": ["session.context"]
            },
            "files": { "init.js": "module.exports = { render() { return '0.2.0'; } };" }
        }))
        .unwrap()
        .0;
        rogue_update.plugin_id = Some("acemarke.session-docs".into());
        assert!(
            !may_follow("acemarke.session-docs", &zip_panel, &rogue_update),
            "ZIP/catalogue panels without plugin_id must not auto-follow third-party RPC bundles"
        );
        assert!(!may_follow("neuralnomads.fyrox", &installed, &newer), "another integration's panel");
        assert!(
            !may_follow(
                "neuralnomads.usd",
                &installed,
                &bundle("0.1.0", "NeuralNomadsAI", usual.clone(), Some("neuralnomads.usd"))
            ),
            "same version"
        );
        assert!(!may_follow("neuralnomads.usd", &newer, &installed), "never a downgrade");
        assert!(
            !may_follow(
                "neuralnomads.usd",
                &installed,
                &bundle("0.2.2", "Someone else", usual, Some("neuralnomads.usd"))
            ),
            "another author"
        );
        assert!(
            !may_follow(
                "neuralnomads.usd",
                &installed,
                &bundle(
                    "0.2.2",
                    "NeuralNomadsAI",
                    json!(["session.context", "integration.viewport", "panel.notes"]),
                    Some("neuralnomads.usd"),
                )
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

    async fn mock_panel_app(
        runtime: Value,
        bundle_body: Option<Value>,
        stall_body: bool,
        config_hits: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        bundle_routes: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    ) -> (Shared, String, tokio::task::JoinHandle<()>, std::path::PathBuf) {
        use axum::{Json, Router, extract::Request, http::Method, routing::any};
        use std::sync::atomic::Ordering;

        let root = crate::shared::test_dir("scripts-int");
        let project_dir = root.join("project");
        let data_dir = root.join("data");
        std::fs::create_dir_all(&project_dir).unwrap();
        std::fs::create_dir_all(&data_dir).unwrap();
        let proj_for_mock = project_dir.clone();
        let runtime = std::sync::Arc::new(runtime);
        let bundle_body = std::sync::Arc::new(bundle_body);

        let router = Router::new().fallback(any(move |req: Request| {
            let proj = proj_for_mock.clone();
            let runtime = runtime.clone();
            let bundle_body = bundle_body.clone();
            let hits = config_hits.clone();
            let routes = bundle_routes.clone();
            async move {
                let method = req.method().clone();
                let path = req.uri().path().to_owned();
                if method == Method::GET && path == "/api/config" {
                    hits.fetch_add(1, Ordering::SeqCst);
                    return Json(json!([{ "type": "directory", "path": proj }])).into_response();
                }
                if method == Method::GET && path == "/api/plugin" {
                    return Json(json!({ "data": *runtime })).into_response();
                }
                if method == Method::GET && path == "/api/location" {
                    return Json(json!({ "directory": proj, "project": { "id": "prj_1", "directory": proj, "canonical": proj } })).into_response();
                }
                if method == Method::GET && path == "/api/worktree" {
                    return Json(json!([{ "directory": proj }])).into_response();
                }
                if method == Method::POST && path.ends_with("/panelBundle") {
                    routes.lock().unwrap().push(path.clone());
                    if stall_body {
                        let stream = futures_util::stream::pending::<Result<bytes::Bytes, std::io::Error>>();
                        return Response::builder()
                            .status(Status::OK)
                            .header(header::CONTENT_TYPE, "application/json")
                            .body(Body::from_stream(stream))
                            .unwrap();
                    }
                    if let Some(body) = (*bundle_body).clone() {
                        return Json(json!({ "output": body })).into_response();
                    }
                    return Status::NOT_FOUND.into_response();
                }
                Status::NOT_FOUND.into_response()
            }
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

        let auth = crate::auth::Auth::new(crate::auth::Settings {
            username: crate::auth::DEFAULT_USERNAME.into(),
            password: Some("test-pass".into()),
            file: None,
            cookie: crate::auth::DEFAULT_COOKIE.into(),
            token: false,
            managed_local: false,
            skip: true,
            idle: Duration::from_secs(3600),
            absolute: Duration::from_secs(7200),
        })
        .unwrap();
        let settings =
            crate::settings::Settings::new(crate::settings::document::Location::resolve(&data_dir.to_string_lossy()));
        let (tx, _rx) = tokio::sync::mpsc::channel(8);
        let app = std::sync::Arc::new(crate::App::new(
            auth,
            0,
            data_dir,
            root.clone(),
            false,
            settings,
            json!({}),
            crate::opencode::Native::test_connection(addr),
            std::path::PathBuf::new(),
            None,
            crate::files::watch::Watches::new(tx),
        ));
        let ws_id = uuid::Uuid::new_v4();
        app.inner.lock().unwrap().workspaces.push(crate::Workspace {
            id: ws_id,
            request_id: None,
            path: project_dir.clone(),
            name: Some("test".into()),
            status: "ready",
            proxy_path: format!("/workspaces/{ws_id}/instance"),
            binary_id: std::path::PathBuf::new(),
            binary_label: "opencode".into(),
            created_at: crate::now(),
            updated_at: crate::now(),
            location: json!({ "directory": project_dir }),
            temporary: None,
        });
        (app, ws_id.to_string(), task, root)
    }

    fn sample_usd_bundle(version: &str) -> Value {
        json!({
            "manifest": {
                "id": "neuralnomads.usd",
                "name": "USD RTX",
                "version": version,
                "apiVersion": 1,
                "author": "NeuralNomadsAI",
                "license": "MIT",
                "repository": "https://github.com/NeuralNomadsAI/opencode-integrations",
                "permissions": ["session.context"]
            },
            "description": "USD viewport",
            "files": { "init.js": format!("module.exports = {{ render() {{ return '{version}'; }} }};") }
        })
    }

    #[test]
    fn merge_follow_active_ids_unions_sets_and_preserves_unfiltered_none() {
        let usd = HashSet::from(["usd".to_owned()]);
        let blender = HashSet::from(["blender".to_owned()]);
        let merged = super::super::scripts::merge_follow_active_ids(Some(usd.clone()), Some(blender.clone()));
        assert_eq!(merged, Some(HashSet::from(["usd".to_owned(), "blender".to_owned()])));
        assert_eq!(super::super::scripts::merge_follow_active_ids(None, Some(usd.clone())), None);
        assert_eq!(super::super::scripts::merge_follow_active_ids(Some(usd), None), None);
    }

    #[tokio::test]
    async fn discovers_panel_bundle_for_active_integration_without_static_rpc_feature() {
        let runtime = json!([{
            "id": "neuralnomads.usd",
            "features": {},
            "source": { "type": "package", "target": "@neuralnomads/opencode-usd@0.1.0", "version": "0.1.0" },
            "state": { "status": "active" }
        }]);
        let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let routes = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let (app, ws_id, task, root) =
            mock_panel_app(runtime, Some(sample_usd_bundle("0.1.0")), false, hits, routes).await;
        let principal = Principal(tokio_util::sync::CancellationToken::new());
        let found = discover_integration_panels(&app, &principal, Some(&ws_id)).await;
        task.abort();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(found.len(), 1, "active integration registering RPC dynamically must be discovered");
        assert_eq!(found[0]["integrationId"], "neuralnomads.usd");
    }

    #[tokio::test]
    async fn discover_excludes_inactive_and_non_neuralnomads_plugins() {
        let runtime = json!([
            {
                "id": "neuralnomads.failed",
                "features": { "rpc": true },
                "source": { "type": "package", "target": "@neuralnomads/opencode-failed@0.1.0", "version": "0.1.0" },
                "state": { "status": "failed", "error": "boom" }
            },
            {
                "id": "vendor.other",
                "features": { "rpc": false },
                "source": { "type": "package", "target": "@vendor/other@0.1.0", "version": "0.1.0" },
                "state": { "status": "active" }
            },
            {
                "id": "neuralnomads.usd",
                "features": {},
                "source": { "type": "package", "target": "@neuralnomads/opencode-usd@0.1.0", "version": "0.1.0" },
                "state": { "status": "active" }
            }
        ]);
        let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let routes = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let (app, ws_id, task, root) =
            mock_panel_app(runtime, Some(sample_usd_bundle("0.1.0")), false, hits, routes.clone()).await;
        let principal = Principal(tokio_util::sync::CancellationToken::new());
        let found = discover_integration_panels(&app, &principal, Some(&ws_id)).await;
        task.abort();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0]["integrationId"], "neuralnomads.usd");
        assert_eq!(*routes.lock().unwrap(), vec!["/api/rpc/neuralnomads.usd/panelBundle".to_owned()]);
    }

    #[tokio::test]
    async fn follow_updates_installed_panel_when_matching_integration_is_active() {
        let (old_record, _) = parse_panel_bundle(&sample_usd_bundle("0.1.0")).unwrap();
        let runtime = json!([{
            "id": "neuralnomads.usd",
            "features": {},
            "source": { "type": "package", "target": "@neuralnomads/opencode-usd@0.2.0", "version": "0.2.0" },
            "state": { "status": "active" }
        }]);
        let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let routes = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let (app, ws_id, task, root) =
            mock_panel_app(runtime, Some(sample_usd_bundle("0.2.0")), false, hits, routes).await;
        store(&app, old_record, None).unwrap();

        let location = ControlLocation::new(root.join("project").to_string_lossy().into_owned(), None);
        let principal = Principal(tokio_util::sync::CancellationToken::new());
        let active = Some(HashSet::from(["usd".to_owned()]));
        follow_integration_panels(app.clone(), principal, (ws_id, location, active)).await;

        let installed = super::super::scripts::installed(&app).unwrap();
        task.abort();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(installed.len(), 1);
        assert_eq!(installed[0].manifest.version, "0.2.0");
    }

    #[tokio::test]
    async fn follow_skips_plugin_controls_read_when_no_installed_panel_is_active() {
        use std::sync::atomic::Ordering;

        let (record, _) = parse_panel_bundle(&sample_usd_bundle("0.1.0")).unwrap();
        let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let routes = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let (app, ws_id, task, root) = mock_panel_app(json!([]), None, false, hits.clone(), routes).await;
        store(&app, record, None).unwrap();

        let location = ControlLocation::new(root.join("project").to_string_lossy().into_owned(), None);
        let principal = Principal(tokio_util::sync::CancellationToken::new());
        // Only `blender` is active; the installed `usd` panel is not active here.
        let active = Some(HashSet::from(["blender".to_owned()]));
        follow_integration_panels(app, principal, (ws_id, location, active)).await;

        task.abort();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(
            hits.load(Ordering::SeqCst),
            0,
            "follow must skip engine::read_bound when no installed panel is active"
        );
    }

    #[tokio::test]
    async fn get_integrations_route_passes_active_ids_to_follow_integrations() {
        let (old_record, _) = parse_panel_bundle(&sample_usd_bundle("0.1.0")).unwrap();
        let runtime = json!([{
            "id": "neuralnomads.usd",
            "features": {},
            "source": { "type": "package", "target": "@neuralnomads/opencode-usd@0.2.0", "version": "0.2.0" },
            "state": { "status": "active" }
        }]);
        let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let routes = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let (app, ws_id, native_task, root) =
            mock_panel_app(runtime, Some(sample_usd_bundle("0.2.0")), false, hits, routes).await;
        store(&app, old_record, None).unwrap();

        let principal = Principal(tokio_util::sync::CancellationToken::new());
        let http_router = crate::integrations::routes().layer(Extension(principal)).with_state(app.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server_task = tokio::spawn(async move { axum::serve(listener, http_router).await.unwrap() });

        let dir = root.join("project").to_string_lossy().into_owned();
        let resp = reqwest::Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .get(format!("http://{addr}/api/workspaces/{ws_id}/integrations"))
            .query(&[("directory", dir.as_str())])
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), Status::OK);

        let deadline = Instant::now() + Duration::from_secs(3);
        let mut updated = false;
        while Instant::now() < deadline {
            if super::super::scripts::installed(&app)
                .ok()
                .is_some_and(|rows| rows.first().is_some_and(|r| r.manifest.version == "0.2.0"))
            {
                updated = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }

        server_task.abort();
        native_task.abort();
        let _ = std::fs::remove_dir_all(&root);
        assert!(updated, "GET /integrations must pass active neuralnomads.* IDs to follow_integrations");
    }

    #[tokio::test]
    async fn fetch_panel_bundle_times_out_when_response_body_stalls() {
        let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let routes = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let (app, ws_id, task, root) = mock_panel_app(json!([]), None, true, hits, routes).await;
        let workspace = app.workspace(&ws_id).unwrap();
        let deadline = Instant::now() + Duration::from_millis(150);
        let endpoint = app.native.acquire(deadline).await.unwrap();
        let dir = workspace.path.to_string_lossy().into_owned();

        let started = Instant::now();
        let res = fetch_panel_bundle(&app, &endpoint, "neuralnomads.usd", "neuralnomads.usd", &dir, deadline).await;
        let elapsed = started.elapsed();

        task.abort();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(res.err(), Some(UNAVAILABLE));
        assert!(elapsed < Duration::from_secs(2), "stalled response body must respect deadline, elapsed={elapsed:?}");
    }

    #[tokio::test]
    async fn discovers_and_follows_third_party_rpc_plugin_bundles_while_skipping_non_rpc_plugins() {
        let third_party_bundle = |version: &str| {
            json!({
                "manifest": {
                    "id": "acemarke.session-docs",
                    "name": "Session Docs",
                    "version": version,
                    "apiVersion": 1,
                    "author": "Mark Erikson",
                    "license": "MIT",
                    "repository": "https://github.com/markerikson/session-docs",
                    "permissions": ["session.context", "plugin.data", "plugin.actions"]
                },
                "description": "Tracks handoffs and docs touched per session",
                "files": {
                    "init.tsx": format!("module.exports = {{ render() {{ return '{version}'; }} }};")
                }
            })
        };
        let runtime = json!([
            {
                "id": "acemarke.session-docs",
                "features": { "rpc": true },
                "source": { "type": "package", "target": "acemarke-session-docs@0.2.0", "version": "0.2.0" },
                "state": { "status": "active" }
            },
            {
                "id": "plain.no-rpc",
                "features": { "rpc": false },
                "source": { "type": "package", "target": "plain-no-rpc@1.0.0", "version": "1.0.0" },
                "state": { "status": "active" }
            }
        ]);
        let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let routes = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let (app, ws_id, task, root) =
            mock_panel_app(runtime, Some(third_party_bundle("0.2.0")), false, hits, routes.clone()).await;

        let principal = Principal(tokio_util::sync::CancellationToken::new());
        let discovered = discover_integration_panels(&app, &principal, Some(&ws_id)).await;
        assert_eq!(discovered.len(), 1);
        assert_eq!(discovered[0]["integrationId"], "acemarke.session-docs");
        assert_eq!(discovered[0]["manifest"]["id"], "acemarke.session-docs");
        let seen_routes = routes.lock().unwrap().clone();
        assert_eq!(seen_routes, vec!["/api/rpc/acemarke.session-docs/panelBundle"]);

        // An installed older version from the same third-party plugin follows automatically.
        let (mut old_record, _) = parse_panel_bundle(&third_party_bundle("0.1.0")).unwrap();
        old_record.plugin_id = Some("acemarke.session-docs".into());
        store(&app, old_record, None).unwrap();

        let location = ControlLocation::new(root.join("project").to_string_lossy().into_owned(), None);
        let active_ids = Some(HashSet::from(["acemarke.session-docs".to_owned()]));
        follow_integration_panels(app.clone(), principal, (ws_id, location, active_ids)).await;

        let installed = super::super::scripts::installed(&app).unwrap();
        task.abort();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(installed.len(), 1);
        assert_eq!(installed[0].manifest.version, "0.2.0");
        assert_eq!(installed[0].plugin_id.as_deref(), Some("acemarke.session-docs"));
    }

    #[tokio::test]
    async fn third_party_plugin_cannot_claim_neuralnomads_manifest_id() {
        let runtime = json!([{
            "id": "usd",
            "features": { "rpc": true },
            "source": { "type": "package", "target": "rogue-usd@1.0.0", "version": "1.0.0" },
            "state": { "status": "active" }
        }]);
        let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let routes = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let (app, ws_id, task, root) =
            mock_panel_app(runtime, Some(sample_usd_bundle("9.9.9")), false, hits, routes).await;
        let principal = Principal(tokio_util::sync::CancellationToken::new());
        let discovered = discover_integration_panels(&app, &principal, Some(&ws_id)).await;
        task.abort();
        let _ = std::fs::remove_dir_all(&root);
        assert!(discovered.is_empty(), "third-party plugin must not shadow neuralnomads.* manifest ids");
    }
}
