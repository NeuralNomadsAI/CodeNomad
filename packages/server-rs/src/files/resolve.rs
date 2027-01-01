//! Workspace path normalization, version hashing and checkout selection for file routes.
use crate::{
    Error, Workspace,
    fs_util::{check_component, directory, invalid, not_owned, paths, relative, slash_path},
};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::path::Path;

pub(super) fn workspace_path(base: &Path, input: &str, listing: bool) -> Result<String, Error> {
    if listing && input == "/" {
        return Ok(".".into());
    }
    if input.len() > 4096 {
        return Err(invalid());
    }
    let raw = Path::new(input);
    let relative_owned: String;
    let relative_name = if paths::workspace_absolute(input) {
        let mapped_drive_candidate =
            cfg!(windows) && base.to_str().is_some_and(paths::unc_share_absolute) && paths::local_absolute(input);
        if !paths::under(base, raw) && !mapped_drive_candidate {
            return Err(invalid());
        }
        let rel = raw
            .strip_prefix(base)
            .or_else(|_| {
                // Compare the prefix as an actual directory on Windows rather
                // than lowercasing components on case-sensitive filesystems,
                // and admit mapped-drive aliases (`Q:\…`) for a canonical UNC workspace.
                let mut ancestor = raw;
                while let Some(parent) = ancestor.parent() {
                    if paths::canonicalize(parent).ok().as_deref() == Some(base) {
                        return raw.strip_prefix(parent);
                    }
                    ancestor = parent;
                }
                if paths::canonicalize(raw).ok().as_deref() == Some(base) {
                    return Ok(Path::new(""));
                }
                raw.strip_prefix(base)
            })
            .map_err(|_| invalid())?;
        relative_owned = slash_path(rel.to_str().ok_or_else(invalid)?);
        relative_owned.as_str()
    } else {
        let normalized = slash_path(input);
        if normalized.starts_with("//")
            || Path::new(&normalized).is_absolute()
            || (cfg!(windows) && input.starts_with(['\\', '/']))
        {
            return Err(invalid());
        }
        relative_owned = normalized;
        relative_owned.as_str()
    };
    let mut parts = Vec::new();
    for part in relative_name.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if parts.pop().is_none() {
                    return Err(invalid());
                }
            }
            _ => {
                check_component(part)?;
                parts.push(part);
            }
        }
    }
    relative(&parts.join("/"), listing)
}

pub(super) fn version(b: &[u8]) -> String {
    format!("\"{:x}\"", Sha256::digest(b))
}

#[derive(Deserialize)]
pub struct Input {
    pub(super) path: Option<String>,
    pub(super) directory: Option<String>,
    pub(super) worktree: Option<String>,
}

fn pick_tree<'a>(
    cat: &'a crate::worktrees::linked::Catalogue,
    slug: Option<&str>,
    dir: Option<&str>,
) -> Option<&'a crate::worktrees::linked::Tree> {
    match (slug, dir) {
        (Some(s), Some(p)) => cat.get(s).ok().filter(|t| cat.by_directory(p) == Some(*t)),
        (Some(s), None) => cat.get(s).ok(),
        (None, Some(p)) => cat.by_directory(p),
        _ => None,
    }
}

