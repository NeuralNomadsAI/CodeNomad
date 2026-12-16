//! Core `PluginControls` async engine (`opencode/plugin-controls.ts`): context acquisition,
//! snapshot assembly with HMAC-SHA256 revisions, activation rule mutations, and multi-document
//! prepared commits with atomic workspace + connection locking.

mod mutate;
mod pin;

use std::{
    collections::{HashMap, HashSet},
    path::Path,
    sync::Arc,
    time::Duration,
};

use axum::http::{Method, StatusCode as Status};
use serde_json::{Value, json};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

pub(super) use mutate::{
    ActivationMutationRequest, COMMIT_ABORTED, COMMIT_ADMITTED, COMMIT_PENDING, EditTarget,
    edit_config_document_cancellable, edit_plugin_documents, mutate,
};
use pin::document_revision;
pub(crate) use pin::{
    LocationPin, PinnedLocation, PinnedTarget, capture_location_pin, pin_still_live, pin_still_live_sync,
};

use super::{
    discovery::{
        ManagedDesktopPlugin, declared_entrypoint_of, discovery_entrypoint_of, discovery_loaders,
        read_managed_desktop_plugins, reporting_entries, resolve_inventory_item,
    },
    doc::{PluginConfigEntry, document_plugins, normalize_plugin_entries},
    snapshot::{
        ControlLocation, EvalContext, LocalIdentity, PackageVersionInfo, ResolvedTarget, Snapshot, config_documents,
        configured_local_target, discovery_child, discovery_folders, evaluate_documents, snapshot_base,
    },
    spec::{git_plugin_revision, is_hex_revision},
};
use crate::{
    App, Workspace,
    fs_util::node_path::Style,
    opencode::Endpoint,
    opencode_settings::{Scope, assert_current, fail, has_control_chars, native_get},
    subagent_depth::{Fail, document::Document, fs, resolve_targets, rules},
    worktrees::ownership,
};

const ACQUIRE_TIMEOUT: Duration = Duration::from_secs(15);
const PLUGIN_VERSIONS_RPC_ID: &str = "codenomad.plugin-versions";

pub(super) struct ReadContext {
    pub(super) workspace: Workspace,
    pub(super) endpoint: Arc<Endpoint>,
    pub(super) entries: Vec<Value>,
    pub(super) runtime: Vec<Value>,
    pub(super) location: ControlLocation,
    pub(super) location_pin: LocationPin,
    pub(super) style: Style,
    pub(super) global_dir: String,
    pub(super) targets: Vec<ResolvedTarget>,
    pub(super) managed_plugins: Vec<ManagedDesktopPlugin>,
    pub(super) package_versions: HashMap<String, PackageVersionInfo>,
    pub(super) existing_entrypoints: Option<HashSet<String>>,
    pub(super) discovery_loaders: Option<Vec<Vec<String>>>,
    pub(super) local_identities: HashMap<String, LocalIdentity>,
}

impl ReadContext {
    pub(super) fn eval_ctx(&self) -> EvalContext<'_> {
        EvalContext {
            location: &self.location,
            entries: &self.entries,
            runtime: &self.runtime,
            style: self.style,
            global_dir: &self.global_dir,
            targets: &self.targets,
            managed_plugins: &self.managed_plugins,
            package_versions: &self.package_versions,
            existing_entrypoints: self.existing_entrypoints.as_ref(),
            discovery_loaders: self.discovery_loaders.as_deref(),
            local_identities: &self.local_identities,
        }
    }
}

fn check_cancelled(cancel: Option<&CancellationToken>) -> Result<(), Fail> {
    if cancel.is_some_and(CancellationToken::is_cancelled) {
        return Err(fail(Status::SERVICE_UNAVAILABLE, "OpenCode did not answer in time"));
    }
    Ok(())
}

