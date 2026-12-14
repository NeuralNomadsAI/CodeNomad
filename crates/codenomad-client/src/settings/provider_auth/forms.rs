//! Provider authentication form defaults, visibility conditions, validation, and answer building.
use super::{FormField, FormFieldKind};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

pub fn is_http_url(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return false;
    }
    reqwest::Url::parse(trimmed)
        .ok()
        .is_some_and(|parsed| matches!(parsed.scheme(), "http" | "https"))
}

pub fn initial_form_answers(fields: &[FormField]) -> BTreeMap<String, Value> {
    let mut out = BTreeMap::new();
    for field in fields {
        match &field.kind {
            FormFieldKind::String {
                default: Some(v), ..
            } => {
                out.insert(field.key.clone(), Value::String(v.clone()));
            }
            FormFieldKind::Number {
                default: Some(v),
                integer,
                ..
            } if v.is_finite() => {
                if *integer {
                    out.insert(field.key.clone(), json!(*v as i64));
                } else {
                    out.insert(field.key.clone(), json!(*v));
                }
            }
            FormFieldKind::Boolean {
                default: Some(v), ..
            } => {
                out.insert(field.key.clone(), Value::Bool(*v));
            }
            FormFieldKind::Multiselect {
                default: Some(items),
                ..
            } => {
                out.insert(field.key.clone(), json!(items));
            }
            _ => {}
        }
    }
    out
}

fn json_values_equal(left: &Value, right: &Value) -> bool {
    if let (Some(a), Some(b)) = (left.as_f64(), right.as_f64()) {
        a == b
    } else {
        left == right
    }
}

pub fn is_field_active(field: &FormField, values: &BTreeMap<String, Value>) -> bool {
    if matches!(field.kind, FormFieldKind::External { .. }) || field.when.is_empty() {
        return true;
    }
    field.when.iter().all(|cond| {
        let Some(current) = values.get(&cond.key) else {
            return false;
        };
        let eq = match current {
            Value::Array(items) => {
                let target = cond
                    .value
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| cond.value.to_string());
                items
                    .iter()
                    .any(|item| item.as_str() == Some(target.as_str()))
            }
            _ => json_values_equal(current, &cond.value),
        };
        if cond.equal { eq } else { !eq }
    })
}

pub fn is_field_visible(field: &FormField, values: &BTreeMap<String, Value>) -> bool {
    (matches!(field.kind, FormFieldKind::External { .. }) || !field.hidden)
        && is_field_active(field, values)
}

pub fn is_field_complete(field: &FormField, values: &BTreeMap<String, Value>) -> bool {
    if !is_field_visible(field, values) || matches!(field.kind, FormFieldKind::External { .. }) {
        return true;
    }
    let val = values.get(&field.key);
    match &field.kind {
        FormFieldKind::External { .. } => true,
        FormFieldKind::Boolean { required, .. } => match val {
            None => !required,
            Some(v) => v.is_boolean(),
        },
        FormFieldKind::String {
            required,
            format,
            min_length,
            max_length,
            options,
            custom,
            ..
        } => {
            let Some(val) = val else {
                return !required;
            };
            let Some(s) = val.as_str() else {
                return false;
            };
            if *required && s.trim().is_empty() {
                return false;
            }
            let len = s.chars().count();
            if min_length.is_some_and(|min| len < min) || max_length.is_some_and(|max| len > max) {
                return false;
            }
            if let Some(fmt) = format.as_deref()
                && !matches_format(s, fmt)
            {
                return false;
            }
            if !options.is_empty() && !*custom && !options.iter().any(|opt| opt.value == s) {
                return false;
            }
            // Deliberate shortcut: `pattern` is preserved from schema but client-side JS RegExp
            // evaluation requires a regex crate outside codenomad-client; server validation enforces it.
            true
        }
        FormFieldKind::Number {
            integer,
            required,
            min,
            max,
            ..
        } => {
            let Some(val) = val else {
                return !required;
            };
            let Some(n) = val.as_f64().filter(|n| n.is_finite()) else {
                return false;
            };
            if *integer && n.fract() != 0.0 {
                return false;
            }
            if min.is_some_and(|m| n < m) || max.is_some_and(|m| n > m) {
                return false;
            }
            true
        }
        FormFieldKind::Multiselect {
            required,
            min_items,
            max_items,
            options,
            custom,
            ..
        } => {
            let Some(val) = val else {
                return !required;
            };
            let Some(items) = val.as_array() else {
                return false;
            };
            if !items.iter().all(Value::is_string) {
                return false;
            }
            if *required && items.is_empty() {
                return false;
            }
            if min_items.is_some_and(|m| items.len() < m)
                || max_items.is_some_and(|m| items.len() > m)
            {
                return false;
            }
            if !*custom
                && items.iter().any(|item| {
                    item.as_str()
                        .is_none_or(|s| !options.iter().any(|opt| opt.value == s))
                })
            {
                return false;
            }
            true
        }
    }
}

