//! Mid-turn provider account rotation and clean quota-exhaustion pause/resume recovery.
use std::{sync::Arc, time::Duration};

use axum::{
    Json,
    http::StatusCode as Status,
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};

use super::{
    Endpoint, plans,
    quota_marks::{PendingResume, parse_error_reset, parse_limit_name},
    selection::{
        ActivationGuard, ReadState, accepts_method, adapter_for_provider, build_credential, native_credentials,
        native_get, native_integration, native_provider, native_session, read_credential_quota,
    },
    shared::Http,
};
use crate::{App, Shared, shared::now_ms};

const MIN_PAUSE_DELAY_MS: u64 = 60_000;
const SHORT_RETRY_BUFFER_MS: u64 = 2_000;
const ROTATED_RETRY_DELAY_MS: u64 = 250;
const RESUME_MARGIN_MS: u64 = 15_000;
const MAX_AUTO_RESUME_DELAY_MS: u64 = 26 * 3_600_000;
const AUTOMATION_HTTP_TIMEOUT: Duration = Duration::from_secs(6);
const MAX_ERROR_MESSAGE_UTF16: usize = 4_096;
const MAX_ERROR_BODY_UTF16: usize = 65_536;

pub(super) const QUOTA_RESUME_PREFIX: &str = "Quota resume";
const QUOTA_RESUME_PROMPT: &str = "Model quota has reset. Continue where you left off.";

fn keep() -> Value {
    json!({ "decision": "keep" })
}

fn retry_after(delay_ms: u64) -> Value {
    json!({ "decision": "retry", "delayMs": delay_ms })
}

fn stop(resume_at: Option<u64>, automation_id: Option<String>) -> Value {
    let mut out = json!({ "decision": "stop" });
    if let Some(ts) = resume_at {
        out["resumeAt"] = json!(ts);
    }
    if let Some(id) = automation_id {
        out["automationId"] = json!(id);
    }
    out
}

