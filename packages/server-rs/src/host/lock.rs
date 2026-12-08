//! Single-server OS file lock per configuration profile (`server.lock` + `server.owner`).
//!
//! Ensures at most one `codenomad-rs serve` process owns a configuration folder at a time.
//! The OS releases `server.lock` automatically on process exit or crash; `server.lock` is
//! never unlinked so concurrent contenders always lock the same file.
use std::{
    fmt,
    fs::{self, File, OpenOptions},
    io::{self, Read},
    path::{Path, PathBuf},
    time::Duration,
};

use serde::{Deserialize, Serialize};

use crate::{auth, remote_control::lease::is_process_alive, shared::data_owner};

const LOCK_FILE: &str = "server.lock";
const OWNER_FILE: &str = "server.owner";
const MAX_OWNER_BYTES: u64 = 1024;
const MAX_LOCAL_URL_LEN: usize = 256;
const CONTENTION_RETRIES: usize = 5;
const CONTENTION_RETRY_DELAY: Duration = Duration::from_millis(20);

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnerInfo {
    pub pid: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_url: Option<String>,
}

#[derive(Debug)]
pub enum AcquireError {
    AlreadyRunning { profile: PathBuf, owner: Option<OwnerInfo> },
    Io(io::Error),
}

impl fmt::Display for AcquireError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AlreadyRunning { profile, owner } => {
                write!(f, "Another codenomad-rs server is already running for profile '{}'", profile.display())?;
                if let Some(info) = owner {
                    match info.local_url.as_deref() {
                        Some(url) => write!(f, " (PID {}, {url})", info.pid)?,
                        None => write!(f, " (PID {})", info.pid)?,
                    }
                }
                write!(f, ". Stop it first or pass a different --config folder.")
            }
            Self::Io(err) => err.fmt(f),
        }
    }
}

impl std::error::Error for AcquireError {}

impl From<io::Error> for AcquireError {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

/// Exclusive OS file lock held for the lifetime of a `codenomad-rs serve` process.
pub struct ProfileLock {
    file: File,
    owner_path: PathBuf,
    pid: u32,
}

impl ProfileLock {
    /// Acquires exclusive ownership of `dir`, refusing when another live server holds it.
    pub fn acquire(dir: &Path) -> Result<Self, AcquireError> {
        Self::acquire_with_pid(dir, std::process::id(), is_process_alive)
    }

    fn acquire_with_pid(dir: &Path, pid: u32, alive: impl Fn(u32) -> bool) -> Result<Self, AcquireError> {
        data_owner::protect(dir)?;
        let lock_path = dir.join(LOCK_FILE);
        let owner_path = dir.join(OWNER_FILE);
        let file = open_lock_file(&lock_path)?;
        for attempt in 0..=CONTENTION_RETRIES {
            match file.try_lock() {
                Ok(()) => {
                    let lock = Self { file, owner_path, pid };
                    lock.write_owner(None);
                    return Ok(lock);
                }
                Err(fs::TryLockError::WouldBlock) => {
                    if let Some(owner) = read_live_owner(&owner_path, pid, &alive) {
                        return Err(AcquireError::AlreadyRunning { profile: dir.to_path_buf(), owner: Some(owner) });
                    }
                    if attempt < CONTENTION_RETRIES {
                        std::thread::sleep(CONTENTION_RETRY_DELAY);
                    }
                }
                Err(fs::TryLockError::Error(err)) => return Err(AcquireError::Io(err)),
            }
        }
        Err(AcquireError::AlreadyRunning {
            profile: dir.to_path_buf(),
            owner: read_live_owner(&owner_path, pid, &alive),
        })
    }

    /// Publishes the bound local HTTP URL so a refused second start can report it.
    pub fn set_local_url(&self, local_url: &str) {
        self.write_owner(Some(local_url.to_owned()));
    }

