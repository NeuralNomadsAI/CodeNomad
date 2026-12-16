//! Shared Electron/Tauri profile choices, keyed by the normalized configuration identity.
use codenomad_desktop_webview::{
    DEFAULT_PROFILE_KEY, normalize_config_identity, parse_profile_name, profile_choice_key,
    profile_scope, resolve_explicit_profile_key,
};
use serde_json::{Map, Value, json};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};

use super::{display_key, linked};

#[cfg(test)]
mod tests;

const CHOICES: &str = "choices.json";
const LOCK: &str = "choices.lock";
const LOCK_STALE: Duration = Duration::from_secs(15);
const MAX_BYTES: u64 = 64 * 1024;
const MAX_CHOICES: usize = 256;

pub(super) struct Selection {
    pub(super) config_identity: String,
    pub(super) default_identity: String,
    pub(super) electron_base: PathBuf,
    pub(super) default_state_files: [PathBuf; 4],
}

impl Selection {
    pub(super) fn new(
        config: Option<&str>,
        cwd: &Path,
        home: &Path,
        electron_base: PathBuf,
        tauri_data_parent: &Path,
    ) -> Self {
        let state_base = home.join(".codenomad/client-state");
        let default_state_files = [
            state_base.join("v2/client-state.json"),
            state_base.join("client-state.json"),
            electron_base.join("client-state.json"),
            tauri_data_parent
                .join(codenomad_desktop_webview::TAURI_STABLE_IDENTIFIER)
                .join("client-state.json"),
        ];
        Self {
            config_identity: normalize_config_identity(config, cwd, home),
            default_identity: normalize_config_identity(None, cwd, home),
            electron_base,
            default_state_files,
        }
    }

    fn directory(&self) -> PathBuf {
        self.electron_base.join("profile-selection")
    }

    fn choice_key(&self) -> String {
        profile_choice_key(&self.config_identity, cfg!(windows))
    }

    pub(super) fn scope_dir(&self, key: &str) -> Option<String> {
        let scope = profile_scope(key, &self.config_identity, &self.default_identity);
        scope.scoped.then_some(scope.scope_name)
    }

    fn named_folder(&self, key: &str) -> Option<PathBuf> {
        (key != DEFAULT_PROFILE_KEY)
            .then(|| self.scope_dir(key))
            .flatten()
            .map(|scope| self.electron_base.join("scopes").join(scope))
    }

    fn remembered_state(&self, key: &str) -> Remembered {
        let Some(folder) = self.named_folder(key) else {
            return Remembered::Present;
        };
        match fs::symlink_metadata(&folder) {
            Ok(_) if folder.is_dir() => Remembered::Present,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                // Windows can report a missing child when scopes itself is a file.
                match fs::symlink_metadata(self.electron_base.join("scopes")) {
                    Ok(meta) if meta.is_dir() && !linked(&meta) => Remembered::Missing,
                    Err(error) if error.kind() == io::ErrorKind::NotFound => Remembered::Missing,
                    _ => Remembered::Unavailable,
                }
            }
            _ => Remembered::Unavailable,
        }
    }

    pub(super) fn remembered(&self) -> Option<String> {
        let key = remembered_entry(&read_choices(&self.directory())?, &self.choice_key())?;
        (self.remembered_state(&key) == Remembered::Present).then_some(key)
    }

    /// Invalid explicit values stop startup. Invalid choices fall back to bounded, read-only
    /// detection; if no state qualifies, the launch uses stable. Remembering is best effort.
    pub(super) fn resolve(
        &self,
        profile: Option<&str>,
        legacy_channel: Option<&str>,
        packaged: bool,
    ) -> Result<(String, bool), &'static str> {
        if let Some(key) = resolve_explicit_profile_key(profile, legacy_channel, packaged)? {
            return Ok((key, true));
        }
        if let Some(key) = self.remembered() {
            return Ok((key, false));
        }
        let directory = self.directory();
        let lock = SelectionLock::acquire(&directory).ok().flatten();
        if lock.is_some()
            && let Some(key) = self.remembered()
        {
            return Ok((key, false));
        }
        let key = super::transition::detect(self);
        if lock.is_some() {
            let _ = self.write_choice(&directory, key, true);
        }
        Ok((key.to_owned(), false))
    }

    pub(super) fn choose(&self, key: &str) -> io::Result<()> {
        let directory = self.directory();
        let _lock = SelectionLock::acquire(&directory)?
            .ok_or_else(|| io::Error::other("Profile selection is busy"))?;
        self.write_choice(&directory, key, false)
    }

    fn write_choice(&self, directory: &Path, key: &str, automatic: bool) -> io::Result<()> {
        let mut choices = read_choices(directory)
            .ok_or_else(|| io::Error::other("Unsupported profile choices version"))?;
        let choice_key = self.choice_key();
        if automatic
            && remembered_entry(&choices, &choice_key)
                .is_some_and(|existing| self.remembered_state(&existing) != Remembered::Missing)
        {
            return Ok(());
        }
        if !choices.contains_key(&choice_key) && choices.len() >= MAX_CHOICES {
            return Err(io::Error::other("Profile choices are full"));
        }
        choices.insert(choice_key, Value::String(display_key(key).to_owned()));
        let folder = self.named_folder(key);
        let created = if automatic {
            false
        } else {
            match folder.as_deref() {
                Some(folder) => create_missing_folder(folder)?,
                None => false,
            }
        };
        let result = write_choices(directory, choices);
        if result.is_err()
            && created
            && let Some(folder) = folder
        {
            let _ = fs::remove_dir(folder);
        }
        result
    }

    pub(super) fn forget_scope(&self, key: &str, scope: &str) {
        if key == DEFAULT_PROFILE_KEY || self.scope_dir(key).as_deref() != Some(scope) {
            return;
        }
        let directory = self.directory();
        let Ok(Some(_lock)) = SelectionLock::acquire(&directory) else {
            return;
        };
        let Some(mut choices) = read_choices(&directory) else {
            return;
        };
        let id = self.choice_key();
        if self.remembered_state(key) == Remembered::Missing
            && remembered_entry(&choices, &id).as_deref() == Some(key)
        {
            choices.remove(&id);
            let _ = write_choices(&directory, choices);
        }
    }
}

