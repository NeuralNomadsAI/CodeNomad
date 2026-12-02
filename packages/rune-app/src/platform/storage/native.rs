mod draft_blobs;
mod file_drafts;
#[cfg(not(target_os = "android"))]
mod profile_policy;
#[cfg(not(target_os = "android"))]
pub(crate) mod windows;

use super::*;
use crate::missions::task_seen::{PendingSeen, SeenWrite};
pub(crate) use draft_blobs::payloads as draft_payloads;
use file_drafts::FileDraftQueue;
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
};

#[cfg(not(target_os = "android"))]
const TAURI_IMPORT_BLOCKED: &str = "tauri-import-blocked";

pub struct Files {
    directory: PathBuf,
    lock: File,
    #[cfg(not(target_os = "android"))]
    restore_profile: Option<PathBuf>,
    #[cfg(not(target_os = "android"))]
    primary_window: bool,
    #[cfg(not(target_os = "android"))]
    profile_generation: std::sync::Mutex<String>,
    keep_window: Option<PathBuf>,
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
fn plain(path: &Path, directory: bool) -> Result<()> {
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
        #[cfg(target_os = "android")]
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

    fn open_with_lock(directory: PathBuf, name: &str, wait: bool) -> Result<Self> {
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
            #[cfg(not(target_os = "android"))]
            restore_profile: None,
            #[cfg(not(target_os = "android"))]
            primary_window: false,
            #[cfg(not(target_os = "android"))]
            profile_generation: Default::default(),
            keep_window: None,
        })
    }

    fn prepare_directory(directory: &Path) -> Result<()> {
        if !directory.is_absolute() {
            return Err("absolute state directory required".into());
        }
        #[cfg(target_os = "android")]
        if let Some(app_dir) = crate::platform::paired_device::android_app_data_dir()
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

    fn lock_file(path: &Path) -> Result<File> {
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
    pub(super) fn clone_lock_for_test(&self) -> File {
        self.lock.try_clone().unwrap()
    }
    pub fn load(&self) -> Result<Option<Vec<u8>>> {
        self.load_file("state.json", MAX_BYTES)
    }
    fn load_file(&self, name: &str, limit: usize) -> Result<Option<Vec<u8>>> {
        Self::read_file(&self.directory, name, limit)
    }

    fn read_file(directory: &Path, name: &str, limit: usize) -> Result<Option<Vec<u8>>> {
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
    pub fn save(&self, bytes: &[u8]) -> Result<()> {
        self.save_file("state.json", MAX_BYTES, bytes)
    }
    pub(super) fn remove_file(&self, name: &str) -> Result<()> {
        let path = self.directory.join(name);
        plain(&path, false)?;
        match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
        }
    }
    pub(super) fn restore_enabled(&self) -> Result<bool> {
        #[cfg(not(target_os = "android"))]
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
    fn save_restore_enabled_with_sync(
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
    fn save_file(&self, name: &str, limit: usize, bytes: &[u8]) -> Result<()> {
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
    pub(super) fn save_file_with(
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
            #[cfg(not(target_os = "android"))]
            if let Some(profile) = &self.restore_profile
                && matches!(
                    name,
                    "state.json" | "outlines-v1.json" | "workspace-file-drafts.json"
                )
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

    #[cfg(not(target_os = "android"))]
    fn accepts_policy(&self, policy: &windows::RestorePolicy) -> bool {
        self.profile_generation
            .lock()
            .is_ok_and(|generation| *generation == policy.generation)
    }

    #[cfg(not(target_os = "android"))]
    fn accept_policy(&self, policy: windows::RestorePolicy) -> Result<()> {
        if self.load_file("window-policy.json", 128)?.as_deref()
            != Some(policy.generation.as_bytes())
        {
            self.save_file("window-policy.json", 128, policy.generation.as_bytes())?;
        }
        *self
            .profile_generation
            .lock()
            .map_err(|_| "window startup policy unavailable")? = policy.generation;
        Ok(())
    }
}

enum SaveStage {
    Skipped,
    Published,
    PublishedDirSyncFailed(Box<dyn std::error::Error + Send + Sync>),
}

fn sync_directory(directory: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        File::open(directory)?.sync_all()?;
    }
    #[cfg(not(unix))]
    let _ = directory;
    Ok(())
}

fn reconcile_restore_marker(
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

pub(super) struct WriteGate {
    pub(super) generation: u64,
    pub(super) restore: RestoreMode,
    pub(super) frozen: bool,
}

impl WriteGate {
    fn new(restore: RestoreMode) -> Self {
        Self {
            generation: 0,
            restore,
            frozen: false,
        }
    }

    pub(super) fn admit(&self) -> Option<u64> {
        (!self.frozen && self.restore == RestoreMode::Enabled).then_some(self.generation)
    }

    pub(super) fn allows(&self, generation: u64) -> bool {
        !self.frozen && self.restore == RestoreMode::Enabled && self.generation == generation
    }
}

#[derive(Clone)]
pub struct Store {
    files: std::sync::Arc<Files>,
    profile_control: std::sync::Arc<std::sync::Mutex<ProfileControl>>,
    manages_profile: bool,
    state_lock: std::sync::Arc<std::sync::Mutex<()>>,
    file_drafts_lock: std::sync::Arc<std::sync::Mutex<()>>,
    #[cfg(not(target_os = "android"))]
    preferences_frame_lock: std::sync::Arc<std::sync::Mutex<()>>,
    staged: std::sync::Arc<std::sync::Mutex<Option<Vec<u8>>>>,
    staged_seq: std::sync::Arc<std::sync::atomic::AtomicU64>,
    file_drafts_queue: std::sync::Arc<std::sync::Mutex<FileDraftQueue>>,
    mission_seen_write:
        std::sync::Arc<std::sync::Mutex<Option<tokio::task::JoinHandle<PendingSeen>>>>,
    pub(super) gate: std::sync::Arc<std::sync::Mutex<WriteGate>>,
}

#[cfg(any(target_os = "android", test))]
mod android_unconfirmed {
    use super::*;
    use std::sync::{
        LazyLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    };

    const FLAG_FILE: &str = "preferences-unconfirmed.flag";

    #[derive(Default)]
    struct MarkerState {
        checked_gen: u64,
        startup_warning_pending: bool,
        durable: bool,
    }

    static GATE: LazyLock<async_lock::Mutex<MarkerState>> =
        LazyLock::new(|| async_lock::Mutex::new(MarkerState::default()));
    static STARTUP_GEN: AtomicU64 = AtomicU64::new(1);
    static EPOCH: AtomicU64 = AtomicU64::new(0);
    static DURABLE: AtomicBool = AtomicBool::new(false);
    static TMP_SEQ: AtomicU64 = AtomicU64::new(0);
    #[cfg(test)]
    static TEST_DIR: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);

    #[cfg(target_os = "android")]
    pub(super) fn current_generation() -> u64 {
        STARTUP_GEN.load(Ordering::SeqCst)
    }

    pub(super) fn begin_startup() -> u64 {
        STARTUP_GEN.fetch_add(1, Ordering::SeqCst) + 1
    }

    #[cfg(test)]
    pub(super) fn reset_test_dir(dir: Option<PathBuf>) {
        if let Ok(mut slot) = TEST_DIR.lock() {
            *slot = dir;
        }
        EPOCH.fetch_add(1, Ordering::SeqCst);
        DURABLE.store(false, Ordering::SeqCst);
        if let Some(mut state) = GATE.try_lock() {
            *state = MarkerState::default();
        }
    }

    fn marker_dir() -> Result<PathBuf> {
        #[cfg(test)]
        {
            return TEST_DIR
                .lock()
                .map_err(|_| "state store unavailable")?
                .clone()
                .ok_or_else(|| "state store unavailable".into());
        }
        #[cfg(all(target_os = "android", not(test)))]
        {
            crate::platform::paired_device::android_app_data_dir()
                .ok_or_else(|| "state store unavailable".into())
        }
    }

    fn read_flag_sync(dir: &Path) -> bool {
        let path = dir.join(FLAG_FILE);
        if plain(&path, false).is_err() {
            return false;
        }
        fs::read(&path).is_ok_and(|bytes| bytes == b"1")
    }

    fn write_flag_sync(dir: &Path) -> Result<()> {
        Files::prepare_directory(dir)?;
        let path = dir.join(FLAG_FILE);
        plain(&path, false)?;
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let temp = dir.join(format!("{FLAG_FILE}.{}.{seq}.tmp", std::process::id()));
        let write = (|| -> Result<()> {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temp)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                file.set_permissions(fs::Permissions::from_mode(0o600))?;
            }
            file.write_all(b"1")?;
            file.sync_all()?;
            drop(file);
            fs::rename(&temp, &path)?;
            #[cfg(unix)]
            if let Ok(parent) = File::open(dir) {
                let _ = parent.sync_all();
            }
            Ok(())
        })();
        if write.is_err() {
            let _ = fs::remove_file(&temp);
        }
        write
    }

    fn remove_flag_sync(dir: &Path) -> Result<()> {
        let path = dir.join(FLAG_FILE);
        plain(&path, false)?;
        match fs::remove_file(&path) {
            Ok(()) => {
                #[cfg(unix)]
                if let Ok(parent) = File::open(dir) {
                    let _ = parent.sync_all();
                }
                Ok(())
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(err.into()),
        }
    }

    pub(super) async fn persist(admitted_gen: u64) -> Result<()> {
        let dir = marker_dir()?;
        if STARTUP_GEN.load(Ordering::SeqCst) != admitted_gen {
            return Err("activity superseded".into());
        }
        EPOCH.fetch_add(1, Ordering::SeqCst);
        let mut state = GATE.lock().await;
        if STARTUP_GEN.load(Ordering::SeqCst) != admitted_gen || admitted_gen < state.checked_gen {
            return Err("activity superseded".into());
        }
        if state.checked_gen < admitted_gen {
            let read_dir = dir.clone();
            let present = tokio::task::spawn_blocking(move || read_flag_sync(&read_dir))
                .await
                .unwrap_or(false);
            state.startup_warning_pending = present;
            state.checked_gen = admitted_gen;
        }
        if !state.durable {
            let write_dir = dir;
            tokio::task::spawn_blocking(move || write_flag_sync(&write_dir))
                .await
                .map_err(|_| "state store worker cancelled")??;
            state.durable = true;
            DURABLE.store(true, Ordering::SeqCst);
        }
        Ok(())
    }

    pub(super) async fn peek_startup(generation: u64) -> bool {
        let Ok(dir) = marker_dir() else {
            return false;
        };
        let mut state = GATE.lock().await;
        if generation < state.checked_gen {
            return false;
        }
        if state.checked_gen < generation {
            let present = tokio::task::spawn_blocking(move || read_flag_sync(&dir))
                .await
                .unwrap_or(false);
            state.startup_warning_pending = present;
            state.checked_gen = generation;
            state.durable = present;
            DURABLE.store(present, Ordering::SeqCst);
        }
        state.startup_warning_pending
    }

    pub(super) fn acknowledge_startup(generation: u64) {
        crate::platform::spawn(async move {
            let mut state = GATE.lock().await;
            if state.checked_gen == generation {
                state.startup_warning_pending = false;
            }
        });
    }

    pub(super) fn clear() {
        if !DURABLE.load(Ordering::SeqCst) {
            return;
        }
        let Ok(dir) = marker_dir() else {
            return;
        };
        let expected_epoch = EPOCH.load(Ordering::SeqCst);
        let expected_gen = STARTUP_GEN.load(Ordering::SeqCst);
        crate::platform::spawn(async move {
            let mut state = GATE.lock().await;
            if state.checked_gen != expected_gen
                || STARTUP_GEN.load(Ordering::SeqCst) != expected_gen
                || state.startup_warning_pending
                || !state.durable
                || EPOCH.load(Ordering::SeqCst) != expected_epoch
            {
                return;
            }
            let removed = tokio::task::spawn_blocking(move || remove_flag_sync(&dir))
                .await
                .ok()
                .is_some_and(|res| res.is_ok());
            if removed {
                state.durable = false;
                DURABLE.store(false, Ordering::SeqCst);
            }
        });
    }
}

#[cfg(target_os = "android")]
pub(crate) fn android_startup_generation() -> u64 {
    android_unconfirmed::current_generation()
}

#[cfg(any(target_os = "android", test))]
pub(crate) fn begin_android_startup_check() -> u64 {
    android_unconfirmed::begin_startup()
}

#[cfg(any(target_os = "android", test))]
pub(crate) async fn persist_unconfirmed_preference_writes(admitted_gen: u64) -> Result<()> {
    android_unconfirmed::persist(admitted_gen).await
}

#[cfg(any(target_os = "android", test))]
pub(crate) async fn peek_unconfirmed_preference_writes_async(generation: u64) -> bool {
    android_unconfirmed::peek_startup(generation).await
}

#[cfg(any(target_os = "android", test))]
pub(crate) fn acknowledge_startup_unconfirmed_warning(generation: u64) {
    android_unconfirmed::acknowledge_startup(generation);
}

#[cfg(any(target_os = "android", test))]
pub(crate) fn clear_unconfirmed_preference_writes() {
    android_unconfirmed::clear();
}

#[cfg(test)]
pub(crate) fn reset_android_unconfirmed_dir_for_test(dir: Option<PathBuf>) {
    android_unconfirmed::reset_test_dir(dir);
}

#[derive(Default)]
struct ProfileControl {
    files: Option<std::sync::Arc<Files>>,
    #[cfg(not(target_os = "android"))]
    next_attempt: Option<std::time::Instant>,
}

impl Store {
    pub(crate) fn mission_task_seen(&self) -> crate::missions::task_seen::SeenProjects {
        use crate::missions::task_seen::{STORE_BYTES, decode_projects};
        self.files
            .load_file("mission-task-seen.json", STORE_BYTES)
            .ok()
            .flatten()
            .map_or_else(Default::default, |bytes| decode_projects(&bytes))
    }

    pub(crate) fn save_mission_task_seen(
        &self,
        write: SeenWrite,
    ) -> impl Future<Output = Result<()>> + use<> {
        use crate::missions::task_seen::{STORE_BYTES, decode_projects, encode_projects};
        let (done, reply) = tokio::sync::oneshot::channel::<Result<()>>();
        if let Ok(mut tail) = self.mission_seen_write.lock() {
            let previous = tail.take();
            let files = self.files.clone();
            // Chain at admission so executor scheduling cannot reorder the acknowledgements.
            *tail = Some(crate::platform::runtime().spawn(async move {
                let mut retry = match previous {
                    Some(previous) => previous.await.unwrap_or_default(),
                    None => PendingSeen::default(),
                };
                let result = tokio::task::spawn_blocking(move || {
                    let outcome = (|| {
                        let name = "mission-task-seen.json";
                        let mut projects = files
                            .load_file(name, STORE_BYTES)?
                            .map_or_else(Default::default, |bytes| decode_projects(&bytes));
                        retry.apply(&mut projects);
                        write.apply(&mut projects);
                        files.save_file(name, STORE_BYTES, &encode_projects(&projects))
                    })();
                    if outcome.is_err() {
                        retry.retain(write);
                    } else {
                        retry = PendingSeen::default();
                    }
                    drop(files);
                    let _ = done.send(outcome);
                    retry
                })
                .await;
                result.unwrap_or_default()
            }));
        }
        async move { reply.await? }
    }

    pub(crate) fn memory_seen(&self) -> Result<std::collections::BTreeMap<String, i64>> {
        let _guard = self
            .state_lock
            .lock()
            .map_err(|_| "state store unavailable")?;
        memory_seen(&self.files)
    }

    pub(crate) async fn mark_memory_seen(&self, key: String, at: i64) -> Result<()> {
        if key.len() > 1024 {
            return Err("Invalid memory consultation key".into());
        }
        let files = self.files.clone();
        let state_lock = self.state_lock.clone();
        tokio::task::spawn_blocking(move || {
            let _guard = state_lock.lock().map_err(|_| "state store unavailable")?;
            let mut marks = memory_seen(&files)?;
            if marks.len() >= 256 && !marks.contains_key(&key) {
                if let Some(oldest) = marks
                    .iter()
                    .min_by_key(|(_, at)| *at)
                    .map(|(key, _)| key.clone())
                {
                    marks.remove(&oldest);
                }
            }
            let mark = marks.entry(key).or_default();
            *mark = (*mark).max(at);
            files.save_file("memory-seen.json", 320 * 1024, &serde_json::to_vec(&marks)?)
        })
        .await?
    }
    #[cfg(not(target_os = "android"))]
    pub(crate) fn preferences_frame(&self) -> Option<Vec<u8>> {
        let _guard = self.preferences_frame_lock.lock().ok()?;
        self.files.load_file("preferences.json", 512).ok().flatten()
    }

    #[cfg(not(target_os = "android"))]
    pub(crate) fn save_preferences_frame(&self, bytes: &[u8]) -> Result<()> {
        let _guard = self
            .preferences_frame_lock
            .lock()
            .map_err(|_| "state store unavailable")?;
        self.files.save_file("preferences.json", 512, bytes)
    }

    pub async fn open(directory: PathBuf) -> Result<Self> {
        Self::open_inner(directory, None, false, true).await
    }

    #[cfg(not(target_os = "android"))]
    pub(crate) async fn open_window(
        directory: PathBuf,
        profile: PathBuf,
        leads_profile: bool,
        primary: bool,
    ) -> Result<Self> {
        Self::open_inner(directory, Some(profile), leads_profile, primary).await
    }

    pub(crate) fn manages_startup_state(&self) -> bool {
        if self.manages_profile {
            return true;
        }
        #[cfg(not(target_os = "android"))]
        if let Some(profile) = &self.files.restore_profile
            && let Ok(mut control) = self.profile_control.lock()
        {
            if control.files.is_some() {
                return true;
            }
            let now = std::time::Instant::now();
            if control.next_attempt.is_none_or(|next| now >= next) {
                control.next_attempt = Some(now + std::time::Duration::from_millis(500));
                if matches!(windows::main_is_open(profile), Ok(false)) {
                    control.files = Files::open(profile.clone()).ok().map(std::sync::Arc::new);
                }
            }
            return control.files.is_some();
        }
        false
    }

    fn profile_controls(&self) -> Option<std::sync::Arc<Files>> {
        self.profile_control.lock().ok()?.files.clone()
    }

    #[cfg(not(target_os = "android"))]
    pub(crate) fn refresh_profile_control(&self) {
        if self.files.restore_profile.is_some()
            && let Ok(mut control) = self.profile_control.lock()
        {
            control.next_attempt = None;
        }
    }

    async fn open_inner(
        directory: PathBuf,
        restore_profile: Option<PathBuf>,
        leads_profile: bool,
        primary: bool,
    ) -> Result<Self> {
        let (files, restore, profile_control, manages_profile) =
            tokio::task::spawn_blocking(move || {
                if !primary && restore_profile.is_some() {
                    Files::prepare_directory(
                        directory.parent().ok_or("missing window state directory")?,
                    )?;
                }
                let mut files = Files::open(directory)?;
                let separate_profile = restore_profile
                    .as_ref()
                    .filter(|profile| *profile != &files.directory);
                #[cfg(target_os = "android")]
                let profile_control = {
                    let _ = leads_profile;
                    None
                };
                #[cfg(not(target_os = "android"))]
                let profile_control = separate_profile
                    .filter(|_| primary || leads_profile)
                    .and_then(|profile| Files::open(profile.clone()).ok());
                let manages_profile = separate_profile.is_none() || profile_control.is_some();
                files.keep_window = restore_profile.as_ref().map(|profile| {
                    if primary {
                        profile.clone()
                    } else {
                        files.directory.clone()
                    }
                });
                #[cfg(not(target_os = "android"))]
                {
                    files.primary_window = primary;
                    files.restore_profile = restore_profile;
                }
                #[cfg(not(target_os = "android"))]
                if let Some(profile) = &files.restore_profile
                    && let Ok((policy, registered)) =
                        windows::window_policy(profile, &files.directory, primary)
                {
                    let saved = files.load_file("window-policy.json", 128)?;
                    let current = saved.as_deref() == Some(policy.generation.as_bytes());
                    let compatible_main = primary && saved.is_none() && !policy.cleared;
                    if (!registered || !current) && !compatible_main {
                        files.remove_file("state.json")?;
                        files.clear_blobs()?;
                        files.remove_file("outlines-v1.json")?;
                        files.remove_file("workspace-file-drafts.json")?;
                    }
                    files.accept_policy(policy)?;
                }
                // Only an absent marker defaults to enabled; unreadable/malformed files stay Unknown
                // so writes stay blocked without being mistaken for an explicit Disable.
                let restore = match profile_control.as_ref().unwrap_or(&files).restore_enabled() {
                    Ok(true) => RestoreMode::Enabled,
                    Ok(false) => RestoreMode::Disabled,
                    Err(_) => RestoreMode::Unknown,
                };
                if restore == RestoreMode::Disabled {
                    let _ = files.clear_blobs();
                }
                Ok::<_, Box<dyn std::error::Error + Send + Sync>>((
                    files,
                    restore,
                    profile_control,
                    manages_profile,
                ))
            })
            .await??;
        let store = Self {
            files: std::sync::Arc::new(files),
            profile_control: std::sync::Arc::new(std::sync::Mutex::new(ProfileControl {
                files: profile_control.map(std::sync::Arc::new),
                ..Default::default()
            })),
            manages_profile,
            state_lock: Default::default(),
            file_drafts_lock: Default::default(),
            #[cfg(not(target_os = "android"))]
            preferences_frame_lock: Default::default(),
            staged: Default::default(),
            staged_seq: Default::default(),
            file_drafts_queue: Default::default(),
            mission_seen_write: Default::default(),
            gate: std::sync::Arc::new(std::sync::Mutex::new(WriteGate::new(restore))),
        };
        Ok(store)
    }
    #[cfg(any(not(target_os = "android"), test))]
    pub async fn load(&self) -> Result<Option<Vec<u8>>> {
        let files = self.files.clone();
        let state_lock = self.state_lock.clone();
        tokio::task::spawn_blocking(move || {
            let _guard = state_lock.lock().map_err(|_| "state store unavailable")?;
            files.load()
        })
        .await?
    }
    pub async fn load_draft_snapshot(&self) -> Result<Option<crate::workspace::Snapshot>> {
        let files = self.files.clone();
        let state_lock = self.state_lock.clone();
        tokio::task::spawn_blocking(move || {
            let _guard = state_lock.lock().map_err(|_| "state store unavailable")?;
            files.load_snapshot()
        })
        .await?
    }
    #[cfg(all(not(test), not(target_os = "android")))]
    pub(crate) async fn hydrate_draft_snapshot(
        &self,
        bytes: Vec<u8>,
    ) -> Result<crate::workspace::Snapshot> {
        let files = self.files.clone();
        let state_lock = self.state_lock.clone();
        tokio::task::spawn_blocking(move || {
            let _guard = state_lock.lock().map_err(|_| "state store unavailable")?;
            files.load_snapshot_from_bytes(&bytes)
        })
        .await?
    }
    #[cfg(not(target_os = "android"))]
    pub(crate) async fn load_or_import(
        &self,
        import: impl FnOnce() -> Option<Vec<u8>> + Send + 'static,
    ) -> Result<(Option<Vec<u8>>, bool)> {
        let files = self.files.clone();
        let state_lock = self.state_lock.clone();
        let gate = self.gate.clone();
        let generation = gate.lock().ok().and_then(|gate| gate.admit());
        tokio::task::spawn_blocking(move || {
            let _guard = state_lock.lock().map_err(|_| "state store unavailable")?;
            if let Some(bytes) = files.load()? {
                return Ok((Some(bytes), false));
            }
            let Some(generation) = generation else {
                return Ok((None, false));
            };
            if !matches!(
                fs::symlink_metadata(files.directory.join(TAURI_IMPORT_BLOCKED)),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound
            ) {
                return Ok((None, false));
            }
            let Some(bytes) = import() else {
                return Ok((None, false));
            };
            let published = files.save_file_with(
                "state.json",
                MAX_BYTES,
                &bytes,
                || true,
                |temporary, destination| {
                    let gate = gate.lock().map_err(|_| "state store unavailable")?;
                    if !gate.allows(generation) {
                        return Ok(false);
                    }
                    fs::rename(temporary, destination)?;
                    Ok(true)
                },
            );
            match published {
                Ok(false) => Ok((None, false)),
                // Keep the recovered data available in this launch even if the disk write failed.
                Ok(true) | Err(_) => Ok((Some(bytes), true)),
            }
        })
        .await?
    }
    pub async fn restore_enabled(&self) -> Result<bool> {
        let files = self
            .profile_controls()
            .unwrap_or_else(|| self.files.clone());
        let state_lock = self.state_lock.clone();
        let gate = self.gate.clone();
        tokio::task::spawn_blocking(move || {
            let _guard = state_lock.lock().map_err(|_| "state store unavailable")?;
            let result = files.restore_enabled();
            if let Ok(mut gate) = gate.lock() {
                gate.restore = match &result {
                    Ok(true) => RestoreMode::Enabled,
                    Ok(false) => RestoreMode::Disabled,
                    Err(_) => RestoreMode::Unknown,
                };
            }
            result
        })
        .await?
    }
    pub fn begin_startup_mutation(&self) {
        if let Ok(mut gate) = self.gate.lock() {
            gate.frozen = true;
            gate.generation = gate.generation.wrapping_add(1);
        }
        if let Ok(mut staged) = self.staged.lock() {
            *staged = None;
        }
        self.staged_seq
            .fetch_add(1, std::sync::atomic::Ordering::Release);
        self.cancel_file_drafts_save();
    }
    fn remove_startup_files(
        files: &Files,
        profile_control: Option<&Files>,
        state_lock: &std::sync::Mutex<()>,
        file_drafts_lock: &std::sync::Mutex<()>,
        staged: &std::sync::Mutex<Option<Vec<u8>>>,
        queue: &std::sync::Mutex<FileDraftQueue>,
        clear_registry: bool,
    ) -> ClearOutcome {
        let (state_ok, outlines_ok, transcripts_ok) = match state_lock.lock() {
            Ok(_guard) => {
                if let Ok(mut staged) = staged.lock() {
                    *staged = None;
                }
                // An explicit clear must not resurrect the old Tauri snapshot on the next launch.
                #[cfg(not(target_os = "android"))]
                let blocked = files.save_file(TAURI_IMPORT_BLOCKED, 0, b"").is_ok()
                    && profile_control.is_none_or(|profile| {
                        profile.save_file(TAURI_IMPORT_BLOCKED, 0, b"").is_ok()
                    });
                #[cfg(target_os = "android")]
                let blocked = true;
                let state_ok = blocked
                    && files.remove_file("state.json").is_ok()
                    && files.clear_blobs().is_ok();
                let state_ok = profile_control.is_none_or(|profile| {
                    profile.remove_file("state.json").is_ok() && profile.clear_blobs().is_ok()
                }) && state_ok;
                #[cfg(not(target_os = "android"))]
                let state_ok = if clear_registry {
                    windows::clear(
                        &profile_control.unwrap_or(files).directory,
                        files.keep_window.as_deref(),
                    )
                    .and_then(|()| {
                        if let Some(profile) = &files.restore_profile {
                            let policy = windows::policy(profile)?;
                            files.accept_policy(policy)?;
                        }
                        Ok(())
                    })
                    .is_ok()
                } else {
                    true
                } && state_ok;
                #[cfg(target_os = "android")]
                let _ = clear_registry;
                let outlines_ok = files.remove_file("outlines-v1.json").is_ok();
                let outlines_ok = profile_control
                    .is_none_or(|profile| profile.remove_file("outlines-v1.json").is_ok())
                    && outlines_ok;
                let transcripts_ok = files.remove_file(crate::chat::session_cache::FILE).is_ok();
                let transcripts_ok = profile_control.is_none_or(|profile| {
                    profile
                        .remove_file(crate::chat::session_cache::FILE)
                        .is_ok()
                }) && transcripts_ok;
                (state_ok, outlines_ok, transcripts_ok)
            }
            Err(_) => (false, false, false),
        };
        // Release state_lock before waiting for file_drafts_lock so startup-state
        // reads and writes are never blocked behind a slow file-draft sync.
        if let Ok(mut state) = queue.lock() {
            state.cancel_all();
        }
        let drafts_ok = match file_drafts_lock.lock() {
            Ok(_drafts) => {
                files.remove_file("workspace-file-drafts.json").is_ok()
                    && profile_control.is_none_or(|profile| {
                        profile.remove_file("workspace-file-drafts.json").is_ok()
                    })
            }
            Err(_) => false,
        };
        ClearOutcome {
            state_ok,
            outlines_ok,
            drafts_ok,
            transcripts_ok,
        }
    }
    pub async fn set_restore_enabled(&self, enabled: bool) -> Result<bool> {
        if !self.manages_startup_state() {
            return Err("window does not own the startup preference".into());
        }
        self.set_restore_enabled_with_sync(enabled, sync_directory)
            .await
    }
    async fn set_restore_enabled_with_sync(
        &self,
        enabled: bool,
        sync_dir: impl FnOnce(&Path) -> std::io::Result<()> + Send + 'static,
    ) -> Result<bool> {
        let files = self.files.clone();
        let profile_control = self.profile_controls();
        let state_lock = self.state_lock.clone();
        let file_drafts_lock = self.file_drafts_lock.clone();
        let staged = self.staged.clone();
        let queue = self.file_drafts_queue.clone();
        let gate = self.gate.clone();
        tokio::task::spawn_blocking(move || {
            let settings = profile_control.as_deref().unwrap_or(&files);
            let previous = if let Ok(mut gate) = gate.lock() {
                gate.frozen = true;
                gate.generation = gate.generation.wrapping_add(1);
                gate.restore
            } else {
                return Err("state store unavailable".into());
            };
            if let Ok(mut state) = queue.lock() {
                state.cancel_all();
            }
            let expected = if enabled {
                RestoreMode::Enabled
            } else {
                RestoreMode::Disabled
            };
            if enabled {
                // Only purge leftover files when transitioning from a confirmed Disabled state;
                // an unreadable/malformed preference must not erase user files on enable.
                if previous == RestoreMode::Disabled {
                    let cleaned = Self::remove_startup_files(
                        &files,
                        profile_control.as_deref(),
                        &state_lock,
                        &file_drafts_lock,
                        &staged,
                        &queue,
                        true,
                    );
                    if !cleaned.all_ok() {
                        if let Ok(mut gate) = gate.lock() {
                            gate.frozen = false;
                        }
                        return Err("startup state cleanup failed".into());
                    }
                }
                let saved = match state_lock.lock() {
                    Ok(_guard) => {
                        let stage = settings.save_restore_enabled_with_sync(true, sync_dir);
                        let actual = match settings.restore_enabled() {
                            Ok(true) => RestoreMode::Enabled,
                            Ok(false) => RestoreMode::Disabled,
                            Err(_) => RestoreMode::Unknown,
                        };
                        if let Ok(mut gate) = gate.lock() {
                            gate.restore = actual;
                            gate.generation = gate.generation.wrapping_add(1);
                            gate.frozen = false;
                        }
                        reconcile_restore_marker(stage, actual, expected)
                    }
                    Err(_) => {
                        if let Ok(mut gate) = gate.lock() {
                            gate.frozen = false;
                        }
                        Err("state store unavailable".into())
                    }
                };
                saved?;
                return Ok(true);
            }
            let saved = match state_lock.lock() {
                Ok(_guard) => {
                    let stage = settings.save_restore_enabled_with_sync(false, sync_dir);
                    let actual = match settings.restore_enabled() {
                        Ok(true) => RestoreMode::Enabled,
                        Ok(false) => RestoreMode::Disabled,
                        Err(_) => RestoreMode::Unknown,
                    };
                    if let Ok(mut gate) = gate.lock() {
                        gate.restore = actual;
                        gate.generation = gate.generation.wrapping_add(1);
                    }
                    reconcile_restore_marker(stage, actual, expected)
                }
                Err(_) => Err("state store unavailable".into()),
            };
            if let Err(err) = saved {
                if let Ok(mut gate) = gate.lock() {
                    gate.frozen = false;
                }
                return Err(err);
            }
            let cleaned = Self::remove_startup_files(
                &files,
                profile_control.as_deref(),
                &state_lock,
                &file_drafts_lock,
                &staged,
                &queue,
                true,
            );
            if let Ok(mut gate) = gate.lock() {
                gate.frozen = false;
            }
            Ok(cleaned.all_ok())
        })
        .await?
    }
    pub async fn clear_startup_state(&self) -> Result<ClearOutcome> {
        if !self.manages_startup_state() {
            return Err("window does not own the startup preference".into());
        }
        let files = self.files.clone();
        let profile_control = self.profile_controls();
        let state_lock = self.state_lock.clone();
        let file_drafts_lock = self.file_drafts_lock.clone();
        let staged = self.staged.clone();
        let queue = self.file_drafts_queue.clone();
        let gate = self.gate.clone();
        tokio::task::spawn_blocking(move || {
            if let Ok(mut gate) = gate.lock() {
                gate.frozen = true;
                gate.generation = gate.generation.wrapping_add(1);
            }
            if let Ok(mut state) = queue.lock() {
                state.cancel_all();
            }
            let outcome = Self::remove_startup_files(
                &files,
                profile_control.as_deref(),
                &state_lock,
                &file_drafts_lock,
                &staged,
                &queue,
                true,
            );
            if let Ok(mut gate) = gate.lock() {
                gate.frozen = false;
            }
            Ok(outcome)
        })
        .await?
    }
    pub async fn load_outlines(&self) -> Result<Option<Vec<u8>>> {
        self.load_startup_cache("outlines-v1.json", OUTLINE_BYTES)
            .await
    }

    pub(crate) async fn load_startup_cache(
        &self,
        name: &'static str,
        limit: usize,
    ) -> Result<Option<Vec<u8>>> {
        let files = self.files.clone();
        let state_lock = self.state_lock.clone();
        tokio::task::spawn_blocking(move || {
            let _guard = state_lock.lock().map_err(|_| "state store unavailable")?;
            files.load_file(name, limit)
        })
        .await?
    }
    #[cfg(test)]
    pub fn start_save_outlines(
        &self,
        bytes: Vec<u8>,
    ) -> impl std::future::Future<Output = Result<()>> + Send + 'static {
        let write = self.start_save_outlines_with(move || bytes);
        async move { write.await.map(|_| ()) }
    }
    // Returns false when the startup-state gate skips the write.
    pub fn start_save_outlines_with(
        &self,
        encode: impl FnOnce() -> Vec<u8> + Send + 'static,
    ) -> impl std::future::Future<Output = Result<bool>> + Send + 'static {
        self.start_save_startup_cache("outlines-v1.json", OUTLINE_BYTES, encode)
    }

    pub(crate) fn start_save_startup_cache(
        &self,
        name: &'static str,
        limit: usize,
        encode: impl FnOnce() -> Vec<u8> + Send + 'static,
    ) -> impl std::future::Future<Output = Result<bool>> + Send + 'static {
        // Capture generation synchronously at admission so a task polled after Clear cannot pass,
        // while keeping serialization off the UI thread.
        let generation = self.gate.lock().ok().and_then(|g| g.admit());
        let files = self.files.clone();
        let state_lock = self.state_lock.clone();
        let gate = self.gate.clone();
        async move {
            let Some(generation) = generation else {
                return Ok(false);
            };
            tokio::task::spawn_blocking(move || {
                if !gate
                    .lock()
                    .map_err(|_| "state store unavailable")?
                    .allows(generation)
                {
                    return Ok(false);
                }
                let bytes = encode();
                let _guard = state_lock.lock().map_err(|_| "state store unavailable")?;
                if !gate
                    .lock()
                    .map_err(|_| "state store unavailable")?
                    .allows(generation)
                {
                    return Ok(false);
                }
                files.save_file(name, limit, &bytes).map(|()| true)
            })
            .await?
        }
    }
    #[cfg(test)]
    pub async fn save_outlines(&self, bytes: Vec<u8>) -> Result<()> {
        self.start_save_outlines(bytes).await
    }
    #[cfg(test)]
    pub fn start_save(
        &self,
        bytes: Vec<u8>,
    ) -> impl std::future::Future<Output = Result<()>> + Send + 'static {
        self.start_save_inner(bytes, None)
    }
    pub fn start_save_draft_snapshot(
        &self,
        bytes: Vec<u8>,
        payloads: draft_blobs::Payloads,
    ) -> impl std::future::Future<Output = Result<()>> + Send + 'static {
        self.start_save_inner(bytes, Some(payloads))
    }
    fn start_save_inner(
        &self,
        bytes: Vec<u8>,
        payloads: Option<draft_blobs::Payloads>,
    ) -> impl std::future::Future<Output = Result<()>> + Send + 'static {
        // Capture generation and staged sequence synchronously at admission so a task polled
        // after Clear or a newer draft/state edit cannot overwrite newer state.
        let generation = self.gate.lock().ok().and_then(|g| g.admit());
        let seq = self.staged_seq.load(std::sync::atomic::Ordering::Acquire);
        let files = self.files.clone();
        let state_lock = self.state_lock.clone();
        let staged = self.staged.clone();
        let staged_seq = self.staged_seq.clone();
        let gate = self.gate.clone();
        async move {
            let Some(generation) = generation else {
                return Ok(());
            };
            tokio::task::spawn_blocking(move || {
                let _guard = state_lock.lock().map_err(|_| "state store unavailable")?;
                if !gate
                    .lock()
                    .map_err(|_| "state store unavailable")?
                    .allows(generation)
                {
                    return Ok(());
                }
                if staged_seq.load(std::sync::atomic::Ordering::Acquire) != seq {
                    return Ok(());
                }
                if staged
                    .lock()
                    .map_err(|_| "state store unavailable")?
                    .as_ref()
                    .is_some_and(|latest| *latest != bytes)
                {
                    return Ok(());
                }
                match payloads {
                    Some(payloads) => files.save_snapshot(&bytes, &payloads),
                    None => files.save(&bytes),
                }
            })
            .await?
        }
    }
    #[cfg(test)]
    pub async fn save(&self, bytes: Vec<u8>) -> Result<()> {
        self.start_save(bytes).await
    }
    pub fn stage_pending(&self) {
        self.staged_seq
            .fetch_add(1, std::sync::atomic::Ordering::Release);
        if let Ok(mut staged) = self.staged.lock() {
            *staged = None;
        }
    }
    pub fn stage(&self, bytes: &[u8], _: &[(String, String)]) {
        if let Ok(mut staged) = self.staged.lock() {
            if bytes.is_empty() {
                if staged.take().is_some() {
                    self.staged_seq
                        .fetch_add(1, std::sync::atomic::Ordering::Release);
                }
            } else if self.gate.lock().is_ok_and(|g| g.admit().is_some())
                && staged.as_deref() != Some(bytes)
            {
                *staged = Some(bytes.to_vec());
                self.staged_seq
                    .fetch_add(1, std::sync::atomic::Ordering::Release);
            }
        }
    }
    #[cfg(test)]
    pub fn save_exit(&self, bytes: Vec<u8>) -> Result<()> {
        self.save_exit_inner(bytes, None)
    }
    pub fn save_draft_snapshot_exit(
        &self,
        bytes: Vec<u8>,
        payloads: draft_blobs::Payloads,
    ) -> Result<()> {
        self.save_exit_inner(bytes, Some(payloads))
    }
    fn save_exit_inner(
        &self,
        bytes: Vec<u8>,
        payloads: Option<draft_blobs::Payloads>,
    ) -> Result<()> {
        if self.gate.lock().ok().and_then(|g| g.admit()).is_none() {
            return Ok(());
        }
        self.stage(&bytes, &[]);
        crate::platform::block_on(async {
            tokio::time::timeout(
                std::time::Duration::from_secs(5),
                self.start_save_inner(bytes, payloads),
            )
            .await?
        })
    }
}

