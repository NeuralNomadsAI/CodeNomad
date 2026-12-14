//! Per-connection reactive quota exhaustion marks and native event attribution bookkeeping.
use std::collections::{HashMap, VecDeque};

use serde_json::Value;

use crate::shared::now_ms;

const MAX_MARKS: usize = 256;
const MAX_STEPS: usize = 512;
const MAX_SEEN: usize = 1024;
pub(super) const MAX_PENDING: usize = 8;
const FAILURE_DEDUPE_MS: f64 = 10_000.0;
const HOUR_MS: u64 = 3_600_000;
const SESSION_TTL_MS: u64 = 5 * HOUR_MS;
const MAX_MARK_TTL_MS: u64 = 24 * HOUR_MS;
const AUTO_SWITCH_PING_PONG_MS: f64 = 15_000.0;
/// Attribution window when the failing step's start was not observed (e.g. after reconnect).
const UNOBSERVED_STEP_MS: f64 = 60_000.0;
const MAX_BODY_UTF16: usize = 65_536;
const MAX_MESSAGE_UTF16: usize = 4_096;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct QuotaFailure {
    pub session_id: String,
    /// Native event time (daemon clock, milliseconds).
    pub failed_at: f64,
    pub kind: FailureKind,
    /// Go's `metadata.limitName`: "5 hour", "weekly" or "monthly".
    pub limit_name: Option<String>,
    /// Optional provider-reported reset timestamp (epoch milliseconds).
    pub reset_at: Option<u64>,
    /// Switch watermark captured when the failure was received from the relay.
    pub watermark: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FailureKind {
    Quota,
    AccountBudget,
    ModelBudget,
    Chat,
    Premium,
}

impl FailureKind {
    pub(super) fn from_error(kind: Option<&str>, message: Option<&str>, body: Option<&str>) -> Self {
        match kind {
            Some("provider.budget-limit") => Self::AccountBudget,
            Some("provider.model-budget-limit") => Self::ModelBudget,
            _ => {
                for (text, max) in [(message, MAX_MESSAGE_UTF16), (body, MAX_BODY_UTF16)] {
                    if let Some(text) = text.filter(|s| s.encode_utf16().count() <= max) {
                        let words = text.split(|c: char| !c.is_ascii_alphanumeric()).filter(|s| !s.is_empty());
                        for (name, next) in words.clone().zip(words.skip(1)) {
                            if next.eq_ignore_ascii_case("quota") || next.eq_ignore_ascii_case("limit") {
                                if name.eq_ignore_ascii_case("chat") {
                                    return Self::Chat;
                                }
                                if name.eq_ignore_ascii_case("premium") {
                                    return Self::Premium;
                                }
                            }
                        }
                    }
                }
                Self::Quota
            }
        }
    }
}

#[derive(Clone, Debug)]
struct SwitchRecord {
    at: f64,
    seq: u64,
    credential_id: Option<Option<String>>,
}

#[derive(Clone, Debug)]
struct AutoSwitchRecord {
    at: f64,
    from_cred: String,
    scope: String,
}

#[derive(Clone, Debug)]
struct StepRecord {
    at: f64,
    provider_id: Option<String>,
    model_id: Option<String>,
    after_seq: Option<u64>,
}

/// OpenCode keeps no reset time for `provider.quota` failures. A rolling 5-hour
/// limit expires after 5 h; weekly, monthly and unknown limits are rechecked
/// after 24 h rather than parked for their whole window.
pub(super) fn quota_mark_ttl(limit_name: Option<&str>) -> u64 {
    let Some(raw) = limit_name else {
        return 24 * HOUR_MS;
    };
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix('5') {
        let rest = rest.trim_start();
        if rest.eq_ignore_ascii_case("h") || rest.eq_ignore_ascii_case("hour") || rest.eq_ignore_ascii_case("hours") {
            return SESSION_TTL_MS;
        }
    }
    24 * HOUR_MS
}

/// OpenCode's usage-limit error types; keep in step with `LIMIT_ERROR_TYPES` in
/// packages/opencode-plugins/src/opencode/memory/desktop-plugin.ts.
pub(super) fn is_limit_error(kind: Option<&str>) -> bool {
    matches!(
        kind,
        Some(
            "provider.quota"
                | "provider.free-limit"
                | "provider.go-limit"
                | "provider.chatgpt-limit"
                | "provider.chatgpt-workspace-limit"
                | "provider.budget-limit"
                | "provider.model-budget-limit"
        )
    )
}

pub(super) fn parse_quota_failure(event: &Value) -> Option<QuotaFailure> {
    let kind = event["type"].as_str()?;
    if kind != "session.step.failed" && kind != "session.execution.failed" {
        return None;
    }
    let data = event.get("data")?;
    let error = data.get("error")?;
    if !is_limit_error(error["type"].as_str()) {
        return None;
    }
    let session_id = data["sessionID"].as_str()?;
    if session_id.is_empty() || session_id.encode_utf16().count() > 512 {
        return None;
    }
    let failed_at = event["created"].as_f64().filter(|v| v.is_finite() && *v >= 0.0).unwrap_or_else(|| now_ms() as f64);
    let body = error.get("response").and_then(|r| r.get("body")).and_then(Value::as_str);
    let message = error.get("message").and_then(Value::as_str);
    let limit_name = parse_limit_name(body);
    let reset_at = error_reset(error, body, message, now_ms());
    Some(QuotaFailure {
        session_id: session_id.to_owned(),
        failed_at,
        kind: FailureKind::from_error(error["type"].as_str(), message, body),
        limit_name,
        reset_at,
        watermark: None,
    })
}

pub(super) fn parse_limit_name(raw: Option<&str>) -> Option<String> {
    let raw = raw?;
    if raw.encode_utf16().count() > MAX_BODY_UTF16 {
        return None;
    }
    let parsed: Value = serde_json::from_str(raw).ok()?;
    let name = parsed["metadata"]["limitName"].as_str()?;
    (name.encode_utf16().count() <= 64).then(|| name.to_owned())
}

const MAX_RESET_HORIZON_MS: u64 = 31 * 24 * HOUR_MS;

fn future_epoch_ms(candidate: f64, now: u64) -> Option<u64> {
    if !candidate.is_finite() || candidate <= 0.0 {
        return None;
    }
    let ms = if candidate < 10_000_000_000.0 { candidate * 1000.0 } else { candidate };
    if !ms.is_finite() || ms <= now as f64 {
        return None;
    }
    let ms = ms.round() as u64;
    (ms > now && ms.saturating_sub(now) <= MAX_RESET_HORIZON_MS).then_some(ms)
}

fn parse_timestamp_value(value: &Value, now: u64) -> Option<u64> {
    if let Some(n) = value.as_f64() {
        return future_epoch_ms(n, now);
    }
    let text = value.as_str()?.trim();
    if text.is_empty() || text.len() > 128 {
        return None;
    }
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(text) {
        return future_epoch_ms(dt.timestamp_millis() as f64, now);
    }
    if let Ok(n) = text.parse::<f64>() {
        return future_epoch_ms(n, now);
    }
    None
}

fn parse_duration_ms(value: &Value, key: &str) -> Option<u64> {
    if let Some(n) = value.as_f64() {
        if !n.is_finite() || n <= 0.0 {
            return None;
        }
        let ms = if key.ends_with("_ms") || key.ends_with("Ms") { n } else { n * 1000.0 };
        let ms = ms.round() as u64;
        return (ms > 0 && ms <= MAX_RESET_HORIZON_MS).then_some(ms);
    }
    let raw = value.as_str()?.trim();
    if raw.is_empty() || raw.len() > 64 {
        return None;
    }
    let lowered = raw.to_ascii_lowercase();
    let (num_str, mult) = if let Some(s) = lowered.strip_suffix("ms") {
        (s.trim(), 1.0)
    } else if let Some(s) = lowered.strip_suffix('s') {
        (s.trim(), 1_000.0)
    } else if let Some(s) = lowered.strip_suffix('m') {
        (s.trim(), 60_000.0)
    } else if let Some(s) = lowered.strip_suffix('h') {
        (s.trim(), 3_600_000.0)
    } else {
        (lowered.as_str(), if key.ends_with("_ms") || key.ends_with("Ms") { 1.0 } else { 1_000.0 })
    };
    let n = num_str.parse::<f64>().ok()?;
    if !n.is_finite() || n <= 0.0 {
        return None;
    }
    let ms = (n * mult).round() as u64;
    (ms > 0 && ms <= MAX_RESET_HORIZON_MS).then_some(ms)
}

fn extract_json_reset(value: &Value, now: u64, depth: u8) -> Option<u64> {
    if depth > 4 {
        return None;
    }
    match value {
        Value::Object(map) => {
            for key in ["resetAt", "reset_at", "resetTime", "resets_at", "resetsAt", "quotaResetTimeStamp"] {
                if let Some(v) = map.get(key)
                    && let Some(ts) = parse_timestamp_value(v, now)
                {
                    return Some(ts);
                }
            }
            for key in ["retryAfter", "retry_after", "retryAfterMs", "retry_after_ms", "retryDelay", "retry_delay"] {
                if let Some(v) = map.get(key)
                    && let Some(ms) = parse_duration_ms(v, key)
                {
                    return Some(now.saturating_add(ms));
                }
            }
            for nested in ["error", "metadata", "rate_limit", "rateLimit", "details"] {
                if let Some(child) = map.get(nested)
                    && let Some(ts) = extract_json_reset(child, now, depth + 1)
                {
                    return Some(ts);
                }
            }
            None
        }
        Value::Array(items) => {
            for item in items.iter().take(16) {
                if let Some(ts) = extract_json_reset(item, now, depth + 1) {
                    return Some(ts);
                }
            }
            None
        }
        _ => None,
    }
}

/// OpenCode forwards the provider's own wait as `retryAfterMs`; it outranks any hint in the body.
pub(super) fn error_reset(error: &Value, body: Option<&str>, message: Option<&str>, now: u64) -> Option<u64> {
    error["retryAfterMs"]
        .as_f64()
        .and_then(|ms| future_epoch_ms(now as f64 + ms, now))
        .or_else(|| parse_error_reset(body, message, now))
}

pub(super) fn parse_error_reset(body: Option<&str>, message: Option<&str>, now: u64) -> Option<u64> {
    if let Some(raw) = body.filter(|s| s.encode_utf16().count() <= MAX_BODY_UTF16)
        && let Ok(parsed) = serde_json::from_str::<Value>(raw)
        && let Some(ts) = extract_json_reset(&parsed, now, 0)
    {
        return Some(ts);
    }
    let text = message.filter(|s| s.encode_utf16().count() <= MAX_MESSAGE_UTF16)?;
    for token in text.split_whitespace().take(128) {
        let trimmed = token.trim_matches(|c: char| matches!(c, '(' | ')' | '[' | ']' | ',' | '.' | ';' | '"' | '\''));
        if trimmed.len() >= 20
            && trimmed.contains('T')
            && let Ok(dt) = chrono::DateTime::parse_from_rfc3339(trimmed)
            && let Some(ts) = future_epoch_ms(dt.timestamp_millis() as f64, now)
        {
            return Some(ts);
        }
    }
    None
}

struct BoundedMap<K, V> {
    entries: HashMap<K, V>,
    order: VecDeque<K>,
}

impl<K, V> Default for BoundedMap<K, V> {
    fn default() -> Self {
        Self { entries: HashMap::new(), order: VecDeque::new() }
    }
}

impl<K: Eq + std::hash::Hash + Clone, V> BoundedMap<K, V> {
    fn get(&self, key: &K) -> Option<&V> {
        self.entries.get(key)
    }

    fn insert(&mut self, key: K, value: V, limit: usize) {
        if self.entries.remove(&key).is_some() {
            self.order.retain(|existing| existing != &key);
        }
        while self.entries.len() >= limit {
            let Some(oldest) = self.order.pop_front() else { break };
            self.entries.remove(&oldest);
        }
        self.order.push_back(key.clone());
        self.entries.insert(key, value);
    }

    fn remove(&mut self, key: &K) {
        if self.entries.remove(key).is_some() {
            self.order.retain(|existing| existing != key);
        }
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
    }
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(super) enum Limit {
    Scope(String),
    Budget(String),
    Session,
    Weekly,
    ModelWeekly(String),
    Chat,
    Premium,
}

pub(super) const COPILOT_WINDOWS: [(&str, Limit); 2] = [("chat", Limit::Chat), ("premium", Limit::Premium)];

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Evidence {
    Available,
    Measured,
    Reactive,
    Generic,
}

#[derive(Clone, Copy)]
pub(super) struct Mark {
    expires_at: u64,
    pub reset_at: Option<u64>,
    pub evidence: Evidence,
    /// The meter reached 100%, independently of whether it supplied a reset.
    pub confirmed: bool,
}

pub(super) struct QuotaMarks {
    marks: BoundedMap<(String, String, Limit), Mark>,
    switches: BoundedMap<String, SwitchRecord>,
    auto_switches: BoundedMap<String, AutoSwitchRecord>,
    steps: BoundedMap<String, StepRecord>,
    manual_at: f64,
    manual_seq: u64,
    sequence: u64,
}

impl Default for QuotaMarks {
    fn default() -> Self {
        Self {
            marks: BoundedMap::default(),
            switches: BoundedMap::default(),
            auto_switches: BoundedMap::default(),
            steps: BoundedMap::default(),
            manual_at: f64::NEG_INFINITY,
            manual_seq: 0,
            sequence: 0,
        }
    }
}

impl QuotaMarks {
    /// Attribute an earlier generic failure when the counter is identified later.
    /// Preserve the original recheck time, including the cap on long retry hints.
    pub(super) fn scope_hint(&self, integration: &str, id: &str, scope: &str, now: u64) -> Option<Mark> {
        let key = (integration.to_owned(), id.to_owned(), Limit::Scope(scope.to_owned()));
        self.marks.get(&key).copied().filter(|mark| mark.expires_at > now && mark.reset_at.is_some())
    }

    /// One key per limit: a measured reset wins, otherwise the latest dated failure wins.
    pub(super) fn mark_failure(
        &mut self,
        integration: &str,
        id: &str,
        limit: Limit,
        reset_at: Option<u64>,
        limit_name: Option<&str>,
        now: u64,
    ) {
        // A reset reached during attribution is not an undated failure.
        if reset_at.is_some_and(|ts| ts <= now) {
            return;
        }
        let expires_at = reset_at
            .map(|ts| ts.min(now.saturating_add(MAX_MARK_TTL_MS)))
            .unwrap_or_else(|| now.saturating_add(quota_mark_ttl(limit_name)));
        // Once a generic failure can be attributed, keep its hint on the undated
        // counters only. A later generic failure may revise it, never a named reset.
        if let Limit::Scope(scope) = &limit {
            let mut attributed = false;
            let mut update = Vec::new();
            for (window, mark) in self.applicable(integration, id, scope, now) {
                if matches!(window, Limit::Scope(_) | Limit::Budget(_)) {
                    continue;
                }
                attributed = true;
                if reset_at.is_some() && (mark.reset_at.is_none() || mark.evidence == Evidence::Generic) {
                    update.push((window.clone(), mark.confirmed));
                }
            }
            if attributed {
                self.clear_exact(integration, id, limit);
                for (window, confirmed) in update {
                    let key = (integration.to_owned(), id.to_owned(), window);
                    self.marks.insert(
                        key,
                        Mark { expires_at, reset_at, evidence: Evidence::Generic, confirmed },
                        MAX_MARKS,
                    );
                }
                return;
            }
        }
        let key = (integration.to_owned(), id.to_owned(), limit);
        let previous = self.marks.get(&key).filter(|mark| mark.expires_at > now);
        if let Some(previous) = previous
            && (previous.evidence == Evidence::Measured
                || (previous.reset_at.is_some()
                    && reset_at.is_none()
                    && (!matches!(key.2, Limit::Scope(_)) || integration == "anthropic")))
        {
            return;
        }
        let confirmed = previous.is_some_and(|mark| mark.confirmed);
        self.marks.insert(key, Mark { expires_at, reset_at, evidence: Evidence::Reactive, confirmed }, MAX_MARKS);
    }

    pub(super) fn mark_until(
        &mut self,
        integration_id: &str,
        credential_id: &str,
        limit: Limit,
        reset_at: Option<u64>,
        hint: Option<Mark>,
        now: u64,
    ) {
        if reset_at.is_some_and(|ts| ts <= now) {
            return;
        }
        if matches!(limit, Limit::Scope(_) | Limit::Budget(_)) {
            return self.mark_failure(integration_id, credential_id, limit, reset_at, None, now);
        }
        if let Limit::ModelWeekly(family) = &limit {
            // A new full family supersedes old positive exceptions. Fresh model readings
            // are applied afterwards; measured per-version limits retain their own reset.
            let stale: Vec<_> = self
                .marks
                .entries
                .iter()
                .filter_map(|(key, mark)| {
                    let (i, c, Limit::ModelWeekly(model)) = key else { return None };
                    (mark.evidence == Evidence::Available
                        && i == integration_id
                        && c == credential_id
                        && super::model_rank(model, family).is_some())
                    .then(|| key.clone())
                })
                .collect();
            for key in stale {
                self.marks.remove(&key);
            }
        }
        let key = (integration_id.to_owned(), credential_id.to_owned(), limit);
        let mark = if let Some(expires_at) = reset_at {
            Mark { expires_at, reset_at, evidence: Evidence::Measured, confirmed: true }
        } else if let Some(previous) = self.marks.get(&key).filter(|m| m.expires_at > now && m.reset_at.is_some()) {
            Mark { confirmed: true, ..*previous }
        } else if let Some(hint) = hint {
            Mark { evidence: Evidence::Generic, confirmed: true, ..hint }
        } else {
            Mark {
                expires_at: now.saturating_add(if key.2 == Limit::Session { SESSION_TTL_MS } else { MAX_MARK_TTL_MS }),
                reset_at: None,
                evidence: Evidence::Reactive,
                confirmed: true,
            }
        };
        self.marks.insert(key, mark, MAX_MARKS);
    }

    /// Remember a positive version only while a broader exhausted family could mask it on a partial read.
    pub(super) fn model_available(&mut self, integration: &str, id: &str, model: String, now: u64) {
        let key = (integration.to_owned(), id.to_owned(), Limit::ModelWeekly(model.clone()));
        self.marks.remove(&key);
        let expires_at = self
            .marks
            .entries
            .iter()
            .filter_map(|((i, c, limit), mark)| {
                let Limit::ModelWeekly(label) = limit else { return None };
                (i == integration
                    && c == id
                    && mark.evidence != Evidence::Available
                    && mark.expires_at > now
                    && super::model_rank(&model, label).is_some())
                .then_some(mark.expires_at)
            })
            .max();
        if let Some(expires_at) = expires_at {
            self.marks.insert(
                key,
                Mark { expires_at, reset_at: None, evidence: Evidence::Available, confirmed: false },
                MAX_MARKS,
            );
        }
    }

    /// Resolve model specificity once. A generic failure is a fallback, not an extra
    /// window to wait for alongside the counters that explain the failure.
    pub(super) fn applicable(&self, integration: &str, id: &str, scope: &str, now: u64) -> Vec<(&Limit, &Mark)> {
        let mut model = None;
        let mut limits = Vec::new();
        let mut generic = None;
        for ((i, c, limit), mark) in &self.marks.entries {
            if i != integration || c != id || mark.expires_at <= now {
                continue;
            }
            match limit {
                Limit::ModelWeekly(label) => {
                    if let Some(rank) = super::model_rank(scope, label)
                        && model.is_none_or(|(best, _, _)| rank > best)
                    {
                        model = Some((rank, limit, mark));
                    }
                }
                Limit::Scope(key) | Limit::Budget(key) if !key.is_empty() && key != scope => {}
                Limit::Scope(_) => generic = Some((limit, mark)),
                _ => limits.push((limit, mark)),
            }
        }
        if let Some((_, limit, mark)) = model
            && mark.evidence != Evidence::Available
        {
            limits.push((limit, mark));
        }
        if limits.iter().all(|(limit, _)| matches!(limit, Limit::Budget(_))) {
            limits.extend(generic);
        }
        limits
    }

    pub(super) fn blocking(&self, integration: &str, id: &str, scope: &str, now: u64) -> Option<&Mark> {
        self.applicable(integration, id, scope, now).into_iter().map(|(_, mark)| mark).max_by_key(|m| m.reset_at)
    }

    pub(super) fn has(&self, integration_id: &str, credential_id: &str, scope: &str, now: u64) -> bool {
        self.blocking(integration_id, credential_id, scope, now).is_some()
    }

    pub(super) fn clear(&mut self, integration_id: &str, credential_id: &str, scope: &str) {
        if scope.is_empty() {
            let to_remove: Vec<_> = self
                .marks
                .entries
                .keys()
                .filter(|(i, c, _)| i == integration_id && c == credential_id)
                .cloned()
                .collect();
            for key in to_remove {
                self.marks.remove(&key);
            }
            return;
        }
        self.clear_exact(integration_id, credential_id, Limit::Scope(scope.to_owned()));
    }

    pub(super) fn clear_exact(&mut self, integration_id: &str, credential_id: &str, limit: Limit) {
        self.marks.remove(&(integration_id.to_owned(), credential_id.to_owned(), limit));
    }

    pub(super) fn record_auto_switch(&mut self, integration_id: &str, from_cred: &str, scope: &str, at: f64) {
        if integration_id != "google" || !at.is_finite() {
            return;
        }
        self.auto_switches.insert(
            integration_id.to_owned(),
            AutoSwitchRecord { at, from_cred: from_cred.to_owned(), scope: scope.to_owned() },
            MAX_MARKS,
        );
    }

    /// Prevent cross-model/family ping-pong (e.g., Antigravity Gemini vs Claude/GPT fighting over
    /// the global active account) without blocking same-scope rotation when a newly picked account
    /// fails immediately.
    pub(super) fn is_ping_pong(&self, integration_id: &str, candidate_id: &str, scope: &str, now: f64) -> bool {
        if scope.is_empty() {
            return false;
        }
        let Some(record) = self.auto_switches.get(&integration_id.to_owned()) else {
            return false;
        };
        !record.scope.is_empty()
            && record.scope != scope
            && now >= record.at
            && (now - record.at) < AUTO_SWITCH_PING_PONG_MS
            && record.from_cred == candidate_id
    }

    pub(super) fn manual_change(&mut self, now: u64) {
        self.marks.clear();
        self.auto_switches.clear();
        self.manual_at = now as f64;
        self.sequence = self.sequence.saturating_add(1);
        self.manual_seq = self.sequence;
    }

    /// `credential_id`: `Some(Some(id))` = known active ID, `Some(None)` = known none, `None` = preserve prior.
    pub(super) fn switched(&mut self, integration_id: &str, at: f64, credential_id: Option<Option<String>>) {
        if !at.is_finite() {
            return;
        }
        let key = integration_id.to_owned();
        let previous = self.switches.get(&key).cloned();
        self.sequence = self.sequence.saturating_add(1);
        let merged_at = previous.as_ref().map_or(at, |p| p.at.max(at));
        let merged_cred = match credential_id {
            Some(explicit) => Some(explicit),
            None => previous.and_then(|p| p.credential_id),
        };
        // Preserve insertion order on update like JS Map.set, evict oldest only when new key exceeds MAX_MARKS.
        if let Some(existing) = self.switches.entries.get_mut(&key) {
            existing.at = merged_at;
            existing.seq = self.sequence;
            existing.credential_id = merged_cred;
        } else {
            self.switches.insert(
                key,
                SwitchRecord { at: merged_at, seq: self.sequence, credential_id: merged_cred },
                MAX_MARKS,
            );
        }
    }

    /// A failed or ambiguous activation: the active credential is no longer known.
    pub(super) fn active_unknown(&mut self, integration_id: &str) {
        if let Some(existing) = self.switches.entries.get_mut(integration_id) {
            existing.credential_id = None;
        }
    }

    pub(super) fn switched_since(&self, integration_id: &str, at: f64) -> bool {
        let switched_at = self.switches.get(&integration_id.to_owned()).map_or(f64::NEG_INFINITY, |r| r.at);
        switched_at.max(self.manual_at) >= at
    }

    pub(super) fn watermark(&self) -> u64 {
        self.sequence
    }

    pub(super) fn changed_after(&self, integration_id: &str, watermark: u64) -> bool {
        let switch_seq = self.switches.get(&integration_id.to_owned()).map_or(0, |r| r.seq);
        switch_seq.max(self.manual_seq) > watermark
    }

    /// Returns `Some(Some(id))` or `Some(None)` when the active credential at `<= at` is known,
    /// or `None` when unknown.
    pub(super) fn active_at(&self, integration_id: &str, at: f64) -> Option<Option<&str>> {
        let latest = self.switches.get(&integration_id.to_owned())?;
        if latest.at <= at { latest.credential_id.as_ref().map(|inner| inner.as_deref()) } else { None }
    }

    pub(super) fn step_started(
        &mut self,
        session_id: &str,
        at: f64,
        provider_id: Option<String>,
        model_id: Option<String>,
    ) {
        if !at.is_finite() {
            return;
        }
        self.steps.insert(session_id.to_owned(), StepRecord { at, provider_id, model_id, after_seq: None }, MAX_STEPS);
    }

    /// Marks the start of a retry on a rotated account at the current switch watermark,
    /// avoiding a future timestamp that same-millisecond calls would reject.
    pub(super) fn retry_started(
        &mut self,
        session_id: &str,
        at: f64,
        provider_id: Option<String>,
        model_id: Option<String>,
    ) {
        if !at.is_finite() {
            return;
        }
        let after_seq = Some(self.sequence);
        self.steps.insert(session_id.to_owned(), StepRecord { at, provider_id, model_id, after_seq }, MAX_STEPS);
    }

    pub(super) fn step_for(&self, session_id: &str, failed_at: f64) -> (f64, Option<String>, Option<String>) {
        if let Some(step) = self.steps.get(&session_id.to_owned())
            && step.at <= failed_at
        {
            return (step.at, step.provider_id.clone(), step.model_id.clone());
        }
        (failed_at - UNOBSERVED_STEP_MS, None, None)
    }

    pub(super) fn retry_step_for(&self, session_id: &str, failed_at: f64) -> (f64, Option<u64>) {
        if let Some(step) = self.steps.get(&session_id.to_owned())
            && (step.after_seq.is_some() || step.at <= failed_at)
        {
            return (step.at, step.after_seq);
        }
        (failed_at - UNOBSERVED_STEP_MS, None)
    }

    pub(super) fn manual_change_after_step(&self, session_id: &str) -> bool {
        self.steps
            .get(&session_id.to_owned())
            .is_some_and(|step| step.after_seq.map_or(self.manual_at >= step.at, |sequence| self.manual_seq > sequence))
    }
}

#[derive(Default)]
pub(super) struct EventDedupe {
    seen: BoundedMap<String, ()>,
    recent: BoundedMap<String, f64>,
}

impl EventDedupe {
    pub(super) fn once(&mut self, id: Option<&str>) -> bool {
        let Some(id) = id else { return true };
        let key = id.to_owned();
        if self.seen.get(&key).is_some() {
            return false;
        }
        self.seen.insert(key, (), MAX_SEEN);
        true
    }

    pub(super) fn accept_failure(&mut self, session_id: &str, failed_at: f64) -> bool {
        let key = session_id.to_owned();
        if let Some(&previous) = self.recent.get(&key)
            && (failed_at - previous).abs() < FAILURE_DEDUPE_MS
        {
            return false;
        }
        self.recent.insert(key, failed_at, MAX_SEEN);
        true
    }
}
