use std::sync::Arc;

use serde_json::{Value, json};

use super::super::{
    Context, google, model_key, model_window_key, plans,
    quota_marks::{COPILOT_WINDOWS, Limit},
    resolve, selected_model,
    shared::{FAILED, FIVE_HOURS, Failed, Fields, Http, Usage, WEEK, label, num, timestamp, window},
    special, subscriptions,
};
use super::{
    credentials::{CredentialKind, SelectionCredential},
    service::ConnectionState,
};
use crate::shared::now_ms;

/// The margin: at a step end, an account with a window this full is left for one that is under it.
/// From three conversations at work on the provider, more is spent between two checks: it is lower.
pub(super) fn margin(at_work: usize) -> u8 {
    if at_work < 3 { 95 } else { 90 }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::provider_usage) enum ReadState {
    Unknown,
    Available,
    Exhausted,
    Rejected,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::provider_usage) struct ReadOutcome {
    pub state: ReadState,
    pub reset_at: Option<u64>,
    /// Percent used, rounded down, of the fullest window applying to this request.
    pub used: u8,
    /// The same over every window of the account, whatever model it applies to.
    pub peak: u8,
}

/// What one provider call returned for an account; the model is applied afterwards.
pub(in crate::provider_usage) type Fetched = Result<Usage, Failed>;

/// Keep each independently reported window until its own recovery or reset.
pub(in crate::provider_usage) struct QuotaRead {
    pub outcome: ReadOutcome,
    windows: Vec<(Limit, ReadOutcome, bool)>,
    /// Reused from an earlier call: it must not clear a mark made since.
    stale: bool,
}

impl QuotaRead {
    fn new(outcome: ReadOutcome) -> Self {
        Self { outcome, windows: Vec::new(), stale: false }
    }

    fn observe(&mut self, limit: Limit, window: Option<&Value>, now: u64, applies: bool) {
        let Some(window) = window else { return };
        let mut reading = window_outcome(window, now);
        if reading.state == ReadState::Unknown
            && limit == Limit::Chat
            && window["usedPercent"].is_null()
            && window["resetAt"].as_f64().is_none_or(|r| r.is_finite() && r > now as f64)
            && (window["consumption"]["unlimited"] == true || window["consumption"]["creditsUsed"].is_number())
        {
            reading = ReadOutcome { state: ReadState::Available, ..UNKNOWN };
        }
        if reading.state == ReadState::Unknown {
            return;
        }
        self.outcome.peak = self.outcome.peak.max(reading.peak);
        if applies {
            self.outcome.used = self.outcome.used.max(reading.used);
            if reading.state == ReadState::Exhausted {
                self.outcome.state = ReadState::Exhausted;
                self.outcome.reset_at = self.outcome.reset_at.max(reading.reset_at);
            } else if limit != Limit::Chat && self.outcome.state == ReadState::Unknown {
                // Copilot chat can block a send, but only premium qualifies a candidate.
                self.outcome.state = ReadState::Available;
            }
        }
        self.windows.push((limit, reading, applies));
    }

    pub(in crate::provider_usage) fn limits_in(&self, state: ReadState) -> Vec<Limit> {
        self.windows
            .iter()
            .filter(|(_, read, applies)| *applies && read.state == state)
            .map(|(limit, ..)| limit.clone())
            .collect()
    }

