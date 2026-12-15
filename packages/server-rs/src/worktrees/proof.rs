//! Live checkout ownership proofs (`OwnedProof`) and directory ownership lookups.
use super::{inventory, linked, ownership};
use crate::{App, Workspace};

#[derive(Clone)]
pub(crate) enum OwnedProof {
    Root {
        directory: String,
        path: std::path::PathBuf,
        identity: String,
    },
    Linked {
        directory: String,
        root: std::path::PathBuf,
        tree: linked::Tree,
        root_tree: Option<linked::Tree>,
        stamp: u64,
        project: String,
        authority: ownership::DirectoryAuthority,
    },
}

impl OwnedProof {
    pub(crate) fn directory(&self) -> &str {
        match self {
            Self::Root { directory, .. } | Self::Linked { directory, .. } => directory.as_str(),
        }
    }

    pub(crate) fn authority(&self) -> Option<ownership::DirectoryAuthority> {
        match self {
            Self::Root { .. } => None,
            Self::Linked { authority, .. } => Some(*authority),
        }
    }

    pub(crate) fn same_authority(&self, other: &Self) -> bool {
        match (self, other) {
            (
                Self::Root { directory: d1, path: p1, identity: id1 },
                Self::Root { directory: d2, path: p2, identity: id2 },
            ) => d1 == d2 && p1 == p2 && id1 == id2,
            (
                Self::Linked {
                    directory: d1,
                    root: r1,
                    tree: t1,
                    root_tree: rt1,
                    stamp: s1,
                    project: p1,
                    authority: a1,
                },
                Self::Linked {
                    directory: d2,
                    root: r2,
                    tree: t2,
                    root_tree: rt2,
                    stamp: s2,
                    project: p2,
                    authority: a2,
                },
            ) => {
                d1 == d2
                    && r1 == r2
                    && s1 == s2
                    && p1 == p2
                    && a1 == a2
                    && t1.same_physical_checkout(t2)
                    && t1 == t2
                    && rt1 == rt2
            }
            _ => false,
        }
    }

    /// Watched checkout/admin paths paired with any directory identity already held in memory
    /// by this proof (zero extra filesystem syscalls).
    pub(crate) fn watch_targets(&self) -> Vec<(std::path::PathBuf, Option<String>)> {
        match self {
            Self::Root { path, identity, .. } => vec![(path.clone(), Some(identity.clone()))],
            Self::Linked { root, tree, root_tree, .. } => {
                let mut targets = tree.watch_targets(None);
                let root_targets = match root_tree {
                    Some(rt) => rt.watch_targets(Some(root)),
                    None => vec![(root.clone(), None)],
                };
                for (path, id) in root_targets {
                    if let Some((_, existing_id)) = targets.iter_mut().find(|(existing, _)| existing == &path) {
                        if existing_id.is_none() && id.is_some() {
                            *existing_id = id;
                        }
                    } else {
                        targets.push((path, id));
                    }
                }
                targets
            }
        }
    }

    pub(crate) fn fence_directories(&self) -> Vec<String> {
        match self {
            Self::Root { directory, path, .. } => {
                let mut dirs = vec![directory.clone()];
                let p = path.to_string_lossy().into_owned();
                if p != *directory {
                    dirs.push(p);
                }
                dirs
            }
            Self::Linked { directory, root, tree, .. } => {
                let mut dirs = vec![directory.clone()];
                for candidate in [tree.path.to_string_lossy().into_owned(), root.to_string_lossy().into_owned()] {
                    if !dirs.iter().any(|existing| existing == &candidate) {
                        dirs.push(candidate);
                    }
                }
                dirs
            }
        }
    }

    pub(crate) fn live(&self, app: &App) -> bool {
        match self {
            Self::Root { directory, path, identity } => {
                crate::fs_util::paths::canonicalize(directory).ok().as_ref() == Some(path)
                    && crate::fs_util::directory_identity(path).ok().as_deref() == Some(identity.as_str())
            }
            Self::Linked { directory, root, tree, root_tree, stamp, project, authority } => {
                authority.current(app)
                    && app.linked_events.lock().unwrap().valid(*stamp, Some(project))
                    && root_tree.as_ref().is_none_or(|rt| rt.live_for(root))
                    && crate::fs_util::paths::canonicalize(directory).ok().is_some_and(|p| tree.owns_path_live(&p))
            }
        }
    }
}

