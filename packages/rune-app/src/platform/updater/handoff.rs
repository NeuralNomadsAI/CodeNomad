//! Post-shutdown update handoff, main-window wake coordination, and staged cleanup.

use std::sync::{
    Mutex, OnceLock,
    atomic::{AtomicBool, Ordering},
};

use super::check::InstallReservation;
#[cfg(target_os = "windows")]
use super::default_staging_root;
use super::{PreparedInstall, UpdateLease, execute_prepared_install};

pub(super) struct PendingInstall {
    pub(super) prepared: PreparedInstall,
    pub(super) _lease: UpdateLease,
    pub(super) _reservation: InstallReservation,
}

static MAIN_WAKER: OnceLock<Mutex<Option<rune::Waker>>> = OnceLock::new();
static PENDING_INSTALL: OnceLock<Mutex<Option<PendingInstall>>> = OnceLock::new();
pub(super) static SHUTDOWN_REQUESTED: AtomicBool = AtomicBool::new(false);

fn main_waker_slot() -> &'static Mutex<Option<rune::Waker>> {
    MAIN_WAKER.get_or_init(|| Mutex::new(None))
}

pub(super) fn pending_install_slot() -> &'static Mutex<Option<PendingInstall>> {
    PENDING_INSTALL.get_or_init(|| Mutex::new(None))
}

/// Registers the main window's waker so an install triggered from the Preferences window
/// can wake the main event loop for a graceful shutdown.
pub(crate) fn register_main_waker(wake: rune::Waker) {
    if let Ok(mut slot) = main_waker_slot().lock() {
        *slot = Some(wake);
    }
    #[cfg(target_os = "windows")]
    if !cfg!(test) && !rune_theme_codenomad::shell::is_headless() {
        static CLEANUP: std::sync::Once = std::sync::Once::new();
        CLEANUP.call_once(|| {
            let _ = std::thread::Builder::new().spawn(cleanup_stale_stages);
        });
    }
}

#[cfg(target_os = "windows")]
fn cleanup_stale_stages() {
    codenomad_desktop_updater::cleanup_stale_stages(&default_staging_root());
}

#[cfg(not(mobile))]
pub(super) fn wake_main_window() {
    if let Ok(slot) = main_waker_slot().lock()
        && let Some(wake) = slot.as_ref()
    {
        wake();
    }
}

#[cfg(not(mobile))]
pub(crate) fn request_shutdown() {
    if has_pending_install() {
        SHUTDOWN_REQUESTED.store(true, Ordering::Release);
        wake_main_window();
    }
}

/// Consumes a pending graceful shutdown request armed by [`super::install_and_restart_async`].
pub(crate) fn take_shutdown_request() -> bool {
    SHUTDOWN_REQUESTED.swap(false, Ordering::AcqRel)
}

/// Reports whether a verified, prepared update is waiting to execute on exit.
pub(crate) fn has_pending_install() -> bool {
    pending_install_slot()
        .lock()
        .is_ok_and(|slot| slot.is_some())
}

/// Cancels a pending update install (for example when the user aborts closing Preferences),
/// cleaning up all staged files and releasing the update lease.
#[cfg(not(mobile))]
pub(crate) fn cancel_pending_install() {
    SHUTDOWN_REQUESTED.store(false, Ordering::Release);
    let pending = pending_install_slot()
        .lock()
        .ok()
        .and_then(|mut slot| slot.take());
    if let Some(pending) = pending {
        let stage_dir = pending.prepared.stage_directory().to_path_buf();
        drop(pending);
        let _ = std::fs::remove_dir_all(stage_dir);
        wake_main_window();
    }
}

/// Executes any armed post-shutdown update handoff after windows, file drafts, and the
/// owned embedded `codenomad-rs` backend have closed cleanly (never touching OpenCode).
pub(crate) fn finish_pending_install() {
    SHUTDOWN_REQUESTED.store(false, Ordering::Release);
    let Some(pending) = pending_install_slot()
        .lock()
        .ok()
        .and_then(|mut slot| slot.take())
    else {
        return;
    };
    let stage_dir = pending.prepared.stage_directory().to_path_buf();
    let PendingInstall {
        prepared,
        _lease,
        _reservation,
    } = pending;
    #[cfg(not(mobile))]
    if let Ok(profile) = super::super::data_profiles::active()
        && let Some(data_dir) = profile.config_file.parent()
    {
        let _ = super::super::host::runtime::request_graceful_shutdown(
            data_dir,
            std::time::Duration::from_secs(5),
        );
    }
    if let Err(err) = execute_prepared_install(prepared) {
        let _ = std::fs::remove_dir_all(stage_dir);
        eprintln!("[rune-updater] {err}");
    }
    drop(_lease);
}