/// Resolves an owned service directory without spawning `git rev-parse` for the unused checkout
/// path when `directory` is already the canonical workspace root (`worktrees::ownership::resolve`).
async fn resolve_owned_directory(app: &App, workspace: &Workspace, directory: &str) -> Option<String> {
    if !crate::fs_util::paths::admits_scoped_for(&app.scope, &workspace.path, directory) {
        return None;
    }
    let dir = directory.to_owned();
    let root = workspace.path.clone();
    let scope = app.scope.clone();
    let is_root = tokio::task::spawn_blocking(move || {
        let target =
            crate::bench::checked_fixture_path(Path::new(&dir)).and_then(crate::fs_util::paths::canonicalize).ok()?;
        if !target.starts_with(&scope) {
            return Some(false);
        }
        (target == root && crate::fs_util::paths::canonicalize(&root).ok().as_ref() == Some(&root)).then_some(true)
    })
    .await
    .ok()
    .flatten();
    match is_root {
        Some(true) => Some(workspace.path.to_string_lossy().into_owned()),
        Some(false) => None,
        None => ownership::resolve(app, workspace, directory).await.map(|owned| owned.directory),
    }
}

async fn native_get_cancellable(
    app: &App,
    endpoint: &Endpoint,
    path: &str,
    query: &[(&str, &str)],
    timeout: Duration,
    max_bytes: usize,
    cancel: Option<&CancellationToken>,
) -> Result<Value, ()> {
    let fut = native_get(app, endpoint, path, query, timeout, max_bytes);
    match cancel {
        Some(tok) => tokio::select! {
            biased;
            _ = tok.cancelled() => Err(()),
            res = fut => res,
        },
        None => fut.await,
    }
}

async fn fetch_package_versions(
    app: &App,
    endpoint: &Endpoint,
    location_dir: &str,
    cancel: Option<&CancellationToken>,
) -> HashMap<String, PackageVersionInfo> {
    let mut map = HashMap::new();
    let Ok(url) = endpoint.url.join(&format!("/api/rpc/{PLUGIN_VERSIONS_RPC_ID}/list")) else { return map };
    let req = app
        .native
        .client
        .request(Method::POST, url)
        .basic_auth("opencode", Some(&endpoint.password))
        .query(&[("location[directory]", location_dir)])
        .json(&json!({ "input": {} }))
        .timeout(Duration::from_millis(2500))
        .send();
    let response = match cancel {
        Some(tok) => tokio::select! {
            biased;
            _ = tok.cancelled() => return map,
            res = req => match res { Ok(r) => r, Err(_) => return map },
        },
        None => match req.await {
            Ok(r) => r,
            Err(_) => return map,
        },
    };
    if !response.status().is_success() {
        return map;
    }
    let Ok(body) = crate::opencode::read_json(response, 1024 * 1024).await else { return map };
    let Some(items) = body.get("output").and_then(Value::as_array) else { return map };
    if items.len() > 64 {
        return map;
    }
    for item in items {
        let Some(obj) = item.as_object().filter(|o| o.len() == 3) else { return HashMap::new() };
        let Some(target) = obj.get("target").and_then(Value::as_str).filter(|s| {
            let n = s.encode_utf16().count();
            (1..=4096).contains(&n)
        }) else {
            return HashMap::new();
        };
        let Some(revision) = obj.get("revision").and_then(Value::as_str).filter(|s| is_hex_revision(s)) else {
            return HashMap::new();
        };
        let Some(version) = obj.get("version").and_then(Value::as_str).filter(|s| {
            let n = s.encode_utf16().count();
            (1..=256).contains(&n) && *s == crate::shared::js_trim(s) && !has_control_chars(s)
        }) else {
            return HashMap::new();
        };
        map.insert(
            target.to_owned(),
            PackageVersionInfo { revision: revision.to_owned(), version: version.to_owned() },
        );
    }
    map
}

