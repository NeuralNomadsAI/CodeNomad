//! Scoped catalogue discovery and fallback resolution for failed active-session point reads.
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use serde_json::Value;

use super::budgets::ACTIVE_FALLBACK_PAGES;
use crate::{
    App, Workspace,
    opencode::{Endpoint, read_json},
};

#[derive(Clone)]
pub(super) enum ScopeQuery {
    Project(String),
    Directory(String),
}

impl ScopeQuery {
    pub(super) fn query(&self) -> (&str, &str) {
        match self {
            Self::Project(project) => ("project", project),
            // Native session.list uses literal directory, not location[directory].
            Self::Directory(directory) => ("directory", directory),
        }
    }

    pub(super) fn matches(&self, row: &Value) -> bool {
        match self {
            Self::Project(project) => row["projectID"].as_str() == Some(project.as_str()),
            Self::Directory(_) => true,
        }
    }
}

pub(super) async fn scoped_catalogue(
    app: &App,
    workspace: &Workspace,
    endpoint: &Arc<Endpoint>,
    deadline: tokio::time::Instant,
) -> Result<(ScopeQuery, Option<Arc<crate::worktrees::Physical>>), ()> {
    if let Some(snapshot) = crate::worktrees::linked::warm_http_snapshot(app, workspace) {
        match snapshot {
            crate::worktrees::linked::HttpSnapshot::Git(cat) => {
                if cat.project == "global"
                    || !workspace.location["project"]["id"].as_str().is_none_or(|p| p == cat.project.as_str())
                {
                    return Err(());
                }
                let c = Arc::clone(&cat);
                let opened = workspace.path.clone();
                let live =
                    tokio::time::timeout_at(deadline, tokio::task::spawn_blocking(move || c.root_live_for(&opened)))
                        .await
                        .ok()
                        .and_then(Result::ok)
                        .unwrap_or(false);
                if live {
                    return Ok((ScopeQuery::Project(cat.project.clone()), None));
                }
            }
            crate::worktrees::linked::HttpSnapshot::NonGit => {
                if tokio::time::timeout_at(deadline, crate::worktrees::confirmed_non_git_root(&workspace.path))
                    .await
                    .unwrap_or(false)
                {
                    let dir = workspace.location["directory"].as_str().ok_or(())?.to_owned();
                    return Ok((ScopeQuery::Directory(dir), None));
                }
            }
            crate::worktrees::linked::HttpSnapshot::MissingGit => return Err(()),
        }
    }

    match crate::worktrees::scope_root(app, workspace, endpoint, deadline).await? {
        crate::worktrees::ScopeRoot::Git { project, local, .. } => {
            if project == "global"
                || !workspace.location["project"]["id"].as_str().is_none_or(|p| p == project.as_str())
            {
                return Err(());
            }
            Ok((ScopeQuery::Project(project), Some(local)))
        }
        crate::worktrees::ScopeRoot::NonGit | crate::worktrees::ScopeRoot::FallbackNonGit => {
            if !tokio::time::timeout_at(deadline, crate::worktrees::confirmed_non_git_root(&workspace.path))
                .await
                .unwrap_or(false)
            {
                return Err(());
            }
            let dir = workspace.location["directory"].as_str().ok_or(())?.to_owned();
            Ok((ScopeQuery::Directory(dir), None))
        }
        crate::worktrees::ScopeRoot::MissingGit => Err(()),
    }
}

/// Sessions created before Git init can still belong to "global" in any owned checkout.
async fn pre_init_directories(
    app: &App,
    workspace: &Workspace,
    project: &str,
    deadline: tokio::time::Instant,
) -> Result<Vec<String>, ()> {
    use crate::worktrees::linked::{ReadMode, http_read};
    let hit = tokio::time::timeout_at(deadline, Box::pin(http_read(app, workspace, ReadMode::Validated)))
        .await
        .map_err(|_| ())?
        .map_err(|_| ())?;
    let cat = hit.snapshot.catalogue().ok_or(())?;
    if cat.project != project || cat.trees.len() >= ACTIVE_FALLBACK_PAGES {
        return Err(());
    }
    let opened = workspace.path.clone();
    tokio::time::timeout_at(
        deadline,
        tokio::task::spawn_blocking(move || {
            if !cat.root_and_main_live_for(&opened) {
                return Err(());
            }
            Ok(cat.trees.iter().map(|tree| tree.service.clone()).collect())
        }),
    )
    .await
    .map_err(|_| ())?
    .map_err(|_| ())?
}

