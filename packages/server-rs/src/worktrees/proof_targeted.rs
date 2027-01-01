//! Targeted O(K) ownership verification for cold reads against registered native worktrees.
use super::{inventory, ownership};
use crate::{App, Workspace};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    time::Duration,
};

pub(crate) const MAX_TARGETED_DIRS: usize = 16;
const TARGETED_TIMEOUT: Duration = Duration::from_secs(15);

pub(crate) enum TargetedDir {
    Owned,
    Foreign,
    Unresolved,
}

pub(crate) enum TargetedBatch {
    Resolved { project: String, linked: Vec<(String, TargetedDir)> },
    NonGit,
    MissingGit,
    Unresolved,
}

fn classify_registered_dir(
    scope: &Path,
    opened: &Path,
    main_root: &Path,
    registered: &HashSet<PathBuf>,
    dir: &str,
    allow_subfolders: bool,
) -> TargetedDir {
    let normalized = crate::fs_util::paths::normalize_git_output(dir);
    if !crate::fs_util::paths::admits_for(Path::new(""), main_root, normalized.as_ref()) {
        return TargetedDir::Foreign;
    }
    let Ok(checked) = crate::bench::checked_fixture_path(Path::new(normalized.as_ref())) else {
        return TargetedDir::Foreign;
    };
    let canon = match crate::fs_util::paths::canonicalize(checked) {
        Ok(p) if p.is_dir() => p,
        Ok(_) => return TargetedDir::Foreign,
        Err(err) if matches!(err.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) => {
            return TargetedDir::Foreign;
        }
        Err(_) => return TargetedDir::Unresolved,
    };
    if !crate::fs_util::paths::admits_canonical(scope, main_root, &canon) {
        return TargetedDir::Foreign;
    }
    match ownership::fs_git_pair_proof(scope, opened, &canon, &canon) {
        ownership::FsGitCheck::SameRepo { target_tree, projected, .. } if target_tree.owns_path(&projected) => {
            let path_ok = canon == projected || (allow_subfolders && canon.starts_with(&projected));
            if path_ok && registered.contains(target_tree.registered()) {
                TargetedDir::Owned
            } else {
                TargetedDir::Unresolved
            }
        }
        ownership::FsGitCheck::ForeignExternal | ownership::FsGitCheck::NestedForeign => {
            if !registered.contains(&canon) { TargetedDir::Foreign } else { TargetedDir::Unresolved }
        }
        ownership::FsGitCheck::CleanNonGit
        | ownership::FsGitCheck::Indeterminate
        | ownership::FsGitCheck::SameRepo { .. } => TargetedDir::Unresolved,
    }
}

/// Verifies `expected_project` and up to `MAX_TARGETED_DIRS` candidate linked directories on a
/// cold inventory cache without triggering `POST /api/worktree/refresh` or `git worktree list`.
/// Any unregistered, stale, or config-ambiguous case returns `TargetedDir::Unresolved` or
/// `TargetedBatch::Unresolved` so the caller falls back to the full inventory scan.
pub(crate) async fn verify_registered_targets(
    app: &App,
    workspace: &Workspace,
    expected_project: Option<&str>,
    linked_dirs: &[String],
    allow_subfolders: bool,
) -> TargetedBatch {
    let authority = ownership::DirectoryAuthority::capture(app, workspace);
    let deadline = tokio::time::Instant::now() + TARGETED_TIMEOUT;
    let Ok(endpoint) = app.native.acquire(deadline).await else {
        return TargetedBatch::Unresolved;
    };
    let root = match inventory::scope_root(app, workspace, &endpoint, deadline).await {
        Ok(root) => root,
        Err(()) => return TargetedBatch::Unresolved,
    };
    let (project, local, main) = match root {
        inventory::ScopeRoot::Git { project, local, main } => (project, local, main),
        inventory::ScopeRoot::NonGit => return TargetedBatch::NonGit,
        inventory::ScopeRoot::MissingGit => return TargetedBatch::MissingGit,
        inventory::ScopeRoot::FallbackNonGit => return TargetedBatch::Unresolved,
    };
    if expected_project.is_some_and(|exp| exp != "global" && project != exp) {
        return TargetedBatch::Resolved { project, linked: Vec::new() };
    }
    if linked_dirs.is_empty() {
        return if authority.current(app) && app.native.current(&endpoint) {
            TargetedBatch::Resolved { project, linked: Vec::new() }
        } else {
            TargetedBatch::Unresolved
        };
    }
    let config_safe = {
        let local_check = std::sync::Arc::clone(&local);
        tokio::task::spawn_blocking(move || inventory::config_keeps_worktree(&local_check.common, &local_check.admin))
            .await
            .unwrap_or(false)
    };
    if !config_safe {
        return TargetedBatch::Unresolved;
    }
    let Ok(raw_registered) =
        inventory::list_registered_directories(app, workspace, &endpoint, &project, deadline).await
    else {
        return TargetedBatch::Unresolved;
    };
    let scope = app.scope.clone();
    let opened = workspace.path.clone();
    let dirs = linked_dirs.to_vec();
    let checked = tokio::task::spawn_blocking(move || {
        let mut registered = HashSet::with_capacity(raw_registered.len());
        for raw in raw_registered {
            if let Some(resolved) = super::linked::physical_git(&scope, &opened, &raw) {
                registered.insert(resolved);
            }
        }
        if !registered.contains(&local.root) {
            return None;
        }
        let linked = dirs
            .into_iter()
            .map(|dir| {
                let outcome = classify_registered_dir(&scope, &opened, &main.root, &registered, &dir, allow_subfolders);
                (dir, outcome)
            })
            .collect::<Vec<_>>();
        let still_live =
            local.live_with_main_for(&opened, &main) && inventory::config_keeps_worktree(&local.common, &local.admin);
        still_live.then_some(linked)
    })
    .await
    .ok()
    .flatten();
    let Some(linked) = checked else {
        return TargetedBatch::Unresolved;
    };
    if !authority.current(app) || !app.native.current(&endpoint) {
        return TargetedBatch::Unresolved;
    }
    TargetedBatch::Resolved { project, linked }
}

