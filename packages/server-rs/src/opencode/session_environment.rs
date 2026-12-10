use crate::{Error, error, opencode::Endpoint};
use axum::http::StatusCode as Status;
use serde::de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock, Weak,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, SystemTime},
};

const MAX_CONFIG_ENTRIES: usize = 32;
const MAX_APPLIED_ENTRIES: usize = 1024;
const RACY_MTIME_WINDOW: Duration = Duration::from_millis(50);

#[derive(Clone, Debug, PartialEq, Eq)]
struct FileStamp {
    mtime: Option<SystemTime>,
    len: u64,
    #[cfg(unix)]
    identity: (u64, u64, i64, i64),
    #[cfg(not(unix))]
    identity: (u64, u64, u64, u32),
}

#[derive(Clone)]
struct CachedConfig {
    stamp: FileStamp,
    fixture: bool,
    content_hash: [u8; 32],
    configured: Vec<(String, String)>,
    secure: BTreeSet<String>,
    last_used: u64,
}

#[derive(Default)]
struct ConfigCache {
    clock: u64,
    entries: HashMap<PathBuf, CachedConfig>,
}

impl ConfigCache {
    fn next_tick(&mut self) -> u64 {
        self.clock = self.clock.wrapping_add(1);
        self.clock
    }

    fn get(&mut self, path: &Path, fixture: bool, stamp: &FileStamp) -> Option<CachedConfig> {
        let tick = self.next_tick();
        let entry = self.entries.get_mut(path)?;
        if entry.fixture == fixture && entry.stamp == *stamp {
            entry.last_used = tick;
            Some(entry.clone())
        } else {
            None
        }
    }

    fn insert(
        &mut self,
        path: PathBuf,
        stamp: FileStamp,
        fixture: bool,
        content_hash: [u8; 32],
        configured: Vec<(String, String)>,
        secure: BTreeSet<String>,
    ) {
        let tick = self.next_tick();
        if !self.entries.contains_key(&path) && self.entries.len() >= MAX_CONFIG_ENTRIES {
            if let Some(oldest) =
                self.entries.iter().min_by_key(|(_, entry)| entry.last_used).map(|(key, _)| key.clone())
            {
                self.entries.remove(&oldest);
            }
        }
        self.entries.insert(path, CachedConfig { stamp, fixture, content_hash, configured, secure, last_used: tick });
    }

    fn evict(&mut self, path: &Path) {
        self.entries.remove(path);
    }
}

fn config_cache() -> &'static Mutex<ConfigCache> {
    static CACHE: OnceLock<Mutex<ConfigCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(ConfigCache::default()))
}

struct AppliedEntry {
    endpoint: Weak<Endpoint>,
    hash: Option<[u8; 32]>,
    generation: u64,
    last_used: u64,
}

#[derive(Default)]
struct AppliedCache {
    clock: u64,
    generation: u64,
    entries: HashMap<(usize, String, String), AppliedEntry>,
}

impl AppliedCache {
    fn next_tick(&mut self) -> u64 {
        self.clock = self.clock.wrapping_add(1);
        self.clock
    }

    fn prune_and_cap(&mut self, cap: usize) {
        self.entries.retain(|_, entry| entry.endpoint.strong_count() > 0);
        while self.entries.len() >= cap {
            let Some(oldest) = self.entries.iter().min_by_key(|(_, entry)| entry.last_used).map(|(key, _)| key.clone())
            else {
                break;
            };
            self.entries.remove(&oldest);
        }
    }
}

fn applied_cache() -> &'static Mutex<AppliedCache> {
    static APPLIED: OnceLock<Mutex<AppliedCache>> = OnceLock::new();
    APPLIED.get_or_init(|| Mutex::new(AppliedCache::default()))
}

#[cfg(test)]
static PARSE_COUNT: AtomicU64 = AtomicU64::new(0);

#[cfg(test)]
pub(crate) fn test_parse_count() -> u64 {
    PARSE_COUNT.load(Ordering::Relaxed)
}