async fn resolve_local_identities(
    entries: &[Value],
    runtime: &[Value],
    location_dir: &str,
    style: Style,
) -> HashMap<String, LocalIdentity> {
    let mut targets = HashSet::new();
    for entry in entries {
        if entry["type"] != "document" {
            continue;
        }
        let doc_path = entry["path"].as_str();
        for plugin in normalize_plugin_entries(entry.get("info").and_then(|i| i.get("plugins"))) {
            let raw_target = match plugin {
                PluginConfigEntry::Str(ref s) if !s.starts_with('-') => Some(s.as_str()),
                PluginConfigEntry::Obj { ref package, .. } => Some(package.as_str()),
                _ => None,
            };
            if let Some(t) = raw_target
                && let Some(local) = configured_local_target(style, location_dir, doc_path, t)
            {
                targets.insert(local);
            }
        }
    }
    if targets.is_empty() {
        return HashMap::new();
    }
    let runtime_local: Vec<(String, String)> = runtime
        .iter()
        .filter_map(|e| {
            let id = e["id"].as_str()?.to_owned();
            if e["source"]["type"] != "local" {
                return None;
            }
            let path = e["source"]["path"].as_str()?.to_owned();
            Some((id, path))
        })
        .collect();

    tokio::task::spawn_blocking(move || {
        let inventory: Vec<_> =
            runtime_local.into_iter().filter_map(|(id, service)| resolve_inventory_item(id, service)).collect();
        let mut identities = HashMap::new();
        for target in targets {
            let Some(Some(selected)) = declared_entrypoint_of(Path::new(&target)) else { continue };
            let reporting = reporting_entries(&selected, &inventory);
            let unique_ids: HashSet<&str> = reporting.iter().map(|e| e.id.as_str()).collect();
            if unique_ids.len() == 1
                && let Some(&id) = unique_ids.iter().next()
            {
                identities.insert(
                    target,
                    LocalIdentity {
                        id: id.to_owned(),
                        paths: reporting.into_iter().map(|e| e.service.clone()).collect(),
                    },
                );
            }
        }
        identities
    })
    .await
    .unwrap_or_default()
}

pub(super) struct TargetsContext {
    pub(super) workspace: Workspace,
    pub(super) endpoint: Arc<Endpoint>,
    pub(super) location: ControlLocation,
    pub(super) location_pin: LocationPin,
    pub(super) targets: Vec<ResolvedTarget>,
}

async fn acquire_pinned_location(
    app: &App,
    workspace_id: &str,
    input: &ControlLocation,
    principal: Option<&CancellationToken>,
    cancel: Option<&CancellationToken>,
) -> Result<(Workspace, Arc<Endpoint>, ControlLocation, LocationPin), Fail> {
    check_cancelled(cancel)?;
    let workspace = app.workspace(workspace_id).map_err(|_| fail(Status::NOT_FOUND, "Workspace not found"))?;
    let directory = crate::shared::js_trim(&input.directory).to_owned();
    let ws_selector = input.workspace_id.as_deref().map(|s| crate::shared::js_trim(s).to_owned());
    if directory.is_empty() || directory.contains('\0') || ws_selector.as_deref().is_some_and(str::is_empty) {
        return Err(fail(Status::UNPROCESSABLE_ENTITY, "Invalid OpenCode location"));
    }
    if workspace.status != "ready" {
        return Err(fail(Status::SERVICE_UNAVAILABLE, "OpenCode service is unavailable"));
    }
    let endpoint = match cancel {
        Some(tok) => tokio::select! {
            biased;
            _ = tok.cancelled() => return Err(fail(Status::SERVICE_UNAVAILABLE, "OpenCode did not answer in time")),
            res = app.native.acquire(Instant::now() + ACQUIRE_TIMEOUT) => {
                res.map_err(|_| fail(Status::SERVICE_UNAVAILABLE, "OpenCode service is unavailable"))?
            }
        },
        None => app
            .native
            .acquire(Instant::now() + ACQUIRE_TIMEOUT)
            .await
            .map_err(|_| fail(Status::SERVICE_UNAVAILABLE, "OpenCode service is unavailable"))?,
    };
    assert_current(app, &endpoint, &workspace, principal)?;

    let foreign = fail(Status::FORBIDDEN, "Location is not owned by this workspace");
    // OpenCode V2 identifies locations by directory; a retired `workspaceID` selector or an
    // unrepresentable UTF-16 directory is never owned.
    if ws_selector.is_some() || input.unrepresentable_workspace_id || input.unrepresentable_directory {
        return Err(foreign);
    }
    let location_dir = resolve_owned_directory(app, &workspace, &directory).await.ok_or(foreign.clone())?;
    let location = ControlLocation::new(location_dir, None);
    // Pin root and target physical identities BEFORE native `/api/config` & `/api/plugin` reads,
    // refusing redirected paths and re-confirming ownership while the captured pin stays live.
    let location_pin = capture_location_pin(&workspace, &location.directory).await.ok_or(foreign.clone())?;
    if resolve_owned_directory(app, &workspace, &location.directory).await.as_deref()
        != Some(location.directory.as_str())
        || !pin_still_live(&workspace, &location.directory, &location_pin).await
    {
        return Err(foreign);
    }
    check_cancelled(cancel)?;
    assert_current(app, &endpoint, &workspace, principal)?;
    Ok((workspace, endpoint, location, location_pin))
}