pub(crate) async fn confirmed_non_git_root(root: &std::path::Path) -> bool {
    let root_owned = root.to_path_buf();
    let live = tokio::task::spawn_blocking(move || {
        crate::fs_util::paths::canonicalize(&root_owned).ok().as_ref() == Some(&root_owned)
    })
    .await
    .unwrap_or(false);
    live && matches!(ownership::strict_common_directory(root).await, Ok(None))
}

async fn lookup_owned_tree_proof(
    app: &App,
    w: &Workspace,
    canonical_path: &std::path::Path,
    registered_first: bool,
    prechecked_local: Option<std::sync::Arc<inventory::Physical>>,
) -> Result<Option<(linked::Tree, Option<linked::Tree>, u64, String, ownership::DirectoryAuthority)>, ()> {
    if registered_first && !inventory::is_http_inventory_warm(app, w.id) {
        let authority = ownership::DirectoryAuthority::capture(app, w);
        let stamp = app.linked_events.lock().unwrap().stamp();
        if let Ok(hit) = Box::pin(crate::diagnostics::suppress(inventory::http_read_with_local(
            app,
            w,
            inventory::ReadMode::Registered,
            prechecked_local,
        )))
        .await
            && authority.current(app)
            && let inventory::HttpSnapshot::Git(cat) = hit.snapshot
        {
            let project = cat.project.clone();
            let path = canonical_path.to_path_buf();
            let opened = w.path.clone();
            let check_root = hit.from_cache;
            let found = tokio::task::spawn_blocking(move || {
                if check_root && !cat.root_live_for(&opened) {
                    return None;
                }
                let verified_common = if check_root { cat.root_layout() } else { cat.root_common_live() };
                cat.classify_canonical_directory(&path, verified_common)
                    .ok()
                    .flatten()
                    .cloned()
                    .map(|tree| (tree, cat.get("root").ok().cloned()))
            })
            .await
            .ok()
            .flatten();
            if let Some((tree, root_tree)) = found
                && authority.current(app)
            {
                return Ok(Some((tree, root_tree, stamp, project, authority)));
            }
        }
    }
    for _ in 0..3 {
        let authority = ownership::DirectoryAuthority::capture(app, w);
        let stamp = app.linked_events.lock().unwrap().stamp();
        let hit = Box::pin(crate::diagnostics::suppress(inventory::http_read(app, w, inventory::ReadMode::Validated)))
            .await
            .map_err(|_| ())?;
        if !authority.current(app) {
            continue;
        }
        let cat = match hit.snapshot {
            inventory::HttpSnapshot::Git(cat) => cat,
            inventory::HttpSnapshot::NonGit => {
                return if confirmed_non_git_root(&w.path).await { Ok(None) } else { Err(()) };
            }
            inventory::HttpSnapshot::MissingGit => return Err(()),
        };
        let project = cat.project.clone();
        let (found, root_live) = {
            let cat = std::sync::Arc::clone(&cat);
            let path = canonical_path.to_path_buf();
            let opened = w.path.clone();
            let check_root = hit.from_cache;
            tokio::task::spawn_blocking(move || {
                let live = !check_root || cat.root_live_for(&opened);
                if !live {
                    return (Err(()), false);
                }
                let verified_common = if check_root { cat.root_layout() } else { cat.root_common_live() };
                let classified = cat.classify_canonical_directory(&path, verified_common).map(|opt| {
                    opt.cloned().map(|tree| {
                        let root_tree = cat.get("root").ok().cloned();
                        (tree, root_tree)
                    })
                });
                (classified, true)
            })
            .await
            .unwrap_or((Err(()), false))
        };
        if let Ok(Some((tree, root_tree))) = found {
            if !authority.current(app) {
                continue;
            }
            return Ok(Some((tree, root_tree, stamp, project, authority)));
        }
        let needs_refresh = hit.from_cache && (!root_live || !hit.refreshed_on_miss || found.is_err());
        if needs_refresh {
            let retry_authority = ownership::DirectoryAuthority::capture(app, w);
            let retry_stamp = app.linked_events.lock().unwrap().stamp();
            let retry_mode = if root_live && found.is_ok() {
                inventory::ReadMode::RefreshOnMiss(hit.generation)
            } else {
                inventory::ReadMode::Fresh
            };
            let fresh = Box::pin(crate::diagnostics::suppress(inventory::http_read(app, w, retry_mode)))
                .await
                .map_err(|_| ())?;
            if !retry_authority.current(app) {
                continue;
            }
            let cat = match fresh.snapshot {
                inventory::HttpSnapshot::Git(cat) => cat,
                inventory::HttpSnapshot::NonGit => {
                    return if confirmed_non_git_root(&w.path).await { Ok(None) } else { Err(()) };
                }
                inventory::HttpSnapshot::MissingGit => return Err(()),
            };
            let fresh_project = cat.project.clone();
            let path = canonical_path.to_path_buf();
            let res = tokio::task::spawn_blocking(move || {
                let verified_common = cat.root_common_live();
                cat.classify_canonical_directory(&path, verified_common).map(|opt| {
                    opt.cloned().map(|tree| {
                        let root_tree = cat.get("root").ok().cloned();
                        (tree, root_tree, retry_stamp, fresh_project, retry_authority)
                    })
                })
            })
            .await
            .unwrap_or(Err(()))?;
            if res.is_some() && !retry_authority.current(app) {
                continue;
            }
            return Ok(res);
        }
        return found.map(|_| None);
    }
    Err(())
}