pub fn build_form_answer(fields: &[FormField], values: &BTreeMap<String, Value>) -> Option<Value> {
    if fields.is_empty() {
        return None;
    }
    let mut map = Map::new();
    for field in fields {
        if matches!(field.kind, FormFieldKind::External { .. }) || !is_field_active(field, values) {
            continue;
        }
        if let Some(val) = values.get(&field.key) {
            map.insert(field.key.clone(), val.clone());
        } else if field.hidden {
            let default = match &field.kind {
                FormFieldKind::String {
                    default: Some(v), ..
                } => Some(Value::String(v.clone())),
                FormFieldKind::Number {
                    default: Some(v),
                    integer,
                    ..
                } if v.is_finite() => Some(if *integer {
                    json!(*v as i64)
                } else {
                    json!(*v)
                }),
                FormFieldKind::Boolean {
                    default: Some(v), ..
                } => Some(Value::Bool(*v)),
                FormFieldKind::Multiselect {
                    default: Some(items),
                    ..
                } => Some(json!(items)),
                _ => None,
            };
            if let Some(val) = default {
                map.insert(field.key.clone(), val);
            }
        }
    }
    Some(Value::Object(map))
}

fn valid_calendar_date(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.len() != 10
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || !bytes
            .iter()
            .enumerate()
            .all(|(i, b)| i == 4 || i == 7 || b.is_ascii_digit())
    {
        return false;
    }
    let (Ok(year), Ok(month), Ok(day)) = (
        s[0..4].parse::<u32>(),
        s[5..7].parse::<u32>(),
        s[8..10].parse::<u32>(),
    ) else {
        return false;
    };
    let leap = (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400);
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    (1..=max_day).contains(&day)
}

fn valid_date_time(s: &str) -> bool {
    let Some((date, rest)) = s.split_once('T') else {
        return false;
    };
    if !valid_calendar_date(date) {
        return false;
    }
    let time_part = if let Some(stripped) = rest.strip_suffix('Z') {
        stripped
    } else if let Some(pos) = rest.rfind(['+', '-']) {
        let offset = &rest[pos + 1..];
        let ob = offset.as_bytes();
        if ob.len() != 5
            || ob[2] != b':'
            || !ob[0].is_ascii_digit()
            || !ob[1].is_ascii_digit()
            || !ob[3].is_ascii_digit()
            || !ob[4].is_ascii_digit()
        {
            return false;
        }
        let (Ok(oh), Ok(om)) = (offset[0..2].parse::<u32>(), offset[3..5].parse::<u32>()) else {
            return false;
        };
        if oh > 23 || om > 59 {
            return false;
        }
        &rest[..pos]
    } else {
        rest
    };
    let (hms, frac) = match time_part.split_once('.') {
        Some((hms, frac)) => {
            if frac.is_empty() || !frac.bytes().all(|b| b.is_ascii_digit()) {
                return false;
            }
            (hms, true)
        }
        None => (time_part, false),
    };
    let hb = hms.as_bytes();
    let valid_hm = hb.len() == 5 && hb[2] == b':' && !frac;
    let valid_hms = hb.len() == 8 && hb[2] == b':' && hb[5] == b':';
    if !valid_hm && !valid_hms {
        return false;
    }
    if !hb
        .iter()
        .enumerate()
        .all(|(i, b)| i == 2 || i == 5 || b.is_ascii_digit())
    {
        return false;
    }
    let (Ok(hour), Ok(minute)) = (hms[0..2].parse::<u32>(), hms[3..5].parse::<u32>()) else {
        return false;
    };
    if hour > 23 || minute > 59 {
        return false;
    }
    if valid_hms {
        let Ok(second) = hms[6..8].parse::<u32>() else {
            return false;
        };
        if second > 59 {
            return false;
        }
    }
    true
}

fn matches_format(value: &str, format: &str) -> bool {
    match format {
        "uri" => reqwest::Url::parse(value).is_ok(),
        "email" => {
            let Some((local, domain)) = value.split_once('@') else {
                return false;
            };
            !local.is_empty()
                && !domain.is_empty()
                && !domain.contains('@')
                && !value.chars().any(char::is_whitespace)
        }
        "date" => valid_calendar_date(value),
        "date-time" => valid_date_time(value),
        _ => true,
    }
}
