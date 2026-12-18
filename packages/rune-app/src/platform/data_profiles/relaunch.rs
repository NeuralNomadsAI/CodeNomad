//! Profile-switch relaunch planning, AppImage validation and detached handoff.
#[cfg(target_os = "linux")]
use super::inspect::linked;
use super::{active, display_key};
#[cfg(target_os = "linux")]
use std::fs;
use std::{
    path::{Path, PathBuf},
    sync::Mutex,
};

struct Relaunch {
    executable: PathBuf,
    appimage: bool,
    expected: String,
}

static RELAUNCH: Mutex<Option<Relaunch>> = Mutex::new(None);

#[cfg(not(mobile))]
pub(in crate::platform) fn cancel_relaunch() {
    if let Ok(mut pending) = RELAUNCH.lock() {
        pending.take();
    }
}

#[cfg(target_os = "linux")]
fn has_only_plain_components(path: &Path) -> bool {
    use std::path::Component;
    if !path.is_absolute() {
        return false;
    }
    let mut cursor = PathBuf::new();
    for component in path.components() {
        match component {
            Component::ParentDir => return false,
            Component::CurDir => continue,
            Component::RootDir | Component::Prefix(_) => cursor.push(component.as_os_str()),
            Component::Normal(part) => {
                cursor.push(part);
                let Ok(meta) = fs::symlink_metadata(&cursor) else {
                    return false;
                };
                if linked(&meta) {
                    return false;
                }
            }
        }
    }
    true
}

#[cfg(target_os = "linux")]
fn validated_appimage_executable(
    current_exe: &Path,
    appimage: Option<&std::ffi::OsStr>,
    appdir: Option<&std::ffi::OsStr>,
) -> Option<PathBuf> {
    use std::{os::unix::fs::PermissionsExt, path::Component};

    let appdir = PathBuf::from(appdir.filter(|value| !value.is_empty())?);
    if !appdir.is_absolute()
        || appdir
            .components()
            .any(|component| matches!(component, Component::ParentDir))
    {
        return None;
    }
    let canonical_appdir = fs::canonicalize(&appdir).ok()?;
    if !fs::metadata(&canonical_appdir).is_ok_and(|meta| meta.is_dir()) {
        return None;
    }
    let canonical_exe = fs::canonicalize(current_exe).ok()?;
    if !canonical_exe.starts_with(&canonical_appdir) {
        return None;
    }

    let appimage = PathBuf::from(appimage.filter(|value| !value.is_empty())?);
    if !has_only_plain_components(&appimage) {
        return None;
    }
    let meta = fs::symlink_metadata(&appimage).ok()?;
    let executable = meta.permissions().mode() & 0o111 != 0;
    (meta.is_file() && !linked(&meta) && executable).then_some(appimage)
}

#[cfg(not(mobile))]
pub(super) fn resolve_relaunch_executable(
    current_exe: PathBuf,
    #[cfg_attr(not(target_os = "linux"), allow(unused_variables))] appimage: Option<
        &std::ffi::OsStr,
    >,
    #[cfg_attr(not(target_os = "linux"), allow(unused_variables))] appdir: Option<&std::ffi::OsStr>,
) -> (PathBuf, bool) {
    #[cfg(target_os = "linux")]
    if let Some(path) = validated_appimage_executable(&current_exe, appimage, appdir) {
        return (path, true);
    }
    (current_exe, false)
}

#[cfg(not(mobile))]
pub(crate) fn relaunch(expected: &str) -> bool {
    let Ok(profile) = active() else {
        return false;
    };
    if super::super::updater::has_pending_install()
        || super::super::automation::has_pending_relaunch()
        || profile.pinned
        || profile
            .selection
            .remembered()
            .is_none_or(|key| key == profile.key || display_key(&key) != expected)
    {
        return false;
    }
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let (executable, appimage) = resolve_relaunch_executable(
        exe,
        std::env::var_os("APPIMAGE").as_deref(),
        std::env::var_os("APPDIR").as_deref(),
    );
    let Ok(mut pending) = RELAUNCH.lock() else {
        return false;
    };
    *pending = Some(Relaunch {
        executable,
        appimage,
        expected: expected.to_owned(),
    });
    true
}

pub(super) fn relaunch_command(
    executable: &Path,
    config_file: &Path,
    appimage: bool,
) -> std::process::Command {
    use std::process::{Command, Stdio};
    let mut command = Command::new(executable);
    command
        .env("CLI_CONFIG", config_file)
        .env_remove("RUNE_RESTORE_PROFILE")
        .env_remove("RUNE_AUTOMATION_PROFILE")
        .env_remove("CODENOMAD_AUTOMATION_RELAUNCH")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if appimage {
        command
            .env_remove("APPIMAGE")
            .env_remove("APPDIR")
            .env_remove("ARGV0")
            .env_remove("OWD");
    }
    command
}

pub(crate) fn finish_relaunch() {
    // The old backend can stay alive for attached Rune windows in its own scope.
    // Start the newly selected scope after saving this window and before waiting for that backend.
    if let Some(plan) = RELAUNCH.lock().ok().and_then(|mut pending| pending.take())
        && let Ok(profile) = active()
        && profile
            .selection
            .remembered()
            .is_some_and(|key| key != profile.key && display_key(&key) == plan.expected)
    {
        let mut command = relaunch_command(&plan.executable, &profile.config_file, plan.appimage);
        if let Err(error) = codenomad_host_process::spawn_detached(&mut command) {
            eprintln!("Failed to relaunch CodeNomad Rune: {error}");
        }
    }
}
