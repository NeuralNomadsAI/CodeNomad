//! Desktop profile-scoped second-launch coordination for `focusExistingWindowOnSecondLaunch`
//! and same-profile second-window attachment.
//!
//! New launches (without `--new-window`) ask the current owner for their scope whether to focus
//! its window (`FOCUS <pid>`), attach to its live local server (`ATTACH ...`), or open
//! independently (`OPEN`). Desktop-managed launches (`BootPlan::Desktop`) reserve coordinator
//! ownership strictly to the process holding `DesktopLease`; non-desktop scopes run a takeover
//! coordinator after `on_ready` so a surviving window can take over focus handling.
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
use codenomad_host_process::{AttachState, AttachTarget, SecondLaunch};
#[cfg(not(mobile))]
use scope::{current_scope_id, separate_window};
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
fn pending_attach_slot() -> &'static Mutex<Option<AttachTarget>> {
    static PENDING: OnceLock<Mutex<Option<AttachTarget>>> = OnceLock::new();
    PENDING.get_or_init(|| Mutex::new(None))
}

#[cfg(not(mobile))]
fn owner_attach_slot() -> &'static Arc<Mutex<AttachState>> {
    static OWNER: OnceLock<Arc<Mutex<AttachState>>> = OnceLock::new();
    OWNER.get_or_init(|| Arc::new(Mutex::new(AttachState::Inactive)))
}

#[cfg(not(mobile))]
fn owner_focus_slot() -> &'static Arc<AtomicBool> {
    static FOCUS: OnceLock<Arc<AtomicBool>> = OnceLock::new();
    FOCUS.get_or_init(|| Arc::new(AtomicBool::new(false)))
}

#[cfg(not(mobile))]
fn desktop_managed_slot() -> &'static AtomicBool {
    static DESKTOP_MANAGED: OnceLock<AtomicBool> = OnceLock::new();
    DESKTOP_MANAGED.get_or_init(|| AtomicBool::new(false))
}

/// Marks this process as governed by `BootPlan::Desktop`. Desktop-managed windows only hold a
/// `LaunchCoordinator` while owning `DesktopLease` (`claim_desktop_owner`); failed boots,
/// attached secondary windows, and windows that later disconnect never take over the profile
/// coordinator.
#[cfg(not(mobile))]
#[allow(dead_code)]
pub(crate) fn mark_desktop_managed() {
    desktop_managed_slot().store(true, Ordering::Release);
}

#[cfg(not(mobile))]
fn window_handle_slot() -> &'static Mutex<Option<rune::WindowHandle>> {
    static WINDOW: OnceLock<Mutex<Option<rune::WindowHandle>>> = OnceLock::new();
    WINDOW.get_or_init(|| Mutex::new(None))
}

#[cfg(not(mobile))]
fn owner_coordinator_slot() -> &'static Mutex<Option<codenomad_host_process::LaunchCoordinator>> {
    static COORD: OnceLock<Mutex<Option<codenomad_host_process::LaunchCoordinator>>> =
        OnceLock::new();
    COORD.get_or_init(|| Mutex::new(None))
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

/// Immediately claims the scope coordinator as `Booting` when this process acquires `DesktopLease`,
/// preventing concurrent second launches from stealing coordinator ownership with `Inactive`.
#[cfg(not(mobile))]
#[allow(dead_code)]
pub(crate) fn claim_desktop_owner(
    scope_id: Option<&str>,
    on_renew: impl Fn() -> Option<AttachState> + Send + 'static,
) {
    set_owner_attach(AttachState::Booting);
    if cfg!(any(test, feature = "test-support")) {
        return;
    }
    let Some(scope_id) = scope_id else {
        return;
    };
    if let Ok(mut slot) = owner_coordinator_slot().lock()
        && slot.is_none()
    {
        *slot = codenomad_host_process::LaunchCoordinator::start_activating(
            scope_id,
            Arc::clone(owner_focus_slot()),
            Arc::clone(owner_attach_slot()),
            focus_registered_window,
            on_renew,
        );
    }
}

#[cfg(not(mobile))]
#[allow(dead_code)]
pub(crate) fn release_desktop_owner() {
    set_owner_attach(AttachState::Inactive);
    if let Ok(mut slot) = owner_coordinator_slot().lock() {
        *slot = None;
    }
}