    pub(in crate::provider_usage) fn reconcile(
        mut self,
        state: &ConnectionState,
        epoch: u64,
        integration: &str,
        id: &str,
        scope: &str,
    ) -> ReadOutcome {
        let mut inner = state.inner.lock().unwrap();
        if inner.manual > 0 || inner.epoch != epoch {
            return self.outcome;
        }
        let marks = &mut inner.marks;
        if self.stale {
            if self.outcome.state != ReadState::Rejected
                && let Some(mark) = marks.blocking(integration, id, scope, now_ms())
            {
                self.outcome.state = ReadState::Exhausted;
                self.outcome.reset_at = mark.reset_at;
            }
            return self.outcome;
        }
        if !matches!(integration, "anthropic" | "github-copilot") {
            if self.outcome.state == ReadState::Available {
                marks.clear(integration, id, scope);
            }
            return self.outcome;
        }
        let now = now_ms();
        let hint = marks.scope_hint(integration, id, scope, now);
        let mut available_shared = 0;
        // Register exhausted families before resolving available model overrides, in either wire order.
        self.windows.sort_by_key(|(_, reading, _)| reading.state != ReadState::Exhausted);
        for (limit, reading, applies) in self.windows {
            if reading.state == ReadState::Exhausted {
                marks.mark_until(integration, id, limit, reading.reset_at, hint.filter(|_| applies), now);
            } else {
                match limit {
                    Limit::Session | Limit::Weekly | Limit::Chat | Limit::Premium => available_shared += 1,
                    Limit::ModelWeekly(key) => {
                        marks.model_available(integration, id, key, now);
                        continue;
                    }
                    _ => {}
                }
                marks.clear_exact(integration, id, limit);
            }
        }
        // A specific full window now accounts for the failure. Do not revive the generic
        // deadline after this window resets. Budgets have independent keys.
        if self.outcome.state == ReadState::Exhausted || available_shared == 2 {
            marks.clear_exact(integration, id, Limit::Scope(scope.to_owned()));
        }
        if self.outcome.state != ReadState::Rejected
            && let Some(mark) = marks.blocking(integration, id, scope, now)
        {
            self.outcome.state = ReadState::Exhausted;
            // blocking() selects the most specific live model before combining independent limits.
            self.outcome.reset_at = mark.reset_at;
        }
        self.outcome
    }
}

pub(in crate::provider_usage) fn definite_rejection(status: u16) -> bool {
    (400..500).contains(&status) && status != 408 && status != 429
}

const UNKNOWN: ReadOutcome = ReadOutcome { state: ReadState::Unknown, reset_at: None, used: 0, peak: 0 };

/// Past reset snapshots and empty/non-numeric usage are not availability evidence.
fn window_outcome(window: &Value, now: u64) -> ReadOutcome {
    let Some(used) = window["usedPercent"].as_f64().filter(|n| n.is_finite()) else { return UNKNOWN };
    let reset = window["resetAt"].as_f64();
    if reset.is_some_and(|r| !r.is_finite() || r <= now as f64) {
        return UNKNOWN;
    }
    let percent = used.clamp(0.0, 100.0) as u8;
    if used >= 100.0 {
        let reset_at = reset.map(|r| r.round() as u64);
        ReadOutcome { state: ReadState::Exhausted, reset_at, used: percent, peak: percent }
    } else {
        ReadOutcome { state: ReadState::Available, reset_at: None, used: percent, peak: percent }
    }
}

pub(in crate::provider_usage) fn quota_outcome(windows: &Fields, now: u64) -> ReadOutcome {
    let mut outcome = UNKNOWN;
    for (label, window) in windows {
        if !window["windowSeconds"].as_f64().is_some_and(|s| s.is_finite() && s > 0.0)
            && !matches!(label.as_str(), "monthly" | "monthly-code")
        {
            continue;
        }
        let reading = window_outcome(window, now);
        if reading.state == ReadState::Unknown {
            return UNKNOWN;
        }
        if outcome.state == ReadState::Unknown || reading.state == ReadState::Exhausted {
            outcome.state = reading.state;
            outcome.reset_at = outcome.reset_at.max(reading.reset_at);
        }
        outcome.used = outcome.used.max(reading.used);
        outcome.peak = outcome.peak.max(reading.peak);
    }
    outcome
}

#[cfg(test)]
pub(in crate::provider_usage) fn quota_state(windows: &Fields, now: u64) -> ReadState {
    quota_outcome(windows, now).state
}