/// Lightweight target resolution for `POST /plugin-sources` under the write queue: avoids
/// re-fetching `/api/plugin`, hashing managed bundles, or calling the display versions RPC.
pub(super) async fn read_targets_context(
    app: &App,
    workspace_id: &str,
    input: &ControlLocation,
    principal: Option<&CancellationToken>,
    cancel: Option<&CancellationToken>,
) -> Result<TargetsContext, Fail> {
    let (workspace, endpoint, location, location_pin) =
        acquire_pinned_location(app, workspace_id, input, principal, cancel).await?;
    let query = [("location[directory]", location.directory.as_str())];
    let config = native_get_cancellable(
        app,
        &endpoint,
        "/api/config",
        &query,
        Duration::from_secs(12),
        16 * 1024 * 1024,
        cancel,
    )
    .await;
    check_cancelled(cancel)?;
    assert_current(app, &endpoint, &workspace, principal)?;
    if !pin_still_live(&workspace, &location.directory, &location_pin).await {
        return Err(fail(Status::FORBIDDEN, "Location is not owned by this workspace"));
    }
    let Ok(Value::Array(entries)) = config else {
        return Err(fail(Status::SERVICE_UNAVAILABLE, "Unable to read OpenCode plugin configuration"));
    };
    let style = Style::host();
    let global_dir = entries
        .iter()
        .find(|e| e["type"] == "directory")
        .and_then(rules::path_of)
        .filter(|g| style.valid_absolute(g))
        .ok_or(fail(Status::SERVICE_UNAVAILABLE, "OpenCode did not report its global configuration directory"))?
        .to_owned();
    if !style.valid_absolute(&location.directory) {
        return Err(fail(Status::UNPROCESSABLE_ENTITY, "OpenCode location directory is invalid"));
    }
    let p_copy = location.directory.clone();
    let raw_targets =
        tokio::task::spawn_blocking(move || resolve_targets(style, &global_dir, &p_copy, &entries, false))
            .await
            .map_err(|_| Fail::Generic)??;
    let targets: Vec<ResolvedTarget> = raw_targets
        .into_iter()
        .map(|t| ResolvedTarget {
            scope: if t.project { Scope::Project } else { Scope::Global },
            path: t.path,
            io_path: t.io,
            requested_io_path: t.requested_io,
            exists: t.exists,
        })
        .collect();
    check_cancelled(cancel)?;
    assert_current(app, &endpoint, &workspace, principal)?;
    Ok(TargetsContext { workspace, endpoint, location, location_pin, targets })
}

