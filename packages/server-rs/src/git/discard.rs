//! Workspace-scoped Git discard (`POST /api/workspaces/:id/worktrees/:slug/git-discard`).
use super::{TWO_MIB, bad, conflict, head_exists, notify, repo_target, run, user_command};
use crate::{Error, Shared, files};
use axum::{
    Json,
    extract::{Path as Route, State},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    io,
    path::{Component, Path},
};

const MAX_DISCARD_PATHS: usize = 8192;

#[derive(Deserialize)]
pub struct Discard {
    pub(super) paths: Vec<String>,
    #[serde(default)]
    pub(super) staged: bool,
}

fn split_nul_set(bytes: &[u8]) -> HashSet<String> {
    String::from_utf8_lossy(bytes).split('\0').filter(|s| !s.is_empty()).map(str::to_owned).collect()
}

fn nul_stdin(paths: &[String]) -> Vec<u8> {
    let mut out = Vec::with_capacity(paths.iter().map(|p| p.len() + 1).sum());
    for p in paths {
        out.extend_from_slice(p.as_bytes());
        out.push(0);
    }
    out
}

/// Parses `git ls-files -s -z` records (`<mode> <oid> <stage>\t<path>\0`).
/// Rejects gitlinks (`160000`) and unmerged entries (`stage != 0`) upfront.
fn parse_index_stage_entries(bytes: &[u8], tracked: &mut HashSet<String>) -> Result<(), Error> {
    for rec in bytes.split(|&b| b == 0).filter(|r| !r.is_empty()) {
        let Some(tab) = rec.iter().position(|&b| b == b'\t') else {
            return Err(bad("Git read failed"));
        };
        let meta = std::str::from_utf8(&rec[..tab]).map_err(|_| bad("Git read failed"))?;
        let path = String::from_utf8_lossy(&rec[tab + 1..]).into_owned();
        let mut parts = meta.split_whitespace();
        let mode = parts.next().ok_or_else(|| bad("Git read failed"))?;
        let _oid = parts.next().ok_or_else(|| bad("Git read failed"))?;
        let stage = parts.next().ok_or_else(|| bad("Git read failed"))?;
        if mode == "160000" {
            return Err(bad("Discarding requires individual files"));
        }
        if stage != "0" {
            return Err(bad("Cannot discard conflicted path"));
        }
        tracked.insert(path);
    }
    Ok(())
}

/// Parses `git ls-tree -r -z HEAD` records (`<mode> <type> <oid>\t<path>\0`).
/// Rejects gitlinks (`160000`) upfront.
fn parse_head_tree_entries(bytes: &[u8], in_head: &mut HashSet<String>) -> Result<(), Error> {
    for rec in bytes.split(|&b| b == 0).filter(|r| !r.is_empty()) {
        let Some(tab) = rec.iter().position(|&b| b == b'\t') else {
            return Err(bad("Git read failed"));
        };
        let meta = std::str::from_utf8(&rec[..tab]).map_err(|_| bad("Git read failed"))?;
        let path = String::from_utf8_lossy(&rec[tab + 1..]).into_owned();
        let mode = meta.split_whitespace().next().ok_or_else(|| bad("Git read failed"))?;
        if mode == "160000" {
            return Err(bad("Discarding requires individual files"));
        }
        in_head.insert(path);
    }
    Ok(())
}

fn verify_canonical_parent(canon_root: &Path, root: &Path, rel: &str) -> Result<(), Error> {
    let full = crate::files::links::target(root, rel);
    let parent = full.parent().ok_or_else(|| bad("Failed to discard untracked file"))?;
    let canon_parent = dunce::canonicalize(parent).map_err(|_| bad("Failed to discard untracked file"))?;
    let mut expected = canon_root.to_path_buf();
    if let Some(rel_parent) = Path::new(rel).parent() {
        for comp in rel_parent.components() {
            match comp {
                Component::Normal(seg) => expected.push(seg),
                Component::CurDir => {}
                _ => return Err(bad("Failed to discard untracked file")),
            }
        }
    }
    if canon_parent != expected {
        return Err(bad("Failed to discard untracked file"));
    }
    Ok(())
}