/// Strict Codex selection parser (`codex-selection-quota.ts`): rejects malformed declared
/// windows, missing/past resets, duplicate durations, out-of-range percentages and
/// contradictory availability flags before any normalization can omit or clamp them.
pub(in crate::provider_usage) fn parse_codex_selection_quota(payload: &Value, now: u64) -> Result<Usage, Failed> {
    let rate = payload.get("rate_limit").and_then(Value::as_object).ok_or(FAILED)?;
    for flag in ["allowed", "limit_reached"] {
        if let Some(value) = rate.get(flag)
            && !value.is_boolean()
        {
            return Err(FAILED);
        }
    }
    let sources: Vec<&Value> = ["primary_window", "secondary_window"]
        .into_iter()
        .filter_map(|name| rate.get(name).filter(|v| !v.is_null()))
        .collect();
    if sources.is_empty() {
        return Err(FAILED);
    }
    let mut durations = Vec::with_capacity(sources.len());
    let mut exhausted = false;
    let mut windows = Fields::new();
    for source in sources {
        let obj = source.as_object().ok_or(FAILED)?;
        let seconds =
            num(obj.get("limit_window_seconds").unwrap_or(&Value::Null)).filter(|n| *n > 0.0).ok_or(FAILED)?;
        if durations.contains(&seconds) {
            return Err(FAILED);
        }
        let used =
            num(obj.get("used_percent").unwrap_or(&Value::Null)).filter(|n| (0.0..=100.0).contains(n)).ok_or(FAILED)?;
        let reset = timestamp(obj.get("reset_at").unwrap_or(&Value::Null)).filter(|r| *r > now as f64).ok_or(FAILED)?;
        durations.push(seconds);
        if used == 100.0 {
            exhausted = true;
        }
        windows.insert(label(Some(seconds)), window(Some(used), Some(seconds), Some(reset), None));
    }
    if !exhausted
        && (rate.get("allowed") == Some(&Value::Bool(false)) || rate.get("limit_reached") == Some(&Value::Bool(true)))
    {
        return Err(FAILED);
    }
    Ok(windows.into())
}

async fn fetch(state: &super::super::State, cred: &SelectionCredential, http: &Http) -> Fetched {
    match &cred.kind {
        CredentialKind::Codex { access, account_id } => {
            let auth = format!("Bearer {access}");
            let payload = http
                .get(
                    "https://chatgpt.com/backend-api/wham/usage",
                    &[
                        ("Authorization", &auth),
                        ("ChatGPT-Account-Id", account_id),
                        ("Content-Type", "application/json"),
                    ],
                    true,
                )
                .await?;
            parse_codex_selection_quota(&payload, now_ms())
        }
        CredentialKind::Go { projected } => special::go_selection(projected, http, now_ms()).await,
        CredentialKind::Google { projected, .. } => {
            google::read_with_http(state, http, &json!({ "google": projected })).await
        }
        CredentialKind::Usage { integration_id, projected } => {
            if !cred.readable() {
                return Err(FAILED);
            }
            let integration_id = *integration_id;
            let auth = json!({ integration_id: projected });
            match integration_id {
                "anthropic" => subscriptions::claude_fresh(&auth, http).await,
                id => {
                    let provider = resolve(id).ok_or(FAILED)?;
                    if id == "github-copilot" {
                        return subscriptions::copilot(provider, &auth, http).await;
                    }
                    let ctx = Context { integration: Some(id.to_owned()), status: "available", ..Default::default() };
                    plans::read(provider, &ctx, &auth, http).await
                }
            }
        }
    }
}

/// How recent a reading a decision needs.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Age {
    /// Asked now.
    New,
    /// Up to a minute old, else asked now, at most once a minute.
    Recent,
    /// Up to a minute old, else unknown: no call.
    Known,
}

pub(super) async fn credential_quota(
    state: &super::super::State,
    cred: &SelectionCredential,
    http: &Http,
    model_id: Option<&str>,
    age: Age,
) -> QuotaRead {
    let (fetched, stale) = match state.accounts.claim_reading(&cred.identity, age) {
        Err(fetched) => (fetched, true),
        Ok(asked) => {
            let fetched = Arc::new(fetch(state, cred, http).await);
            state.accounts.keep_reading(&cred.identity, asked, Arc::clone(&fetched));
            (fetched, false)
        }
    };
    let mut read = interpret(cred, &fetched, model_id);
    read.stale = stale;
    read
}

