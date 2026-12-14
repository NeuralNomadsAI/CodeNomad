//! Startup migration of the settings files shared with the TypeScript server.
use std::{
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

use serde_json::Value;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::document::{self, Doc, Location};

const LEGACY_CONFIG_KEYS: &[&str] = &["preferences", "theme", "recentFolders", "opencodeBinaries"];

pub(super) fn layout(location: &Location) -> io::Result<()> {
    if Plan::read(location)?.is_none() {
        return Ok(());
    }
    let lock =
        private_file().create(true).truncate(false).read(true).open(location.base.join("settings-layout.lock"))?;
    lock.lock()?;
    if let Some(plan) = Plan::read(location)? {
        plan.commit(location)?;
    }
    Ok(())
}

struct Plan {
    config: Option<(YamlSource, Doc)>,
    state: Option<(YamlSource, Doc)>,
    json: Option<String>,
}

impl Plan {
    fn read(location: &Location) -> io::Result<Option<Self>> {
        let config = YamlSource::read(&location.config);
        let json = if config.as_ref().is_ok_and(|config| config.text.is_none()) {
            read_source(&location.legacy_json)?
        } else {
            None
        };
        let legacy_config = if let Some(text) = &json {
            Some(serde_json::from_str::<Doc>(text).map_err(|_| invalid("Invalid legacy JSON settings"))?)
        } else {
            config.as_ref().ok().filter(|config| has_legacy_config(&config.doc)).map(|config| config.doc.clone())
        };
        let json = json.or_else(|| {
            // A previous launch may have published YAML before it could retire the JSON input.
            let yaml = config.as_ref().ok()?.text.as_deref()?;
            let receipt = read_source(&archive_receipt(location)).ok().flatten()?;
            let path = &location.legacy_json;
            let text = read_source(path).ok().flatten()?;
            (receipt == archive_key(location, &text, yaml)
                && backup_paths(path, &text).iter().any(|file| backup_matches(file, &text)))
            .then_some(text)
        });
        let state = YamlSource::read(&location.state);
        let legacy_state = state.as_ref().is_ok_and(|state| state.doc.contains_key("recentFolders"));
        if legacy_config.is_none() && !legacy_state && json.is_none() {
            return Ok(None);
        }

        if legacy_config.is_none() && !legacy_state {
            return Ok(Some(Self { config: None, state: None, json }));
        }
        let state = state?;
        let mut next_state = state.doc.clone();
        let recent = next_state.remove("recentFolders");
        if legacy_state {
            archive_unknown(&mut next_state);
        }
        let next_config = match legacy_config {
            Some(legacy) => Some((config?, convert_config(legacy, &mut next_state, recent)?)),
            None => {
                if let Some(value) = recent.filter(Value::is_array) {
                    fill_section(&mut next_state, &["ui"], Doc::from_iter([("recentFolders".into(), value)]))?;
                }
                None
            }
        };
        let next_state = (next_state != state.doc).then_some((state, next_state));
        Ok(Some(Self { config: next_config, state: next_state, json }))
    }

    fn commit(self, location: &Location) -> io::Result<()> {
        if let Some(json) = &self.json {
            check_source(&location.legacy_json, Some(json))?;
            backup(&location.legacy_json, json)?;
        }
        if let Some((source, _)) = &self.config {
            check_source(&location.config, source.text.as_deref())?;
        }
        // Keep the legacy config available for a retry until the state it supplies is on disk.
        if let Some((source, doc)) = self.state {
            source.replace(&location.state, &doc, |_| Ok(()))?;
        }
        if let Some((source, doc)) = self.config {
            source.replace(&location.config, &doc, |yaml| {
                if let Some(json) = &self.json {
                    check_source(&location.legacy_json, Some(json))?;
                    record_archive(location, json, yaml)?;
                }
                Ok(())
            })?;
        }
        if let Some(json) = &self.json {
            check_source(&location.legacy_json, Some(json))?;
            let yaml = read_source(&location.config)?.ok_or_else(|| invalid("Migrated YAML settings disappeared"))?;
            check_source(&archive_receipt(location), Some(&archive_key(location, json, &yaml)))?;
            fs::remove_file(&location.legacy_json)?;
            let _ = fs::remove_file(archive_receipt(location));
        }
        Ok(())
    }
}

struct YamlSource {
    text: Option<String>,
    doc: Doc,
    order: Vec<String>,
}

impl YamlSource {
    fn read(path: &Path) -> io::Result<Self> {
        let text = read_source(path)?;
        let (doc, order) = match &text {
            Some(text) => {
                document::parse_with_history_order(text, true).map_err(|_| invalid("Invalid YAML settings"))?
            }
            None => Default::default(),
        };
        Ok(Self { text, doc, order })
    }

    fn replace(self, path: &Path, doc: &Doc, before_publish: impl FnOnce(&str) -> io::Result<()>) -> io::Result<()> {
        let _lock = document::lock_for_write(path)?;
        check_source(path, self.text.as_deref())?;
        if let Some(text) = &self.text {
            backup(path, text)?;
        }
        document::write_with_history_order_checked(path, doc, Some(&self.order), |yaml| {
            before_publish(yaml)?;
            check_source(path, self.text.as_deref())
        })
    }
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn read_source(path: &Path) -> io::Result<Option<String>> {
    let checked = crate::bench::checked_fixture_path(path)?;
    let path = checked.as_ref();
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error)
            if error.kind() == io::ErrorKind::NotFound
                && fs::symlink_metadata(path).is_err_and(|e| e.kind() == io::ErrorKind::NotFound) =>
        {
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    if !metadata.is_file() {
        return Err(invalid("Expected a regular settings file"));
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut options, libc::O_NONBLOCK);
    let mut file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(invalid("Expected a regular settings file"));
    }
    let mut text = String::new();
    file.read_to_string(&mut text)?;
    Ok(Some(text))
}

fn check_source(path: &Path, expected: Option<&str>) -> io::Result<()> {
    if read_source(path)?.as_deref() == expected {
        Ok(())
    } else {
        Err(io::Error::other("Settings changed during startup migration"))
    }
}

fn private_file() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.write(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options
}

fn suffixed_path(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

fn archive_receipt(location: &Location) -> PathBuf {
    suffixed_path(&location.config, ".legacy-json-archive")
}

fn archive_key(location: &Location, json: &str, yaml: &str) -> String {
    format!(
        "{:x}\n{:x}\n{:x}\n",
        Sha256::digest(location.legacy_json.as_os_str().as_encoded_bytes()),
        Sha256::digest(json),
        Sha256::digest(yaml)
    )
}

fn record_archive(location: &Location, json: &str, yaml: &str) -> io::Result<()> {
    let file = archive_receipt(location);
    let checked = crate::bench::checked_fixture_path(&file)?;
    crate::fs_util::private_io::write_private(&checked, archive_key(location, json, yaml).as_bytes())
}

fn backup_paths(path: &Path, text: &str) -> [PathBuf; 2] {
    [suffixed_path(path, ".bak"), suffixed_path(path, &format!(".bak.{:x}", Sha256::digest(text)))]
}

fn backup_matches(path: &Path, text: &str) -> bool {
    crate::bench::checked_fixture_path(path).is_ok()
        && fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_file())
        && read_source(path).is_ok_and(|contents| contents.as_deref() == Some(text))
}

fn backup(path: &Path, text: &str) -> io::Result<()> {
    let paths = backup_paths(path, text);
    for path in &paths {
        crate::bench::checked_fixture_path(path)?;
    }
    if paths.iter().any(|file| backup_matches(file, text)) {
        return Ok(());
    }
    let staged = path.with_extension(format!("{}.migration-backup.tmp", Uuid::new_v4()));
    crate::bench::checked_fixture_path(&staged)?;
    let mut file = private_file().create_new(true).open(&staged)?;
    let result = (|| {
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        drop(file);
        for path in paths {
            match fs::hard_link(&staged, &path) {
                Ok(()) => return Ok(()),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    if backup_matches(&path, text) {
                        return Ok(());
                    }
                }
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::new(io::ErrorKind::AlreadyExists, "Conflicting settings backups"))
    })();
    let _ = fs::remove_file(staged);
    result
}

fn has_legacy_config(config: &Doc) -> bool {
    LEGACY_CONFIG_KEYS.iter().any(|key| config.contains_key(*key))
}

fn convert_config(mut config: Doc, state: &mut Doc, recent: Option<Value>) -> io::Result<Doc> {
    let mut preferences = match config.remove("preferences") {
        Some(Value::Object(preferences)) => preferences,
        None => Doc::new(),
        _ => return Err(invalid("Invalid legacy preferences")),
    };
    let theme = config.remove("theme").filter(Value::is_string);
    let recent = recent.filter(|value| !value.is_null()).or(config.remove("recentFolders")).filter(Value::is_array);
    let binaries = config.remove("opencodeBinaries").filter(Value::is_array);
    archive_unknown(&mut config);

    let mut server = Doc::new();
    if let Some(legacy_env) = preferences.remove("environmentVariables") {
        let modern_env = config
            .get_mut("server")
            .and_then(Value::as_object_mut)
            .and_then(|server| server.get_mut("environmentVariables"))
            .and_then(Value::as_object_mut);
        match (modern_env, legacy_env) {
            (Some(modern), Value::Object(legacy)) => {
                let key = |name: &str| if cfg!(windows) { name.to_ascii_uppercase() } else { name.to_owned() };
                let modern_names: std::collections::BTreeSet<_> = modern.keys().map(|name| key(name)).collect();
                modern.extend(legacy.into_iter().filter(|(name, _)| !modern_names.contains(&key(name))));
            }
            (_, legacy) => {
                // The admission reader remains responsible for validating the migrated value.
                server.insert("environmentVariables".into(), legacy);
            }
        }
    }
    for (old, new) in
        [("listeningMode", "listeningMode"), ("logLevel", "logLevel"), ("lastUsedBinary", "opencodeBinary")]
    {
        if let Some(value) = preferences.remove(old).filter(Value::is_string) {
            server.insert(new.into(), value);
        }
    }
    fill_section(&mut config, &["server"], server)?;
    fill_section(&mut config, &["ui"], Doc::from_iter(theme.map(|v| ("theme".into(), v))))?;

    let mut models = Doc::new();
    for (old, new, valid) in [
        ("modelRecents", "recents", Value::is_array as fn(&Value) -> bool),
        ("modelFavorites", "favorites", Value::is_array),
        ("modelThinkingSelections", "thinkingSelections", Value::is_object),
    ] {
        if let Some(value) = preferences.remove(old).filter(valid) {
            models.insert(new.into(), value);
        }
    }
    fill_section(state, &["ui", "models"], models)?;
    fill_section(&mut config, &["ui", "settings"], preferences)?;
    fill_section(
        state,
        &["ui"],
        Doc::from_iter(
            [("recentFolders", recent), ("opencodeBinaries", binaries)]
                .into_iter()
                .filter_map(|(key, value)| value.map(|value| (key.into(), value))),
        ),
    )?;
    Ok(config)
}

fn archive_unknown(doc: &mut Doc) {
    // In a mixed layout, keep existing owners (including feature-specific owners) in place.
    if !["ui", "server", "app", "legacy", "sessionFavorites", "sessionPermissionBlocks"]
        .iter()
        .any(|key| doc.contains_key(*key))
    {
        let unknown = std::mem::take(doc);
        if !unknown.is_empty() {
            doc.insert("legacy".into(), serde_json::json!({"unknown": unknown}));
        }
    }
}

fn fill_section(mut doc: &mut Doc, path: &[&str], values: Doc) -> io::Result<()> {
    if values.is_empty() {
        return Ok(());
    }
    for key in path {
        let Some(section) = doc.entry(*key).or_insert_with(|| Value::Object(Doc::new())).as_object_mut() else {
            return Err(invalid("Cannot migrate into a non-mapping settings owner"));
        };
        doc = section;
    }
    fill_missing(doc, values);
    Ok(())
}

fn fill_missing(doc: &mut Doc, values: Doc) {
    use serde_json::map::Entry;
    for (key, legacy) in values {
        match doc.entry(key) {
            Entry::Vacant(entry) => {
                entry.insert(legacy);
            }
            Entry::Occupied(mut entry) => {
                if let (Value::Object(modern), Value::Object(legacy)) = (entry.get_mut(), legacy) {
                    fill_missing(modern, legacy);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
