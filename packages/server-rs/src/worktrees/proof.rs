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
        tree: Box<linked::Tree>,
        root_tree: Option<Box<linked::Tree>>,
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

pub(super) fn classify_scoped_directory<'a>(
    scope: &std::path::Path,
    cat: &'a linked::Catalogue,
    verified_common: Option<&inventory::Physical>,
    dir: &str,
) -> Result<Option<&'a linked::Tree>, ()> {
    let normalized = crate::fs_util::paths::normalize_git_output(dir);
    if !crate::fs_util::paths::admits_for(std::path::Path::new(""), &cat.main, normalized.as_ref()) {
        return Ok(None);
    }
    let Ok(checked) = crate::bench::checked_fixture_path(std::path::Path::new(normalized.as_ref())) else {
        return Ok(None);
    };
    let path = match crate::fs_util::paths::canonicalize(checked) {
        Ok(p) if p.is_dir() => p,
        Ok(_) => return Ok(None),
        Err(err) if matches!(err.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) => {
            return Ok(None);
        }
        Err(_) => return Err(()),
    };
    if !path.starts_with(scope) {
        return Ok(None);
    }
    cat.classify_canonical_directory(&path, verified_common, true)
}

async fn lookup_owned_tree_proof(
    app: &App,
    w: &Workspace,
    directory: &str,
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
            let dir = directory.to_owned();
            let scope = app.scope.clone();
            let opened = w.path.clone();
            let check_root = hit.from_cache;
            let found = tokio::task::spawn_blocking(move || {
                if check_root && !cat.root_live_for(&opened) {
                    return None;
                }
                let verified_common = if check_root { cat.root_layout() } else { cat.root_common_live() };
                classify_scoped_directory(&scope, &cat, verified_common, &dir)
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
        let (found, root_live, admin_changed) = {
            let cat = std::sync::Arc::clone(&cat);
            let dir = directory.to_owned();
            let scope = app.scope.clone();
            let opened = w.path.clone();
            let check_root = hit.from_cache;
            let check_admin = hit.from_cache && hit.refreshed_on_miss;
            tokio::task::spawn_blocking(move || {
                let live = !check_root || cat.root_live_for(&opened);
                if !live {
                    return (Err(()), false, false);
                }
                let verified_common = if check_root { cat.root_layout() } else { cat.root_common_live() };
                let classified = classify_scoped_directory(&scope, &cat, verified_common, &dir).map(|opt| {
                    opt.cloned().map(|tree| {
                        let root_tree = cat.get("root").ok().cloned();
                        (tree, root_tree)
                    })
                });
                let admin_changed = check_admin && matches!(classified, Ok(None)) && cat.worktrees_admin_changed();
                (classified, true, admin_changed)
            })
            .await
            .unwrap_or((Err(()), false, false))
        };
        if let Ok(Some((tree, root_tree))) = found {
            if !authority.current(app) {
                continue;
            }
            return Ok(Some((tree, root_tree, stamp, project, authority)));
        }
        let needs_refresh = hit.from_cache && (!root_live || !hit.refreshed_on_miss || admin_changed || found.is_err());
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
            let dir = directory.to_owned();
            let scope = app.scope.clone();
            let res = tokio::task::spawn_blocking(move || {
                let verified_common = cat.root_common_live();
                classify_scoped_directory(&scope, &cat, verified_common, &dir).map(|opt| {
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
    Ok(Box::pin(lookup_owned_tree_proof(app, w, directory, registered_first, prechecked_local)).await?.map(
        |(tree, root_tree, stamp, project, authority)| OwnedProof::Linked {
            directory: directory.to_owned(),
            root: w.path.clone(),
            tree: Box::new(tree),
            root_tree: root_tree.map(Box::new),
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
