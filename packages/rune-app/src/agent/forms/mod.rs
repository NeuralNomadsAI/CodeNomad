//! Editable Form drafts and native conditional answer construction.
mod draft;
mod seed;
mod validate;

pub use draft::{
    BoundedProvenance, Draft, Drafts, MultiselectOrderEntry, MultiselectOrderSource,
    ValidationError,
};
#[cfg(test)]
pub use seed::seed;
pub(super) use seed::seed_with_coverage;
pub use validate::{
    FormEvaluation, active, active_fields, answer, answer_with_deferred, evaluate_active_fields,
    evaluate_form, free_string_has_explicit_empty, supported_budgeted,
    visible_validation_error_for,
};
#[cfg(test)]
pub use validate::{supported, validate, validate_budgeted, value};

use super::string_constraints;
use serde_json::Value;
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NormalizedOption<'a> {
    pub value: &'a str,
    pub label: Option<&'a str>,
    pub description: Option<&'a str>,
}

/// Normalize form options once for rendering, focus resolution, and validation:
/// enforce the 64-option bound, skip empty values only on required scalar string
/// choices (preserving declared empty values on optional scalar choices and
/// multiselect fields), deduplicate by exact value (preserving first), and keep
/// only authored non-blank labels so raw protocol values never leak into copy.
pub fn normalized_options(field: &Value) -> Vec<NormalizedOption<'_>> {
    let Some(options) = field["options"].as_array() else {
        return Vec::new();
    };
    let allow_empty =
        field["type"] == "multiselect" || (field["type"] == "string" && field["required"] != true);
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for option in options.iter().take(64) {
        let Some(value) = option["value"].as_str() else {
            continue;
        };
        if (!allow_empty && value.is_empty()) || !seen.insert(value) {
            continue;
        }
        let label = option["label"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let description = option["description"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        out.push(NormalizedOption {
            value,
            label,
            description,
        });
    }
    out
}

fn opaque_option_key(prefix: &str, field_key: &str, value: &str) -> String {
    let mut h1: u64 = 0xcbf2_9ce4_8422_2325;
    let mut h2: u64 = 0x243f_6a88_85a3_08d3;
    for part in [field_key, value] {
        for b in (part.len() as u64).to_le_bytes() {
            h1 ^= u64::from(b);
            h1 = h1.wrapping_mul(0x0000_0100_0000_01b3);
            h2 ^= u64::from(b);
            h2 = h2.wrapping_mul(0x9e37_79b1_85eb_ca87);
        }
        for &b in part.as_bytes() {
            h1 ^= u64::from(b);
            h1 = h1.wrapping_mul(0x0000_0100_0000_01b3);
            h2 ^= u64::from(b);
            h2 = h2.wrapping_mul(0x9e37_79b1_85eb_ca87);
        }
    }
    h1 ^= h1 >> 33;
    h1 = h1.wrapping_mul(0xff51_afd7_ed55_8ccd);
    h1 ^= h1 >> 33;
    h2 ^= h2 >> 30;
    h2 = h2.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    h2 ^= h2 >> 27;
    format!("{prefix}:{h1:016x}{h2:016x}")
}

pub fn bool_option_key(field_key: &str, value: &str) -> String {
    format!("bool-{field_key}-{value}")
}

pub fn string_option_key(field_key: &str, value: &str) -> String {
    opaque_option_key("option", field_key, value)
}

pub fn multi_option_key(field_key: &str, value: &str) -> String {
    opaque_option_key("multi", field_key, value)
}

pub fn option_desc_reveal_key(field_key: &str, value: &str) -> String {
    opaque_option_key("reveal", field_key, value)
}

pub fn field_editor_key(field_key: &str) -> String {
    format!("field-{field_key}")
}

pub fn custom_editor_key(field_key: &str) -> String {
    format!("custom-{field_key}")
}

pub fn field_container_key(field_key: &str) -> String {
    format!("container:{}:{field_key}", field_key.len())
}

pub fn field_error_key(field_key: &str) -> String {
    format!("error:{}:{field_key}", field_key.len())
}

pub fn field_group_key(field_key: &str) -> String {
    format!("form-group:{}:{field_key}", field_key.len())
}

pub fn clear_option_key(field_key: &str) -> String {
    format!("clear:{}:{field_key}", field_key.len())
}

pub fn external_link_key(field_key: &str) -> String {
    format!("ext-link:{}:{field_key}", field_key.len())
}

pub fn external_copy_key(field_key: &str) -> String {
    format!("ext-copy:{}:{field_key}", field_key.len())
}

pub fn external_ack_key(field_key: &str) -> String {
    format!("ext-ack:{}:{field_key}", field_key.len())
}

pub fn external_url(field: &Value) -> Option<String> {
    if field["type"] != "external" {
        return None;
    }
    field["url"]
        .as_str()
        .and_then(|raw| codenomad_client::http::external_http_url(raw).map(|(url, _)| url))
}

/// Match Rune's `open_url::check` rules for HTTP(S) URLs so the Open button is only offered when
/// Rune's launcher accepts the URL; otherwise the form falls back to a Copy link action.
pub fn external_url_launchable(url: &str) -> bool {
    const MAX_LAUNCHER_URL_LEN: usize = 8192;
    let url = url.trim();
    if url.is_empty()
        || url.len() > MAX_LAUNCHER_URL_LEN
        || url.chars().any(|c| {
            c.is_whitespace()
                || c.is_control()
                || matches!(c, '\\' | '"' | '<' | '>' | '`' | '^' | '{' | '|' | '}')
        })
    {
        return false;
    }
    let bytes = url.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let (Some(&a), Some(&b)) = (bytes.get(i + 1), bytes.get(i + 2)) else {
                return false;
            };
            if !a.is_ascii_hexdigit() || !b.is_ascii_hexdigit() || (a == b'0' && b == b'0') {
                return false;
            }
            i += 3;
        } else {
            i += 1;
        }
    }
    let Some((scheme, rest)) = url.split_once("://") else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return false;
    }
    let tail_start = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(tail_start);
    if tail.contains(['[', ']']) || authority.contains('@') {
        return false;
    }
    let port = if let Some(after_bracket) = authority.strip_prefix('[') {
        let Some((ipv6, port)) = after_bracket.split_once(']') else {
            return false;
        };
        if ipv6.len() < 2
            || !ipv6.contains(':')
            || ipv6.starts_with('.')
            || ipv6.contains("..")
            || !ipv6
                .chars()
                .all(|c| c.is_ascii_hexdigit() || matches!(c, ':' | '.'))
        {
            return false;
        }
        if !port.is_empty() && !port.starts_with(':') {
            return false;
        }
        port.strip_prefix(':')
    } else if authority.contains(['[', ']']) {
        return false;
    } else {
        let (host, port) = match authority.split_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (authority, None),
        };
        if host.is_empty()
            || host.starts_with('.')
            || host.contains("..")
            || host.contains(['%', ':'])
        {
            return false;
        }
        port
    };
    port.is_none_or(|p| !p.is_empty() && p.parse::<u16>().is_ok())
}

