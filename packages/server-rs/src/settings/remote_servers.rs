//! Multi-backend settings predicates and server-profile TLS pin preservation checks.

use std::collections::HashMap;

use reqwest::Url;
use serde_json::Value;

use super::Settings;

pub(crate) fn normalize_origin(raw: &str) -> Option<Url> {
    let rest = if raw.as_bytes().get(..7).is_some_and(|p| p.eq_ignore_ascii_case(b"http://")) {
        &raw[7..]
    } else if raw.as_bytes().get(..8).is_some_and(|p| p.eq_ignore_ascii_case(b"https://")) {
        &raw[8..]
    } else {
        return None;
    };
    let authority = rest.strip_suffix('/').unwrap_or(rest);
    if authority.is_empty() || authority.chars().any(|c| matches!(c, '/' | '?' | '#' | '\\' | '@') || c.is_whitespace())
    {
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

#[cfg(test)]
mod tests {
    use super::normalize_origin;

    #[test]
    fn normalize_origin_matches_only_http_origins_without_credentials_or_wildcards() {
        assert_eq!(
            normalize_origin("https://example.com").map(|u| u.to_string()).as_deref(),
            Some("https://example.com/")
        );
        assert_eq!(
            normalize_origin("HTTPS://Example.COM:8443/").map(|u| u.to_string()).as_deref(),
            Some("https://example.com:8443/")
        );
        assert_eq!(
            normalize_origin("http://127.0.0.1:3000").map(|u| u.to_string()).as_deref(),
            Some("http://127.0.0.1:3000/")
        );
        for invalid in [
            "",
            "ftp://example.com",
            "https://",
            "https:///",
            "https://example.com//",
            "https://example.com/path",
            "https://example.com?q=1",
            "https://example.com#h",
            "https://u@example.com",
            "https://example.com\n",
            "https://*.example.com",
        ] {
            assert!(normalize_origin(invalid).is_none(), "{invalid:?} should be rejected");
        }
    }
}
