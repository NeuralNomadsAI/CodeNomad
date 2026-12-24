//! Per-profile restore membership. OS locks distinguish a live window from a saved one,
//! including after a crash. Each registry read/modify/write holds the same profile lock.
use super::{Files, Result};
use serde_json::{Value, json};
use std::{
    fs::{File, TryLockError},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const REGISTRY: &str = "windows-v1.json";
const LIMIT: usize = 32 * 1024;
const MAIN: &str = "main";
pub(crate) const RESTORE_ARG: &str = "--restore-window=";
const QUIT_LOCK: &str = "windows-quit.lock";

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct RestorePolicy {
    pub(crate) generation: String,
    pub(crate) enabled: bool,
    /// Restoration came back on after being off: open windows save their live state again.
    pub(crate) reactivated: bool,
}

pub(crate) enum ProfileUpdate {
    Superseded,
    Reload,
    Cleared {
        policy: RestorePolicy,
        outcome: super::ClearOutcome,
    },
}

pub(crate) enum Start<'a> {
    Ordinary,
    New,
    Restore {
        generation: &'a str,
        id: &'a str,
        focus: bool,
    },
}

impl<'a> Start<'a> {
    pub(crate) fn from_args(args: &'a [String]) -> Option<Self> {
        if args.iter().any(|arg| arg == "--new-window") {
            return Some(Self::New);
        }
        let mut restore = args.iter().filter_map(|arg| arg.strip_prefix(RESTORE_ARG));
        let Some(value) = restore.next() else {
            return (!args.iter().any(|arg| arg == "--restore-window")).then_some(Self::Ordinary);
        };
        let (generation, id) = value.split_once('/')?;
        let (id, focus) = id
            .strip_suffix("/focus")
            .map_or((id, false), |id| (id, true));
        (token(generation) && window_id(id) && restore.next().is_none()).then_some(Self::Restore {
            generation,
            id,
            focus,
        })
    }
}

fn token(value: &str) -> bool {
    let Some(value) = value.strip_prefix("rune-") else {
        return false;
    };
    value.len() <= 64
        && value.split('-').count() == 3
        && value
            .split('-')
            .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
}

fn window_id(value: &str) -> bool {
    value == MAIN || token(value)
}

struct Registry {
    generation: String,
    launch: String,
    cleared: bool,
    cleared_while_disabled: bool,
    windows: Vec<String>,
    active: Option<String>,
}

impl Registry {
    fn empty() -> Result<Self> {
        let generation = codenomad_client::http::client_id()?;
        Ok(Self {
            launch: generation.clone(),
            generation,
            cleared: false,
            cleared_while_disabled: false,
            windows: Vec::new(),
            active: None,
        })
    }

    fn read(files: &Files) -> Result<Self> {
        let Some(bytes) = files.load_file(REGISTRY, LIMIT)? else {
            return Self::empty();
        };
        let value: Value = serde_json::from_slice(&bytes)?;
        let invalid = "invalid window registry";
        if value["version"].as_u64() != Some(1) {
            return Err(invalid.into());
        }
        let generation = value["generation"]
            .as_str()
            .filter(|value| token(value))
            .ok_or(invalid)?
            .to_owned();
        let launch = value["launch"]
            .as_str()
            .filter(|value| token(value))
            .ok_or(invalid)?
            .to_owned();
        let mut windows = Vec::new();
        for id in value["windows"].as_array().ok_or(invalid)? {
            let id = id.as_str().filter(|id| window_id(id)).ok_or(invalid)?;
            if windows.iter().any(|listed| listed == id) {
                return Err(invalid.into());
            }
            windows.push(id.to_owned());
        }
        let active = value["active"]
            .as_str()
            .filter(|id| window_id(id))
            .map(str::to_owned);
        Ok(Self {
            generation,
            launch,
            cleared: value["cleared"].as_bool().unwrap_or(false),
            cleared_while_disabled: value["clearedWhileDisabled"].as_bool().unwrap_or(false),
            windows,
            active,
        })
    }

    fn write(&self, files: &Files) -> Result<()> {
        files.save_file(
            REGISTRY,
            LIMIT,
            &serde_json::to_vec(&json!({
                "version": 1,
                "generation": self.generation,
                "launch": self.launch,
                "cleared": self.cleared,
                "clearedWhileDisabled": self.cleared_while_disabled,
                "windows": self.windows,
                "active": self.active,
            }))?,
        )
    }

    fn active(&self) -> Option<&str> {
        self.active
            .as_deref()
            .filter(|id| self.windows.iter().any(|window| window == id))
            .or_else(|| self.windows.first().map(String::as_str))
    }
}