pub(crate) fn is_inventory_warm(app: &App, w: &Workspace) -> bool {
    inventory::is_http_inventory_warm(app, w.id)
}

pub(crate) async fn owns_proof(app: &App, w: &Workspace, directory: &str) -> Result<Option<OwnedProof>, ()> {
    owns_proof_in(app, w, directory, false, None).await
}

pub(crate) async fn owns_proof_registered_first_with_local(
    app: &App,
    w: &Workspace,
    directory: &str,
    prechecked_local: Option<std::sync::Arc<inventory::Physical>>,
) -> Result<Option<OwnedProof>, ()> {
    owns_proof_in(app, w, directory, true, prechecked_local).await
}

async fn owns_proof_in(
    app: &App,
    w: &Workspace,
    directory: &str,
    registered_first: bool,
    prechecked_local: Option<std::sync::Arc<inventory::Physical>>,
) -> Result<Option<OwnedProof>, ()> {
    if !crate::fs_util::paths::admits_for(&app.scope, &w.path, directory) {
        return Ok(None);
    }
    if w.location["directory"] == directory {
        let dir_owned = directory.to_owned();
        let expected_path = w.path.clone();
        let checked = tokio::task::spawn_blocking(move || match crate::fs_util::paths::canonicalize(&dir_owned) {
            Ok(path) if path == expected_path => {
                crate::fs_util::directory_identity(&path).map(|identity| Some((path, identity))).map_err(|_| ())
            }
            Ok(_) => Ok(None),
            Err(err) if matches!(err.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) => {
                Ok(None)
            }
            Err(_) => Err(()),
        })
        .await
        .map_err(|_| ())??;
        return Ok(checked.map(|(path, identity)| OwnedProof::Root {
            directory: directory.to_owned(),
            path,
            identity,
        }));
    }
    // Enforce lexical confinement under app.scope BEFORE any filesystem access so out-of-scope
    // paths and aliases cannot be probed or admitted.
    if !crate::fs_util::paths::admits_scoped_for(&app.scope, &w.path, directory) {
        return Ok(None);
    }
    let dir_owned = directory.to_owned();
    let canon = tokio::task::spawn_blocking(move || {
        let normalized = crate::fs_util::paths::normalize_git_output(&dir_owned);
        let Ok(checked) = crate::bench::checked_fixture_path(std::path::Path::new(normalized.as_ref())) else {
            return Ok(None);
        };
        match crate::fs_util::paths::canonicalize(checked) {
            Ok(path) if path.is_dir() => Ok(Some(path)),
            Ok(_) => Ok(None),
            Err(err) if matches!(err.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) => {
                Ok(None)
            }
            Err(_) => Err(()),
        }
    })
    .await
    .map_err(|_| ())??;
    let Some(path) = canon else {
        return Ok(None);
    };
    if !path.starts_with(&app.scope) {
        return Ok(None);
    }
    Ok(Box::pin(lookup_owned_tree_proof(app, w, &path, registered_first, prechecked_local)).await?.map(
        |(tree, root_tree, stamp, project, authority)| OwnedProof::Linked {
            directory: directory.to_owned(),
            root: w.path.clone(),
            tree,
            root_tree,
            stamp,
            project,
            authority,
        },
    ))
}

