use super::{Files, Result, plain};
#[cfg(unix)]
use std::fs::File;
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::{
        LazyLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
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

#[cfg(mobile)]
fn current_generation() -> u64 {
    STARTUP_GEN.load(Ordering::SeqCst)
}

fn begin_startup() -> u64 {
    STARTUP_GEN.fetch_add(1, Ordering::SeqCst) + 1
}

#[cfg(test)]
fn reset_test_dir(dir: Option<PathBuf>) {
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
    #[cfg(all(mobile, not(test)))]
    {
        crate::platform::paired_device::mobile_app_data_dir()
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

async fn persist(admitted_gen: u64) -> Result<()> {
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

async fn peek_startup(generation: u64) -> bool {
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

fn acknowledge_startup(generation: u64) {
    crate::platform::spawn(async move {
        let mut state = GATE.lock().await;
        if state.checked_gen == generation {
            state.startup_warning_pending = false;
        }
    });
}

fn clear() {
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

#[cfg(mobile)]
pub(crate) fn android_startup_generation() -> u64 {
    current_generation()
}

pub(crate) fn begin_android_startup_check() -> u64 {
    begin_startup()
}

pub(crate) async fn persist_unconfirmed_preference_writes(admitted_gen: u64) -> Result<()> {
    persist(admitted_gen).await
}

pub(crate) async fn peek_unconfirmed_preference_writes_async(generation: u64) -> bool {
    peek_startup(generation).await
}

pub(crate) fn acknowledge_startup_unconfirmed_warning(generation: u64) {
    acknowledge_startup(generation);
}

pub(crate) fn clear_unconfirmed_preference_writes() {
    clear();
}

#[cfg(test)]
pub(crate) fn reset_android_unconfirmed_dir_for_test(dir: Option<PathBuf>) {
    reset_test_dir(dir);
}
