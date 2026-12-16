//! Component-by-component media path resolution, symlink hopping, and scope confinement.
use super::super::reject_network_path_against;
use crate::fs_util::paths;
use std::ffi::OsStr;
use std::path::{Component, Components, Path, PathBuf};

pub(super) struct WalkContext<'a> {
    pub(super) scope: &'a Path,
    pub(super) scope_comps: &'a [Component<'a>],
    pub(super) anchor: Option<&'a Path>,
}

pub(super) struct WalkState {
    pub(super) cur: PathBuf,
    pub(super) missing: bool,
    pub(super) needs_canonicalize: bool,
    pub(super) last_is_dir: bool,
}

fn component_eq(a: Component<'_>, b: Component<'_>) -> bool {
    paths::same_component(a, b)
}

#[cfg(windows)]
fn path_starts_with_scope(scope: &Path, candidate: &Path) -> bool {
    let mut parts = candidate.components();
    scope.components().all(|s| parts.next().is_some_and(|c| component_eq(s, c)))
}

#[cfg(windows)]
fn is_windows_device_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default().trim_end_matches(' ').to_ascii_uppercase();
    let numbered = |prefix: &str| {
        stem.strip_prefix(prefix)
            .is_some_and(|n| matches!(n, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"))
    };
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$") || numbered("COM") || numbered("LPT")
}

fn is_symlink_or_reparse(meta: &std::fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}

fn is_resolvable_link(path: &Path, meta: &std::fs::Metadata) -> bool {
    is_symlink_or_reparse(meta) && (meta.file_type().is_symlink() || std::fs::read_link(path).is_ok())
}

fn match_scope_prefix_lexical(scope_comps: &[Component<'_>], comps: &mut Components<'_>) -> Option<PathBuf> {
    let mut cur = PathBuf::new();
    let mut matched = 0usize;
    while matched < scope_comps.len() {
        match comps.next()? {
            Component::CurDir => continue,
            Component::ParentDir => return None,
            comp if component_eq(comp, scope_comps[matched]) => {
                cur.push(comp.as_os_str());
                matched += 1;
            }
            _ => return None,
        }
    }
    Some(cur)
}

fn verify_scope_root(scope: &Path, matched: &Path) -> Result<Option<(PathBuf, bool)>, ()> {
    // Reject a configured `scope` root replaced by a symlink/junction BEFORE `canonicalize`
    // so we never perform filesystem I/O against an external target volume.
    let meta = match std::fs::symlink_metadata(matched) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(()),
    };
    if is_resolvable_link(matched, &meta) {
        return Ok(None);
    }
    let real_root = match paths::canonicalize(matched) {
        Ok(real) => real,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(()),
    };
    if real_root != scope {
        return Ok(None);
    }
    Ok(Some((real_root, meta.is_dir())))
}

pub(super) fn consume_scope_prefix(
    ctx: &WalkContext<'_>,
    comps: &mut Components<'_>,
) -> Result<Option<(PathBuf, bool)>, ()> {
    if ctx.scope_comps.is_empty() {
        return Ok(Some((PathBuf::new(), false)));
    }
    let Some(matched) = match_scope_prefix_lexical(ctx.scope_comps, comps) else {
        return Ok(None);
    };
    verify_scope_root(ctx.scope, &matched)
}

pub(super) fn flush_canonicalize(ctx: &WalkContext<'_>, state: &mut WalkState) -> Result<Option<()>, ()> {
    if !state.needs_canonicalize {
        return Ok(Some(()));
    }
    state.needs_canonicalize = false;
    match paths::canonicalize(&state.cur) {
        Ok(real) => {
            if reject_network_path_against(ctx.anchor, &real.to_string_lossy(), &real).is_err()
                || (!ctx.scope_comps.is_empty() && !real.starts_with(ctx.scope))
            {
                return Ok(None);
            }
            state.cur = real;
            Ok(Some(()))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            state.missing = true;
            Ok(Some(()))
        }
        Err(_) => Err(()),
    }
}

#[cfg(windows)]
fn canonicalize_unscoped_disk_root(ctx: &WalkContext<'_>, state: &mut WalkState) -> Result<Option<()>, ()> {
    let is_disk_prefix = matches!(
        state.cur.components().next(),
        Some(Component::Prefix(p)) if matches!(p.kind(), std::path::Prefix::Disk(_))
    );
    if !ctx.scope_comps.is_empty() || !is_disk_prefix {
        return Ok(Some(()));
    }
    match paths::canonicalize(&state.cur) {
        Ok(real) => {
            if reject_network_path_against(ctx.anchor, &real.to_string_lossy(), &real).is_err() {
                return Ok(None);
            }
            state.cur = real;
            Ok(Some(()))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(()),
    }
}

fn step_root_dir(ctx: &WalkContext<'_>, state: &mut WalkState, component: Component<'_>) -> Result<Option<()>, ()> {
    state.cur.push(component.as_os_str());
    state.last_is_dir = false;
    #[cfg(windows)]
    {
        canonicalize_unscoped_disk_root(ctx, state)
    }
    #[cfg(not(windows))]
    {
        let _ = ctx;
        Ok(Some(()))
    }
}

fn handle_missing_segment(ctx: &WalkContext<'_>, state: &mut WalkState, seg: &OsStr) -> Result<Option<()>, ()> {
    if state.needs_canonicalize {
        state.cur.pop();
        if flush_canonicalize(ctx, state)?.is_none() {
            return Ok(None);
        }
        state.cur.push(seg);
    }
    state.missing = true;
    state.last_is_dir = false;
    Ok(Some(()))
}

fn follow_absolute_symlink(
    ctx: &WalkContext<'_>,
    state: &mut WalkState,
    hops_left: &mut usize,
    simplified: &Path,
) -> Result<Option<()>, ()> {
    #[cfg(windows)]
    if !ctx.scope_comps.is_empty() && !path_starts_with_scope(ctx.scope, simplified) {
        return Ok(None);
    }
    let mut target_comps = simplified.components();
    let Some((next_cur, next_is_dir)) = consume_scope_prefix(ctx, &mut target_comps)? else {
        return Ok(None);
    };
    let mut next = WalkState { cur: next_cur, missing: false, needs_canonicalize: false, last_is_dir: next_is_dir };
    if walk_components(ctx, &mut next, hops_left, target_comps)?.is_none() {
        return Ok(None);
    }
    if flush_canonicalize(ctx, &mut next)?.is_none() {
        return Ok(None);
    }
    if next.missing {
        // A dangling symlink is never treated as a missing subfolder
        // (TS `worktree-directory.ts:166-193`).
        return Ok(None);
    }
    *state = WalkState { cur: next.cur, missing: false, needs_canonicalize: false, last_is_dir: next.last_is_dir };
    Ok(Some(()))
}

fn follow_relative_symlink(
    ctx: &WalkContext<'_>,
    state: &mut WalkState,
    hops_left: &mut usize,
    simplified: &Path,
) -> Result<Option<()>, ()> {
    if !state.cur.pop() {
        return Ok(None);
    }
    if flush_canonicalize(ctx, state)?.is_none() || state.missing {
        return Ok(None);
    }
    if !ctx.scope_comps.is_empty() && !state.cur.starts_with(ctx.scope) {
        return Ok(None);
    }
    state.last_is_dir = false;
    if walk_components(ctx, state, hops_left, simplified.components())?.is_none() {
        return Ok(None);
    }
    if flush_canonicalize(ctx, state)?.is_none() || state.missing {
        return Ok(None);
    }
    Ok(Some(()))
}

fn follow_symlink_target(
    ctx: &WalkContext<'_>,
    state: &mut WalkState,
    hops_left: &mut usize,
    target: &Path,
) -> Result<Option<()>, ()> {
    let Some(rem) = hops_left.checked_sub(1) else {
        return Ok(None);
    };
    *hops_left = rem;
    let simplified = paths::simplify(target);
    let target_str = simplified.to_string_lossy();
    if reject_network_path_against(ctx.anchor, &target_str, &simplified).is_err() {
        return Ok(None);
    }
    if simplified.is_absolute() {
        follow_absolute_symlink(ctx, state, hops_left, &simplified)
    } else {
        follow_relative_symlink(ctx, state, hops_left, &simplified)
    }
}

fn step_normal_segment(
    ctx: &WalkContext<'_>,
    state: &mut WalkState,
    hops_left: &mut usize,
    seg: &OsStr,
) -> Result<Option<()>, ()> {
    #[cfg(windows)]
    if is_windows_device_name(&seg.to_string_lossy()) {
        return Ok(None);
    }
    state.cur.push(seg);
    if state.missing {
        state.last_is_dir = false;
        return Ok(Some(()));
    }
    match std::fs::symlink_metadata(&state.cur) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => handle_missing_segment(ctx, state, seg),
        Err(_) => Err(()),
        Ok(meta) => {
            // Follow symlinks/junctions hop-by-hop BEFORE `canonicalize` so a chain of
            // local links ending in a UNC share or mapped drive outside `scope` never
            // triggers SMB I/O.
            if is_symlink_or_reparse(&meta)
                && let Ok(target) = std::fs::read_link(&state.cur)
            {
                return follow_symlink_target(ctx, state, hops_left, &target);
            }
            state.needs_canonicalize = true;
            state.last_is_dir = meta.is_dir();
            Ok(Some(()))
        }
    }
}

fn ensure_traversable_dir_before_parent(ctx: &WalkContext<'_>, state: &mut WalkState) -> Result<Option<()>, ()> {
    // Reject `file/../dir` (`ENOTDIR`): a non-directory cannot be traversed via `..`.
    match std::fs::symlink_metadata(&state.cur) {
        Ok(m) if m.is_dir() => {}
        Ok(_) => return Err(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            state.missing = true;
            return Ok(Some(()));
        }
        Err(_) => return Err(()),
    }
    flush_canonicalize(ctx, state)
}

fn reanchor_missing_parent(ctx: &WalkContext<'_>, state: &mut WalkState) -> Result<Option<()>, ()> {
    match paths::canonicalize(&state.cur) {
        Ok(real) => {
            if reject_network_path_against(ctx.anchor, &real.to_string_lossy(), &real).is_err()
                || (!ctx.scope_comps.is_empty() && !real.starts_with(ctx.scope))
            {
                return Ok(None);
            }
            state.cur = real;
            state.missing = false;
            state.needs_canonicalize = false;
            Ok(Some(()))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Some(())),
        Err(_) => Err(()),
    }
}

fn step_parent_dir(ctx: &WalkContext<'_>, state: &mut WalkState) -> Result<Option<()>, ()> {
    if !state.missing && ensure_traversable_dir_before_parent(ctx, state)?.is_none() {
        return Ok(None);
    }
    if !ctx.scope_comps.is_empty() && state.cur == ctx.scope {
        return Ok(None);
    }
    if !state.cur.pop() {
        return Ok(None);
    }
    if !ctx.scope_comps.is_empty() && !state.cur.starts_with(ctx.scope) {
        return Ok(None);
    }
    state.last_is_dir = false;
    if state.missing {
        return reanchor_missing_parent(ctx, state);
    }
    Ok(Some(()))
}

fn resolve_media_step(
    ctx: &WalkContext<'_>,
    state: &mut WalkState,
    hops_left: &mut usize,
    component: Component<'_>,
) -> Result<Option<()>, ()> {
    match component {
        Component::Prefix(prefix) => {
            state.cur.push(prefix.as_os_str());
            state.last_is_dir = false;
            Ok(Some(()))
        }
        Component::RootDir => step_root_dir(ctx, state, component),
        Component::CurDir => Ok(Some(())),
        Component::Normal(seg) => step_normal_segment(ctx, state, hops_left, seg),
        Component::ParentDir => step_parent_dir(ctx, state),
    }
}

pub(super) fn walk_components(
    ctx: &WalkContext<'_>,
    state: &mut WalkState,
    hops_left: &mut usize,
    comps: Components<'_>,
) -> Result<Option<()>, ()> {
    for component in comps {
        if resolve_media_step(ctx, state, hops_left, component)?.is_none() {
            return Ok(None);
        }
    }
    Ok(Some(()))
}
