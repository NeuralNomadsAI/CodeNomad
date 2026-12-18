use super::{MAX_BYTES, RestoreMode, Result};
#[cfg(not(mobile))]
use super::{WINDOW_FILES, windows};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
};

pub struct Files {
    pub(super) directory: PathBuf,
    lock: File,
    #[cfg(not(mobile))]
    pub(super) restore_profile: Option<PathBuf>,
    #[cfg(not(mobile))]
    pub(super) primary_window: bool,
    #[cfg(not(mobile))]
    profile_generation: std::sync::Mutex<String>,
    pub(super) keep_window: Option<PathBuf>,
}

impl Drop for Files {
    fn drop(&mut self) {
        // Release explicitly before close; concurrent Unix forks can briefly duplicate descriptors.
        let _ = self.lock.unlock();
    }
}

fn linked(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

pub(super) fn plain(path: &Path, directory: bool) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta)
            if !linked(&meta)
                && if directory {
                    meta.is_dir()
                } else {
                    meta.is_file()
                } =>
        {
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && !directory => Ok(()),
        _ => Err("invalid state storage path".into()),
    }
}

impl Files {
    // The host supplies its owned profile directory after successful bootstrap.
    pub fn open(directory: PathBuf) -> Result<Self> {
        #[cfg(mobile)]
        {
            // Same-process Activity recreation can briefly overlap with a trailing background
            // store flush; wait briefly on `WouldBlock` instead of permanently stranding `Store`.
            for attempt in 0..20 {
                match Self::open_with_lock(directory.clone(), "state.lock", false) {
                    Ok(files) => return Ok(files),
                    Err(err)
                        if attempt < 19
                            && (err
                                .downcast_ref::<std::fs::TryLockError>()
                                .is_some_and(|e| {
                                    matches!(e, std::fs::TryLockError::WouldBlock)
                                })
                                || err.downcast_ref::<std::io::Error>().is_some_and(|e| {
                                    e.kind() == std::io::ErrorKind::WouldBlock
                                })) =>
                    {
                        std::thread::sleep(std::time::Duration::from_millis(25));
                    }
                    Err(err) => return Err(err),
                }
            }
        }
        Self::open_with_lock(directory, "state.lock", false)
    }

    pub(super) fn open_with_lock(directory: PathBuf, name: &str, wait: bool) -> Result<Self> {
        Self::prepare_directory(&directory)?;
        let lock = Self::lock_file(&directory.join(name))?;
        if wait {
            lock.lock()?;
        } else {
            lock.try_lock()?;
        }
        Ok(Self {
            directory,
            lock,
            #[cfg(not(mobile))]
            restore_profile: None,
            #[cfg(not(mobile))]
            primary_window: false,
            #[cfg(not(mobile))]
            profile_generation: Default::default(),
            keep_window: None,
        })
    }