    fn write_owner(&self, local_url: Option<String>) {
        let info = OwnerInfo { pid: self.pid, local_url };
        if let Ok(bytes) = serde_json::to_vec(&info) {
            let _ = auth::tls::write_private(&self.owner_path, &bytes);
        }
    }
}

impl Drop for ProfileLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.owner_path);
        // Release explicitly before close; Unix forks can briefly duplicate descriptors.
        let _ = self.file.unlock();
    }
}

fn is_plain_file(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.is_file() && !meta.file_type().is_symlink() && (meta.file_attributes() & 0x400 == 0)
    }
    #[cfg(not(windows))]
    {
        meta.is_file() && !meta.file_type().is_symlink()
    }
}

fn open_lock_file(path: &Path) -> io::Result<File> {
    match fs::symlink_metadata(path) {
        Ok(meta) if !is_plain_file(&meta) => return Err(io::Error::other("Invalid server lock file")),
        Ok(_) => {}
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(err),
    }
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Never follow a reparse point; keep default sharing so contenders hit `try_lock`.
        options.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let file = options.open(path)?;
    let meta = file.metadata()?;
    if !is_plain_file(&meta) {
        return Err(io::Error::other("Invalid server lock file"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.nlink() != 1 {
            return Err(io::Error::other("Invalid server lock file"));
        }
    }
    Ok(file)
}

fn valid_local_url(raw: &str) -> bool {
    !raw.is_empty()
        && raw.len() <= MAX_LOCAL_URL_LEN
        && (raw.starts_with("http://") || raw.starts_with("https://"))
        && !raw.bytes().any(|b| b < 0x20 || b == 0x7f)
}

fn read_live_owner(path: &Path, self_pid: u32, alive: &impl Fn(u32) -> bool) -> Option<OwnerInfo> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !is_plain_file(&meta) {
        return None;
    }
    let mut bytes = Vec::new();
    File::open(path).ok()?.take(MAX_OWNER_BYTES + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > MAX_OWNER_BYTES {
        return None;
    }
    let mut info: OwnerInfo = serde_json::from_slice(&bytes).ok()?;
    if info.pid == 0 || info.pid == self_pid || !alive(info.pid) {
        return None;
    }
    info.local_url = info.local_url.filter(|url| valid_local_url(url));
    Some(info)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_profile_refuses_with_owner_pid_and_url_and_releases_on_drop() {
        let dir = crate::shared::test_dir("profile-lock");
        let first = ProfileLock::acquire_with_pid(&dir, 4242, |pid| pid == 4242).unwrap();

        let err = ProfileLock::acquire_with_pid(&dir, 9999, |pid| pid == 4242).err().unwrap();
        let message = err.to_string();
        assert!(message.contains("PID 4242"), "{message}");
        assert!(!message.contains("http://"), "{message}");

        first.set_local_url("http://127.0.0.1:9899");
        let err = ProfileLock::acquire_with_pid(&dir, 9999, |pid| pid == 4242).err().unwrap();
        let message = err.to_string();
        assert!(message.contains("PID 4242, http://127.0.0.1:9899"), "{message}");

        let other = crate::shared::test_dir("profile-lock-other");
        let _other_lock = ProfileLock::acquire_with_pid(&other, 9999, |_| true).unwrap();

        drop(first);
        assert!(!dir.join(OWNER_FILE).exists());
        let reacquired = ProfileLock::acquire_with_pid(&dir, 9999, |_| true).unwrap();
        drop(reacquired);

        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&other);
    }

    #[test]
    fn stale_owner_file_without_live_lock_does_not_block_acquisition() {
        let dir = crate::shared::test_dir("profile-lock-stale");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(OWNER_FILE), r#"{"pid":777777,"localUrl":"http://127.0.0.1:9899"}"#).unwrap();

        let lock = ProfileLock::acquire_with_pid(&dir, 5555, |_| false).unwrap();
        let written: OwnerInfo = serde_json::from_slice(&fs::read(dir.join(OWNER_FILE)).unwrap()).unwrap();
        assert_eq!(written, OwnerInfo { pid: 5555, local_url: None });
        drop(lock);
        let _ = fs::remove_dir_all(&dir);
    }
}