fn transaction(profile: &Path) -> Result<Files> {
    Files::open_with_lock(profile.to_owned(), "windows.lock", true)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PolicyStamp([Option<Option<Vec<u8>>>; 2]);

pub(crate) fn policy_stamp(profile: &Path) -> PolicyStamp {
    PolicyStamp([
        Files::read_file(profile, REGISTRY, LIMIT).ok(),
        Files::read_file(profile, "restore-enabled.json", 128).ok(),
    ])
}

pub(crate) fn registry_generation(profile: &Path) -> Result<String> {
    Ok(Registry::read(&transaction(profile)?)?.generation)
}

pub(crate) fn policy(profile: &Path) -> Result<RestorePolicy> {
    let files = transaction(profile)?;
    let registry = Registry::read(&files)?;
    let enabled = files.restore_enabled()?;
    Ok(RestorePolicy {
        generation: registry.generation,
        enabled,
        reactivated: enabled && registry.cleared_while_disabled,
    })
}

fn secondary_id(window: &Path) -> Result<&str> {
    window
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.strip_prefix("window-"))
        .filter(|value| token(value))
        .ok_or_else(|| "invalid window state directory".into())
}

pub(super) fn publish_window(
    profile: &Path,
    window: &Path,
    primary: bool,
    generation: &str,
    publish: impl FnOnce() -> Result<bool>,
) -> Result<bool> {
    let files = transaction(profile)?;
    let mut registry = Registry::read(&files)?;
    if registry.generation != generation || !files.restore_enabled()? {
        return Err("window startup policy changed".into());
    }
    let id = if primary { MAIN } else { secondary_id(window)? };
    let registered = registry.windows.iter().any(|current| current == id);
    // A live sibling can rejoin after Clear. A queued write can outlive close().
    if !registered && !identity_held(profile, id)? {
        return Err("window closed".into());
    }
    let published = publish()?;
    if published && !registered {
        registry.windows.push(id.to_owned());
        registry.write(&files)?;
    }
    Ok(published)
}

fn others_open(file: &File) -> Result<bool> {
    match file.try_lock() {
        Ok(()) => {
            file.unlock()?;
            Ok(false)
        }
        Err(TryLockError::WouldBlock) => Ok(true),
        Err(TryLockError::Error(error)) => Err(error.into()),
    }
}

pub(crate) fn quit_signal(profile: &Path) -> Result<File> {
    Files::lock_file(&profile.join(QUIT_LOCK))
}

#[cfg(any(windows, target_os = "linux"))]
pub(crate) fn preferences_exit_guard(profile: &Path, quit: bool) -> Result<File> {
    let guard = Files::lock_file(&profile.join("windows-preferences.lock"))?;
    if quit {
        guard.try_lock()?;
    } else {
        guard.try_lock_shared()?;
    }
    Ok(guard)
}

pub(super) fn main_is_open(profile: &Path) -> Result<bool> {
    let _files = transaction(profile)?;
    identity_held(profile, MAIN)
}

fn identity_held(profile: &Path, id: &str) -> Result<bool> {
    let path = profile.join(format!("window-{id}.lock"));
    others_open(&Files::lock_file(&path)?)
}

pub(crate) fn profile_quitting(signal: &File) -> Result<bool> {
    match signal.try_lock_shared() {
        Ok(()) => {
            signal.unlock()?;
            Ok(false)
        }
        Err(TryLockError::WouldBlock) => Ok(true),
        Err(TryLockError::Error(error)) => Err(error.into()),
    }
}

pub(crate) fn wait_for_ready(profile: &Path, ids: &[String]) {
    let deadline = Instant::now() + Duration::from_secs(8);
    for id in ids {
        let Ok(signal) = Files::lock_file(&profile.join(format!("window-{id}.ready.lock"))) else {
            continue;
        };
        while Instant::now() < deadline && matches!(others_open(&signal), Ok(false)) {
            std::thread::sleep(Duration::from_millis(25));
        }
    }
}

pub(crate) struct Window {
    pub(crate) profile: PathBuf,
    pub(crate) storage: PathBuf,
    id: String,
    pub(crate) generation: String,
    launch: String,
    identity: File,
    live: Option<File>,
    ready: Option<File>,
    pub(crate) load_frame: bool,
    pub(crate) load_legacy_frame: bool,
    pub(crate) leads_profile: bool,
    pub(crate) active_on_start: bool,
    pub(crate) restore_child: bool,
    pub(crate) children: Vec<String>,
}