/// A new provider reading, for refusals.
pub(in crate::provider_usage) async fn read_credential_quota(
    state: &super::super::State,
    cred: &SelectionCredential,
    http: &Http,
    model_id: Option<&str>,
) -> QuotaRead {
    credential_quota(state, cred, http, model_id, Age::New).await
}

fn interpret(cred: &SelectionCredential, fetched: &Fetched, model_id: Option<&str>) -> QuotaRead {
    let usage = match fetched {
        Ok(usage) => usage,
        Err(failed) => {
            let state =
                if failed.status.is_some_and(definite_rejection) { ReadState::Rejected } else { ReadState::Unknown };
            return QuotaRead::new(ReadOutcome { state, ..UNKNOWN });
        }
    };
    let now = now_ms();
    let selected = match &cred.kind {
        CredentialKind::Codex { .. } | CredentialKind::Go { .. } => quota_outcome(&usage.windows, now),
        CredentialKind::Google { method_id, .. } => {
            let mut outcome = quota_outcome(&google::select_windows(usage, Some(method_id.as_str()), model_id), now);
            // Another family's full window disqualifies the account as a target too.
            outcome.peak = usage
                .windows
                .values()
                .chain(usage.models.iter().flat_map(|(_, windows)| windows.values()))
                .map(|window| window_outcome(window, now).peak)
                .fold(outcome.peak, u8::max);
            outcome
        }
        CredentialKind::Usage { integration_id, .. } => return interpret_usage(integration_id, usage, model_id, now),
    };
    QuotaRead::new(selected)
}

fn interpret_usage(integration_id: &str, usage: &Usage, model_id: Option<&str>, now: u64) -> QuotaRead {
    let mut read = QuotaRead::new(UNKNOWN);
    match integration_id {
        "anthropic" => {
            let scope = model_id.map(model_key).unwrap_or_default();
            read.observe(Limit::Session, usage.windows.get("5h"), now, true);
            read.observe(Limit::Weekly, usage.windows.get("7d"), now, true);
            let selected = selected_model(&usage.models, &scope).map(|(id, _)| id);
            for (id, windows) in &usage.models {
                let key = model_window_key(id);
                if !key.is_empty() {
                    read.observe(Limit::ModelWeekly(key), windows.get("7d"), now, selected == Some(id));
                }
            }
            read
        }
        "github-copilot" => {
            for (name, limit) in COPILOT_WINDOWS {
                read.observe(limit, usage.windows.get(name), now, true);
            }
            read
        }
        _ => {
            let windows = match integration_id {
                "zai-coding-plan" | "zhipuai-coding-plan" => select_windows(&usage.windows, &["mcp-tools"], &[]),
                "kimi-for-coding" => select_windows(&usage.windows, &[], &[("weekly", WEEK)]),
                "minimax-coding-plan" | "minimax-cn-coding-plan" => {
                    select_windows(&usage.windows, &[], &[("5h", FIVE_HOURS), ("weekly", WEEK)])
                }
                _ => usage.windows.clone(),
            };
            QuotaRead::new(quota_outcome(&windows, now_ms()))
        }
    }
}
fn select_windows(source: &Fields, drop: &[&str], defaults: &[(&str, f64)]) -> Fields {
    let mut result = Fields::new();
    for (label, window) in source {
        if drop.contains(&label.as_str()) {
            continue;
        }
        let mut entry = window.clone();
        let has_seconds = entry["windowSeconds"].as_f64().is_some_and(|s| s.is_finite() && s > 0.0);
        if !has_seconds {
            let fallback = defaults.iter().find(|(k, _)| *k == label.as_str()).map(|(_, s)| *s);
            entry["windowSeconds"] = json!(fallback);
        }
        result.insert(label.clone(), entry);
    }
    result
}
