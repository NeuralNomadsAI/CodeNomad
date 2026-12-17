//! Verified root and scope resolution anchored to open `cap_std::fs::Dir` handles.

use std::{
    ffi::{OsStr, OsString},
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

use cap_std::{ambient_authority, fs::Dir};

use super::{create_dir_anchored, ensure_same_mount, open_dir_nofollow, verify_open_root_handle};

/// Verifies `root` stays inside `scope`, opens its anchor without following symlinks, creates any
/// missing directories strictly through open handles (`create_dir_anchored` + `open_dir_nofollow`),
/// and returns the canonical root path together with its verified open `Dir` handle.
///
/// When `scope` is non-empty, components under `scope` are never pre-canonicalized so any
/// preexisting symlink/junction inside `scope` is refused. When `scope` is empty (unrestricted
/// mode), the parent prefix may resolve OS symlinks (e.g. macOS `/var -> /private/var`), while the
/// final leaf component is always opened/created without following symlinks.
pub(in crate::temporary_workspaces) fn ensure_verified_root(
    root: &Path,
    scope: &Path,
) -> Result<(PathBuf, Dir), String> {
    use std::path::Component;
    if !root.is_absolute() {
        return Err("Temporary workspaces root must be absolute".into());
    }
    if !scope.as_os_str().is_empty() {
        if !scope.is_absolute() {
            return Err("Authorized workspace scope must be absolute".into());
        }
        let rel = root
            .strip_prefix(scope)
            .map_err(|_| "Temporary workspaces root is outside authorized workspace scope".to_owned())?;
        let mut cur = open_verified_ancestor(scope, scope)?;
        let mut resolved = scope.to_path_buf();
        for comp in rel.components() {
            match comp {
                Component::Normal(seg) => {
                    cur = open_or_create_dir_anchored(&cur, seg)?;
                    resolved.push(seg);
                }
                Component::CurDir => {}
                _ => return Err("Temporary workspaces root path contains disallowed component".into()),
            }
        }
        verify_open_root_handle(&cur, &resolved, scope)?;
        return Ok((resolved, cur));
    }

    let Some(leaf) = root.file_name() else {
        return Err("Temporary workspaces root must have a directory name".into());
    };
    let Some(parent) = root.parent() else {
        return Err("Temporary workspaces root must have a parent directory".into());
    };
    let mut existing = parent.to_path_buf();
    let mut parent_tail: Vec<OsString> = Vec::new();
    loop {
        match fs::symlink_metadata(&existing) {
            Ok(_) => break,
            Err(err) if err.kind() == ErrorKind::NotFound => {
                let Some(name) = existing.file_name() else {
                    return Err("Temporary workspaces root has no existing ancestor".into());
                };
                parent_tail.push(name.to_os_string());
                let Some(up) = existing.parent() else {
                    return Err("Temporary workspaces root has no existing ancestor".into());
                };
                existing = up.to_path_buf();
            }
            Err(err) => return Err(format!("Failed to inspect temporary root ancestor: {err}")),
        }
    }
    parent_tail.reverse();

    let canonical_ancestor =
        dunce::canonicalize(&existing).map_err(|e| format!("Failed to resolve temporary root ancestor: {e}"))?;
    let mut cur = open_verified_ancestor(&canonical_ancestor, scope)?;
    let mut resolved = canonical_ancestor;
    for seg in &parent_tail {
        cur = open_or_create_dir_anchored(&cur, seg)?;
        resolved.push(seg);
    }
    cur = open_or_create_dir_anchored(&cur, leaf)?;
    resolved.push(leaf);
    verify_open_root_handle(&cur, &resolved, scope)?;
    Ok((resolved, cur))
}

fn open_or_create_dir_anchored(parent: &Dir, seg: &OsStr) -> Result<Dir, String> {
    let dir = match open_dir_nofollow(parent, seg) {
        Ok(dir) => dir,
        Err(err) if err.kind() == ErrorKind::NotFound => {
            match create_dir_anchored(parent, seg) {
                Ok(()) => {}
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
                Err(e) => return Err(format!("Failed to create temporary root directory: {e}")),
            }
            open_dir_nofollow(parent, seg)
                .map_err(|e| format!("Failed to open created temporary root component without symlinks: {e}"))?
        }
        Err(err) => return Err(format!("Failed to open temporary root component without symlinks: {err}")),
    };
    ensure_same_mount(parent, &dir).map_err(|e| format!("Temporary workspaces root crosses mount boundary: {e}"))?;
    Ok(dir)
}

pub(in crate::temporary_workspaces) fn open_verified_scope(scope: &Path) -> Result<Dir, String> {
    open_verified_ancestor(scope, scope)
}

fn open_verified_ancestor(canonical_ancestor: &Path, scope: &Path) -> Result<Dir, String> {
    #[cfg(not(windows))]
    {
        use std::path::Component;
        let _ = scope;
        let rel = canonical_ancestor
            .strip_prefix(Path::new("/"))
            .map_err(|_| "Temporary workspaces root must be absolute".to_owned())?;
        let mut cur = Dir::open_ambient_dir(Path::new("/"), ambient_authority())
            .map_err(|e| format!("Failed to open filesystem root: {e}"))?;
        for comp in rel.components() {
            match comp {
                Component::Normal(seg) => {
                    cur = open_dir_nofollow(&cur, seg)
                        .map_err(|e| format!("Failed to open temporary root component without symlinks: {e}"))?;
                }
                Component::CurDir => {}
                _ => return Err("Temporary workspaces root path contains disallowed component".into()),
            }
        }
        Ok(cur)
    }

    #[cfg(windows)]
    {
        let dir = Dir::open_ambient_dir(canonical_ancestor, ambient_authority())
            .map_err(|e| format!("Failed to open temporary root handle: {e}"))?;
        verify_open_root_handle(&dir, canonical_ancestor, scope)?;
        Ok(dir)
    }
}
