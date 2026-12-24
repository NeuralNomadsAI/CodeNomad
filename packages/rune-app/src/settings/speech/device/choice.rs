//! Desktop `choice.json` persistence, revision UUIDs, and stale-safe selection locking.
use super::{DeviceEngine, user_data_base};
use std::{
    collections::hash_map::RandomState,
    fs::{self, File, OpenOptions},
    hash::{BuildHasher, Hasher},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const LOCK_FILENAME: &str = "choices.lock";
const LOCK_STALE: Duration = Duration::from_secs(15);
const MAX_CHOICE_BYTES: u64 = 257;

pub(super) fn choice_file_path() -> Option<PathBuf> {
    Some(user_data_base()?.join("device-speech").join("choice.json"))
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct ChoicePreference {
    pub(super) engine: Option<DeviceEngine>,
    pub(super) revision: String,
}

pub(super) fn valid_revision_id(revision: &str) -> bool {
    revision.len() == 36
        && revision
            .bytes()
            .all(|b| matches!(b, b'a'..=b'f' | b'0'..=b'9' | b'-'))
}

pub(super) fn generate_uuid_v4() -> String {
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

pub(super) struct SelectionLock {
    path: PathBuf,
    token: String,
}

impl SelectionLock {
    pub(super) fn acquire(directory: &Path, now: SystemTime) -> std::io::Result<Self> {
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

pub(super) fn read_choice_preference(path: &Path) -> std::io::Result<ChoicePreference> {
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
    // `system` also named the removed SAPI engine, saved without this mark.
    let marked = value.get("systemDictation") == Some(&serde_json::Value::Bool(true));
    Ok(ChoicePreference {
        engine: DeviceEngine::parse(engine_str)
            .filter(|engine| marked || *engine != DeviceEngine::System),
        revision: revision.to_owned(),
    })
}

pub(super) fn write_choice_preference(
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
    let mut body = serde_json::json!({
        "version": 1,
        "engine": engine.as_str(),
        "revision": revision,
    });
    if engine == DeviceEngine::System {
        body["systemDictation"] = true.into();
    }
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
