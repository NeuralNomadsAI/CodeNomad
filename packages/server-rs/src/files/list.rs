//! `GET /api/workspaces/:id/files`: directory listing with link guards and optional `.gitignore` filtering.
use super::{
    Input, directory_identity, host_identity, io_error, links, relative, root, select, unavailable, watch,
    workspace_path,
};
use crate::{
    Error, Shared,
    fs_util::ignore::{Decision, DirectoryMatcher, IgnoreLayer},
};
use axum::{
    Json,
    extract::{Path as Route, Query, State},
};
use serde_json::{Value, json};
use std::time::SystemTime;

#[cfg(windows)]
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;

fn has_reparse_point(meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    {
        let _ = meta;
        false
    }
}

/// Link check used only for admitting a root `.git` entry: rejects symlinks and junctions
/// while keeping non-link Windows reparse points (OneDrive, WOF/CompactOS, dedup, ProjFS)
/// where `read_link` fails.
pub(super) fn is_dot_git_link(is_symlink: bool, reparse_point: bool, read_link_ok: impl FnOnce() -> bool) -> bool {
    is_symlink || (reparse_point && read_link_ok())
}

/// Every non-`.git` symlink or Windows reparse point (including reparse points `read_link` cannot
/// decode such as bind links, WCI, NFS, or SMB/DFS) must run `links::guard_path` before following.
pub(super) fn needs_link_guard(is_symlink: bool, reparse_point: bool) -> bool {
    is_symlink || reparse_point
}

pub async fn list(
    State(app): State<Shared>,
    Route(id): Route<String>,
    Query(q): Query<Input>,
) -> Result<Json<Value>, Error> {
    let w = select(&app, &id, &q).await?;
    let key = workspace_path(&w.path, q.path.as_deref().unwrap_or("."), true)?;
    root(&w)?;
    // Canonicalize once and guard that exact resolved directory so a concurrent
    // link swap between guarding `key` and opening `physical` cannot expose `.git`.
    let physical = match crate::fs_util::paths::canonicalize(links::target(&w.path, &key)) {
        Ok(real) => {
            links::guard_resolved(&w.path, &real)?;
            real
        }
        Err(err) => {
            links::guard(&w.path, &key)?;
            return Err(io_error(err));
        }
    };
    watch::observe(&app, &w, &key, &physical);
    let workspace_path = w.path.clone();
    let app_for_list = app.clone();
    let entries = tokio::task::spawn_blocking(move || -> Result<Vec<Value>, Error> {
        let respect_gitignore = app_for_list.settings.respect_gitignore();
        let ignore_layer = match IgnoreLayer::for_directory(&workspace_path, &key, &physical, respect_gitignore, false)
        {
            DirectoryMatcher::IgnoredAncestry => return Ok(Vec::new()),
            DirectoryMatcher::Active(layer) => layer,
        };
        let mut entries = Vec::new();
        for entry in std::fs::read_dir(&physical).map_err(io_error)? {
            let entry = entry.map_err(io_error)?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let p = if key == "." { name.to_owned() } else { format!("{key}/{name}") };
            let entry_path = entry.path();
            // Classify symlinks and Windows reparse points from `DirEntry::metadata()` so plain
            // children of the already-guarded canonical directory skip `canonicalize`.
            let Ok(entry_meta) = entry.metadata() else { continue };
            let is_symlink = entry_meta.file_type().is_symlink();
            let is_reparse = has_reparse_point(&entry_meta);
            let is_root_dot_git_name = key == "."
                && (name == ".git" || cfg!(any(windows, target_os = "macos")) && name.eq_ignore_ascii_case(".git"));
            // Solid's Workspace tree lists `.git` alongside sibling root entries (including
            // non-link reparse points such as WOF/OneDrive), while reads, writes and
            // symlink/junction traversal into `.git` stay blocked by `relative`/`links`.
            let direct_dot_git = is_root_dot_git_name
                && !is_dot_git_link(is_symlink, is_reparse, || std::fs::read_link(&entry_path).is_ok());
            if !direct_dot_git && relative(&p, false).is_err() {
                continue;
            }
            let guard_link = !direct_dot_git && needs_link_guard(is_symlink, is_reparse);
            if guard_link && links::guard_path(&workspace_path, entry_path.clone()).is_err() {
                continue;
            }
            // On Windows, `DirEntry::metadata()` comes from `WIN32_FIND_DATAW`, which can lag
            // for hard-linked or open files; query live `metadata` (`GetFileAttributesExW`) while
            // still skipping `canonicalize`. On Unix, `DirEntry::metadata()` is `lstat(2)` on
            // the live inode directly, so only symlinks need a following `stat(2)`.
            let Ok(m) = (if direct_dot_git {
                #[cfg(windows)]
                {
                    std::fs::symlink_metadata(&entry_path)
                }
                #[cfg(not(windows))]
                {
                    Ok(entry_meta)
                }
            } else if guard_link || cfg!(windows) {
                std::fs::metadata(&entry_path)
            } else {
                Ok(entry_meta)
            }) else {
                continue;
            };
            if !m.is_dir() && !m.is_file() {
                continue;
            }
            if !direct_dot_git && IgnoreLayer::check(ignore_layer.as_ref(), &p, m.is_dir()) == Decision::Ignored {
                continue;
            }
            let modified = m.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            let mut row = json!({"name":name,"path":p,"absolutePath":workspace_path.join(&p),
                "type":if m.is_dir(){"directory"}else{"file"},
                "modifiedAt": crate::shared::time::system_time_rfc3339_millis(modified)});
            if m.is_dir() {
                let identity =
                    if direct_dot_git { directory_identity(&entry_path) } else { host_identity(&entry_path) };
                row["directoryIdentity"] = json!(identity.unwrap_or_default());
            } else {
                row["size"] = json!(m.len());
            }
            entries.push(row);
        }
        entries.sort_by_cached_key(|r| r["name"].as_str().unwrap_or_default().to_lowercase());
        Ok(entries)
    })
    .await
    .map_err(|_| unavailable())??;
    app.workspace(&id)?;
    Ok(Json(json!(entries)))
}

#[cfg(test)]
#[path = "ignore_tests.rs"]
mod tests;
