//! Authoritative session target verification, pre-send environment/permission gates,
//! and exactly-once OpenCode prompt delivery for Direct threads
//! (distinct from CodeNomad's composer prompt queue).
use std::{collections::BTreeMap, sync::Arc, time::Duration};

use axum::http::{Method, StatusCode as Status, header};
use serde_json::{Value, json};

use super::model::{DirectMessage, DirectThread, format_session_prompt};
use crate::{
    App, Error,
    auth::Principal,
    opencode::{proof_read::ProofReadBudget, session_environment},
    opencode_wire,
};

const SESSION_TIMEOUT: Duration = Duration::from_secs(4);
const RECONCILE_TIMEOUT: Duration = Duration::from_secs(5);
const PRE_SEND_TIMEOUT: Duration = Duration::from_secs(5);
const PROMPT_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_MESSAGE_BYTES: usize = 1024 * 1024;
const MAX_ERROR_BYTES: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeliveryOutcome {
    pub reconciled: bool,
}

fn same_session_target(initial: &Value, current: &Value) -> bool {
    ["id", "location", "projectID", "parentID", "fork"].iter().all(|key| current[*key] == initial[*key])
        && current["time"]["created"] == initial["time"]["created"]
}

/// Verifies that `session_id` is a live, non-carrier OpenCode session owned by an open
/// CodeNomad workspace on `endpoint`, returning its owning workspace, canonical directory
/// + checkout root, and session record.
pub async fn verify_owned_session_at(
    app: &App,
    endpoint: &Arc<opencode_wire::Endpoint>,
    session_id: &str,
) -> Result<(crate::Workspace, crate::worktrees::ownership::Owned, Value), Error> {
    if !opencode_wire::valid_id(session_id) || session_id.len() > 200 {
        return Err(crate::error(Status::BAD_REQUEST, "Invalid session ID"));
    }
    let record = crate::opencode::session_record_with_timeout_at(app, endpoint, session_id, SESSION_TIMEOUT)
        .await
        .map_err(|err| {
            if err.0 == Status::NOT_FOUND {
                crate::error(Status::NOT_FOUND, "Target session not found")
            } else {
                crate::error(Status::SERVICE_UNAVAILABLE, "Target session is unavailable")
            }
        })?;
    if record["id"].as_str() != Some(session_id) {
        return Err(crate::error(Status::SERVICE_UNAVAILABLE, "Target session is unavailable"));
    }
    if opencode_wire::is_carrier_session(session_id, &record) {
        return Err(opencode_wire::carrier_denied());
    }
    let location = record
        .get("location")
        .filter(|l| l.is_object() && l.get("workspaceID").is_none())
        .ok_or_else(|| crate::error(Status::FORBIDDEN, "Session location is not owned"))?;
    let directory = location["directory"]
        .as_str()
        .ok_or_else(|| crate::error(Status::FORBIDDEN, "Session location is not owned"))?;
    let (workspace, owned) = crate::worktrees::ownership::resolve_session_ownership(app, directory)
        .await
        .ok_or_else(|| crate::error(Status::FORBIDDEN, "Session location is not owned"))?;
    Ok((workspace, owned, record))
}

/// Verifies that `session_id` is a live, non-carrier OpenCode session owned by an open
/// CodeNomad workspace on the current endpoint and returns its canonical directory.
pub async fn verify_owned_session(app: &App, session_id: &str) -> Result<String, Error> {
    let endpoint = app
        .native
        .endpoint()
        .ok_or_else(|| crate::error(Status::SERVICE_UNAVAILABLE, "Target session is unavailable"))?;
    let (_, owned, _) = verify_owned_session_at(app, &endpoint, session_id).await?;
    Ok(owned.directory)
}

