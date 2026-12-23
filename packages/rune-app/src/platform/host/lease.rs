//! Exclusive OS file lease for autonomous desktop host profiles.
//!
//! Ensures at most one managed desktop `codenomad-rs` process runs per `(profile, config_identity)`
//! scope. The kernel releases the lock automatically if the owning process crashes.
use super::config::LaunchConfig;
use std::{
    fs::{self, File, OpenOptions},
    io,
    path::Path,
};

pub(super) struct DesktopLease {
    file: File,
}

impl Drop for DesktopLease {
    fn drop(&mut self) {
        // Release explicitly before close; Unix forks can briefly duplicate descriptors.
        let _ = self.file.unlock();
    }
}

fn busy() -> io::Error {
    io::Error::new(
        io::ErrorKind::WouldBlock,
        "Desktop host profile is already in use",
    )
}

fn is_symlink_or_non_file(meta: &fs::Metadata) -> bool {
    !meta.is_file() || meta.file_type().is_symlink()
}

#[cfg(unix)]
pub(super) const fn o_nofollow() -> i32 {
    #[cfg(all(
        target_os = "linux",
        any(
            target_arch = "arm",
            target_arch = "aarch64",
            target_arch = "powerpc",
            target_arch = "powerpc64"
        )
    ))]
    {
        0o100_000
    }
    #[cfg(all(
        target_os = "linux",
        not(any(
            target_arch = "arm",
            target_arch = "aarch64",
            target_arch = "powerpc",
            target_arch = "powerpc64"
        ))
    ))]
    {
        0o400_000
    }
    #[cfg(not(target_os = "linux"))]
    {
        0x100
    }
}

fn acquire_at(path: &Path, create: bool) -> io::Result<DesktopLease> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("Desktop host lock has no parent directory"))?;
    let parent_meta = fs::symlink_metadata(parent)?;
    if !parent_meta.is_dir() || parent_meta.file_type().is_symlink() {
        return Err(io::Error::other("Invalid desktop host lock directory"));
    }
    match fs::symlink_metadata(path) {
        Ok(meta) if is_symlink_or_non_file(&meta) => {
            return Err(io::Error::other("Invalid desktop host lock file"));
        }
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }

    let mut options = OpenOptions::new();
    options.read(true).write(true).create(create);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Exclusive share mode + FILE_FLAG_OPEN_REPARSE_POINT (never follow symlinks/junctions).
        options.share_mode(0).custom_flags(0x0020_0000);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(o_nofollow());
    }

    let file = match options.open(path) {
        Ok(file) => file,
        #[cfg(windows)]
        Err(e) if matches!(e.raw_os_error(), Some(32 | 33)) => return Err(busy()),
        Err(e) => return Err(e),
    };
    let meta = file.metadata()?;
    if is_symlink_or_non_file(&meta) {
        return Err(io::Error::other("Invalid desktop host lock file"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.nlink() != 1 {
            return Err(io::Error::other("Invalid desktop host lock file"));
        }
    }
    match file.try_lock() {
        Ok(()) => Ok(DesktopLease { file }),
        Err(fs::TryLockError::WouldBlock) => Err(busy()),
        Err(fs::TryLockError::Error(e)) => Err(e),
    }
}

pub(super) fn acquire(config: &LaunchConfig) -> io::Result<Option<DesktopLease>> {
    let Some(path) = config.desktop_lock.as_deref() else {
        return Ok(None);
    };
    acquire_at(path, true).map(Some)
}

#[cfg(not(mobile))]
pub(crate) fn desktop_scope_in_use(path: &Path) -> Option<bool> {
    match acquire_at(path, false) {
        Ok(_) => Some(false),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Some(false),
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => Some(true),
        Err(_) => None,
    }
}

/// Shared for window attachment, exclusive for deletion and idle probes.
#[cfg(not(mobile))]
#[derive(Debug)]
pub(crate) struct AttachHold {
    file: File,
}

#[cfg(not(mobile))]
impl AttachHold {
    pub(crate) fn try_exclusive(file: File) -> Result<Self, fs::TryLockError> {
        file.try_lock()?;
        Ok(Self { file })
    }

    #[cfg(all(test, unix))]
    pub(crate) fn clone_lock_for_test(&self) -> File {
        self.file.try_clone().unwrap()
    }
}

#[cfg(not(mobile))]
impl Drop for AttachHold {
    fn drop(&mut self) {
        // Release explicitly before close; Unix forks can briefly duplicate descriptors.
        let _ = self.file.unlock();
    }
}

#[cfg(not(mobile))]
fn open_shared_lock_file(path: &Path, create: bool) -> io::Result<File> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("Desktop attach lock has no parent directory"))?;
    let parent_meta = fs::symlink_metadata(parent)?;
    if !parent_meta.is_dir() || parent_meta.file_type().is_symlink() {
        return Err(io::Error::other("Invalid desktop attach lock directory"));
    }
    match fs::symlink_metadata(path) {
        Ok(meta) if is_symlink_or_non_file(&meta) => {
            return Err(io::Error::other("Invalid desktop attach lock file"));
        }
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound && create => {}
        Err(e) => return Err(e),
    }

    let mut options = OpenOptions::new();
    options.read(true).write(true).create(create);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_SHARE_READ | FILE_SHARE_WRITE + FILE_FLAG_OPEN_REPARSE_POINT.
        options.share_mode(0x1 | 0x2).custom_flags(0x0020_0000);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(o_nofollow());
    }

    let file = options.open(path)?;
    let meta = file.metadata()?;
    if is_symlink_or_non_file(&meta) {
        return Err(io::Error::other("Invalid desktop attach lock file"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.nlink() != 1 {
            return Err(io::Error::other("Invalid desktop attach lock file"));
        }
    }
    Ok(file)
}

#[cfg(not(mobile))]
pub(crate) fn hold_attached(path: &Path) -> io::Result<AttachHold> {
    let file = open_shared_lock_file(path, true)?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(100);
    loop {
        match file.try_lock_shared() {
            Ok(()) => return Ok(AttachHold { file }),
            Err(fs::TryLockError::WouldBlock) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            Err(fs::TryLockError::WouldBlock) => return Err(busy()),
            Err(fs::TryLockError::Error(e)) => return Err(e),
        }
    }
}

#[cfg(not(mobile))]
#[allow(dead_code)]
pub(crate) fn has_attached_windows(path: &Path) -> bool {
    presence_in_use(path).unwrap_or(false)
}

#[cfg(not(mobile))]
pub(crate) fn presence_in_use(path: &Path) -> Option<bool> {
    let file = match open_shared_lock_file(path, false) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Some(false),
        Err(_) => return None,
    };
    match AttachHold::try_exclusive(file) {
        Ok(_) => Some(false),
        Err(fs::TryLockError::WouldBlock) => Some(true),
        Err(fs::TryLockError::Error(_)) => None,
    }
}
