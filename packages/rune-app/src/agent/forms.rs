//! Editable Form drafts and native conditional answer construction.
use super::string_constraints;
use crate::agent_api::{Form, FormOwner};
use rune::edit::TextEdit;
use serde_json::{Value, json};
use std::cell::Cell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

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

#[derive(Clone, Debug, PartialEq)]
pub enum ValidationError {
    Unsupported,
    Required,
    SelectDeclaredOption,
    InvalidFormat,
    TooShort { min: u64 },
    TooLong { max: u64 },
    NotNumber,
    NotInteger,
    BelowMin { min: f64 },
    AboveMax { max: f64 },
    TooFewItems { min: u64 },
    TooManyItems { max: u64 },
}

struct CustomEntry {
    start: usize,
    content_end: usize,
    full_end: usize,
    value: String,
}

fn exceeds_custom_input_budget(text: &str) -> bool {
    text.len() > 80_000 || text.encode_utf16().count() > 20_000
}

fn parse_custom_entries(text: &str) -> Vec<CustomEntry> {
    if text.is_empty() || exceeds_custom_input_budget(text) {
        return Vec::new();
    }
    let bytes = text.as_bytes();
    let mut entries = Vec::new();
    let mut pos = 0;
    while pos < bytes.len() {
        let start = pos;
        let mut i = pos;
        while i < bytes.len() && bytes[i] != b'\n' && bytes[i] != b',' {
            i += 1;
        }
        let content_end = if i > start && bytes[i - 1] == b'\r' {
            i - 1
        } else {
            i
        };
        let mut full_end = if i < bytes.len() && (bytes[i] == b'\n' || bytes[i] == b',') {
            i + 1
        } else {
            i
        };
        if i < bytes.len() && bytes[i] == b',' {
            while let Some(ch) = text[full_end..].chars().next() {
                if ch != '\n' && ch != '\r' && string_constraints::is_es_whitespace(ch) {
                    full_end += ch.len_utf8();
                } else {
                    break;
                }
            }
        }
        // Keep comma/newline-separated custom entries verbatim (preserving quotes and backslashes,
        // matching Solid's `split(",").map(trim)`).
        let value = string_constraints::trim_es(&text[start..content_end]).to_string();
        entries.push(CustomEntry {
            start,
            content_end,
            full_end,
            value,
        });
        pos = full_end;
    }
    entries
}

fn remove_promoted_lines(edit: &mut TextEdit, mut should_remove: impl FnMut(&str) -> bool) -> bool {
    let text = edit.text.as_str();
    let parsed = parse_custom_entries(text);
    let entries: Vec<(usize, usize, usize, bool)> = parsed
        .into_iter()
        .map(|entry| {
            let remove = !entry.value.is_empty() && should_remove(entry.value.as_str());
            (entry.start, entry.content_end, entry.full_end, remove)
        })
        .collect();
    if !entries.iter().any(|&(_, _, _, remove)| remove) {
        return false;
    }
    // Delete only the byte spans of promoted entries (preserving trailing newlines and
    // surrounding separators on kept entries), and merge adjacent deletions before remapping
    // selection offsets.
    let mut deletions: Vec<(usize, usize)> = Vec::new();
    for (idx, &(start, content_end, full_end, remove)) in entries.iter().enumerate() {
        if !remove {
            continue;
        }
        let del_start = if full_end > content_end {
            start
        } else if idx > 0 && !entries[idx - 1].3 {
            entries[idx - 1].1
        } else {
            start
        };
        let del_end = full_end;
        if let Some(last) = deletions.last_mut()
            && del_start <= last.1
        {
            last.1 = last.1.max(del_end);
        } else {
            deletions.push((del_start, del_end));
        }
    }
    let mut new_text = String::with_capacity(text.len());
    let mut cursor = 0usize;
    for &(ds, de) in &deletions {
        new_text.push_str(&text[cursor..ds]);
        cursor = de;
    }
    new_text.push_str(&text[cursor..]);
    let map_pos = |old: usize| -> usize {
        let mut removed = 0usize;
        for &(ds, de) in &deletions {
            if old <= ds {
                break;
            }
            if old < de {
                return ds - removed;
            }
            removed += de - ds;
        }
        old - removed
    };
    let next_anchor = map_pos(edit.anchor).min(new_text.len());
    let next_focus = map_pos(edit.focus).min(new_text.len());
    edit.text = new_text;
    edit.anchor = next_anchor;
    edit.focus = next_focus;
    true
}

const MAX_PROVENANCE_ENTRIES: usize = 256;
const MAX_PROVENANCE_BYTES: usize = 64 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BoundedProvenance {
    values: BTreeSet<String>,
    bytes: usize,
    exhausted: bool,
}

impl BoundedProvenance {
    pub fn is_empty(&self) -> bool {
        self.values.is_empty() && !self.exhausted
    }

    #[cfg(test)]
    pub fn is_exhausted(&self) -> bool {
        self.exhausted
    }

    pub fn contains(&self, value: &str) -> bool {
        self.exhausted || self.values.contains(value)
    }

    pub fn insert(&mut self, value: String) {
        if self.exhausted || self.values.contains(&value) {
            return;
        }
        let next_bytes = self.bytes.saturating_add(value.len());
        if self.values.len() >= MAX_PROVENANCE_ENTRIES || next_bytes > MAX_PROVENANCE_BYTES {
            self.exhausted = true;
            self.values.clear();
            self.bytes = 0;
            return;
        }
        self.bytes = next_bytes;
        self.values.insert(value);
    }

    pub fn extend_from_iter<I: IntoIterator<Item = String>>(&mut self, iter: I) {
        for value in iter {
            if self.exhausted {
                break;
            }
            self.insert(value);
        }
    }

    pub fn merge(&mut self, other: Self) {
        if other.exhausted {
            self.exhausted = true;
            self.values.clear();
            self.bytes = 0;
            return;
        }
        self.extend_from_iter(other.values);
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.values.len()
    }

    #[cfg(test)]
    pub fn total_bytes(&self) -> usize {
        self.bytes
    }
}

fn strip_leaked_defaults(
    field: &Value,
    next: &mut Draft,
    choice_provenance: &BoundedProvenance,
    hidden_provenance: &BoundedProvenance,
) {
    if field["hidden"] == true || (choice_provenance.is_empty() && hidden_provenance.is_empty()) {
        return;
    }
    let blocked = |s: &str| choice_provenance.contains(s) || hidden_provenance.contains(s);
    let scalar_default: Option<String> =
        field["default"].as_str().map(str::to_string).or_else(|| {
            matches!(field["type"].as_str(), Some("number" | "integer"))
                .then(|| {
                    field["default"]
                        .as_f64()
                        .filter(|n| n.is_finite())
                        .map(|_| field["default"].to_string())
                })
                .flatten()
        });
    if let Some(raw) = scalar_default.as_deref()
        && blocked(raw)
    {
        if field["type"] != "boolean" && next.edit.text == raw {
            next.edit = TextEdit::new("");
            next.edit_baseline.clear();
            next.has_string_value = false;
        }
        if next.custom.text == raw {
            next.custom = TextEdit::new("");
            next.custom_baseline.clear();
        }
    }
    if field["type"] == "multiselect" {
        next.preserved_custom.retain(|item| !blocked(item));
        next.preserved_custom_selected.retain(|item| !blocked(item));
        if let Some(items) = &mut next.multiselect_order {
            items.retain(|entry| {
                entry.source == MultiselectOrderSource::Selected || !blocked(&entry.value)
            });
        }
        if !next.custom.text.is_empty()
            && remove_promoted_lines(&mut next.custom, |trimmed| blocked(trimmed))
        {
            next.custom_baseline = next.custom.text.clone();
        }
    }
}

fn collect_choice_provenance(draft: &mut Draft) -> BoundedProvenance {
    let mut provenance = std::mem::take(&mut draft.prior_choice_values);
    if matches!(
        draft.kind,
        Some(FieldKind::StringOptions | FieldKind::Multiselect)
    ) {
        if let Some(prev_opts) = draft.declared_options.take() {
            provenance.extend_from_iter(prev_opts);
        }
        if let Some(prev_choice) = draft.choice.take() {
            provenance.insert(prev_choice);
        }
        provenance.extend_from_iter(draft.selected.iter().cloned());
    }
    provenance
}