/// Fast cold check for a single non-root checkout (`GET /api/session?directory=<wt>`,
/// `GET /api/workspaces/:id/background-shells?directory=<wt>`, `admission/location.rs`, and
/// `prepare.rs`). Returns `None` to fall back to `owns_checked`.
pub(crate) async fn owns_registered_checkout(app: &App, workspace: &Workspace, directory: &str) -> Option<bool> {
    if !crate::fs_util::paths::admits_scoped_for(&app.scope, &workspace.path, directory) {
        return None;
    }
    if inventory::is_http_inventory_warm(app, workspace.id) {
        return None;
    }
    if let Some(inventory::HttpSnapshot::Git(cat)) = inventory::warm_http_snapshot(app, workspace) {
        let authority = ownership::DirectoryAuthority::capture(app, workspace);
        let scope = app.scope.clone();
        let opened = workspace.path.clone();
        let dir = directory.to_owned();
        let matched = tokio::task::spawn_blocking(move || {
            cat.root_live_for(&opened)
                && super::proof::classify_scoped_directory(&scope, &cat, cat.root_layout(), &dir)
                    .ok()
                    .flatten()
                    .is_some()
        })
        .await
        .unwrap_or(false);
        return (matched && authority.current(app)).then_some(true);
    }
    let linked = [directory.to_owned()];
    match verify_registered_targets(app, workspace, None, &linked, false).await {
        TargetedBatch::Resolved { linked, .. } => match linked.into_iter().next().map(|(_, outcome)| outcome) {
            Some(TargetedDir::Owned) => Some(true),
            Some(TargetedDir::Foreign) => Some(false),
            Some(TargetedDir::Unresolved) | None => None,
        },
        TargetedBatch::NonGit | TargetedBatch::MissingGit | TargetedBatch::Unresolved => None,
    }
}

/// Verifies distinct non-root `sandboxes` for a cold `GET /api/project` response using one
/// `config_keeps_worktree` check and one `fs_git_pair_proof` per sandbox, avoiding any
/// `POST /api/worktree/refresh` or `GET /api/worktree` call. Returns `None` when config is
/// ambiguous, any sandbox is indeterminate, or the workspace/endpoint changed so the caller
/// falls back to the registered/validated inventory scan.
pub(crate) async fn verify_project_sandboxes(
    app: &App,
    workspace: &Workspace,
    endpoint: &std::sync::Arc<crate::opencode_wire::Endpoint>,
    local: std::sync::Arc<inventory::Physical>,
    main: std::sync::Arc<inventory::Physical>,
    sandboxes: Vec<String>,
    deadline: tokio::time::Instant,
) -> Option<std::collections::HashMap<String, bool>> {
    if sandboxes.is_empty() {
        return Some(std::collections::HashMap::new());
    }
    let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
    if remaining.is_zero() {
        return None;
    }
    let sync_deadline = std::time::Instant::now() + remaining;
    let authority = ownership::DirectoryAuthority::capture(app, workspace);
    let scope = app.scope.clone();
    let opened = workspace.path.clone();
    let result = tokio::task::spawn_blocking(move || {
        if !inventory::config_keeps_worktree(&local.common, &local.admin) {
            return None;
        }
        let mut allowed = std::collections::HashMap::with_capacity(sandboxes.len());
        for raw in sandboxes {
            if std::time::Instant::now() >= sync_deadline {
                return None;
            }
            let normalized = crate::fs_util::paths::normalize_git_output(&raw);
            if !crate::fs_util::paths::admits_for(Path::new(""), &main.root, normalized.as_ref()) {
                allowed.insert(raw, false);
                continue;
            }
            let Ok(checked) = crate::bench::checked_fixture_path(Path::new(normalized.as_ref())) else {
                allowed.insert(raw, false);
                continue;
            };
            let canon = match crate::fs_util::paths::canonicalize(checked) {
                Ok(p) if p.is_dir() => p,
                Ok(_) => {
                    allowed.insert(raw, false);
                    continue;
                }
                Err(err) if matches!(err.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) => {
                    allowed.insert(raw, false);
                    continue;
                }
                Err(_) => return None,
            };
            if !crate::fs_util::paths::admits_canonical(&scope, &main.root, &canon) {
                allowed.insert(raw, false);
                continue;
            }
            match ownership::fs_git_pair_proof(&scope, &opened, &canon, &canon) {
                ownership::FsGitCheck::SameRepo { target_tree, projected, .. }
                    if target_tree.owns_path(&projected) && canon == projected =>
                {
                    allowed.insert(raw, true);
                }
                ownership::FsGitCheck::ForeignExternal | ownership::FsGitCheck::NestedForeign => {
                    allowed.insert(raw, false);
                }
                ownership::FsGitCheck::CleanNonGit
                | ownership::FsGitCheck::Indeterminate
                | ownership::FsGitCheck::SameRepo { .. } => return None,
            }
        }
        let still_live =
            local.live_with_main_for(&opened, &main) && inventory::config_keeps_worktree(&local.common, &local.admin);
        still_live.then_some(allowed)
    })
    .await
    .ok()
    .flatten()?;
    if !authority.current(app) || !app.native.current(endpoint) {
        return None;
    }
    Some(result)
}
