//! Media-path resolution, anchor discovery, and directory ownership checks for session media/events.
mod directory;
mod read_fast;
mod step;

pub(crate) use directory::{
    awaited_media_directory, catalogue_owns_event, catalogue_owns_event_if_root_live, media_directory,
    media_directory_with_slot, refresh_after_read,
};
pub(in crate::worktrees) use read_fast::{
    FastPlacement, FsGitCheck, fs_event_owner, fs_git_pair_proof, plain_subfolder, resolve_read_placement,
};

#[cfg(windows)]
use crate::fs_util::paths;
use std::borrow::Cow;
use std::path::{Component, Path, PathBuf};
use step::{WalkContext, WalkState, consume_scope_prefix, flush_canonicalize, walk_components};

/// A missing child is owned through its nearest existing directory, never
/// through a file or an unresolved link. I/O failures stay indeterminate (`Err`).
pub(crate) fn directory_anchor(path: &Path) -> Result<Option<&Path>, ()> {
    for ancestor in path.ancestors() {
        match std::fs::symlink_metadata(ancestor) {
            Ok(metadata) => return Ok(metadata.is_dir().then_some(ancestor)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
            Err(error) if error.kind() == std::io::ErrorKind::NotADirectory => return Ok(None),
            Err(_) => return Err(()),
        }
    }
    Ok(None)
}

#[cfg(windows)]
fn is_windows_drive_path(raw: &str) -> bool {
    let b = raw.as_bytes();
    b.len() >= 3
        && b[0].is_ascii_alphabetic()
        && b[1] == b':'
        && matches!(b[2], b'\\' | b'/')
        && !raw[2..].contains(':')
}

#[cfg(windows)]
fn rebase_drive_onto_unc(real_drive: PathBuf, raw: &str) -> Option<PathBuf> {
    let mut rebased = real_drive;
    let mut depth = 0usize;
    for comp in Path::new(raw).components().skip(2) {
        match comp {
            Component::ParentDir => {
                depth = depth.checked_sub(1)?;
                rebased.push(comp.as_os_str());
            }
            Component::Normal(seg) => {
                depth += 1;
                rebased.push(seg);
            }
            Component::CurDir => {}
            _ => return None,
        }
    }
    Some(rebased)
}

#[cfg(windows)]
fn resolve_drive_against_unc_anchor<'a>(
    scope: &Path,
    anchor: Option<&Path>,
    raw: &'a str,
    scope_is_unc: bool,
) -> Result<Option<Cow<'a, Path>>, ()> {
    let drive_root = format!("{}:\\", raw.as_bytes()[0] as char);
    let real_drive = match paths::canonicalize(&drive_root) {
        Ok(r) => Some(r),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => return Err(()),
    };
    let matches_unc = real_drive.as_ref().is_some_and(|r| {
        (!scope_is_unc || paths::same_unc_share(scope, r)) && anchor.is_some_and(|a| paths::same_unc_share(a, r))
    });
    if matches_unc {
        return Ok(rebase_drive_onto_unc(real_drive.unwrap(), raw).map(Cow::Owned));
    }
    if scope_is_unc || real_drive.as_ref().and_then(|r| r.to_str()).is_some_and(paths::unc_share_absolute) {
        return Ok(None);
    }
    Ok(Some(Cow::Borrowed(Path::new(raw))))
}

#[cfg(windows)]
fn normalize_raw_media_path<'a>(
    scope: &Path,
    anchor: Option<&Path>,
    raw: &'a str,
) -> Result<Option<Cow<'a, Path>>, ()> {
    let is_drive = is_windows_drive_path(raw);
    let is_anchored_unc =
        paths::valid_unc_prefix(raw) && anchor.is_some_and(|a| paths::same_unc_share(a, Path::new(raw)));
    if !is_drive && !is_anchored_unc {
        return Ok(None);
    }
    let scope_is_unc = scope.to_str().is_some_and(paths::unc_share_absolute);
    let anchor_is_unc = anchor.and_then(Path::to_str).is_some_and(paths::unc_share_absolute);
    if is_drive && anchor_is_unc {
        return resolve_drive_against_unc_anchor(scope, anchor, raw, scope_is_unc);
    }
    if is_drive && scope_is_unc {
        return Ok(None);
    }
    Ok(Some(Cow::Borrowed(Path::new(raw))))
}

