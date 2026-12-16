//! Native launch and lifecycle wiring for the profile's restore registry.
use super::storage::windows::{
    RestorePolicy, Start, Window, policy, policy_stamp, profile_quitting, quit_signal,
    wait_for_ready,
};
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    sync::{Mutex, mpsc},
    time::Duration,
};

struct Current {
    window: Window,
    activation: Option<[Option<OsString>; 2]>,
    ready: bool,
    suppress_initial_focus: bool,
    quit_profile: bool,
    quit_watch: Option<mpsc::Sender<()>>,
    #[cfg(any(windows, target_os = "linux"))]
    quit_guard: Option<std::fs::File>,
}

static CURRENT: Mutex<Option<Current>> = Mutex::new(None);
#[cfg(target_os = "linux")]
const ACTIVATION_HANDOFF: &str = "--rune-restore-activation-handoff";
#[cfg(target_os = "linux")]
fn startup_activation(args: &[String], window: &Window) -> Option<[Option<OsString>; 2]> {
    use super::launch::STARTUP_ACTIVATION;
    use std::{os::unix::process::CommandExt, process::Command};

    if window.active_on_start || window.children.is_empty() {
        return None;
    }
    if args.iter().any(|arg| arg == ACTIVATION_HANDOFF) {
        return Some(STARTUP_ACTIVATION.map(|(_, handoff)| std::env::var_os(handoff)));
    }
    let exe = std::env::current_exe().ok()?;
    let mut command = Command::new(exe);
    let mut staged = false;
    for (key, handoff) in STARTUP_ACTIVATION {
        command.env_remove(key).env_remove(handoff);
        if let Some(token) = std::env::var_os(key) {
            command.env(handoff, token);
            staged = true;
        }
    }
    if staged {
        // Rune passes a startup token even to an inactive window. Restart this
        // process before opening a surface so only the saved active child gets it.
        let error = command.args(args).arg(ACTIVATION_HANDOFF).exec();
        eprintln!("[startup] could not stage the restore activation token: {error}");
    }
    None
}

pub(crate) fn enter() -> bool {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if super::Desktop::CURRENT.is_none()
        || cfg!(any(test, feature = "test-support"))
        || rune_theme_codenomad::shell::is_headless()
        || args
            .iter()
            .any(|arg| super::launch::is_qualification_arg(arg))
        || super::setting("RUNE_HOST_ROOT").is_some()
        || ["RUNE_BACKEND", "RUNE_WORKSPACE", "RUNE_SESSION"]
            .iter()
            .all(|key| super::setting(key).is_some())
    {
        return true;
    }
    let Some(start) = Start::from_args(&args) else {
        eprintln!("[startup] invalid window restore argument");
        return false;
    };
    let restoring_child = matches!(start, Start::Restore { .. });
    let profile = super::storage::configured_directory().or_else(|| {
        if let Some(base) = super::setting("RUNE_BACKEND") {
            super::storage::standalone_directory(&base)
        } else {
            super::host::profile_state_directory()
        }
    });
    let Some(profile) = profile else {
        return !restoring_child;
    };
    let window = match Window::open(profile, start) {
        Ok(Some(window)) => window,
        Ok(None) => return false,
        Err(error) => {
            eprintln!("[startup] window registry unavailable: {error}");
            return !restoring_child;
        }
    };
    #[cfg(target_os = "linux")]
    let activation = startup_activation(&args, &window);
    #[cfg(not(target_os = "linux"))]
    let activation = None;
    let suppress_initial_focus =
        cfg!(windows) && !window.active_on_start && !window.children.is_empty();
    if let Ok(mut current) = CURRENT.lock() {
        *current = Some(Current {
            window,
            activation,
            ready: false,
            suppress_initial_focus,
            quit_profile: false,
            quit_watch: None,
            #[cfg(any(windows, target_os = "linux"))]
            quit_guard: None,
        });
    }
    true
}

