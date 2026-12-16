use crate::{Error, error};
use axum::http::StatusCode as Status;
use serde::de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::Duration,
};

const MAX_CONFIG_ENTRIES: usize = 32;

#[derive(Clone)]
struct ParsedConfig {
    configured: Vec<(String, String)>,
    secure: BTreeSet<String>,
    memory_enabled: bool,
    provider_auto_select: bool,
}

#[derive(Clone)]
struct CachedConfig {
    parsed: ParsedConfig,
    last_used: u64,
}

#[derive(Default)]
struct ConfigCache {
    clock: u64,
    entries: HashMap<([u8; 32], bool), CachedConfig>,
}

impl ConfigCache {
    fn next_tick(&mut self) -> u64 {
        self.clock = self.clock.wrapping_add(1);
        self.clock
    }

    fn get(&mut self, content_hash: [u8; 32], fixture: bool) -> Option<ParsedConfig> {
        let tick = self.next_tick();
        let entry = self.entries.get_mut(&(content_hash, fixture))?;
        entry.last_used = tick;
        Some(entry.parsed.clone())
    }

    fn insert(&mut self, content_hash: [u8; 32], fixture: bool, parsed: ParsedConfig) {
        let tick = self.next_tick();
        let key = (content_hash, fixture);
        if !self.entries.contains_key(&key)
            && self.entries.len() >= MAX_CONFIG_ENTRIES
            && let Some(oldest) = self.entries.iter().min_by_key(|(_, entry)| entry.last_used).map(|(k, _)| *k)
        {
            self.entries.remove(&oldest);
        }
        self.entries.insert(key, CachedConfig { parsed, last_used: tick });
    }
}

fn config_cache() -> &'static Mutex<ConfigCache> {
    static CACHE: OnceLock<Mutex<ConfigCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(ConfigCache::default()))
}

#[cfg(test)]
fn parse_counts() -> &'static Mutex<HashMap<[u8; 32], u64>> {
    static COUNTS: OnceLock<Mutex<HashMap<[u8; 32], u64>>> = OnceLock::new();
    COUNTS.get_or_init(|| Mutex::new(HashMap::new()))
}

#[cfg(test)]
pub(crate) fn test_parse_count_for(bytes: &[u8]) -> u64 {
    let hash: [u8; 32] = Sha256::digest(bytes).into();
    parse_counts().lock().unwrap_or_else(|e| e.into_inner()).get(&hash).copied().unwrap_or(0)
}

#[track_caller]
pub(super) fn unavailable() -> Error {
    error(Status::BAD_GATEWAY, "session_environment_failed")
}

pub(super) struct Snapshot {
    pub(super) variables: BTreeMap<String, String>,
    pub(super) memory_enabled: bool,
    pub(super) provider_auto_select: bool,
}

pub(super) struct PendingSnapshot {
    started: tokio::time::Instant,
    handle: Option<tokio::task::JoinHandle<Option<Snapshot>>>,
}

pub(super) fn start_snapshot(file: PathBuf) -> PendingSnapshot {
    PendingSnapshot {
        started: tokio::time::Instant::now(),
        handle: Some(tokio::task::spawn_blocking(move || read_snapshot(&file))),
    }
}

impl PendingSnapshot {
    pub(super) async fn finish(mut self) -> Result<Snapshot, Error> {
        let handle = self.handle.take().ok_or_else(unavailable)?;
        let deadline = self.started + Duration::from_secs(2);
        tokio::time::timeout_at(deadline, handle).await.ok().and_then(Result::ok).flatten().ok_or_else(unavailable)
    }
}

impl Drop for PendingSnapshot {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            handle.abort();
        }
    }
}

fn valid_env_entry(key: &str, value: &str) -> bool {
    !key.is_empty() && !key.contains(['=', '\0']) && !value.contains('\0')
}

#[cfg(test)]
fn read(file: &Path) -> Option<BTreeMap<String, String>> {
    read_snapshot(file).map(|snapshot| snapshot.variables)
}