/// A failed point read can be omitted only after checking the relevant catalogues.
pub(super) async fn resolve_failed_active_lookups(
    app: &App,
    workspace: &Workspace,
    endpoint: &Arc<Endpoint>,
    failed_ids: &[String],
    deadline: tokio::time::Instant,
) -> Result<bool, ()> {
    if failed_ids.is_empty() {
        return Ok(false);
    }
    let rev_before = app.session_placement_snapshot();
    let (mut scope_query, _) = scoped_catalogue(app, workspace, endpoint, deadline).await?;
    let mut targets: HashMap<&str, bool> = failed_ids.iter().map(|id| (id.as_str(), false)).collect();
    let mut cursor: Option<String> = None;
    let mut seen_cursors: HashSet<String> = HashSet::new();
    let mut directories = Vec::new();
    let mut authority = None;
    let url = endpoint.url.join("/api/session").map_err(|_| ())?;

    for _ in 0..ACTIVE_FALLBACK_PAGES {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() || !app.native.current(endpoint) {
            return Err(());
        }
        let mut req = app.native.client_for(endpoint).get(url.clone()).basic_auth("opencode", Some(&endpoint.password));
        if let Some(ref c) = cursor {
            req = req.query(&[("cursor", c.as_str())]);
        } else {
            req = req.query(&[scope_query.query(), ("limit", "100"), ("order", "asc")]);
        }
        let response = tokio::time::timeout(remaining, req.send()).await.map_err(|_| ())?.map_err(|_| ())?;
        if !response.status().is_success() {
            return Err(());
        }
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err(());
        }
        let page = tokio::time::timeout(remaining, read_json(response, 2 * 1024 * 1024))
            .await
            .map_err(|_| ())?
            .map_err(|_| ())?;
        let rows = page["data"].as_array().filter(|r| r.len() <= 100).ok_or(())?;
        for row in rows {
            let sid = row["id"].as_str().filter(|s| crate::opencode::valid_id(s)).ok_or(())?;
            if !scope_query.matches(row) {
                return Err(());
            }
            if let Some(found) = targets.get_mut(sid) {
                *found = true;
                if row["location"].get("workspaceID").is_some() {
                    continue;
                }
                let row_dir = row["location"]["directory"].as_str().ok_or(())?;
                match tokio::time::timeout_at(deadline, crate::worktrees::owns_proof(app, workspace, row_dir)).await {
                    Ok(Ok(Some(_))) => return Ok(true),
                    Ok(Ok(None)) => continue,
                    Ok(Err(())) | Err(_) => return Err(()),
                }
            }
        }
        let page_cursor = page["cursor"].as_object().ok_or(())?;
        cursor = match page_cursor.get("next") {
            None | Some(Value::Null) => {
                if !app.native.current(endpoint) || app.session_placement_changed_since(rev_before, failed_ids) {
                    return Err(());
                }
                if let ScopeQuery::Project(project) = &scope_query
                    && targets.values().any(|found| !found)
                {
                    authority = Some(crate::worktrees::ownership::DirectoryAuthority::capture(app, workspace));
                    directories = pre_init_directories(app, workspace, project, deadline).await?;
                }
                if authority.is_some_and(|proof| !proof.current(app)) {
                    return Err(());
                }
                if let Some(directory) = directories.pop() {
                    scope_query = ScopeQuery::Directory(directory);
                    seen_cursors.clear();
                    cursor = None;
                    continue;
                }
                return Ok(false);
            }
            Some(Value::String(next))
                if !rows.is_empty() && !next.is_empty() && next.len() <= 8192 && seen_cursors.insert(next.clone()) =>
            {
                Some(next.clone())
            }
            _ => return Err(()),
        };
    }
    Err(())
}