pub(super) async fn read_context(
    app: &App,
    workspace_id: &str,
    input: &ControlLocation,
    principal: Option<&CancellationToken>,
    cancel: Option<&CancellationToken>,
) -> Result<ReadContext, Fail> {
    read_context_with_versions(app, workspace_id, input, principal, cancel, true).await
}

pub(super) async fn read_context_with_versions(
    app: &App,
    workspace_id: &str,
    input: &ControlLocation,
    principal: Option<&CancellationToken>,
    cancel: Option<&CancellationToken>,
    include_versions: bool,
) -> Result<ReadContext, Fail> {
    let (workspace, endpoint, location, location_pin) =
        acquire_pinned_location(app, workspace_id, input, principal, cancel).await?;
    let foreign = fail(Status::FORBIDDEN, "Location is not owned by this workspace");

    let query = [("location[directory]", location.directory.as_str())];
    let (config, plugin) = tokio::join!(
        native_get_cancellable(
            app,
            &endpoint,
            "/api/config",
            &query,
            Duration::from_secs(12),
            16 * 1024 * 1024,
            cancel
        ),
        native_get_cancellable(
            app,
            &endpoint,
            "/api/plugin",
            &query,
            Duration::from_secs(12),
            16 * 1024 * 1024,
            cancel
        ),
    );
    check_cancelled(cancel)?;
    assert_current(app, &endpoint, &workspace, principal)?;
    if !pin_still_live(&workspace, &location.directory, &location_pin).await {
        return Err(foreign);
    }
    let (entries, runtime) = match (config, plugin) {
        (Ok(Value::Array(entries)), Ok(p)) if p["data"].is_array() => {
            (entries, p["data"].as_array().cloned().unwrap_or_default())
        }
        _ => return Err(fail(Status::SERVICE_UNAVAILABLE, "Unable to read OpenCode plugin configuration")),
    };

    let style = Style::host();
    let global_dir = entries
        .iter()
        .find(|e| e["type"] == "directory")
        .and_then(rules::path_of)
        .filter(|g| style.valid_absolute(g))
        .ok_or(fail(Status::SERVICE_UNAVAILABLE, "OpenCode did not report its global configuration directory"))?
        .to_owned();
    if !style.valid_absolute(&location.directory) {
        return Err(fail(Status::UNPROCESSABLE_ENTITY, "OpenCode location directory is invalid"));
    }

    let needs_versions = include_versions
        && runtime.iter().any(|entry| {
            entry["source"]["type"] == "package"
                && entry["source"]["target"]
                    .as_str()
                    .is_some_and(|t| git_plugin_revision(t, entry["source"]["version"].as_str()).is_some())
        });
    let (g_copy, p_copy, e_copy) = (global_dir.clone(), location.directory.clone(), entries.clone());
    let g_managed = global_dir.clone();
    let (raw_targets, managed_plugins, package_versions, local_identities) = tokio::join!(
        tokio::task::spawn_blocking(move || resolve_targets(style, &g_copy, &p_copy, &e_copy, false)),
        tokio::task::spawn_blocking(move || read_managed_desktop_plugins(&g_managed, style)),
        async {
            if needs_versions {
                fetch_package_versions(app, &endpoint, &location.directory, cancel).await
            } else {
                HashMap::new()
            }
        },
        resolve_local_identities(&entries, &runtime, &location.directory, style),
    );
    let raw_targets = raw_targets.map_err(|_| Fail::Generic)??;
    let targets: Vec<ResolvedTarget> = raw_targets
        .into_iter()
        .map(|t| ResolvedTarget {
            scope: if t.project { Scope::Project } else { Scope::Global },
            path: t.path,
            io_path: t.io,
            requested_io_path: t.requested_io,
            exists: t.exists,
        })
        .collect();
    let managed_plugins = managed_plugins.unwrap_or_default();
    check_cancelled(cancel)?;
    assert_current(app, &endpoint, &workspace, principal)?;

    Ok(ReadContext {
        workspace,
        endpoint,
        entries,
        runtime,
        location,
        location_pin,
        style,
        global_dir,
        targets,
        managed_plugins,
        package_versions,
        existing_entrypoints: None,
        discovery_loaders: None,
        local_identities,
    })
}

