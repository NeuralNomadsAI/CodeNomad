//! Mount-boundary verification, emptiness checks, and recursive handle-anchored directory removal.

use std::{
    ffi::OsStr,
    io::{self, ErrorKind},
    path::Path,
};

use cap_std::fs::Dir;

use super::{
    DirIdentity, delete_entry_anchored, dir_identity, open_dir_nofollow, sys::list_dir_entries_anchored,
    verify_open_root_handle,
};

pub(in crate::temporary_workspaces) fn is_dir_empty_anchored(dir: &Dir) -> io::Result<bool> {
    Ok(list_dir_entries_anchored(dir)?.is_empty())
}

#[cfg(target_os = "linux")]
fn linux_mount_id(dir: &Dir) -> io::Result<u64> {
    use std::{fs, os::fd::AsRawFd};
    let info = fs::read_to_string(format!("/proc/self/fdinfo/{}", dir.as_raw_fd()))?;
    for line in info.lines() {
        if let Some(rest) = line.strip_prefix("mnt_id:") {
            return rest
                .trim()
                .parse::<u64>()
                .map_err(|_| io::Error::new(ErrorKind::InvalidData, "Invalid mount id in fdinfo"));
        }
    }
    Err(io::Error::new(ErrorKind::InvalidData, "Missing mount id in fdinfo"))
}

/// Ensures `child` resides on the same filesystem and mount point as `parent` (catching both
/// cross-device mounts via `dev` and same-filesystem Linux bind mounts via `/proc/self/fdinfo`
/// `mnt_id`).
pub(in crate::temporary_workspaces) fn ensure_same_mount(parent: &Dir, child: &Dir) -> io::Result<()> {
    if dir_identity(parent)?.dev != dir_identity(child)?.dev {
        return Err(io::Error::new(ErrorKind::InvalidInput, "Temporary workspace crosses filesystem mount boundary"));
    }
    #[cfg(target_os = "linux")]
    if linux_mount_id(parent)? != linux_mount_id(child)? {
        return Err(io::Error::new(ErrorKind::InvalidInput, "Temporary workspace crosses mount point"));
    }
    Ok(())
}

/// Read-only preflight walk verifying that no physical subdirectory beneath `dir` crosses a
/// filesystem or Linux bind-mount boundary before irreversible conversation/tab removal.
pub(in crate::temporary_workspaces) fn verify_tree_same_mount(
    dir: &Dir,
    expected_dir: &Path,
    scope: &Path,
) -> io::Result<()> {
    verify_open_root_handle(dir, expected_dir, scope).map_err(|m| io::Error::new(ErrorKind::InvalidInput, m))?;
    for entry_name in list_dir_entries_anchored(dir)? {
        let expected_entry = expected_dir.join(&entry_name);
        match open_dir_nofollow(dir, &entry_name) {
            Ok(sub) => {
                verify_open_root_handle(&sub, &expected_entry, scope)
                    .map_err(|m| io::Error::new(ErrorKind::InvalidInput, m))?;
                ensure_same_mount(dir, &sub)?;
                verify_tree_same_mount(&sub, &expected_entry, scope)?;
            }
            Err(err) if err.kind() == ErrorKind::NotFound || is_not_physical_dir(&err) => {}
            Err(err) => return Err(err),
        }
    }
    Ok(())
}

/// Recursively deletes `name` under `parent` strictly via `open_dir_nofollow` handles,
/// handle-anchored enumeration and handle-based unlinks, verifying live kernel handle paths
/// against `expected_parent` / `scope`, same-mount boundaries, and `expected_identity` on the
/// target folder at every directory level without ever following links or crossing mount points.
pub(in crate::temporary_workspaces) fn remove_dir_all_anchored(
    parent: &Dir,
    name: &OsStr,
    expected_parent: &Path,
    scope: &Path,
    expected_identity: Option<DirIdentity>,
) -> io::Result<()> {
    verify_open_root_handle(parent, expected_parent, scope).map_err(|m| io::Error::new(ErrorKind::InvalidInput, m))?;
    let expected_child = expected_parent.join(name);
    let child = match open_dir_nofollow(parent, name) {
        Ok(dir) => dir,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(()),
        Err(err) if is_not_physical_dir(&err) => {
            return Err(io::Error::new(ErrorKind::InvalidInput, "Temporary workspace folder identity changed"));
        }
        Err(err) => return Err(err),
    };
    verify_open_root_handle(&child, &expected_child, scope).map_err(|m| io::Error::new(ErrorKind::InvalidInput, m))?;
    ensure_same_mount(parent, &child)?;
    let child_id = dir_identity(&child)?;
    if let Some(expected_id) = expected_identity
        && child_id != expected_id
    {
        return Err(io::Error::new(ErrorKind::InvalidInput, "Temporary workspace folder identity changed"));
    }
    remove_children_anchored(&child, &expected_child, scope)?;
    #[cfg(windows)]
    drop(child);
    verify_open_root_handle(parent, expected_parent, scope).map_err(|m| io::Error::new(ErrorKind::InvalidInput, m))?;
    let res = delete_entry_anchored(parent, name, true, Some(child_id), Some((&expected_child, scope)));
    #[cfg(not(windows))]
    drop(child);
    res
}

pub(in crate::temporary_workspaces) fn is_not_physical_dir(err: &io::Error) -> bool {
    if matches!(err.kind(), ErrorKind::InvalidInput | ErrorKind::NotADirectory) {
        return true;
    }
    #[cfg(not(windows))]
    {
        if matches!(err.raw_os_error(), Some(code) if code == libc::ELOOP || code == libc::ENOTDIR) {
            return true;
        }
    }
    false
}

fn remove_children_anchored(dir: &Dir, expected_dir: &Path, scope: &Path) -> io::Result<()> {
    verify_open_root_handle(dir, expected_dir, scope).map_err(|m| io::Error::new(ErrorKind::InvalidInput, m))?;
    for entry_name in list_dir_entries_anchored(dir)? {
        let expected_entry = expected_dir.join(&entry_name);
        match open_dir_nofollow(dir, &entry_name) {
            Ok(sub) => {
                verify_open_root_handle(&sub, &expected_entry, scope)
                    .map_err(|m| io::Error::new(ErrorKind::InvalidInput, m))?;
                ensure_same_mount(dir, &sub)?;
                let sub_id = dir_identity(&sub)?;
                remove_children_anchored(&sub, &expected_entry, scope)?;
                #[cfg(windows)]
                drop(sub);
                verify_open_root_handle(dir, expected_dir, scope)
                    .map_err(|m| io::Error::new(ErrorKind::InvalidInput, m))?;
                let res = delete_entry_anchored(dir, &entry_name, true, Some(sub_id), Some((&expected_entry, scope)));
                #[cfg(not(windows))]
                drop(sub);
                res?;
            }
            Err(err) if err.kind() == ErrorKind::NotFound => {}
            Err(err) if is_not_physical_dir(&err) => {
                verify_open_root_handle(dir, expected_dir, scope)
                    .map_err(|m| io::Error::new(ErrorKind::InvalidInput, m))?;
                // Regular file, symlink, or Windows junction: unlink the entry directly without traversing.
                delete_entry_anchored(dir, &entry_name, false, None, None)?;
            }
            Err(err) => return Err(err),
        }
    }
    Ok(())
}
