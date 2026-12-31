//! Unified filesystem-only and last-known-catalogue lookup for read routes
//! (`session.get`, `message.list`, `session-history/*`) and writes of a conversation's row alone.
//!
//! Serves hits from any lane's last-known catalogue (even expired or invalidated) after
//! verifying the checkout on disk with filesystem reads only, and settles cold / post-restart
//! folders via `strict_discover_checkout` without awaiting Git. The caller refreshes the
//! inventory after the response (`refresh_after_read`).
use super::super::git_discovery::{StrictCheckout, strict_discover_checkout};
use super::super::{DirectoryAuthority, DirectoryProof, ProofMode, catalogue_proof};
use super::directory::{MediaRequest, Permit, bind_authority, canonical_root_proof};
use super::directory_anchor;
use crate::worktrees::{
    VerifiedPlacement,
    inventory::{
        LastKnownLookup, Tree, checkout_slug, config_keeps_worktree, default_owner, last_known_catalogue,
        physical_checkout,
    },
    linked::native_error,
};
use crate::{App, Workspace, fs_util::paths};
use std::path::{Path, PathBuf};

pub(in crate::worktrees) enum FsGitCheck {
    /// Both opened workspace and target belong to the same clean Git repository.
    SameRepo { root_tree: Box<Tree>, target_tree: Box<Tree>, same_checkout: bool, projected: PathBuf },
    /// Opened workspace is cleanly non-Git (canonical, no markers, no Git env overrides).
    CleanNonGit,
    /// Opened workspace is Git; external target is cleanly in another repository or non-Git.
    ForeignExternal,
    /// Opened workspace is Git; target inside the workspace root is another Git repository.
    NestedForeign,
    /// Ambiguous layout, env override, dubious owner, or I/O error: fall back to scan.
    Indeterminate,
}

fn build_same_repo(
    scope: &Path,
    opened: &Path,
    anchor: &Path,
    ws: StrictCheckout,
    target: StrictCheckout,
) -> FsGitCheck {
    if !target.root.starts_with(scope) {
        return FsGitCheck::Indeterminate;
    }
    if !config_keeps_worktree(&target.common, &target.admin) {
        return FsGitCheck::Indeterminate;
    }
    let Ok(ws_physical) = physical_checkout(opened, ws.root, ws.admin, ws.common, None) else {
        return FsGitCheck::Indeterminate;
    };
    let Ok(t_physical) = physical_checkout(anchor, target.root, target.admin, target.common, None) else {
        return FsGitCheck::Indeterminate;
    };
    if ws_physical.common_id != t_physical.common_id || !default_owner(&ws_physical) || !default_owner(&t_physical) {
        return FsGitCheck::Indeterminate;
    }
    let Ok(tail) = opened.strip_prefix(&ws_physical.root) else {
        return FsGitCheck::Indeterminate;
    };
    let projected = if tail.as_os_str().is_empty() { t_physical.root.clone() } else { t_physical.root.join(tail) };
    let same_checkout = t_physical.root == ws_physical.root;
    let Ok(slug) = (if same_checkout { Ok("root".into()) } else { checkout_slug(&t_physical) }) else {
        return FsGitCheck::Indeterminate;
    };
    let Some(root_tree) = Tree::from_physical_projection(opened.to_path_buf(), ws_physical, "root".into()) else {
        return FsGitCheck::Indeterminate;
    };
    let Some(target_tree) = (if same_checkout {
        Some(root_tree.clone())
    } else {
        Tree::from_physical_projection(projected.clone(), t_physical, slug)
    }) else {
        return FsGitCheck::Indeterminate;
    };
    FsGitCheck::SameRepo {
        root_tree: Box::new(root_tree),
        target_tree: Box::new(target_tree),
        same_checkout,
        projected,
    }
}

