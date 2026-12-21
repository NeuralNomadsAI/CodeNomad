//! Publish a cleanup witness in the shared election directory. Rune's private cohort has
//! no owner there, so Electron and Tauri never include it in state ownership or recovery.
use super::{
    ProfileStatus, active, linked, lock_status, non_linked_dir, parse_scope_dir_name,
    selection::nonce,
};
use serde_json::json;
use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};

struct Presence {
    path: PathBuf,
    _hold: crate::host::AttachHold,
}

impl Drop for Presence {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

const TOKEN_PREFIX: &str = "rune-storage-";
static CURRENT: OnceLock<Mutex<Option<Presence>>> = OnceLock::new();

pub(super) fn rune_witness(name: &str) -> bool {
    name.strip_prefix("participant.")
        .and_then(|rest| rest.split_once('.'))
        .is_some_and(|(_, token)| token.starts_with(TOKEN_PREFIX))
}

pub(super) fn lock_path(root: &Path, leaf: &str) -> PathBuf {
    root.join(format!("{leaf}.profile.lock"))
}

// The gate must exist before the first registry transaction and survive profile deletion.
// Keep it separate from the profile.lock marker that identifies local (not remote) state.
fn gate_path(directory: &Path) -> PathBuf {
    directory.with_added_extension("windows.lock")
}

pub(crate) fn opening_window(directory: &Path) -> io::Result<Option<crate::host::AttachHold>> {
    let name = directory.file_name().and_then(|name| name.to_str());
    if !directory.is_absolute() || name.and_then(parse_scope_dir_name).is_none() {
        return Ok(None);
    }
    crate::host::hold_attached(&gate_path(directory)).map(Some)
}

fn deletion_guard(directory: &Path) -> Result<crate::host::AttachHold, ProfileStatus> {
    use ProfileStatus::{InUse, Unknown};
    let root = directory.parent().ok_or(Unknown)?;
    for parent in [root.parent().ok_or(Unknown)?, root] {
        fs::create_dir_all(parent).map_err(|_| Unknown)?;
        if !non_linked_dir(parent) {
            return Err(Unknown);
        }
    }
    let path = gate_path(directory);
    let create = match fs::symlink_metadata(&path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => true,
        Ok(meta) if meta.is_file() && !linked(&meta) => false,
        _ => return Err(Unknown),
    };
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(create)
        .open(path)
        .map_err(|_| Unknown)?;
    crate::host::AttachHold::try_exclusive(file).map_err(|error| match error {
        fs::TryLockError::WouldBlock => InUse,
        fs::TryLockError::Error(_) => Unknown,
    })
}

pub(super) fn idle_windows(
    directory: &Path,
    deleting: bool,
) -> Result<Option<crate::host::AttachHold>, ProfileStatus> {
    use ProfileStatus::{Available, Unknown};
    let guard = deleting.then(|| deletion_guard(directory)).transpose()?;
    match fs::symlink_metadata(directory) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(guard),
        Ok(meta) if meta.is_dir() && !linked(&meta) => {}
        _ => return Err(Unknown),
    }
    let live = directory.join("windows-live.lock");
    match lock_status(crate::host::presence_in_use(&live)) {
        Available => Ok(guard),
        status => Err(status),
    }
}

pub(crate) fn start() {
    if let Err(error) = try_start() {
        let _ = CURRENT.set(Mutex::new(None));
        eprintln!("[startup] unable to register shared WebView storage: {error}");
    }
}

fn try_start() -> io::Result<()> {
    let profile = active().map_err(io::Error::other)?;
    let scope = profile.scope_dir();
    let state_dir = match scope.as_deref() {
        Some(scope) => profile
            .roots
            .electron_base
            .join("scopes")
            .join(scope)
            .join("client-state"),
        None => profile.selection.default_state_files[0]
            .parent()
            .ok_or_else(|| io::Error::other("Missing shared state directory"))?
            .to_path_buf(),
    };
    let state_root = profile.roots.rune_state_root();
    let marker = publish(
        &state_dir.join("election"),
        &state_root,
        scope.as_deref().unwrap_or("default"),
    )?;
    let _ = CURRENT.set(Mutex::new(Some(marker)));
    Ok(())
}

pub(crate) fn available() -> bool {
    CURRENT
        .get()
        .is_none_or(|value| value.lock().is_ok_and(|value| value.is_some()))
}

pub(crate) fn finish() {
    if let Some(value) = CURRENT.get()
        && let Ok(mut value) = value.lock()
    {
        value.take();
    }
}

fn publish(election: &Path, root: &Path, leaf: &str) -> io::Result<Presence> {
    if !election.is_absolute() {
        return Err(io::Error::other(
            "Invalid shared profile election directory",
        ));
    }
    let identity =
        process_start_identity().ok_or_else(|| io::Error::other("Process identity unavailable"))?;
    fs::create_dir_all(root)?;
    let hold = crate::host::hold_attached(&lock_path(root, leaf))?;
    fs::create_dir_all(election)?;
    let pid = std::process::id();
    let token = format!("{TOKEN_PREFIX}{}", nonce()?);
    let mut participant = json!({"pid": pid, "runToken": token, "processStartIdentity": identity});
    participant["cohort"] = participant.clone();
    let bytes = serde_json::to_vec(&participant)?;
    let path = election.join(format!("participant.{pid}.{token}.json"));
    let temporary = election.join(format!(".{token}.tmp"));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)?;
    let written = file.write_all(&bytes).and_then(|()| file.sync_all());
    drop(file);
    let result = written.and_then(|()| fs::hard_link(&temporary, &path));
    let _ = fs::remove_file(&temporary);
    result?;
    Ok(Presence { path, _hold: hold })
}

#[cfg(windows)]
fn process_start_identity() -> Option<String> {
    codenomad_desktop_webview::storage::current_process_start_identity()
}

#[cfg(target_os = "linux")]
fn process_start_identity() -> Option<String> {
    let stat = fs::read_to_string("/proc/self/stat").ok()?;
    let (_, after_command) = stat.rsplit_once(')')?;
    let ticks = after_command.split_whitespace().nth(19)?;
    let boot_id = fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()?;
    Some(format!("linux:{}:{ticks}", boot_id.trim()))
}

#[cfg(target_os = "macos")]
fn process_start_identity() -> Option<String> {
    let output = std::process::Command::new("/bin/ps")
        .args(["-p", &std::process::id().to_string(), "-o", "lstart="])
        .output()
        .ok()?;
    let stamp = std::str::from_utf8(&output.stdout).ok()?.trim();
    (output.status.success() && !stamp.is_empty()).then(|| format!("darwin:{stamp}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleanup_witness_is_live_only_while_this_rune_profile_is_open() {
        let root = std::env::temp_dir().join(format!("rune-profile-presence-{}", nonce().unwrap()));
        let election = root.join("election");
        let local = root.join("rune");
        let marker = publish(&election, &local, "dev").unwrap();
        let path = marker.path.clone();
        assert!(rune_witness(path.file_name().unwrap().to_str().unwrap()));
        let json: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(json["pid"].as_u64(), Some(u64::from(std::process::id())));
        assert_eq!(json["cohort"]["runToken"], json["runToken"]);
        let lock = lock_path(&local, "dev");
        assert_eq!(crate::host::presence_in_use(&lock), Some(true));
        drop(marker);
        assert!(!path.exists());
        assert_eq!(crate::host::presence_in_use(&lock), Some(false));
        fs::remove_dir_all(&root).unwrap();
    }
}
