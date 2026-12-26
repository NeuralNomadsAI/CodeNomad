//! Private local persistence for a native Remote Control paired device credential.
//!
//! Stores the HTTPS server origin, optional TLS pin and opaque device cookie value with private
//! file permissions so Android and desktop clients reconnect without repeating pairing on launch.
use codenomad_client::pairing::TlsPin;
use std::{
    fmt,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

const FILE_NAME: &str = "paired-device.json";
const MAX_BYTES: usize = 4096;
static WRITE_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct SavedPairing {
    pub server_origin: String,
    pub tls_pin: Option<TlsPin>,
    credential: String,
}

impl SavedPairing {
    pub(crate) fn new(
        server_origin: String,
        credential: String,
        tls_pin: Option<TlsPin>,
    ) -> Option<Self> {
        let server_origin = normalize_https_origin(&server_origin)?;
        if !codenomad_client::pairing::is_valid_device_credential(&credential) {
            return None;
        }
        Some(Self {
            server_origin,
            tls_pin,
            credential,
        })
    }

    pub(crate) fn credential(&self) -> &str {
        &self.credential
    }
}

impl fmt::Debug for SavedPairing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SavedPairing")
            .field("server_origin", &self.server_origin)
            .field("credential", &"[redacted]")
            .finish()
    }
}

pub(crate) fn normalize_https_origin(raw: &str) -> Option<String> {
    codenomad_client::pairing::normalize_https_origin(raw)
}

fn linked(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

fn plain(path: &Path, directory: bool) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta)
            if !linked(&meta)
                && if directory {
                    meta.is_dir()
                } else {
                    meta.is_file()
                } =>
        {
            Ok(())
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound && !directory => Ok(()),
        _ => Err(io::Error::other("invalid paired device storage path")),
    }
}

#[cfg(any(target_os = "android", test))]
fn parse_android_package(cmdline: &[u8]) -> Option<String> {
    let first = cmdline.split(|b| *b == 0).next()?;
    let text = std::str::from_utf8(first).ok()?.trim();
    if text.is_empty()
        || text.len() > 255
        || !text.contains('.')
        || text.contains("..")
        || !text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_'))
    {
        return None;
    }
    Some(text.to_owned())
}

#[cfg(any(target_os = "android", test))]
fn parse_android_user_id(status: &str) -> Option<u32> {
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("Uid:") {
            let uid: u32 = rest.split_whitespace().next()?.parse().ok()?;
            return Some(uid / 100_000);
        }
    }
    None
}

/// The app's private data directory on a phone.
#[cfg(mobile)]
pub(crate) fn mobile_app_data_dir() -> Option<PathBuf> {
    default_store_dir()
}

/// `Library/Application Support` of the app container (its `HOME`): private, backed up and kept
/// across updates.
#[cfg(target_os = "ios")]
fn default_store_dir() -> Option<PathBuf> {
    let library = PathBuf::from(std::env::var_os("HOME")?).join("Library");
    plain(&library, true).ok()?;
    let support = library.join("Application Support");
    fs::create_dir_all(&support).ok()?;
    plain(&support, true).ok()?;
    Some(support.join("codenomad-rune"))
}

#[cfg(target_os = "android")]
fn default_store_dir() -> Option<PathBuf> {
    let cmdline = fs::read("/proc/self/cmdline").ok()?;
    let package = parse_android_package(&cmdline)?;
    let user_id = fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|status| parse_android_user_id(&status))
        .unwrap_or(0);
    let primary = PathBuf::from(format!("/data/user/{user_id}/{package}"));
    let root = if plain(&primary, true).is_ok() {
        primary
    } else if user_id == 0 {
        let legacy = PathBuf::from(format!("/data/data/{package}"));
        if plain(&legacy, true).is_ok() {
            legacy
        } else {
            return None;
        }
    } else {
        return None;
    };
    Some(root.join("files").join("codenomad-rune"))
}

#[cfg(not(mobile))]
fn is_qualification_process() -> bool {
    cfg!(test)
        || std::env::args().any(|arg| {
            arg == "--snap"
                || arg.starts_with("--snap=")
                || arg == "--tree"
                || arg.starts_with("--tree=")
                || arg == "--scene"
                || arg.starts_with("--scene=")
                || arg == "--test-support-info"
                || arg.starts_with("--probe-")
                || arg.starts_with("--gallery-")
        })
}

