//! Desktop device-speech engine preference (`choice.json`) and Hex readiness probe (`PR25`).
#[cfg(not(target_arch = "wasm32"))]
use std::{
    collections::hash_map::RandomState,
    fs::{self, File, OpenOptions},
    hash::{BuildHasher, Hasher},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[cfg(not(target_arch = "wasm32"))]
const LOCK_FILENAME: &str = "choices.lock";
#[cfg(not(target_arch = "wasm32"))]
const LOCK_STALE: Duration = Duration::from_secs(15);
#[cfg(not(target_arch = "wasm32"))]
const MAX_CHOICE_BYTES: u64 = 257;
#[cfg(not(target_arch = "wasm32"))]
const MAX_RECEIPT_BYTES: u64 = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::settings) enum DeviceEngine {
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
pub(in crate::settings) struct DeviceSpeech {
    pub(super) loaded: bool,
    pub(super) engine: DeviceEngine,
    #[cfg(not(target_arch = "wasm32"))]
    revision: String,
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
            if let Some(choice_path) = choice_file_path()
                && let Ok(pref) = read_choice_preference(&choice_path)
            {
                if let Some(engine) = pref.engine {
                    self.engine = engine;
                }
                self.revision = pref.revision;
            }
            self.hex_ready = hex_cache_root().is_some_and(|root| has_ready_receipt(&root));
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
                match write_choice_preference(&choice_path, engine, &self.revision) {
                    Ok(new_revision) => {
                        self.engine = engine;
                        self.revision = new_revision;
                    }
                    Err(_) => {
                        // Refresh local view if another host updated choice.json concurrently.
                        if let Ok(pref) = read_choice_preference(&choice_path) {
                            if let Some(current) = pref.engine {
                                self.engine = current;
                            }
                            self.revision = pref.revision;
                        }
                        self.save_failed = true;
                    }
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
pub(super) fn user_data_base() -> Option<PathBuf> {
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
#[derive(Debug, PartialEq, Eq)]
struct ChoicePreference {
    engine: Option<DeviceEngine>,
    revision: String,
}

#[cfg(not(target_arch = "wasm32"))]
fn valid_revision_id(revision: &str) -> bool {
    revision.len() == 36
        && revision
            .bytes()
            .all(|b| matches!(b, b'a'..=b'f' | b'0'..=b'9' | b'-'))
}

#[cfg(not(target_arch = "wasm32"))]
fn generate_uuid_v4() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(1);
    let mix = |salt: u64| -> u64 {
        let mut hasher = RandomState::new().build_hasher();
        hasher.write_u64(salt);
        hasher.write_u32(std::process::id());
        hasher.write_u128(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos()),
        );
        hasher.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
        hasher.finish()
    };
    let hi = mix(0x9e37_79b9_7f4a_7c15);
    let lo = mix(0xbf58_476d_1ce4_e5b9);
    let mut bytes = [0u8; 16];
    bytes[..8].copy_from_slice(&hi.to_le_bytes());
    bytes[8..].copy_from_slice(&lo.to_le_bytes());
    // RFC 4122 version 4 and variant 10xx.
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0],
        bytes[1],
        bytes[2],
        bytes[3],
        bytes[4],
        bytes[5],
        bytes[6],
        bytes[7],
        bytes[8],
        bytes[9],
        bytes[10],
        bytes[11],
        bytes[12],
        bytes[13],
        bytes[14],
        bytes[15],
    )
}

#[cfg(not(target_arch = "wasm32"))]
struct SelectionLock {
    path: PathBuf,
    token: String,
}

#[cfg(not(target_arch = "wasm32"))]
impl SelectionLock {
    fn acquire(directory: &Path, now: SystemTime) -> std::io::Result<Self> {
        match Self::try_acquire(directory, now)? {
            Some(lock) => Ok(lock),
            None => Self::try_acquire(directory, now)?
                .ok_or_else(|| std::io::Error::new(ErrorKind::WouldBlock, "selection lock busy")),
        }
    }

