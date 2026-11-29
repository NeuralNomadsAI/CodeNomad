//! Desktop device-speech engine preference (`choice.json`) and Hex readiness probe (`PR25`).
#[cfg(not(target_arch = "wasm32"))]
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DeviceEngine {
    Api,
    Hex,
}

impl Default for DeviceEngine {
    fn default() -> Self {
        Self::Api
    }
}

impl DeviceEngine {
    #[cfg(not(target_arch = "wasm32"))]
    fn as_str(self) -> &'static str {
        match self {
            Self::Api => "api",
            Self::Hex => "hex",
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn parse(raw: &str) -> Option<Self> {
        match raw {
            "api" => Some(Self::Api),
            "hex" => Some(Self::Hex),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct DeviceSpeech {
    pub(super) loaded: bool,
    pub(super) engine: DeviceEngine,
    pub(super) hex_ready: bool,
    pub(super) save_failed: bool,
}

impl DeviceSpeech {
    pub(super) fn ensure_loaded(&mut self) -> bool {
        if self.loaded {
            return false;
        }
        self.loaded = true;
        #[cfg(not(target_arch = "wasm32"))]
        {
            if let Some(choice_path) = choice_file_path() {
                if let Some(engine) = read_choice_engine(&choice_path) {
                    self.engine = engine;
                }
            }
            let cache_ready = hex_cache_root().is_some_and(|root| has_ready_receipt(&root, 4));
            self.hex_ready = cache_ready || self.engine == DeviceEngine::Hex;
        }
        true
    }

    pub(super) fn select(&mut self, engine: DeviceEngine) {
        if self.engine == engine {
            return;
        }
        if engine == DeviceEngine::Hex && !self.hex_ready {
            return;
        }
        self.save_failed = false;
        #[cfg(not(target_arch = "wasm32"))]
        {
            if let Some(choice_path) = choice_file_path() {
                if write_choice_engine(&choice_path, engine).is_ok() {
                    self.engine = engine;
                } else {
                    self.save_failed = true;
                }
            } else {
                self.engine = engine;
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.engine = engine;
        }
    }

    #[cfg(test)]
    pub(super) fn fixture_hex_ready(&mut self) {
        self.loaded = true;
        self.engine = DeviceEngine::Hex;
        self.hex_ready = true;
        self.save_failed = false;
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn user_data_base() -> Option<PathBuf> {
    if cfg!(windows) {
        std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("USERPROFILE")
                    .map(PathBuf::from)
                    .map(|home| home.join("AppData").join("Roaming"))
            })
            .map(|dir| dir.join("CodeNomad"))
    } else if cfg!(target_os = "macos") {
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .map(|home| home.join("Library/Application Support/CodeNomad"))
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME")
                    .map(PathBuf::from)
                    .map(|home| home.join(".config"))
            })
            .map(|dir| dir.join("CodeNomad"))
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn choice_file_path() -> Option<PathBuf> {
    Some(user_data_base()?.join("device-speech").join("choice.json"))
}

#[cfg(not(target_arch = "wasm32"))]
fn hex_cache_root() -> Option<PathBuf> {
    let base = if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .map(|dir| dir.join("CodeNomad"))
            .or_else(user_data_base)?
    } else {
        user_data_base()?
    };
    Some(base.join("device-speech"))
}

#[cfg(not(target_arch = "wasm32"))]
fn read_choice_engine(path: &Path) -> Option<DeviceEngine> {
    let bytes = fs::read(path).ok()?;
    let value: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    if value.get("version").and_then(serde_json::Value::as_u64) != Some(1) {
        return None;
    }
    DeviceEngine::parse(value.get("engine")?.as_str()?)
}

#[cfg(not(target_arch = "wasm32"))]
fn write_choice_engine(path: &Path, engine: DeviceEngine) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let revision = format!("rune-{stamp:x}");
    let body = serde_json::json!({
        "version": 1,
        "engine": engine.as_str(),
        "revision": revision,
    });
    let payload = serde_json::to_vec(&body).map_err(std::io::Error::other)?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, &payload)?;
    fs::rename(&tmp, path)
}

#[cfg(not(target_arch = "wasm32"))]
fn has_ready_receipt(dir: &Path, depth: usize) -> bool {
    if depth == 0 {
        return false;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.file_name().is_some_and(|name| name == "ready.json") && path.is_file() {
            return true;
        }
        if path.is_dir() && has_ready_receipt(&path, depth - 1) {
            return true;
        }
    }
    false
}
