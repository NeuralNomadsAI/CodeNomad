//! Single-instance profile lock (`<data>/server.lock`) and private runtime attachment record
//! (`<data>/runtime.json`) for autonomous desktop daemon mode (`--desktop-daemon`).
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read},
    path::{Path, PathBuf},
    time::Duration,
};

use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use super::relaunch::ShutdownIntent;
use crate::shared::data_owner;

pub const LOCK_FILE: &str = "server.lock";
pub const RUNTIME_FILE: &str = "runtime.json";
const MAX_RUNTIME_BYTES: u64 = 8 * 1024;

/// Exclusive OS lock guaranteeing at most one autonomous desktop `codenomad-rs` per `<data>` profile.
/// The OS kernel releases the lock automatically if the process crashes.
pub struct ServerLock {
    file: File,
}

impl Drop for ServerLock {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

fn busy() -> io::Error {
    io::Error::new(io::ErrorKind::WouldBlock, "CodeNomad server is already running for this profile")
}

fn is_reparse_point(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_type().is_symlink() || (meta.file_attributes() & 0x0400) != 0
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

fn is_symlink_or_non_file(meta: &fs::Metadata) -> bool {
    !meta.is_file() || is_reparse_point(meta)
}

fn verify_owned_dir(data: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(data)?;
    if !meta.is_dir() || is_reparse_point(&meta) {
        return Err(io::Error::other("Data directory must be a physical directory"));
    }
    if !data_owner::owned_by_current_user(data)? {
        return Err(io::Error::other("Data directory is owned by another account"));
    }
    Ok(())
}

fn verify_existing_private_file(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if is_symlink_or_non_file(&meta) {
                return Err(io::Error::other("Private server file must be a physical regular file"));
            }
            if data_owner::foreign(path)? {
                return Err(io::Error::other("Private server file is owned by another account"));
            }
            Ok(true)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

/// Tries again for about 200 ms: a window probing whether a server runs holds the lock for an instant.
fn retry_busy<T>(mut attempt: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    for _ in 0..8 {
        match attempt() {
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            result => return result,
        }
    }
    attempt()
}

impl ServerLock {
    pub fn acquire(data: &Path) -> io::Result<Self> {
        retry_busy(|| Self::try_acquire(data))
    }

    fn try_acquire(data: &Path) -> io::Result<Self> {
        verify_owned_dir(data)?;
        let path = data.join(LOCK_FILE);
        verify_existing_private_file(&path)?;

        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            // Exclusive share mode + FILE_FLAG_OPEN_REPARSE_POINT (never follow symlinks/junctions).
            options.share_mode(0).custom_flags(0x0020_0000);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        }

        let file = match options.open(&path) {
            Ok(file) => file,
            #[cfg(windows)]
            Err(e) if matches!(e.raw_os_error(), Some(32 | 33)) => return Err(busy()),
            Err(e) => return Err(e),
        };
        let meta = file.metadata()?;
        if is_symlink_or_non_file(&meta) {
            return Err(io::Error::other("Invalid server lock file"));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            // SAFETY: geteuid has no preconditions.
            let euid = unsafe { libc::geteuid() };
            if meta.nlink() != 1 || meta.uid() != euid {
                return Err(io::Error::other("Invalid server lock file"));
            }
        }
        match file.try_lock() {
            Ok(()) => Ok(Self { file }),
            Err(fs::TryLockError::WouldBlock) => Err(busy()),
            Err(fs::TryLockError::Error(e)) => Err(e),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeInfo {
    pub version: u32,
    pub pid: u32,
    pub start_id: String,
    pub url: String,
    pub server_id: Option<String>,
    pub server_version: String,
    pub cookie_name: String,
    pub attach_token: Option<String>,
}

/// Atomically published `<data>/runtime.json`, removed cleanly on graceful shutdown or drop.
pub struct RuntimeRecord {
    path: PathBuf,
    removed: bool,
}

impl RuntimeRecord {
    pub fn publish(data: &Path, info: &RuntimeInfo) -> io::Result<Self> {
        verify_owned_dir(data)?;
        let path = data.join(RUNTIME_FILE);
        verify_existing_private_file(&path)?;
        let mut bytes = serde_json::to_vec(info).map_err(|e| io::Error::other(e.to_string()))?;
        bytes.push(b'\n');
        crate::fs_util::private_io::write_private(&path, &bytes)?;
        Ok(Self { path, removed: false })
    }

    pub fn remove(&mut self) -> io::Result<()> {
        if self.removed {
            return Ok(());
        }
        let mut last_err = None;
        for attempt in 0..4 {
            match fs::remove_file(&self.path) {
                Ok(()) => {
                    self.removed = true;
                    return Ok(());
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    self.removed = true;
                    return Ok(());
                }
                Err(e) => {
                    last_err = Some(e);
                    if attempt < 3 {
                        std::thread::sleep(std::time::Duration::from_millis(250));
                    }
                }
            }
        }
        Err(last_err.unwrap())
    }
}

impl Drop for RuntimeRecord {
    fn drop(&mut self) {
        if !self.removed {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// Reads `<data>/runtime.json` only after verifying physical path, owner, bounds, schema version,
/// and strict loopback HTTP URL.
#[cfg_attr(not(test), allow(dead_code))]
pub fn read_verified(data: &Path) -> io::Result<Option<RuntimeInfo>> {
    verify_owned_dir(data)?;
    let path = data.join(RUNTIME_FILE);
    if !verify_existing_private_file(&path)? {
        return Ok(None);
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x0020_0000);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = match options.open(&path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let meta = file.metadata()?;
    if is_symlink_or_non_file(&meta) {
        return Err(io::Error::other("Invalid runtime record file"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: geteuid has no preconditions.
        let euid = unsafe { libc::geteuid() };
        if meta.nlink() != 1 || meta.uid() != euid {
            return Err(io::Error::other("Invalid runtime record file"));
        }
    }
    let mut bytes = Vec::new();
    file.take(MAX_RUNTIME_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_RUNTIME_BYTES {
        return Err(io::Error::other("Runtime record exceeds size limit"));
    }
    let info: RuntimeInfo = serde_json::from_slice(&bytes).map_err(|e| io::Error::other(e.to_string()))?;
    if info.version != 1 {
        return Err(io::Error::other("Unsupported runtime record version"));
    }
    let parsed = reqwest::Url::parse(&info.url).map_err(|e| io::Error::other(e.to_string()))?;
    let loopback = parsed.scheme() == "http"
        && parsed.username().is_empty()
        && parsed.password().is_none()
        && parsed.host_str().is_some_and(|h| h == "127.0.0.1")
        && parsed.port().is_some_and(|port| port != 0)
        && parsed.origin().ascii_serialization() == info.url;
    if !loopback {
        return Err(io::Error::other("Runtime record URL must be loopback HTTP"));
    }
    Ok(Some(info))
}

/// Written by the desktop when this server did not stop: the `startId` it means.
pub const STOP_FILE: &str = "stop-request";

/// Obeys `STOP_FILE` once published. Ends this process when no stop has started 30 s later: only then
/// is it hung. A stop that started, here or over HTTP, may save for as long as it needs.
pub fn obey_stop_request(data: PathBuf, start_id: String, shutdown: CancellationToken, intent: ShutdownIntent) {
    watch_stop_request(data, start_id, Duration::from_secs(30), shutdown, intent, || {
        // On its own thread: the log may be what hangs.
        std::thread::spawn(|| super::log_file::error("app", "Server hung: exiting on the desktop's stop request"));
        std::thread::sleep(Duration::from_secs(1));
        // 0: the Windows login launcher restarts any other code.
        std::process::exit(0);
    });
}

/// The file is read on a thread of its own, which a blocked runtime cannot stop.
fn watch_stop_request(
    data: PathBuf,
    start_id: String,
    patience: Duration,
    shutdown: CancellationToken,
    intent: ShutdownIntent,
    hung: impl FnOnce() + Send + 'static,
) {
    let runtime = tokio::runtime::Handle::current();
    std::thread::spawn(move || {
        let request = data.join(STOP_FILE);
        while fs::read_to_string(&request).ok().as_deref() != Some(start_id.as_str()) {
            std::thread::sleep(Duration::from_millis(500));
        }
        let _ = fs::remove_file(&request);
        let stop = shutdown.clone();
        runtime.spawn(async move {
            intent.request_shutdown();
            stop.cancel();
        });
        std::thread::sleep(patience);
        if !shutdown.is_cancelled() {
            // A record left behind would have an open window start a server again.
            let _ = RuntimeRecord { path: data.join(RUNTIME_FILE), removed: false }.remove();
            hung();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stop_request_ends_only_a_server_that_never_starts_stopping() {
        let dir = crate::shared::test_dir("daemon-stop-request");
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        // A healthy server, one busy saving once stopped, and a hung one.
        for (stopping, blocked) in [(false, false), (true, true), (false, true)] {
            fs::write(dir.join(RUNTIME_FILE), b"{}").unwrap();
            fs::write(dir.join(STOP_FILE), "start-1").unwrap();
            let shutdown = CancellationToken::new();
            if stopping {
                shutdown.cancel();
            }
            let (ended, hung_ran) = std::sync::mpsc::channel();
            let hung = blocked && !stopping;
            runtime.block_on(async {
                watch_stop_request(
                    dir.clone(),
                    "start-1".into(),
                    Duration::from_secs(1),
                    shutdown.clone(),
                    ShutdownIntent::new(),
                    move || ended.send(()).unwrap(),
                );
                if !blocked {
                    shutdown.cancelled().await;
                }
                // The runtime's only thread waits here, past the patience.
                assert_eq!(hung_ran.recv_timeout(Duration::from_secs(5)).is_ok(), hung);
            });
            assert_eq!(dir.join(RUNTIME_FILE).exists(), !hung);
        }
        let _ = fs::remove_dir_all(&dir);
    }

    fn sample_info() -> RuntimeInfo {
        RuntimeInfo {
            version: 1,
            pid: std::process::id(),
            start_id: "start-1".into(),
            url: "http://127.0.0.1:9899".into(),
            server_id: Some("00000000-0000-0000-0000-000000000001".into()),
            server_version: "2.0.7".into(),
            cookie_name: "codenomad_session".into(),
            attach_token: Some("secret-token".into()),
        }
    }

    #[test]
    fn server_lock_enforces_mutual_exclusion_and_releases_on_drop() {
        let dir = crate::shared::test_dir("daemon-lock");
        data_owner::protect(&dir).unwrap();

        let first = ServerLock::acquire(&dir).unwrap();
        let second = ServerLock::acquire(&dir);
        assert_eq!(second.err().map(|e| e.kind()), Some(io::ErrorKind::WouldBlock));

        drop(first);
        let third = ServerLock::acquire(&dir).unwrap();
        drop(third);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_briefly_busy_lock_is_waited_out() {
        let mut held = 3;
        let taken = retry_busy(|| {
            if held == 0 {
                return Ok(());
            }
            held -= 1;
            Err(busy())
        });
        assert!(taken.is_ok());
    }

    #[test]
    fn runtime_record_publishes_verifies_and_cleans_up_atomically() {
        let dir = crate::shared::test_dir("daemon-runtime");
        data_owner::protect(&dir).unwrap();
        let info = sample_info();

        assert_eq!(read_verified(&dir).unwrap(), None);
        let mut record = RuntimeRecord::publish(&dir, &info).unwrap();
        assert_eq!(read_verified(&dir).unwrap(), Some(info.clone()));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(dir.join(RUNTIME_FILE)).unwrap().permissions().mode() & 0o777, 0o600);
        }

        record.remove().unwrap();
        assert_eq!(read_verified(&dir).unwrap(), None);
        // Second remove is idempotent.
        record.remove().unwrap();

        // Drop removes a published record automatically.
        {
            let _scoped = RuntimeRecord::publish(&dir, &info).unwrap();
            assert!(dir.join(RUNTIME_FILE).is_file());
        }
        assert!(!dir.join(RUNTIME_FILE).exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn daemon_files_refuse_non_files_symlinks_and_invalid_runtime_records() {
        let dir = crate::shared::test_dir("daemon-refuse");
        data_owner::protect(&dir).unwrap();

        // Directory at lock or runtime path is refused.
        fs::create_dir(dir.join(LOCK_FILE)).unwrap();
        assert!(ServerLock::acquire(&dir).is_err());
        fs::remove_dir(dir.join(LOCK_FILE)).unwrap();

        fs::create_dir(dir.join(RUNTIME_FILE)).unwrap();
        assert!(RuntimeRecord::publish(&dir, &sample_info()).is_err());
        assert!(read_verified(&dir).is_err());
        fs::remove_dir(dir.join(RUNTIME_FILE)).unwrap();

        // Symlink at lock or runtime path is refused (when the OS permits creating symlinks).
        let target = dir.join("target.txt");
        fs::write(&target, b"{}").unwrap();
        #[cfg(unix)]
        let symlink_lock = std::os::unix::fs::symlink(&target, dir.join(LOCK_FILE)).is_ok();
        #[cfg(windows)]
        let symlink_lock = std::os::windows::fs::symlink_file(&target, dir.join(LOCK_FILE)).is_ok();
        if symlink_lock {
            assert!(ServerLock::acquire(&dir).is_err());
            let _ = fs::remove_file(dir.join(LOCK_FILE));
        }

        #[cfg(unix)]
        let symlink_rt = std::os::unix::fs::symlink(&target, dir.join(RUNTIME_FILE)).is_ok();
        #[cfg(windows)]
        let symlink_rt = std::os::windows::fs::symlink_file(&target, dir.join(RUNTIME_FILE)).is_ok();
        if symlink_rt {
            assert!(RuntimeRecord::publish(&dir, &sample_info()).is_err());
            assert!(read_verified(&dir).is_err());
            let _ = fs::remove_file(dir.join(RUNTIME_FILE));
        }

        // Non-loopback URL or unknown version in runtime.json is refused by read_verified.
        let mut bad_url = sample_info();
        bad_url.url = "http://192.0.2.5:9899".into();
        let _guard = RuntimeRecord::publish(&dir, &bad_url).unwrap();
        assert!(read_verified(&dir).is_err());
        drop(_guard);

        let mut bad_ver = sample_info();
        bad_ver.version = 2;
        let _guard2 = RuntimeRecord::publish(&dir, &bad_ver).unwrap();
        assert!(read_verified(&dir).is_err());
        drop(_guard2);

        let _ = fs::remove_dir_all(&dir);
    }
}