    fn try_acquire(directory: &Path, now: SystemTime) -> std::io::Result<Option<Self>> {
        let path = directory.join(LOCK_FILENAME);
        let token = generate_uuid_v4();
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        match opts.open(&path) {
            Ok(mut handle) => {
                let content =
                    serde_json::json!({ "pid": std::process::id(), "token": token }).to_string();
                handle.write_all(content.as_bytes())?;
                return Ok(Some(Self { path, token }));
            }
            Err(err) if err.kind() == ErrorKind::AlreadyExists => {}
            Err(err) => return Err(err),
        }
        let modified = match fs::metadata(&path).and_then(|m| m.modified()) {
            Ok(modified) => modified,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(err),
        };
        if now.duration_since(modified).unwrap_or_default() <= LOCK_STALE {
            return Err(std::io::Error::new(
                ErrorKind::WouldBlock,
                "selection lock held",
            ));
        }
        let Ok(observed) = fs::read(&path) else {
            return Ok(None);
        };
        let stale_path = directory.join(format!("{LOCK_FILENAME}.stale-{}", generate_uuid_v4()));
        if fs::rename(&path, &stale_path).is_ok() {
            if fs::read(&stale_path).ok().as_deref() == Some(observed.as_slice()) {
                let _ = fs::remove_file(&stale_path);
            } else {
                // Another holder replaced the lock between read and rename: restore it.
                let _ = fs::rename(&stale_path, &path);
                return Err(std::io::Error::new(
                    ErrorKind::WouldBlock,
                    "selection lock replaced",
                ));
            }
        }
        Ok(None)
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for SelectionLock {
    fn drop(&mut self) {
        if let Ok(raw) = fs::read_to_string(&self.path)
            && let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw)
            && val.get("token").and_then(serde_json::Value::as_str) == Some(self.token.as_str())
        {
            let _ = fs::remove_file(&self.path);
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn read_choice_preference(path: &Path) -> std::io::Result<ChoicePreference> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(err) if err.kind() == ErrorKind::NotFound => {
            return Ok(ChoicePreference {
                engine: Some(DeviceEngine::Api),
                revision: String::new(),
            });
        }
        Err(err) => return Err(err),
    };
    let mut bytes = Vec::new();
    file.take(MAX_CHOICE_BYTES).read_to_end(&mut bytes)?;
    if bytes.len() as u64 == MAX_CHOICE_BYTES {
        return Err(std::io::Error::new(
            ErrorKind::InvalidData,
            "choice preference oversized",
        ));
    }
    let value: serde_json::Value = serde_json::from_slice(&bytes)
        .map_err(|err| std::io::Error::new(ErrorKind::InvalidData, err))?;
    let version_ok = value.get("version").and_then(serde_json::Value::as_u64) == Some(1);
    let revision = value
        .get("revision")
        .and_then(serde_json::Value::as_str)
        .filter(|rev| valid_revision_id(rev))
        .ok_or_else(|| std::io::Error::new(ErrorKind::InvalidData, "invalid revision"))?;
    let engine_str = value
        .get("engine")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| std::io::Error::new(ErrorKind::InvalidData, "missing engine"))?;
    if !version_ok {
        return Err(std::io::Error::new(
            ErrorKind::InvalidData,
            "invalid choice version",
        ));
    }
    Ok(ChoicePreference {
        engine: DeviceEngine::parse(engine_str),
        revision: revision.to_owned(),
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn write_choice_preference(
    path: &Path,
    engine: DeviceEngine,
    expected_revision: &str,
) -> std::io::Result<String> {
    let directory = path
        .parent()
        .ok_or_else(|| std::io::Error::new(ErrorKind::InvalidInput, "missing parent directory"))?;
    fs::create_dir_all(directory)?;
    let _lock = SelectionLock::acquire(directory, SystemTime::now())?;
    let current = read_choice_preference(path)?;
    if current.revision != expected_revision {
        return Err(std::io::Error::new(
            ErrorKind::AlreadyExists,
            "choice revision changed concurrently",
        ));
    }
    let revision = generate_uuid_v4();
    let body = serde_json::json!({
        "version": 1,
        "engine": engine.as_str(),
        "revision": revision,
    });
    let payload = serde_json::to_vec(&body).map_err(std::io::Error::other)?;
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("choice.json");
    let tmp = directory.join(format!("{file_name}.{revision}.tmp"));
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let write_result = (|| -> std::io::Result<()> {
        let mut file = opts.open(&tmp)?;
        file.write_all(&payload)?;
        file.flush()?;
        drop(file);
        fs::rename(&tmp, path)
    })();
    if let Err(err) = write_result {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(revision)
}

#[cfg(not(target_arch = "wasm32"))]
fn current_hex_platform_dir() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => Some("win32-x64"),
        ("windows", "aarch64") => Some("win32-arm64"),
        ("macos", "x86_64") => Some("darwin-x64"),
        ("macos", "aarch64") => Some("darwin-arm64"),
        ("linux", "x86_64") => Some("linux-x64"),
        ("linux", "aarch64") => Some("linux-arm64"),
        _ => None,
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn is_valid_ready_receipt(path: &Path) -> bool {
    let Ok(file) = File::open(path) else {
        return false;
    };
    let mut bytes = Vec::new();
    if file
        .take(MAX_RECEIPT_BYTES)
        .read_to_end(&mut bytes)
        .is_err()
        || bytes.len() as u64 == MAX_RECEIPT_BYTES
    {
        return false;
    }
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return false;
    };
    value
        .get("plan")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|plan| {
            plan.len() == 64 && plan.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        })
}

/// Checks only `<root>/hex-<version>/<os>-<arch>/ready.json` matching `desktop-speech/hex-cache.mjs`.
#[cfg(not(target_arch = "wasm32"))]
fn has_ready_receipt(root: &Path) -> bool {
    let Some(platform_dir) = current_hex_platform_dir() else {
        return false;
    };
    let Ok(entries) = fs::read_dir(root) else {
        return false;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if !name.starts_with("hex-") {
            continue;
        }
        let version_dir = entry.path();
        if !version_dir.is_dir() {
            continue;
        }
        let receipt_path = version_dir.join(platform_dir).join("ready.json");
        if receipt_path.is_file() && is_valid_ready_receipt(&receipt_path) {
            return true;
        }
    }
    false
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "codenomad-device-speech-{label}-{}",
            generate_uuid_v4()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn uuid_v4_matches_electron_and_tauri_revision_contract() {
        for _ in 0..8 {
            let id = generate_uuid_v4();
            assert_eq!(id.len(), 36);
            assert!(valid_revision_id(&id));
            let bytes = id.as_bytes();
            assert_eq!(bytes[8], b'-');
            assert_eq!(bytes[13], b'-');
            assert_eq!(bytes[14], b'4');
            assert_eq!(bytes[18], b'-');
            assert!(matches!(bytes[19], b'8' | b'9' | b'a' | b'b'));
            assert_eq!(bytes[23], b'-');
        }
    }

    #[test]
    fn choice_preference_round_trips_with_uuid_revision_lock_and_conflict_guard() {
        let dir = temp_dir("choice");
        let path = dir.join("choice.json");

        let initial = read_choice_preference(&path).unwrap();
        assert_eq!(initial.engine, Some(DeviceEngine::Api));
        assert!(initial.revision.is_empty());

        let rev1 = write_choice_preference(&path, DeviceEngine::Hex, "").unwrap();
        assert!(valid_revision_id(&rev1));
        let loaded = read_choice_preference(&path).unwrap();
        assert_eq!(loaded.engine, Some(DeviceEngine::Hex));
        assert_eq!(loaded.revision, rev1);

        // Stale revision must be refused without clobbering.
        let err = write_choice_preference(&path, DeviceEngine::Api, "").unwrap_err();
        assert_eq!(err.kind(), ErrorKind::AlreadyExists);
        assert_eq!(
            read_choice_preference(&path).unwrap().engine,
            Some(DeviceEngine::Hex)
        );

        // Active SelectionLock blocks concurrent writes cleanly.
        let lock = SelectionLock::acquire(&dir, SystemTime::now()).unwrap();
        let busy = write_choice_preference(&path, DeviceEngine::Api, &rev1).unwrap_err();
        assert_eq!(busy.kind(), ErrorKind::WouldBlock);
        drop(lock);

        let rev2 = write_choice_preference(&path, DeviceEngine::Api, &rev1).unwrap();
        assert_ne!(rev1, rev2);
        assert_eq!(
            read_choice_preference(&path).unwrap().engine,
            Some(DeviceEngine::Api)
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn has_ready_receipt_requires_exact_hex_version_platform_layout_and_valid_plan() {
        let dir = temp_dir("hex-receipt");
        let platform_dir = current_hex_platform_dir().expect("supported test target");

        // Stray ready.json outside hex-<version>/<os>-<arch>/ must be ignored.
        fs::write(
            dir.join("ready.json"),
            r#"{"plan":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}"#,
        )
        .unwrap();
        assert!(!has_ready_receipt(&dir));

        let engine_dir = dir.join("hex-0.9.0").join(platform_dir);
        fs::create_dir_all(&engine_dir).unwrap();
        // Malformed or short plan must be rejected.
        fs::write(engine_dir.join("ready.json"), r#"{"plan":"short"}"#).unwrap();
        assert!(!has_ready_receipt(&dir));

        // Valid 64-hex SHA-256 plan in exact layout is accepted.
        fs::write(
            engine_dir.join("ready.json"),
            r#"{"plan":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"}"#,
        )
        .unwrap();
        assert!(has_ready_receipt(&dir));
        let _ = fs::remove_dir_all(&dir);
    }
}
