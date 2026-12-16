use std::{
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    time::Duration,
};

use serde_json::Value;
use tokio::sync::Mutex as AsyncMutex;

use super::super::{
    Endpoint,
    quota_marks::{EventDedupe, MAX_PENDING, QuotaFailure, QuotaMarks, parse_quota_failure},
};
use super::{
    accepts_method, adapter_for_provider, any_adapter_enabled_in_owner_map,
    native::{active_credential, active_identity, native_integration, native_provider, native_session},
    supports,
};
use crate::{App, Shared, shared::now_ms};

const PREFLIGHT_TIMEOUT: Duration = Duration::from_secs(15);
const MARK_TIMEOUT: Duration = Duration::from_secs(10);
const DEFAULT_MARK_SETTLE: Duration = Duration::from_millis(500);

#[derive(Default)]
pub(in crate::provider_usage) struct ConnectionInner {
    pub(in crate::provider_usage) epoch: u64,
    pub(in crate::provider_usage) manual: usize,
    pub(in crate::provider_usage) marks: QuotaMarks,
}

#[derive(Default)]
pub(crate) struct ConnectionState {
    pub(in crate::provider_usage) gate: Arc<AsyncMutex<()>>,
    pub(in crate::provider_usage) activate_gate: Arc<AsyncMutex<()>>,
    observer_gate: Arc<AsyncMutex<()>>,
    observer_pending: AtomicUsize,
    pub(in crate::provider_usage) inner: Mutex<ConnectionInner>,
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
            mark_settle,
            preflight_timeout,
        }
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

    pub(super) fn any_enabled(&self, app: &App) -> bool {
        let owner = app.settings.owner(crate::settings::Kind::Config, "providerAccounts");
        any_adapter_enabled_in_owner_map(&owner)
    }

    /// Synchronous, bounded native event hook called when an `instance.event` is routed to an
    /// owned workspace. Attribution reads run off the relay per connection.
    pub(crate) fn observe_event(&self, app: &Shared, endpoint: &Arc<Endpoint>, event: &Value) {
        let Some(kind) = event["type"].as_str() else { return };
        if !matches!(
            kind,
            "credential.switched" | "session.step.started" | "session.step.failed" | "session.execution.failed"
        ) {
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
        if kind == "credential.switched" {
            if let Some(integration_id) = event["data"]["integrationID"].as_str() {
                let cred = match event["data"].get("credentialID") {
                    Some(Value::String(id)) => Some(Some(id.clone())),
                    Some(Value::Null) => Some(None),
                    _ => None,
                };
                state.inner.lock().unwrap().marks.switched(integration_id, created, cred);
            }
            return;
        }
        if kind == "session.step.started" {
            if let Some(session_id) = event["data"]["sessionID"].as_str() {
                let provider_id = event["data"]["model"]["providerID"].as_str().map(str::to_owned);
                let model_id = event["data"]["model"]["id"].as_str().map(str::to_owned);
                state.inner.lock().unwrap().marks.step_started(session_id, created, provider_id, model_id);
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

struct PendingGuard<'a>(&'a AtomicUsize);
impl Drop for PendingGuard<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}