#[track_caller]
pub(super) fn unavailable() -> Error {
    error(Status::BAD_GATEWAY, "session_environment_failed")
}

pub(super) fn payload_hash(variables: &BTreeMap<String, String>) -> [u8; 32] {
    let mut hasher = Sha256::new();
    for (key, value) in variables {
        hasher.update((key.len() as u64).to_le_bytes());
        hasher.update(key.as_bytes());
        hasher.update((value.len() as u64).to_le_bytes());
        hasher.update(value.as_bytes());
    }
    hasher.finalize().into()
}

pub(super) fn is_applied(endpoint: &Arc<Endpoint>, session: &str, directory: &str, hash: &[u8; 32]) -> bool {
    let mut cache = applied_cache().lock().unwrap_or_else(|e| e.into_inner());
    let key = (Arc::as_ptr(endpoint) as usize, session.to_owned(), directory.to_owned());
    let tick = cache.next_tick();
    let Some(entry) = cache.entries.get_mut(&key) else {
        return false;
    };
    let same_endpoint = entry.endpoint.upgrade().is_some_and(|live| Arc::ptr_eq(&live, endpoint));
    if !same_endpoint {
        cache.entries.remove(&key);
        return false;
    }
    if entry.hash.as_ref() == Some(hash) {
        entry.last_used = tick;
        true
    } else {
        false
    }
}

pub(super) fn begin_apply(endpoint: &Arc<Endpoint>, session: &str, directory: &str) -> u64 {
    let mut cache = applied_cache().lock().unwrap_or_else(|e| e.into_inner());
    let key = (Arc::as_ptr(endpoint) as usize, session.to_owned(), directory.to_owned());
    cache.generation = cache.generation.wrapping_add(1);
    let generation = cache.generation;
    let tick = cache.next_tick();
    if !cache.entries.contains_key(&key) {
        cache.prune_and_cap(MAX_APPLIED_ENTRIES);
    }
    cache
        .entries
        .insert(key, AppliedEntry { endpoint: Arc::downgrade(endpoint), hash: None, generation, last_used: tick });
    generation
}

pub(super) fn finish_apply(endpoint: &Arc<Endpoint>, session: &str, directory: &str, hash: [u8; 32], generation: u64) {
    let mut cache = applied_cache().lock().unwrap_or_else(|e| e.into_inner());
    let key = (Arc::as_ptr(endpoint) as usize, session.to_owned(), directory.to_owned());
    let tick = cache.next_tick();
    if let Some(entry) = cache.entries.get_mut(&key) {
        let same_endpoint = entry.endpoint.upgrade().is_some_and(|live| Arc::ptr_eq(&live, endpoint));
        if same_endpoint && entry.generation == generation {
            entry.hash = Some(hash);
            entry.last_used = tick;
        } else if same_endpoint {
            // A concurrent PUT overlapped this one; leave the final daemon state uncached.
            entry.hash = None;
        } else {
            cache.entries.remove(&key);
        }
    }
}

pub(super) fn fail_apply(endpoint: &Arc<Endpoint>, session: &str, directory: &str, generation: u64) {
    let mut cache = applied_cache().lock().unwrap_or_else(|e| e.into_inner());
    let key = (Arc::as_ptr(endpoint) as usize, session.to_owned(), directory.to_owned());
    if let Some(entry) = cache.entries.get(&key) {
        let same_endpoint = entry.endpoint.upgrade().is_some_and(|live| Arc::ptr_eq(&live, endpoint));
        if !same_endpoint || entry.generation == generation {
            cache.entries.remove(&key);
        }
    }
}

pub(super) async fn snapshot(file: PathBuf) -> Result<BTreeMap<String, String>, Error> {
    tokio::time::timeout(Duration::from_secs(2), tokio::task::spawn_blocking(move || read(&file)))
        .await
        .ok()
        .and_then(Result::ok)
        .flatten()
        .ok_or_else(|| unavailable())
}

