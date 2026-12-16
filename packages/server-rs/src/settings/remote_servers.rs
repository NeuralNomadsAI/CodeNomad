//! Multi-backend settings predicates and server-profile TLS pin preservation checks.

use std::{collections::HashMap, sync::LazyLock};

use reqwest::Url;
use serde_json::Value;

use super::Settings;

pub(crate) fn normalize_origin(raw: &str) -> Option<Url> {
    static ORIGIN: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"(?i)^https?://[^/?#\\\s]+/?$").unwrap());
    if !ORIGIN.is_match(raw) || raw.contains('@') {
        return None;
    }
    let u = Url::parse(raw).ok()?;
    u.host_str().is_some_and(|s| !s.contains('*')).then_some(u)
}

pub(crate) fn multi_backend_enabled(settings: &Settings) -> bool {
    settings
        .raw_config_owner("ui")
        .is_ok_and(|x| x.get("settings").and_then(|s| s.get("multiBackend")).is_none_or(|value| value == true))
}

pub(crate) fn multi_backend_explicitly_enabled(settings: &Settings) -> bool {
    settings
        .raw_config_owner("ui")
        .is_ok_and(|value| value.get("settings").is_some_and(|settings| settings["multiBackend"] == true))
}

/// Profile declarations may retain a pin at its origin, or remove the declaration.
/// Only a verified pairing may install a pin or change one at the same origin.
pub(crate) fn profile_pins_preserved(before: Option<&Value>, after: Option<&Value>) -> bool {
    fn rows(value: Option<&Value>) -> impl Iterator<Item = &Value> {
        value.and_then(Value::as_array).into_iter().flatten()
    }
    let old: HashMap<_, _> = rows(before).filter_map(|row| row["id"].as_str().map(|id| (id, row))).collect();
    rows(after).all(|row| {
        let prior = row["id"].as_str().and_then(|id| old.get(id));
        if let Some(prior) = prior.filter(|prior| {
            prior["baseUrl"].as_str().and_then(normalize_origin) == row["baseUrl"].as_str().and_then(normalize_origin)
        }) {
            row["tlsPin"] == prior["tlsPin"]
        } else {
            row["tlsPin"].is_null()
        }
    })
}