/// Pure filesystem classification of `(opened, path, anchor)` with zero Git subprocesses.
pub(in crate::worktrees) fn fs_git_pair_proof(scope: &Path, opened: &Path, path: &Path, anchor: &Path) -> FsGitCheck {
    if paths::canonicalize(opened).ok().as_deref() != Some(opened) {
        return FsGitCheck::Indeterminate;
    }
    let external = !path.starts_with(opened);
    let ws = match strict_discover_checkout(opened) {
        Ok(Some(ws)) => ws,
        Ok(None) => return FsGitCheck::CleanNonGit,
        Err(()) => return FsGitCheck::Indeterminate,
    };
    // A moved worktree has no marker: without this it would pass for a foreign folder.
    if !config_keeps_worktree(&ws.common, &ws.admin) {
        return FsGitCheck::Indeterminate;
    }
    let target = match strict_discover_checkout(anchor) {
        Ok(Some(target)) => target,
        Ok(None) if external => return FsGitCheck::ForeignExternal,
        _ => return FsGitCheck::Indeterminate,
    };
    if ws.common != target.common {
        return if external { FsGitCheck::ForeignExternal } else { FsGitCheck::NestedForeign };
    }
    build_same_repo(scope, opened, anchor, ws, target)
}

/// `path` lies below the project folder of a live checkout of the opened repository and holds no
/// repository of its own.
pub(in crate::worktrees) fn plain_subfolder(scope: &Path, opened: &Path, path: &Path) -> bool {
    matches!(
        fs_git_pair_proof(scope, opened, path, path),
        FsGitCheck::SameRepo { target_tree, projected, .. }
            if path != projected && path.starts_with(&projected) && target_tree.owns_path(&projected)
    )
}

/// Event routing from the filesystem alone; `None` leaves the event to Git.
pub(in crate::worktrees) fn fs_event_owner(scope: &Path, opened: &Path, target: &Path) -> Option<bool> {
    let external = !target.starts_with(opened);
    // A removed checkout is answered by the folder that held it.
    let anchor = directory_anchor(target).ok().flatten().unwrap_or(target);
    match fs_git_pair_proof(scope, opened, target, anchor) {
        FsGitCheck::SameRepo { root_tree, target_tree, same_checkout, projected } => {
            if !target.starts_with(&projected) {
                return external.then_some(false);
            }
            let source = (!same_checkout || external).then_some(root_tree);
            DirectoryProof::from_media_trees(target_tree, source, external).live(target).then_some(true)
        }
        // Without Git, only `root_only` can tell whether subfolders are owned.
        FsGitCheck::CleanNonGit => external.then_some(false),
        FsGitCheck::ForeignExternal => Some(false),
        FsGitCheck::NestedForeign | FsGitCheck::Indeterminate => None,
    }
}

pub(in crate::worktrees) enum FastPlacement {
    Owned(VerifiedPlacement),
    NotOwned { elsewhere: bool },
    Indeterminate,
}

/// Unified fast read lookup for `placement_for` reads (`session.get`).
pub(in crate::worktrees) async fn resolve_read_placement(app: &App, w: &Workspace, path: &Path) -> FastPlacement {
    match last_known_catalogue(app, w, None) {
        LastKnownLookup::MissingGit => return FastPlacement::Indeterminate,
        LastKnownLookup::Git(catalogue) => {
            let opened = w.path.clone();
            let target = path.to_path_buf();
            let hit = tokio::task::spawn_blocking(move || {
                catalogue.root_live_for(&opened).then(|| catalogue.by_canonical_directory(&target).cloned()).flatten()
            })
            .await
            .unwrap_or(None);
            if let Some(tree) = hit {
                return FastPlacement::Owned(VerifiedPlacement::with_tree(Box::new(tree)));
            }
        }
        LastKnownLookup::None => {}
    }

    let scope = app.scope.clone();
    let opened = w.path.clone();
    let target = path.to_path_buf();
    tokio::task::spawn_blocking(move || {
        match fs_git_pair_proof(&scope, &opened, &target, &target) {
            // A folder belongs to its nearest checkout: another repository never reaches this arm.
            // A checkout that fails its live check is left to the scan.
            FsGitCheck::SameRepo { target_tree, projected, .. }
                if target.starts_with(&projected) && target_tree.owns_path(&projected) =>
            {
                let folder = (target != projected).then(|| target.clone());
                FastPlacement::Owned(VerifiedPlacement { folder, ..VerifiedPlacement::with_tree(target_tree) })
            }
            FsGitCheck::SameRepo { .. } => FastPlacement::Indeterminate,
            FsGitCheck::CleanNonGit => match strict_discover_checkout(&target) {
                Ok(None) if target.starts_with(&opened) => {
                    let folder = Some(target.clone());
                    FastPlacement::Owned(VerifiedPlacement {
                        slug: "root".into(),
                        tree: None,
                        any_spelling: false,
                        folder,
                    })
                }
                result => FastPlacement::NotOwned { elsewhere: result.is_ok() },
            },
            FsGitCheck::NestedForeign | FsGitCheck::ForeignExternal => FastPlacement::NotOwned { elsewhere: true },
            FsGitCheck::Indeterminate => FastPlacement::Indeterminate,
        }
    })
    .await
    .unwrap_or(FastPlacement::Indeterminate)
}