fn file_stamp(handle: &fs::File, stat: &fs::Metadata) -> Option<FileStamp> {
    let mtime = stat.modified().ok();
    let len = stat.len();
    #[cfg(unix)]
    let identity = {
        use std::os::unix::fs::MetadataExt;
        (stat.dev(), stat.ino(), stat.ctime(), stat.ctime_nsec())
    };
    #[cfg(not(unix))]
    let identity = {
        use std::hash::{DefaultHasher, Hash, Hasher};
        use std::os::windows::fs::MetadataExt;
        let mut hasher = DefaultHasher::new();
        same_file::Handle::from_file(handle.try_clone().ok()?).ok()?.hash(&mut hasher);
        (hasher.finish(), stat.creation_time(), stat.last_write_time(), stat.file_attributes())
    };
    Some(FileStamp { mtime, len, identity })
}

fn mtime_settled(mtime: Option<SystemTime>) -> bool {
    let Some(mtime) = mtime else { return false };
    SystemTime::now().duration_since(mtime).is_ok_and(|age| age >= RACY_MTIME_WINDOW)
}

fn valid_env_entry(key: &str, value: &str) -> bool {
    !key.is_empty() && !key.contains(['=', '\0']) && !value.contains('\0')
}

fn read(file: &Path) -> Option<BTreeMap<String, String>> {
    const LIMIT: u64 = 1024 * 1024;
    let fixture = crate::bench::fixture_root();
    let fixture_active = fixture.is_some();
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let (configured, secure) = match options.open(file) {
        Ok(handle) => {
            let Some(stat) = handle.metadata().ok() else {
                config_cache().lock().unwrap_or_else(|e| e.into_inner()).evict(file);
                return None;
            };
            if !stat.is_file() || stat.len() > LIMIT {
                config_cache().lock().unwrap_or_else(|e| e.into_inner()).evict(file);
                return None;
            }
            let stamp = file_stamp(&handle, &stat);
            let cached = stamp
                .as_ref()
                .and_then(|s| config_cache().lock().unwrap_or_else(|e| e.into_inner()).get(file, fixture_active, s));
            if let Some(hit) = &cached
                && mtime_settled(hit.stamp.mtime)
            {
                (hit.configured.clone(), hit.secure.clone())
            } else {
                let mut input = Vec::new();
                if handle.take(LIMIT + 1).read_to_end(&mut input).is_err() || input.len() as u64 > LIMIT {
                    config_cache().lock().unwrap_or_else(|e| e.into_inner()).evict(file);
                    return None;
                }
                let content_hash: [u8; 32] = Sha256::digest(&input).into();
                if let Some(hit) = cached
                    && hit.content_hash == content_hash
                {
                    (hit.configured, hit.secure)
                } else {
                    let Some((configured, secure)) = parse_config(&input, fixture_active) else {
                        config_cache().lock().unwrap_or_else(|e| e.into_inner()).evict(file);
                        return None;
                    };
                    if let Some(stamp) = stamp {
                        config_cache().lock().unwrap_or_else(|e| e.into_inner()).insert(
                            file.to_path_buf(),
                            stamp,
                            fixture_active,
                            content_hash,
                            configured.clone(),
                            secure.clone(),
                        );
                    }
                    (configured, secure)
                }
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound && absent(file) => {
            config_cache().lock().unwrap_or_else(|e| e.into_inner()).evict(file);
            (Vec::new(), BTreeSet::new())
        }
        Err(_) => {
            config_cache().lock().unwrap_or_else(|e| e.into_inner()).evict(file);
            return None;
        }
    };
    variables(configured, fixture, &secure)
}

fn parse_config(input: &[u8], fixture_active: bool) -> Option<(Vec<(String, String)>, BTreeSet<String>)> {
    const LIMIT: u64 = 1024 * 1024;
    #[cfg(test)]
    PARSE_COUNT.fetch_add(1, Ordering::Relaxed);
    let text = std::str::from_utf8(input).ok()?;
    // Bound both absolute materialization and amplification of short alias-heavy input.
    let mut expanded = (4 * LIMIT as usize).min(input.len().saturating_mul(24).saturating_add(256));
    let Value::Object(mut document) =
        Limited(&mut expanded, text).deserialize(serde_norway::Deserializer::from_str(text)).ok()?
    else {
        return None;
    };
    if document.contains_key("preferences") {
        return None;
    }
    let mut secure = BTreeSet::new();
    let current = match document.remove("server") {
        None => None,
        Some(Value::Object(mut owner)) => {
            if fixture_active && let Some(Value::Array(keys)) = owner.remove("secureEnvVars") {
                secure.extend(keys.iter().filter_map(Value::as_str).map(str::to_uppercase));
            }
            owner.remove("environmentVariables")
        }
        _ => return None,
    };
    let vars = match current {
        None => serde_json::Map::new(),
        Some(Value::Object(vars)) => vars,
        _ => return None,
    };
    let mut configured = Vec::with_capacity(vars.len());
    for (key, value) in vars {
        let Value::String(value) = value else { return None };
        if !valid_env_entry(&key, &value) {
            return None;
        }
        configured.push((key, value));
    }
    Some((configured, secure))
}

fn variables(
    configured: Vec<(String, String)>,
    fixture: Option<&Path>,
    secure: &BTreeSet<String>,
) -> Option<BTreeMap<String, String>> {
    let mut snapshot = BTreeMap::new();
    let mut put = |key: String, value: String| {
        let upper = key.to_ascii_uppercase();
        const PRIVATE: &str = "OPENCODE_PASSWORD OPENCODE_SERVER_PASSWORD CODENOMAD_SERVER_PASSWORD \
            CODENOMAD_AUTOMATION_BRIDGE_TOKEN CODENOMAD_BOOTSTRAP_TOKEN OPENCODE_DB XDG_STATE_HOME OPENCODE_CONFIG_CONTENT";
        if !upper.starts_with("CNRS_") && !PRIVATE.split(' ').any(|name| name == upper) {
            snapshot.insert(if cfg!(windows) { upper } else { key.clone() }, (key, value));
        }
    };
    let environment = fixture.map_or_else(|| std::env::vars_os().collect(), crate::bench::session_environment);
    for (key, value) in environment {
        if let (Ok(key), Ok(value)) = (key.into_string(), value.into_string())
            && valid_env_entry(&key, &value)
        {
            put(key, value);
        }
    }
    for (key, value) in configured {
        if !valid_env_entry(&key, &value) {
            return None;
        }
        if fixture.is_some()
            && (!crate::bench::allows_fixture_session_override(&key) || secure.contains(&key.to_uppercase()))
        {
            continue;
        }
        put(key, value);
    }
    Some(snapshot.into_values().collect())
}

/// Debit every expanded object entry, sequence element and string before collecting it.
struct Limited<'a, 'de>(&'a mut usize, &'de str);
impl Limited<'_, '_> {
    fn take<E: de::Error>(&mut self, n: usize) -> Result<(), E> {
        *self.0 = self.0.checked_sub(n).ok_or_else(|| E::custom("Expanded environment document too large"))?;
        Ok(())
    }
}
impl<'de> DeserializeSeed<'de> for Limited<'_, 'de> {
    type Value = Value;
    fn deserialize<D: de::Deserializer<'de>>(mut self, input: D) -> Result<Value, D::Error> {
        self.take(64)?;
        input.deserialize_any(self)
    }
}
impl<'de> Visitor<'de> for Limited<'_, 'de> {
    type Value = Value;
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("bounded config data")
    }
    fn visit_str<E: de::Error>(mut self, value: &str) -> Result<Value, E> {
        self.take(value.len())?;
        Ok(value.into())
    }
    fn visit_borrowed_str<E: de::Error>(self, value: &'de str) -> Result<Value, E> {
        if crate::settings::document::non_string_scalar(self.1, value).is_some() {
            return Ok(Value::Null);
        }
        self.visit_str(value)
    }
    fn visit_bool<E: de::Error>(self, value: bool) -> Result<Value, E> {
        Ok(value.into())
    }
    fn visit_i64<E: de::Error>(self, value: i64) -> Result<Value, E> {
        Ok(value.into())
    }
    fn visit_u64<E: de::Error>(self, value: u64) -> Result<Value, E> {
        Ok(value.into())
    }
    fn visit_f64<E: de::Error>(self, value: f64) -> Result<Value, E> {
        Ok(value.into())
    }
    fn visit_unit<E: de::Error>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_seq<S: SeqAccess<'de>>(self, mut input: S) -> Result<Value, S::Error> {
        let mut result = Vec::new();
        while let Some(value) = input.next_element_seed(Limited(self.0, self.1))? {
            result.push(value);
        }
        Ok(Value::Array(result))
    }
    fn visit_map<M: MapAccess<'de>>(self, mut input: M) -> Result<Value, M::Error> {
        let mut result = serde_json::Map::new();
        while let Some(key) = input.next_key_seed(Limited(self.0, self.1))? {
            let Value::String(key) = key else { return Err(de::Error::custom("Invalid config key")) };
            let value = input.next_value_seed(Limited(self.0, self.1))?;
            if result.insert(key, value).is_some() {
                return Err(de::Error::custom("Duplicate config key"));
            }
        }
        Ok(Value::Object(result))
    }
}