fn collect_hidden_provenance(draft: &mut Draft) -> BoundedProvenance {
    let mut provenance = std::mem::take(&mut draft.prior_hidden_values);
    if draft.hidden_only {
        if let Some(items) = &draft.hidden_multiselect {
            provenance.extend_from_iter(items.iter().cloned());
        }
        if let Some(val) = draft.hidden_value.as_ref() {
            provenance.insert(val.clone());
        }
        if let Some(choice) = draft.choice.as_ref() {
            provenance.insert(choice.clone());
        }
    }
    provenance
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MultiselectOrderSource {
    Selected,
    PreservedCustom,
    CustomText,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MultiselectOrderEntry {
    pub value: String,
    pub source: MultiselectOrderSource,
    pub count: usize,
}

#[derive(Clone)]
pub struct Draft {
    pub owner: Arc<FormOwner>,
    pub edit: TextEdit,
    pub custom: TextEdit,
    pub edit_baseline: String,
    pub custom_baseline: String,
    pub choice: Option<String>,
    pub selected: BTreeSet<String>,
    pub preserved_custom: Vec<String>,
    pub preserved_custom_selected: BTreeSet<String>,
    pub multiselect_order: Option<Vec<MultiselectOrderEntry>>,
    pub oversized_multiselect_default: bool,
    pub has_string_value: bool,
    pub explicitly_cleared_empty: bool,
    pub hidden_multiselect: Option<Vec<String>>,
    pub hidden_multiselect_invalid: bool,
    pub declared_options: Option<BTreeSet<String>>,
    pub prior_choice_values: BoundedProvenance,
    pub prior_hidden_values: BoundedProvenance,
    pub hidden_value: Option<String>,
    pub hidden_only: bool,
    pub kind: Option<FieldKind>,
    pub dirty: bool,
    pub text_dirty: Cell<bool>,
    pub custom_dirty: Cell<bool>,
    pub custom_was_focused: bool,
    pub option_desc_reveals: HashMap<String, usize>,
    pub external_url: Option<String>,
    pub external_acknowledged: bool,
    pub external_link_failed: bool,
    pub external_link_seq: u64,
    pub server_rejected_value: Option<Value>,
    pub server_rejected_schema: Option<Value>,
}
impl Draft {
    pub fn toggle_external_acknowledged(&mut self) {
        self.external_acknowledged = !self.external_acknowledged;
        self.dirty = true;
    }
    pub fn set_server_rejected(&mut self, field: Value, value: Value) {
        self.server_rejected_schema = Some(field);
        self.server_rejected_value = Some(value);
    }
    pub fn clear_server_rejected(&mut self) {
        self.server_rejected_schema = None;
        self.server_rejected_value = None;
    }
    pub fn is_server_rejected(&self, field: &Value, candidate: &str) -> bool {
        self.server_rejected_schema.as_ref() == Some(field)
            && self.server_rejected_value.as_ref().and_then(Value::as_str) == Some(candidate)
    }
    pub fn choose(&mut self, value: &str) {
        self.edit = TextEdit::new(value);
        if !value.is_empty() {
            self.explicitly_cleared_empty = false;
        }
        self.dirty = true;
    }
    pub fn clear_free_string(&mut self) {
        self.edit = TextEdit::new("");
        self.edit_baseline.clear();
        self.has_string_value = false;
        self.explicitly_cleared_empty = true;
        self.clear_server_rejected();
        self.dirty = true;
        self.text_dirty.set(true);
    }
    pub fn choose_option(&mut self, value: &str) {
        self.choice = Some(value.into());
        self.has_string_value = false;
        if !self.custom.text.is_empty() {
            self.custom = TextEdit::new("");
            self.custom_baseline.clear();
        }
        self.dirty = true;
    }
    pub fn clear_choice(&mut self) {
        let cleared_choice = self.choice.take().is_some();
        let cleared_empty = std::mem::take(&mut self.has_string_value);
        let cleared_custom = if !self.custom.text.is_empty() {
            self.custom = TextEdit::new("");
            self.custom_baseline.clear();
            true
        } else {
            false
        };
        if cleared_choice || cleared_empty || cleared_custom {
            self.dirty = true;
        }
    }
    /// Parse non-empty custom multiselect entries once (bailing out in O(1) when the draft
    /// exceeds the 20,000 UTF-16 code-unit limit) so rendering can test all checkboxes in O(1).
    pub fn custom_multiselect_values(&self) -> HashSet<String> {
        if self.custom.text.is_empty() || exceeds_custom_input_budget(&self.custom.text) {
            return HashSet::new();
        }
        parse_custom_entries(&self.custom.text)
            .into_iter()
            .filter(|entry| !entry.value.is_empty())
            .map(|entry| entry.value)
            .collect()
    }
    pub fn clear_multiselect(&mut self) {
        self.oversized_multiselect_default = false;
        self.selected.clear();
        self.preserved_custom_selected.clear();
        self.multiselect_order = None;
        if !self.custom.text.is_empty() {
            self.custom = TextEdit::new("");
            self.custom_baseline.clear();
        }
        self.custom_dirty.set(false);
        self.dirty = true;
        self.text_dirty.set(true);
    }
    pub fn toggle(&mut self, value: &str) {
        if self.oversized_multiselect_default {
            return;
        }
        let in_selected = self.selected.contains(value);
        let in_custom = !value.is_empty()
            && !self.custom.text.is_empty()
            && !exceeds_custom_input_budget(&self.custom.text)
            && parse_custom_entries(&self.custom.text)
                .iter()
                .any(|entry| !entry.value.is_empty() && entry.value == value);
        if in_selected || in_custom {
            self.selected.remove(value);
            if in_custom {
                let was_custom_edited = self.is_custom_edited();
                if remove_promoted_lines(&mut self.custom, |decoded| {
                    !decoded.is_empty() && decoded == value
                }) {
                    self.custom_baseline = self.custom.text.clone();
                    if was_custom_edited {
                        self.custom_dirty.set(true);
                    }
                    self.text_dirty.set(true);
                }
            }
            if let Some(order) = &mut self.multiselect_order {
                order.retain(|entry| entry.value != value);
            }
        } else {
            self.selected.insert(value.into());
            self.multiselect_order
                .get_or_insert_with(Vec::new)
                .push(MultiselectOrderEntry {
                    value: value.into(),
                    source: MultiselectOrderSource::Selected,
                    count: 1,
                });
        }
        self.dirty = true;
    }
    pub fn toggle_preserved_custom(&mut self, value: &str) {
        if self.oversized_multiselect_default {
            return;
        }
        if self.preserved_custom_selected.remove(value) {
            if let Some(order) = &mut self.multiselect_order {
                order.retain(|entry| entry.value != value);
            }
        } else {
            self.preserved_custom_selected.insert(value.into());
            self.multiselect_order
                .get_or_insert_with(Vec::new)
                .push(MultiselectOrderEntry {
                    value: value.into(),
                    source: MultiselectOrderSource::PreservedCustom,
                    count: 1,
                });
        }
        self.dirty = true;
    }
    pub fn editor(&mut self) -> &mut TextEdit {
        if self.edit.text != self.edit_baseline {
            self.text_dirty.set(true);
        }
        if !self.edit.text.is_empty() {
            self.explicitly_cleared_empty = false;
        }
        &mut self.edit
    }
    pub fn custom_editor(&mut self) -> &mut TextEdit {
        if self.custom.text != self.custom_baseline {
            self.text_dirty.set(true);
            self.custom_dirty.set(true);
        }
        if !self.custom.text.is_empty() {
            self.choice = None;
        }
        &mut self.custom
    }
    /// Commit custom multiselect entries into `multiselect_order` on blur (promoting newly entered
    /// declared options into `selected` when present), preserving exact typed wire order (matching
    /// Solid) so subsequent checkbox toggles append after committed custom answers while later text
    /// edits replace only `CustomText` occurrences.
    pub fn reconcile_committed_multiselect_custom(
        &mut self,
        options: &[NormalizedOption<'_>],
    ) -> bool {
        self.custom_was_focused = self.custom.focused;
        if self.kind != Some(FieldKind::Multiselect)
            || self.oversized_multiselect_default
            || exceeds_custom_input_budget(&self.custom.text)
        {
            return false;
        }
        let was_edited = self.is_custom_edited();
        if self.custom.text.is_empty() && !was_edited {
            return false;
        }
        let parsed: Vec<String> = parse_custom_entries(&self.custom.text)
            .into_iter()
            .filter(|entry| !entry.value.is_empty())
            .map(|entry| entry.value)
            .collect();
        let mut to_promote = Vec::new();
        let mut seen_promote = HashSet::new();
        for value in &parsed {
            if options.iter().any(|o| o.value == value.as_str())
                && !self.selected.contains(value.as_str())
                && seen_promote.insert(value.as_str())
            {
                to_promote.push(value.clone());
            }
        }
        if to_promote.is_empty() && !was_edited {
            return false;
        }
        // Snapshot the exact pre-blur wire sequence (`selected` / `preserved_custom_selected` in
        // their existing order, followed by the user-typed custom entries in exact typed order)
        // while tagging each occurrence's source so later text edits only replace `CustomText`
        // occurrences and never leave ghost duplicates from promoted checkboxes.
        let mut exact_order = Vec::new();
        let mut emitted_selected = HashSet::new();
        let mut emitted_preserved = HashSet::new();
        if let Some(prev_order) = &self.multiselect_order {
            for entry in prev_order {
                match entry.source {
                    MultiselectOrderSource::Selected => {
                        if self.selected.contains(&entry.value) {
                            emitted_selected.insert(entry.value.clone());
                            exact_order.push(entry.clone());
                        }
                    }
                    MultiselectOrderSource::PreservedCustom => {
                        if self.preserved_custom_selected.contains(&entry.value)
                            && !options.iter().any(|o| o.value == entry.value.as_str())
                        {
                            emitted_preserved.insert(entry.value.clone());
                            exact_order.push(entry.clone());
                        }
                    }
                    MultiselectOrderSource::CustomText => {}
                }
            }
        }
        for item in &self.selected {
            if !emitted_selected.contains(item) {
                exact_order.push(MultiselectOrderEntry {
                    value: item.clone(),
                    source: MultiselectOrderSource::Selected,
                    count: 1,
                });
            }
        }
        for item in &self.preserved_custom {
            if self.preserved_custom_selected.contains(item)
                && !options.iter().any(|o| o.value == item.as_str())
                && !emitted_preserved.contains(item)
            {
                exact_order.push(MultiselectOrderEntry {
                    value: item.clone(),
                    source: MultiselectOrderSource::PreservedCustom,
                    count: 1,
                });
            }
        }
        let mut promote_once: HashSet<String> = to_promote.iter().cloned().collect();
        for value in parsed {
            let source = if promote_once.remove(&value) {
                MultiselectOrderSource::Selected
            } else {
                MultiselectOrderSource::CustomText
            };
            exact_order.push(MultiselectOrderEntry {
                value,
                source,
                count: 1,
            });
        }

        if !to_promote.is_empty() {
            let mut remaining_removals: HashSet<String> = to_promote.iter().cloned().collect();
            remove_promoted_lines(&mut self.custom, |decoded| {
                remaining_removals.remove(decoded)
            });
            for value in to_promote {
                self.selected.insert(value);
            }
        }
        self.multiselect_order = Some(exact_order);
        self.custom_baseline = self.custom.text.clone();
        self.dirty = true;
        self.text_dirty.set(true);
        self.custom_dirty.set(false);
        true
    }
    pub fn is_dirty(&self) -> bool {
        if self.edit.text != self.edit_baseline || self.custom.text != self.custom_baseline {
            self.text_dirty.set(true);
        }
        if self.custom.text != self.custom_baseline {
            self.custom_dirty.set(true);
        }
        self.dirty || self.text_dirty.get()
    }
    pub fn reveal_option_description(&mut self, value: &str) {
        let entry = self.option_desc_reveals.entry(value.into()).or_insert(0);
        *entry = entry.saturating_add(1);
    }
    pub fn option_description_reveals(&self, value: &str) -> usize {
        self.option_desc_reveals.get(value).copied().unwrap_or(0)
    }
    pub fn is_custom_edited(&self) -> bool {
        if self.custom.text != self.custom_baseline {
            self.custom_dirty.set(true);
            self.text_dirty.set(true);
        }
        self.custom_dirty.get()
    }
}
impl Default for Draft {
    fn default() -> Self {
        Self {
            owner: Default::default(),
            edit: TextEdit::new(""),
            custom: TextEdit::new(""),
            edit_baseline: String::new(),
            custom_baseline: String::new(),
            choice: None,
            selected: BTreeSet::new(),
            preserved_custom: Vec::new(),
            preserved_custom_selected: BTreeSet::new(),
            multiselect_order: None,
            oversized_multiselect_default: false,
            has_string_value: false,
            explicitly_cleared_empty: false,
            hidden_multiselect: None,
            hidden_multiselect_invalid: false,
            declared_options: None,
            prior_choice_values: BoundedProvenance::default(),
            prior_hidden_values: BoundedProvenance::default(),
            hidden_value: None,
            hidden_only: false,
            kind: None,
            dirty: false,
            text_dirty: Cell::new(false),
            custom_dirty: Cell::new(false),
            custom_was_focused: false,
            option_desc_reveals: HashMap::new(),
            external_url: None,
            external_acknowledged: false,
            external_link_failed: false,
            external_link_seq: 0,
            server_rejected_value: None,
            server_rejected_schema: None,
        }
    }
}
pub type Drafts = HashMap<(String, String), Draft>;

fn all_declared_option_values(field: &Value) -> BTreeSet<String> {
    field["options"]
        .as_array()
        .map(|opts| {
            opts.iter()
                .filter_map(|o| o["value"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

fn declared_option_set(field: &Value) -> Option<BTreeSet<String>> {
    has_declared_options(field).then(|| all_declared_option_values(field))
}

fn fresh_draft(field: &Value, owner: &Arc<FormOwner>) -> Draft {
    let declared = declared_option_set(field);
    let hidden = field["hidden"] == true && field["type"] != "external";
    let mut d = Draft {
        owner: owner.clone(),
        kind: Some(field_kind(field)),
        declared_options: declared.clone(),
        hidden_only: hidden,
        external_url: external_url(field),
        ..Default::default()
    };
    let value = &field["default"];
    if field["type"] == "multiselect" {
        if let Some(opts) = &declared {
            d.prior_choice_values.extend_from_iter(opts.iter().cloned());
        }
        if hidden {
            if let Some(values) = value.as_array() {
                if values.len() > 64 {
                    d.oversized_multiselect_default = true;
                } else {
                    let allowed = normalized_options(field);
                    let mut items = Vec::with_capacity(values.len());
                    for entry in values {
                        if let Some(raw) = entry.as_str() {
                            if allowed.iter().any(|opt| opt.value == raw)
                                || declared.as_ref().is_some_and(|all| all.contains(raw))
                            {
                                d.prior_choice_values.insert(raw.to_string());
                            }
                            d.prior_hidden_values.insert(raw.to_string());
                            items.push(raw.to_string());
                        } else {
                            d.hidden_multiselect_invalid = true;
                        }
                    }
                    d.hidden_multiselect = Some(items);
                }
            } else if !value.is_null() {
                d.hidden_multiselect_invalid = true;
            }
        } else if let Some(values) = value.as_array() {
            if values.len() > 4096 {
                d.oversized_multiselect_default = true;
            } else {
                let allowed = normalized_options(field);
                let allow_custom = field["custom"] == true;
                let mut seen_preserved = HashSet::new();
                let mut editable_custom = Vec::new();
                let mut editable_utf16 = 0usize;
                let mut raw_default: Vec<MultiselectOrderEntry> = Vec::new();
                let mut overflow = false;
                for raw in values.iter().filter_map(Value::as_str) {
                    let is_allowed = allowed.iter().any(|opt| opt.value == raw);
                    let is_any_declared =
                        is_allowed || declared.as_ref().is_some_and(|all| all.contains(raw));
                    if is_allowed {
                        d.selected.insert(raw.to_string());
                        d.prior_choice_values.insert(raw.to_string());
                        if let Some(last) = raw_default.last_mut()
                            && last.value == raw
                            && last.source == MultiselectOrderSource::Selected
                        {
                            last.count = last.count.saturating_add(1);
                        } else {
                            raw_default.push(MultiselectOrderEntry {
                                value: raw.to_string(),
                                source: MultiselectOrderSource::Selected,
                                count: 1,
                            });
                        }
                    } else if is_any_declared {
                        // Declared outside the 64-option render cap: never hydrate into visible custom text.
                        d.prior_choice_values.insert(raw.to_string());
                    } else if allow_custom {
                        if !is_line_editable_custom(raw) {
                            if let Some(last) = raw_default.last_mut()
                                && last.value == raw
                                && last.source == MultiselectOrderSource::PreservedCustom
                            {
                                last.count = last.count.saturating_add(1);
                            } else {
                                raw_default.push(MultiselectOrderEntry {
                                    value: raw.to_string(),
                                    source: MultiselectOrderSource::PreservedCustom,
                                    count: 1,
                                });
                            }
                            if seen_preserved.insert(raw.to_string()) {
                                d.preserved_custom.push(raw.to_string());
                                d.preserved_custom_selected.insert(raw.to_string());
                            }
                        } else {
                            let sep_units = usize::from(!editable_custom.is_empty());
                            editable_utf16 = editable_utf16
                                .saturating_add(sep_units)
                                .saturating_add(raw.encode_utf16().count());
                            if editable_custom.len() >= 64 || editable_utf16 > 20_000 {
                                overflow = true;
                                break;
                            }
                            raw_default.push(MultiselectOrderEntry {
                                value: raw.to_string(),
                                source: MultiselectOrderSource::CustomText,
                                count: 1,
                            });
                            editable_custom.push(raw);
                        }
                    }
                    if raw_default.len() > 64 || d.preserved_custom.len() > 64 {
                        overflow = true;
                        break;
                    }
                }
                if overflow {
                    d.selected.clear();
                    d.preserved_custom.clear();
                    d.preserved_custom_selected.clear();
                    d.multiselect_order = None;
                    d.custom = TextEdit::new("");
                    d.oversized_multiselect_default = true;
                } else {
                    d.multiselect_order = Some(raw_default);
                    if !editable_custom.is_empty() {
                        d.custom = TextEdit::new(editable_custom.join("\n"));
                    }
                }
            }
        }
    } else if field["type"] == "string" && has_declared_options(field) {
        if let Some(opts) = &declared {
            d.prior_choice_values.extend_from_iter(opts.iter().cloned());
        }
        if let Some(raw) = value.as_str() {
            if hidden {
                d.prior_hidden_values.insert(raw.to_string());
            }
            let allowed = normalized_options(field);
            let is_allowed = allowed.iter().any(|opt| opt.value == raw);
            let is_any_declared =
                is_allowed || declared.as_ref().is_some_and(|all| all.contains(raw));
            if is_allowed {
                d.choice = Some(raw.to_string());
                d.prior_choice_values.insert(raw.to_string());
            } else if is_any_declared {
                // Declared outside the 64-option render cap: never hydrate into visible custom text.
                d.prior_choice_values.insert(raw.to_string());
                if hidden {
                    d.hidden_value = Some(raw.to_string());
                }
            } else if hidden {
                d.hidden_value = Some(raw.to_string());
            } else if field["custom"] == true {
                if raw.is_empty() {
                    d.has_string_value = true;
                } else {
                    d.custom = TextEdit::new(raw);
                }
            }
        }
    } else if matches!(field["type"].as_str(), Some("number" | "integer")) {
        if let Some(n) = value.as_f64().filter(|n| n.is_finite()) {
            let formatted = value.to_string();
            if hidden {
                d.prior_hidden_values.insert(formatted.clone());
                d.hidden_value = Some(formatted);
            } else {
                let _ = n;
                d.edit = TextEdit::new(formatted);
            }
        }
    } else if field["type"] == "string" {
        if let Some(raw) = value.as_str() {
            if hidden {
                d.prior_hidden_values.insert(raw.to_string());
                d.hidden_value = Some(raw.to_string());
            } else {
                d.edit = TextEdit::new(raw);
                d.has_string_value = true;
            }
        }
    } else if !value.is_null() {
        let formatted = value
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| value.to_string());
        if hidden {
            d.hidden_value = Some(formatted);
        } else {
            d.edit = TextEdit::new(formatted);
        }
    } else if field["type"] == "boolean" && !hidden {
        d.edit = TextEdit::new("false");
    }
    d.edit_baseline = d.edit.text.clone();
    d.custom_baseline = d.custom.text.clone();
    d
}

#[cfg(test)]
pub fn seed(forms: &[Form], drafts: &mut Drafts) {
    seed_with_coverage(forms, drafts, true);
}

pub(super) fn seed_with_coverage(forms: &[Form], drafts: &mut Drafts, complete: bool) {
    drafts.retain(
        |(id, key), draft| match forms.iter().find(|f| f.id == *id) {
            Some(form) => form.fields.iter().any(|v| v["key"] == key.as_str()),
            None => !complete && draft.is_dirty(),
        },
    );
    for form in forms {
        let owner = Arc::new(form.owner.clone());
        for field in &form.fields {
            let key = field["key"].as_str().unwrap_or_default().to_string();
            let id = (form.id.clone(), key);
            let kind = field_kind(field);
            let Some(draft) = drafts.get_mut(&id) else {
                drafts.insert(id, fresh_draft(field, &owner));
                continue;
            };
            draft.owner = owner.clone();
            if draft
                .server_rejected_schema
                .as_ref()
                .is_some_and(|schema| schema != field)
            {
                draft.clear_server_rejected();
            }
            let hidden = field["hidden"] == true && field["type"] != "external";
            let draft_empty = draft.edit.text.is_empty()
                && draft.custom.text.is_empty()
                && draft.choice.is_none()
                && draft.selected.is_empty()
                && draft.preserved_custom_selected.is_empty()
                && !draft.external_acknowledged;
            // Fields seeded while hidden, or untouched/empty visible fields that become hidden,
            // reseed cleanly from the current schema while preserving lifetime choice provenance
            // and never leaking hidden defaults into visible editors.
            if draft.hidden_only || (hidden && (!draft.is_dirty() || draft_empty)) {
                let hidden_provenance = collect_hidden_provenance(draft);
                let choice_provenance = collect_choice_provenance(draft);
                let mut next = fresh_draft(field, &owner);
                strip_leaked_defaults(field, &mut next, &choice_provenance, &hidden_provenance);
                next.prior_choice_values.merge(choice_provenance);
                next.prior_hidden_values.merge(hidden_provenance);
                next.server_rejected_schema = draft.server_rejected_schema.take();
                next.server_rejected_value = draft.server_rejected_value.take();
                *draft = next;
                continue;
            }
            // Reseed incompatible drafts on field-kind transitions, carry choice provenance across
            // the field's lifetime, and keep hidden protocol defaults separate from display copy.
            if let Some(prev) = draft.kind
                && prev != kind
            {
                let hidden_provenance = collect_hidden_provenance(draft);
                let choice_provenance = collect_choice_provenance(draft);
                match (prev, kind) {
                    (FieldKind::StringOptions, FieldKind::StringFree) => {
                        let authored = std::mem::take(&mut draft.custom.text);
                        if !authored.is_empty() {
                            draft.edit = TextEdit::new(authored);
                            draft.edit_baseline = draft.edit.text.clone();
                            draft.custom = TextEdit::new("");
                            draft.custom_baseline.clear();
                            draft.selected.clear();
                            draft.preserved_custom.clear();
                            draft.preserved_custom_selected.clear();
                            draft.multiselect_order = None;
                            draft.oversized_multiselect_default = false;
                            draft.hidden_multiselect = None;
                            draft.hidden_multiselect_invalid = false;
                            draft.hidden_value = None;
                            draft.prior_choice_values = choice_provenance;
                            draft.prior_hidden_values = hidden_provenance;
                            draft.option_desc_reveals.clear();
                            draft.kind = Some(kind);
                            continue;
                        }
                        let mut next = fresh_draft(field, &owner);
                        strip_leaked_defaults(
                            field,
                            &mut next,
                            &choice_provenance,
                            &hidden_provenance,
                        );
                        next.prior_choice_values.merge(choice_provenance);
                        next.prior_hidden_values.merge(hidden_provenance);
                        *draft = next;
                        continue;
                    }
                    (FieldKind::StringFree, FieldKind::StringOptions) => {
                        if !draft.is_dirty() && draft.edit.text.is_empty() {
                            let mut next = fresh_draft(field, &owner);
                            strip_leaked_defaults(
                                field,
                                &mut next,
                                &choice_provenance,
                                &hidden_provenance,
                            );
                            next.prior_choice_values.merge(choice_provenance);
                            next.prior_hidden_values.merge(hidden_provenance);
                            *draft = next;
                            continue;
                        }
                        draft.hidden_value = None;
                        draft.prior_choice_values = choice_provenance;
                        draft.prior_hidden_values = hidden_provenance;
                        draft.kind = Some(kind);
                    }
                    _ => {
                        let mut next = fresh_draft(field, &owner);
                        strip_leaked_defaults(
                            field,
                            &mut next,
                            &choice_provenance,
                            &hidden_provenance,
                        );
                        next.prior_choice_values.merge(choice_provenance);
                        next.prior_hidden_values.merge(hidden_provenance);
                        *draft = next;
                        continue;
                    }
                }
            } else {
                draft.kind = Some(kind);
            }

            // Reconcile retained drafts against the field's current schema without mutating
            // untouched editors or selecting options that were already declared before refresh.
            let current_options = declared_option_set(field);
            if kind == FieldKind::Multiselect {
                if let Some(opts) = &current_options {
                    draft
                        .prior_choice_values
                        .extend_from_iter(opts.iter().cloned());
                }
                if !draft.edit.text.is_empty() {
                    draft.edit = TextEdit::new("");
                    draft.edit_baseline.clear();
                }
                draft.choice = None;
                let allowed = normalized_options(field);
                let allow_custom = field["custom"] == true;
                let prev_options = draft.declared_options.as_ref();
                let newly_declared: HashSet<_> = allowed
                    .iter()
                    .map(|opt| opt.value)
                    .filter(|value| prev_options.is_none_or(|prev| !prev.contains(*value)))
                    .collect();
                // Capture pending edits in wire order before refresh promotes every occurrence.
                if !newly_declared.is_empty()
                    && draft.is_custom_edited()
                    && parse_custom_entries(&draft.custom.text)
                        .iter()
                        .any(|entry| newly_declared.contains(entry.value.as_str()))
                {
                    draft.reconcile_committed_multiselect_custom(&[]);
                }
                if has_declared_options(field) {
                    draft.selected.retain(|selected| {
                        allowed.iter().any(|opt| opt.value == selected.as_str())
                    });
                }
                let mut remaining_preserved = Vec::new();
                let mut remaining_preserved_selected = BTreeSet::new();
                let mut promoted_preserved = HashSet::new();
                for item in std::mem::take(&mut draft.preserved_custom) {
                    let was_selected = draft.preserved_custom_selected.contains(&item);
                    if newly_declared.contains(item.as_str()) {
                        if was_selected {
                            promoted_preserved.insert(item.clone());
                            draft.selected.insert(item);
                        }
                    } else if allowed.iter().any(|opt| opt.value == item.as_str()) {
                        // Already declared: declared checkboxes own its selection state.
                    } else if allow_custom {
                        if was_selected {
                            remaining_preserved_selected.insert(item.clone());
                        }
                        remaining_preserved.push(item);
                    }
                }
                draft.preserved_custom = remaining_preserved;
                draft.preserved_custom_selected = remaining_preserved_selected;
                let custom_oversized = exceeds_custom_input_budget(&draft.custom.text);
                let mut newly_selected_counts: HashMap<String, usize> = HashMap::new();
                if !draft.custom.text.is_empty() {
                    // Promote newly declared custom lines first (skipping oversized drafts so
                    // refresh never allocates unbounded entries and retains the text for the user
                    // to trim), then discard any remaining custom text when custom input is disabled.
                    if !custom_oversized {
                        let mut newly_selected = Vec::new();
                        let was_dirty = draft.is_dirty();
                        if remove_promoted_lines(&mut draft.custom, |trimmed| {
                            if newly_declared.contains(trimmed) {
                                newly_selected.push(trimmed.to_string());
                                true
                            } else {
                                false
                            }
                        }) {
                            draft.custom_baseline = draft.custom.text.clone();
                            if was_dirty {
                                draft.text_dirty.set(true);
                            }
                        }
                        for item in newly_selected {
                            *newly_selected_counts.entry(item.clone()).or_insert(0) += 1;
                            draft.selected.insert(item);
                        }
                    }
                    if !allow_custom && !draft.custom.text.is_empty() {
                        draft.custom = TextEdit::new("");
                        draft.custom_baseline.clear();
                    }
                }
                if let Some(raw_items) = &mut draft.multiselect_order {
                    if !promoted_preserved.is_empty() {
                        for entry in raw_items.iter_mut() {
                            if entry.source == MultiselectOrderSource::PreservedCustom
                                && promoted_preserved.contains(&entry.value)
                            {
                                entry.source = MultiselectOrderSource::Selected;
                            }
                        }
                    }
                    if !newly_selected_counts.is_empty() {
                        for entry in raw_items.iter_mut() {
                            if entry.source == MultiselectOrderSource::CustomText
                                && let Some(rem) = newly_selected_counts.get_mut(&entry.value)
                                && *rem > 0
                            {
                                *rem -= 1;
                                entry.source = MultiselectOrderSource::Selected;
                            }
                        }
                    }
                    if custom_oversized {
                        raw_items.retain(|entry| match entry.source {
                            MultiselectOrderSource::Selected => {
                                draft.selected.contains(&entry.value)
                            }
                            MultiselectOrderSource::PreservedCustom => {
                                draft.preserved_custom_selected.contains(&entry.value)
                            }
                            MultiselectOrderSource::CustomText => allow_custom,
                        });
                    } else {
                        let custom_entries: HashSet<String> =
                            parse_custom_entries(&draft.custom.text)
                                .into_iter()
                                .map(|e| e.value)
                                .collect();
                        raw_items.retain(|entry| match entry.source {
                            MultiselectOrderSource::Selected => {
                                draft.selected.contains(&entry.value)
                            }
                            MultiselectOrderSource::PreservedCustom => {
                                draft.preserved_custom_selected.contains(&entry.value)
                            }
                            MultiselectOrderSource::CustomText => {
                                allow_custom && custom_entries.contains(&entry.value)
                            }
                        });
                    }
                }
            } else if kind == FieldKind::StringOptions {
                draft.selected.clear();
                draft.preserved_custom.clear();
                draft.preserved_custom_selected.clear();
                draft.multiselect_order = None;
                draft.oversized_multiselect_default = false;
                draft.hidden_multiselect = None;
                draft.hidden_multiselect_invalid = false;
                let allowed = normalized_options(field);
                let allow_custom = field["custom"] == true;
                let prev_options = draft.declared_options.as_ref();
                let is_newly_declared = |val: &str| {
                    allowed.iter().any(|opt| opt.value == val)
                        && prev_options.is_none_or(|prev| !prev.contains(val))
                };
                if let Some(opts) = &current_options {
                    draft
                        .prior_choice_values
                        .extend_from_iter(opts.iter().cloned());
                }
                if draft
                    .choice
                    .as_deref()
                    .is_some_and(|chosen| !allowed.iter().any(|opt| opt.value == chosen))
                {
                    draft.choice = None;
                }
                if !draft.edit.text.is_empty() {
                    let prior = std::mem::take(&mut draft.edit.text);
                    draft.edit = TextEdit::new("");
                    draft.edit_baseline.clear();
                    if allowed.iter().any(|opt| opt.value == prior.as_str()) {
                        draft.choice = Some(prior);
                        if !draft.custom.text.is_empty() {
                            draft.custom = TextEdit::new("");
                            draft.custom_baseline.clear();
                        }
                    } else if allow_custom && draft.custom.text.is_empty() {
                        draft.custom = TextEdit::new(prior);
                        draft.custom_baseline = draft.custom.text.clone();
                    }
                }
                if !draft.custom.text.is_empty() {
                    if is_newly_declared(draft.custom.text.as_str()) {
                        draft.choice = Some(draft.custom.text.clone());
                        draft.custom = TextEdit::new("");
                        draft.custom_baseline.clear();
                    } else if !allow_custom {
                        draft.custom = TextEdit::new("");
                        draft.custom_baseline.clear();
                    }
                }
            } else {
                draft.selected.clear();
                draft.preserved_custom.clear();
                draft.preserved_custom_selected.clear();
                draft.multiselect_order = None;
                draft.oversized_multiselect_default = false;
                draft.hidden_multiselect = None;
                draft.hidden_multiselect_invalid = false;
                draft.choice = None;
                if kind == FieldKind::External {
                    let next_url = external_url(field);
                    if draft.external_url != next_url {
                        draft.external_url = next_url;
                        draft.external_acknowledged = false;
                        draft.external_link_failed = false;
                        draft.external_link_seq = draft.external_link_seq.wrapping_add(1);
                    }
                    draft.hidden_value = None;
                } else if kind == FieldKind::StringFree {
                    if !hidden {
                        draft.hidden_value = None;
                    } else if draft.edit.text.is_empty() {
                        draft.hidden_value = field["default"].as_str().map(str::to_string);
                    }
                    if draft.edit.text.is_empty() && !draft.custom.text.is_empty() {
                        draft.edit = TextEdit::new(&draft.custom.text);
                        draft.edit_baseline = draft.edit.text.clone();
                    }
                } else if hidden && draft.edit.text.is_empty() {
                    let seeded = fresh_draft(field, &owner);
                    draft.hidden_value = seeded.hidden_value;
                } else {
                    draft.hidden_value = None;
                }
                if !draft.custom.text.is_empty() {
                    draft.custom = TextEdit::new("");
                    draft.custom_baseline.clear();
                }
            }
            if let Some(opts) = &current_options {
                draft.option_desc_reveals.retain(|k, _| opts.contains(k));
            } else {
                draft.option_desc_reveals.clear();
            }
            draft.declared_options = current_options;
        }
    }
}
fn json_value_eq(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => {
            x == y || matches!((x.as_f64(), y.as_f64()), (Some(xf), Some(yf)) if xf == yf)
        }
        _ => a == b,
    }
}

pub fn active(field: &Value, values: &serde_json::Map<String, Value>) -> bool {
    if field["type"] == "external" {
        return true;
    }
    field["when"].as_array().is_none_or(|rules| {
        rules.iter().all(|rule| {
            let Some(value) = rule["key"].as_str().and_then(|k| values.get(k)) else {
                return false;
            };
            let equal = if let Some(items) = value.as_array() {
                items.iter().any(|item| json_value_eq(item, &rule["value"]))
            } else {
                json_value_eq(value, &rule["value"])
            };
            if rule["op"] == "eq" {
                equal
            } else if rule["op"] == "neq" {
                !equal
            } else {
                false
            }
        })
    })
}
#[cfg(test)]
pub fn supported(form: &Form) -> bool {
    let mut budget = string_constraints::MatchBudget::new();
    supported_budgeted(form, &mut budget)
}

pub fn supported_budgeted(form: &Form, budget: &mut string_constraints::MatchBudget) -> bool {
    let mut keys = BTreeSet::new();
    form.fields.iter().all(|f| {
        f["key"].as_str().is_some_and(|k| {
            !k.is_empty()
                && k.len() <= 256
                && !matches!(k, "__proto__" | "constructor" | "prototype")
                && keys.insert(k)
        }) && matches!(
            f["type"].as_str(),
            Some("string" | "number" | "integer" | "boolean" | "multiselect" | "external")
        ) && (f["when"].as_array().is_some()
            || (valid_options_shape(f)
                && valid_bounds(f)
                && string_constraints::valid_string_constraints(f)
                && !field_unanswerable_budgeted(f, budget)))
    })
}
pub fn free_string_has_explicit_empty(field: &Value, d: &Draft) -> bool {
    if field["type"] != "string"
        || has_declared_options(field)
        || field["required"] == true
        || field["hidden"] == true
        || !d.edit.text.is_empty()
        || d.explicitly_cleared_empty
    {
        return false;
    }
    if d.is_dirty() {
        let Ok(min_len) = parse_u64_bound(field, "minLength") else {
            return false;
        };
        if !min_len.is_none_or(|m| m == 0) {
            return false;
        }
        let mut budget = string_constraints::MatchBudget::new();
        string_constraints::matches_string_constraints_budgeted(field, "", &mut budget)
            .is_ok_and(|outcome| outcome != string_constraints::MatchOutcome::NoMatch)
    } else {
        d.has_string_value
    }
}

#[cfg(test)]
pub fn validate(field: &Value, d: &Draft) -> Result<Option<Value>, ValidationError> {
    let mut budget = string_constraints::MatchBudget::new();
    validate_budgeted(field, d, &mut budget)
}

#[cfg(test)]
pub fn validate_budgeted(
    field: &Value,
    d: &Draft,
    budget: &mut string_constraints::MatchBudget,
) -> Result<Option<Value>, ValidationError> {
    validate_budgeted_with_deferred_inner(field, d, budget, None).map(|(value, _)| value)
}

fn validate_budgeted_with_deferred(
    field: &Value,
    d: &Draft,
    budget: &mut string_constraints::MatchBudget,
) -> Result<(Option<Value>, bool), ValidationError> {
    validate_budgeted_with_deferred_inner(field, d, budget, None)
}

fn validate_budgeted_with_deferred_inner(
    field: &Value,
    d: &Draft,
    budget: &mut string_constraints::MatchBudget,
    rejected_when: Option<&mut Option<Value>>,
) -> Result<(Option<Value>, bool), ValidationError> {
    if !valid_options_shape(field)
        || !valid_bounds(field)
        || !string_constraints::valid_string_schema(field)
    {
        return Err(ValidationError::Unsupported);
    }
    let text = d.edit.text.as_str();
    if text.encode_utf16().count() > 20_000
        || d.custom.text.encode_utf16().count() > 20_000
        || d.choice
            .as_deref()
            .is_some_and(|c| c.encode_utf16().count() > 20_000)
        || d.hidden_value
            .as_deref()
            .is_some_and(|h| h.encode_utf16().count() > 20_000)
    {
        return Err(ValidationError::TooLong { max: 20_000 });
    }
    match field["type"].as_str() {
        Some("string") => {
            let min_len =
                parse_u64_bound(field, "minLength").map_err(|()| ValidationError::Unsupported)?;
            let max_len =
                parse_u64_bound(field, "maxLength").map_err(|()| ValidationError::Unsupported)?;
            if has_declared_options(field) {
                if !text.is_empty() {
                    return Err(ValidationError::Unsupported);
                }
                let allow_custom = field["custom"] == true;
                let hidden_explicit = field["hidden"] == true && d.custom.text.is_empty();
                let custom_opt = if hidden_explicit {
                    d.hidden_value.as_deref()
                } else if !d.custom.text.is_empty() {
                    Some(d.custom.text.as_str())
                } else {
                    None
                };
                if !allow_custom && custom_opt.is_some_and(|v| !v.is_empty()) {
                    return Err(ValidationError::Unsupported);
                }
                let (selected_text, from_custom) = if allow_custom
                    && let Some(custom_val) = custom_opt
                    && (!custom_val.is_empty() || hidden_explicit)
                {
                    (Some(custom_val), true)
                } else if let Some(choice) = d.choice.as_deref() {
                    (Some(choice), false)
                } else if allow_custom && !d.is_dirty() && d.has_string_value {
                    (Some(""), true)
                } else {
                    (None, false)
                };
                let Some(selected_text) = selected_text else {
                    return if field["required"] == true {
                        Err(ValidationError::Required)
                    } else {
                        Ok((None, false))
                    };
                };
                if field["required"] == true && selected_text.is_empty() {
                    return Err(ValidationError::Required);
                }
                let options = normalized_options(field);
                let is_declared = options.iter().any(|o| o.value == selected_text);
                if !from_custom && !is_declared {
                    return Err(ValidationError::SelectDeclaredOption);
                }
                let raw_options_empty = field["options"].as_array().is_some_and(Vec::is_empty);
                let normalized_dt = if from_custom
                    && raw_options_empty
                    && field["format"] == "date-time"
                    && !hidden_explicit
                    && d.is_dirty()
                {
                    if string_constraints::is_local_date_time_without_zone(selected_text) {
                        let Some(norm) =
                            string_constraints::normalize_edited_local_date_time(selected_text)
                        else {
                            return Err(ValidationError::InvalidFormat);
                        };
                        Some(norm)
                    } else {
                        None
                    }
                } else {
                    None
                };
                let effective = normalized_dt.as_deref().unwrap_or(selected_text);
                let n = effective.encode_utf16().count() as u64;
                if let Some(m) = min_len
                    && n < m
                {
                    return Err(ValidationError::TooShort { min: m });
                }
                if let Some(m) = max_len
                    && n > m
                {
                    return Err(ValidationError::TooLong { max: m });
                }
                match string_constraints::matches_string_constraints_budgeted(
                    field, effective, budget,
                )
                .map_err(|()| ValidationError::Unsupported)?
                {
                    string_constraints::MatchOutcome::Matched => {
                        return Ok((Some(json!(effective)), false));
                    }
                    string_constraints::MatchOutcome::NoMatch => {
                        return Err(ValidationError::InvalidFormat);
                    }
                    string_constraints::MatchOutcome::Deferred => {
                        if d.is_server_rejected(field, effective) {
                            if let Some(slot) = rejected_when {
                                *slot = Some(json!(effective));
                            }
                            return Err(ValidationError::InvalidFormat);
                        }
                        return Ok((Some(json!(effective)), true));
                    }
                }
            }
            let hidden_present =
                field["hidden"] == true && text.is_empty() && d.hidden_value.is_some();
            let empty_present = if text.is_empty() && !hidden_present && !d.explicitly_cleared_empty
            {
                if d.is_dirty() {
                    field["required"] != true
                        && min_len.is_none_or(|m| m == 0)
                        && string_constraints::matches_string_constraints_budgeted(
                            field, "", budget,
                        )
                        .is_ok_and(|outcome| outcome != string_constraints::MatchOutcome::NoMatch)
                } else {
                    d.has_string_value
                }
            } else {
                false
            };
            let effective_raw = if hidden_present {
                d.hidden_value.as_deref().unwrap_or("")
            } else {
                text
            };
            if effective_raw.is_empty() && !hidden_present && !empty_present {
                return if field["required"] == true {
                    Err(ValidationError::Required)
                } else {
                    Ok((None, false))
                };
            }
            if field["required"] == true && effective_raw.is_empty() {
                return Err(ValidationError::Required);
            }
            let normalized_dt = if field["format"] == "date-time" && !hidden_present && d.is_dirty()
            {
                if string_constraints::is_local_date_time_without_zone(effective_raw) {
                    let Some(norm) =
                        string_constraints::normalize_edited_local_date_time(effective_raw)
                    else {
                        return Err(ValidationError::InvalidFormat);
                    };
                    Some(norm)
                } else {
                    None
                }
            } else {
                None
            };
            let effective = normalized_dt.as_deref().unwrap_or(effective_raw);
            let n = effective.encode_utf16().count() as u64;
            if let Some(m) = min_len
                && n < m
            {
                return Err(ValidationError::TooShort { min: m });
            }
            if let Some(m) = max_len
                && n > m
            {
                return Err(ValidationError::TooLong { max: m });
            }
            match string_constraints::matches_string_constraints_budgeted(field, effective, budget)
                .map_err(|()| ValidationError::Unsupported)?
            {
                string_constraints::MatchOutcome::Matched => Ok((Some(json!(effective)), false)),
                string_constraints::MatchOutcome::NoMatch => Err(ValidationError::InvalidFormat),
                string_constraints::MatchOutcome::Deferred => {
                    if d.is_server_rejected(field, effective) {
                        if let Some(slot) = rejected_when {
                            *slot = Some(json!(effective));
                        }
                        return Err(ValidationError::InvalidFormat);
                    }
                    Ok((Some(json!(effective)), true))
                }
            }
        }
        Some("number" | "integer") => {
            let minimum =
                parse_f64_bound(field, "minimum").map_err(|()| ValidationError::Unsupported)?;
            let maximum =
                parse_f64_bound(field, "maximum").map_err(|()| ValidationError::Unsupported)?;
            let effective = if field["hidden"] == true && text.is_empty() {
                d.hidden_value.as_deref().unwrap_or("")
            } else {
                text
            };
            if effective.trim().is_empty() {
                return if field["required"] == true {
                    Err(ValidationError::Required)
                } else {
                    Ok((None, false))
                };
            }
            let n = effective
                .parse::<f64>()
                .map_err(|_| ValidationError::NotNumber)?;
            if !n.is_finite() {
                return Err(ValidationError::NotNumber);
            }
            if field["type"] == "integer" && n.fract() != 0.0 {
                return Err(ValidationError::NotInteger);
            }
            if let Some(m) = minimum
                && n < m
            {
                return Err(ValidationError::BelowMin { min: m });
            }
            if let Some(m) = maximum
                && n > m
            {
                return Err(ValidationError::AboveMax { max: m });
            }
            if field["type"] == "integer" && n >= i64::MIN as f64 && n <= i64::MAX as f64 {
                let i = n as i64;
                if (i as f64) == n {
                    return Ok((Some(json!(i)), false));
                }
            }
            Ok((Some(json!(n)), false))
        }
        Some("boolean") => {
            let effective = if field["hidden"] == true && text.is_empty() {
                d.hidden_value.as_deref().unwrap_or("")
            } else {
                text
            };
            match effective {
                "true" => Ok((Some(json!(true)), false)),
                "false" => Ok((Some(json!(false)), false)),
                _ => {
                    if field["required"] == true {
                        Err(ValidationError::Required)
                    } else {
                        Ok((None, false))
                    }
                }
            }
        }
        Some("multiselect") => {
            let min_items =
                parse_u64_bound(field, "minItems").map_err(|()| ValidationError::Unsupported)?;
            let max_items =
                parse_u64_bound(field, "maxItems").map_err(|()| ValidationError::Unsupported)?;
            if min_items.is_some_and(|lo| lo > max_items.unwrap_or(32).min(32)) {
                return Err(ValidationError::Unsupported);
            }
            let options = normalized_options(field);
            let is_declared = |entry: &str| options.iter().any(|o| o.value == entry);
            let allow_custom = field["custom"] == true;
            if d.oversized_multiselect_default {
                return Err(ValidationError::TooManyItems {
                    max: max_items.unwrap_or(32).min(32),
                });
            }
            if field["hidden"] == true && d.hidden_only {
                if d.hidden_multiselect_invalid {
                    return Err(ValidationError::Unsupported);
                }
                let Some(raw_items) = d.hidden_multiselect.as_ref() else {
                    return if field["required"] == true {
                        Err(ValidationError::Required)
                    } else {
                        Ok((None, false))
                    };
                };
                let mut hidden_items = Vec::new();
                for item in raw_items {
                    if item.encode_utf16().count() > 20_000 {
                        return Err(ValidationError::TooLong { max: 20_000 });
                    }
                    if is_declared(item) || allow_custom {
                        hidden_items.push(item.clone());
                    } else {
                        return Err(ValidationError::SelectDeclaredOption);
                    }
                }
                let count = hidden_items.len() as u64;
                if count > 32 {
                    return Err(ValidationError::TooManyItems { max: 32 });
                }
                if let Some(m) = max_items
                    && count > m
                {
                    return Err(ValidationError::TooManyItems { max: m });
                }
                if let Some(m) = min_items
                    && count < m
                {
                    return Err(ValidationError::TooFewItems { min: m });
                }
                if field["required"] == true && count == 0 {
                    return Err(ValidationError::Required);
                }
                return Ok((Some(json!(hidden_items)), false));
            }
            let mut parsed_custom = Vec::new();
            if allow_custom {
                for entry in parse_custom_entries(&d.custom.text) {
                    if entry.value.is_empty() {
                        continue;
                    }
                    parsed_custom.push(entry.value);
                }
            }
            if field["options"].as_array().is_some()
                && d.selected.iter().any(|value| !is_declared(value))
            {
                return Err(ValidationError::SelectDeclaredOption);
            }
            // Build ordered answer: preserve untouched default order and multiplicity across
            // checkbox edits, and honor exact user-typed custom order once custom text is edited.
            let custom_edited = d.is_custom_edited();
            let mut custom_counts: HashMap<&str, usize> = HashMap::new();
            if !custom_edited {
                for item in &parsed_custom {
                    *custom_counts.entry(item.as_str()).or_insert(0) += 1;
                }
            }
            let mut values = Vec::new();
            let mut total_count: u64 = 0;
            let mut has_too_long = false;
            let mut push_val = |item: &str, count: usize| {
                if count == 0 {
                    return;
                }
                if !has_too_long && item.encode_utf16().count() > 20_000 {
                    has_too_long = true;
                }
                let prev = total_count;
                total_count = total_count.saturating_add(count as u64);
                if prev <= 32 {
                    let take = count.min((33 - prev) as usize);
                    for _ in 0..take {
                        values.push(item.to_string());
                    }
                }
            };
            let mut emitted_selected: HashSet<String> = HashSet::new();
            let mut emitted_preserved: HashSet<String> = HashSet::new();
            if let Some(order) = &d.multiselect_order {
                for entry in order {
                    match entry.source {
                        MultiselectOrderSource::Selected => {
                            if d.selected.contains(&entry.value) {
                                emitted_selected.insert(entry.value.clone());
                                push_val(&entry.value, entry.count);
                            }
                        }
                        MultiselectOrderSource::PreservedCustom => {
                            if allow_custom
                                && d.preserved_custom_selected.contains(&entry.value)
                                && !is_declared(&entry.value)
                            {
                                emitted_preserved.insert(entry.value.clone());
                                push_val(&entry.value, entry.count);
                            }
                        }
                        MultiselectOrderSource::CustomText => {
                            if allow_custom
                                && !custom_edited
                                && let Some(rem) = custom_counts.get_mut(entry.value.as_str())
                                && *rem > 0
                            {
                                let take = (*rem).min(entry.count);
                                *rem -= take;
                                push_val(&entry.value, take);
                            }
                        }
                    }
                }
            }
            for item in &d.selected {
                if !emitted_selected.contains(item) {
                    push_val(item, 1);
                }
            }
            if allow_custom {
                for item in &d.preserved_custom {
                    if d.preserved_custom_selected.contains(item)
                        && !is_declared(item)
                        && !emitted_preserved.contains(item)
                    {
                        push_val(item, 1);
                    }
                }
                if custom_edited {
                    // Match Solid (`[...selectedOptions, ...custom]`) and OpenCode by preserving
                    // multiplicity across checked checkboxes and custom input entries.
                    for item in &parsed_custom {
                        push_val(item, 1);
                    }
                } else {
                    for item in &parsed_custom {
                        if let Some(rem) = custom_counts.get_mut(item.as_str())
                            && *rem > 0
                        {
                            *rem -= 1;
                            push_val(item, 1);
                        }
                    }
                }
            }
            if total_count == 0 && !d.is_dirty() && d.multiselect_order.is_none() {
                if let Some(m) = min_items
                    && m > 0
                {
                    return Err(ValidationError::TooFewItems { min: m });
                }
                return if field["required"] == true {
                    Err(ValidationError::Required)
                } else {
                    Ok((None, false))
                };
            }
            if has_too_long {
                return Err(ValidationError::TooLong { max: 20_000 });
            }
            let count = total_count;
            if count > 32 {
                return Err(ValidationError::TooManyItems { max: 32 });
            }
            if let Some(m) = max_items
                && count > m
            {
                return Err(ValidationError::TooManyItems { max: m });
            }
            if let Some(m) = min_items
                && count < m
            {
                return Err(ValidationError::TooFewItems { min: m });
            }
            if field["required"] == true && count == 0 {
                return Err(ValidationError::Required);
            }
            Ok((Some(json!(values)), false))
        }
        Some("external") => {
            if external_url(field).is_none() {
                return Err(ValidationError::Unsupported);
            }
            if d.external_acknowledged {
                Ok((Some(json!(true)), false))
            } else {
                Err(ValidationError::Required)
            }
        }
        _ => Err(ValidationError::Unsupported),
    }
}

pub fn visible_validation_error_for(err: &ValidationError, d: &Draft) -> Option<ValidationError> {
    if !d.is_dirty() {
        if *err == ValidationError::Required {
            return None;
        }
        if matches!(err, ValidationError::TooFewItems { .. })
            && d.selected.is_empty()
            && d.preserved_custom_selected.is_empty()
            && d.custom.text.trim().is_empty()
        {
            return None;
        }
    }
    Some(err.clone())
}

#[cfg(test)]
pub fn value(field: &Value, d: &Draft) -> Result<Option<Value>, ()> {
    validate(field, d).map_err(|_| ())
}

pub struct FormEvaluation<'a> {
    pub supported: bool,
    pub active: Vec<(&'a Value, Result<Option<Value>, ValidationError>)>,
    pub has_unanswerable_active: bool,
    pub has_invalid_hidden_active: bool,
    pub can_answer: bool,
}

/// Evaluate schema support, active fields, validation errors, and submit readiness in one pass
/// sharing a single regex work budget.
pub fn evaluate_form<'a>(form: &'a Form, drafts: &Drafts) -> FormEvaluation<'a> {
    let mut budget = string_constraints::MatchBudget::new();
    let supported = supported_budgeted(form, &mut budget);
    let active = evaluate_active_fields(form, drafts, &mut budget);
    let has_unanswerable_active = active.iter().any(|(f, _)| {
        f["when"].as_array().is_some() && field_unanswerable_budgeted(f, &mut budget)
    });
    let has_invalid_hidden_active = active
        .iter()
        .any(|(f, res)| f["hidden"] == true && res.is_err());
    let can_answer = supported && active.iter().all(|(_, res)| res.is_ok());
    FormEvaluation {
        supported,
        active,
        has_unanswerable_active,
        has_invalid_hidden_active,
        can_answer,
    }
}

pub fn evaluate_active_fields<'a>(
    form: &'a Form,
    drafts: &Drafts,
    budget: &mut string_constraints::MatchBudget,
) -> Vec<(&'a Value, Result<Option<Value>, ValidationError>)> {
    let mut active_list = Vec::new();
    let mut out = serde_json::Map::new();
    for field in &form.fields {
        if !active(field, &out) {
            continue;
        }
        let mut rejected_when = None;
        let result = field["key"]
            .as_str()
            .and_then(|k| drafts.get(&(form.id.clone(), k.into())))
            .map_or(Err(ValidationError::Unsupported), |d| {
                validate_budgeted_with_deferred_inner(field, d, budget, Some(&mut rejected_when))
                    .map(|(value, _)| value)
            });
        if let Some(v) = result
            .as_ref()
            .ok()
            .and_then(Option::as_ref)
            .or(rejected_when.as_ref())
            && let Some(key) = field["key"].as_str()
        {
            out.insert(key.into(), v.clone());
        }
        active_list.push((field, result));
    }
    active_list
}
pub fn active_fields<'a>(
    form: &'a Form,
    drafts: &Drafts,
) -> (Vec<&'a Value>, serde_json::Map<String, Value>) {
    let mut budget = string_constraints::MatchBudget::new();
    let mut active_list = Vec::new();
    let mut out = serde_json::Map::new();
    for field in &form.fields {
        if !active(field, &out) {
            continue;
        }
        active_list.push(field);
        let Some(key) = field["key"].as_str() else {
            continue;
        };
        let Some(d) = drafts.get(&(form.id.clone(), key.into())) else {
            continue;
        };
        let mut rejected_when = None;
        let result =
            validate_budgeted_with_deferred_inner(field, d, &mut budget, Some(&mut rejected_when))
                .map(|(value, _)| value);
        if let Some(v) = result
            .as_ref()
            .ok()
            .and_then(Option::as_ref)
            .or(rejected_when.as_ref())
        {
            out.insert(key.into(), v.clone());
        }
    }
    (active_list, out)
}
pub fn answer(form: &Form, drafts: &Drafts) -> Result<Value, ()> {
    answer_with_deferred(form, drafts).map(|(value, _)| value)
}

pub fn answer_with_deferred(
    form: &Form,
    drafts: &Drafts,
) -> Result<(Value, Vec<(String, Value)>), ()> {
    let mut budget = string_constraints::MatchBudget::new();
    if !supported_budgeted(form, &mut budget) {
        return Err(());
    }
    let mut out = serde_json::Map::new();
    let mut deferred = Vec::new();
    for field in &form.fields {
        if !active(field, &out) {
            continue;
        }
        let key = field["key"].as_str().ok_or(())?;
        let d = drafts.get(&(form.id.clone(), key.into())).ok_or(())?;
        let (value, is_deferred) =
            validate_budgeted_with_deferred(field, d, &mut budget).map_err(|_| ())?;
        if let Some(value) = value {
            if is_deferred {
                deferred.push((key.to_string(), value.clone()));
            }
            out.insert(key.into(), value);
        }
    }
    Ok((Value::Object(out), deferred))
}
