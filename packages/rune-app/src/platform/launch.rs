//! Desktop profile-scoped second-launch coordination for `focusExistingWindowOnSecondLaunch`.
//!
//! New launches (without `--new-window`) ask the current owner for their scope whether to focus
//! its window, else open their own. Each window runs a takeover coordinator once boot settles so
//! a surviving window can take over focus handling.
mod scope;
#[cfg(not(mobile))]
mod spawn;
#[cfg(test)]
mod tests;

pub(crate) use scope::is_qualification_arg;
#[cfg(not(mobile))]
pub(super) use spawn::spawn_window;

use crate::State;
#[cfg(not(mobile))]
use scope::current_scope_id;
#[cfg(not(mobile))]
use std::sync::{
    Arc, Mutex, OnceLock,
    atomic::{AtomicBool, Ordering},
};

#[cfg(not(mobile))]
pub(super) const STARTUP_ACTIVATION: [(&str, &str); 2] = [
    ("XDG_ACTIVATION_TOKEN", "RUNE_RESTORE_XDG_ACTIVATION_TOKEN"),
    ("DESKTOP_STARTUP_ID", "RUNE_RESTORE_DESKTOP_STARTUP_ID"),
];

#[derive(Default)]
pub(crate) struct Host {
    #[cfg(not(mobile))]
    coordinator: Option<codenomad_host_process::LaunchCoordinator>,
    #[cfg(not(mobile))]
    takeover_attempted: bool,
}

#[cfg(not(mobile))]
fn owner_focus_slot() -> &'static Arc<AtomicBool> {
    static FOCUS: OnceLock<Arc<AtomicBool>> = OnceLock::new();
    FOCUS.get_or_init(|| Arc::new(AtomicBool::new(false)))
}

#[cfg(not(mobile))]
fn window_handle_slot() -> &'static Mutex<Option<rune::WindowHandle>> {
    static WINDOW: OnceLock<Mutex<Option<rune::WindowHandle>>> = OnceLock::new();
    WINDOW.get_or_init(|| Mutex::new(None))
}

#[cfg(not(mobile))]
fn focus_registered_window(activation: Option<String>) {
    let window = window_handle_slot()
        .lock()
        .ok()
        .and_then(|guard| guard.clone());
    if let Some(window) = window {
        if let Some(token) = activation {
            window.activate(token);
        } else {
            window.open();
            window.focus();
        }
    }
}

/// Returns `false` only when a running window for this scope accepted focus.
pub(crate) fn enter() -> bool {
    #[cfg(not(mobile))]
    {
        if cfg!(any(test, feature = "test-support"))
            || crate::platform::automation::has_valid_relaunch_handoff()
        {
            return true;
        }
        !current_scope_id(false).is_some_and(|scope_id| {
            codenomad_host_process::LaunchCoordinator::try_focus_existing(&scope_id)
        })
    }
    #[cfg(mobile)]
    {
        true
    }
}

#[cfg(not(mobile))]
fn ensure_takeover_coordinator(s: &mut State) {
    if cfg!(any(test, feature = "test-support"))
        || s.launch.coordinator.is_some()
        || s.launch.takeover_attempted
    {
        return;
    }
    if s.screen.launcher().is_some_and(|l| l.booting()) {
        return;
    }
    if window_handle_slot().lock().is_ok_and(|slot| slot.is_none()) {
        return;
    }
    s.launch.takeover_attempted = true;
    let Some(scope_id) = current_scope_id(true) else {
        return;
    };
    s.launch.coordinator = codenomad_host_process::LaunchCoordinator::start_activating(
        &scope_id,
        Arc::clone(owner_focus_slot()),
        focus_registered_window,
    );
}

/// Registers this live window for focus delivery and starts a takeover coordinator once boot settles.
#[cfg(not(mobile))]
pub(crate) fn attach(s: &mut State, window: rune::WindowHandle, focus_existing: bool) {
    if cfg!(any(test, feature = "test-support")) {
        return;
    }
    if let Ok(mut slot) = window_handle_slot().lock() {
        *slot = Some(window);
    }
    owner_focus_slot().store(focus_existing, Ordering::Release);
    ensure_takeover_coordinator(s);
}

pub(crate) fn sync(s: &mut State, focus_existing: bool) {
    #[cfg(not(mobile))]
    {
        owner_focus_slot().store(focus_existing, Ordering::Release);
        ensure_takeover_coordinator(s);
    }
    #[cfg(mobile)]
    {
        let _ = (&s.launch, focus_existing);
    }
}

pub(crate) fn release(s: &mut State) {
    #[cfg(not(mobile))]
    {
        owner_focus_slot().store(false, Ordering::Release);
        if let Ok(mut slot) = window_handle_slot().lock() {
            *slot = None;
        }
        s.launch.coordinator = None;
    }
    #[cfg(mobile)]
    {
        let _ = &s.launch;
    }
}
