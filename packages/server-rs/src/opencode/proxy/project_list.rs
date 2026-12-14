//! Workspace-scoped response filtering for proxied `GET /api/project` listings.
use std::sync::Arc;

use axum::{
    Json,
    response::{IntoResponse, Response},
};
use serde_json::Value;

use super::wait_workspace_closed;
use crate::opencode::{Endpoint, read_json, upstream_error};
use crate::{Error, Shared, Workspace, not_found};

const MAX_PROXY_JSON_BYTES: usize = 8 * 1024 * 1024;

pub(super) async fn read_filtered_project_list(
    app: &Shared,
    id: &str,
    workspace: &Workspace,
    endpoint: &Arc<Endpoint>,
    principal: &crate::auth_types::Principal,
    opened: &str,
    response: reqwest::Response,
) -> Result<Response, Error> {
    let native: Value = tokio::select! {
        biased;
        _ = principal.0.cancelled() => return Err(crate::auth_types::unauthorized()),
        _ = app.native.wait_retired(endpoint) => return Err(upstream_error()),
        _ = wait_workspace_closed(app, id, workspace) => return Err(not_found()),
        body = tokio::time::timeout(crate::opencode::PROXY_IDLE, read_json(response, MAX_PROXY_JSON_BYTES)) => {
            body.map_err(|_| upstream_error())?.map_err(|_| upstream_error())?
        }
    };
    let mut projects = native.as_array().cloned().ok_or_else(upstream_error)?;
    let catalogue = match crate::worktrees::linked::http_read(
        app,
        workspace,
        crate::worktrees::linked::ReadMode::Validated,
    )
    .await
    {
        Ok(hit) => match hit.snapshot.catalogue() {
            Some(cat) if hit.from_cache => {
                let c = Arc::clone(&cat);
                let opened = workspace.path.clone();
                if tokio::task::spawn_blocking(move || c.root_live_for(&opened)).await.unwrap_or(false) {
                    Some(cat)
                } else {
                    crate::worktrees::linked::http_read(app, workspace, crate::worktrees::linked::ReadMode::Fresh)
                        .await
                        .ok()
                        .and_then(|fresh| fresh.snapshot.catalogue())
                }
            }
            other => other,
        },
        Err(_) => None,
    };
    let ws_path = workspace.path.clone();
    let opened_dir = opened.to_owned();
    let projects = tokio::task::spawn_blocking(move || {
        let expected_main = catalogue.as_ref().map_or(ws_path.as_path(), |c| c.main.as_path());
        let mut canonical_ok: std::collections::HashMap<String, bool> = std::collections::HashMap::new();
        projects.retain(|project| {
            catalogue.as_ref().is_none_or(|c| project["id"] == c.project)
                && project["canonical"].as_str().is_some_and(|s| {
                    if let Some(&matched) = canonical_ok.get(s) {
                        matched
                    } else {
                        let normalized = crate::fs_util::paths::normalize_git_output(s);
                        let matched =
                            crate::fs_util::paths::admits_for(std::path::Path::new(""), expected_main, &normalized)
                                && crate::fs_util::paths::canonicalize(normalized.as_ref()).ok().as_deref()
                                    == Some(expected_main);
                        canonical_ok.insert(s.to_owned(), matched);
                        matched
                    }
                })
        });
        let mut sandbox_ok: std::collections::HashMap<String, bool> = std::collections::HashMap::new();
        for project in &mut projects {
            if let Some(paths) = project["sandboxes"].as_array_mut() {
                paths.retain(|path| {
                    path.as_str().is_some_and(|p| {
                        if p == opened_dir {
                            return true;
                        }
                        if let Some(&allowed) = sandbox_ok.get(p) {
                            return allowed;
                        }
                        let allowed = catalogue.as_ref().is_some_and(|c| c.by_registered(p).is_some());
                        sandbox_ok.insert(p.to_owned(), allowed);
                        allowed
                    })
                });
            }
        }
        projects
    })
    .await
    .map_err(|_| upstream_error())?;
    principal.live()?;
    if !app.native.current(endpoint) {
        return Err(upstream_error());
    }
    if !app.workspace(id).is_ok_and(|current| current.id == workspace.id && current.path == workspace.path) {
        return Err(not_found());
    }
    let mut out = Json(projects).into_response();
    out.extensions_mut().insert(crate::shared::CancelWrite::new(crate::opencode::proxy::stream_abort(
        app.clone(),
        id.to_owned(),
        workspace.clone(),
        endpoint.clone(),
        principal.0.clone(),
    )));
    Ok(out)
}
