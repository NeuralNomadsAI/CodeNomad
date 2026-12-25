//! Native string `format` and `pattern` validation for agent question forms.
//!
//! Uses a bounded Thompson NFA for ECMAScript/HTML `pattern` matching so
//! validation runs identically on native and `wasm32` in guaranteed linear time
//! without external dependencies.
mod date_time;
mod formats;
mod local_date_time;
mod regex_ast;
mod regex_compiler;
mod regex_parser;
mod regex_vm;

#[cfg(test)]
pub(crate) use local_date_time::canonical_local_date_time_iso;
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) use local_date_time::normalize_local_date_time_with_clock;
pub use local_date_time::{is_local_date_time_without_zone, normalize_edited_local_date_time};

use formats::{classify_date_time, is_valid_date, is_valid_email, is_valid_uri};
use regex_ast::is_space_u16;
use regex_compiler::Pattern;
use serde_json::Value;
use std::collections::HashMap;
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hash, Hasher};
use std::sync::{Arc, Mutex, OnceLock};

pub(super) const MAX_PATTERN_BYTES: usize = 2048;
pub(super) const MAX_REPEAT: usize = 256;
pub(super) const MAX_STATES: usize = 2048;
pub(super) const MAX_NESTING: usize = 32;
pub(super) const MAX_AST_NODES: usize = 1024;
pub(super) const MAX_COMPILE_WORK: usize = 4096;
pub(crate) const MAX_MATCH_STEPS: usize = 200_000;
pub(crate) const MAX_SINGLE_MATCH_STEPS: usize = 50_000;
const MAX_CACHE_ENTRIES: usize = 64;
const MAX_PATTERN_CACHE_BYTES: usize = 64 * 1024;
const MAX_MATCH_CACHE_ENTRIES: usize = 256;

/// Shared work budget across regex evaluations in a single form render/validation pass.
#[derive(Clone, Debug)]
pub struct MatchBudget {
    remaining: usize,
}

impl Default for MatchBudget {
    fn default() -> Self {
        Self::new()
    }
}

impl MatchBudget {
    pub fn new() -> Self {
        Self {
            remaining: MAX_MATCH_STEPS,
        }
    }

