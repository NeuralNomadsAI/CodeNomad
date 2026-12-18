//! `config/location.ts` and `settings/yaml-doc-store.ts`: where the settings live, authoritative
//! YAML reads, atomic writes through settings links, merge patches and the stable server identity.
mod parse;
mod persist;
mod scalars;
#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

pub(crate) use parse::non_string_scalar;
pub(super) use parse::parse_with_history_order;
pub use parse::read_with_history_order;
pub(super) use persist::lock_for_write;
pub use persist::{claim_identity, destination, write, write_with_history_order, write_with_history_order_checked};

pub type Doc = Map<String, Value>;

/// The settings document could not be read authoritatively (missing is empty, not unreadable).
#[derive(Debug, PartialEq)]
pub struct Unreadable;

/// Scalar spellings the YAML deserializer can otherwise report as borrowed strings.
pub(crate) enum NonStringScalar {
    DecimalInteger,
    Binary,
}

pub struct Location {
    pub base: PathBuf,
    pub config: PathBuf,
    pub state: PathBuf,
    pub(super) legacy_json: PathBuf,
    pub instances: PathBuf,
}

impl Location {
    /// `resolveConfigLocation`: a folder, a YAML file or a legacy JSON file (`~/` is the home folder).
    pub fn resolve(raw: &str) -> Location {
        let input = match raw.trim() {
            "" => "~/.config/codenomad/config.json",
            input => input,
        };
        let path = match input.strip_prefix("~/") {
            Some(rest) => home().join(rest),
            None => std::path::absolute(input).unwrap_or_else(|_| input.into()),
        };
        let lower = path.to_string_lossy().to_lowercase();
        let parent = || path.parent().unwrap_or(&path).to_path_buf();
        let (base, config) = if lower.ends_with(".yaml") || lower.ends_with(".yml") {
            (parent(), path.clone())
        } else if lower.ends_with(".json") {
            (parent(), parent().join("config.yaml"))
        } else {
            (path.clone(), path.join("config.yaml"))
        };
        let legacy_json = if lower.ends_with(".json") { path } else { base.join("config.json") };
        Location { state: base.join("state.yaml"), instances: base.join("instances"), legacy_json, base, config }
    }
}

/// Node's `os.homedir()`: `USERPROFILE` on Windows, `HOME` elsewhere.
pub fn home() -> PathBuf {
    std::env::home_dir().unwrap_or_default()
}

/// `readAuthoritative`: only an actually missing path is empty; anything unreadable or not a
/// mapping (a dangling link, a folder, invalid YAML, an empty file) is refused.
pub fn read(file: &Path) -> Result<Doc, Unreadable> {
    read_with_history_order(file).map(|(doc, _)| doc)
}

/// `applyMergePatch`: objects merge recursively, `null` deletes, anything else replaces
/// (an object replacing a non-object is kept as sent, nested `null`s included).
pub fn merge(current: &Value, patch: &Value) -> Value {
    let Value::Object(patch) = patch else { return patch.clone() };
    let mut base = current.as_object().cloned().unwrap_or_default();
    for (key, value) in patch {
        match (value, base.get(key)) {
            (Value::Null, _) => {
                base.remove(key);
            }
            (Value::Object(_), Some(existing @ Value::Object(_))) => {
                let merged = merge(existing, value);
                base.insert(key.clone(), merged);
            }
            _ => {
                base.insert(key.clone(), value.clone());
            }
        }
    }
    Value::Object(base)
}

/// `normalizeDoc`: anything but a mapping is an empty owner.
pub fn owner(value: Option<&Value>) -> Doc {
    value.and_then(Value::as_object).cloned().unwrap_or_default()
}
