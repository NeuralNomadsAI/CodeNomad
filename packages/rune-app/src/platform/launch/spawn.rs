//! Detached child-window spawning and startup activation handoff.

use std::process::{Command, Stdio};

pub(in crate::platform) fn spawn_window(
    arg: &str,
    activate: bool,
    tokens: Option<&[Option<std::ffi::OsString>; 2]>,
) -> std::io::Result<()> {
    let exe = std::env::current_exe()?;
    #[cfg(target_os = "linux")]
    let exe = std::env::var_os("APPIMAGE")
        .map(std::path::PathBuf::from)
        .filter(|path| path.is_absolute() && path.is_file())
        .unwrap_or(exe);
    let mut command = Command::new(exe);
    command
        .arg(arg)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let restoring = arg.starts_with(super::super::storage::windows::RESTORE_ARG);
    command.env_remove("RUNE_RESTORE_PROFILE");
    if restoring
        && let Ok(profile) = super::super::data_profiles::active()
        && let Some(key) = profile.automation_key()
    {
        command.env("RUNE_RESTORE_PROFILE", key);
    }
    for (index, (key, handoff)) in super::STARTUP_ACTIVATION.into_iter().enumerate() {
        command.env_remove(handoff);
        if restoring {
            command.env_remove(key);
            if let Some(value) = tokens.and_then(|tokens| tokens[index].as_ref()) {
                command.env(key, value);
            }
        }
    }
    let child = codenomad_host_process::spawn_detached(&mut command)?;
    #[cfg(windows)]
    if activate {
        codenomad_host_process::allow_child_foreground(&child);
    }
    #[cfg(not(windows))]
    let _ = activate;
    #[cfg(unix)]
    std::thread::spawn(move || {
        let mut child = child;
        let _ = child.wait();
    });
    #[cfg(not(unix))]
    drop(child);
    Ok(())
}
