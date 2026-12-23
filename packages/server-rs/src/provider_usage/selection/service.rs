use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use serde_json::Value;
use tokio::sync::{Mutex as AsyncMutex, watch};

use super::super::{
    Endpoint,
    quota_marks::{EventDedupe, MAX_PENDING, QuotaFailure, QuotaMarks, parse_quota_failure},
    shared::FAILED,
    turn_recovery,
};
use super::{
    accepts_method, adapter_for_provider, after_step, any_adapter_enabled_in_owner_map,
    native::{active_credential, active_identity, native_integration, native_provider, native_session},
    quota::{self, Age, Fetched, ReadOutcome, ReadState},
    supports,
};
use crate::{App, Shared, shared::now_ms};

const PREFLIGHT_TIMEOUT: Duration = Duration::from_secs(15);
const MARK_TIMEOUT: Duration = Duration::from_secs(10);
const DEFAULT_MARK_SETTLE: Duration = Duration::from_millis(500);
/// How long a step check reuses an account's reading.
const READING_TTL: Duration = Duration::from_secs(60);
const MAX_READINGS: usize = 64;
const MAX_HOOKED: usize = 64;

/// The last answer about an account and the last time it was asked, kept apart: a call that is
/// pending or cancelled leaves the answer readable.
struct Reading {
    identity: String,
    asked: Instant,
    answer: Option<(Instant, Arc<Fetched>)>,
}

#[derive(Default)]
pub(in crate::provider_usage) struct ConnectionInner {
    pub(in crate::provider_usage) epoch: u64,
    pub(in crate::provider_usage) manual: usize,
    pub(in crate::provider_usage) marks: QuotaMarks,
    /// The account last picked outside this service, by integration.
    held: HashMap<String, String>,
    /// The account this service asked OpenCode to activate, until that switch is reported.
    requested: HashMap<String, String>,
    /// Conversations the plugin's hook asked about, until their pause is reported or their turn ends.
    pub(in crate::provider_usage) hooked: HashSet<String>,
}

impl ConnectionInner {
    pub(in crate::provider_usage) fn hook_asked(&mut self, session_id: &str) {
        if self.hooked.len() >= MAX_HOOKED {
            self.hooked.clear();
        }
        self.hooked.insert(session_id.to_owned());
    }

    /// Whether the user picked `id` while it was past the margin, which keeps it until it is full.
    /// A reading under the margin ends that: the account is then left like any other.
    pub(in crate::provider_usage) fn holds(
        &mut self,
        integration_id: &str,
        id: &str,
        read: ReadOutcome,
        margin: u8,
    ) -> bool {
        if self.held.get(integration_id).is_none_or(|held| held != id) {
            return false;
        }
        if read.state == ReadState::Available && read.peak < margin {
            self.held.remove(integration_id);
            return false;
        }
        true
    }

    /// Recorded before the request leaves, so that its report is ours even if the answer is lost.
    pub(in crate::provider_usage) fn activating(&mut self, integration_id: &str, id: &str) {
        self.held.remove(integration_id);
        self.requested.insert(integration_id.to_owned(), id.to_owned());
    }

    /// Any switch this service did not ask for is the user's, or another client's, which counts the same.
    fn switch_reported(&mut self, integration_id: &str, id: &str) -> bool {
        // Any report ends the request: left behind, it would pass a later choice off as ours.
        if self.requested.remove(integration_id).is_some_and(|requested| requested == id) {
            return false;
        }
        self.held.insert(integration_id.to_owned(), id.to_owned());
        true
    }
}

#[derive(Default)]
pub(crate) struct ConnectionState {
    pub(in crate::provider_usage) gate: Arc<AsyncMutex<()>>,
    pub(in crate::provider_usage) activate_gate: Arc<AsyncMutex<()>>,
    observer_gate: Arc<AsyncMutex<()>>,
    observer_pending: AtomicUsize,
    step_checks: AtomicUsize,
    pub(in crate::provider_usage) recoveries: AtomicUsize,
    /// Sends and refusals waiting for `gate` or holding it: step checks give way to them.
    foreground: watch::Sender<usize>,
    pub(in crate::provider_usage) inner: Mutex<ConnectionInner>,
}