#[cfg(not(mobile))]
fn default_store_dir() -> Option<PathBuf> {
    if is_qualification_process() {
        return None;
    }
    #[cfg(target_os = "windows")]
    {
        let local = crate::platform::setting("LOCALAPPDATA").map(PathBuf::from)?;
        local
            .is_absolute()
            .then(|| local.join("CodeNomad").join("rune"))
    }
    #[cfg(target_os = "macos")]
    {
        let home = crate::platform::setting("HOME").map(PathBuf::from)?;
        home.is_absolute()
            .then(|| home.join("Library/Application Support/CodeNomad/rune"))
    }
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        if let Some(xdg) = crate::platform::setting("XDG_DATA_HOME").map(PathBuf::from)
            && xdg.is_absolute()
        {
            return Some(xdg.join("codenomad-rune"));
        }
        let home = crate::platform::setting("HOME").map(PathBuf::from)?;
        home.is_absolute()
            .then(|| home.join(".local/share/codenomad-rune"))
    }
}

fn ensure_dir(dir: &Path) -> io::Result<()> {
    if !dir.is_absolute() {
        return Err(io::Error::other(
            "absolute paired device directory required",
        ));
    }
    fs::create_dir_all(dir)?;
    plain(dir, true)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

pub(crate) fn load_in(dir: &Path) -> Option<SavedPairing> {
    if !dir.is_absolute() || plain(dir, true).is_err() {
        return None;
    }
    let path = dir.join(FILE_NAME);
    plain(&path, false).ok()?;
    let file = File::open(path).ok()?;
    if file.metadata().ok()?.len() > MAX_BYTES as u64 {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > MAX_BYTES {
        return None;
    }
    let mut value: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    if value["version"].as_u64() != Some(1) {
        return None;
    }
    let origin = value["origin"].as_str()?.to_owned();
    let credential = value["credential"].as_str()?.to_owned();
    let tls_pin: Option<TlsPin> = serde_json::from_value(value["tlsPin"].take()).ok()?;
    if let (Some(pin), Some(key)) = (&tls_pin, value["tlsKey"].as_str()) {
        pin.learn(key);
    }
    SavedPairing::new(origin, credential, tls_pin)
}

// Lock a stable sibling: publishing a pairing replaces the data file itself.
fn mutation_lock(dir: &Path) -> io::Result<File> {
    let path = dir.join("paired-device.lock");
    plain(&path, false)?;
    let file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    file.lock()?;
    Ok(file)
}

pub(crate) fn save_in(dir: &Path, saved: &SavedPairing) -> io::Result<()> {
    ensure_dir(dir)?;
    let _lock = mutation_lock(dir)?;
    publish(dir, saved)
}

/// Replaces the data file; the caller holds [`mutation_lock`].
fn publish(dir: &Path, saved: &SavedPairing) -> io::Result<()> {
    // The credential names this device: a backup restored on another iPhone would share it. The
    // directory's mark covers every file in it, the temporary copy included.
    #[cfg(target_os = "ios")]
    codenomad_desktop_webview::ios_backup::exclude(dir).map_err(io::Error::other)?;
    let dest = dir.join(FILE_NAME);
    plain(&dest, false)?;
    let seq = WRITE_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = dir.join(format!("{FILE_NAME}.tmp.{}.{seq}", std::process::id()));
    plain(&tmp, false)?;
    let mut map = serde_json::Map::new();
    map.insert("version".into(), serde_json::Value::from(1u64));
    map.insert(
        "origin".into(),
        serde_json::Value::String(saved.server_origin.clone()),
    );
    map.insert(
        "credential".into(),
        serde_json::Value::String(saved.credential().to_owned()),
    );
    if let Some(pin) = &saved.tls_pin {
        map.insert(
            "tlsPin".into(),
            serde_json::Value::String(pin.as_str().to_owned()),
        );
        if let Some(key) = pin.key() {
            map.insert("tlsKey".into(), serde_json::Value::String(key.to_owned()));
        }
    }
    let payload = serde_json::to_vec(&serde_json::Value::Object(map)).map_err(io::Error::other)?;
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let write_result = (|| -> io::Result<()> {
        let mut file = opts.open(&tmp)?;
        file.write_all(&payload)?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(err) = write_result {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    if let Err(err) = fs::rename(&tmp, &dest) {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(())
}

/// Keeps the server key a verified connection taught, when the stored one differs; a pairing
/// changed or removed meanwhile is left alone.
pub(crate) fn remember_key(override_dir: Option<&Path>, verified: &SavedPairing) -> io::Result<()> {
    let Some(key) = verified.tls_pin.as_ref().and_then(TlsPin::key) else {
        return Ok(());
    };
    let Some(dir) = resolve_dir(override_dir) else {
        return Ok(());
    };
    plain(&dir, true)?;
    let _lock = mutation_lock(&dir)?;
    let differs = load_in(&dir).is_some_and(|stored| {
        &stored == verified && stored.tls_pin.and_then(|pin| pin.key()).as_ref() != Some(&key)
    });
    if differs {
        publish(&dir, verified)?;
    }
    Ok(())
}

fn clear_in(dir: &Path, expected: &SavedPairing) -> io::Result<()> {
    if !dir.is_absolute() {
        return Ok(());
    }
    plain(dir, true)?;
    let _lock = mutation_lock(dir)?;
    if load_in(dir).as_ref() != Some(expected) {
        return Ok(());
    }
    let path = dir.join(FILE_NAME);
    plain(&path, false)?;
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

/// Where the credential lives. On iOS it has a directory of its own, kept out of backups, apart
/// from the app's other data.
fn default_pairing_dir() -> Option<PathBuf> {
    #[cfg(target_os = "ios")]
    return default_store_dir().map(|dir| dir.join("pairing"));
    #[cfg(not(target_os = "ios"))]
    default_store_dir()
}

fn resolve_dir(override_dir: Option<&Path>) -> Option<PathBuf> {
    override_dir
        .map(Path::to_path_buf)
        .or_else(default_pairing_dir)
}

/// Moves a credential saved beside the app's other data, which backups copy, into the pairing
/// directory; a newer one already there wins.
#[cfg(target_os = "ios")]
fn migrate_ios_credential(dir: &Path) {
    let Some(legacy) = default_store_dir() else {
        return;
    };
    if !legacy.is_absolute() || plain(&legacy, true).is_err() {
        return;
    }
    // An interrupted save there can leave a temporary copy holding the credential.
    if let Ok(entries) = fs::read_dir(&legacy) {
        let prefix = format!("{FILE_NAME}.tmp.");
        for entry in entries.flatten() {
            if entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.starts_with(&prefix))
            {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
    let Some(saved) = load_in(&legacy) else {
        return;
    };
    let moved = match fs::symlink_metadata(dir.join(FILE_NAME)) {
        Ok(_) => load_in(dir).is_some(),
        Err(err) if err.kind() == io::ErrorKind::NotFound => save_in(dir, &saved).is_ok(),
        Err(_) => false,
    };
    if moved {
        let _ = clear_in(&legacy, &saved);
    }
}

pub(crate) fn load(override_dir: Option<&Path>) -> Option<SavedPairing> {
    let dir = resolve_dir(override_dir)?;
    #[cfg(target_os = "ios")]
    if override_dir.is_none() {
        migrate_ios_credential(&dir);
    }
    load_in(&dir)
}

pub(crate) fn load_for_origin(
    override_dir: Option<&Path>,
    raw_address: &str,
) -> Option<SavedPairing> {
    let target = normalize_https_origin(raw_address)?;
    let saved = load(override_dir)?;
    (saved.server_origin == target).then_some(saved)
}

pub(crate) fn save(override_dir: Option<&Path>, saved: &SavedPairing) -> io::Result<()> {
    let Some(dir) = resolve_dir(override_dir) else {
        return Ok(());
    };
    save_in(&dir, saved)
}

pub(crate) fn clear(override_dir: Option<&Path>, expected: &SavedPairing) -> io::Result<()> {
    let Some(dir) = resolve_dir(override_dir) else {
        return Ok(());
    };
    let cleared = clear_in(&dir, expected);
    #[cfg(target_os = "ios")]
    if override_dir.is_none()
        && let Some(legacy) = default_store_dir()
    {
        return cleared.and(clear_in(&legacy, expected));
    }
    cleared
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(PathBuf);
    impl TempDir {
        fn new() -> Self {
            let seq = WRITE_SEQ.fetch_add(1, Ordering::Relaxed);
            let dir =
                std::env::temp_dir().join(format!("cn-paired-device-{}-{seq}", std::process::id()));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn round_trip_origin_match_clear_and_redacted_debug() {
        let temp = TempDir::new();
        let saved = SavedPairing::new(
            "https://codenomad-test.opentunnel.xyz/".into(),
            "secretDeviceToken_0123456789_abcdef".into(),
            Some("a".repeat(64).try_into().unwrap()),
        )
        .expect("valid pairing");
        assert_eq!(saved.server_origin, "https://codenomad-test.opentunnel.xyz");
        assert!(!format!("{saved:?}").contains("secretDeviceToken"));

        save(Some(&temp.0), &saved).unwrap();
        let loaded = load(Some(&temp.0)).expect("loaded");
        assert_eq!(loaded, saved);
        assert_eq!(
            load_for_origin(Some(&temp.0), "https://codenomad-test.opentunnel.xyz"),
            Some(saved.clone())
        );
        assert_eq!(
            load_for_origin(Some(&temp.0), "https://other.opentunnel.xyz"),
            None
        );
        assert_eq!(
            load_for_origin(Some(&temp.0), "http://codenomad-test.opentunnel.xyz"),
            None
        );

        clear(Some(&temp.0), &saved).unwrap();
        assert_eq!(load(Some(&temp.0)), None);
    }

    #[test]
    fn a_learned_key_survives_a_restart_and_older_files_load() {
        let temp = TempDir::new();
        let pin = TlsPin::try_from("a".repeat(64)).unwrap();
        let saved = SavedPairing::new(
            "https://192.168.1.20:9898".into(),
            "secretDeviceToken_0123456789_abcdef".into(),
            Some(pin.clone()),
        )
        .unwrap();
        save(Some(&temp.0), &saved).unwrap();
        let key_of = |dir: &Path| load(Some(dir)).and_then(|saved| saved.tls_pin?.key());
        assert_eq!(key_of(&temp.0), None);
        pin.learn(&"b".repeat(64));
        remember_key(Some(&temp.0), &saved).unwrap();
        assert_eq!(key_of(&temp.0), Some("b".repeat(64)));
        // The same key writes nothing; a wrong or null stored one is replaced.
        let file = temp.0.join(FILE_NAME);
        let written = fs::read_to_string(&file).unwrap();
        let spaced = format!("{written}\n");
        fs::write(&file, &spaced).unwrap();
        remember_key(Some(&temp.0), &saved).unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), spaced);
        for stored in [format!("\"{}\"", "c".repeat(64)), "null".to_owned()] {
            let wrong = written.replace(&format!("\"{}\"", "b".repeat(64)), &stored);
            assert_ne!(wrong, written);
            fs::write(&file, wrong).unwrap();
            remember_key(Some(&temp.0), &saved).unwrap();
            assert_eq!(key_of(&temp.0), Some("b".repeat(64)));
        }
        // A pairing removed meanwhile stays removed.
        clear(Some(&temp.0), &saved).unwrap();
        remember_key(Some(&temp.0), &saved).unwrap();
        assert_eq!(load(Some(&temp.0)), None);
    }

    #[test]
    fn rejects_non_https_and_bad_tokens_and_parses_android_proc_metadata() {
        assert!(
            SavedPairing::new("http://127.0.0.1:9898".into(), "valid_token".into(), None).is_none()
        );
        assert!(
            SavedPairing::new(
                "https://codenomad-test.opentunnel.xyz".into(),
                "bad;token".into(),
                None,
            )
            .is_none()
        );
        assert_eq!(
            parse_android_package(b"ai.neuralnomads.codenomad.rune\0extra"),
            Some("ai.neuralnomads.codenomad.rune".into())
        );
        assert_eq!(parse_android_package(b"../escape\0"), None);
        assert_eq!(
            parse_android_user_id("Name:\tmain\nUid:\t10245\t10245\t10245\t10245\n"),
            Some(0)
        );
        assert_eq!(
            parse_android_user_id("Uid:\t1010245\t1010245\t1010245\t1010245\n"),
            Some(10)
        );
    }
}