pub fn valid_options_shape(field: &Value) -> bool {
    match field["type"].as_str() {
        Some("multiselect") => field
            .get("options")
            .and_then(Value::as_array)
            .is_some_and(|v| v.len() <= 64),
        _ => match field.get("options") {
            None => true,
            Some(Value::Array(v)) => v.len() <= 64,
            Some(_) => false,
        },
    }
}

pub fn has_declared_options(field: &Value) -> bool {
    field.get("options").is_some_and(Value::is_array)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldKind {
    StringFree,
    StringOptions,
    Number,
    Integer,
    Boolean,
    Multiselect,
    External,
    Unsupported,
}

fn field_kind(field: &Value) -> FieldKind {
    match field["type"].as_str() {
        Some("string") if has_declared_options(field) => FieldKind::StringOptions,
        Some("string") => FieldKind::StringFree,
        Some("number") => FieldKind::Number,
        Some("integer") => FieldKind::Integer,
        Some("boolean") => FieldKind::Boolean,
        Some("multiselect") => FieldKind::Multiselect,
        Some("external") => FieldKind::External,
        _ => FieldKind::Unsupported,
    }
}

fn is_line_editable_custom(value: &str) -> bool {
    !value.is_empty()
        && !value.contains(['\n', '\r', ','])
        && string_constraints::trim_es(value) == value
        && value.trim() == value
}

fn parse_u64_bound(field: &Value, key: &str) -> Result<Option<u64>, ()> {
    match field.get(key) {
        None => Ok(None),
        Some(v) => v.as_u64().map(Some).ok_or(()),
    }
}

fn parse_f64_bound(field: &Value, key: &str) -> Result<Option<f64>, ()> {
    match field.get(key) {
        None => Ok(None),
        Some(Value::Number(n)) => n.as_f64().filter(|x| x.is_finite()).map(Some).ok_or(()),
        Some(Value::String(s)) => match s.as_str() {
            "Infinity" => Ok(Some(f64::INFINITY)),
            "-Infinity" => Ok(Some(f64::NEG_INFINITY)),
            _ => Err(()),
        },
        Some(_) => Err(()),
    }
}

/// Validate that any declared length/item/numeric bounds have legal JSON types and finite values.
pub fn valid_bounds(field: &Value) -> bool {
    match field["type"].as_str() {
        Some("string") => {
            parse_u64_bound(field, "minLength").is_ok()
                && parse_u64_bound(field, "maxLength").is_ok()
        }
        Some("multiselect") => {
            parse_u64_bound(field, "minItems").is_ok() && parse_u64_bound(field, "maxItems").is_ok()
        }
        Some("number" | "integer") => {
            parse_f64_bound(field, "minimum").is_ok() && parse_f64_bound(field, "maximum").is_ok()
        }
        Some("boolean") => true,
        Some("external") => external_url(field).is_some(),
        _ => false,
    }
}

fn string_value_satisfies_bounds(
    field: &Value,
    raw: &str,
    budget: &mut string_constraints::MatchBudget,
) -> bool {
    let Ok(min_len) = parse_u64_bound(field, "minLength") else {
        return false;
    };
    let Ok(max_len) = parse_u64_bound(field, "maxLength") else {
        return false;
    };
    let n = raw.encode_utf16().count() as u64;
    n <= 20_000
        && min_len.is_none_or(|m| n >= m)
        && max_len.is_none_or(|m| n <= m)
        && string_constraints::matches_string_constraints_budgeted(field, raw, budget)
            .is_ok_and(|outcome| outcome != string_constraints::MatchOutcome::NoMatch)
}

/// Whether an active field requires a non-empty answer before submission.
pub fn field_required(field: &Value) -> bool {
    field["required"] == true
        || field["type"] == "external"
        || (field["hidden"] != true
            && field["type"] == "multiselect"
            && parse_u64_bound(field, "minItems")
                .ok()
                .flatten()
                .is_some_and(|m| m > 0))
}

/// Whether an active field cannot be satisfied by any valid user action using the exact same
/// validated bounds enforced by `value()` (malformed bounds, empty/normalized-away required closed
/// choices, contradictory `minItems`/`maxItems` or `minLength`/`maxLength`, or closed options
/// exceeding the 20,000 UTF-16 code-unit limit).
#[cfg(test)]
pub fn field_unanswerable(field: &Value) -> bool {
    let mut budget = string_constraints::MatchBudget::new();
    field_unanswerable_budgeted(field, &mut budget)
}

pub fn field_unanswerable_budgeted(
    field: &Value,
    budget: &mut string_constraints::MatchBudget,
) -> bool {
    if !valid_options_shape(field)
        || !valid_bounds(field)
        || !string_constraints::valid_string_constraints(field)
    {
        return true;
    }
    if field["hidden"] == true {
        return false;
    }
    match field["type"].as_str() {
        Some("string") if has_declared_options(field) && field["custom"] != true => {
            field["required"] == true
                && !normalized_options(field)
                    .iter()
                    .any(|opt| string_value_satisfies_bounds(field, opt.value, budget))
        }
        Some("string") => {
            if field["required"] != true {
                return false;
            }
            let min_len = parse_u64_bound(field, "minLength")
                .ok()
                .flatten()
                .unwrap_or(1)
                .max(1);
            let max_len = parse_u64_bound(field, "maxLength")
                .ok()
                .flatten()
                .unwrap_or(20_000)
                .min(20_000);
            min_len > max_len
        }
        Some("multiselect") => {
            let raw_min = parse_u64_bound(field, "minItems")
                .ok()
                .flatten()
                .unwrap_or(0);
            let max_allowed = parse_u64_bound(field, "maxItems")
                .ok()
                .flatten()
                .unwrap_or(32)
                .min(32);
            if raw_min > max_allowed {
                return true;
            }
            let min_needed = raw_min.max(u64::from(field["required"] == true));
            if field["custom"] == true {
                min_needed > max_allowed
            } else {
                let options = normalized_options(field);
                let valid_count = options
                    .iter()
                    .filter(|opt| opt.value.encode_utf16().count() <= 20_000)
                    .count() as u64;
                if min_needed <= valid_count.min(max_allowed) {
                    return false;
                }
                // An untouched ordered default array (e.g. `["alpha", "alpha"]` with `minItems: 2`)
                // can satisfy `minItems` without editing checkboxes.
                let untouched_satisfies = field["default"].as_array().is_some_and(|arr| {
                    let count = arr.len() as u64;
                    count >= min_needed
                        && count <= max_allowed
                        && arr.iter().all(|entry| {
                            entry.as_str().is_some_and(|s| {
                                s.encode_utf16().count() <= 20_000
                                    && options.iter().any(|opt| opt.value == s)
                            })
                        })
                });
                !untouched_satisfies
            }
        }
        Some("number") => {
            field["required"] == true && {
                let min = parse_f64_bound(field, "minimum").ok().flatten();
                let max = parse_f64_bound(field, "maximum").ok().flatten();
                min == Some(f64::INFINITY)
                    || max == Some(f64::NEG_INFINITY)
                    || matches!((min, max), (Some(a), Some(b)) if a > b)
            }
        }
        Some("integer") => {
            field["required"] == true && {
                let min = parse_f64_bound(field, "minimum").ok().flatten();
                let max = parse_f64_bound(field, "maximum").ok().flatten();
                min == Some(f64::INFINITY)
                    || max == Some(f64::NEG_INFINITY)
                    || matches!((min, max), (Some(a), Some(b)) if a.ceil() > b.floor())
            }
        }
        _ => false,
    }
}