fn safe_automation_id(id: &str) -> bool {
    id.strip_prefix("aut_").is_some_and(|rest| {
        (1..=256).contains(&rest.len()) && rest.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    })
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

fn merge_earliest(slot: &mut Option<u64>, candidate: Option<u64>, now: u64) {
    if let Some(ts) = candidate.filter(|&ts| ts > now) {
        *slot = Some(slot.map_or(ts, |prev| prev.min(ts)));
    }
}

fn resume_automation_name(model_id: &str) -> String {
    let clean: String = model_id.trim().chars().filter(|c| !c.is_control()).take(80).collect();
    if clean.is_empty() { QUOTA_RESUME_PREFIX.to_owned() } else { format!("{QUOTA_RESUME_PREFIX} ({clean})") }
}

/// Bridge handler for `mode: "quota-retry"` invoked by the bundled OpenCode plugin's `retry` hook.
/// Always fails open (`{ "decision": "keep" }`) when ownership, endpoint or quota state is uncertain.
pub(crate) async fn handle_retry(app: &Shared, session_id: &str, session_record: &Value, body: &Value) -> Response {
    let Ok(endpoint) = app.native.acquire(tokio::time::Instant::now() + Duration::from_secs(5)).await else {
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
    let provider_id = body["model"]["providerID"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or_else(|| session_record["model"]["providerID"].as_str().filter(|s| !s.is_empty()));
    let model_id = body["model"]["id"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or_else(|| session_record["model"]["id"].as_str().filter(|s| !s.is_empty()));
    let (Some(provider_id), Some(model_id)) = (provider_id, model_id) else {
        return keep();
    };

    let err = &body["error"];
    let err_type = err["type"].as_str();
    let err_status = err["status"].as_u64().and_then(|s| u16::try_from(s).ok());
    let err_message = err["message"].as_str().filter(|s| s.encode_utf16().count() <= MAX_ERROR_MESSAGE_UTF16);
    let err_body = err["body"]
        .as_str()
        .or_else(|| err["response"]["body"].as_str())
        .filter(|s| s.encode_utf16().count() <= MAX_ERROR_BODY_UTF16);

    let is_explicit_quota = err_type == Some("provider.quota");
    let is_quota_429 = err_status == Some(429) && is_quota_text(err_message, err_body);
    if !is_explicit_quota && !is_quota_429 {
        return keep();
    }

    let now = now_ms();
    let limit_name = parse_limit_name(err_body);
    let error_reset = parse_error_reset(err_body, err_message, now);

    let service = &app.provider_usage.accounts;
    let state = service.connection_state(endpoint);

    let work = async {
        let _gate = state.gate.lock().await;
        if !app.native.current(endpoint) {
            return keep();
        }
        let (epoch, manual, step_started_at) = {
            let inner = state.inner.lock().unwrap();
            let (started, _, _) = inner.marks.step_for(session_id, now_ms() as f64);
            (inner.epoch, inner.manual, started)
        };
        let policy_revision = service.policy_revision();

        let mut confirmed_exhausted = is_explicit_quota;
        let mut earliest_reset: Option<u64> = None;

        if let Ok(provider) = native_provider(app, endpoint, provider_id, directory).await
            && let Some(spec) = adapter_for_provider(&provider)
        {
            let integration_id = spec.integration_id;
            let auto_enabled = manual == 0 && service.is_enabled(app, integration_id);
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
                let current_scope = current.quota_scope(Some(model_id));

                // Concurrent-subagent guard: if another session already rotated this integration
                // after our failing attempt started and the new active account is usable, retry
                // immediately on it without falsely marking it exhausted.
                let already_switched = {
                    let mut inner = state.inner.lock().unwrap();
                    inner.marks.switched_since(integration_id, step_started_at)
                        && !inner.marks.has(integration_id, selected_id, &current_scope, now_ms())
                };
                let current_read = read_credential_quota(&app.provider_usage, &current, http, Some(model_id)).await;
                if already_switched {
                    match current_read.state {
                        ReadState::Available => {
                            state.inner.lock().unwrap().marks.clear(integration_id, selected_id, &current_scope);
                            return retry_after(ROTATED_RETRY_DELAY_MS);
                        }
                        ReadState::Unknown if spec.reactive => {
                            return retry_after(ROTATED_RETRY_DELAY_MS);
                        }
                        _ => {}
                    }
                }

                if current_read.state == ReadState::Exhausted {
                    confirmed_exhausted = true;
                    merge_earliest(&mut earliest_reset, current_read.reset_at, now_ms());
                } else if current_read.state == ReadState::Available && !is_explicit_quota {
                    // Fresh quota read confirms capacity remains; treat 429 as transient rate limit.
                    state.inner.lock().unwrap().marks.clear(integration_id, selected_id, &current_scope);
                    return keep();
                }

                // Attribute exhaustion mark to the active credential unless fenced by a concurrent switch.
                {
                    let mut inner = state.inner.lock().unwrap();
                    if epoch == inner.epoch
                        && inner.manual == 0
                        && !inner.marks.switched_since(integration_id, step_started_at)
                    {
                        inner.marks.mark_until(
                            integration_id,
                            selected_id,
                            &current_scope,
                            current_read.reset_at.or(error_reset),
                            limit_name.as_deref(),
                            now_ms(),
                        );
                    }
                }

                // Mid-turn rotation when auto-select is enabled for this integration.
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
                        let read = read_credential_quota(&app.provider_usage, &cred, http, Some(model_id)).await;
                        if read.state == ReadState::Exhausted {
                            merge_earliest(&mut earliest_reset, read.reset_at, now_ms());
                            continue;
                        }
                        let acceptable = match read.state {
                            ReadState::Available => {
                                state.inner.lock().unwrap().marks.clear(integration_id, candidate_id, &candidate_scope);
                                true
                            }
                            ReadState::Unknown if spec.reactive => !state.inner.lock().unwrap().marks.has(
                                integration_id,
                                candidate_id,
                                &candidate_scope,
                                now_ms(),
                            ),
                            _ => false,
                        };
                        if !acceptable {
                            continue;
                        }

                        // Re-verify fences, credentials and session before activation.
                        let fenced = {
                            let inner = state.inner.lock().unwrap();
                            epoch != inner.epoch
                                || inner.manual > 0
                                || policy_revision != service.policy_revision()
                                || !service.is_enabled(app, integration_id)
                        };
                        if fenced {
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
                        return retry_after(ROTATED_RETRY_DELAY_MS);
                    }
                }
            }
        }

        // No eligible account available: fall back to error-provided reset time if quota reads had none.
        let now = now_ms();
        if earliest_reset.is_none() {
            merge_earliest(&mut earliest_reset, error_reset, now);
        }
        if !confirmed_exhausted && earliest_reset.is_none_or(|ts| ts.saturating_sub(now) < MIN_PAUSE_DELAY_MS) {
            return keep();
        }

        if let Some(reset_at) = earliest_reset.filter(|&ts| ts > now) {
            let remaining = reset_at.saturating_sub(now);
            if remaining < MIN_PAUSE_DELAY_MS {
                return retry_after(remaining.saturating_add(SHORT_RETRY_BUFFER_MS));
            }
            if remaining <= MAX_AUTO_RESUME_DELAY_MS {
                let resume_at = reset_at.saturating_add(RESUME_MARGIN_MS);
                let automation_id =
                    schedule_resume_automation(app, endpoint, &state, session_id, directory, model_id, resume_at).await;
                return stop(Some(resume_at), automation_id);
            }
        }

        stop(None, None)
    };

    tokio::time::timeout(service.preflight_timeout, work).await.unwrap_or_else(|_| keep())
}

async fn schedule_resume_automation(
    app: &App,
    endpoint: &Arc<Endpoint>,
    state: &Arc<super::selection::ConnectionState>,
    session_id: &str,
    directory: &str,
    model_id: &str,
    resume_at: u64,
) -> Option<String> {
    let dt = chrono::DateTime::<chrono::Utc>::from_timestamp_millis(i64::try_from(resume_at).ok()?)?;
    let at = dt.to_rfc3339();

    // Clear any prior active/paused quota-resume automation on this session to stay idempotent.
    let mut list_url = endpoint.url.join("/api/experimental/automation").ok()?;
    list_url.query_pairs_mut().append_pair("location[directory]", directory).append_pair("sessionID", session_id);
    if let Ok(Ok(payload)) = tokio::time::timeout(AUTOMATION_HTTP_TIMEOUT, native_get(app, endpoint, list_url)).await
        && let Some(rows) = payload.get("data").and_then(Value::as_array)
    {
        for row in rows.iter().take(64) {
            let Some(id) = row["id"].as_str().filter(|id| safe_automation_id(id)) else { continue };
            let is_managed = row["sessionID"].as_str() == Some(session_id)
                && row["name"].as_str().is_some_and(|n| n.starts_with(QUOTA_RESUME_PREFIX))
                && row["action"]["type"] == "prompt"
                && row["status"] != "done";
            if is_managed {
                let _ = delete_automation(&app.native.client, endpoint, id, directory).await;
            }
        }
    }

    let mut create_url = endpoint.url.join("/api/experimental/automation").ok()?;
    create_url.query_pairs_mut().append_pair("location[directory]", directory);
    let body = json!({
        "sessionID": session_id,
        "directory": directory,
        "name": resume_automation_name(model_id),
        "trigger": {
            "type": "at",
            "at": at,
        },
        "action": {
            "type": "prompt",
            "prompt": QUOTA_RESUME_PROMPT,
            "to": { "session": session_id },
        },
    });
    let response = tokio::time::timeout(
        AUTOMATION_HTTP_TIMEOUT,
        app.native.client.post(create_url).basic_auth("opencode", Some(&endpoint.password)).json(&body).send(),
    )
    .await
    .ok()?
    .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let parsed = crate::opencode::read_json(response, 512 * 1024).await.ok()?;
    let row = parsed.get("data").unwrap_or(&parsed);
    let automation_id = row["id"].as_str().filter(|id| safe_automation_id(id))?.to_owned();
    state.inner.lock().unwrap().marks.set_pending_resume(
        session_id,
        PendingResume {
            automation_id: automation_id.clone(),
            directory: directory.to_owned(),
            created_at: now_ms() as f64,
        },
    );
    Some(automation_id)
}

async fn delete_automation(
    client: &reqwest::Client,
    endpoint: &Endpoint,
    automation_id: &str,
    directory: &str,
) -> bool {
    if !safe_automation_id(automation_id) {
        return false;
    }
    let Ok(mut url) = endpoint.url.join(&format!("/api/experimental/automation/{}", plans::encode(automation_id)))
    else {
        return false;
    };
    url.query_pairs_mut().append_pair("location[directory]", directory);
    tokio::time::timeout(
        AUTOMATION_HTTP_TIMEOUT,
        client.delete(url).basic_auth("opencode", Some(&endpoint.password)).send(),
    )
    .await
    .ok()
    .and_then(Result::ok)
    .is_some_and(|res| res.status().is_success() || res.status() == Status::NOT_FOUND)
}

pub(super) fn spawn_cancel_resume(client: reqwest::Client, endpoint: Arc<Endpoint>, resume: PendingResume) {
    tokio::spawn(async move {
        let _ = delete_automation(&client, &endpoint, &resume.automation_id, &resume.directory).await;
    });
}
