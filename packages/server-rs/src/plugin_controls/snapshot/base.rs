use std::collections::HashMap;

use axum::http::StatusCode as Status;
use serde_json::Value;

use crate::{fs_util::node_path::Style, opencode_settings::fail, subagent_depth::Fail};

use super::super::{
    discovery::{discovery_entrypoint_shape, escapes, file_url_to_path, match_managed_desktop_plugins},
    doc::{PluginConfigEntry, normalize_plugin_entries},
    order::valid_plugin_id,
    spec::git_plugin_revision,
};
use super::{
    ConfigDocumentView, ConfigScope, EvalContext, Overlay, PackageVersionInfo, RuntimeEntry, RuntimeFeatures,
    RuntimeSource, RuntimeState, SnapshotBase,
};

pub(in crate::plugin_controls) fn discovery_folders(entries: &[Value], style: Style) -> Vec<String> {
    let mut out = Vec::new();
    for entry in entries {
        if entry["type"] == "directory"
            && let Some(path) = entry["path"].as_str()
        {
            out.push(style.join(path, "plugin"));
            out.push(style.join(path, "plugins"));
        }
    }
    out
}

pub(in crate::plugin_controls) fn discovery_child(style: Style, folders: &[String], file: &str) -> Option<String> {
    for folder in folders {
        let relative = style.relative(folder, file);
        if relative.is_empty() || escapes(style, &relative) {
            continue;
        }
        let first = relative.split(['/', '\\']).next().unwrap_or("");
        let child = style.join(folder, first);
        if discovery_entrypoint_shape(style, &child, file) {
            return Some(child);
        }
    }
    None
}

pub(in crate::plugin_controls) fn configured_local_target(
    style: Style,
    location_dir: &str,
    document_path: Option<&str>,
    target: &str,
) -> Option<String> {
    if target.starts_with("file://") {
        return file_url_to_path(target, style);
    }
    if target.starts_with("./") || target.starts_with("../") {
        let base = document_path.map(|p| style.dirname(p)).unwrap_or_else(|| location_dir.to_owned());
        return Some(style.join(&base, target));
    }
    style.is_absolute(target).then(|| target.to_owned())
}

fn source_detail(source: &RuntimeSource) -> &str {
    match source {
        RuntimeSource::Package { target, .. } => target,
        RuntimeSource::Local { path } => path,
        RuntimeSource::Builtin => "builtin",
        RuntimeSource::Sdk => "sdk",
    }
}

fn normalize_runtime_source(
    source: &Value,
    package_versions: &HashMap<String, PackageVersionInfo>,
) -> Result<RuntimeSource, Fail> {
    let invalid = || fail(Status::SERVICE_UNAVAILABLE, "OpenCode returned an invalid plugin source");
    let obj = source.as_object().ok_or_else(invalid)?;
    match obj.get("type").and_then(Value::as_str) {
        Some("builtin") => Ok(RuntimeSource::Builtin),
        Some("sdk") => Ok(RuntimeSource::Sdk),
        Some("local") => {
            let path = obj.get("path").and_then(Value::as_str).filter(|s| !s.is_empty()).ok_or_else(invalid)?;
            Ok(RuntimeSource::Local { path: path.to_owned() })
        }
        Some("package") => {
            let target = obj.get("target").and_then(Value::as_str).filter(|s| !s.is_empty()).ok_or_else(invalid)?;
            let raw_version = obj.get("version").and_then(Value::as_str);
            let revision = git_plugin_revision(target, raw_version).map(str::to_owned);
            let version = if let Some(ref rev) = revision {
                let installed = package_versions.get(target);
                Some(match installed {
                    Some(info) if info.revision == *rev => info.version.clone(),
                    _ => rev[..rev.len().min(7)].to_owned(),
                })
            } else {
                raw_version.map(str::to_owned)
            };
            let outdated = (obj.get("outdated") == Some(&Value::Bool(true))).then_some(true);
            let updating = (obj.get("updating") == Some(&Value::Bool(true))).then_some(true);
            Ok(RuntimeSource::Package { target: target.to_owned(), version, revision, outdated, updating })
        }
        _ => Err(invalid()),
    }
}

fn normalize_runtime_entry(
    plugin: &Value,
    index: usize,
    package_versions: &HashMap<String, PackageVersionInfo>,
) -> Result<RuntimeEntry, Fail> {
    let invalid = || fail(Status::SERVICE_UNAVAILABLE, "OpenCode returned an invalid plugin inventory");
    let obj = plugin.as_object().ok_or_else(invalid)?;
    let state_obj = obj.get("state").and_then(Value::as_object).ok_or_else(invalid)?;
    let source = normalize_runtime_source(obj.get("source").unwrap_or(&Value::Null), package_versions)?;
    let id = obj.get("id").and_then(Value::as_str).filter(|s| valid_plugin_id(s)).map(str::to_owned);
    let features = match obj.get("features").and_then(Value::as_object) {
        Some(f) => RuntimeFeatures {
            server: (f.get("server") == Some(&Value::Bool(true))).then_some(true),
            tui: (f.get("tui") == Some(&Value::Bool(true))).then_some(true),
            rpc: (f.get("rpc") == Some(&Value::Bool(true))).then_some(true),
            gui: (f.get("gui") == Some(&Value::Bool(true))).then_some(true),
        },
        None => RuntimeFeatures::default(),
    };
    let state = match state_obj.get("status").and_then(Value::as_str) {
        Some("active") => RuntimeState::Active,
        Some("failed") => {
            let error = state_obj.get("error").and_then(Value::as_str).ok_or_else(invalid)?.to_owned();
            let reference = state_obj.get("ref").and_then(Value::as_str).map(str::to_owned);
            RuntimeState::Failed { error, reference }
        }
        _ => return Err(invalid()),
    };
    let key = id.clone().unwrap_or_else(|| {
        let kind = match &source {
            RuntimeSource::Builtin => "builtin",
            RuntimeSource::Sdk => "sdk",
            RuntimeSource::Local { .. } => "local",
            RuntimeSource::Package { .. } => "package",
        };
        format!("{kind}:{}:{index}", source_detail(&source))
    });
    Ok(RuntimeEntry { key, managed_by: None, id, source, features, state })
}