pub(super) fn watch(
    quit: impl FnOnce() + Send + 'static,
    changed: impl Fn(RestorePolicy) + Send + 'static,
) {
    let Ok(mut current) = CURRENT.lock() else {
        return;
    };
    let Some(current) = current.as_mut() else {
        return;
    };
    let Ok(signal) = quit_signal(&current.window.profile) else {
        return;
    };
    let profile = current.window.profile.clone();
    let mut stamp = None;
    let (stop, watch) = mpsc::channel();
    if std::thread::Builder::new()
        .name("rune-profile-quit".into())
        .spawn(move || {
            while watch.recv_timeout(Duration::from_millis(300))
                == Err(mpsc::RecvTimeoutError::Timeout)
            {
                match profile_quitting(&signal) {
                    Ok(false) => {}
                    Ok(true) => {
                        quit();
                        break;
                    }
                    Err(_) => break,
                }
                let sampled = policy_stamp(&profile);
                if stamp.as_ref() != Some(&sampled)
                    && let Ok(policy) = policy(&profile)
                {
                    stamp = Some(sampled);
                    changed(policy);
                }
            }
        })
        .is_ok()
    {
        current.quit_watch = Some(stop);
    }
}

pub(super) fn open_inactive() -> bool {
    CURRENT.lock().is_ok_and(|current| {
        current.as_ref().is_some_and(|current| {
            !current.window.active_on_start && !current.suppress_initial_focus
        })
    })
}

pub(super) fn ready(handle: &rune::WindowHandle) {
    let Ok(mut current) = CURRENT.lock() else {
        return;
    };
    let Some(current) = current.as_mut() else {
        return;
    };
    if std::mem::replace(&mut current.ready, true) {
        return;
    }
    if let Err(error) = current.window.mark_ready() {
        eprintln!("[startup] could not acknowledge the restored window: {error}");
    }
    if current.window.restore_child && current.window.active_on_start {
        handle.focus();
    }
    if current.window.children.is_empty() {
        return;
    }
    let mut launch = current
        .window
        .children
        .iter()
        .map(|id| (id.clone(), current.window.child_arg(id)))
        .collect::<Vec<_>>();
    let active = if current.window.active_on_start {
        None
    } else {
        launch.pop()
    };
    let profile = current.window.profile.clone();
    let handle = handle.clone();
    let activation = current.activation.take();
    std::thread::spawn(move || {
        let waiting = launch
            .into_iter()
            .filter_map(
                |(id, arg)| match super::launch::spawn_window(&arg, false, None) {
                    Ok(()) => Some(id),
                    Err(error) => {
                        eprintln!("[startup] could not restore window: {error}");
                        None
                    }
                },
            )
            .collect::<Vec<_>>();
        wait_for_ready(&profile, &waiting);
        if let Some((_, arg)) = active {
            if let Err(error) = super::launch::spawn_window(&arg, true, activation.as_ref()) {
                eprintln!("[startup] could not restore the active window: {error}");
                handle.focus();
            }
        } else {
            handle.focus();
        }
    });
}

pub(super) fn focus_changed(focused: bool) {
    if let Ok(mut current) = CURRENT.lock()
        && let Some(current) = current.as_mut()
    {
        if !focused {
            current.suppress_initial_focus = false;
        } else if !rune_theme_codenomad::shell::application_quitting()
            && !current.suppress_initial_focus
            && let Err(error) = current.window.focused()
        {
            eprintln!("[startup] could not save the active window: {error}");
        }
    }
}

pub(crate) fn profile_directory() -> Option<PathBuf> {
    Some(CURRENT.lock().ok()?.as_ref()?.window.profile.clone())
}

#[cfg(any(windows, target_os = "linux"))]
pub(crate) fn guard_preferences() -> crate::history::Result<Option<std::fs::File>> {
    profile_directory()
        .map(|profile| super::storage::windows::preferences_exit_guard(&profile, false))
        .transpose()
}

