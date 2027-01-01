//! Batched session-list directory and project ownership verification.
use super::proof::confirmed_non_git_root;
use super::{inventory, linked, ownership};
use crate::{App, Workspace};

#[derive(Debug)]
pub(crate) enum SessionListBatchError {
    ForeignProject,
    Upstream,
}

#[cfg(test)]
pub(super) type BatchRefreshBarrier = (std::sync::Arc<tokio::sync::Notify>, std::sync::Arc<tokio::sync::Notify>);

#[cfg(test)]
tokio::task_local! {
    pub(super) static BEFORE_BATCH_REFRESH: std::cell::RefCell<Option<BatchRefreshBarrier>>;
}

enum BatchDirOutcome {
    Owned,
    Foreign,
    Miss,
    Stale,
    IoError,
}

enum RefreshedBatch {
    Retry,
    Resolved { root: Option<(String, bool)>, linked: Vec<(String, bool)> },
}

fn check_root_dir_sync(dir: &str, expected: &std::path::Path) -> Result<bool, ()> {
    match crate::fs_util::paths::canonicalize(dir) {
        Ok(path) if path == expected => crate::fs_util::directory_identity(&path).map(|_| true).map_err(|_| ()),
        Ok(_) => Ok(false),
        Err(err) if matches!(err.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) => Ok(false),
        Err(_) => Err(()),
    }
}

fn classify_batch_linked_dir(
    scope: &std::path::Path,
    opened: &std::path::Path,
    cat: &linked::Catalogue,
    verified_common: Option<&inventory::Physical>,
    dir: &str,
) -> BatchDirOutcome {
    let normalized = crate::fs_util::paths::normalize_git_output(dir);
    if !crate::fs_util::paths::admits_for(std::path::Path::new(""), &cat.main, normalized.as_ref()) {
        return BatchDirOutcome::Foreign;
    }
    let Ok(checked) = crate::bench::checked_fixture_path(std::path::Path::new(normalized.as_ref())) else {
        return BatchDirOutcome::Foreign;
    };
    let path = match crate::fs_util::paths::canonicalize(checked) {
        Ok(p) if p.is_dir() => p,
        Ok(_) => return BatchDirOutcome::Foreign,
        Err(err) if matches!(err.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) => {
            return BatchDirOutcome::Foreign;
        }
        Err(_) => return BatchDirOutcome::IoError,
    };
    if !path.starts_with(scope) {
        return BatchDirOutcome::Foreign;
    }
    match cat.classify_canonical_directory(&path, verified_common, true) {
        Ok(Some(_)) => BatchDirOutcome::Owned,
        // A conversation started in a plain subfolder is listed with its checkout's.
        Ok(None) if ownership::plain_subfolder(scope, opened, &path) => BatchDirOutcome::Owned,
        Ok(None) => BatchDirOutcome::Miss,
        Err(()) => BatchDirOutcome::Stale,
    }
}

fn commit_batch_results(
    mut base: std::collections::HashMap<String, bool>,
    root: Option<(String, bool)>,
    linked: Vec<(String, bool)>,
) -> std::collections::HashMap<String, bool> {
    if let Some((rdir, ok)) = root {
        base.insert(rdir, ok);
    }
    for (dir, owned) in linked {
        base.insert(dir, owned);
    }
    base
}

async fn check_non_git_batch(
    app: &App,
    workspace: &Workspace,
    authority: ownership::DirectoryAuthority,
    root_dir: Option<&str>,
    linked_dirs: &[String],
) -> Result<RefreshedBatch, SessionListBatchError> {
    if !confirmed_non_git_root(&workspace.path).await {
        return Err(SessionListBatchError::Upstream);
    }
    let root = if let Some(rdir) = root_dir {
        let expected = workspace.path.clone();
        let dir_check = rdir.to_owned();
        let ok = tokio::task::spawn_blocking(move || check_root_dir_sync(&dir_check, &expected))
            .await
            .map_err(|_| SessionListBatchError::Upstream)?
            .map_err(|_| SessionListBatchError::Upstream)?;
        Some((rdir.to_owned(), ok))
    } else {
        None
    };
    if !authority.current(app) {
        return Ok(RefreshedBatch::Retry);
    }
    Ok(RefreshedBatch::Resolved { root, linked: linked_dirs.iter().map(|dir| (dir.clone(), false)).collect() })
}