#[derive(PartialEq, Eq)]
enum Remembered {
    Present,
    Missing,
    Unavailable,
}

fn remembered_entry(choices: &Map<String, Value>, key: &str) -> Option<String> {
    parse_profile_name(choices.get(key)?.as_str()?).ok()
}

pub(super) fn read_bounded(path: &Path, limit: u64) -> Option<(Vec<u8>, fs::Metadata)> {
    let metadata = fs::metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > limit {
        return None;
    }
    let file = File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= limit).then_some((bytes, metadata))
}

/// A file we cannot read within the bound may belong to a newer version.
fn read_choices(directory: &Path) -> Option<Map<String, Value>> {
    let path = directory.join(CHOICES);
    let Some((bytes, _)) = read_bounded(&path, MAX_BYTES) else {
        return fs::symlink_metadata(path)
            .is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
            .then(Map::new);
    };
    let Ok(value) = serde_json::from_slice::<Value>(&bytes) else {
        return Some(Map::new());
    };
    match value["version"].as_u64() {
        Some(1) => {}
        Some(version) if version > 1 => return None,
        _ => return Some(Map::new()),
    }
    Some(
        value["choices"]
            .as_object()
            .into_iter()
            .flat_map(|choices| choices.iter().take(MAX_CHOICES))
            .filter(|(key, name)| {
                key.len() == 64
                    && key
                        .bytes()
                        .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
                    && name
                        .as_str()
                        .is_some_and(|name| parse_profile_name(name).is_ok())
            })
            .map(|(key, name)| (key.clone(), name.clone()))
            .collect(),
    )
}

fn create_missing_folder(folder: &Path) -> io::Result<bool> {
    if let Some(parent) = folder.parent() {
        fs::create_dir_all(parent)?;
    }
    match fs::create_dir(folder) {
        Ok(()) => Ok(true),
        Err(error)
            if error.kind() == io::ErrorKind::AlreadyExists && super::non_linked_dir(folder) =>
        {
            Ok(false)
        }
        Err(error) => Err(error),
    }
}

pub(super) fn nonce() -> io::Result<String> {
    codenomad_client::http::client_id().map_err(io::Error::other)
}

fn write_choices(directory: &Path, choices: Map<String, Value>) -> io::Result<()> {
    let bytes = serde_json::to_vec_pretty(&json!({"version": 1, "choices": choices}))?;
    let temporary = directory.join(format!(".{CHOICES}.{}.tmp", nonce()?));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)?;
    let written = file.write_all(&bytes).and_then(|()| file.sync_all());
    drop(file);
    let result = written.and_then(|()| fs::rename(&temporary, directory.join(CHOICES)));
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

struct SelectionLock {
    path: PathBuf,
    token: String,
}

impl SelectionLock {
    fn acquire(directory: &Path) -> io::Result<Option<Self>> {
        fs::create_dir_all(directory)?;
        let path = directory.join(LOCK);
        let token = nonce()?;
        for _ in 0..2 {
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(mut file) => {
                    let owner = json!({"pid": std::process::id(), "token": token}).to_string();
                    if let Err(error) = file.write_all(owner.as_bytes()) {
                        drop(file);
                        let _ = fs::remove_file(&path);
                        return Err(error);
                    }
                    return Ok(Some(Self { path, token }));
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
            let Some((observed, metadata)) = read_bounded(&path, MAX_BYTES) else {
                continue;
            };
            if metadata.modified()?.elapsed().unwrap_or_default() <= LOCK_STALE {
                return Ok(None);
            }
            let aside = directory.join(format!("{LOCK}.stale-{token}"));
            if fs::rename(&path, &aside).is_ok() {
                // A fresh holder may have replaced the observed stale lock before the rename.
                if read_bounded(&aside, MAX_BYTES)
                    .map(|(bytes, _)| bytes)
                    .as_ref()
                    != Some(&observed)
                {
                    let _ = fs::hard_link(&aside, &path);
                }
                let _ = fs::remove_file(aside);
            }
        }
        Ok(None)
    }
}

impl Drop for SelectionLock {
    fn drop(&mut self) {
        if read_bounded(&self.path, MAX_BYTES)
            .and_then(|(bytes, _)| serde_json::from_slice::<Value>(&bytes).ok())
            .is_some_and(|value| value["token"].as_str() == Some(&self.token))
        {
            let _ = fs::remove_file(&self.path);
        }
    }
}
