//! Single-file no-follow identity and bounded reads shared across domains.
//! Links are never followed and every read is verified through one open handle.

use std::{
    fs::{self, File},
    io::{self, Read},
    path::Path,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Identity {
    pub(crate) dev: u64,
    pub(crate) ino: u128,
    pub(crate) nlink: u64,
    pub(crate) size: u64,
}

#[cfg(unix)]
pub(crate) fn open_nofollow(path: &Path) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    #[cfg(target_os = "linux")]
    const NOFOLLOW: i32 = 0o400000;
    #[cfg(not(target_os = "linux"))]
    const NOFOLLOW: i32 = 0x100;
    #[cfg(any(target_os = "macos", target_os = "freebsd", target_os = "openbsd", target_os = "netbsd"))]
    const NONBLOCK: i32 = 0x0004;
    #[cfg(not(any(target_os = "macos", target_os = "freebsd", target_os = "openbsd", target_os = "netbsd")))]
    const NONBLOCK: i32 = 0x0800;
    fs::OpenOptions::new().read(true).custom_flags(NOFOLLOW | NONBLOCK).open(path)
}

#[cfg(windows)]
pub(crate) fn open_nofollow(path: &Path) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    // FILE_FLAG_OPEN_REPARSE_POINT: a link is opened as itself, never followed.
    fs::OpenOptions::new().read(true).custom_flags(0x0020_0000).open(path)
}

#[cfg(unix)]
pub(crate) fn handle_identity(file: &File) -> io::Result<(Identity, bool)> {
    use std::os::unix::fs::MetadataExt;
    let m = file.metadata()?;
    Ok((Identity { dev: m.dev(), ino: m.ino().into(), nlink: m.nlink(), size: m.size() }, m.file_type().is_file()))
}

#[cfg(windows)]
pub(crate) fn handle_identity(file: &File) -> io::Result<(Identity, bool)> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle};
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: a live handle owned by `file` and a properly sized output struct.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle() as _, &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let m = file.metadata()?;
    Ok((
        Identity {
            dev: info.dwVolumeSerialNumber.into(),
            ino: (u128::from(info.nFileIndexHigh) << 32) | u128::from(info.nFileIndexLow),
            nlink: info.nNumberOfLinks.into(),
            size: (u64::from(info.nFileSizeHigh) << 32) | u64::from(info.nFileSizeLow),
        },
        m.file_type().is_file() && info.dwFileAttributes & 0x400 == 0,
    ))
}

/// Identity of the name itself (never a link's target), or `None` when absent.
pub(crate) fn named_identity(path: &Path) -> io::Result<Option<(Identity, fs::Metadata)>> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    if !meta.file_type().is_file() {
        return Ok(Some((Identity { dev: 0, ino: 0, nlink: 0, size: 0 }, meta)));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok(Some((Identity { dev: meta.dev(), ino: meta.ino().into(), nlink: meta.nlink(), size: meta.size() }, meta)))
    }
    #[cfg(windows)]
    {
        match open_nofollow(path) {
            Ok(file) => Ok(Some((handle_identity(&file)?.0, meta))),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }
}

pub(crate) fn single_file(identity: &Identity, meta: &fs::Metadata) -> bool {
    meta.file_type().is_file() && !meta.file_type().is_symlink() && identity.nlink == 1
}

#[cfg(unix)]
fn handle_times(file: &File) -> io::Result<(i64, i64, i64, i64)> {
    use std::os::unix::fs::MetadataExt;
    let m = file.metadata()?;
    Ok((m.mtime(), m.mtime_nsec(), m.ctime(), m.ctime_nsec()))
}

#[cfg(windows)]
fn handle_times(file: &File) -> io::Result<(i64, i64, i64, i64)> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{FILE_BASIC_INFO, FileBasicInfo, GetFileInformationByHandleEx};
    let mut basic: FILE_BASIC_INFO = unsafe { std::mem::zeroed() };
    // SAFETY: live handle owned by `file` and properly sized `FILE_BASIC_INFO` output struct.
    if unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle() as _,
            FileBasicInfo,
            (&mut basic as *mut FILE_BASIC_INFO).cast(),
            std::mem::size_of::<FILE_BASIC_INFO>() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok((basic.LastWriteTime, 0, basic.ChangeTime, 0))
}

/// Bounded, existing-only read with the same single-file nofollow identity rules as publication
/// (`readDesktopPluginFile` in `desktop-plugin-artifact.ts`).
pub(crate) fn read_regular_nofollow(path: &Path, max_bytes: usize) -> Option<Vec<u8>> {
    let (before_named, meta) = named_identity(path).ok()??;
    if !single_file(&before_named, &meta) || before_named.size > max_bytes as u64 {
        return None;
    }
    let mut file = open_nofollow(path).ok()?;
    let (held, regular) = handle_identity(&file).ok()?;
    let before_times = handle_times(&file).ok()?;
    if !regular
        || held.nlink != 1
        || held.ino == 0
        || held.dev != before_named.dev
        || held.ino != before_named.ino
        || held.size != before_named.size
    {
        return None;
    }
    let mut bytes = vec![0u8; held.size as usize];
    file.read_exact(&mut bytes).ok()?;
    let mut trailing = [0u8; 1];
    if file.read(&mut trailing).ok()? != 0 {
        return None;
    }
    let (after_held, after_regular) = handle_identity(&file).ok()?;
    let after_times = handle_times(&file).ok()?;
    let (after_named, after_meta) = named_identity(path).ok()??;
    if !after_regular
        || after_held.nlink != 1
        || !single_file(&after_named, &after_meta)
        || after_held.dev != held.dev
        || after_held.ino != held.ino
        || after_held.size != held.size
        || after_named.dev != held.dev
        || after_named.ino != held.ino
        || after_named.size != held.size
        || after_times != before_times
    {
        return None;
    }
    Some(bytes)
}
