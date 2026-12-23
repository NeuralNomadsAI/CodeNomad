//! Session-level ownership resolution shared by Direct delivery, agent Direct/Memory bridges,
//! quota recovery, and the Missions engine. Prefers an open owning workspace when present;
//! otherwise resolves ownership directly from the session's existing directory and checkout root
//! within `App::scope` without registering a workspace.
use std::path::{Path, PathBuf};

use super::{Owned, git_discovery, resolve_session_ownership};
use crate::{App, Workspace};

fn lexically_admitted_standalone(scope: &Path, directory: &str) -> bool {
    use crate::fs_util::paths::{local_absolute, unc_share_absolute, under};
    // A UNC scope also admits a mapped-drive alias, confined by the canonical check. Everything else, an empty
    // scope included, goes through `under`, which refuses a network share no open project anchors.
    let alias = scope.to_str().is_some_and(unc_share_absolute) && local_absolute(directory);
    alias || under(scope, Path::new(directory))
}

fn canonical_in_scope(scope: &Path, real: PathBuf) -> Option<PathBuf> {
    (real.is_dir() && crate::fs_util::paths::under(scope, &real)).then_some(real)
}

/// Canonicalizes an existing session directory under `scope` without needing an open workspace.
/// Refuses out-of-scope, nonexistent, non-directory, device and verbatim paths, foreign UNC paths, and with an
/// empty scope every network share.
pub(crate) fn canonical_standalone(scope: &Path, directory: &str) -> Option<PathBuf> {
    if !lexically_admitted_standalone(scope, directory) {
        return None;
    }
    let checked = crate::bench::checked_fixture_path(Path::new(directory)).ok()?;
    let real = crate::fs_util::paths::canonicalize(checked).ok()?;
    canonical_in_scope(scope, real)
}

/// Resolves an existing session directory and its checkout root directly from `app.scope` when no
/// open workspace owns it. In `strict` mode (used by automation ownership probes), an unreadable
/// directory or broken/ambiguous Git layout returns `Err(())` rather than a clean refusal.
pub(crate) async fn resolve_standalone_checked(app: &App, directory: &str, strict: bool) -> Result<Option<Owned>, ()> {
    if !lexically_admitted_standalone(&app.scope, directory) {
        return Ok(None);
    }
    let scope = app.scope.clone();
    let raw = directory.to_owned();
    let physical = tokio::task::spawn_blocking(move || -> Result<Option<PathBuf>, ()> {
        let Ok(checked) = crate::bench::checked_fixture_path(Path::new(&raw)) else {
            return Ok(None);
        };
        let real = match crate::fs_util::paths::canonicalize(checked) {
            Ok(real) => real,
            Err(err) if strict && err.kind() != std::io::ErrorKind::NotFound => return Err(()),
            Err(_) => return Ok(None),
        };
        Ok(canonical_in_scope(&scope, real))
    })
    .await
    .map_err(|_| ())??;
    let Some(physical) = physical else {
        return Ok(None);
    };
    let checkout = match git_discovery::strict_checkout(&physical).await {
        Ok(Some(layout)) => layout.root,
        Ok(None) => physical.clone(),
        Err(()) if strict => return Err(()),
        Err(()) => git_discovery::repository_root(&physical).await,
    };
    // Like `fence::checkout_root`, never above the authorized root.
    let checkout = if crate::fs_util::paths::under(&app.scope, &checkout) { checkout } else { physical.clone() };
    Ok(Some(Owned { directory: physical.to_string_lossy().into_owned(), checkout }))
}

/// Captures `(checkout_root, common_dir, common_file_id)` when `physical` lies inside a validated
/// Git checkout; returns `None` for non-Git folders or ambiguous/unreadable layouts.
pub(crate) fn capture_standalone_git_common(physical: &Path) -> Option<(PathBuf, PathBuf, String)> {
    let layout = git_discovery::strict_discover_checkout(physical).ok()??;
    let common_id = crate::fs_util::host_identity(&layout.common).ok()?;
    Some((layout.root, layout.common, common_id))
}

/// Synchronous liveness check for a session target verified without a pinned workspace.
pub(crate) fn standalone_checkout_live(
    scope: &Path,
    raw_dir: &str,
    physical: &Path,
    file_id: &str,
    checkout: &Path,
    checkout_id: &str,
    git_common: Option<&(PathBuf, String)>,
) -> bool {
    let Some(current_physical) = canonical_standalone(scope, raw_dir) else {
        return false;
    };
    if current_physical != physical || crate::fs_util::host_identity(&current_physical).ok().as_deref() != Some(file_id)
    {
        return false;
    }
    if crate::fs_util::paths::canonicalize(checkout).ok().as_deref() != Some(checkout)
        || crate::fs_util::host_identity(checkout).ok().as_deref() != Some(checkout_id)
        || !physical.starts_with(checkout)
    {
        return false;
    }
    if let Some((common_path, common_id)) = git_common {
        let Ok(Some(current)) = git_discovery::strict_discover_checkout(physical) else {
            return false;
        };
        if current.root != checkout
            || current.common != *common_path
            || crate::fs_util::host_identity(&current.common).ok().as_deref() != Some(common_id.as_str())
        {
            return false;
        }
    }
    true
}

/// Like `resolve_session_ownership`, but when no open project owns `directory` it resolves the folder and its
/// checkout root under `app.scope`, without registering a workspace.
pub(crate) async fn resolve_session_target(app: &App, directory: &str) -> Option<(Option<Workspace>, Owned)> {
    // Snapshot the initial physical identity before scanning workspaces so a symlink/junction
    // retargeted mid-resolution cannot silently fall through to standalone ownership.
    let initial_target = if app.inner.lock().unwrap().workspaces.is_empty() {
        None
    } else {
        let scope = app.scope.clone();
        let raw = directory.to_owned();
        tokio::task::spawn_blocking(move || {
            let physical = canonical_standalone(&scope, &raw)?;
            let id = crate::fs_util::host_identity(&physical).ok()?;
            Some((physical, id))
        })
        .await
        .ok()
        .flatten()
    };

    if let Some((w, owned)) = resolve_session_ownership(app, directory).await {
        return Some((Some(w), owned));
    }

    let owned = resolve_standalone_checked(app, directory, false).await.ok().flatten()?;
    if let Some((initial_path, initial_id)) = initial_target {
        let current_path = PathBuf::from(&owned.directory);
        let unchanged = tokio::task::spawn_blocking(move || {
            current_path == initial_path
                && crate::fs_util::host_identity(&current_path).ok().as_deref() == Some(initial_id.as_str())
        })
        .await
        .unwrap_or(false);
        if !unchanged {
            return None;
        }
    }
    Some((None, owned))
}

pub(crate) async fn resolve_session_directory(app: &App, directory: &str) -> Option<String> {
    resolve_session_target(app, directory).await.map(|(_, owned)| owned.directory)
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    /// A conversation on a network share needs its project open.
    #[test]
    fn an_empty_scope_admits_no_network_share() {
        let anywhere = Path::new("");
        assert!(lexically_admitted_standalone(anywhere, r"C:\Work\project"));
        assert!(!lexically_admitted_standalone(anywhere, r"\\host\share\project"));
    }
}
