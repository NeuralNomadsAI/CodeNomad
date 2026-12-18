//! Pending questions and permissions of a workspace, from the native pending-requests plugin.
mod cache;
mod candidate;
mod plugin;
#[cfg(test)]
mod tests;

use axum::{
    Extension, Json,
    extract::{Path as Route, RawQuery, State},
    http::{StatusCode as Status, header},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use std::{path::Path, sync::atomic::Ordering::Relaxed, time::Duration};
use tokio_util::sync::CancellationToken;

use cache::warm_cache;
use candidate::{Batch, Candidate};
pub use plugin::{CODENOMAD_PLUGIN, PluginWait};
pub(super) use plugin::{PluginPollMode, await_plugin_with_mode, poll_plugin_until_mode};

use crate::{
    App, Error, Shared, Workspace, error, unavailable,
    worktrees::{fence, ownership},
};

/// `PENDING_REQUEST_SNAPSHOT_TIMEOUT_MS`, `PENDING_PLUGIN_ACTIVATION_TIMEOUT_MS` and `READINESS_WAIT_MS`.
const SNAPSHOT_TIMEOUT: Duration = Duration::from_secs(30);
/// Cold Location boot + plugin loading regularly exceeds 5 s on Windows; keep it inside the 30 s route deadline.
const PENDING_PLUGIN_ACTIVATION_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug)]
enum Refusal {
    Unavailable,
    Timeout,
}
fn refused(kind: Refusal) -> Error {
    let body = match kind {
        Refusal::Unavailable => json!({"error": "Pending requests unavailable; retain existing queues"}),
        Refusal::Timeout => json!({"error": "Pending requests unavailable; retain existing queues", "code": "timeout"}),
    };
    (Status::SERVICE_UNAVAILABLE, Json(body))
}

/// `GET /api/workspaces/:id/pending-requests?directories=…[&optionalDirectories=…]`: the pending
/// permissions and Forms of each owned directory, through the pruning plugin's snapshot RPC.
pub async fn snapshot(
    State(app): State<Shared>,
    Route(id): Route<String>,
    RawQuery(query): RawQuery,
    Extension(shutdown): Extension<CancellationToken>,
) -> Response {
    // A read waiting for plugin readiness outlives the desktop host's shutdown grace.
    let mut response = tokio::select! {
        biased;
        _ = shutdown.cancelled() => Err(error(Status::SERVICE_UNAVAILABLE, "Server is shutting down")),
        result = snapshot_response(app, id, query) => result,
    }
    .into_response();
    response.headers_mut().insert(header::CACHE_CONTROL, header::HeaderValue::from_static("no-store"));
    response
}

async fn snapshot_response(app: Shared, id: String, query: Option<String>) -> Result<Response, Error> {
    let mut parsed = app.native.url();
    parsed.set_query(query.as_deref());
    let items: Vec<(String, String)> = parsed.query_pairs().into_owned().collect();
    let list = |key: &str| items.iter().filter(|(k, _)| k == key).map(|(_, v)| v.clone()).collect::<Vec<_>>();
    let (directories, optional) = (list("directories"), list("optionalDirectories"));
    if directories.is_empty()
        || directories.len() > 64
        || optional.len() > 64
        || items.iter().any(|(k, v)| {
            !matches!(k.as_str(), "directories" | "optionalDirectories") || !(1..=4096).contains(&v.chars().count())
        })
    {
        return Err(error(Status::BAD_REQUEST, "Invalid pending request directories"));
    }
    let workspace = app.workspace(&id)?;
    let mut submitted: Vec<String> = Vec::new();
    for d in directories {
        if !submitted.contains(&d) {
            submitted.push(d);
        }
    }
    if optional.iter().any(|d| !submitted.contains(d)) {
        return Err(error(Status::BAD_REQUEST, "Invalid optional pending request directories"));
    }
    if submitted.iter().any(|directory| crate::bench::checked_fixture_path(Path::new(directory)).is_err()) {
        return Err(error(Status::FORBIDDEN, "Pending request directory is outside the private fixture root"));
    }
    if !crate::worktrees::exact_root_supported(&app, &workspace).await? {
        return Ok(unavailable());
    }
    let deadline = tokio::time::Instant::now() + SNAPSHOT_TIMEOUT;
    match tokio::time::timeout_at(deadline, read(&app, &id, &workspace, &submitted, &optional, deadline)).await {
        Ok(Ok(body)) => Ok(Json(body).into_response()),
        Ok(Err(Ok(response))) => Ok(response),
        Ok(Err(Err(kind))) => Err(refused(kind)),
        Err(_) => Err(refused(Refusal::Timeout)),
    }
}