impl Window {
    pub(crate) fn open(profile: PathBuf, start: Start<'_>) -> Result<Option<Self>> {
        let _opening = match crate::platform::data_profiles::presence::opening_window(&profile) {
            Ok(hold) => hold,
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        let files = transaction(&profile)?;
        if profile_quitting(&quit_signal(&profile)?)? {
            return Ok(None);
        }
        let mut registry = Registry::read(&files)?;
        let restore = files.restore_enabled().unwrap_or(false);
        let live = Files::lock_file(&profile.join("windows-live.lock"))?;
        let already_open = others_open(&live)?;
        let (id, restoring) = match start {
            Start::Restore { generation, id, .. }
                if already_open
                    && restore
                    && registry.launch == generation
                    && registry.windows.iter().any(|listed| listed == id) =>
            {
                (id.to_owned(), true)
            }
            Start::Restore { .. } => return Ok(None),
            Start::Ordinary if !already_open => (
                if restore {
                    registry
                        .windows
                        .iter()
                        .find(|id| id.as_str() == MAIN)
                        .or_else(|| registry.windows.first())
                        .map_or_else(|| MAIN.to_owned(), Clone::clone)
                } else {
                    MAIN.to_owned()
                },
                restore,
            ),
            Start::Ordinary | Start::New => (codenomad_client::http::client_id()?, false),
        };
        let identity = Files::lock_file(&profile.join(format!("window-{id}.lock")))?;
        match identity.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Ok(None),
            Err(TryLockError::Error(error)) => return Err(error.into()),
        }
        live.lock_shared()?;
        let storage = if id == MAIN {
            profile.clone()
        } else {
            profile.join(format!("window-{id}"))
        };
        let active = registry.active().unwrap_or(&id);
        let active_on_start = match start {
            Start::Restore { focus, .. } => focus,
            _ => !restoring || active == id,
        };
        let mut children = Vec::new();
        if restoring && matches!(start, Start::Ordinary) {
            // The target opens last and only it requests activation.
            children.extend(
                registry
                    .windows
                    .iter()
                    .filter(|child| *child != &id && child.as_str() != active)
                    .cloned(),
            );
            if active != id {
                children.push(active.to_owned());
            }
        }
        if restore && (!already_open || !registry.windows.contains(&id)) {
            if !already_open {
                registry.launch = codenomad_client::http::client_id()?;
            }
            if !registry.windows.contains(&id) {
                registry.windows.push(id.clone());
            }
            registry.write(&files)?;
        } else if !restore && !already_open && files.load_file(REGISTRY, LIMIT)?.is_none() {
            // A first repair also needs a stable generation before any window is registered.
            registry.write(&files)?;
        }
        let load_legacy_frame = restoring && id == MAIN && !registry.cleared;
        Ok(Some(Self {
            profile,
            storage,
            id,
            generation: registry.generation,
            launch: registry.launch,
            identity,
            live: Some(live),
            ready: None,
            load_frame: restoring,
            load_legacy_frame,
            leads_profile: !already_open,
            active_on_start,
            restore_child: matches!(start, Start::Restore { .. }),
            children,
        }))
    }

    pub(crate) fn is_main(&self) -> bool {
        self.id == MAIN
    }

    pub(crate) fn mark_ready(&mut self) -> Result<()> {
        let ready = Files::lock_file(&self.profile.join(format!("window-{}.ready.lock", self.id)))?;
        ready.try_lock()?;
        self.ready = Some(ready);
        Ok(())
    }

    pub(crate) fn child_arg(&self, id: &str) -> String {
        let activate = !self.active_on_start && self.children.last().is_some_and(|last| last == id);
        let suffix = if activate { "/focus" } else { "" };
        format!("{RESTORE_ARG}{}/{id}{suffix}", self.launch)
    }

    pub(crate) fn focused(&self) -> Result<()> {
        if self.live.is_none() {
            return Ok(());
        }
        let files = transaction(&self.profile)?;
        if profile_quitting(&quit_signal(&self.profile)?)? {
            return Ok(());
        }
        let mut registry = Registry::read(&files)?;
        if files.restore_enabled()? && registry.active.as_ref() != Some(&self.id) {
            registry.active = Some(self.id.clone());
            registry.write(&files)?;
        }
        Ok(())
    }

    pub(crate) fn save_frame(
        &self,
        new_generation: Option<&str>,
        save: impl FnOnce() -> bool,
    ) -> Result<()> {
        if self.live.is_none() {
            return Ok(());
        }
        let files = transaction(&self.profile)?;
        let mut registry = Registry::read(&files)?;
        if registry.generation == new_generation.unwrap_or(&self.generation)
            && files.restore_enabled()?
            && save()
            && !registry.windows.contains(&self.id)
        {
            registry.windows.push(self.id.clone());
            registry.write(&files)?;
        }
        Ok(())
    }