fn memory_seen(files: &Files) -> Result<std::collections::BTreeMap<String, i64>> {
    let marks: std::collections::BTreeMap<String, i64> = files
        .load_file("memory-seen.json", 320 * 1024)?
        .as_deref()
        .map(serde_json::from_slice)
        .transpose()?
        .unwrap_or_default();
    if marks.len() > 256 || marks.keys().any(|k| k.len() > 1024) {
        return Err("Invalid memory consultation state".into());
    }
    Ok(marks)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    struct TestDir(PathBuf);

    impl TestDir {
        fn new() -> Self {
            let parent = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../target/rune-native-storage-tests");
            fs::create_dir_all(&parent).unwrap();
            let dir = parent.join(format!(
                "trial-native-storage-{}",
                codenomad_client::http::client_id().unwrap()
            ));
            fs::create_dir(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn preferences_frame_does_not_block_on_state_lock() {
        let dir = TestDir::new();
        let store = crate::platform::block_on(Store::open(dir.0.join("rune"))).unwrap();
        let _state_guard = store.state_lock.lock().unwrap();
        let pref_store = store.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let saved = pref_store.save_preferences_frame(br#"{"x":10}"#).is_ok();
            let loaded = pref_store.preferences_frame();
            let _ = tx.send((saved, loaded));
        });
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)),
            Ok((true, Some(br#"{"x":10}"#.to_vec())))
        );
    }

    #[test]
    fn dir_sync_failure_after_marker_rename_reconciles_state_and_cleanup() {
        let dir = TestDir::new();
        let rune_dir = dir.0.join("rune");
        crate::platform::block_on(async {
            let store = Store::open(rune_dir.clone()).await.unwrap();
            store.stage(b"workspace", &[]);
            store.save(b"workspace".to_vec()).await.unwrap();
            store.save_outlines(b"outlines".to_vec()).await.unwrap();
            store.save_file_drafts(b"drafts").unwrap();

            let disabled = store
                .set_restore_enabled_with_sync(false, |_| {
                    Err(std::io::Error::other("simulated dir sync failure"))
                })
                .await
                .unwrap();
            assert!(disabled);
            {
                let gate = store.gate.lock().unwrap();
                assert!(gate.restore == RestoreMode::Disabled);
                assert!(!gate.frozen);
            }
            assert!(!store.restore_enabled().await.unwrap());
            assert_eq!(store.load().await.unwrap(), None);
            assert_eq!(store.load_outlines().await.unwrap(), None);
            assert_eq!(store.load_file_drafts().await.unwrap(), None);
            store.stage(b"blocked", &[]);
            store.save(b"blocked".to_vec()).await.unwrap();
            assert_eq!(store.load().await.unwrap(), None);

            let enabled = store
                .set_restore_enabled_with_sync(true, |_| {
                    Err(std::io::Error::other("simulated dir sync failure"))
                })
                .await
                .unwrap();
            assert!(enabled);
            {
                let gate = store.gate.lock().unwrap();
                assert!(gate.restore == RestoreMode::Enabled);
                assert!(!gate.frozen);
            }
            assert!(store.restore_enabled().await.unwrap());
            store.stage(b"live", &[]);
            store.save(b"live".to_vec()).await.unwrap();
            assert_eq!(store.load().await.unwrap().as_deref(), Some(&b"live"[..]));
        });
        assert!(
            fs::read_dir(&rune_dir)
                .unwrap()
                .filter_map(|e| e.ok())
                .all(|e| !e.file_name().to_string_lossy().ends_with(".tmp"))
        );
    }

    #[test]
    fn pre_rename_marker_failure_returns_error_without_removing_startup_files() {
        let dir = TestDir::new();
        let rune_dir = dir.0.join("rune");
        crate::platform::block_on(async {
            let store = Store::open(rune_dir.clone()).await.unwrap();
            store.stage(b"preserved", &[]);
            store.save(b"preserved".to_vec()).await.unwrap();
            fs::create_dir(rune_dir.join("restore-enabled.json")).unwrap();

            assert!(
                store
                    .set_restore_enabled_with_sync(false, |_| Ok(()))
                    .await
                    .is_err()
            );
            {
                let gate = store.gate.lock().unwrap();
                assert!(gate.restore == RestoreMode::Unknown);
                assert!(!gate.frozen);
            }
            assert_eq!(
                store.load().await.unwrap().as_deref(),
                Some(&b"preserved"[..])
            );
        });
    }
}
