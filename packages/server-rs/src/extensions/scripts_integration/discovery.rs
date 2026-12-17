//! Discovery and automatic update following for panels bundled by active OpenCode integrations.

use std::{collections::HashSet, time::Duration};

use futures_util::future::join_all;
use serde_json::{Value, json};

use super::super::scripts::{self, Record, valid_integration_id};
use super::{bundle_allowed_for_plugin, parse_panel_bundle, read_json_bounded};
use crate::{
    Shared,
    auth::Principal,
    plugin_controls::{
        engine,
        snapshot::{ControlLocation, RuntimeState},
    },
};

// As many as the store holds panels, so a follow-up never leaves an installed one out.
const MAX_INTEGRATION_PROBES: usize = 32;
const BUNDLE_PROBE_TIMEOUT: Duration = Duration::from_secs(4);

/// Discovers Rune panel bundles advertised by active OpenCode integrations.
pub(in crate::extensions) async fn discover_integration_panels(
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
pub(in crate::extensions) async fn follow_integration_panels(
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
    let Ok(Ok(installed)) = tokio::task::spawn_blocking(move || scripts::installed(&store)).await else {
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
                if session.is_cancelled() { Ok(()) } else { scripts::follow(&store, update, &seen) }
            };
            // Only a store lock held by another write is worth another try; anything else ends it.
            match tokio::task::spawn_blocking(write).await {
                Ok(Err(failure)) if failure == scripts::BUSY => {}
                _ => break,
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }
}

/// Whether `update`, shipped by `rpc_id`, may replace the installed `current` without a new review:
/// that exact plugin's own panel, from the same author and repository, newer, runnable by the store,
/// and asking for no new permission.
pub(super) fn may_follow(rpc_id: &str, current: &Record, update: &Record) -> bool {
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
        && scripts::runnable(update)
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
            } else if entry.features.rpc == Some(true) && super::super::script_plugin_data::valid_plugin_id(raw_id) {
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