fn classify_scope(ctx: &EvalContext<'_>, service_path: Option<&str>) -> ConfigScope {
    let Some(service_path) = service_path else { return ConfigScope::Virtual };
    let parent = ctx.style.dirname(service_path);
    if ctx.style.same(&parent, ctx.global_dir) {
        return ConfigScope::Global;
    }
    let config_root = if ctx.style.basename(&parent) == ".opencode" { ctx.style.dirname(&parent) } else { parent };
    if ctx.style.contains(&config_root, &ctx.location.directory) { ConfigScope::Project } else { ConfigScope::Other }
}

pub(in crate::plugin_controls) fn config_documents(ctx: &EvalContext<'_>) -> (Vec<ConfigDocumentView>, Vec<f64>) {
    let mut raw: Vec<(f64, Option<String>, ConfigScope, Vec<PluginConfigEntry>)> = Vec::new();
    for (source_order, entry) in ctx.entries.iter().enumerate() {
        if entry["type"] != "document" {
            continue;
        }
        let service_path = entry["path"].as_str().map(str::to_owned);
        let scope = classify_scope(ctx, service_path.as_deref());
        let plugins = normalize_plugin_entries(entry.get("info").and_then(|i| i.get("plugins")));
        raw.push((source_order as f64, service_path, scope, plugins));
    }
    raw.sort_by(|a, b| a.0.total_cmp(&b.0));
    let source_orders = raw.iter().map(|r| r.0).collect();
    let documents = raw
        .into_iter()
        .enumerate()
        .map(|(order, (_, path, scope, plugins))| ConfigDocumentView { path, scope, plugins, order })
        .collect();
    (documents, source_orders)
}

pub(super) fn apply_overlay(
    base: &SnapshotBase,
    ctx: &EvalContext<'_>,
    overlay: &Overlay<'_>,
) -> Vec<ConfigDocumentView> {
    if base.documents.iter().any(|d| d.path.as_deref().is_some_and(|p| ctx.style.same(p, overlay.service_path))) {
        return base
            .documents
            .iter()
            .map(|doc| {
                if doc.path.as_deref().is_some_and(|p| ctx.style.same(p, overlay.service_path)) {
                    ConfigDocumentView {
                        path: doc.path.clone(),
                        scope: overlay.scope.into(),
                        plugins: overlay.plugins.to_vec(),
                        order: doc.order,
                    }
                } else {
                    doc.clone()
                }
            })
            .collect();
    }
    let overlay_dir = ctx.style.dirname(overlay.service_path);
    let mut target_dir_order: Option<f64> = None;
    let mut last_physical: f64 = -1.0;
    for (idx, entry) in ctx.entries.iter().enumerate() {
        if entry["type"] == "directory" && entry["path"].as_str().is_some_and(|p| ctx.style.same(p, &overlay_dir)) {
            target_dir_order = Some(idx as f64);
        }
        if entry["path"].is_string() {
            last_physical = idx as f64;
        }
    }
    let overlay_source_order = target_dir_order.map_or(last_physical + 0.5, |d| d - 0.5);
    let insert_at = base.source_orders.iter().filter(|&&o| o < overlay_source_order).count();
    let mut out = Vec::with_capacity(base.documents.len() + 1);
    out.extend(base.documents[..insert_at].iter().cloned());
    out.push(ConfigDocumentView {
        path: Some(overlay.service_path.to_owned()),
        scope: overlay.scope.into(),
        plugins: overlay.plugins.to_vec(),
        order: insert_at,
    });
    for doc in &base.documents[insert_at..] {
        let mut shifted = doc.clone();
        shifted.order += 1;
        out.push(shifted);
    }
    out
}

pub(in crate::plugin_controls) fn snapshot_base(ctx: &EvalContext<'_>) -> Result<SnapshotBase, Fail> {
    let mut runtime = Vec::with_capacity(ctx.runtime.len());
    for (index, entry) in ctx.runtime.iter().enumerate() {
        let mut item = normalize_runtime_entry(entry, index, ctx.package_versions)?;
        if let RuntimeSource::Local { ref path } = item.source
            && match_managed_desktop_plugins(ctx.managed_plugins, path, ctx.style).is_match()
        {
            item.managed_by = Some("codenomad");
        }
        runtime.push(item);
    }
    let mut runtime_source_ids = HashMap::new();
    let mut runtime_by_id = HashMap::new();
    for entry in &runtime {
        let Some(ref id) = entry.id else { continue };
        runtime_by_id.entry(id.clone()).or_insert_with(|| entry.clone());
        if let RuntimeSource::Package { ref target, .. } = entry.source {
            runtime_source_ids.insert(target.clone(), id.clone());
        }
    }
    let (documents, source_orders) = config_documents(ctx);
    Ok(SnapshotBase { runtime, runtime_source_ids, runtime_by_id, documents, source_orders })
}
