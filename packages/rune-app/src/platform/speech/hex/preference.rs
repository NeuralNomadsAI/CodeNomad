//! This device's dictation engine preference (`api` | `hex` | `system`),
//! sharing `device-speech/choice.json` with Tauri/Electron.
use std::{
    fs::{self, File},
    io::Read,
    path::Path,
};

use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DictationEngine {
    Api,
    Hex,
    System,
}

impl DictationEngine {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "api" => Some(Self::Api),
            "hex" => Some(Self::Hex),
            "system" => Some(Self::System),
            _ => None,
        }
    }
}

fn valid_revision(id: &str) -> bool {
    id.len() == 36
        && id
            .bytes()
            .all(|byte| matches!(byte, b'a'..=b'f' | b'0'..=b'9' | b'-'))
}

#[cfg(not(test))]
pub fn default_preference_path() -> Option<std::path::PathBuf> {
    super::manifest::desktop_user_data_base()
        .map(|base| base.join("device-speech").join("choice.json"))
}

/// Reads `device-speech/choice.json` with the same fail-closed validation as Electron/Tauri.
/// - Missing file (`NotFound`) is `Ok(None)`: no engine was chosen.
/// - Symlink, unreadable, oversized, malformed, invalid revision, or unknown engine fails closed
///   (`Err(())`) so local settings never silently upload dictation audio to a cloud API.
pub fn read_preference(path: &Path) -> Result<Option<DictationEngine>, ()> {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(()),
    };
    if meta.file_type().is_symlink() || !meta.is_file() || meta.len() > 256 {
        return Err(());
    }
    let file = File::open(path).map_err(|_| ())?;
    let mut bytes = Vec::new();
    file.take(257).read_to_end(&mut bytes).map_err(|_| ())?;
    if bytes.len() > 256 {
        return Err(());
    }
    let value = serde_json::from_slice::<Value>(&bytes).map_err(|_| ())?;
    if value.get("version").and_then(Value::as_u64) != Some(1) {
        return Err(());
    }
    let revision = value.get("revision").and_then(Value::as_str).ok_or(())?;
    if !valid_revision(revision) {
        return Err(());
    }
    let engine = value.get("engine").and_then(Value::as_str).ok_or(())?;
    // `system` also named the removed SAPI engine, saved without this mark.
    let marked = value.get("systemDictation") == Some(&Value::Bool(true));
    DictationEngine::parse(engine)
        .filter(|engine| marked || *engine != DictationEngine::System)
        .map(Some)
        .ok_or(())
}
