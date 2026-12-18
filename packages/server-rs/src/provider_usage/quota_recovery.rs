//! Mid-turn provider account rotation and universal quota-reset retry scheduling.
use std::{sync::Arc, time::Duration};

use axum::{
    Json,
    http::StatusCode as Status,
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use tokio::time::Instant;

use super::{
    Endpoint, google, plans,
    quota_marks::{
        COPILOT_WINDOWS, Evidence, FailureKind, Limit, QuotaMarks, error_reset, is_limit_error, parse_limit_name,
    },
    selection::{
        ActivationGuard, ReadState, accepts_method, adapter_for_provider, build_credential, native_credentials,
        native_integration, native_provider, native_session, read_credential_quota,
    },
    shared::Http,
};
use crate::{App, Shared, shared::now_ms};

const SHORT_WAIT_THRESHOLD_MS: u64 = 60_000;
const SHORT_RETRY_BUFFER_MS: u64 = 2_000;
const ROTATED_RETRY_DELAY_MS: u64 = 250;
const RESET_RETRY_MARGIN_MS: u64 = 15_000;
const WAKE_STAGGER_MS: u64 = 30_000;
const MAX_RETRY_WAIT_MS: u64 = 26 * 3_600_000;
const USAGE_SNAPSHOT_TIMEOUT: Duration = Duration::from_secs(8);
const MAX_ERROR_MESSAGE_UTF16: usize = 4_096;
const MAX_ERROR_BODY_UTF16: usize = 65_536;
/// Minimum usage percentage to consider a window the active quota bottleneck when the provider
/// has already returned `provider.quota` before the meter finishes ticking to 100%.
const LAGGING_QUOTA_MIN_PERCENT: f64 = 75.0;

fn keep() -> Value {
    json!({ "decision": "keep" })
}

fn retry_after(delay_ms: u64) -> Value {
    json!({ "decision": "retry", "delayMs": delay_ms })
}

fn stop() -> Value {
    json!({ "decision": "stop" })
}

fn is_quota_text(message: Option<&str>, body: Option<&str>) -> bool {
    let check = |raw: &str, max_utf16: usize| {
        if raw.encode_utf16().count() > max_utf16 {
            return false;
        }
        let lowered = raw.to_ascii_lowercase();
        [
            "quota",
            "insufficient_quota",
            "usage limit",
            "usage_limit",
            "limit reached",
            "limit_reached",
            "exhausted",
            "out of credits",
            "credit balance",
        ]
        .iter()
        .any(|needle| lowered.contains(needle))
    };
    message.is_some_and(|m| check(m, MAX_ERROR_MESSAGE_UTF16)) || body.is_some_and(|b| check(b, MAX_ERROR_BODY_UTF16))
}

/// Spreads sessions waiting for one reset over `WAKE_STAGGER_MS`, so subagents sharing a quota
/// do not all resume in the same second.
fn wake_stagger_ms(session_id: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    session_id.hash(&mut hasher);
    hasher.finish() % WAKE_STAGGER_MS
}

fn earliest(started: u64, a: Option<u64>, b: Option<u64>) -> Option<u64> {
    a.into_iter().chain(b).filter(|&ts| ts > started).min()
}

/// Keep unresolved windows separate until Usage has had a chance to supply their resets.
/// A display snapshot only informs the wait; selection always uses fresh reads.
#[derive(Default)]
struct ActiveWait {
    budget: Option<u64>,
    reset: Option<u64>,
    fallback: Option<u64>,
    unresolved_scope: bool,
    windows: Vec<(Limit, Option<u64>)>,
    observed: Vec<Limit>,
    confirmed_windows: Vec<Limit>,
}

impl ActiveWait {
    fn collect(&mut self, marks: &QuotaMarks, integration: &str, id: &str, scope: &str, now: u64) {
        self.reset = None;
        for (limit, mark) in marks.applicable(integration, id, scope, now) {
            if mark.confirmed && !self.confirmed_windows.contains(limit) {
                self.confirmed_windows.push(limit.clone());
            }
            match limit {
                Limit::Scope(_) => {
                    self.unresolved_scope = true;
                    self.fallback = mark.reset_at;
                }
                Limit::Budget(_) => self.budget = self.budget.max(mark.reset_at),
                _ if mark.evidence == Evidence::Measured => {
                    self.reset = self.reset.max(mark.reset_at);
                    self.observed.push(limit.clone());
                }
                _ => self.windows.push((limit.clone(), mark.reset_at)),
            }
        }
    }

    fn needs_usage(&self, candidate: Option<u64>) -> bool {
        // A dated budget bounds the wait but says nothing about the quota reset.
        self.unresolved_scope
            || !self.windows.is_empty()
            || (self.reset.is_none() && (self.budget.is_some() || self.fallback.is_some() || candidate.is_none()))
    }

    fn resolve(&self, snapshot: Option<Value>, model: &str, confirmed: bool, now: u64) -> SnapshotReset {
        // Usage can supersede a quota hint, but an independent budget must also reset.
        let mut result = self.resolve_quota(snapshot, model, confirmed, now);
        result.reset_at = result.reset_at.max(self.budget);
        result
    }

    fn resolve_quota(&self, mut snapshot: Option<Value>, model: &str, confirmed: bool, now: u64) -> SnapshotReset {
        // Only the built-in readers share the selection adapter's window names.
        // Plugin snapshots have their own vocabulary, even on a native integration.
        let native = snapshot
            .as_ref()
            .is_some_and(|s| matches!(s["providerId"].as_str(), Some("claude" | "claude-code" | "github-copilot")));
        let scope = super::model_key(model);
        // A more specific version outranks the family. The same meter may still be
        // lagging when the only confirmation is the provider's generic error.
        if native && let Some(windows) = snapshot.as_mut().and_then(|s| s["windows"].as_object_mut()) {
            windows.retain(|key, _| {
                snapshot_limit(key).is_none_or(|limit| {
                    self.confirmed_windows.iter().any(|confirmed| covers(&limit, confirmed, &scope))
                        || !self
                            .observed
                            .iter()
                            .any(|known| (known != &limit || !self.windows.is_empty()) && covers(known, &limit, &scope))
                })
            });
        }
        if self.windows.is_empty() || (snapshot.is_some() && !native) {
            let mut result = snapshot
                .as_ref()
                .map(|s| extract_reset_from_snapshot(s, Some(model), confirmed, now))
                .unwrap_or(SnapshotReset { exhausted: false, reset_at: self.reset });
            let hint = self.windows.iter().filter_map(|(_, hint)| *hint).filter(|&ts| ts > now).max();
            result.reset_at = self.reset.max(result.reset_at.or(hint).or(self.fallback));
            return result;
        }
        let mut reset = self.reset.filter(|&ts| ts > now);
        let mut exhausted = false;
        let mut pending = self.windows.clone();
        if let Some(windows) = snapshot.as_ref().and_then(|s| s["windows"].as_object()) {
            for (key, value) in windows {
                let Some(limit) = snapshot_limit(key) else { continue };
                if pending.iter().any(|(known, _)| known != &limit && covers(known, &limit, &scope)) {
                    continue;
                }
                let Some((used, at)) = snapshot_window(value, now) else { continue };
                exhausted |= used >= 100.0;
                let Some(at) = at else { continue };
                let lagging = self.confirmed_windows.iter().any(|confirmed| covers(&limit, confirmed, &scope))
                    && used >= LAGGING_QUOTA_MIN_PERCENT;
                if used < 100.0 && !lagging {
                    continue;
                }
                pending.retain(|(known, _)| !covers(&limit, known, &scope));
                reset = reset.max(Some(at));
            }
        }
        for (_, hint) in pending {
            reset = reset.max(hint.filter(|&ts| ts > now));
        }
        SnapshotReset { exhausted, reset_at: reset.or(self.fallback) }
    }
}

fn snapshot_limit(key: &str) -> Option<Limit> {
    match key {
        "5h" => Some(Limit::Session),
        "7d" => Some(Limit::Weekly),
        _ => key
            .strip_prefix("7d:")
            .map(|name| Limit::ModelWeekly(super::model_window_key(name)))
            .or_else(|| COPILOT_WINDOWS.into_iter().find_map(|(name, limit)| (key == name).then_some(limit))),
    }
}

fn covers(known: &Limit, candidate: &Limit, scope: &str) -> bool {
    match (known, candidate) {
        (Limit::ModelWeekly(a), Limit::ModelWeekly(b)) => {
            super::model_rank(scope, a).zip(super::model_rank(scope, b)).is_some_and(|(a, b)| a >= b)
        }
        _ => known == candidate,
    }
}

fn snapshot_window(window: &Value, now: u64) -> Option<(f64, Option<u64>)> {
    let used = window["usedPercent"].as_f64().filter(|n| n.is_finite())?;
    let reset = window["resetAt"].as_f64().filter(|r| r.is_finite() && *r > now as f64).map(|r| r.round() as u64);
    Some((used, reset))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct SnapshotReset {
    pub exhausted: bool,
    pub reset_at: Option<u64>,
}

/// Extract the binding quota reset timestamp from any normalized Usage snapshot (built-in or
/// plugin `provider-usage.<id>/read`). Filters Antigravity family-scoped windows when `model_id`
/// matches a family.
pub(super) fn extract_reset_from_snapshot(
    snapshot: &Value,
    model_id: Option<&str>,
    confirmed_quota: bool,
    now: u64,
) -> SnapshotReset {
    let Some(windows) = snapshot.get("windows").and_then(Value::as_object) else {
        return SnapshotReset { exhausted: false, reset_at: None };
    };
    let family = model_id.and_then(google::family);

    let mut exhausted = false;
    let mut latest_exhausted_reset: Option<u64> = None;
    let mut highest_candidate: Option<(f64, u64)> = None;

    for (key, window) in windows {
        if key == "credits_balance" || key.starts_with("credits_balance:") || key == "mcp-tools" {
            continue;
        }
        if !google::matches_family(key, family) || (snapshot["providerId"] == "github-copilot" && key == "completions")
        {
            continue;
        }
        let Some((used, reset)) = snapshot_window(window, now) else { continue };
        if used >= 100.0 {
            exhausted = true;
            if let Some(ts) = reset {
                latest_exhausted_reset = Some(latest_exhausted_reset.map_or(ts, |prev| prev.max(ts)));
            }
        } else if confirmed_quota
            && used >= LAGGING_QUOTA_MIN_PERCENT
            && let Some(ts) = reset
        {
            let better = highest_candidate
                .is_none_or(|(best_used, best_ts)| used > best_used || (used == best_used && ts < best_ts));
            if better {
                highest_candidate = Some((used, ts));
            }
        }
    }

    if exhausted {
        SnapshotReset { exhausted: true, reset_at: latest_exhausted_reset }
    } else {
        SnapshotReset { exhausted: false, reset_at: highest_candidate.map(|(_, ts)| ts) }
    }
}

/// Bridge handler for `mode: "quota-retry"` invoked by the bundled OpenCode plugin's `retry` hook.
/// Always fails open (`{ "decision": "keep" }`) when ownership, endpoint or quota state is uncertain.
pub(crate) async fn handle_retry(app: &Shared, session_id: &str, session_record: &Value, body: &Value) -> Response {
    let Ok(endpoint) = app.native.acquire(Instant::now() + Duration::from_secs(5)).await else {
        return Json(json!({ "result": keep() })).into_response();
    };
    let decision = decide_retry(app, &endpoint, session_id, session_record, body, app.provider_usage.http()).await;
    Json(json!({ "result": decision })).into_response()
}

pub(super) async fn decide_retry(
    app: &App,
    endpoint: &Arc<Endpoint>,
    session_id: &str,
    session_record: &Value,
    body: &Value,
    http: &Http,
) -> Value {
    if session_record["location"].get("workspaceID").is_some() {
        return keep();
    }
    let Some(directory) = session_record["location"]["directory"].as_str().filter(|d| !d.is_empty()) else {
        return keep();
    };
    // A hook and a session read can straddle a model switch. Never splice their identities.
    let model = body.get("model").unwrap_or(&session_record["model"]);
    let (Some(provider_id), Some(model_id)) = (model["providerID"].as_str(), model["id"].as_str()) else {
        return keep();
    };
    if provider_id.is_empty() || model_id.is_empty() {
        return keep();
    }

    let err = &body["error"];
    let err_type = err["type"].as_str();
    let err_status = err["status"].as_u64().and_then(|s| u16::try_from(s).ok());
    let err_message = err["message"].as_str().filter(|s| s.encode_utf16().count() <= MAX_ERROR_MESSAGE_UTF16);
    let err_body = err["body"]
        .as_str()
        .or_else(|| err["response"]["body"].as_str())
        .filter(|s| s.encode_utf16().count() <= MAX_ERROR_BODY_UTF16);

    let is_explicit_quota = is_limit_error(err_type);
    let is_quota_429 = err_status == Some(429) && is_quota_text(err_message, err_body);
    if !is_explicit_quota && !is_quota_429 {
        return keep();
    }

    let started = now_ms();
    let limit_name = parse_limit_name(err_body);
    let error_reset = error_reset(err, err_body, err_message, started);
    let failure_kind = FailureKind::from_error(err_type, err_message, err_body);

    let service = &app.provider_usage.accounts;
    let state = service.connection_state(endpoint);
    let epoch = {
        let inner = state.inner.lock().unwrap();
        if inner.manual != 0 {
            return keep();
        }
        inner.epoch
    };
    let policy_revision = service.policy_revision();
    let current_authority = || app.native.current(endpoint) && state.inner.lock().unwrap().epoch == epoch;

    let work = async {
        let _gate = state.gate.lock().await;
        if !app.native.current(endpoint) {
            return keep();
        }
        let (step_started_at, step_after_seq) = {
            let inner = state.inner.lock().unwrap();
            if inner.epoch != epoch || inner.marks.manual_change_after_step(session_id, started as f64) {
                return keep();
            }
            inner.marks.retry_step_for(session_id, started as f64)
        };
        // A retry on a rotated account advances this session's switch watermark, so the switch
        // that produced it is not read again as another session's switch on the next failure.
        let rotated_retry = || {
            let mut inner = state.inner.lock().unwrap();
            if inner.epoch != epoch {
                return keep();
            }
            inner.marks.retry_started(
                session_id,
                now_ms() as f64,
                Some(provider_id.to_owned()),
                Some(model_id.to_owned()),
            );
            retry_after(ROTATED_RETRY_DELAY_MS)
        };
        let mut confirmed_exhausted = is_explicit_quota;
        let mut earliest_reset: Option<u64> = None;
        let mut active = ActiveWait::default();
        let mut entered_adapter = false;

        if let Ok(provider) = native_provider(app, endpoint, provider_id, directory).await
            && let Some(spec) = adapter_for_provider(&provider)
        {
            let integration_id = spec.integration_id;
            let auto_enabled = service.is_enabled(app, integration_id);
            if let Ok(integration) = native_integration(app, endpoint, integration_id, directory).await
                && let Some(connections) = integration["connections"].as_array()
                && let Some(selected) = connections.first()
                && let Some(selected_id) = selected["id"].as_str()
                && selected["type"] == "credential"
                && selected["method"].as_str().is_some_and(|m| accepts_method(spec, m))
                && selected["status"]["status"] != "needs_auth"
                && let Ok(entries) = native_credentials(app, endpoint).await
                && let Some(current_entry) = entries
                    .iter()
                    .find(|e| e["integrationID"] == integration_id && e["id"] == selected_id && e["active"] == true)
                && let Some(current) = build_credential(spec, current_entry, now_ms())
            {
                entered_adapter = true;
                let current_scope = current.quota_scope(Some(model_id));
                let switched_for_step = |marks: &QuotaMarks| match step_after_seq {
                    Some(seq) => marks.changed_after(integration_id, seq),
                    None => marks.switched_since(integration_id, step_started_at),
                };

                // Concurrent-subagent guard: if another session already rotated this integration
                // after our failing attempt started and the new active account is usable, retry
                // immediately on it without falsely marking it exhausted.
                let reading = read_credential_quota(&app.provider_usage, &current, http, Some(model_id)).await;
                if !current_authority() {
                    return keep();
                }
                confirmed_exhausted |= reading.outcome.state == ReadState::Exhausted;
                let failure = current.failure_limit(&current_scope, failure_kind);
                let named = matches!(failure, Limit::Chat | Limit::Premium);
                let claude_window =
                    integration_id == "anthropic" && failure_kind.claude_limit_for(&current_scope).is_some();
                active.observed = reading.limits_in(ReadState::Available);
                let window_failure = named && !active.observed.contains(&failure);
                if (window_failure || claude_window) && is_explicit_quota {
                    active.confirmed_windows.push(failure.clone());
                }
                let current_read = reading.reconcile(&state, epoch, integration_id, selected_id, &current_scope);
                let switched_to_usable = {
                    let inner = state.inner.lock().unwrap();
                    switched_for_step(&inner.marks)
                        && !inner.marks.has(integration_id, selected_id, &current_scope, now_ms())
                        && (current_read.state == ReadState::Available
                            || (current_read.state == ReadState::Unknown && spec.reactive))
                };
                if switched_to_usable {
                    return rotated_retry();
                }

                if current_read.state == ReadState::Available && !is_explicit_quota && !window_failure {
                    return keep();
                }

                active.reset = current_read.reset_at;
                {
                    let mut inner = state.inner.lock().unwrap();
                    if epoch == inner.epoch && inner.manual == 0 && !switched_for_step(&inner.marks) {
                        let now = now_ms();
                        let scoped = matches!(integration_id, "anthropic" | "github-copilot");
                        if !named || window_failure {
                            inner.marks.mark_failure(
                                integration_id,
                                selected_id,
                                failure,
                                if scoped { error_reset } else { current_read.reset_at.or(error_reset) },
                                limit_name.as_deref(),
                                now,
                            );
                        }
                        if scoped {
                            active.collect(&inner.marks, integration_id, selected_id, &current_scope, now);
                            confirmed_exhausted |= !active.confirmed_windows.is_empty();
                        } else {
                            active.fallback = error_reset.or_else(|| {
                                inner
                                    .marks
                                    .blocking(integration_id, selected_id, &current_scope, now)
                                    .and_then(|m| m.reset_at)
                            });
                        }
                    }
                }

                if auto_enabled {
                    for candidate in connections.iter().skip(1).take(20) {
                        if candidate["type"] != "credential"
                            || !candidate["method"].as_str().is_some_and(|m| accepts_method(spec, m))
                            || candidate["status"]["status"] == "needs_auth"
                        {
                            continue;
                        }
                        let Some(candidate_id) = candidate["id"].as_str() else { continue };
                        if state.inner.lock().unwrap().marks.is_ping_pong(
                            integration_id,
                            candidate_id,
                            &current_scope,
                            now_ms() as f64,
                        ) {
                            continue;
                        }
                        let Some(entry) =
                            entries.iter().find(|e| e["integrationID"] == integration_id && e["id"] == candidate_id)
                        else {
                            continue;
                        };
                        let Some(cred) = build_credential(spec, entry, now_ms()) else { continue };
                        let candidate_scope = cred.quota_scope(Some(model_id));
                        let read = read_credential_quota(&app.provider_usage, &cred, http, Some(model_id))
                            .await
                            .reconcile(&state, epoch, integration_id, candidate_id, &candidate_scope);
                        if !current_authority() {
                            return keep();
                        }
                        if read.state == ReadState::Exhausted {
                            earliest_reset = earliest(started, earliest_reset, read.reset_at);
                            continue;
                        }
                        let acceptable = match read.state {
                            ReadState::Available => true,
                            ReadState::Unknown => {
                                let inner = state.inner.lock().unwrap();
                                if let Some(mark) =
                                    inner.marks.blocking(integration_id, candidate_id, &candidate_scope, now_ms())
                                {
                                    earliest_reset = earliest(started, earliest_reset, mark.reset_at);
                                    false
                                } else {
                                    spec.reactive
                                }
                            }
                            _ => false,
                        };
                        if !acceptable {
                            continue;
                        }

                        if !current_authority()
                            || policy_revision != service.policy_revision()
                            || !service.is_enabled(app, integration_id)
                        {
                            return keep();
                        }
                        let Ok(latest) = native_integration(app, endpoint, integration_id, directory).await else {
                            return keep();
                        };
                        let Ok(fresh_entries) = native_credentials(app, endpoint).await else { return keep() };
                        let latest_conns = latest["connections"].as_array();
                        let current_conn = latest_conns.and_then(|c| c.first());
                        let candidate_conn = latest_conns.and_then(|c| {
                            c.iter().find(|item| item["type"] == "credential" && item["id"] == candidate_id)
                        });
                        let fresh_current = fresh_entries.iter().find(|e| {
                            e["id"] == selected_id && e["active"] == true && e["integrationID"] == integration_id
                        });
                        let fresh_candidate = fresh_entries
                            .iter()
                            .find(|e| e["id"] == candidate_id && e["integrationID"] == integration_id);
                        let verify_now = now_ms();
                        if current_conn.is_none_or(|c| c["type"] != "credential" || c["id"] != selected_id)
                            || candidate_conn.is_none_or(|c| c["status"]["status"] == "needs_auth")
                            || fresh_current
                                .and_then(|e| build_credential(spec, e, verify_now))
                                .map(|c| c.identity)
                                .as_deref()
                                != Some(current.identity.as_str())
                            || fresh_candidate
                                .and_then(|e| build_credential(spec, e, verify_now))
                                .map(|c| c.identity)
                                .as_deref()
                                != Some(cred.identity.as_str())
                        {
                            return keep();
                        }
                        let Ok(latest_session) = native_session(app, endpoint, session_id).await else {
                            return keep();
                        };
                        if latest_session["location"]["directory"] != directory
                            || latest_session["location"].get("workspaceID").is_some()
                            || latest_session["model"]["providerID"] != provider_id
                            || latest_session["model"]["id"] != model_id
                        {
                            return keep();
                        }

                        let _activate_lock = state.activate_gate.lock().await;
                        if !app.native.current(endpoint) {
                            return keep();
                        }
                        {
                            let mut inner = state.inner.lock().unwrap();
                            if epoch != inner.epoch
                                || inner.manual > 0
                                || policy_revision != service.policy_revision()
                                || !service.is_enabled(app, integration_id)
                                || (read.state == ReadState::Unknown
                                    && inner.marks.has(integration_id, candidate_id, &candidate_scope, now_ms()))
                            {
                                return keep();
                            }
                            let switched_at = now_ms() as f64;
                            inner.marks.switched(integration_id, switched_at, Some(Some(candidate_id.to_owned())));
                            inner.marks.record_auto_switch(integration_id, selected_id, &current_scope, switched_at);
                        }
                        let Ok(url) =
                            endpoint.url.join(&format!("/api/credential/{}/activate", plans::encode(candidate_id)))
                        else {
                            return keep();
                        };
                        let mut guard =
                            ActivationGuard { state: Arc::clone(&state), integration_id, completed_ok: false };
                        let activated = app
                            .native
                            .client
                            .post(url)
                            .basic_auth("opencode", Some(&endpoint.password))
                            .send()
                            .await
                            .is_ok_and(|res| res.status() == Status::NO_CONTENT);
                        if !activated {
                            return keep();
                        }
                        guard.completed_ok = true;
                        return rotated_retry();
                    }
                }
            }
        }

        if !entered_adapter
            && super::resolve(provider_id).is_some_and(|p| matches!(p.id, "claude" | "claude-code"))
            && let Some(limit) = failure_kind.claude_limit_for(&super::model_key(model_id))
        {
            active.windows.push((limit.clone(), error_reset));
            if is_explicit_quota {
                active.confirmed_windows.push(limit);
            }
        }

        // Universal Usage lookup: works for EVERY provider that exposes a Usage reading, including
        // third-party plugins such as `agy-agent` (`provider-usage.<id>/read`).
        let snapshot = if active.needs_usage(earliest_reset) {
            super::read_snapshot_for_session(
                app,
                endpoint,
                session_id,
                directory,
                provider_id,
                Some(model_id),
                Instant::now() + USAGE_SNAPSHOT_TIMEOUT,
            )
            .await
        } else {
            None
        };
        // A delayed meter must not stop or suspend a turn after a manual account change.
        if !current_authority() {
            return keep();
        }
        // Validate against the same cutoff throughout the lookup. A reset crossed
        // during I/O is due now; only the final delay uses the completion time.
        let resolved = active.resolve(snapshot, model_id, confirmed_exhausted, started);
        schedule_retry(session_id, confirmed_exhausted, earliest_reset, resolved, error_reset, started, now_ms())
    };

    let decision = tokio::time::timeout(service.preflight_timeout, work).await.unwrap_or_else(|_| keep());
    // A native retry can run within the same step, without another step-start event.
    if decision["decision"] == "keep" && body["proposed"]["retry"] == true {
        let mut inner = state.inner.lock().unwrap();
        if inner.manual == 0 && inner.marks.manual_change_after_step(session_id, started as f64) {
            inner.marks.retry_started(session_id, now_ms() as f64, Some(provider_id.into()), Some(model_id.into()));
        }
    }
    decision
}

pub(super) fn schedule_retry(
    session_id: &str,
    confirmed: bool,
    candidate: Option<u64>,
    active: SnapshotReset,
    error_reset: Option<u64>,
    started: u64,
    now: u64,
) -> Value {
    let remaining = earliest(started, candidate, active.reset_at)
        .or_else(|| error_reset.filter(|&ts| ts > started))
        .map(|ts| ts.saturating_sub(now));
    if !confirmed && !active.exhausted && remaining.is_none_or(|ms| ms < SHORT_WAIT_THRESHOLD_MS) {
        return keep();
    }

    // Native OpenCode retry timer: keep the live turn and tool loop intact.
    let Some(remaining) = remaining.filter(|&ms| ms <= MAX_RETRY_WAIT_MS) else { return stop() };
    let margin = if remaining < SHORT_WAIT_THRESHOLD_MS {
        SHORT_RETRY_BUFFER_MS
    } else {
        RESET_RETRY_MARGIN_MS + wake_stagger_ms(session_id)
    };
    retry_after(remaining + margin)
}