pub(crate) async fn owns_checked(app: &App, w: &Workspace, directory: &str) -> Result<bool, ()> {
    owns_proof(app, w, directory).await.map(|proof| proof.is_some())
}

pub async fn owns(app: &App, w: &Workspace, directory: &str) -> bool {
    owns_checked(app, w, directory).await.unwrap_or(false)
}

pub(crate) enum SessionListBatchError {
    ForeignProject,
    Upstream,
}

enum BatchDirOutcome {
    Owned,
    Foreign,
    Miss(std::path::PathBuf),
    Stale(std::path::PathBuf),
    IoError,
}

fn check_root_dir_sync(dir: &str, expected: &std::path::Path) -> Result<bool, ()> {
    match crate::fs_util::paths::canonicalize(dir) {
        Ok(path) if path == expected => crate::fs_util::directory_identity(&path).map(|_| true).map_err(|_| ()),
        Ok(_) => Ok(false),
        Err(err) if matches!(err.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) => {
            Ok(false)
        }
        Err(_) => Err(()),
    }
}

fn classify_batch_linked_dir(
    scope: &std::path::Path,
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
    match cat.classify_canonical_directory(&path, verified_common) {
        Ok(Some(_)) => BatchDirOutcome::Owned,
        Ok(None) => BatchDirOutcome::Miss(path),
        Err(()) => BatchDirOutcome::Stale(path),
    }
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
    if !is_global && !crate::opencode::valid_id(project_id) {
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
                if !confirmed_non_git_root(&workspace.path).await {
                    return Err(SessionListBatchError::Upstream);
                }
                if let Some(rdir) = &root_dir {
                    let expected = workspace.path.clone();
                    let dir_check = rdir.clone();
                    let ok = tokio::task::spawn_blocking(move || check_root_dir_sync(&dir_check, &expected))
                        .await
                        .map_err(|_| SessionListBatchError::Upstream)?
                        .map_err(|_| SessionListBatchError::Upstream)?;
                    results.insert(rdir.clone(), ok);
                }
                for dir in &linked_dirs {
                    results.insert(dir.clone(), false);
                }
                return Ok(results);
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
                    let outcome = classify_batch_linked_dir(&scope, &cat, verified_common, &dir);
                    (dir, outcome)
                })
                .collect();
            Ok((root_res, linked_res))
        })
        .await
        .map_err(|_| SessionListBatchError::Upstream)?;
        if !authority.current(app) {
            continue;
        }
        let (root_res, linked_res) = match pass {
            Ok(checked) => checked,
            Err(root_live) => {
                if !hit.from_cache || (root_live && hit.refreshed_on_miss) {
                    return Err(if is_global {
                        SessionListBatchError::Upstream
                    } else {
                        SessionListBatchError::ForeignProject
                    });
                }
                let retry_authority = ownership::DirectoryAuthority::capture(app, workspace);
                let retry_mode =
                    if root_live { inventory::ReadMode::RefreshOnMiss(hit.generation) } else { inventory::ReadMode::Fresh };
                let refreshed = match Box::pin(crate::diagnostics::suppress(inventory::http_read(
                    app, workspace, retry_mode,
                )))
                .await
                {
                    Ok(res) => res,
                    Err(_) => {
                        return Err(if is_global {
                            SessionListBatchError::Upstream
                        } else {
                            SessionListBatchError::ForeignProject
                        });
                    }
                };
                if !retry_authority.current(app) {
                    continue;
                }
                let cat = match refreshed.snapshot {
                    inventory::HttpSnapshot::Git(c) if is_global || c.project == project_id => c,
                    inventory::HttpSnapshot::NonGit if is_global => {
                        if !confirmed_non_git_root(&workspace.path).await {
                            return Err(SessionListBatchError::Upstream);
                        }
                        if let Some(rdir) = &root_dir {
                            let expected = workspace.path.clone();
                            let dir_check = rdir.clone();
                            let ok = tokio::task::spawn_blocking(move || check_root_dir_sync(&dir_check, &expected))
                                .await
                                .map_err(|_| SessionListBatchError::Upstream)?
                                .map_err(|_| SessionListBatchError::Upstream)?;
                            results.insert(rdir.clone(), ok);
                        }
                        for dir in &linked_dirs {
                            results.insert(dir.clone(), false);
                        }
                        return Ok(results);
                    }
                    _ => {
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
                let (root_res, linked_res) = tokio::task::spawn_blocking(move || {
                    let verified_common = (!linked_candidates.is_empty()).then(|| cat.root_common_live()).flatten();
                    let root_res = root_candidate.map(|rdir| {
                        let ok = check_root_dir_sync(&rdir, &opened);
                        (rdir, ok)
                    });
                    let linked_res: Vec<(String, BatchDirOutcome)> = linked_candidates
                        .into_iter()
                        .map(|dir| {
                            let outcome = classify_batch_linked_dir(&scope, &cat, verified_common, &dir);
                            (dir, outcome)
                        })
                        .collect();
                    (root_res, linked_res)
                })
                .await
                .map_err(|_| SessionListBatchError::Upstream)?;
                if !retry_authority.current(app) {
                    continue;
                }
                if let Some((rdir, ok)) = root_res {
                    results.insert(rdir, ok.map_err(|_| SessionListBatchError::Upstream)?);
                }
                for (dir, outcome) in linked_res {
                    match outcome {
                        BatchDirOutcome::Owned => {
                            results.insert(dir, true);
                        }
                        BatchDirOutcome::Foreign | BatchDirOutcome::Miss(_) => {
                            results.insert(dir, false);
                        }
                        BatchDirOutcome::Stale(_) | BatchDirOutcome::IoError => {
                            return Err(SessionListBatchError::Upstream);
                        }
                    }
                }
                return Ok(results);
            }
        };
        if let Some((rdir, ok)) = root_res {
            results.insert(rdir, ok.map_err(|_| SessionListBatchError::Upstream)?);
        }
        let mut unresolved: Vec<(String, std::path::PathBuf)> = Vec::new();
        let mut has_stale = false;
        for (dir, outcome) in linked_res {
            match outcome {
                BatchDirOutcome::Owned => {
                    results.insert(dir, true);
                }
                BatchDirOutcome::Foreign => {
                    results.insert(dir, false);
                }
                BatchDirOutcome::Miss(path) => unresolved.push((dir, path)),
                BatchDirOutcome::Stale(path) => {
                    has_stale = true;
                    unresolved.push((dir, path));
                }
                BatchDirOutcome::IoError => return Err(SessionListBatchError::Upstream),
            }
        }
        if unresolved.is_empty() {
            return Ok(results);
        }
        if hit.from_cache && (!hit.refreshed_on_miss || has_stale) {
            let retry_authority = ownership::DirectoryAuthority::capture(app, workspace);
            let retry_mode =
                if has_stale { inventory::ReadMode::Fresh } else { inventory::ReadMode::RefreshOnMiss(hit.generation) };
            let fresh = Box::pin(crate::diagnostics::suppress(inventory::http_read(app, workspace, retry_mode)))
                .await
                .map_err(|_| SessionListBatchError::Upstream)?;
            if !retry_authority.current(app) {
                continue;
            }
            match fresh.snapshot {
                inventory::HttpSnapshot::Git(cat) => {
                    if !is_global && cat.project != project_id {
                        return Err(SessionListBatchError::ForeignProject);
                    }
                    let checked = tokio::task::spawn_blocking(move || {
                        let verified_common = cat.root_common_live();
                        let mut out = Vec::with_capacity(unresolved.len());
                        for (dir, path) in unresolved {
                            match cat.classify_canonical_directory(&path, verified_common) {
                                Ok(opt) => out.push((dir, opt.is_some())),
                                Err(()) => return Err(()),
                            }
                        }
                        Ok(out)
                    })
                    .await
                    .map_err(|_| SessionListBatchError::Upstream)?
                    .map_err(|_| SessionListBatchError::Upstream)?;
                    if !retry_authority.current(app) {
                        continue;
                    }
                    for (dir, owned) in checked {
                        results.insert(dir, owned);
                    }
                    return Ok(results);
                }
                inventory::HttpSnapshot::NonGit => {
                    if !confirmed_non_git_root(&workspace.path).await {
                        return Err(SessionListBatchError::Upstream);
                    }
                    for (dir, _) in unresolved {
                        results.insert(dir, false);
                    }
                    return Ok(results);
                }
                inventory::HttpSnapshot::MissingGit => return Err(SessionListBatchError::Upstream),
            }
        }
        if has_stale {
            return Err(SessionListBatchError::Upstream);
        }
        for (dir, _) in unresolved {
            results.insert(dir, false);
        }
        return Ok(results);
    }
    Err(SessionListBatchError::Upstream)
}