pub(in crate::provider_usage) struct Foreground<'a>(&'a watch::Sender<usize>);

impl Drop for Foreground<'_> {
    fn drop(&mut self) {
        self.0.send_modify(|n| *n -= 1);
    }
}

impl ConnectionState {
    /// Announces a send or a refusal until the guard drops.
    pub(in crate::provider_usage) fn foreground(&self) -> Foreground<'_> {
        self.foreground.send_modify(|n| *n += 1);
        Foreground(&self.foreground)
    }

    /// The margin for a decision about `provider_id`, from the conversations at work on it.
    pub(in crate::provider_usage) fn margin(&self, provider_id: &str) -> u8 {
        quota::margin(self.inner.lock().unwrap().marks.at_work(provider_id, now_ms() as f64))
    }

    /// Resolves once a send or a refusal is there.
    pub(super) async fn wanted(&self) {
        let _ = self.foreground.subscribe().wait_for(|n| *n > 0).await;
    }
}

/// RAII fence held while a local manual credential/integration mutation is in flight.
pub(crate) struct ManualGuard {
    state: Arc<ConnectionState>,
}

impl Drop for ManualGuard {
    fn drop(&mut self) {
        let mut inner = self.state.inner.lock().unwrap();
        inner.manual = inner.manual.saturating_sub(1);
        inner.epoch = inner.epoch.saturating_add(1);
        inner.marks.manual_change(now_ms());
    }
}

pub(crate) struct AccountService {
    policy_revision: AtomicU64,
    connections: Mutex<Vec<(Weak<Endpoint>, Arc<ConnectionState>)>>,
    dedupe: Mutex<EventDedupe>,
    readings: Mutex<VecDeque<Reading>>,
    mark_settle: Duration,
    pub(in crate::provider_usage) preflight_timeout: Duration,
}

impl Default for AccountService {
    fn default() -> Self {
        Self::with_timeouts(DEFAULT_MARK_SETTLE, PREFLIGHT_TIMEOUT)
    }
}

impl AccountService {
    pub(crate) fn with_timeouts(mark_settle: Duration, preflight_timeout: Duration) -> Self {
        Self {
            policy_revision: AtomicU64::new(0),
            connections: Mutex::new(Vec::new()),
            dedupe: Mutex::new(EventDedupe::default()),
            readings: Mutex::new(VecDeque::new()),
            mark_settle,
            preflight_timeout,
        }
    }

    /// `Err` is what to reuse: an answer under a minute old, else a failure when no call is due.
    /// `Ok` records the call the caller now makes.
    pub(super) fn claim_reading(&self, identity: &str, age: Age) -> Result<Instant, Arc<Fetched>> {
        let mut readings = self.readings.lock().unwrap();
        let position = readings.iter().position(|reading| reading.identity == identity);
        if age != Age::New {
            if let Some(i) = position
                && let Some((at, fetched)) = &readings[i].answer
                && at.elapsed() < READING_TTL
            {
                return Err(Arc::clone(fetched));
            }
            if age == Age::Known || position.is_some_and(|i| readings[i].asked.elapsed() < READING_TTL) {
                return Err(Arc::new(Err(FAILED)));
            }
        }
        let asked = Instant::now();
        if let Some(i) = position {
            readings[i].asked = asked;
        } else {
            if readings.len() >= MAX_READINGS {
                readings.pop_front();
            }
            readings.push_back(Reading { identity: identity.to_owned(), asked, answer: None });
        }
        Ok(asked)
    }

    pub(super) fn keep_reading(&self, identity: &str, asked: Instant, fetched: Arc<Fetched>) {
        let mut readings = self.readings.lock().unwrap();
        if let Some(reading) = readings.iter_mut().find(|reading| reading.identity == identity)
            && reading.answer.as_ref().is_none_or(|(at, _)| *at <= asked)
        {
            reading.answer = Some((asked, fetched));
        }
    }

