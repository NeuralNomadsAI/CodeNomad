//! Unix handle-anchored directory and file operations (`openat`, `mkdirat`, `unlinkat`,
//! `renameat`, `fstat`, `fstatat`).

use std::{
    ffi::{OsStr, OsString},
    fs,
    io::{self, ErrorKind, Read, Write},
    path::Path,
};

use cap_std::fs::Dir;

use super::DirIdentity;

fn validate_component(name: &OsStr) -> io::Result<std::ffi::CString> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    let bytes = name.as_bytes();
    if bytes.is_empty() || bytes.contains(&b'/') || bytes == b"." || bytes == b".." {
        return Err(io::Error::new(ErrorKind::InvalidInput, "Invalid path component"));
    }
    CString::new(bytes).map_err(|_| io::Error::new(ErrorKind::InvalidInput, "Invalid NUL in name"))
}

/// Opens a single direct child directory of `parent` strictly WITHOUT following symlinks or
/// Windows junctions/reparse points, even when the link target lies inside `parent`.
pub(in crate::temporary_workspaces) fn open_dir_nofollow(parent: &Dir, name: &OsStr) -> io::Result<Dir> {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    let c_name = validate_component(name)?;
    let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    // SAFETY: `parent` owns the fd and `c_name` is a valid NUL-terminated C string.
    let fd = unsafe { libc::openat(parent.as_raw_fd(), c_name.as_ptr(), flags) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `fd` is a newly opened owned file descriptor from `openat`.
    let owned = unsafe { OwnedFd::from_raw_fd(fd) };
    Ok(Dir::from_std_file(fs::File::from(owned)))
}

/// Creates a single direct child directory of `parent` strictly relative to `parent`'s open OS
/// handle (`NtCreateFile` with `RootDirectory` on Windows, `mkdirat` on Unix), never rebuilding a
/// filesystem path.
pub(in crate::temporary_workspaces) fn create_dir_anchored(parent: &Dir, name: &OsStr) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    let c_name = validate_component(name)?;
    // SAFETY: `parent` owns the fd and `c_name` is a valid NUL-terminated C string.
    if unsafe { libc::mkdirat(parent.as_raw_fd(), c_name.as_ptr(), 0o777) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Enumerates direct entry names of `dir` strictly through its open OS handle, without
/// reconstructing paths (`GetFileInformationByHandleEx` on Windows, `fdopendir` on Unix).
pub(super) fn list_dir_entries_anchored(dir: &Dir) -> io::Result<Vec<OsString>> {
    let mut out = Vec::new();
    for entry in dir.entries()? {
        out.push(entry?.file_name());
    }
    Ok(out)
}

/// Reads a direct regular file inside `parent` strictly without following symlinks or reparse
/// points. Returns `Ok(None)` when the entry does not exist.
pub(in crate::temporary_workspaces) fn read_file_anchored(parent: &Dir, name: &OsStr) -> io::Result<Option<String>> {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    let c_name = validate_component(name)?;
    let flags = libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    // SAFETY: `parent` owns the fd and `c_name` is a valid NUL-terminated C string.
    let fd = unsafe { libc::openat(parent.as_raw_fd(), c_name.as_ptr(), flags) };
    if fd < 0 {
        let err = io::Error::last_os_error();
        return if err.kind() == ErrorKind::NotFound { Ok(None) } else { Err(err) };
    }
    // SAFETY: `fd` is a newly opened owned file descriptor from `openat`.
    let mut file = fs::File::from(unsafe { OwnedFd::from_raw_fd(fd) });
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(ErrorKind::InvalidInput, "Registry file is not a regular file"));
    }
    let mut text = String::new();
    file.read_to_string(&mut text)?;
    Ok(Some(text))
}