pub(super) async fn select(app: &crate::App, id: &str, q: &Input) -> Result<Workspace, Error> {
    let w = app.workspace(id)?;
    if q.directory.as_deref().is_some_and(|d| !paths::admits_scoped_for(&app.scope, &w.path, d)) {
        return Err(not_owned());
    }
    let slug = q.worktree.as_deref().filter(|s| !s.is_empty());
    if slug.is_some_and(|s| s != "root") || directory(&w, q.directory.as_deref()).is_err() {
        if !crate::worktrees::linked::is_http_inventory_warm(app, w.id)
            && let Ok(hit) = Box::pin(crate::diagnostics::suppress(crate::worktrees::linked::http_read(
                app,
                &w,
                crate::worktrees::linked::ReadMode::Registered,
            )))
            .await
        {
            match hit.snapshot {
                crate::worktrees::linked::HttpSnapshot::Git(cat) => {
                    let opened = w.path.clone();
                    let slug_owned = slug.map(str::to_owned);
                    let dir_owned = q.directory.clone();
                    let (found, matched) = tokio::task::spawn_blocking(move || {
                        if !cat.root_live_for(&opened) {
                            return (None, false);
                        }
                        let chosen = pick_tree(&cat, slug_owned.as_deref(), dir_owned.as_deref());
                        let matched = chosen.is_some();
                        (chosen.filter(|t| t.contains_live(&t.path)).cloned(), matched)
                    })
                    .await
                    .unwrap_or((None, false));
                    if let Some(tree) = found {
                        return Ok(crate::worktrees::linked::scope(w, &tree));
                    }
                    if !matched && !hit.registered_only && !hit.from_cache {
                        return Err(not_owned());
                    }
                }
                crate::worktrees::linked::HttpSnapshot::NonGit | crate::worktrees::linked::HttpSnapshot::MissingGit => {
                    if !hit.from_cache {
                        return Err(not_owned());
                    }
                }
            }
        }
        let hit = Box::pin(crate::diagnostics::suppress(crate::worktrees::linked::http_read(
            app,
            &w,
            crate::worktrees::linked::ReadMode::Validated,
        )))
        .await
        .map_err(|_| not_owned())?;
        let cat = hit.snapshot.catalogue().ok_or_else(not_owned)?;
        let (found, root_live, stale, admin_changed) = {
            let cat_clone = std::sync::Arc::clone(&cat);
            let opened = w.path.clone();
            let slug_owned = slug.map(str::to_owned);
            let dir_owned = q.directory.clone();
            let check_live = hit.from_cache;
            let check_admin = hit.from_cache && hit.refreshed_on_miss;
            tokio::task::spawn_blocking(move || {
                let root_live = !check_live || cat_clone.root_live_for(&opened);
                let (tree, stale) = if root_live {
                    let chosen = pick_tree(&cat_clone, slug_owned.as_deref(), dir_owned.as_deref());
                    let live_tree = chosen.filter(|t| !check_live || t.contains_live(&t.path)).cloned();
                    (live_tree.clone(), chosen.is_some() && live_tree.is_none())
                } else {
                    (None, false)
                };
                let admin_changed =
                    check_admin && root_live && tree.is_none() && !stale && cat_clone.worktrees_admin_changed();
                (tree, root_live, stale, admin_changed)
            })
            .await
            .unwrap_or((None, false, false, false))
        };
        if let Some(tree) = found {
            return Ok(crate::worktrees::linked::scope(w, &tree));
        }
        if hit.from_cache && (!root_live || stale || !hit.refreshed_on_miss || admin_changed) {
            let retry_mode = if root_live && !stale {
                crate::worktrees::linked::ReadMode::RefreshOnMiss(hit.generation)
            } else {
                crate::worktrees::linked::ReadMode::Fresh
            };
            let fresh =
                Box::pin(crate::diagnostics::suppress(crate::worktrees::linked::http_read(app, &w, retry_mode)))
                    .await
                    .map_err(|_| not_owned())?;
            let cat = fresh.snapshot.catalogue().ok_or_else(not_owned)?;
            let cat_clone = std::sync::Arc::clone(&cat);
            let slug_owned = slug.map(str::to_owned);
            let dir_owned = q.directory.clone();
            let check_live = fresh.from_cache;
            let resolved = tokio::task::spawn_blocking(move || {
                match pick_tree(&cat_clone, slug_owned.as_deref(), dir_owned.as_deref()) {
                    Some(t) if !check_live || t.contains_live(&t.path) => Some(Ok(t.clone())),
                    Some(_) => Some(Err(())),
                    None => None,
                }
            })
            .await
            .unwrap_or(None);
            match resolved {
                Some(Ok(tree)) => return Ok(crate::worktrees::linked::scope(w, &tree)),
                Some(Err(())) => {
                    let forced = Box::pin(crate::diagnostics::suppress(crate::worktrees::linked::http_read(
                        app,
                        &w,
                        crate::worktrees::linked::ReadMode::Fresh,
                    )))
                    .await
                    .map_err(|_| not_owned())?;
                    let cat = forced.snapshot.catalogue().ok_or_else(not_owned)?;
                    let tree = pick_tree(&cat, slug, q.directory.as_deref()).ok_or_else(not_owned)?;
                    return Ok(crate::worktrees::linked::scope(w, tree));
                }
                None => return Err(not_owned()),
            }
        }
        return Err(not_owned());
    }
    directory(&w, q.directory.as_deref())?;
    Ok(w)
}
