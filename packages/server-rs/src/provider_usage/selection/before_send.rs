use std::{
    future::Future,
    sync::{Arc, atomic::Ordering},
};

use axum::http::StatusCode as Status;

use super::super::{Endpoint, plans, shared::Http};
use super::{
    accepts_method, adapter_for_provider,
    credentials::build_credential,
    native::{native_credentials, native_integration, native_provider, native_session},
    quota::{ReadState, read_credential_quota},
    service::ActivationGuard,
};
use crate::{App, Error, auth::Principal, error, shared::now_ms};

fn selection_failed() -> Error {
    error(Status::BAD_GATEWAY, "PROVIDER_ACCOUNT_SELECTION_FAILED")
}

/// Admission-time provider account rotation before prompt/command forwarding.
/// Never blocks when disabled or quota is unavailable; ambiguous activation fails closed with 502.
pub(crate) async fn before_send<F, Fut>(
    app: &App,
    endpoint: &Arc<Endpoint>,
    principal: &Principal,
    session_id: &str,
    validate: F,
) -> Result<(), Error>
where
    F: Fn(String) -> Fut,
    Fut: Future<Output = bool>,
{
    before_send_with_http(app, endpoint, principal, session_id, app.provider_usage.http(), validate).await
}

async fn before_send_with_http<F, Fut>(
    app: &App,
    endpoint: &Arc<Endpoint>,
    principal: &Principal,
    session_id: &str,
    http: &Http,
    validate: F,
) -> Result<(), Error>
where
    F: Fn(String) -> Fut,
    Fut: Future<Output = bool>,
{
    let service = &app.provider_usage.accounts;
    if !service.any_enabled(app) {
        return Ok(());
    }
    let state = service.connection_state(endpoint);
    let activation_dispatched = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let dispatched_ref = Arc::clone(&activation_dispatched);
    let work = async {
        let _gate = state.gate.lock().await;
        principal.live()?;
        if !app.native.current(endpoint) {
            return Err(crate::opencode_wire::pre_dispatch_unavailable());
        }
        let (epoch, manual) = {
            let inner = state.inner.lock().unwrap();
            (inner.epoch, inner.manual)
        };
        let policy_revision = service.policy_revision();
        if !service.any_enabled(app) || manual > 0 {
            return Ok(());
        }
        let Ok(session) = native_session(app, endpoint, session_id).await else { return Ok(()) };
        let Some(provider_id) = session["model"]["providerID"].as_str() else { return Ok(()) };
        let Some(model_id) = session["model"]["id"].as_str() else { return Ok(()) };
        if session["location"].get("workspaceID").is_some() {
            return Ok(());
        }
        let Some(directory) = session["location"]["directory"].as_str() else { return Ok(()) };
        if !validate(directory.to_owned()).await {
            return Ok(());
        }
        let Ok(provider) = native_provider(app, endpoint, provider_id, directory).await else { return Ok(()) };
        let Some(spec) = adapter_for_provider(&provider) else { return Ok(()) };
        if !service.is_enabled(app, spec.integration_id) {
            return Ok(());
        }
        let integration_id = spec.integration_id;
        let fenced = || {
            let inner = state.inner.lock().unwrap();
            epoch != inner.epoch
                || inner.manual > 0
                || policy_revision != service.policy_revision()
                || !service.is_enabled(app, integration_id)
        };
        let Ok(integration) = native_integration(app, endpoint, integration_id, directory).await else { return Ok(()) };
        let Some(connections) = integration["connections"].as_array() else { return Ok(()) };
        let Some(selected) = connections.first() else { return Ok(()) };
        let Some(selected_id) = selected["id"].as_str() else { return Ok(()) };
        if selected["type"] != "credential"
            || !selected["method"].as_str().is_some_and(|m| accepts_method(spec, m))
            || selected["status"]["status"] == "needs_auth"
        {
            return Ok(());
        }
        let Ok(entries) = native_credentials(app, endpoint).await else { return Ok(()) };
        let Some(current_entry) = entries
            .iter()
            .find(|e| e["integrationID"] == integration_id && e["id"] == selected_id && e["active"] == true)
        else {
            return Ok(());
        };
        let Some(current) = build_credential(spec, current_entry, now_ms()) else { return Ok(()) };
        let current_scope = current.quota_scope(Some(model_id));
        let current_read = read_credential_quota(&app.provider_usage, &current, http, Some(model_id)).await.reconcile(
            &state,
            epoch,
            integration_id,
            selected_id,
            &current_scope,
        );
        if fenced() || current_read.state == ReadState::Available {
            return Ok(());
        }
        let current_marked =
            state.inner.lock().unwrap().marks.has(integration_id, selected_id, &current_scope, now_ms());
        if current_read.state != ReadState::Exhausted && !current_marked {
            return Ok(());
        }

        // Stable native catalog order; at most 20 candidates; never temporarily activate candidates.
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
            let Some(entry) = entries.iter().find(|e| e["integrationID"] == integration_id && e["id"] == candidate_id)
            else {
                continue;
            };
            let Some(cred) = build_credential(spec, entry, now_ms()) else { continue };
            let candidate_scope = cred.quota_scope(Some(model_id));
            let read = read_credential_quota(&app.provider_usage, &cred, http, Some(model_id)).await.reconcile(
                &state,
                epoch,
                integration_id,
                candidate_id,
                &candidate_scope,
            );
            if fenced() {
                return Ok(());
            }
            let acceptable = match read.state {
                ReadState::Available => true,
                ReadState::Unknown if spec.reactive => {
                    !state.inner.lock().unwrap().marks.has(integration_id, candidate_id, &candidate_scope, now_ms())
                }
                _ => false,
            };
            if !acceptable {
                continue;
            }

            if fenced() || !validate(directory.to_owned()).await {
                return Ok(());
            }

            let Ok(latest) = native_integration(app, endpoint, integration_id, directory).await else { return Ok(()) };
            let Ok(fresh_entries) = native_credentials(app, endpoint).await else { return Ok(()) };
            let latest_connections = latest["connections"].as_array();
            let current_conn = latest_connections.and_then(|c| c.first());
            let candidate_conn = latest_connections
                .and_then(|c| c.iter().find(|item| item["type"] == "credential" && item["id"] == candidate_id));
            let fresh_current = fresh_entries
                .iter()
                .find(|e| e["id"] == selected_id && e["active"] == true && e["integrationID"] == integration_id);
            let fresh_candidate =
                fresh_entries.iter().find(|e| e["id"] == candidate_id && e["integrationID"] == integration_id);
            let verify_now = now_ms();
            if current_conn.is_none_or(|c| c["type"] != "credential" || c["id"] != selected_id)
                || candidate_conn.is_none_or(|c| c["status"]["status"] == "needs_auth")
                || fresh_current.and_then(|e| build_credential(spec, e, verify_now)).map(|c| c.identity).as_deref()
                    != Some(current.identity.as_str())
                || fresh_candidate.and_then(|e| build_credential(spec, e, verify_now)).map(|c| c.identity).as_deref()
                    != Some(cred.identity.as_str())
            {
                return Ok(());
            }

            let Ok(latest_session) = native_session(app, endpoint, session_id).await else { return Ok(()) };
            if latest_session["location"]["directory"] != directory
                || latest_session["location"].get("workspaceID").is_some()
                || latest_session["model"]["providerID"] != provider_id
                || latest_session["model"]["id"] != model_id
                || !validate(directory.to_owned()).await
            {
                return Ok(());
            }
            let _activate_lock = state.activate_gate.lock().await;
            principal.live()?;
            if !app.native.current(endpoint) {
                return Err(crate::opencode_wire::pre_dispatch_unavailable());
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
                    return Ok(());
                }
                let switched_at = now_ms() as f64;
                inner.marks.switched(integration_id, switched_at, Some(Some(candidate_id.to_owned())));
                inner.marks.record_auto_switch(integration_id, selected_id, &current_scope, switched_at);
            }
            let url = endpoint
                .url
                .join(&format!("/api/credential/{}/activate", plans::encode(candidate_id)))
                .map_err(|_| selection_failed())?;
            dispatched_ref.store(true, Ordering::SeqCst);
            let mut activation_guard =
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
                return Err(selection_failed());
            }
            activation_guard.completed_ok = true;
            return Ok(());
        }
        Ok(())
    };

    tokio::select! {
        biased;
        _ = principal.0.cancelled() => {
            if activation_dispatched.load(Ordering::SeqCst) {
                Err(selection_failed())
            } else {
                Err(crate::auth::unauthorized())
            }
        }
        _ = app.native.wait_retired(endpoint) => {
            if activation_dispatched.load(Ordering::SeqCst) {
                Err(selection_failed())
            } else {
                Err(crate::opencode_wire::pre_dispatch_unavailable())
            }
        }
        result = tokio::time::timeout(service.preflight_timeout, work) => match result {
            Ok(outcome) => outcome,
            Err(_) => {
                if activation_dispatched.load(Ordering::SeqCst) {
                    Err(selection_failed())
                } else if !app.native.current(endpoint) {
                    Err(crate::opencode_wire::pre_dispatch_unavailable())
                } else {
                    Ok(())
                }
            }
        }
    }
}