/// Fail-closed check whether OpenCode already recorded `opencode_message_id` in `session_id`.
/// Returns `Ok(true)` only when confirmed present (matching user message ID),
/// `Ok(false)` only on OpenCode's structured `MessageNotFoundError` for `(session_id, opencode_message_id)`,
/// and `Err` on any ambiguous/unmarked 404 or transport/schema failure.
async fn session_has_message(
    app: &App,
    endpoint: &opencode_wire::Endpoint,
    session_id: &str,
    opencode_message_id: &str,
) -> Result<bool, String> {
    if !opencode_wire::valid_id(session_id) || !opencode_wire::valid_id(opencode_message_id) {
        return Err("invalid session or message identifier".to_owned());
    }
    let response = app
        .native
        .request_at(endpoint, Method::GET, &format!("/api/session/{session_id}/message/{opencode_message_id}"))
        .timeout(RECONCILE_TIMEOUT)
        .send()
        .await
        .map_err(|_| "failed to inspect target session message".to_owned())?;
    if response.status() == Status::NOT_FOUND {
        let body = opencode_wire::read_json(response, MAX_ERROR_BYTES)
            .await
            .map_err(|_| "unverified 404 while reconciling target session message".to_owned())?;
        if body["_tag"] == "MessageNotFoundError"
            && body["sessionID"] == session_id
            && body["messageID"] == opencode_message_id
        {
            return Ok(false);
        }
        return Err("unverified 404 while reconciling target session message".to_owned());
    }
    if response.status() != Status::OK {
        return Err(format!("target session message check returned HTTP {}", response.status().as_u16()));
    }
    let body = opencode_wire::read_json(response, MAX_MESSAGE_BYTES)
        .await
        .map_err(|_| "target session message check returned unreadable JSON".to_owned())?;
    let row = body.get("data").or_else(|| body.get("info")).unwrap_or(&body);
    let id_ok = row.get("id").and_then(Value::as_str) == Some(opencode_message_id);
    let type_ok = row.get("type").and_then(Value::as_str) == Some("user");
    let session_ok = row.get("sessionID").is_none_or(|v| v.as_str() == Some(session_id));
    if id_ok && type_ok && session_ok {
        Ok(true)
    } else {
        Err("target session message lookup returned unexpected payload".to_owned())
    }
}

async fn put_session_environment(
    app: &App,
    endpoint: &opencode_wire::Endpoint,
    session_id: &str,
    variables: &BTreeMap<String, String>,
) -> Result<(), String> {
    #[derive(serde::Serialize)]
    struct EnvironmentPayload<'a> {
        variables: &'a BTreeMap<String, String>,
    }
    let response = app
        .native
        .request_at(endpoint, Method::PUT, &format!("/api/session/{session_id}/environment"))
        .header(header::CONTENT_TYPE, "application/json")
        .json(&EnvironmentPayload { variables })
        .timeout(PRE_SEND_TIMEOUT)
        .send()
        .await
        .map_err(|_| "failed to synchronize session environment before delivery".to_owned())?;
    if !response.status().is_success() {
        return Err(format!("session environment sync returned HTTP {}", response.status().as_u16()));
    }
    Ok(())
}