#[allow(clippy::too_many_arguments)]
async fn run_refreshed_batch(
    app: &App,
    workspace: &Workspace,
    project_id: &str,
    is_global: bool,
    retry_mode: inventory::ReadMode,
    root_dir: Option<&str>,
    linked_dirs: &[String],
    foreign_on_read_err: bool,
) -> Result<RefreshedBatch, SessionListBatchError> {
    #[cfg(test)]
    if let Ok(Some((entered, release))) = BEFORE_BATCH_REFRESH.try_with(|barrier| barrier.borrow_mut().take()) {
        entered.notify_one();
        release.notified().await;
    }
    let retry_authority = ownership::DirectoryAuthority::capture(app, workspace);
    let refreshed = match Box::pin(crate::diagnostics::suppress(inventory::http_read(app, workspace, retry_mode))).await
    {
        Ok(res) => res,
        Err(_) => {
            return Err(if foreign_on_read_err && !is_global {
                SessionListBatchError::ForeignProject
            } else {
                SessionListBatchError::Upstream
            });
        }
    };
    if !retry_authority.current(app) {
        return Ok(RefreshedBatch::Retry);
    }
    let cat = match refreshed.snapshot {
        inventory::HttpSnapshot::Git(cat) => {
            if !is_global && cat.project != project_id {
                return Err(SessionListBatchError::ForeignProject);
            }
            cat
        }
        inventory::HttpSnapshot::NonGit => {
            if !is_global {
                return Err(SessionListBatchError::ForeignProject);
            }
            return check_non_git_batch(app, workspace, retry_authority, root_dir, linked_dirs).await;
        }
        inventory::HttpSnapshot::MissingGit => {
            return Err(if is_global {
                SessionListBatchError::Upstream
            } else {
                SessionListBatchError::ForeignProject
            });
        }
    };
    let scope = app.scope.clone();
    let opened = workspace.path.clone();
    let root_candidate = root_dir.map(str::to_owned);
    let linked_candidates = linked_dirs.to_vec();
    let (root_res, linked_res) = tokio::task::spawn_blocking(move || {
        let verified_common = (!linked_candidates.is_empty()).then(|| cat.root_common_live()).flatten();
        let root_res = root_candidate.map(|rdir| {
            let ok = check_root_dir_sync(&rdir, &opened);
            (rdir, ok)
        });
        let linked_res: Vec<(String, BatchDirOutcome)> = linked_candidates
            .into_iter()
            .map(|dir| {
                let outcome = classify_batch_linked_dir(&scope, &opened, &cat, verified_common, &dir);
                (dir, outcome)
            })
            .collect();
        (root_res, linked_res)
    })
    .await
    .map_err(|_| SessionListBatchError::Upstream)?;
    if !retry_authority.current(app) {
        return Ok(RefreshedBatch::Retry);
    }
    let root = match root_res {
        Some((rdir, ok)) => Some((rdir, ok.map_err(|_| SessionListBatchError::Upstream)?)),
        None => None,
    };
    let mut linked = Vec::with_capacity(linked_res.len());
    for (dir, outcome) in linked_res {
        match outcome {
            BatchDirOutcome::Owned => linked.push((dir, true)),
            BatchDirOutcome::Foreign | BatchDirOutcome::Miss => linked.push((dir, false)),
            BatchDirOutcome::Stale | BatchDirOutcome::IoError => return Err(SessionListBatchError::Upstream),
        }
    }
    Ok(RefreshedBatch::Resolved { root, linked })
}