    pub(super) fn consume(&mut self, cost: usize) -> bool {
        #[cfg(test)]
        super::form_work::add(&super::form_work::REGEX_STEPS, cost.min(self.remaining));
        if cost > self.remaining {
            self.remaining = 0;
            false
        } else {
            self.remaining -= cost;
            true
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MatchOutcome {
    Matched,
    NoMatch,
    Deferred,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CompileError {
    InvalidSyntax,
    DeferToServer,
}

#[derive(Clone)]
enum CachedPattern {
    Compiled(Arc<Pattern>),
    Deferred { cannot_match_empty: bool },
    InvalidSyntax,
}

struct PatternCacheState {
    entries: HashMap<String, CachedPattern>,
    bytes: usize,
}

static PATTERN_CACHE: OnceLock<Mutex<PatternCacheState>> = OnceLock::new();
static MATCH_CACHE_SEEDS: OnceLock<(RandomState, RandomState)> = OnceLock::new();
static MATCH_CACHE: OnceLock<Mutex<HashMap<(u64, u64), MatchOutcome>>> = OnceLock::new();

fn match_cache_digest(src: &str, value: &str) -> (u64, u64) {
    let (s1, s2) = MATCH_CACHE_SEEDS.get_or_init(|| (RandomState::new(), RandomState::new()));
    let digest_with = |seed: &RandomState| {
        let mut hasher = seed.build_hasher();
        src.len().hash(&mut hasher);
        src.as_bytes().hash(&mut hasher);
        value.len().hash(&mut hasher);
        value.as_bytes().hash(&mut hasher);
        hasher.finish()
    };
    (digest_with(s1), digest_with(s2))
}

fn compile_cached(src: &str) -> CachedPattern {
    if src.len() > MAX_PATTERN_BYTES {
        return CachedPattern::Deferred {
            cannot_match_empty: false,
        };
    }
    let cache = PATTERN_CACHE.get_or_init(|| {
        Mutex::new(PatternCacheState {
            entries: HashMap::new(),
            bytes: 0,
        })
    });
    if let Ok(state) = cache.lock()
        && let Some(entry) = state.entries.get(src)
    {
        return entry.clone();
    }
    let compiled = Pattern::compile_cached_entry(src);
    if let Ok(mut state) = cache.lock() {
        if !state.entries.contains_key(src) {
            if state.entries.len() >= MAX_CACHE_ENTRIES
                || state.bytes.saturating_add(src.len()) > MAX_PATTERN_CACHE_BYTES
            {
                state.entries.clear();
                state.bytes = 0;
            }
            state.bytes += src.len();
            state.entries.insert(src.to_string(), compiled.clone());
        }
    }
    compiled
}

#[cfg(test)]
pub(crate) fn pattern_cache_bytes() -> usize {
    PATTERN_CACHE
        .get()
        .and_then(|c| c.lock().ok())
        .map_or(0, |s| s.bytes)
}

fn match_cached(src: &str, pat: &Pattern, value: &str, budget: &mut MatchBudget) -> MatchOutcome {
    let cache = MATCH_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    // Store only a non-reversible per-process keyed 128-bit digest, never plaintext draft text.
    let key = match_cache_digest(src, value);
    if let Ok(map) = cache.lock()
        && let Some(&hit) = map.get(&key)
    {
        return hit;
    }
    if budget.remaining == 0 {
        return MatchOutcome::Deferred;
    }
    // Cap each individual match so one pathological pattern cannot starve the rest of the form,
    // and cache pairs that exhaust the per-match cap on their own so repeated renders do zero work.
    let before = budget.remaining;
    let single_cap = before.min(MAX_SINGLE_MATCH_STEPS);
    let mut call_budget = MatchBudget {
        remaining: single_cap,
    };
    let outcome = pat.is_match_budgeted(value, &mut call_budget);
    let spent = single_cap - call_budget.remaining;
    budget.remaining = before.saturating_sub(spent);
    let result = match outcome {
        Some(true) => MatchOutcome::Matched,
        Some(false) => MatchOutcome::NoMatch,
        None => {
            if spent >= MAX_SINGLE_MATCH_STEPS
                && let Ok(mut map) = cache.lock()
            {
                if map.len() >= MAX_MATCH_CACHE_ENTRIES {
                    map.clear();
                }
                map.insert(key, MatchOutcome::Deferred);
            }
            return MatchOutcome::Deferred;
        }
    };
    if let Ok(mut map) = cache.lock() {
        if map.len() >= MAX_MATCH_CACHE_ENTRIES {
            map.clear();
        }
        map.insert(key, result);
    }
    result
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StringFormat {
    Uri,
    Email,
    Date,
    DateTime,
}

impl StringFormat {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "uri" => Some(Self::Uri),
            "email" => Some(Self::Email),
            "date" => Some(Self::Date),
            "date-time" => Some(Self::DateTime),
            _ => None,
        }
    }

    pub fn classify(self, value: &str) -> MatchOutcome {
        match self {
            Self::Uri => {
                if is_valid_uri(value) {
                    MatchOutcome::Matched
                } else {
                    MatchOutcome::NoMatch
                }
            }
            Self::Email => {
                if is_valid_email(value) {
                    MatchOutcome::Matched
                } else {
                    MatchOutcome::NoMatch
                }
            }
            Self::Date => {
                if is_valid_date(value) {
                    MatchOutcome::Matched
                } else {
                    MatchOutcome::NoMatch
                }
            }
            Self::DateTime => classify_date_time(value),
        }
    }
}

pub fn valid_string_schema(field: &Value) -> bool {
    if field["type"] != "string" {
        return true;
    }
    match field.get("format") {
        None | Some(Value::Null) => {}
        Some(Value::String(raw)) if StringFormat::parse(raw).is_some() => {}
        _ => return false,
    }
    matches!(
        field.get("pattern"),
        None | Some(Value::Null) | Some(Value::String(_))
    )
}

pub fn valid_string_constraints(field: &Value) -> bool {
    if !valid_string_schema(field) {
        return false;
    }
    if field["type"] != "string" || field["required"] != true {
        return true;
    }
    match field.get("pattern") {
        None | Some(Value::Null) => true,
        Some(Value::String(raw)) if raw.is_empty() => true,
        Some(Value::String(raw)) => !matches!(compile_cached(raw), CachedPattern::InvalidSyntax),
        _ => false,
    }
}

pub fn matches_string_constraints_budgeted(
    field: &Value,
    value: &str,
    budget: &mut MatchBudget,
) -> Result<MatchOutcome, ()> {
    let mut deferred = false;
    if let Some(raw) = field.get("format").filter(|v| !v.is_null()) {
        let fmt = raw.as_str().and_then(StringFormat::parse).ok_or(())?;
        match fmt.classify(value) {
            MatchOutcome::Matched => {}
            MatchOutcome::NoMatch => return Ok(MatchOutcome::NoMatch),
            MatchOutcome::Deferred => deferred = true,
        }
    }
    if let Some(raw) = field.get("pattern").filter(|v| !v.is_null()) {
        let src = raw.as_str().ok_or(())?;
        if !src.is_empty() {
            match compile_cached(src) {
                CachedPattern::Compiled(pat) => {
                    return Ok(match match_cached(src, &pat, value, budget) {
                        MatchOutcome::Matched if deferred => MatchOutcome::Deferred,
                        other => other,
                    });
                }
                CachedPattern::Deferred { cannot_match_empty } => {
                    if value.is_empty() && cannot_match_empty {
                        return Ok(MatchOutcome::NoMatch);
                    }
                    return Ok(MatchOutcome::Deferred);
                }
                CachedPattern::InvalidSyntax => return Err(()),
            }
        }
    }
    Ok(if deferred {
        MatchOutcome::Deferred
    } else {
        MatchOutcome::Matched
    })
}

pub fn is_es_whitespace(c: char) -> bool {
    u16::try_from(c as u32).is_ok_and(is_space_u16)
}

pub fn trim_es(value: &str) -> &str {
    value.trim_matches(is_es_whitespace)
}