    pub(super) fn prepare_directory(directory: &Path) -> Result<()> {
        if !directory.is_absolute() {
            return Err("absolute state directory required".into());
        }
        #[cfg(mobile)]
        if let Some(app_dir) = crate::platform::paired_device::mobile_app_data_dir()
            && (directory == app_dir || directory.parent() == Some(app_dir.as_path()))
            && let Some(files_dir) = app_dir.parent()
            && let Some(pkg_root) = files_dir.parent()
        {
            plain(pkg_root, true)?;
            match fs::create_dir(files_dir) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e.into()),
            }
            plain(files_dir, true)?;
            if directory != app_dir {
                match fs::create_dir(&app_dir) {
                    Ok(()) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(e) => return Err(e.into()),
                }
                plain(&app_dir, true)?;
            }
        }
        plain(directory.parent().ok_or("missing state parent")?, true)?;
        match fs::create_dir(directory) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.into()),
        }
        plain(directory, true)
    }

    pub(super) fn lock_file(path: &Path) -> Result<File> {
        plain(path, false)?;
        #[allow(clippy::suspicious_open_options)]
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .open(path)?;
        Ok(file)
    }
    #[cfg(all(test, unix))]
    pub(in crate::platform::storage) fn clone_lock_for_test(&self) -> File {
        self.lock.try_clone().unwrap()
    }
    pub fn load(&self) -> Result<Option<Vec<u8>>> {
        self.load_file("state.json", MAX_BYTES)
    }
    pub(super) fn load_file(&self, name: &str, limit: usize) -> Result<Option<Vec<u8>>> {
        Self::read_file(&self.directory, name, limit)
    }

    pub(super) fn read_file(directory: &Path, name: &str, limit: usize) -> Result<Option<Vec<u8>>> {
        let path = directory.join(name);
        plain(&path, false)?;
        let file = match File::open(path) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        if file.metadata()?.len() > limit as u64 {
            return Err("state too large".into());
        }
        let mut bytes = Vec::new();
        file.take(limit as u64 + 1).read_to_end(&mut bytes)?;
        if bytes.len() > limit {
            return Err("state too large".into());
        }
        Ok(Some(bytes))
    }
    #[cfg(test)]
    pub fn save(&self, bytes: &[u8]) -> Result<()> {
        self.save_file("state.json", MAX_BYTES, bytes)
    }
    pub(in crate::platform::storage) fn remove_file(&self, name: &str) -> Result<()> {
        let path = self.directory.join(name);
        plain(&path, false)?;
        match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
        }
    }
    pub(in crate::platform::storage) fn restore_enabled(&self) -> Result<bool> {
        #[cfg(not(mobile))]
        if let Some(profile) = &self.restore_profile {
            let policy = windows::policy(profile)?;
            return Ok(policy.enabled && self.accepts_policy(&policy));
        }
        Self::read_restore_enabled(&self.directory)
    }
    fn read_restore_enabled(directory: &Path) -> Result<bool> {
        let Some(bytes) = Self::read_file(directory, "restore-enabled.json", 128)? else {
            return Ok(true);
        };
        let value: serde_json::Value = serde_json::from_slice(&bytes)?;
        value
            .get("restoreEnabled")
            .and_then(serde_json::Value::as_bool)
            .ok_or_else(|| "invalid restore preference".into())
    }
    pub(super) fn save_restore_enabled_with_sync(
        &self,
        enabled: bool,
        sync_dir: impl FnOnce(&Path) -> std::io::Result<()>,
    ) -> Result<SaveStage> {
        let bytes = serde_json::to_vec(&serde_json::json!({ "restoreEnabled": enabled }))?;
        self.save_file_inner(
            "restore-enabled.json",
            128,
            &bytes,
            || true,
            |temporary, destination| {
                fs::rename(temporary, destination)?;
                Ok(true)
            },
            sync_dir,
        )
    }
    pub(super) fn save_file(&self, name: &str, limit: usize, bytes: &[u8]) -> Result<()> {
        self.save_file_with(
            name,
            limit,
            bytes,
            || true,
            |temporary, destination| {
                fs::rename(temporary, destination)?;
                Ok(true)
            },
        )
        .map(|_| ())
    }
    pub(in crate::platform::storage) fn save_file_with(
        &self,
        name: &str,
        limit: usize,
        bytes: &[u8],
        still_current: impl Fn() -> bool,
        publish: impl FnOnce(&Path, &Path) -> Result<bool>,
    ) -> Result<bool> {
        match self.save_file_inner(name, limit, bytes, still_current, publish, sync_directory)? {
            SaveStage::Published => Ok(true),
            SaveStage::Skipped => Ok(false),
            SaveStage::PublishedDirSyncFailed(err) => Err(err),
        }
    }
    pub(in crate::platform::storage) fn save_file_if(
        &self,
        name: &str,
        limit: usize,
        bytes: &[u8],
        still_current: impl Fn() -> bool,
    ) -> Result<bool> {
        self.save_file_with(
            name,
            limit,
            bytes,
            &still_current,
            |temporary, destination| {
                if !still_current() {
                    return Ok(false);
                }
                fs::rename(temporary, destination)?;
                Ok(true)
            },
        )
    }
    fn save_file_inner(
        &self,
        name: &str,
        limit: usize,
        bytes: &[u8],
        still_current: impl Fn() -> bool,
        publish: impl FnOnce(&Path, &Path) -> Result<bool>,
        sync_dir: impl FnOnce(&Path) -> std::io::Result<()>,
    ) -> Result<SaveStage> {
        if bytes.len() > limit {
            return Err("state too large".into());
        }
        if !still_current() {
            return Ok(SaveStage::Skipped);
        }
        let destination = self.directory.join(name);
        plain(&destination, false)?;
        let directory = destination.parent().ok_or("missing state directory")?;
        let temporary = directory.join(format!(
            ".state-{}.tmp",
            codenomad_client::http::client_id()?
        ));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temporary)?;
        let published = (|| {
            file.write_all(bytes)?;
            file.sync_all()?;
            drop(file);
            #[cfg(not(mobile))]
            if let Some(profile) = &self.restore_profile
                && WINDOW_FILES.contains(&name)
            {
                let generation = self
                    .profile_generation
                    .lock()
                    .map_err(|_| "window startup policy unavailable")?;
                return windows::publish_window(
                    profile,
                    &self.directory,
                    self.primary_window,
                    &generation,
                    || publish(&temporary, &destination),
                );
            }
            publish(&temporary, &destination)
        })();
        match published {
            Ok(true) => match sync_dir(directory) {
                Ok(()) => Ok(SaveStage::Published),
                Err(err) => Ok(SaveStage::PublishedDirSyncFailed(err.into())),
            },
            Ok(false) => {
                let _ = fs::remove_file(temporary);
                Ok(SaveStage::Skipped)
            }
            Err(err) => {
                let _ = fs::remove_file(temporary);
                Err(err)
            }
        }
    }

    #[cfg(not(mobile))]
    pub(super) fn accepts_policy(&self, policy: &windows::RestorePolicy) -> bool {
        self.profile_generation
            .lock()
            .is_ok_and(|generation| *generation == policy.generation)
    }

    #[cfg(not(mobile))]
    pub(super) fn accept_generation(&self, generation: String) -> Result<()> {
        if self.load_file("window-policy.json", 128)?.as_deref() != Some(generation.as_bytes()) {
            self.save_file("window-policy.json", 128, generation.as_bytes())?;
        }
        *self
            .profile_generation
            .lock()
            .map_err(|_| "window startup policy unavailable")? = generation;
        Ok(())
    }
}

pub(super) enum SaveStage {
    Skipped,
    Published,
    PublishedDirSyncFailed(Box<dyn std::error::Error + Send + Sync>),
}

pub(super) fn sync_directory(directory: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        File::open(directory)?.sync_all()?;
    }
    #[cfg(not(unix))]
    let _ = directory;
    Ok(())
}

pub(super) fn reconcile_restore_marker(
    stage: Result<SaveStage>,
    actual: RestoreMode,
    expected: RestoreMode,
) -> Result<()> {
    match stage {
        Ok(SaveStage::Published | SaveStage::PublishedDirSyncFailed(_)) if actual == expected => {
            Ok(())
        }
        Ok(SaveStage::PublishedDirSyncFailed(err)) => Err(err),
        Ok(SaveStage::Published | SaveStage::Skipped) => {
            Err("restore preference verification failed".into())
        }
        Err(err) => Err(err),
    }
}