    pub(crate) fn close(&mut self, quitting: bool) -> Result<bool> {
        let Some(live) = self.live.as_ref() else {
            return Ok(false);
        };
        let files = transaction(&self.profile)?;
        let profile_quitting = profile_quitting(&quit_signal(&self.profile)?)?;
        if quitting || profile_quitting {
            return Ok(quitting && !profile_quitting);
        }
        live.unlock()?;
        if !others_open(live)? {
            // Closing the last window ends the application and keeps its startup state.
            self.live = None;
            self.identity.unlock()?;
            return Ok(false);
        }
        let mut registry = Registry::read(&files)?;
        if registry.windows.contains(&self.id) || registry.active.as_ref() == Some(&self.id) {
            registry.windows.retain(|id| id != &self.id);
            if registry.active.as_ref() == Some(&self.id) {
                registry.active = None;
            }
            registry.write(&files)?;
        }
        self.live = None;
        self.identity.unlock()?;
        Ok(false)
    }

    pub(crate) fn quit_other_windows(&mut self) -> Result<()> {
        let files = transaction(&self.profile)?;
        if let Some(live) = self.live.take() {
            live.unlock()?;
        }
        let live = Files::lock_file(&self.profile.join("windows-live.lock"))?;
        if !others_open(&live)? {
            return Ok(());
        }
        let signal = quit_signal(&self.profile)?;
        if profile_quitting(&signal)? {
            return Ok(());
        }
        signal.lock()?;
        drop(files);
        let deadline = Instant::now() + Duration::from_secs(15);
        while others_open(&live)? {
            if Instant::now() >= deadline {
                signal.unlock()?;
                return Err("other Rune windows are still closing".into());
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        signal.unlock()?;
        Ok(())
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        let _ = self.identity.unlock();
        if let Some(live) = &self.live {
            let _ = live.unlock();
        }
        if let Some(ready) = &self.ready {
            let _ = ready.unlock();
        }
    }
}

pub(super) fn clear(profile: &Path, keep: Option<&Path>) -> Result<()> {
    let main_frame = crate::platform::window_restore::main_frame_path(profile)
        .unwrap_or_else(|| profile.join("window-frame.json"));
    let files = transaction(profile)?;
    // Replacing the epoch also rejects restore children already spawned for the old list.
    if keep.is_none() && files.load_file(REGISTRY, LIMIT)?.is_none() {
        return Ok(());
    }
    let mut registry = Registry::empty()?;
    registry.cleared = true;
    registry.cleared_while_disabled = files.restore_enabled().is_ok_and(|enabled| !enabled);
    let mut frames_ok = remove_frame(&main_frame).is_ok();
    if let Ok(previous) = Registry::read(&files) {
        registry.active = previous.active;
        for id in previous.windows.iter().filter(|id| id.as_str() != MAIN) {
            let frame = profile
                .join(format!("window-{id}"))
                .join("window-frame.json");
            frames_ok = remove_frame(&frame).is_ok() && frames_ok;
        }
    }
    if let Some(window) = keep {
        let id = if window == profile {
            MAIN
        } else {
            secondary_id(window)?
        };
        registry.windows.push(id.to_owned());
    }
    registry.write(&files)?;
    if !frames_ok {
        return Err("could not clear window placement".into());
    }
    Ok(())
}

fn remove_frame(path: &Path) -> Result<()> {
    let Some(parent) = path.parent() else {
        return Err("missing placement directory".into());
    };
    match std::fs::symlink_metadata(parent) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        _ => super::plain(parent, true)?,
    }
    super::plain(path, false)?;
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

// The registry owns invalidation even while the restore preference is unreadable.
pub(super) fn window_generation(
    profile: &Path,
    window: &Path,
    primary: bool,
    saved: Option<&[u8]>,
) -> Result<(String, bool)> {
    let files = transaction(profile)?;
    let registry = Registry::read(&files)?;
    let id = if primary { MAIN } else { secondary_id(window)? };
    let current = saved == Some(registry.generation.as_bytes());
    let registered = registry.windows.iter().any(|listed| listed == id);
    // A first launch with an unreadable preference stamps the store but leaves the registry empty.
    let compatible_main = primary
        && !registry.cleared
        && (saved.is_none()
            || (current && registry.windows.is_empty() && files.restore_enabled().is_err()));
    let keep = (current && registered) || compatible_main;
    Ok((registry.generation, keep))
}

#[cfg(test)]
mod tests;