    /// Stands for the minute passing.
    #[cfg(test)]
    pub(in crate::provider_usage) fn expire_readings(&self) {
        self.readings.lock().unwrap().clear();
    }

    #[cfg(test)]
    pub(in crate::provider_usage) fn active_at(
        &self,
        endpoint: &Arc<Endpoint>,
        integration_id: &str,
        at: f64,
    ) -> Option<Option<String>> {
        let state = self.connection_state(endpoint);
        let inner = state.inner.lock().unwrap();
        inner.marks.active_at(integration_id, at).map(|opt| opt.map(str::to_owned))
    }

    pub(in crate::provider_usage) fn connection_state(&self, endpoint: &Arc<Endpoint>) -> Arc<ConnectionState> {
        let mut list = self.connections.lock().unwrap();
        list.retain(|(weak, _)| weak.strong_count() > 0);
        if let Some((_, existing)) =
            list.iter().find(|(weak, _)| weak.upgrade().is_some_and(|e| Arc::ptr_eq(&e, endpoint)))
        {
            return Arc::clone(existing);
        }
        let created = Arc::new(ConnectionState::default());
        list.push((Arc::downgrade(endpoint), Arc::clone(&created)));
        created
    }

    pub(crate) fn note_policy_change(&self) {
        self.policy_revision.fetch_add(1, Ordering::SeqCst);
    }

    pub(crate) fn policy_revision(&self) -> u64 {
        self.policy_revision.load(Ordering::SeqCst)
    }

    /// Fence local explicit credential/integration mutations immediately, including switches
    /// away and back. A manual account change also forgets reactive exhaustion marks.
    pub(crate) async fn manual_fence(&self, endpoint: &Arc<Endpoint>) -> ManualGuard {
        let state = self.connection_state(endpoint);
        let activate = state.activate_gate.lock().await;
        {
            let mut inner = state.inner.lock().unwrap();
            inner.epoch = inner.epoch.saturating_add(1);
            inner.manual = inner.manual.saturating_add(1);
            inner.marks.manual_change(now_ms());
            inner.requested.clear();
        }
        drop(activate);
        ManualGuard { state }
    }

    pub(crate) fn is_enabled(&self, app: &App, integration_id: &str) -> bool {
        if !supports(integration_id) {
            return false;
        }
        app.settings
            .owner(crate::settings::Kind::Config, "providerAccounts")
            .get("autoSelect")
            .and_then(|policy| policy.get(integration_id))
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }

    pub(in crate::provider_usage) fn any_enabled(&self, app: &App) -> bool {
        let owner = app.settings.owner(crate::settings::Kind::Config, "providerAccounts");
        any_adapter_enabled_in_owner_map(&owner)
    }