fn read_snapshot(file: &Path) -> Option<Snapshot> {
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
    let parsed = match options.open(file) {
        Ok(handle) => {
            let stat = handle.metadata().ok()?;
            if !stat.is_file() || stat.len() > LIMIT {
                return None;
            }
            let mut input = Vec::new();
            handle.take(LIMIT + 1).read_to_end(&mut input).ok()?;
            if input.len() as u64 > LIMIT {
                return None;
            }
            let content_hash: [u8; 32] = Sha256::digest(&input).into();
            if let Some(hit) =
                config_cache().lock().unwrap_or_else(|e| e.into_inner()).get(content_hash, fixture_active)
            {
                hit
            } else {
                let parsed = parse_config(&input, content_hash, fixture_active)?;
                config_cache().lock().unwrap_or_else(|e| e.into_inner()).insert(
                    content_hash,
                    fixture_active,
                    parsed.clone(),
                );
                parsed
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound && absent(file) => ParsedConfig {
            configured: Vec::new(),
            secure: BTreeSet::new(),
            memory_enabled: false,
            provider_auto_select: false,
        },
        Err(_) => return None,
    };
    let variables = variables(parsed.configured, fixture, &parsed.secure)?;
    Some(Snapshot {
        variables,
        memory_enabled: parsed.memory_enabled,
        provider_auto_select: parsed.provider_auto_select,
    })
}

fn parse_config(
    input: &[u8],
    #[cfg_attr(not(test), allow(unused_variables))] content_hash: [u8; 32],
    fixture_active: bool,
) -> Option<ParsedConfig> {
    const LIMIT: u64 = 1024 * 1024;
    #[cfg(test)]
    {
        *parse_counts().lock().unwrap_or_else(|e| e.into_inner()).entry(content_hash).or_insert(0) += 1;
    }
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
    let provider_auto_select =
        crate::provider_usage::selection::any_adapter_enabled_in_owner(document.remove("providerAccounts").as_ref());
    let mut secure = BTreeSet::new();
    let mut memory_enabled = false;
    let current = match document.remove("server") {
        None => None,
        Some(Value::Object(mut owner)) => {
            memory_enabled = matches!(owner.remove("memoryEnabled"), Some(Value::Bool(true)));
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
    Some(ParsedConfig { configured, secure, memory_enabled, provider_auto_select })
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
        let run_id = uuid::Uuid::new_v4();
        let yaml_a = format!("server: {{environmentVariables: {{CNOMAD_CACHE_K: 'a_{run_id}'}}}}\n");
        let yaml_b = format!("server: {{environmentVariables: {{CNOMAD_CACHE_K: 'b_{run_id}'}}}}\n");
        assert_eq!(yaml_a.len(), yaml_b.len());
        fs::write(&config, &yaml_a).unwrap();

        assert_eq!(test_parse_count_for(yaml_a.as_bytes()), 0);
        let first = read(&config).unwrap();
        assert_eq!(first["CNOMAD_CACHE_K"], format!("a_{run_id}"));
        assert_eq!(test_parse_count_for(yaml_a.as_bytes()), 1, "first read must parse config.yaml once");

        // Second read of identical bytes: 0 YAML re-parses.
        let second = read(&config).unwrap();
        assert_eq!(second["CNOMAD_CACHE_K"], format!("a_{run_id}"));
        assert_eq!(test_parse_count_for(yaml_a.as_bytes()), 1, "unchanged config.yaml must not re-parse");

        // Same-length immediate overwrite: content SHA-256 changes, must immediately re-parse.
        fs::write(&config, &yaml_b).unwrap();
        let third = read(&config).unwrap();
        assert_eq!(third["CNOMAD_CACHE_K"], format!("b_{run_id}"));
        assert_eq!(test_parse_count_for(yaml_b.as_bytes()), 1, "modified config.yaml must re-parse immediately");

        // Corrupt file fails closed immediately.
        fs::write(&config, "server: [unclosed\n").unwrap();
        assert!(read(&config).is_none());

        // Deleting config restores inherited environment cleanly.
        fs::remove_file(&config).unwrap();
        let inherited = read(&config).unwrap();
        assert!(!inherited.contains_key("CNOMAD_CACHE_K"));
        fs::remove_dir(&dir).unwrap();
    }

    #[test]
    fn snapshot_extracts_memory_and_provider_auto_select_flags_via_cache() {
        let dir = crate::shared::test_dir("env-flags-cache");
        std::fs::create_dir_all(&dir).unwrap();
        let config = dir.join("config.yaml");
        let run_id = uuid::Uuid::new_v4();

        // Absent config defaults both flags to false.
        let absent_snap = read_snapshot(&config).unwrap();
        assert!(!absent_snap.memory_enabled);
        assert!(!absent_snap.provider_auto_select);

        // Disabled memory + unknown provider adapter -> both false; second read hits SHA-256 cache.
        let yaml_off = format!(
            "server: {{memoryEnabled: false, environmentVariables: {{CNOMAD_FLAG_ID: '0_{run_id}'}}}}\nproviderAccounts: {{autoSelect: {{unknown: true}}}}\n"
        );
        fs::write(&config, &yaml_off).unwrap();
        let snap1 = read_snapshot(&config).unwrap();
        assert!(!snap1.memory_enabled);
        assert!(!snap1.provider_auto_select);
        assert_eq!(test_parse_count_for(yaml_off.as_bytes()), 1);

        let snap2 = read_snapshot(&config).unwrap();
        assert!(!snap2.memory_enabled);
        assert!(!snap2.provider_auto_select);
        assert_eq!(test_parse_count_for(yaml_off.as_bytes()), 1, "unchanged bytes must hit parse cache");

        // Enabling memoryEnabled and a known autoSelect adapter updates both flags immediately.
        let yaml_on = format!(
            "server: {{memoryEnabled: true, environmentVariables: {{CNOMAD_FLAG_ID: '1_{run_id}'}}}}\nproviderAccounts: {{autoSelect: {{openai: true}}}}\n"
        );
        fs::write(&config, &yaml_on).unwrap();
        let snap3 = read_snapshot(&config).unwrap();
        assert!(snap3.memory_enabled);
        assert!(snap3.provider_auto_select);
        assert_eq!(test_parse_count_for(yaml_on.as_bytes()), 1);

        let snap4 = read_snapshot(&config).unwrap();
        assert!(snap4.memory_enabled);
        assert!(snap4.provider_auto_select);
        assert_eq!(test_parse_count_for(yaml_on.as_bytes()), 1);

        // Non-boolean memoryEnabled stays false (consistent with memory::routes::prepare fallback).
        let yaml_non_bool = format!(
            "server: {{memoryEnabled: 'yes', environmentVariables: {{CNOMAD_FLAG_ID: '2_{run_id}'}}}}\nproviderAccounts: {{autoSelect: {{openai: false}}}}\n"
        );
        fs::write(&config, &yaml_non_bool).unwrap();
        let snap5 = read_snapshot(&config).unwrap();
        assert!(!snap5.memory_enabled);
        assert!(!snap5.provider_auto_select);

        fs::remove_file(&config).unwrap();
        fs::remove_dir(&dir).unwrap();
    }
}
