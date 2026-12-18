use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use serde_json::Value;
use uuid::Uuid;

use super::{Doc, scalars::quote_yaml11_binary_scalars};

/// `resolveWriteDestination`: a settings link is written through to its final target.
pub fn destination(file: &Path) -> io::Result<PathBuf> {
    if crate::bench::isolated_opencode() {
        return Ok(crate::bench::checked_fixture_path(file)?.into_owned());
    }
    let mut current = std::path::absolute(file)?;
    let mut seen = Vec::new();
    loop {
        match fs::symlink_metadata(&current) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(current),
            Err(e) => return Err(e),
            Ok(meta) if !meta.file_type().is_symlink() => return Ok(current),
            Ok(_) if seen.contains(&current) => return Err(io::Error::other("Circular settings symlink")),
            Ok(_) => {
                let target = fs::read_link(&current)?;
                seen.push(current.clone());
                current = std::path::absolute(current.parent().unwrap_or(Path::new("")).join(target))?;
            }
        }
    }
}

/// Lock a stable sibling of the resolved target: publishing a new YAML file replaces its inode.
pub(in crate::settings) fn lock_for_write(file: &Path) -> io::Result<fs::File> {
    let path = destination(file)?.with_added_extension("lock");
    let path = crate::bench::checked_fixture_path(&path)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut options = fs::OpenOptions::new();
    options.create(true).truncate(false).read(true).write(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let lock = options.open(path)?;
    // Synchronous handlers can absorb a short overlapping commit, never a suspended writer.
    let deadline = Instant::now() + Duration::from_millis(250);
    loop {
        match lock.try_lock() {
            Ok(()) => return Ok(lock),
            Err(fs::TryLockError::WouldBlock) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(error) => return Err(error.into()),
        }
    }
}

type Yaml = serde_norway::Value;

/// `value` as YAML whose mappings keep the key order of `template` (the document on disk), new keys
/// after the known ones, as the reference's merge into its parsed object does. `Doc` itself is
/// sorted: ordering stays local to writes, without `serde_json/preserve_order` for the whole crate.
fn ordered(template: Option<&Yaml>, value: &Value, history_order: Option<&[String]>, depth: u8) -> Yaml {
    match value {
        Value::Object(map) => {
            let old = template.and_then(Yaml::as_mapping);
            let mut keys: Vec<&str> = Vec::with_capacity(map.len());
            if depth == 2
                && let Some(order) = history_order
            {
                let mut seen = std::collections::HashSet::with_capacity(order.len());
                for key in order {
                    if map.contains_key(key.as_str()) && seen.insert(key.as_str()) {
                        keys.push(key.as_str());
                    }
                }
                for key in map.keys() {
                    if seen.insert(key.as_str()) {
                        keys.push(key.as_str());
                    }
                }
            } else {
                keys.extend(
                    old.into_iter().flat_map(|m| m.keys()).filter_map(Yaml::as_str).filter(|k| map.contains_key(*k)),
                );
                keys.extend(map.keys().map(String::as_str).filter(|k| !old.is_some_and(|m| m.contains_key(*k))));
            }
            let child = |key: &str| {
                let child_order = match (depth, key) {
                    (0, "ui") | (1, "remoteProjectHistory") => history_order,
                    _ => None,
                };
                ordered(old.and_then(|m| m.get(key)), &map[key], child_order, depth.saturating_add(1))
            };
            Yaml::Mapping(keys.into_iter().map(|key| (Yaml::from(key), child(key))).collect())
        }
        Value::Array(items) => {
            let old = template.and_then(Yaml::as_sequence);
            Yaml::Sequence(
                items
                    .iter()
                    .enumerate()
                    .map(|(i, item)| ordered(old.and_then(|s| s.get(i)), item, None, depth.saturating_add(1)))
                    .collect(),
            )
        }
        scalar => serde_norway::to_value(scalar).unwrap_or(Yaml::Null),
    }
}

/// `persist`: a temporary file beside the target (the target's mode, else private), then a rename.
pub fn write(file: &Path, doc: &Doc) -> io::Result<()> {
    write_with_history_order(file, doc, None)
}

pub fn write_with_history_order(file: &Path, doc: &Doc, history_order: Option<&[String]>) -> io::Result<()> {
    write_with_history_order_checked(file, doc, history_order, |_| Ok(()))
}

pub fn write_with_history_order_checked(
    file: &Path,
    doc: &Doc,
    history_order: Option<&[String]>,
    before_rename: impl FnOnce(&str) -> io::Result<()>,
) -> io::Result<()> {
    let target = destination(file)?;
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    let template = fs::read_to_string(&target)
        .ok()
        .and_then(|text| serde_norway::from_str::<Yaml>(&quote_yaml11_binary_scalars(&text)).ok());
    let doc = ordered(template.as_ref(), &Value::Object(doc.clone()), history_order, 0);
    let mut text = serde_norway::to_string(&doc).map_err(io::Error::other)?;
    if !text.ends_with('\n') {
        text.push('\n');
    }
    let temp = PathBuf::from(format!("{}.{}.{}.tmp", target.display(), std::process::id(), Uuid::new_v4()));
    let result = (|| {
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
            let mode = fs::metadata(&target).map(|m| m.permissions().mode() & 0o777).unwrap_or(0o600);
            options.mode(mode);
            let mut handle = options.open(&temp)?;
            fs::set_permissions(&temp, fs::Permissions::from_mode(mode))?;
            handle.write_all(text.as_bytes())?;
            handle.sync_all()?;
        }
        #[cfg(not(unix))]
        {
            let mut handle = options.open(&temp)?;
            handle.write_all(text.as_bytes())?;
            handle.sync_all()?;
        }
        before_rename(&text)?;
        fs::rename(&temp, &target)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

/// `claimServerIdentity`: one persistent UUID elected through `<config>.server-id`, created
/// exclusively; a writer still publishing its claim is awaited for one second.
pub fn claim_identity(config: &Path) -> io::Result<Uuid> {
    let file = PathBuf::from(format!("{}.server-id", destination(config)?.display()));
    let file = crate::bench::checked_fixture_path(&file)?.into_owned();
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    match options.open(&file) {
        Ok(mut handle) => handle.write_all(Uuid::new_v4().to_string().as_bytes())?,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    let deadline = Instant::now() + Duration::from_secs(1);
    loop {
        if let Ok(id) = Uuid::try_parse(fs::read_to_string(&file)?.trim()) {
            return Ok(id);
        }
        if Instant::now() >= deadline {
            return Err(io::Error::other("Incomplete or invalid server identity file; explicit repair required"));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}
