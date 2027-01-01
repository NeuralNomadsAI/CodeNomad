//! Workspace change event emission helpers tied to the worktree inventory cache.
use super::{HttpLane, HttpSnapshot};
use crate::App;
use serde_json::json;
use uuid::Uuid;

/// Emit `workspace.worktreesChanged` under `app.inner` only while the workspace is still alive,
/// matching `App::remove` so it can never trail `workspace.stopped`.
pub(crate) fn emit_worktrees_changed(app: &App, workspace_id: Uuid) {
    let workspaces = app.inner.lock().unwrap();
    if workspaces.workspaces.iter().any(|item| item.id == workspace_id) {
        app.emit(json!({"type":"workspace.worktreesChanged","workspaceId":workspace_id}));
    }
}

/// Returns `true` when `candidate` is `root` itself or a descendant with no `.git` marker
/// at `candidate` or any intermediate ancestor below `root` (excluding nested independent repos).
fn belongs_to_initialized_root(root: &std::path::Path, candidate: &std::path::Path) -> bool {
    if !candidate.starts_with(root) {
        return false;
    }
    if candidate == root {
        return true;
    }
    let mut cur = candidate;
    while cur != root {
        match std::fs::symlink_metadata(cur.join(".git")) {
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            _ => return false,
        }
        let Some(parent) = cur.parent() else {
            return false;
        };
        cur = parent;
    }
    true
}

/// Emit `workspace.worktreesChanged` and `workspace.filesChanged` for every live workspace at
/// `root` or beneath `root` without an intervening `.git` repository boundary.
pub(crate) async fn emit_git_init_changed(app: &App, root: &std::path::Path) {
    let candidates: Vec<(Uuid, std::path::PathBuf)> = {
        let workspaces = app.inner.lock().unwrap();
        workspaces
            .workspaces
            .iter()
            .filter(|item| item.path.starts_with(root))
            .map(|item| (item.id, item.path.clone()))
            .collect()
    };
    if candidates.is_empty() {
        return;
    }
    let root = root.to_path_buf();
    let eligible: std::collections::HashSet<Uuid> = tokio::task::spawn_blocking(move || {
        candidates.into_iter().filter(|(_, path)| belongs_to_initialized_root(&root, path)).map(|(id, _)| id).collect()
    })
    .await
    .unwrap_or_default();
    if eligible.is_empty() {
        return;
    }
    let workspaces = app.inner.lock().unwrap();
    for item in &workspaces.workspaces {
        if eligible.contains(&item.id) {
            app.emit(json!({"type":"workspace.filesChanged","workspaceId":item.id,"changes":[{"directory":item.path,"path":"."}]}));
            app.emit(json!({"type":"workspace.worktreesChanged","workspaceId":item.id}));
        }
    }
}

pub(crate) fn emit_git_changed(
    app: &App,
    opened: &std::path::Path,
    directory: &std::path::Path,
    registered: &std::path::Path,
) {
    let store = app.inner.lock().unwrap();
    let cache = app.linked_events.lock().unwrap();
    for workspace in &store.workspaces {
        let target = if workspace.path == opened {
            Some(directory)
        } else {
            // A cold Git read can populate only Registered. Choose the latest published
            // inventory before looking up the checkout, since a newer list can remove it.
            [HttpLane::Discovery, HttpLane::Registered]
                .into_iter()
                .filter_map(|lane| cache.http_entries.get(&(workspace.id, lane)))
                .filter(|entry| entry.value.is_some())
                .max_by_key(|entry| entry.generation)
                .and_then(|entry| match entry.value.as_ref()? {
                    HttpSnapshot::Git(catalogue) => catalogue.registered_projection(registered),
                    _ => None,
                })
                .filter(|tree| !tree.nested_missing)
                .map(|tree| tree.path.as_path())
        };
        if let Some(target) = target {
            app.emit(json!({"type":"workspace.filesChanged","workspaceId":workspace.id,"changes":[{"directory":target,"path":"."}]}));
        }
    }
}