pub(super) enum FastMedia {
    Resolved(Option<DirectoryProof>),
    Indeterminate,
}

/// Unified fast read lookup for `media_directory_with_slot` when `!strict_media`
/// (`message.list`, `session-history/*`).
pub(super) async fn try_fast_media_directory(
    req: &MediaRequest<'_>,
    anchor: &Path,
    slot: Option<Permit>,
) -> Result<FastMedia, crate::Error> {
    for _ in 0..4 {
        let authority = DirectoryAuthority::capture(req.app, req.workspace);
        match last_known_catalogue(req.app, req.workspace, Some(req.endpoint)) {
            LastKnownLookup::MissingGit => return Ok(FastMedia::Indeterminate),
            LastKnownLookup::Git(catalogue) => {
                let opened = req.workspace.path.clone();
                let target = req.path.to_path_buf();
                let external = req.external;
                let held = slot.clone();
                let proof = tokio::task::spawn_blocking(move || {
                    let _slot = held;
                    if !catalogue.root_live_for(&opened) {
                        return None;
                    }
                    catalogue_proof(&catalogue, &target, external, ProofMode::Media).filter(|p| p.live(&target))
                })
                .await
                .ok()
                .flatten();
                if !req.is_current() {
                    return Err(native_error());
                }
                if !authority.current(req.app) {
                    continue;
                }
                if let Some(proof) = proof {
                    return Ok(FastMedia::Resolved(bind_authority(authority, Some(proof))));
                }
            }
            LastKnownLookup::None => {}
        }

        let scope = req.app.scope.clone();
        let opened = req.workspace.path.clone();
        let target = req.path.to_path_buf();
        let anchor_owned = anchor.to_path_buf();
        let external = req.external;
        let held = slot.clone();
        enum FsStep {
            GitProof(DirectoryProof),
            NonGitRoot,
            Denied,
            Indeterminate,
        }
        let step = tokio::task::spawn_blocking(move || {
            let _slot = held;
            match fs_git_pair_proof(&scope, &opened, &target, &anchor_owned) {
                FsGitCheck::SameRepo { root_tree, target_tree, same_checkout, projected } => {
                    if !target.starts_with(&projected) {
                        return FsStep::Indeterminate;
                    }
                    let source = (!same_checkout || external).then_some(root_tree);
                    let proof = DirectoryProof::from_media_trees(target_tree, source, external);
                    if proof.live(&target) { FsStep::GitProof(proof) } else { FsStep::Indeterminate }
                }
                FsGitCheck::CleanNonGit => {
                    if !external {
                        FsStep::NonGitRoot
                    } else {
                        FsStep::Denied
                    }
                }
                FsGitCheck::ForeignExternal => FsStep::Denied,
                FsGitCheck::NestedForeign | FsGitCheck::Indeterminate => FsStep::Indeterminate,
            }
        })
        .await
        .unwrap_or(FsStep::Indeterminate);

        if !req.is_current() {
            return Err(native_error());
        }
        if !authority.current(req.app) {
            continue;
        }
        return match step {
            FsStep::GitProof(proof) => Ok(FastMedia::Resolved(bind_authority(authority, Some(proof)))),
            FsStep::NonGitRoot => Ok(FastMedia::Resolved(canonical_root_proof(&req.workspace.path, false, slot).await)),
            FsStep::Denied => Ok(FastMedia::Resolved(None)),
            FsStep::Indeterminate => Ok(FastMedia::Indeterminate),
        };
    }
    Err(native_error())
}
