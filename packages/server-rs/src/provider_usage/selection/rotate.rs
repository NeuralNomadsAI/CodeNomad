//! The one account choice shared by send admission, step ends and refused requests.
use std::{
    future::Future,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use axum::http::StatusCode as Status;
use serde_json::Value;

use super::super::{Endpoint, plans, shared::Http};
use super::{
    AdapterSpec, accepts_method,
    credentials::{SelectionCredential, build_credential},
    native::{native_credentials, native_integration, native_session},
    quota::{Age, ReadOutcome, ReadState, credential_quota},
    service::{ActivationGuard, ConnectionState},
};
use crate::{App, Error, shared::now_ms};

/// Why the active account should be left.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::provider_usage) enum Leave {
    /// Full or refused: any usable account takes over, one under the margin first.
    Spent,
    /// Past the margin: only an account known to be under it takes over.
    Spare,
}

/// `held` is set when the user picked the account while it was already past the margin.
pub(super) fn leave(active: ReadOutcome, marked: bool, held: bool, margin: u8) -> Option<Leave> {
    if active.state == ReadState::Exhausted || (marked && active.state != ReadState::Available) {
        return Some(Leave::Spent);
    }
    (active.state == ReadState::Available && active.used >= margin && !held).then_some(Leave::Spare)
}

/// What one choice is made on. A change to any of it before the activation cancels the switch.
pub(in crate::provider_usage) struct Rotation<'a> {
    pub app: &'a App,
    pub endpoint: &'a Arc<Endpoint>,
    pub state: &'a Arc<ConnectionState>,
    pub http: &'a Http,
    pub spec: &'static AdapterSpec,
    pub epoch: u64,
    pub policy_revision: u64,
    pub session_id: &'a str,
    pub directory: &'a str,
    pub provider_id: &'a str,
    pub model_id: &'a str,
    pub connections: &'a [Value],
    pub entries: &'a [Value],
    pub active_id: &'a str,
    pub active_identity: &'a str,
    pub active_scope: &'a str,
    /// Percent used from which an account does not qualify, one value for the whole decision.
    pub margin: u8,
    /// Set before the activation request leaves.
    pub dispatched: &'a AtomicBool,
}

pub(in crate::provider_usage) struct Candidate {
    id: String,
    credential: SelectionCredential,
    scope: String,
    unknown: bool,
}

/// The user, the policy or the native connection changed while accounts were being read.
pub(in crate::provider_usage) struct Fenced;

#[derive(Debug, PartialEq, Eq)]
pub(in crate::provider_usage) enum Activation {
    Done,
    /// Something moved; nothing was sent.
    Abandoned,
    /// OpenCode did not confirm the switch.
    Unconfirmed,
}