/// Verifies `project_id` ownership and every distinct candidate session directory for a
/// filtered session-list page in one shared inventory read and one blocking filesystem pass,
/// amortizing `root_live_for` and `live_common` across all linked worktrees on the page.
pub(crate) async fn verify_session_list_batch(
    app: &App,
    workspace: &Workspace,
    project_id: &str,
    unique_dirs: &[String],
) -> Result<std::collections::HashMap<String, bool>, SessionListBatchError> {
    use std::collections::HashMap;
    let is_global = project_id == "global";
    if !is_global && !crate::opencode_wire::valid_id(project_id) {
        return Err(SessionListBatchError::ForeignProject);
    }
    let mut results = HashMap::with_capacity(unique_dirs.len());
    let mut root_dir: Option<String> = None;
    let mut linked_dirs: Vec<String> = Vec::new();
    for dir in unique_dirs {
        if !crate::fs_util::paths::admits_for(&app.scope, &workspace.path, dir) {
            results.insert(dir.clone(), false);
        } else if workspace.location["directory"] == dir.as_str() {
            root_dir = Some(dir.clone());
        } else if !crate::fs_util::paths::admits_scoped_for(&app.scope, &workspace.path, dir) {
            results.insert(dir.clone(), false);
        } else {
            linked_dirs.push(dir.clone());
        }
    }
    if is_global && linked_dirs.is_empty() {
        if let Some(rdir) = root_dir {
            let expected = workspace.path.clone();
            let dir_check = rdir.clone();
            let ok = tokio::task::spawn_blocking(move || check_root_dir_sync(&dir_check, &expected))
                .await
                .map_err(|_| SessionListBatchError::Upstream)?
                .map_err(|_| SessionListBatchError::Upstream)?;
            results.insert(rdir, ok);
        }
        return Ok(results);
    }
    if inventory::warm_http_snapshot(app, workspace).is_none()
        && linked_dirs.len() <= super::proof_targeted::MAX_TARGETED_DIRS
    {
        match super::proof_targeted::verify_registered_targets(
            app,
            workspace,
            (!is_global).then_some(project_id),
            &linked_dirs,
            true,
        )
        .await
        {
            super::proof_targeted::TargetedBatch::Resolved { project, linked } => {
                if !is_global && project != project_id {
                    return Err(SessionListBatchError::ForeignProject);
                }
                let mut resolved_linked = Vec::with_capacity(linked.len());
                let mut all_settled = true;
                for (dir, outcome) in linked {
                    match outcome {
                        super::proof_targeted::TargetedDir::Owned => resolved_linked.push((dir, true)),
                        super::proof_targeted::TargetedDir::Foreign => resolved_linked.push((dir, false)),
                        super::proof_targeted::TargetedDir::Unresolved => {
                            all_settled = false;
                            break;
                        }
                    }
                }
                if all_settled {
                    let root = if let Some(rdir) = root_dir.clone() {
                        let expected = workspace.path.clone();
                        let dir_check = rdir.clone();
                        let ok = tokio::task::spawn_blocking(move || check_root_dir_sync(&dir_check, &expected))
                            .await
                            .map_err(|_| SessionListBatchError::Upstream)?
                            .map_err(|_| SessionListBatchError::Upstream)?;
                        Some((rdir, ok))
                    } else {
                        None
                    };
                    return Ok(commit_batch_results(results, root, resolved_linked));
                }
            }
            super::proof_targeted::TargetedBatch::NonGit if !is_global => {
                return Err(SessionListBatchError::ForeignProject);
            }
            super::proof_targeted::TargetedBatch::NonGit => {
                let authority = ownership::DirectoryAuthority::capture(app, workspace);
                match check_non_git_batch(app, workspace, authority, root_dir.as_deref(), &linked_dirs).await? {
                    RefreshedBatch::Retry => {}
                    RefreshedBatch::Resolved { root, linked } => {
                        return Ok(commit_batch_results(results, root, linked));
                    }
                }
            }
            super::proof_targeted::TargetedBatch::MissingGit => {
                return Err(if is_global {
                    SessionListBatchError::Upstream
                } else {
                    SessionListBatchError::ForeignProject
                });
            }
            super::proof_targeted::TargetedBatch::Unresolved => {}
        }
    }
    for _ in 0..3 {
        let authority = ownership::DirectoryAuthority::capture(app, workspace);
        let hit = match Box::pin(crate::diagnostics::suppress(inventory::http_read(
            app,
            workspace,
            inventory::ReadMode::Validated,
        )))
        .await
        {
            Ok(hit) => hit,
            Err(_) => {
                return Err(if is_global {
                    SessionListBatchError::Upstream
                } else {
                    SessionListBatchError::ForeignProject
                });
            }
        };
        if !authority.current(app) {
            continue;
        }
        let cat = match hit.snapshot {
            inventory::HttpSnapshot::Git(cat) => cat,
            inventory::HttpSnapshot::NonGit => {
                if !is_global {
                    return Err(SessionListBatchError::ForeignProject);
                }
                match check_non_git_batch(app, workspace, authority, root_dir.as_deref(), &linked_dirs).await? {
                    RefreshedBatch::Retry => continue,
                    RefreshedBatch::Resolved { root, linked } => {
                        return Ok(commit_batch_results(results, root, linked));
                    }
                }
            }
            inventory::HttpSnapshot::MissingGit => {
                return Err(if is_global {
                    SessionListBatchError::Upstream
                } else {
                    SessionListBatchError::ForeignProject
                });
            }
        };
        let scope = app.scope.clone();
        let opened = workspace.path.clone();
        let root_candidate = root_dir.clone();
        let linked_candidates = linked_dirs.clone();
        let expected_project = project_id.to_owned();
        let check_root = hit.from_cache;
        let check_admin = hit.from_cache && hit.refreshed_on_miss;
        let pass = tokio::task::spawn_blocking(move || {
            let root_live = !check_root || cat.root_live_for(&opened);
            if !root_live || (!is_global && cat.project != expected_project) {
                return Err(root_live);
            }
            let verified_common = if check_root {
                cat.root_layout()
            } else if !linked_candidates.is_empty() {
                cat.root_common_live()
            } else {
                None
            };
            let root_res = root_candidate.map(|rdir| {
                let ok = if check_root && std::path::Path::new(&rdir) == opened.as_path() && cat.root_is_opened(&opened)
                {
                    Ok(true)
                } else {
                    check_root_dir_sync(&rdir, &opened)
                };
                (rdir, ok)
            });
            let linked_res: Vec<(String, BatchDirOutcome)> = linked_candidates
                .into_iter()
                .map(|dir| {
                    let outcome = classify_batch_linked_dir(&scope, &opened, &cat, verified_common, &dir);
                    (dir, outcome)
                })
                .collect();
            let admin_changed = check_admin
                && linked_res.iter().any(|(_, outcome)| matches!(outcome, BatchDirOutcome::Miss))
                && cat.worktrees_admin_changed();
            Ok((root_res, linked_res, admin_changed))
        })
        .await
        .map_err(|_| SessionListBatchError::Upstream)?;
        if !authority.current(app) {
            continue;
        }
        let (root_res, linked_res, admin_changed) = match pass {
            Ok(checked) => checked,
            Err(root_live) => {
                if !hit.from_cache || (root_live && hit.refreshed_on_miss) {
                    return Err(if is_global {
                        SessionListBatchError::Upstream
                    } else {
                        SessionListBatchError::ForeignProject
                    });
                }
                let retry_mode = if root_live {
                    inventory::ReadMode::RefreshOnMiss(hit.generation)
                } else {
                    inventory::ReadMode::Fresh
                };
                match run_refreshed_batch(
                    app,
                    workspace,
                    project_id,
                    is_global,
                    retry_mode,
                    root_dir.as_deref(),
                    &linked_dirs,
                    true,
                )
                .await?
                {
                    RefreshedBatch::Retry => continue,
                    RefreshedBatch::Resolved { root, linked } => {
                        return Ok(commit_batch_results(results, root, linked));
                    }
                }
            }
        };
        let root_ok = match root_res {
            Some((rdir, ok)) => Some((rdir, ok.map_err(|_| SessionListBatchError::Upstream)?)),
            None => None,
        };
        let mut pass1_linked = Vec::with_capacity(linked_res.len());
        let mut has_unresolved = false;
        let mut has_stale = false;
        for (dir, outcome) in linked_res {
            match outcome {
                BatchDirOutcome::Owned => pass1_linked.push((dir, true)),
                BatchDirOutcome::Foreign => pass1_linked.push((dir, false)),
                BatchDirOutcome::Miss => {
                    has_unresolved = true;
                    pass1_linked.push((dir, false));
                }
                BatchDirOutcome::Stale => {
                    has_unresolved = true;
                    has_stale = true;
                }
                BatchDirOutcome::IoError => return Err(SessionListBatchError::Upstream),
            }
        }
        if !has_unresolved {
            return Ok(commit_batch_results(results, root_ok, pass1_linked));
        }
        if hit.from_cache && (!hit.refreshed_on_miss || admin_changed || has_stale) {
            let retry_mode =
                if has_stale { inventory::ReadMode::Fresh } else { inventory::ReadMode::RefreshOnMiss(hit.generation) };
            match run_refreshed_batch(
                app,
                workspace,
                project_id,
                is_global,
                retry_mode,
                root_dir.as_deref(),
                &linked_dirs,
                false,
            )
            .await?
            {
                RefreshedBatch::Retry => continue,
                RefreshedBatch::Resolved { root, linked } => return Ok(commit_batch_results(results, root, linked)),
            }
        }
        if has_stale {
            return Err(SessionListBatchError::Upstream);
        }
        return Ok(commit_batch_results(results, root_ok, pass1_linked));
    }
    Err(SessionListBatchError::Upstream)
}