fn absent(path: &Path) -> bool {
    for ancestor in path.ancestors() {
        match fs::symlink_metadata(ancestor) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Ok(_) => return ancestor != path && fs::metadata(ancestor).is_ok_and(|meta| meta.is_dir()),
            Err(_) => return false,
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fresh_profile_overrides_do_not_materialize_large_aliases() {
        let dir = crate::shared::test_dir("command-env");
        std::fs::create_dir_all(&dir).unwrap();
        let config = dir.join("config.yaml");
        fs::write(&config, "server: {environmentVariables: {CNOMAD_TEST_COMMAND: first, OPENCODE_DB: private}}\n")
            .unwrap();
        let first = read(&config).unwrap();
        assert_eq!(first["CNOMAD_TEST_COMMAND"], "first");
        assert!(!first.contains_key("OPENCODE_DB"));
        fs::write(&config, "server: {environmentVariables: {CNOMAD_TEST_COMMAND: second}}\n").unwrap();
        assert_eq!(read(&config).unwrap()["CNOMAD_TEST_COMMAND"], "second");
        fs::write(&config, "preferences: {environmentVariables: {CNOMAD_TEST_COMMAND: profile}}\n").unwrap();
        assert!(read(&config).is_none());
        fs::write(&config, "server: {environmentVariables: {CNOMAD_TEST_COMMAND: 0012}}\n").unwrap();
        assert!(read(&config).is_none());
        fs::write(&config, "server: {environmentVariables: {CNOMAD_TEST_COMMAND: '0012'}}\n").unwrap();
        assert_eq!(read(&config).unwrap()["CNOMAD_TEST_COMMAND"], "0012");
        let text = format!(
            "scalar: &large {}\nrepeated: [{}*large]\nserver: {{}}\n",
            "x".repeat(80_000),
            "*large, ".repeat(60)
        );
        assert!(text.len() < 1024 * 1024);
        fs::write(&config, text).unwrap();
        assert!(read(&config).is_none());
        fs::write(&config,
            "a: &a [secret-value]\nb: &b [*a, *a, *a, *a, *a, *a, *a, *a, *a, *a]\nc: [*b, *b, *b, *b, *b, *b, *b, *b, *b, *b]\nserver: {}\n"
        ).unwrap();
        assert!(read(&config).is_none());
        fs::remove_file(&config).unwrap();
        fs::remove_dir(&dir).unwrap();
    }

    #[test]
    fn config_parse_cache_reuses_unchanged_yaml_and_reloads_on_same_length_edit_or_error() {
        let dir = crate::shared::test_dir("env-parse-cache");
        std::fs::create_dir_all(&dir).unwrap();
        let config = dir.join("config.yaml");
        fs::write(&config, "server: {environmentVariables: {CNOMAD_CACHE_K: aaaa}}\n").unwrap();

        let before = test_parse_count();
        let first = read(&config).unwrap();
        assert_eq!(first["CNOMAD_CACHE_K"], "aaaa");
        let after_first = test_parse_count();
        assert!(after_first > before, "first read must parse config.yaml");

        // Second immediate read (even inside racy mtime window): 0 YAML re-parses.
        let second = read(&config).unwrap();
        assert_eq!(second["CNOMAD_CACHE_K"], "aaaa");
        assert_eq!(test_parse_count(), after_first, "unchanged config.yaml must not re-parse");

        // Same-length immediate overwrite: must immediately re-parse and reflect new value.
        fs::write(&config, "server: {environmentVariables: {CNOMAD_CACHE_K: bbbb}}\n").unwrap();
        let third = read(&config).unwrap();
        assert_eq!(third["CNOMAD_CACHE_K"], "bbbb");
        let after_third = test_parse_count();
        assert!(after_third > after_first, "modified config.yaml must re-parse immediately");

        // Corrupt file fails closed and evicts cache.
        fs::write(&config, "server: [unclosed\n").unwrap();
        assert!(read(&config).is_none());

        // Deleting config restores inherited environment cleanly.
        fs::remove_file(&config).unwrap();
        let inherited = read(&config).unwrap();
        assert!(!inherited.contains_key("CNOMAD_CACHE_K"));
        fs::remove_dir(&dir).unwrap();
    }

    #[test]
    fn applied_environment_cache_tracks_payload_endpoint_session_directory_and_failures() {
        let ep1 = Arc::new(Endpoint {
            url: reqwest::Url::parse("http://127.0.0.1:10001/").unwrap(),
            password: "p1".into(),
            version: String::new(),
            pid: 1,
        });
        let ep2 = Arc::new(Endpoint {
            url: reqwest::Url::parse("http://127.0.0.1:10002/").unwrap(),
            password: "p2".into(),
            version: String::new(),
            pid: 2,
        });
        let mut vars_a = BTreeMap::new();
        vars_a.insert("K".into(), "1".into());
        let mut vars_b = BTreeMap::new();
        vars_b.insert("K".into(), "2".into());
        let hash_a = payload_hash(&vars_a);
        let hash_b = payload_hash(&vars_b);
        assert_ne!(hash_a, hash_b);

        assert!(!is_applied(&ep1, "ses_1", "/repo/a", &hash_a));
        let gen1 = begin_apply(&ep1, "ses_1", "/repo/a");
        finish_apply(&ep1, "ses_1", "/repo/a", hash_a, gen1);
        assert!(is_applied(&ep1, "ses_1", "/repo/a", &hash_a));
        // Payload change, session change, worktree/directory change, or endpoint change must miss.
        assert!(!is_applied(&ep1, "ses_1", "/repo/a", &hash_b));
        assert!(!is_applied(&ep1, "ses_2", "/repo/a", &hash_a));
        assert!(!is_applied(&ep1, "ses_1", "/repo/b", &hash_a));
        assert!(!is_applied(&ep2, "ses_1", "/repo/a", &hash_a));

        // Failed update must evict any previously applied hash.
        let gen2 = begin_apply(&ep1, "ses_1", "/repo/a");
        fail_apply(&ep1, "ses_1", "/repo/a", gen2);
        assert!(!is_applied(&ep1, "ses_1", "/repo/a", &hash_a));

        // Overlapping concurrent apply: stale completion must not overwrite newer state.
        let gen_old = begin_apply(&ep1, "ses_1", "/repo/a");
        let gen_new = begin_apply(&ep1, "ses_1", "/repo/a");
        finish_apply(&ep1, "ses_1", "/repo/a", hash_b, gen_new);
        assert!(is_applied(&ep1, "ses_1", "/repo/a", &hash_b));
        finish_apply(&ep1, "ses_1", "/repo/a", hash_a, gen_old);
        assert!(!is_applied(&ep1, "ses_1", "/repo/a", &hash_a));
        assert!(!is_applied(&ep1, "ses_1", "/repo/a", &hash_b));
    }
}