async fn verify_discovered_entrypoints(
    app: &App,
    ctx: &mut ReadContext,
    principal: Option<&CancellationToken>,
) -> Result<(), Fail> {
    let folders = discovery_folders(&ctx.entries, ctx.style);
    let style = ctx.style;
    let reported: Vec<String> = ctx
        .runtime
        .iter()
        .filter_map(|e| {
            (e["source"]["type"] == "local").then(|| e["source"]["path"].as_str().map(str::to_owned)).flatten()
        })
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let existing = tokio::task::spawn_blocking(move || {
        let mut set = HashSet::new();
        for file in reported {
            let Some(child) = discovery_child(style, &folders, &file) else { continue };
            let Some(Some(selected)) = discovery_entrypoint_of(Path::new(&child)) else { continue };
            let file_path = Path::new(&file);
            if crate::bench::checked_fixture_path(file_path).is_err() {
                continue;
            }
            let same = selected == file_path
                || (crate::fs_util::paths::canonicalize(&selected)
                    .ok()
                    .is_some_and(|s| crate::fs_util::paths::canonicalize(file_path).ok() == Some(s)));
            if same {
                set.insert(file);
            }
        }
        set
    })
    .await
    .unwrap_or_default();
    assert_current(app, &ctx.endpoint, &ctx.workspace, principal)?;
    ctx.existing_entrypoints = Some(existing);
    Ok(())
}

async fn compute_discovery_loaders(ctx: &ReadContext) -> Option<Vec<Vec<String>>> {
    let folders = discovery_folders(&ctx.entries, ctx.style);
    let style = ctx.style;
    let managed = ctx.managed_plugins.clone();
    let runtime_local: Vec<(String, String)> = ctx
        .runtime
        .iter()
        .filter_map(|e| {
            let id = e["id"].as_str()?.to_owned();
            if e["source"]["type"] != "local" {
                return None;
            }
            let path = e["source"]["path"].as_str()?.to_owned();
            Some((id, path))
        })
        .collect();
    tokio::task::spawn_blocking(move || {
        let inventory: Vec<_> =
            runtime_local.into_iter().filter_map(|(id, service)| resolve_inventory_item(id, service)).collect();
        discovery_loaders(&folders, &inventory, &managed, style)
    })
    .await
    .ok()
    .flatten()
}

/// `PluginControls.read`: `GET /api/workspaces/:id/plugin-controls`.
pub(crate) async fn read(
    app: &App,
    workspace_id: &str,
    location: &ControlLocation,
    principal: Option<&CancellationToken>,
    cancel: Option<&CancellationToken>,
) -> Result<Snapshot, Fail> {
    read_bound(app, workspace_id, location, principal, cancel).await.map(|(snapshot, _, _, _)| snapshot)
}