#[cfg(not(windows))]
fn normalize_raw_media_path<'a>(
    _scope: &Path,
    _anchor: Option<&Path>,
    raw: &'a str,
) -> Result<Option<Cow<'a, Path>>, ()> {
    if !raw.starts_with('/') {
        return Ok(None);
    }
    Ok(Some(Cow::Borrowed(Path::new(raw))))
}

fn reanchor_vanished_path(ctx: &WalkContext<'_>, cur: &mut PathBuf) -> Result<Option<()>, ()> {
    let Some(existing) = directory_anchor(cur)?.map(Path::to_path_buf) else {
        return Ok(None);
    };
    let tail = cur.strip_prefix(&existing).ok().map(Path::to_path_buf);
    let mut base = WalkState { cur: existing, missing: false, needs_canonicalize: true, last_is_dir: false };
    if flush_canonicalize(ctx, &mut base)?.is_none() || base.missing {
        return Ok(None);
    }
    *cur = match tail {
        Some(t) if !t.as_os_str().is_empty() => base.cur.join(t),
        _ => base.cur,
    };
    Ok(Some(()))
}

/// Resolves `raw` under `scope` without performing filesystem I/O outside `scope`.
/// Returns `Ok(Some((resolved, anchor)))` when admitted, `Ok(None)` when refused as outside
/// scope/invalid/non-directory, and `Err(())` when an OS I/O error (`PermissionDenied`, etc.)
/// prevents verification.
pub(crate) fn resolve_media_path_checked(
    scope: &Path,
    anchor: Option<&Path>,
    raw: &str,
) -> Result<Option<(PathBuf, PathBuf)>, ()> {
    if raw.is_empty() || raw.len() > 32_768 || raw.contains('\0') {
        return Ok(None);
    }
    let Some(effective_raw) = normalize_raw_media_path(scope, anchor, raw)? else {
        return Ok(None);
    };
    // Check lexical `scope` prefix BEFORE any filesystem I/O so paths on other drives (including
    // Windows mapped SMB drives) or outside `scope` are rejected with zero filesystem calls.
    // Keep the raw components when canonicalizing the matched prefix so case-sensitive NTFS
    // siblings (`Projet` vs `projet`) are never silently rewritten onto `scope`.
    let scope_comps: Vec<Component<'_>> = scope.components().collect();
    let ctx = WalkContext { scope, scope_comps: &scope_comps, anchor };
    let mut comps = effective_raw.components();
    let Some((cur, last_is_dir)) = consume_scope_prefix(&ctx, &mut comps)? else {
        return Ok(None);
    };
    // Resolve symlinks component-by-component BEFORE applying `..` so a POSIX path like
    // `/workspace/link_to_foreign/..` resolves through `link_to_foreign` into `/foreign`
    // rather than being lexically collapsed back into `/workspace`.
    let mut state = WalkState { cur, missing: false, needs_canonicalize: false, last_is_dir };
    let mut hops_left = 40usize;
    if walk_components(&ctx, &mut state, &mut hops_left, comps)?.is_none() {
        return Ok(None);
    }
    let was_missing = state.missing;
    if flush_canonicalize(&ctx, &mut state)?.is_none() {
        return Ok(None);
    }
    if !was_missing && state.missing && reanchor_vanished_path(&ctx, &mut state.cur)?.is_none() {
        return Ok(None);
    }
    if !scope_comps.is_empty() && !state.cur.starts_with(scope) {
        return Ok(None);
    }
    if !state.missing && state.last_is_dir {
        return Ok(Some((state.cur.clone(), state.cur)));
    }
    let Some(anchor) = directory_anchor(&state.cur)?.map(Path::to_path_buf) else {
        return Ok(None);
    };
    Ok(Some((state.cur, anchor)))
}

pub(crate) fn resolve_media_path(scope: &Path, anchor: Option<&Path>, raw: &str) -> Option<(PathBuf, PathBuf)> {
    resolve_media_path_checked(scope, anchor, raw).ok().flatten()
}