/// Delivers a persisted Direct reply to its thread's canonical OpenCode session at most once.
/// Pins one daemon `Endpoint` across ownership check, fail-closed reconciliation, pre-send
/// environment/permission gates, and `POST /api/session/{id}/prompt`.
pub async fn deliver_reply(
    app: &App,
    principal: &Principal,
    thread: &DirectThread,
    reply: &DirectMessage,
    choice_label: Option<&str>,
    needs_reconcile: bool,
) -> Result<DeliveryOutcome, String> {
    let opencode_message_id = reply
        .delivery
        .as_ref()
        .map(|d| d.opencode_message_id.as_str())
        .filter(|id| opencode_wire::valid_id(id))
        .ok_or_else(|| "missing or invalid delivery metadata".to_owned())?;

    let endpoint = app.native.endpoint().ok_or_else(|| "OpenCode service is unavailable".to_owned())?;
    verify_owned_session_at(app, &endpoint, &thread.target.session_id)
        .await
        .map_err(|(_, axum::Json(body))| body["error"].as_str().unwrap_or("target session is not owned").to_owned())?;

    if needs_reconcile && session_has_message(app, &endpoint, &thread.target.session_id, opencode_message_id).await? {
        return Ok(DeliveryOutcome { reconciled: true });
    }

    let env_snapshot = session_environment::start_snapshot(app.settings.location.config.clone())
        .finish()
        .await
        .map_err(|_| "profile environment snapshot is unavailable".to_owned())?;

    // Acquire the same mutation guards as the OpenCode proxy (`session_cleanup` and
    // `worktrees::fence`) before any pre-send mutation and hold them through `POST /prompt`
    // so concurrent blank-session cleanup, worktree deletion, or session moves cannot race
    // with delivery.
    if principal.live().is_err() {
        return Err("caller session is no longer authorized".to_owned());
    }
    if !app.native.current(&endpoint) {
        return Err("OpenCode endpoint changed before delivery".to_owned());
    }
    let _cleanup_guard = app
        .session_cleanup
        .enter_mutation(&thread.target.session_id)
        .ok_or_else(|| "session cleanup is in progress".to_owned())?;
    let (owning_ws, owning_dir, initial_record) = verify_owned_session_at(app, &endpoint, &thread.target.session_id)
        .await
        .map_err(|(_, axum::Json(body))| body["error"].as_str().unwrap_or("target session is not owned").to_owned())?;
    let checkout_key = crate::worktrees::fence::identity(&owning_dir.checkout);
    let session_key = crate::worktrees::fence::session(&thread.target.session_id);
    if crate::worktrees::fence::is_deleting_root(&checkout_key) {
        return Err("Worktree deletion is in progress".to_owned());
    }
    let _mutation_fence =
        crate::worktrees::fence::admit(&[checkout_key.clone(), session_key]).map_err(|(_, axum::Json(body))| {
            body["error"].as_str().unwrap_or("worktree deletion or session move is in progress").to_owned()
        })?;

    // Re-verify caller, endpoint, workspace, checkout, and target identity UNDER the fence
    // (closing any TOCTOU window between initial ownership lookup and fence admission) before
    // mutating the session environment or refreshing Supervised permissions.
    if principal.live().is_err() {
        return Err("caller session is no longer authorized".to_owned());
    }
    if !app.native.current(&endpoint) {
        return Err("OpenCode endpoint changed before delivery".to_owned());
    }
    if !app.workspace_current(&owning_ws) {
        return Err("target workspace closed before delivery".to_owned());
    }
    if crate::worktrees::fence::is_deleting_root(&checkout_key) {
        return Err("Worktree deletion is in progress".to_owned());
    }
    let (verified_ws, verified_dir, record) = verify_owned_session_at(app, &endpoint, &thread.target.session_id)
        .await
        .map_err(|(_, axum::Json(body))| body["error"].as_str().unwrap_or("target session is not owned").to_owned())?;
    if verified_ws.id != owning_ws.id
        || verified_ws.path != owning_ws.path
        || verified_dir.directory != owning_dir.directory
        || crate::worktrees::fence::identity(&verified_dir.checkout) != checkout_key
        || !same_session_target(&initial_record, &record)
    {
        return Err("target session location changed before delivery".to_owned());
    }
    let canonical_dir = verified_dir.directory;

    put_session_environment(app, &endpoint, &thread.target.session_id, &env_snapshot.variables).await?;

    let mut permission_refreshed = false;
    if crate::sessions::permission_mode::needs_refresh(&record) {
        let budget = ProofReadBudget::single(PRE_SEND_TIMEOUT);
        crate::sessions::permission_mode::refresh_before_send_with_budget(app, &endpoint, &record, &budget, || {
            principal.live().is_ok()
                && app.native.current(&endpoint)
                && app.workspace_current(&verified_ws)
                && !crate::worktrees::fence::is_deleting_root(&checkout_key)
        })
        .await
        .map_err(|(_, axum::Json(body))| {
            body["error"].as_str().unwrap_or("failed to refresh session permissions").to_owned()
        })?;
        permission_refreshed = true;
    }

    // Final fail-closed re-verification right before persisting the attempt and posting the prompt.
    if principal.live().is_err() {
        return Err("caller session is no longer authorized".to_owned());
    }
    if !app.native.current(&endpoint) {
        return Err("OpenCode endpoint changed before delivery".to_owned());
    }
    if !app.workspace_current(&verified_ws) {
        return Err("target workspace closed before delivery".to_owned());
    }
    if crate::worktrees::fence::is_deleting_root(&checkout_key) {
        return Err("Worktree deletion is in progress".to_owned());
    }
    let (final_ws, final_dir, final_record) = verify_owned_session_at(app, &endpoint, &thread.target.session_id)
        .await
        .map_err(|(_, axum::Json(body))| body["error"].as_str().unwrap_or("target session is not owned").to_owned())?;
    if final_ws.id != verified_ws.id
        || final_ws.path != verified_ws.path
        || final_dir.directory != canonical_dir
        || crate::worktrees::fence::identity(&final_dir.checkout) != checkout_key
        || !same_session_target(&record, &final_record)
    {
        return Err("target session location changed before delivery".to_owned());
    }
    if (!permission_refreshed && crate::sessions::permission_mode::needs_refresh(&final_record))
        || (permission_refreshed && !final_record["permissions"].is_null() && !final_record["permissions"].is_array())
    {
        return Err("target session permissions changed before delivery".to_owned());
    }

    if let Err(err) = app.direct.record_delivery_attempt(&thread.id, &reply.id) {
        eprintln!("direct delivery attempt persistence failed: {err:?}");
        return Err("failed to persist delivery attempt".to_owned());
    }

    let encoded_dir =
        percent_encoding::utf8_percent_encode(&canonical_dir, percent_encoding::NON_ALPHANUMERIC).to_string();
    let payload = json!({
        "id": opencode_message_id,
        "text": format_session_prompt(thread, reply, choice_label),
        "delivery": "steer",
    });

    let response = app
        .native
        .request_at(&endpoint, Method::POST, &format!("/api/session/{}/prompt", thread.target.session_id))
        .header("x-opencode-directory", encoded_dir)
        .header(header::CONTENT_TYPE, "application/json")
        .json(&payload)
        .timeout(PROMPT_TIMEOUT)
        .send()
        .await
        .map_err(|_| "failed to deliver reply to target session".to_owned())?;

    if !response.status().is_success() {
        return Err(format!("target session rejected reply with HTTP {}", response.status().as_u16()));
    }
    Ok(DeliveryOutcome { reconciled: false })
}