/// `PluginControls.read` returning the bound `Workspace`, `Endpoint` and pre-read `LocationPin`
/// that produced the snapshot, so integration routes re-verify the exact same connection and
/// physical directory identity after catalog waits and follow-up RPCs.
pub(crate) async fn read_bound(
    app: &App,
    workspace_id: &str,
    location: &ControlLocation,
    principal: Option<&CancellationToken>,
    cancel: Option<&CancellationToken>,
) -> Result<(Snapshot, Workspace, Arc<Endpoint>, LocationPin), Fail> {
    let mut ctx = read_context(app, workspace_id, location, principal, cancel).await?;
    let base = snapshot_base(&ctx.eval_ctx())?;
    let mut snapshot = evaluate_documents(&base, &ctx.eval_ctx(), None).snapshot;
    if snapshot.controls.iter().any(|c| c.runtime.is_none() && c.managed_by.is_none() && !c.builtin) {
        ctx.discovery_loaders = compute_discovery_loaders(&ctx).await;
        assert_current(app, &ctx.endpoint, &ctx.workspace, principal)?;
        snapshot = evaluate_documents(&base, &ctx.eval_ctx(), None).snapshot;
    }

    let (documents, _) = config_documents(&ctx.eval_ctx());
    let targets = ctx.targets.clone();
    let loaded: Vec<(ResolvedTarget, Option<Document>)> = tokio::task::spawn_blocking(move || {
        targets
            .into_iter()
            .map(|t| {
                let doc = fs::load(&t.io_path).ok();
                (t, doc)
            })
            .collect()
    })
    .await
    .unwrap_or_default();

    for (target, doc) in loaded {
        let Some(doc) = doc else { continue };
        if !doc.exists {
            continue;
        }
        let Ok(raw_plugins) = document_plugins(&doc) else { continue };
        let normalized = documents.iter().find(|d| d.path.as_deref().is_some_and(|p| ctx.style.same(p, &target.path)));
        let Some(normalized) = normalized else { continue };
        if normalized.plugins != raw_plugins {
            continue;
        }
        let rev = document_revision(workspace_id, &ctx.location, &target, &ctx.endpoint, &doc);
        if let Some(slot) = snapshot.targets.iter_mut().find(|t| t.scope == target.scope.as_str()) {
            slot.expected_revision = Some(rev);
        }
    }
    assert_current(app, &ctx.endpoint, &ctx.workspace, principal)?;
    check_cancelled(cancel)?;
    if !pin_still_live(&ctx.workspace, &ctx.location.directory, &ctx.location_pin).await {
        return Err(fail(Status::FORBIDDEN, "Location is not owned by this workspace"));
    }
    check_cancelled(cancel)?;
    assert_current(app, &ctx.endpoint, &ctx.workspace, principal)?;
    Ok((snapshot, ctx.workspace, ctx.endpoint, ctx.location_pin))
}

/// Single-pass snapshot + raw writable target documents read for `sources::add`.
pub(super) async fn read_for_source_add(
    app: &App,
    workspace_id: &str,
    location: &ControlLocation,
    principal: Option<&CancellationToken>,
    cancel: Option<&CancellationToken>,
) -> Result<(Snapshot, Vec<(ResolvedTarget, Document, Vec<PluginConfigEntry>)>), Fail> {
    let ctx = read_context_with_versions(app, workspace_id, location, principal, cancel, false).await?;
    let base = snapshot_base(&ctx.eval_ctx())?;
    let snapshot = evaluate_documents(&base, &ctx.eval_ctx(), None).snapshot;
    let targets = ctx.targets.clone();
    let docs = tokio::task::spawn_blocking(move || {
        targets
            .into_iter()
            .map(|t| {
                let d = fs::load(&t.io_path)?;
                let plugins = document_plugins(&d)?;
                Ok((t, d, plugins))
            })
            .collect::<Result<Vec<_>, crate::subagent_depth::document::DocError>>()
    })
    .await
    .map_err(|_| Fail::Generic)?
    // Matches TS `readConfigDocuments`: document load/parse errors are NOT mapped to `PluginControlsError`,
    // so `routes/plugin-sources.ts` renders `500 {"error":"Plugin source update failed"}`.
    .map_err(|_| Fail::Generic)?;
    assert_current(app, &ctx.endpoint, &ctx.workspace, principal)?;
    check_cancelled(cancel)?;
    if !pin_still_live(&ctx.workspace, &ctx.location.directory, &ctx.location_pin).await {
        return Err(fail(Status::FORBIDDEN, "Location is not owned by this workspace"));
    }
    check_cancelled(cancel)?;
    assert_current(app, &ctx.endpoint, &ctx.workspace, principal)?;
    Ok((snapshot, docs))
}