    /// Synchronous, bounded hook on every native event, open project or not.
    /// Attribution reads and step checks run off the event stream.
    pub(crate) fn observe_event(&self, app: &Shared, endpoint: &Arc<Endpoint>, event: &Value) {
        let Some(kind) = event["type"].as_str() else { return };
        // A conversation that runs again, is stopped, archived or gone is not restarted at a reset.
        if matches!(
            kind,
            "session.execution.started" | "session.execution.interrupted" | "session.archived" | "session.deleted"
        ) && let Some(session_id) = event["data"]["sessionID"].as_str()
        {
            app.provider_usage.waits.forget(session_id);
        }
        if !matches!(
            kind,
            "credential.switched"
                | "session.step.started"
                | "session.step.ended"
                | "session.step.failed"
                | "session.execution.succeeded"
                | "session.execution.failed"
                | "session.execution.interrupted"
                | "session.retry.scheduled"
        ) {
            return;
        }
        // Most step ends call for no check: leave them before they take a place or a dedupe slot.
        if kind == "session.step.ended" && (!self.any_enabled(app) || event["location"].get("workspaceID").is_some()) {
            return;
        }
        {
            let mut dedupe = self.dedupe.lock().unwrap();
            if !dedupe.once(event["id"].as_str()) {
                return;
            }
        }
        let created = event["created"].as_f64().filter(|n| n.is_finite()).unwrap_or_else(|| now_ms() as f64);
        let state = self.connection_state(endpoint);
        if kind.starts_with("session.execution.")
            && let Some(session_id) = event["data"]["sessionID"].as_str()
        {
            let mut inner = state.inner.lock().unwrap();
            inner.marks.turn_ended(session_id);
            inner.hooked.remove(session_id);
        }
        // Before the failure dedupe below, which keeps only the first report of a refusal.
        if matches!(kind, "session.retry.scheduled" | "session.execution.failed") {
            turn_recovery::observe(app, endpoint, &state, event);
        }
        if kind == "credential.switched" {
            if let Some(integration_id) = event["data"]["integrationID"].as_str() {
                let cred = match event["data"].get("credentialID") {
                    Some(Value::String(id)) => Some(Some(id.clone())),
                    Some(Value::Null) => Some(None),
                    _ => None,
                };
                let mut inner = state.inner.lock().unwrap();
                let chosen = match &cred {
                    Some(Some(id)) => inner.switch_reported(integration_id, id),
                    _ => {
                        inner.requested.remove(integration_id);
                        false
                    }
                };
                inner.marks.switched(integration_id, created, cred);
                drop(inner);
                if chosen {
                    app.provider_usage.waits.forget_integration(integration_id);
                }
            }
            return;
        }
        if kind == "session.step.ended" {
            let Some(session_id) = event["data"]["sessionID"].as_str().map(str::to_owned) else { return };
            if state
                .step_checks
                .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| (n < MAX_PENDING).then_some(n + 1))
                .is_err()
            {
                return;
            }
            let app = Arc::clone(app);
            let endpoint = Arc::clone(endpoint);
            tokio::spawn(async move {
                let _pending = PendingGuard(&state.step_checks);
                after_step(&app, &endpoint, &session_id).await;
            });
            return;
        }
        if kind == "session.step.started" {
            if let Some(session_id) = event["data"]["sessionID"].as_str() {
                let provider_id = event["data"]["model"]["providerID"].as_str().map(str::to_owned);
                let model_id = event["data"]["model"]["id"].as_str().map(str::to_owned);
                // The request left before this event: a switch in between does not make it the new account's.
                let sent = event["data"]["started"].as_f64().filter(|n| n.is_finite()).unwrap_or(created);
                state.inner.lock().unwrap().marks.step_started(session_id, sent, provider_id, model_id);
            }
            return;
        }
        let Some(mut failure) = parse_quota_failure(event) else { return };
        failure.watermark = Some(state.inner.lock().unwrap().marks.watermark());
        {
            let mut dedupe = self.dedupe.lock().unwrap();
            if !dedupe.accept_failure(&failure.session_id, failure.failed_at) {
                return;
            }
        }
        if state
            .observer_pending
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| (n < MAX_PENDING).then_some(n + 1))
            .is_err()
        {
            return;
        }
        let app = Arc::clone(app);
        let endpoint = Arc::clone(endpoint);
        let conn = Arc::clone(&state);
        tokio::spawn(async move {
            let _pending = PendingGuard(&conn.observer_pending);
            let _lock = conn.observer_gate.lock().await;
            let _ = tokio::time::timeout(
                MARK_TIMEOUT,
                app.provider_usage.accounts.mark_quota_failure(&app, &endpoint, &failure),
            )
            .await;
        });
    }

    pub(in crate::provider_usage) async fn mark_quota_failure(
        &self,
        app: &App,
        endpoint: &Arc<Endpoint>,
        failure: &QuotaFailure,
    ) -> bool {
        let state = self.connection_state(endpoint);
        let (watermark, step_started_at, step_provider, step_model, epoch) = {
            let inner = state.inner.lock().unwrap();
            let watermark = failure.watermark.unwrap_or_else(|| inner.marks.watermark());
            let (started, provider, model) = inner.marks.step_for(&failure.session_id, failure.failed_at);
            (watermark, started, provider, model, inner.epoch)
        };
        if !app.native.current(endpoint) {
            return false;
        }
        let Ok(session) = native_session(app, endpoint, &failure.session_id).await else { return false };
        let (provider_id, model_id) = match (step_provider.as_deref(), step_model.as_deref()) {
            (Some(p), Some(m)) => (p, Some(m)),
            (None, None) => {
                let Some(p) = session["model"]["providerID"].as_str() else { return false };
                (p, session["model"]["id"].as_str())
            }
            _ => return false,
        };
        if session["location"].get("workspaceID").is_some() {
            return false;
        }
        let Some(directory) = session["location"]["directory"].as_str() else { return false };
        let Ok(provider) = native_provider(app, endpoint, provider_id, directory).await else { return false };
        let Some(spec) = adapter_for_provider(&provider) else { return false };
        if !self.is_enabled(app, spec.integration_id) {
            return false;
        }
        let integration_id = spec.integration_id;
        let Ok(integration) = native_integration(app, endpoint, integration_id, directory).await else { return false };
        let Some(selected) = integration["connections"].as_array().and_then(|list| list.first()) else { return false };
        let Some(selected_id) = selected["id"].as_str() else { return false };
        if selected["type"] != "credential" || !selected["method"].as_str().is_some_and(|m| accepts_method(spec, m)) {
            return false;
        }
        {
            let inner = state.inner.lock().unwrap();
            if let Some(known) = inner.marks.active_at(integration_id, step_started_at)
                && known != Some(selected_id)
            {
                return false;
            }
        }
        let Some(active_cred) = active_credential(app, endpoint, spec, selected_id).await else { return false };
        let scope = active_cred.quota_scope(model_id);
        let limit = active_cred.failure_limit(&scope, failure.kind);
        let identity = active_cred.identity;
        let is_fenced = || {
            let inner = state.inner.lock().unwrap();
            epoch != inner.epoch
                || inner.manual > 0
                || inner.marks.switched_since(integration_id, step_started_at)
                || inner.marks.changed_after(integration_id, watermark)
        };
        if is_fenced() {
            return false;
        }
        if !self.mark_settle.is_zero() {
            tokio::time::sleep(self.mark_settle).await;
        }
        let Ok(latest) = native_integration(app, endpoint, integration_id, directory).await else { return false };
        let Some(current) = latest["connections"].as_array().and_then(|list| list.first()) else { return false };
        if current["type"] != "credential"
            || current["id"].as_str() != Some(selected_id)
            || active_identity(app, endpoint, spec, selected_id).await.as_deref() != Some(identity.as_str())
        {
            return false;
        }
        if !app.native.current(endpoint) {
            return false;
        }
        let mut inner = state.inner.lock().unwrap();
        if epoch != inner.epoch
            || inner.manual > 0
            || inner.marks.switched_since(integration_id, step_started_at)
            || inner.marks.changed_after(integration_id, watermark)
        {
            return false;
        }
        inner.marks.mark_failure(
            integration_id,
            selected_id,
            limit,
            failure.reset_at,
            failure.limit_name.as_deref(),
            now_ms(),
        );
        true
    }
}

pub(in crate::provider_usage) struct ActivationGuard {
    pub(in crate::provider_usage) state: Arc<ConnectionState>,
    pub(in crate::provider_usage) integration_id: &'static str,
    pub(in crate::provider_usage) completed_ok: bool,
}

impl Drop for ActivationGuard {
    fn drop(&mut self) {
        if !self.completed_ok {
            self.state.inner.lock().unwrap().marks.active_unknown(self.integration_id);
        }
    }
}

pub(in crate::provider_usage) struct PendingGuard<'a>(pub(in crate::provider_usage) &'a AtomicUsize);
impl Drop for PendingGuard<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}
