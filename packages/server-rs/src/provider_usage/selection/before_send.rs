use std::{
    future::Future,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use axum::http::StatusCode as Status;

use super::super::{Endpoint, shared::Http};
use super::{
    accepts_method, adapter_for_provider,
    credentials::build_credential,
    native::{native_credentials, native_integration, native_provider, native_session},
    quota::{Age, credential_quota},
    rotate::{Activation, Leave, Rotation, leave},
};
use crate::{
    App, Error, Shared, auth::Principal, error, shared::now_ms, worktrees::ownership::resolve_session_directory,
};

/// Every account is full; the earliest reset one of them announces.
pub(in crate::provider_usage) struct AllFull(pub Option<u64>);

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
    let activation_dispatched = AtomicBool::new(false);
    let live = || {
        principal.live()?;
        if !app.native.current(endpoint) {
            return Err(crate::opencode_wire::pre_dispatch_unavailable());
        }
        Ok(())
    };
    let state = service.connection_state(endpoint);
    let _foreground = state.foreground();
    let work = switch_session(app, endpoint, session_id, http, Age::New, validate, live, &activation_dispatched);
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
            Ok(outcome) => outcome.map(drop),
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

/// The same decision at the end of each step of a turn, off the event stream, margin included.
pub(in crate::provider_usage) async fn after_step(app: &Shared, endpoint: &Arc<Endpoint>, session_id: &str) {
    let service = &app.provider_usage.accounts;
    if !service.any_enabled(app) {
        return;
    }
    let dispatched = AtomicBool::new(false);
    let state = service.connection_state(endpoint);
    let work = switch_unprompted(app, endpoint, session_id, Age::Recent, &dispatched);
    // A send or a refusal never waits for this check: it is dropped, unless its activation is
    // already on its way.
    let give_way = async {
        state.wanted().await;
        if dispatched.load(Ordering::SeqCst) {
            std::future::pending::<()>().await;
        }
    };
    // Nothing waits on the outcome: a failed or late check leaves the next send or refusal to decide.
    tokio::select! {
        biased;
        _ = app.native.wait_retired(endpoint) => {}
        () = give_way => {}
        _ = tokio::time::timeout(service.preflight_timeout, work) => {}
    }
}

/// OpenCode is about to retry a throttled request: the account is left only if it is spent, as at a
/// send.
pub(in crate::provider_usage) async fn on_rate_refusal(app: &Shared, endpoint: &Arc<Endpoint>, session_id: &str) {
    let service = &app.provider_usage.accounts;
    let dispatched = AtomicBool::new(false);
    let state = service.connection_state(endpoint);
    let _foreground = state.foreground();
    let work = switch_unprompted(app, endpoint, session_id, Age::New, &dispatched);
    // A failed switch leaves the next refusal to decide.
    let _ = tokio::time::timeout(service.preflight_timeout, work).await;
}

/// The check before a turn is restarted at a reset: the send's own, on a fresh reading.
pub(in crate::provider_usage) async fn before_restart(
    app: &Shared,
    endpoint: &Arc<Endpoint>,
    session_id: &str,
) -> Result<Option<AllFull>, Error> {
    let service = &app.provider_usage.accounts;
    let dispatched = AtomicBool::new(false);
    let state = service.connection_state(endpoint);
    let _foreground = state.foreground();
    let work = switch_unprompted(app, endpoint, session_id, Age::New, &dispatched);
    // A check that runs out of time leaves the restart to find out.
    tokio::time::timeout(service.preflight_timeout, work).await.unwrap_or(Ok(None))
}

/// `switch_session` for a check no caller waits on, such as one from the event stream.
async fn switch_unprompted(
    app: &Shared,
    endpoint: &Arc<Endpoint>,
    session_id: &str,
    age: Age,
    dispatched: &AtomicBool,
) -> Result<Option<AllFull>, Error> {
    let validate = |directory: String| async move { resolve_session_directory(app, &directory).await.is_some() };
    let live = || {
        if !app.native.current(endpoint) {
            return Err(crate::opencode_wire::pre_dispatch_unavailable());
        }
        Ok(())
    };
    switch_session(app, endpoint, session_id, app.provider_usage.http(), age, validate, live, dispatched).await
}

/// Switches the active account of a session's provider when its quota calls for it.
#[allow(clippy::too_many_arguments)]
async fn switch_session<F, Fut>(
    app: &App,
    endpoint: &Arc<Endpoint>,
    session_id: &str,
    http: &Http,
    age: Age,
    validate: F,
    live: impl Fn() -> Result<(), Error>,
    dispatched: &AtomicBool,
) -> Result<Option<AllFull>, Error>
where
    F: Fn(String) -> Fut,
    Fut: Future<Output = bool>,
{
    let service = &app.provider_usage.accounts;
    let state = service.connection_state(endpoint);
    let _gate = state.gate.lock().await;
    live()?;
    let (epoch, manual) = {
        let inner = state.inner.lock().unwrap();
        (inner.epoch, inner.manual)
    };
    let policy_revision = service.policy_revision();
    if !service.any_enabled(app) || manual > 0 {
        return Ok(None);
    }
    let Ok(session) = native_session(app, endpoint, session_id).await else { return Ok(None) };
    let Some(provider_id) = session["model"]["providerID"].as_str() else { return Ok(None) };
    let Some(model_id) = session["model"]["id"].as_str() else { return Ok(None) };
    if session["location"].get("workspaceID").is_some() {
        return Ok(None);
    }
    let Some(directory) = session["location"]["directory"].as_str() else { return Ok(None) };
    if !validate(directory.to_owned()).await {
        return Ok(None);
    }
    let Ok(provider) = native_provider(app, endpoint, provider_id, directory).await else { return Ok(None) };
    let Some(spec) = adapter_for_provider(&provider) else { return Ok(None) };
    if !service.is_enabled(app, spec.integration_id) {
        return Ok(None);
    }
    let integration_id = spec.integration_id;
    let Ok(integration) = native_integration(app, endpoint, integration_id, directory).await else { return Ok(None) };
    let Some(connections) = integration["connections"].as_array() else { return Ok(None) };
    let Some(selected) = connections.first() else { return Ok(None) };
    let Some(selected_id) = selected["id"].as_str() else { return Ok(None) };
    if selected["type"] != "credential"
        || !selected["method"].as_str().is_some_and(|m| accepts_method(spec, m))
        || selected["status"]["status"] == "needs_auth"
    {
        return Ok(None);
    }
    let Ok(entries) = native_credentials(app, endpoint).await else { return Ok(None) };
    let Some(current_entry) =
        entries.iter().find(|e| e["integrationID"] == integration_id && e["id"] == selected_id && e["active"] == true)
    else {
        return Ok(None);
    };
    let Some(current) = build_credential(spec, current_entry, now_ms()) else { return Ok(None) };
    let current_scope = current.quota_scope(Some(model_id));
    let margin = state.margin(provider_id);
    let read = credential_quota(&app.provider_usage, &current, http, Some(model_id), age).await.reconcile(
        &state,
        epoch,
        integration_id,
        selected_id,
        &current_scope,
    );
    let rotation = Rotation {
        app,
        endpoint,
        state: &state,
        http,
        spec,
        epoch,
        policy_revision,
        session_id,
        directory,
        provider_id,
        model_id,
        connections,
        entries: &entries,
        active_id: selected_id,
        active_identity: &current.identity,
        active_scope: &current_scope,
        margin,
        dispatched,
    };
    if rotation.fenced() {
        return Ok(None);
    }
    let (marked, held) = {
        let mut inner = state.inner.lock().unwrap();
        let marked = inner.marks.has(integration_id, selected_id, &current_scope, now_ms());
        (marked, inner.holds(integration_id, selected_id, read, margin))
    };
    let Some(why) = leave(read, marked, held, margin) else { return Ok(None) };
    // A send leaves only a spent account: the margin is for step ends, which nothing waits on.
    if why == Leave::Spare && age == Age::New {
        return Ok(None);
    }
    let ahead = |reset: &u64| *reset > now_ms();
    let mut soonest = read.reset_at.filter(ahead);
    let skipped = |reset: Option<u64>| soonest = soonest.into_iter().chain(reset.filter(ahead)).min();
    let Ok(picked) = rotation.pick(why, age == Age::Recent, skipped).await else { return Ok(None) };
    let Some(candidate) = picked else { return Ok((why == Leave::Spent).then_some(AllFull(soonest))) };
    match rotation.activate(candidate, validate, live).await? {
        Activation::Unconfirmed => Err(selection_failed()),
        Activation::Done | Activation::Abandoned => Ok(None),
    }
}