/// Atomically writes and replaces `name` inside `parent` strictly relative to `parent`'s open OS
/// handle (no ambient paths, no symlink following).
pub(in crate::temporary_workspaces) fn write_file_atomic_anchored(
    parent: &Dir,
    name: &OsStr,
    body: &[u8],
) -> io::Result<()> {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    let c_dst = validate_component(name)?;
    let tmp_name = OsString::from(format!("{}.{}.tmp", name.to_string_lossy(), uuid::Uuid::new_v4().simple()));
    let c_tmp = validate_component(&tmp_name)?;
    let flags = libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    // SAFETY: `parent` owns the fd and `c_tmp` is a valid NUL-terminated C string.
    let fd = unsafe { libc::openat(parent.as_raw_fd(), c_tmp.as_ptr(), flags, 0o600 as libc::c_uint) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `fd` is a newly created owned file descriptor from `openat`.
    let mut file = fs::File::from(unsafe { OwnedFd::from_raw_fd(fd) });
    if let Err(err) = file.write_all(body).and_then(|()| file.flush()) {
        drop(file);
        let _ = delete_entry_anchored(parent, &tmp_name, false, None, None);
        return Err(err);
    }
    drop(file);
    // SAFETY: `parent` owns the fd and both `c_tmp` and `c_dst` are valid NUL-terminated C strings.
    if unsafe { libc::renameat(parent.as_raw_fd(), c_tmp.as_ptr(), parent.as_raw_fd(), c_dst.as_ptr()) } != 0 {
        let err = io::Error::last_os_error();
        let _ = delete_entry_anchored(parent, &tmp_name, false, None, None);
        return Err(err);
    }
    Ok(())
}

#[cfg(target_os = "linux")]
pub(in crate::temporary_workspaces) fn verify_open_root_handle(
    dir: &Dir,
    canonical_root: &Path,
    scope: &Path,
) -> Result<(), String> {
    use std::os::fd::AsRawFd;
    let handle_meta = dir.dir_metadata().map_err(|e| format!("Failed to stat temporary root handle: {e}"))?;
    if !handle_meta.is_dir() {
        return Err("Temporary workspaces root handle is not a directory".into());
    }
    let resolved = fs::read_link(format!("/proc/self/fd/{}", dir.as_raw_fd()))
        .map_err(|e| format!("Failed to verify temporary root handle path: {e}"))?;
    if resolved != canonical_root || (!scope.as_os_str().is_empty() && !resolved.starts_with(scope)) {
        return Err("Temporary workspaces root handle resolved outside expected directory".into());
    }
    Ok(())
}

#[cfg(target_os = "macos")]
pub(in crate::temporary_workspaces) fn verify_open_root_handle(
    dir: &Dir,
    canonical_root: &Path,
    scope: &Path,
) -> Result<(), String> {
    use std::{
        ffi::CStr,
        os::{fd::AsRawFd, unix::ffi::OsStrExt},
    };
    let handle_meta = dir.dir_metadata().map_err(|e| format!("Failed to stat temporary root handle: {e}"))?;
    if !handle_meta.is_dir() {
        return Err("Temporary workspaces root handle is not a directory".into());
    }
    let mut buf = vec![0u8; libc::PATH_MAX as usize];
    // SAFETY: `dir` owns the fd and `buf` provides at least `PATH_MAX` writable bytes required by `F_GETPATH`.
    if unsafe { libc::fcntl(dir.as_raw_fd(), libc::F_GETPATH, buf.as_mut_ptr()) } < 0 {
        return Err(format!("Failed to verify temporary root handle path: {}", io::Error::last_os_error()));
    }
    let cstr =
        CStr::from_bytes_until_nul(&buf).map_err(|_| "Failed to decode temporary root handle path".to_owned())?;
    let resolved = Path::new(OsStr::from_bytes(cstr.to_bytes()));
    if resolved != canonical_root || (!scope.as_os_str().is_empty() && !resolved.starts_with(scope)) {
        return Err("Temporary workspaces root handle resolved outside expected directory".into());
    }
    Ok(())
}

#[cfg(all(not(target_os = "linux"), not(target_os = "macos")))]
pub(in crate::temporary_workspaces) fn verify_open_root_handle(
    dir: &Dir,
    _canonical_root: &Path,
    _scope: &Path,
) -> Result<(), String> {
    let handle_meta = dir.dir_metadata().map_err(|e| format!("Failed to stat temporary root handle: {e}"))?;
    if !handle_meta.is_dir() {
        return Err("Temporary workspaces root handle is not a directory".into());
    }
    Ok(())
}

/// POSIX kernel limit: Unix provides neither `unlink_by_fd` nor an atomic
/// verify-parent-path-and-`unlinkat` syscall. We check `(st_dev, st_ino)` via
/// `fstatat(AT_SYMLINK_NOFOLLOW)` immediately before `unlinkat` while callers keep the target
/// directory fd open to prevent inode recycling.
pub(in crate::temporary_workspaces) fn delete_entry_anchored(
    parent: &Dir,
    name: &OsStr,
    require_physical_dir: bool,
    expected_identity: Option<DirIdentity>,
    expected_path: Option<(&Path, &Path)>,
) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    let _ = expected_path;
    let c_name = validate_component(name)?;
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: `parent` owns the fd, `c_name` is a valid NUL-terminated C string, and `st` is writable.
    if unsafe { libc::fstatat(parent.as_raw_fd(), c_name.as_ptr(), &mut st, libc::AT_SYMLINK_NOFOLLOW) } != 0 {
        let err = io::Error::last_os_error();
        if err.kind() == ErrorKind::NotFound {
            return Ok(());
        }
        return Err(err);
    }
    let is_dir = (st.st_mode & libc::S_IFMT) == libc::S_IFDIR;
    if require_physical_dir && !is_dir {
        return Err(io::Error::new(ErrorKind::InvalidInput, "Temporary workspace folder identity changed"));
    }
    if let Some(expected_id) = expected_identity {
        #[allow(clippy::unnecessary_cast)]
        let actual = DirIdentity { dev: st.st_dev as u64, ino: st.st_ino as u64 };
        if actual != expected_id {
            return Err(io::Error::new(ErrorKind::InvalidInput, "Temporary workspace folder identity changed"));
        }
    }
    let flags = if is_dir { libc::AT_REMOVEDIR } else { 0 };
    // SAFETY: `parent` owns the fd and `c_name` is a valid NUL-terminated C string.
    if unsafe { libc::unlinkat(parent.as_raw_fd(), c_name.as_ptr(), flags) } != 0 {
        let err = io::Error::last_os_error();
        if err.kind() == ErrorKind::NotFound {
            return Ok(());
        }
        return Err(err);
    }
    Ok(())
}

pub(in crate::temporary_workspaces) fn dir_identity(dir: &Dir) -> io::Result<DirIdentity> {
    use std::os::fd::AsRawFd;
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: `dir` owns the fd and `st` is valid writable memory for `fstat`.
    if unsafe { libc::fstat(dir.as_raw_fd(), &mut st) } != 0 {
        return Err(io::Error::last_os_error());
    }
    #[allow(clippy::unnecessary_cast)]
    Ok(DirIdentity { dev: st.st_dev as u64, ino: st.st_ino as u64 })
}