#[cfg(any(windows, target_os = "linux"))]
pub(crate) fn guard_profile_quit() -> bool {
    let Ok(mut current) = CURRENT.lock() else {
        return false;
    };
    let Some(current) = current.as_mut() else {
        return true;
    };
    if current.quit_guard.is_some() {
        return true;
    }
    let Ok(guard) = super::storage::windows::preferences_exit_guard(&current.window.profile, true)
    else {
        return false;
    };
    current.quit_guard = Some(guard);
    true
}

pub(crate) fn window_storage(directory: &Path) -> Option<(PathBuf, PathBuf, bool, bool)> {
    let current = CURRENT.lock().ok()?;
    let window = &current.as_ref()?.window;
    let path = if window.is_main() {
        directory.to_owned()
    } else {
        directory.join(window.storage.file_name()?)
    };
    Some((
        path,
        window.profile.clone(),
        window.leads_profile,
        window.is_main(),
    ))
}

pub(super) fn frame_path(loading: bool) -> Option<PathBuf> {
    let current = CURRENT.lock().ok()?;
    let window = &current.as_ref()?.window;
    if loading && !window.load_frame {
        return None;
    }
    if window.is_main() {
        return main_window_frame(&window.profile);
    }
    Some(window.storage.join("window-frame.json"))
}

pub(super) fn legacy_frame_path() -> Option<PathBuf> {
    let current = CURRENT.lock().ok()?;
    if current.as_ref()?.window.load_legacy_frame {
        return super::frame_file::profile_state_file("rune-window", "window-frame.json");
    }
    None
}

pub(super) fn placement_epoch() -> Option<String> {
    let profile = profile_directory()?;
    policy(&profile).ok().map(|policy| policy.generation)
}

fn main_window_frame(profile: &Path) -> Option<PathBuf> {
    if super::data_profiles::active().is_ok_and(|p| p.config_identity() == p.default_identity()) {
        super::frame_file::profile_state_file("rune-window", "window-frame.json")
    } else {
        Some(profile.join("window-frame.json"))
    }
}

pub(crate) fn main_frame_path(profile: &Path) -> Option<PathBuf> {
    // Test stores and unrelated backend stores have no authority over the legacy frame.
    let current = CURRENT.lock().ok()?;
    (current.as_ref()?.window.profile == profile)
        .then(|| main_window_frame(profile))
        .flatten()
}

pub(super) fn placement_epoch_changed(generation: &str) -> bool {
    CURRENT.lock().is_ok_and(|current| {
        current
            .as_ref()
            .is_some_and(|current| current.window.generation != generation)
    })
}

pub(super) fn save_frame(generation: Option<&str>, save: impl FnOnce() -> bool) {
    if let Ok(current) = CURRENT.lock() {
        if let Some(current) = current.as_ref() {
            if let Err(error) = current.window.save_frame(generation, save) {
                eprintln!("[startup] could not save window placement: {error}");
            }
        } else {
            save();
        }
    }
}

pub(crate) fn close(quitting: bool) {
    if let Ok(mut current) = CURRENT.lock()
        && let Some(current) = current.as_mut()
    {
        match current.window.close(quitting) {
            Ok(quit_profile) => current.quit_profile = quit_profile,
            Err(error) => eprintln!("[startup] could not save the closed window: {error}"),
        }
    }
}

pub(crate) fn finish() {
    let Some(mut current) = CURRENT.lock().ok().and_then(|mut slot| slot.take()) else {
        return;
    };
    drop(current.quit_watch.take());
    if current.quit_profile
        && let Err(error) = current.window.quit_other_windows()
    {
        eprintln!("[startup] could not quit all Rune windows: {error}");
        super::updater::cancel_pending_install();
        let _ = super::automation::global().take_pending_relaunch();
        super::data_profiles::cancel_relaunch();
    }
}
