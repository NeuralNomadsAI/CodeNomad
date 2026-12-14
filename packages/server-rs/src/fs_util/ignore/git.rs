use super::read_bounded_bytes;
use std::{
    fs,
    path::{Component, Path, PathBuf, Prefix},
};

const MAX_GIT_POINTER_BYTES: u64 = 4096;

#[cfg(windows)]
fn is_windows_device_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default().trim_end_matches(' ').to_ascii_uppercase();
    let numbered = |prefix: &str| {
        stem.strip_prefix(prefix)
            .is_some_and(|n| matches!(n, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"))
    };
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$") || numbered("COM") || numbered("LPT")
}

pub(super) fn is_safe_git_pointer(raw: &str, resolved: &Path) -> bool {
    if raw.contains('\0') {
        return false;
    }
    let is_verbatim_disk = raw.starts_with(r"\\?\")
        && raw.as_bytes().get(4).is_some_and(u8::is_ascii_alphabetic)
        && raw.as_bytes().get(5) == Some(&b':')
        && matches!(raw.as_bytes().get(6), Some(b'\\' | b'/'));
    // Reject UNC (`\\host`, `//host`), device (`\\.\`, `\\?\UNC\`, `\\?\GLOBALROOT\`) and raw NT
    // object-namespace paths (`\Device\...`, `\??\...`).
    if !is_verbatim_disk && (raw.starts_with('\\') || raw.starts_with("//")) {
        return false;
    }
    #[cfg(windows)]
    if !is_verbatim_disk && raw.starts_with('/') {
        return false;
    }
    for comp in resolved.components() {
        match comp {
            Component::Prefix(prefix) => match prefix.kind() {
                Prefix::UNC(..) | Prefix::VerbatimUNC(..) | Prefix::DeviceNS(..) | Prefix::Verbatim(..) => {
                    return false;
                }
                _ => {}
            },
            #[cfg(windows)]
            Component::Normal(seg) => {
                let name = seg.to_string_lossy();
                if name.contains(':') || is_windows_device_name(&name) {
                    return false;
                }
            }
            _ => {}
        }
    }
    true
}

fn is_link_entry(path: &Path) -> Option<bool> {
    let meta = fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() {
        return Some(true);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x0400 != 0 && fs::read_link(path).is_ok() {
            return Some(true);
        }
    }
    Some(false)
}

/// Checks each path component without following unsafe links so a local symlink pointing to a
/// UNC share or device path is rejected before `metadata`/`open` can probe it.
pub(super) fn path_has_unsafe_link(path: &Path, depth: u8) -> bool {
    if depth > 4 {
        return true;
    }
    let mut cur = PathBuf::new();
    for comp in path.components() {
        cur.push(comp);
        if matches!(comp, Component::Normal(_)) && is_link_entry(&cur) == Some(true) {
            let Ok(target) = fs::read_link(&cur) else {
                return true;
            };
            let raw = target.to_string_lossy();
            let resolved = if target.is_absolute() {
                target.clone()
            } else {
                cur.parent().map_or_else(|| target.clone(), |p| p.join(&target))
            };
            if !is_safe_git_pointer(&raw, &resolved) || path_has_unsafe_link(&resolved, depth + 1) {
                return true;
            }
        }
    }
    false
}

/// Only admits a real non-symlink `.git` directory for nested sub-repositories inside a workspace
/// so untrusted `.git` pointer files in subdirectories cannot redirect reads outside the host/root.
pub(super) fn resolve_nested_git_dir(dir: &Path) -> Option<PathBuf> {
    let dot_git = dir.join(".git");
    if is_link_entry(&dot_git) != Some(false) {
        return None;
    }
    let meta = fs::symlink_metadata(&dot_git).ok()?;
    meta.is_dir().then_some(dot_git)
}

fn resolve_git_common_dir(dir: &Path) -> Option<PathBuf> {
    let dot_git = dir.join(".git");
    if is_link_entry(&dot_git) != Some(false) {
        return None;
    }
    let meta = fs::symlink_metadata(&dot_git).ok()?;
    if meta.is_dir() {
        return Some(dot_git);
    }
    if !meta.is_file() {
        return None;
    }
    let bytes = read_bounded_bytes(&dot_git, MAX_GIT_POINTER_BYTES)?;
    let text = String::from_utf8_lossy(&bytes);
    let first = text.lines().next()?.trim();
    let raw_gitdir = first.strip_prefix("gitdir:")?.trim();
    if raw_gitdir.is_empty() {
        return None;
    }
    let gitdir = {
        let candidate = PathBuf::from(raw_gitdir);
        if candidate.is_absolute() { candidate } else { dir.join(candidate) }
    };
    if !is_safe_git_pointer(raw_gitdir, &gitdir)
        || path_has_unsafe_link(&gitdir, 0)
        || is_link_entry(&gitdir) != Some(false)
    {
        return None;
    }
    let commondir_file = gitdir.join("commondir");
    if is_link_entry(&commondir_file) == Some(false)
        && let Some(common_bytes) = read_bounded_bytes(&commondir_file, MAX_GIT_POINTER_BYTES)
    {
        let common_text = String::from_utf8_lossy(&common_bytes);
        let raw_common = common_text.lines().next().map(str::trim).unwrap_or_default();
        if !raw_common.is_empty() {
            let common = {
                let candidate = PathBuf::from(raw_common);
                if candidate.is_absolute() { candidate } else { gitdir.join(candidate) }
            };
            if !is_safe_git_pointer(raw_common, &common)
                || path_has_unsafe_link(&common, 0)
                || is_link_entry(&common) != Some(false)
            {
                return None;
            }
            return Some(common);
        }
    }
    Some(gitdir)
}

/// Stops at the first `.git` entry encountered so an unresolved `.git` pointer in a linked
/// worktree never crosses up into an enclosing parent repository's ignore rules.
pub(super) fn find_enclosing_git_repo(start: &Path, resolve_common: bool) -> Option<(PathBuf, Option<PathBuf>)> {
    let mut cur = Some(start);
    while let Some(dir) = cur {
        if fs::symlink_metadata(dir.join(".git")).is_ok() {
            let common = resolve_common.then(|| resolve_git_common_dir(dir)).flatten();
            return Some((dir.to_path_buf(), common));
        }
        cur = dir.parent();
    }
    None
}

pub(super) fn slash_relative(base: &Path, child: &Path) -> Option<String> {
    let rel = child.strip_prefix(base).ok()?;
    let mut parts = Vec::new();
    for component in rel.components() {
        if let Component::Normal(seg) = component {
            parts.push(seg.to_str()?);
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}