impl Rotation<'_> {
    pub(in crate::provider_usage) fn fenced(&self) -> bool {
        if !self.app.native.current(self.endpoint) {
            return true;
        }
        let service = &self.app.provider_usage.accounts;
        let inner = self.state.inner.lock().unwrap();
        self.epoch != inner.epoch
            || inner.manual > 0
            || self.policy_revision != service.policy_revision()
            || !service.is_enabled(self.app, self.spec.integration_id)
    }

    /// The first account in native order that fits `why`, among at most 20. `recent` allows readings
    /// up to a minute old, and `skipped` receives the reset of each account that cannot serve.
    /// Once an account can take over a full one, the rest are only looked up, never asked.
    pub(in crate::provider_usage) async fn pick(
        &self,
        why: Leave,
        recent: bool,
        mut skipped: impl FnMut(Option<u64>),
    ) -> Result<Option<Candidate>, Fenced> {
        let integration_id = self.spec.integration_id;
        let mut past_margin = None;
        for connection in self.connections.iter().skip(1).take(20) {
            if connection["type"] != "credential"
                || !connection["method"].as_str().is_some_and(|m| accepts_method(self.spec, m))
                || connection["status"]["status"] == "needs_auth"
            {
                continue;
            }
            let Some(id) = connection["id"].as_str() else { continue };
            if self.state.inner.lock().unwrap().marks.is_ping_pong(
                integration_id,
                id,
                self.active_scope,
                now_ms() as f64,
            ) {
                continue;
            }
            let Some(entry) = self.entries.iter().find(|e| e["integrationID"] == integration_id && e["id"] == id)
            else {
                continue;
            };
            let Some(credential) = build_credential(self.spec, entry, now_ms()) else { continue };
            let scope = credential.quota_scope(Some(self.model_id));
            let age = match why {
                Leave::Spent if past_margin.is_some() => Age::Known,
                Leave::Spent if !recent => Age::New,
                _ => Age::Recent,
            };
            let read = credential_quota(&self.app.provider_usage, &credential, self.http, Some(self.model_id), age)
                .await
                .reconcile(self.state, self.epoch, integration_id, id, &scope);
            if self.fenced() {
                return Err(Fenced);
            }
            let usable = match read.state {
                ReadState::Available => true,
                ReadState::Exhausted => {
                    skipped(read.reset_at);
                    false
                }
                ReadState::Unknown => {
                    let inner = self.state.inner.lock().unwrap();
                    if let Some(mark) = inner.marks.blocking(integration_id, id, &scope, now_ms()) {
                        skipped(mark.reset_at);
                        false
                    } else {
                        self.spec.reactive
                    }
                }
                ReadState::Rejected => false,
            };
            if !usable {
                continue;
            }
            let candidate =
                Candidate { id: id.to_owned(), credential, scope, unknown: read.state == ReadState::Unknown };
            // Past the margin on any model disqualifies, so that two models cannot trade accounts back and forth.
            if read.state == ReadState::Available && read.peak < self.margin {
                return Ok(Some(candidate));
            }
            // Otherwise a full account is still left for the first usable one in native order.
            if why == Leave::Spent {
                if read.state == ReadState::Unknown && past_margin.is_none() {
                    return Ok(Some(candidate));
                }
                past_margin.get_or_insert(candidate);
            }
        }
        Ok(past_margin)
    }

    /// Activates `candidate` if both accounts and the session are still what they were.
    pub(in crate::provider_usage) async fn activate<F, Fut>(
        &self,
        candidate: Candidate,
        validate: F,
        live: impl Fn() -> Result<(), Error>,
    ) -> Result<Activation, Error>
    where
        F: Fn(String) -> Fut,
        Fut: Future<Output = bool>,
    {
        let Rotation { app, endpoint, spec, directory, active_id, .. } = *self;
        let integration_id = spec.integration_id;
        let candidate_id = candidate.id.as_str();
        if self.fenced() || !validate(directory.to_owned()).await {
            return Ok(Activation::Abandoned);
        }
        let Ok(latest) = native_integration(app, endpoint, integration_id, directory).await else {
            return Ok(Activation::Abandoned);
        };
        let Ok(entries) = native_credentials(app, endpoint).await else { return Ok(Activation::Abandoned) };
        let connections = latest["connections"].as_array();
        let active = connections.and_then(|c| c.first());
        let target = connections.and_then(|c| c.iter().find(|i| i["type"] == "credential" && i["id"] == candidate_id));
        let fresh_active = entries
            .iter()
            .find(|e| e["id"] == active_id && e["active"] == true && e["integrationID"] == integration_id);
        let fresh_target = entries.iter().find(|e| e["id"] == candidate_id && e["integrationID"] == integration_id);
        let now = now_ms();
        if active.is_none_or(|c| c["type"] != "credential" || c["id"] != active_id)
            || target.is_none_or(|c| c["status"]["status"] == "needs_auth")
            || fresh_active.and_then(|e| build_credential(spec, e, now)).map(|c| c.identity).as_deref()
                != Some(self.active_identity)
            || fresh_target.and_then(|e| build_credential(spec, e, now)).map(|c| c.identity).as_deref()
                != Some(candidate.credential.identity.as_str())
        {
            return Ok(Activation::Abandoned);
        }
        let Ok(session) = native_session(app, endpoint, self.session_id).await else {
            return Ok(Activation::Abandoned);
        };
        if session["location"]["directory"] != directory
            || session["location"].get("workspaceID").is_some()
            || session["model"]["providerID"] != self.provider_id
            || session["model"]["id"] != self.model_id
            || !validate(directory.to_owned()).await
        {
            return Ok(Activation::Abandoned);
        }
        let _activate_lock = self.state.activate_gate.lock().await;
        live()?;
        {
            let service = &app.provider_usage.accounts;
            let mut inner = self.state.inner.lock().unwrap();
            if self.epoch != inner.epoch
                || inner.manual > 0
                || self.policy_revision != service.policy_revision()
                || !service.is_enabled(app, integration_id)
                || (candidate.unknown && inner.marks.has(integration_id, candidate_id, &candidate.scope, now_ms()))
            {
                return Ok(Activation::Abandoned);
            }
            let switched_at = now_ms() as f64;
            inner.marks.switched(integration_id, switched_at, Some(Some(candidate_id.to_owned())));
            inner.marks.record_auto_switch(integration_id, active_id, self.active_scope, switched_at);
            inner.activating(integration_id, candidate_id);
        }
        let Ok(url) = endpoint.url.join(&format!("/api/credential/{}/activate", plans::encode(candidate_id))) else {
            return Ok(Activation::Unconfirmed);
        };
        self.dispatched.store(true, Ordering::SeqCst);
        let mut guard = ActivationGuard { state: Arc::clone(self.state), integration_id, completed_ok: false };
        let activated = app
            .native
            .client
            .post(url)
            .basic_auth("opencode", Some(&endpoint.password))
            .send()
            .await
            .is_ok_and(|res| res.status() == Status::NO_CONTENT);
        if !activated {
            return Ok(Activation::Unconfirmed);
        }
        guard.completed_ok = true;
        Ok(Activation::Done)
    }
}