/// The checked read; `Err(Ok)` is a refusal with its own body, `Err(Err)` a 503.
async fn read(
    app: &App,
    id: &str,
    workspace: &Workspace,
    submitted: &[String],
    optional: &[String],
    deadline: tokio::time::Instant,
) -> Result<Value, Result<Response, Refusal>> {
    let bootstrap = workspace.location["directory"].as_str().ok_or(Err(Refusal::Unavailable))?.to_owned();
    let placement = same_file::Handle::from_path(&workspace.path).map_err(|_| Err(Refusal::Unavailable))?;
    let root = ownership::resolve_registered(app, workspace, &workspace.path.to_string_lossy())
        .await
        .ok_or(Err(Refusal::Unavailable))?;
    let root_fence = fence::identity(&root.checkout);
    let root_display = fence::capture_display(&root_fence);
    let batch = Batch { app, workspace, root: root.directory.clone(), common: Default::default() };
    let assert_origin = || async {
        if !Path::new(&bootstrap).is_absolute()
            || ownership::resolve_registered(app, workspace, &bootstrap).await.map(|o| o.directory)
                != Some(root.directory.clone())
        {
            return Err(Err(Refusal::Unavailable));
        }
        Ok(())
    };
    assert_origin().await?;
    let endpoint = app.native.endpoint().ok_or(Err(Refusal::Unavailable))?;
    let current = || {
        if !app.native.endpoint().is_some_and(|now| std::sync::Arc::ptr_eq(&now, &endpoint)) {
            return false;
        }
        app.workspace(id).is_ok_and(|w| {
            w.id == workspace.id
                && w.path == workspace.path
                && w.location["directory"] == bootstrap.as_str()
                && same_file::Handle::from_path(&w.path).is_ok_and(|h| h == placement)
        }) && root_display.load(Relaxed)
            && !fence::is_blocked(&root_fence)
    };
    if !current() {
        return Err(Err(Refusal::Unavailable));
    }
    let mut candidates = Vec::new();
    for directory in submitted {
        candidates.push((directory.clone(), batch.classify(directory, optional.contains(directory)).await));
    }
    let displays: Vec<_> = candidates.iter().map(|(_, c)| Batch::fence(c).map(fence::capture_display)).collect();
    let mut reported: Vec<Value> = Vec::new();
    for (directory, candidate) in &candidates {
        match candidate {
            Candidate::Error(reason) => {
                reported.push(json!({"directory": directory, "status": "error", "reason": reason}))
            }
            Candidate::Missing { .. } | Candidate::Outside { .. } => {
                reported.push(json!({"directory": directory, "status": "excluded"}))
            }
            Candidate::Owned { .. } => {}
        }
    }
    let resolved: Vec<&(String, Candidate)> =
        candidates.iter().filter(|(_, c)| matches!(c, Candidate::Owned { .. })).collect();
    let forbidden_response = |directories: Vec<Value>| {
        Ok((
            Status::FORBIDDEN,
            Json(json!({"error": "Directory does not belong to workspace", "directories": directories})),
        )
            .into_response())
    };
    if resolved.is_empty() && reported.iter().any(|d| d["status"] != "excluded") {
        return Err(forbidden_response(reported));
    }
    if !current() {
        return Err(Err(Refusal::Unavailable));
    }
    let revalidate = || async {
        let mut failed: Vec<(String, &'static str)> = Vec::new();
        for ((directory, candidate), display) in candidates.iter().zip(&displays) {
            let still = batch.still(directory, candidate).await;
            let deleting = Batch::deleting(candidate) || display.as_ref().is_some_and(|live| !live.load(Relaxed));
            if !still || deleting {
                failed.push((directory.clone(), if deleting { "deleting" } else { "changed" }));
            }
        }
        failed
    };
    let with_failures = |reported: &[Value], failed: &[(String, &str)]| {
        let mut out: Vec<Value> =
            reported.iter().filter(|d| !failed.iter().any(|(f, _)| d["directory"] == f.as_str())).cloned().collect();
        out.extend(failed.iter().map(|(d, reason)| json!({"directory": d, "status": "error", "reason": reason})));
        out
    };
    let select_expected = |failed: &[(String, &str)]| -> Result<Vec<String>, Result<Response, Refusal>> {
        let admitted: Vec<&String> = resolved
            .iter()
            .filter(|(d, _)| !failed.iter().any(|(f, _)| f == d))
            .map(|(_, c)| match c {
                Candidate::Owned { directory, .. } => directory,
                _ => unreachable!(),
            })
            .collect();
        if admitted.is_empty() && !failed.is_empty() {
            return Err(forbidden_response(with_failures(&reported, failed)));
        }
        let mut expected: Vec<String> = Vec::new();
        for directory in if admitted.is_empty() { vec![&root.directory] } else { admitted } {
            if !expected.contains(directory) {
                expected.push(directory.clone());
            }
        }
        Ok(expected)
    };
    let plugin_url = endpoint.url.join("/api/plugin").map_err(|_| Err(Refusal::Unavailable))?;
    let activate_bootstrap = || async {
        let mode = if crate::bundled_plugins::lifecycle::provisioning_active(&endpoint) {
            PluginPollMode::Provisioned
        } else {
            PluginPollMode::Builtin
        };
        match poll_plugin_until_mode(
            CODENOMAD_PLUGIN,
            &bootstrap,
            deadline.min(tokio::time::Instant::now() + PENDING_PLUGIN_ACTIVATION_TIMEOUT),
            mode,
            || {
                current().then(|| {
                    app.native
                        .client_for(&endpoint)
                        .get(plugin_url.clone())
                        .basic_auth("opencode", Some(&endpoint.password))
                })
            },
        )
        .await
        {
            Ok(()) => {}
            Err(PluginWait::TimedOut) => return Err(Err(Refusal::Timeout)),
            Err(PluginWait::Failed) => return Err(Err(Refusal::Unavailable)),
        }
        assert_origin().await?;
        let failed = revalidate().await;
        if !current() {
            return Err(Err(Refusal::Unavailable));
        }
        Ok((select_expected(&failed)?, failed))
    };

    let activated = !warm_cache().is_warm(&endpoint, &bootstrap);
    let (mut expected, mut activation_failed) =
        if activated { activate_bootstrap().await? } else { (select_expected(&[])?, Vec::new()) };

    let fetch_snapshot = |dirs: &[String]| {
        let payload = json!({"directories": dirs});
        let current = &current;
        let bootstrap = &bootstrap;
        let endpoint = &endpoint;
        async move {
            if !current() {
                return Err(Err(Refusal::Unavailable));
            }
            let response = app
                .native
                .rpc(endpoint, "codenomad.pending-requests/snapshot", bootstrap, &payload)
                .timeout(deadline.saturating_duration_since(tokio::time::Instant::now()))
                .send()
                .await
                .map_err(|e| Err(if e.is_timeout() { Refusal::Timeout } else { Refusal::Unavailable }))?;
            if !current() {
                return Err(Err(Refusal::Unavailable));
            }
            Ok(response)
        }
    };
    let is_absent_rpc = |response: reqwest::Response| async {
        let status = response.status();
        if status == Status::BAD_REQUEST {
            let data: Option<Value> = crate::opencode::read_json(response, 64 * 1024).await.ok();
            let absent = data.is_some_and(|d| crate::opencode::native_rpc_absent(&d, status));
            return Ok(Err(absent));
        }
        Ok(Ok(response))
    };

    let response = fetch_snapshot(&expected).await?;
    let response = match is_absent_rpc(response).await? {
        Ok(ok) => ok,
        Err(false) => return Err(Err(Refusal::Unavailable)),
        Err(true) => {
            let retried = if !activated {
                // A previously warm bootstrap may have been evicted while idle; activate once and retry.
                warm_cache().clear_warm(&endpoint, &bootstrap);
                let (next_expected, next_failed) = activate_bootstrap().await?;
                expected = next_expected;
                activation_failed = next_failed;
                let retried = fetch_snapshot(&expected).await?;
                match is_absent_rpc(retried).await? {
                    Ok(ok) => Some(ok),
                    Err(false) => return Err(Err(Refusal::Unavailable)),
                    Err(true) => None,
                }
            } else {
                None
            };
            match retried {
                Some(ok) => ok,
                None => {
                    assert_origin().await?;
                    if !current() || !crate::worktrees::exact_root_supported(app, workspace).await.unwrap_or(false) {
                        return Err(Err(Refusal::Unavailable));
                    }
                    warm_cache().mark_supported(&endpoint, false, None);
                    return Ok(json!({"supported": false}));
                }
            }
        }
    };
    let status = response.status();
    if !status.is_success() {
        return Err(Err(Refusal::Unavailable));
    }
    let body = crate::opencode::read_json(response, 4 * 1024 * 1024)
        .await
        .ok()
        .filter(crate::sessions::history::pending_valid)
        .ok_or(Err(Refusal::Unavailable))?;
    let native = &body["output"];
    let data = native["data"].as_array().ok_or(Err(Refusal::Unavailable))?;
    let covered: Vec<&str> = data.iter().filter_map(|e| e["directory"].as_str()).collect();
    let mut distinct = covered.clone();
    distinct.sort();
    distinct.dedup();
    if covered.len() != expected.len()
        || distinct.len() != expected.len()
        || covered.iter().any(|d| !expected.iter().any(|e| e == d))
        || data.iter().map(|e| e["locations"].as_array().map_or(0, Vec::len)).sum::<usize>() > 64
    {
        return Err(Err(Refusal::Unavailable));
    }
    let mut placement_failed: Vec<(String, &'static str)> = Vec::new();
    let mut ok: Vec<Value> = Vec::new();
    for entry in data {
        let directory = entry["directory"].as_str().unwrap_or_default();
        let snapshots = entry["locations"].as_array().ok_or(Err(Refusal::Unavailable))?;
        let seen: std::collections::HashSet<_> = snapshots
            .iter()
            .map(|s| (s["location"]["directory"].as_str(), s["location"]["workspaceID"].as_str()))
            .collect();
        let count = |key: &str| snapshots.iter().map(|s| s[key].as_array().map_or(0, Vec::len)).sum::<usize>();
        if seen.len() != snapshots.len() || count("permissions") > 1024 || count("forms") > 1024 {
            return Err(Err(Refusal::Unavailable));
        }
        let mut locations = Vec::new();
        let mut rejected = None;
        for snapshot in snapshots {
            let at = snapshot["location"]["directory"].as_str().unwrap_or_default();
            let owned = snapshot["location"].get("workspaceID").is_none()
                && Path::new(at).is_absolute()
                && ownership::resolve_registered(app, workspace, at).await.is_some_and(|o| o.directory == directory);
            if !owned {
                rejected = Some("not-owned");
                break;
            }
            locations.push(json!({"location": {"directory": at}, "permissions": snapshot["permissions"], "forms": snapshot["forms"]}));
        }
        if locations.is_empty() && rejected.is_none() {
            locations.push(json!({"location": {"directory": directory}, "permissions": [], "forms": []}));
        }
        for (submitted, candidate) in &resolved {
            if matches!(candidate, Candidate::Owned { directory: d, .. } if d == directory) {
                match rejected {
                    Some(reason) => placement_failed.push((submitted.clone(), reason)),
                    None => ok.push(json!({"directory": submitted, "status": "ok", "locations": locations})),
                }
            }
        }
    }
    let origin = native["originDirectory"].as_str().unwrap_or_default();
    if !Path::new(origin).is_absolute()
        || ownership::resolve_registered(app, workspace, origin).await.map(|o| o.directory)
            != Some(root.directory.clone())
    {
        return Err(Err(Refusal::Unavailable));
    }
    let mut failed = revalidate().await;
    if !current() {
        return Err(Err(Refusal::Unavailable));
    }
    for (directory, reason) in activation_failed {
        if !failed.iter().any(|(f, _)| *f == directory) {
            failed.push((directory, reason));
        }
    }
    if placement_failed.is_empty() && failed.is_empty() {
        warm_cache().mark_supported(&endpoint, true, Some(&bootstrap));
    }
    for (directory, reason) in placement_failed {
        if !failed.iter().any(|(f, _)| *f == directory) {
            failed.push((directory, reason));
        }
    }
    reported.extend(ok);
    Ok(json!({"supported": true, "directories": with_failures(&reported, &failed)}))
}