pub async fn discard(
    State(app): State<Shared>,
    Route((id, slug)): Route<(String, String)>,
    Json(body): Json<Discard>,
) -> Result<Json<Value>, Error> {
    if body.paths.is_empty() || body.paths.len() > MAX_DISCARD_PATHS {
        return Err(bad("Invalid path count"));
    }
    let (w, tree) = repo_target(&app, &id, &slug).await?;
    let admitted = crate::worktrees::fence::admit(&[crate::worktrees::fence::identity(tree.registered())])?;
    app.workspace(&id)?;
    let w_check = w.clone();
    let items = body.paths;
    let validated = tokio::task::spawn_blocking(move || -> Result<Vec<String>, Error> {
        files::root(&w_check)?;
        let mut seen = HashSet::with_capacity(items.len());
        let mut validated = Vec::with_capacity(items.len());
        for raw in items {
            if raw.is_empty() || raw.trim() != raw {
                return Err(bad("Invalid path"));
            }
            let p = files::relative(&raw, false)?;
            crate::files::links::guard(&w_check.path, &p)?;
            if seen.insert(p.clone()) {
                let target = crate::files::links::target(&w_check.path, &p);
                if std::fs::symlink_metadata(&target).is_ok_and(|m| m.is_dir())
                    || std::fs::metadata(&target).is_ok_and(|m| m.is_dir())
                {
                    return Err(bad("Discarding requires individual files"));
                }
                validated.push(p);
            }
        }
        Ok(validated)
    })
    .await
    .map_err(|_| bad("Selected path is unavailable"))??;

    let include_staged = body.staged;
    tokio::spawn(async move {
        let _admitted = admitted;
        let root = user_command::run(&w.path, &["rev-parse", "--show-toplevel"]).await?;
        if root.code != 0
            || dunce::canonicalize(root.text().trim_end_matches(['\r', '\n'])).as_deref().ok()
                != Some(tree.registered())
            || !tree.contains_live(&w.path)
            || app.workspace(&id).is_err()
        {
            return Err(conflict("Worktree changed"));
        }
        let has_head = head_exists(&w.path).await?;
        let mut tracked_index = HashSet::new();
        let mut untracked = HashSet::new();
        let mut in_head = HashSet::new();
        for chunk in validated.chunks(64) {
            let mut idx_args = Vec::with_capacity(chunk.len() + 4);
            idx_args.extend(["ls-files", "-s", "-z", "--"]);
            idx_args.extend(chunk.iter().map(String::as_str));
            let idx_out = run(&w.path, &idx_args, TWO_MIB).await?;
            if idx_out.code != 0 {
                return Err(bad("Git read failed"));
            }
            parse_index_stage_entries(&idx_out.bytes, &mut tracked_index)?;

            let mut oth_args = Vec::with_capacity(chunk.len() + 5);
            oth_args.extend(["ls-files", "--others", "--exclude-standard", "-z", "--"]);
            oth_args.extend(chunk.iter().map(String::as_str));
            let oth_out = run(&w.path, &oth_args, TWO_MIB).await?;
            if oth_out.code != 0 {
                return Err(bad("Git read failed"));
            }
            untracked.extend(split_nul_set(&oth_out.bytes));

            if has_head {
                let mut head_args = Vec::with_capacity(chunk.len() + 5);
                head_args.extend(["ls-tree", "-r", "-z", "HEAD", "--"]);
                head_args.extend(chunk.iter().map(String::as_str));
                let head_out = run(&w.path, &head_args, TWO_MIB).await?;
                if head_out.code != 0 {
                    return Err(bad("Git read failed"));
                }
                parse_head_tree_entries(&head_out.bytes, &mut in_head)?;
            }
        }

        let mut restore_from_head_both = Vec::new();
        let mut restore_from_index_wt = Vec::new();
        let mut remove_staged_added = Vec::new();
        let mut remove_untracked = Vec::new();
        for p in &validated {
            let is_idx = tracked_index.contains(p);
            let is_head = in_head.contains(p);
            let is_untracked = untracked.contains(p);
            if !is_idx && !is_head && !is_untracked {
                return Err(bad("Selected path cannot be discarded"));
            }
            if include_staged {
                if is_head {
                    restore_from_head_both.push(p.clone());
                } else if is_idx {
                    remove_staged_added.push(p.clone());
                } else {
                    remove_untracked.push(p.clone());
                }
            } else if is_idx {
                restore_from_index_wt.push(p.clone());
            } else if is_untracked && !is_head {
                remove_untracked.push(p.clone());
            } else {
                // Path exists in HEAD but not in index (staged deletion or `git rm --cached`):
                // refusing unstaged discard avoids resurrecting a deleted file or deleting a cached-removed file.
                return Err(bad("Selected path cannot be discarded"));
            }
        }

        struct NotifyGuard<'a> {
            app: &'a crate::App,
            w: &'a crate::Workspace,
            mutated: bool,
        }
        impl Drop for NotifyGuard<'_> {
            fn drop(&mut self) {
                if self.mutated {
                    notify(self.app, self.w);
                }
            }
        }
        let mut guard = NotifyGuard { app: &app, w: &w, mutated: false };
        let verify_live = || {
            if !tree.contains_live(&w.path) || app.workspace(&id).is_err() {
                return Err(conflict("Worktree changed"));
            }
            Ok(())
        };
        if !restore_from_head_both.is_empty() {
            verify_live()?;
            let cmd = user_command::literal_command(
                &w.path,
                &[
                    "restore",
                    "--staged",
                    "--worktree",
                    "--source=HEAD",
                    "--pathspec-from-file=-",
                    "--pathspec-file-nul",
                ],
            );
            user_command::execute_with_stdin(cmd, nul_stdin(&restore_from_head_both)).await?.mutation()?;
            guard.mutated = true;
        }
        if !restore_from_index_wt.is_empty() {
            verify_live()?;
            let cmd = user_command::literal_command(
                &w.path,
                &["restore", "--worktree", "--pathspec-from-file=-", "--pathspec-file-nul"],
            );
            user_command::execute_with_stdin(cmd, nul_stdin(&restore_from_index_wt)).await?.mutation()?;
            guard.mutated = true;
        }
        if !remove_staged_added.is_empty() {
            verify_live()?;
            let cmd = user_command::literal_command(
                &w.path,
                &["rm", "-f", "--quiet", "--pathspec-from-file=-", "--pathspec-file-nul"],
            );
            user_command::execute_with_stdin(cmd, nul_stdin(&remove_staged_added)).await?.mutation()?;
            guard.mutated = true;
        }
        if !remove_untracked.is_empty() {
            verify_live()?;
            guard.mutated = true;
            let root_path = w.path.clone();
            tokio::task::spawn_blocking(move || -> Result<(), Error> {
                let canon_root =
                    dunce::canonicalize(&root_path).map_err(|_| bad("Failed to discard untracked file"))?;
                for p in remove_untracked {
                    crate::files::links::guard(&root_path, &p)?;
                    verify_canonical_parent(&canon_root, &root_path, &p)?;
                    let full = crate::files::links::target(&root_path, &p);
                    if std::fs::metadata(&full).is_ok_and(|m| m.is_dir()) {
                        return Err(bad("Discarding requires individual files"));
                    }
                    match std::fs::symlink_metadata(&full) {
                        Ok(meta) if meta.is_dir() => return Err(bad("Discarding requires individual files")),
                        Ok(_) => std::fs::remove_file(&full).map_err(|_| bad("Failed to discard untracked file"))?,
                        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                        Err(_) => return Err(bad("Failed to discard untracked file")),
                    }
                }
                Ok(())
            })
            .await
            .map_err(|_| bad("Failed to discard untracked file"))??;
        }
        drop(guard);
        Ok(Json(json!({"ok":true})))
    })
    .await
    .map_err(|_| conflict("Git outcome unavailable"))?
}