#[cfg(not(mobile))]
#[allow(dead_code)]
pub(crate) fn set_owner_attach(state: AttachState) {
    if let Ok(mut slot) = owner_attach_slot().lock() {
        *slot = state;
    }
}

/// Atomically switches the owner's advertised attach state to `Inactive` and returns the
/// previous state so shutdown can re-check for late attached windows without a TOCTOU window.
#[cfg(not(mobile))]
#[allow(dead_code)]
pub(crate) fn take_owner_attach_for_retire() -> AttachState {
    owner_attach_slot()
        .lock()
        .map(|mut slot| std::mem::replace(&mut *slot, AttachState::Inactive))
        .unwrap_or(AttachState::Inactive)
}

#[cfg(not(mobile))]
#[allow(dead_code)]
pub(crate) fn take_pending_attach() -> Option<AttachTarget> {
    pending_attach_slot().lock().ok()?.take()
}

#[cfg(not(mobile))]
#[allow(dead_code)]
pub(crate) fn current_attach_scope() -> Option<String> {
    if cfg!(any(test, feature = "test-support")) {
        return None;
    }
    current_scope_id(true)
}

#[cfg(any(not(mobile), test))]
fn is_attached_secondary_window(s: &State) -> bool {
    s.screen
        .launcher()
        .is_some_and(|l| l.local_connection() && !l.has_owned_server())
}

#[cfg(any(not(mobile), test))]
pub(crate) fn should_focus_existing(s: &State, local_window: bool, focus: bool) -> bool {
    !is_attached_secondary_window(s) && local_window && focus
}

/// Checks whether a running instance for this scope wants to take focus or hand off its local
/// server endpoint for a new window. Returns `false` only when an existing window accepted focus.
pub(crate) fn enter() -> bool {
    #[cfg(not(mobile))]
    {
        if cfg!(any(test, feature = "test-support"))
            || crate::platform::automation::has_valid_relaunch_handoff()
        {
            return true;
        }
        if let Some(scope_id) = current_scope_id(false) {
            return match codenomad_host_process::LaunchCoordinator::try_enter(&scope_id, true) {
                SecondLaunch::FocusedExisting => false,
                SecondLaunch::Attach(target) => {
                    if let Ok(mut slot) = pending_attach_slot().lock() {
                        *slot = Some(target);
                    }
                    true
                }
                SecondLaunch::Proceed => true,
            };
        }
        if std::env::args().skip(1).any(|arg| separate_window(&arg))
            && let Some(scope_id) = current_scope_id(true)
            && let SecondLaunch::Attach(target) =
                codenomad_host_process::LaunchCoordinator::try_enter(&scope_id, false)
        {
            if let Ok(mut slot) = pending_attach_slot().lock() {
                *slot = Some(target);
            }
        }
        true
    }
    #[cfg(mobile)]
    {
        true
    }
}

#[cfg(any(not(mobile), test))]
fn eligible_for_takeover_coordinator(s: &State, desktop_managed: bool) -> bool {
    if desktop_managed || is_attached_secondary_window(s) {
        return false;
    }
    !s.screen.launcher().is_some_and(|l| l.booting())
}

#[cfg(not(mobile))]
fn ensure_takeover_coordinator(s: &mut State) {
    if cfg!(any(test, feature = "test-support"))
        || s.launch.coordinator.is_some()
        || s.launch.takeover_attempted
    {
        return;
    }
    if owner_coordinator_slot()
        .lock()
        .is_ok_and(|slot| slot.is_some())
    {
        return;
    }
    // Never register in desktop-managed scopes (reserved strictly to the DesktopLease owner via
    // `claim_desktop_owner`), while booting, or on an attached secondary window.
    let desktop_managed = desktop_managed_slot().load(Ordering::Acquire);
    if !eligible_for_takeover_coordinator(s, desktop_managed) {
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
        Arc::clone(owner_attach_slot()),
        focus_registered_window,
        || None,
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
        // Keep the desktop owner coordinator alive until `boot::finish()` stops the owned server
        // (after any attached secondary windows close).
        s.launch.coordinator = None;
    }
    #[cfg(mobile)]
    {
        let _ = &s.launch;
    }
}
