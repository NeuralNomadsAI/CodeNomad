//! Authoritative session target verification, pre-send environment/permission gates,
//! and exactly-once OpenCode prompt delivery for Direct threads
//! (distinct from CodeNomad's composer prompt queue). `send_guarded` also carries the turns of the Missions engine and the requests of a Direct call.
use std::{collections::BTreeMap, sync::Arc, time::Duration};

use axum::http::{Method, StatusCode as Status, header};
use serde_json::{Value, json};

use super::model::{DirectMessage, DirectThread, ReplyFile, format_session_prompt};
use crate::{
    App, Error, Shared,
    auth::Principal,
    opencode::{proof_read::ProofReadBudget, session_environment},
    opencode_wire,
};

const SESSION_TIMEOUT: Duration = Duration::from_secs(4);
const RECONCILE_TIMEOUT: Duration = Duration::from_secs(5);
const PRE_SEND_TIMEOUT: Duration = Duration::from_secs(5);
const PROMPT_TIMEOUT: Duration = Duration::from_secs(15);
const BACKGROUND_TIMEOUT: Duration = Duration::from_secs(2);
/// The native message returns its attached files inline; the client's prompt recovery reads it under the same bound.
const MAX_MESSAGE_BYTES: usize = 2 * crate::opencode::prompt::BODY_LIMIT;
const MAX_ERROR_BYTES: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeliveryOutcome {
    pub reconciled: bool,
}

fn same_session_target(initial: &Value, current: &Value) -> bool {
    ["id", "location", "projectID", "parentID", "fork"].iter().all(|key| current[*key] == initial[*key])
        && current["time"]["created"] == initial["time"]["created"]
}

struct VerifiedDeliveryTarget {
    workspace: Option<crate::Workspace>,
    owned: crate::worktrees::ownership::Owned,
    raw_dir: String,
    physical: std::path::PathBuf,
    file_id: String,
    checkout_file_id: String,
    git_common: Option<(std::path::PathBuf, String)>,
    proof: Option<crate::worktrees::ownership::DirectoryProof>,
    record: Value,
}

impl VerifiedDeliveryTarget {
    fn matches(&self, other: &Self, checkout_key: &str) -> bool {
        let checkout_matches = if self.git_common.is_some() || other.git_common.is_some() {
            self.owned.checkout == other.owned.checkout
                && self.checkout_file_id == other.checkout_file_id
                && crate::worktrees::fence::identity(&self.owned.checkout) == checkout_key
        } else {
            let physical_key = crate::worktrees::fence::identity(&self.physical);
            crate::worktrees::fence::contains(checkout_key, &physical_key)
                || crate::worktrees::fence::identity(&self.owned.checkout) == checkout_key
        };
        let proof_matches = match (&self.workspace, &other.workspace, &self.proof, &other.proof) {
            (Some(a), Some(b), Some(pa), Some(pb)) if a.id == b.id => pb.same_checkout(pa),
            _ => true,
        };
        self.owned.directory == other.owned.directory
            && checkout_matches
            && self.raw_dir == other.raw_dir
            && self.physical == other.physical
            && self.file_id == other.file_id
            && self.git_common == other.git_common
            && proof_matches
            && same_session_target(&other.record, &self.record)
    }
}

async fn verify_delivery_target_at(
    app: &App,
    endpoint: &Arc<opencode_wire::Endpoint>,
    session_id: &str,
) -> Result<VerifiedDeliveryTarget, String> {
    let (mut workspace, owned, record) = verify_owned_session_at(app, endpoint, session_id)
        .await
        .map_err(|(_, axum::Json(body))| body["error"].as_str().unwrap_or("target session is not owned").to_owned())?;
    let raw_dir = record["location"]["directory"]
        .as_str()
        .ok_or_else(|| "target session location is not owned".to_owned())?
        .to_owned();
    let scope = app.scope.clone();
    let anchor = workspace.as_ref().map(|w| w.path.clone());
    let raw_for_fs = raw_dir.clone();
    let checkout_for_fs = owned.checkout.clone();
    let (physical, file_id, checkout_file_id, git_common) = tokio::task::spawn_blocking(move || {
        let physical = match anchor.as_deref() {
            Some(anchor) => crate::fs_util::paths::canonical_for(&scope, anchor, &raw_for_fs)
                .or_else(|| crate::worktrees::ownership::canonical_standalone(&scope, &raw_for_fs)),
            None => crate::worktrees::ownership::canonical_standalone(&scope, &raw_for_fs),
        }?;
        let file_id = crate::fs_util::host_identity(&physical).ok()?;
        let checkout_canonical = crate::fs_util::paths::canonicalize(&checkout_for_fs).ok()?;
        if checkout_canonical != checkout_for_fs || !physical.starts_with(&checkout_for_fs) {
            return None;
        }
        let checkout_file_id = crate::fs_util::host_identity(&checkout_for_fs).ok()?;
        let git_common = crate::worktrees::ownership::capture_standalone_git_common(&physical)
            .filter(|(root, _, _)| *root == checkout_for_fs)
            .map(|(_, common, common_id)| (common, common_id));
        Some((physical, file_id, checkout_file_id, git_common))
    })
    .await
    .map_err(|_| "target session directory verification failed".to_owned())?
    .ok_or_else(|| "target session directory no longer exists".to_owned())?;
    if physical.to_string_lossy() != owned.directory {
        return Err("target session directory does not match owned path".to_owned());
    }
    let mut proof = None;
    if let Some(ws) = workspace.clone() {
        if app.workspace_current(&ws) {
            match crate::worktrees::exact_root_supported(app, &ws).await {
                Ok(true) => {}
                Ok(false) if app.workspace_current(&ws) => {
                    return Err("target workspace root is unsupported".to_owned());
                }
                Err(_) if app.workspace_current(&ws) => {
                    return Err("target workspace root is unavailable".to_owned());
                }
                _ => {
                    workspace = None;
                }
            }
        } else {
            workspace = None;
        }
    }
    if let Some(ws) = workspace.clone() {
        if app.workspace_current(&ws) {
            match crate::worktrees::ownership::capture_directory_with_refresh(app, &ws, &physical, false).await {
                Ok(Some(captured)) => proof = Some(captured),
                Ok(None) if app.workspace_current(&ws) => {
                    return Err("target session checkout is not owned".to_owned());
                }
                Err(_) if app.workspace_current(&ws) => {
                    return Err("target session checkout verification failed".to_owned());
                }
                _ => {
                    workspace = None;
                }
            }
        } else {
            workspace = None;
        }
    }
    Ok(VerifiedDeliveryTarget {
        workspace,
        owned,
        raw_dir,
        physical,
        file_id,
        checkout_file_id,
        git_common,
        proof,
        record,
    })
}

fn ensure_delivery_live(
    app: &App,
    endpoint: &Arc<opencode_wire::Endpoint>,
    principal: &Principal,
    target: &VerifiedDeliveryTarget,
    checkout_key: &str,
) -> Result<(), String> {
    if principal.live().is_err() {
        return Err("caller session is no longer authorized".to_owned());
    }
    if !app.native.current(endpoint) {
        return Err("OpenCode endpoint changed before delivery".to_owned());
    }
    if crate::worktrees::fence::is_deleting_root(checkout_key) {
        return Err("Worktree deletion is in progress".to_owned());
    }
    if let (Some(ws), Some(proof)) = (&target.workspace, &target.proof)
        && app.workspace_current(ws)
    {
        let Some(current_physical) = crate::fs_util::paths::canonical_for(&app.scope, &ws.path, &target.raw_dir) else {
            return Err("target session directory no longer exists".to_owned());
        };
        let current_id = crate::fs_util::host_identity(&current_physical)
            .map_err(|_| "target session directory identity changed".to_owned())?;
        if current_physical != target.physical || current_id != target.file_id {
            return Err("target session directory changed before delivery".to_owned());
        }
        if !proof.current(app) || !proof.live(&target.physical) {
            return Err("target session checkout changed before delivery".to_owned());
        }
        return Ok(());
    }
    if !crate::worktrees::ownership::standalone_checkout_live(
        &app.scope,
        &target.raw_dir,
        &target.physical,
        &target.file_id,
        &target.owned.checkout,
        &target.checkout_file_id,
        target.git_common.as_ref(),
    ) {
        return Err("target session directory or checkout changed before delivery".to_owned());
    }
    Ok(())
}

/// Verifies that `session_id` is a live, non-carrier OpenCode session within the server's
/// authorized scope on `endpoint`, returning its open workspace if one owns it, canonical directory
/// + checkout root, and session record.
pub async fn verify_owned_session_at(
    app: &App,
    endpoint: &Arc<opencode_wire::Endpoint>,
    session_id: &str,
) -> Result<(Option<crate::Workspace>, crate::worktrees::ownership::Owned, Value), Error> {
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
    let (workspace, owned) = crate::worktrees::ownership::resolve_session_target(app, directory)
        .await
        .ok_or_else(|| crate::error(Status::FORBIDDEN, "Session location is not owned"))?;
    Ok((workspace, owned, record))
}

/// Verifies that `session_id` is a live, non-carrier OpenCode session within the server's
/// authorized scope on the current endpoint and returns its canonical directory.
pub async fn verify_owned_session(app: &App, session_id: &str) -> Result<String, Error> {
    let endpoint = match app.native.endpoint() {
        Some(endpoint) => endpoint,
        None => {
            let deadline = tokio::time::Instant::now() + SESSION_TIMEOUT;
            app.native
                .acquire(deadline)
                .await
                .map_err(|_| crate::error(Status::SERVICE_UNAVAILABLE, "Target session is unavailable"))?
        }
    };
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
#[allow(clippy::too_many_arguments)]
pub async fn deliver_reply(
    app: &Shared,
    principal: &Principal,
    thread: &DirectThread,
    reply: &DirectMessage,
    files: Vec<ReplyFile>,
    choice_label: Option<&str>,
    spoken: bool,
    needs_reconcile: bool,
) -> Result<DeliveryOutcome, String> {
    let opencode_message_id = reply
        .delivery
        .as_ref()
        .map(|d| d.opencode_message_id.as_str())
        .filter(|id| opencode_wire::valid_id(id))
        .ok_or_else(|| "missing or invalid delivery metadata".to_owned())?;

    let endpoint = match app.native.endpoint() {
        Some(endpoint) => endpoint,
        None => {
            let deadline = tokio::time::Instant::now() + crate::opencode::daemon::TIMEOUT;
            app.native.acquire(deadline).await.map_err(|_| "OpenCode service is unavailable".to_owned())?
        }
    };
    let (_, _, record) = verify_owned_session_at(app, &endpoint, &thread.target.session_id)
        .await
        .map_err(|(_, axum::Json(body))| body["error"].as_str().unwrap_or("target session is not owned").to_owned())?;

    if needs_reconcile && session_has_message(app, &endpoint, &thread.target.session_id, opencode_message_id).await? {
        return Ok(DeliveryOutcome { reconciled: true });
    }
    // Before `send_guarded`: the wait must not hold the cleanup and worktree fences.
    if let Some(dir) = record["location"]["directory"].as_str() {
        let until = tokio::time::Instant::now() + crate::tool_link::WAIT;
        crate::tool_link::before_send(app, dir, until).await;
    }

    let mut payload = json!({
        "id": opencode_message_id,
        "text": format_session_prompt(thread, reply, choice_label, spoken),
        "delivery": "steer",
    });
    if !files.is_empty() {
        // Under the stored names; the contents move into the payload without a copy.
        payload["files"] = files
            .into_iter()
            .zip(&reply.files)
            .map(|(file, kept)| {
                let mut native = json!({ "name": kept.name });
                native["uri"] = file.uri.into();
                native
            })
            .collect();
    }
    send_guarded_inner(
        app,
        &endpoint,
        principal,
        &thread.target.session_id,
        Method::POST,
        "prompt",
        &payload,
        true,
        || {
            app.direct.record_delivery_attempt(&thread.id, &reply.id).map(drop).map_err(|err| {
                eprintln!("direct delivery attempt persistence failed: {err:?}");
                "failed to persist delivery attempt".to_owned()
            })
        },
    )
    .await?;
    Ok(DeliveryOutcome { reconciled: false })
}

/// Sends `payload` (nothing when null) to `/api/session/{id}/{route}` under the pre-send gates: ownership, cleanup and worktree
/// fences, session environment, permission refresh. `before_send` runs once they all passed, right before the request.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn send_guarded(
    app: &App,
    endpoint: &Arc<opencode_wire::Endpoint>,
    principal: &Principal,
    session_id: &str,
    method: Method,
    route: &str,
    payload: &Value,
    before_send: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    send_guarded_inner(app, endpoint, principal, session_id, method, route, payload, false, before_send).await
}

#[allow(clippy::too_many_arguments)]
async fn send_guarded_inner(
    app: &App,
    endpoint: &Arc<opencode_wire::Endpoint>,
    principal: &Principal,
    session_id: &str,
    method: Method,
    route: &str,
    payload: &Value,
    background_after: bool,
    before_send: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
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
    if !app.native.current(endpoint) {
        return Err("OpenCode endpoint changed before delivery".to_owned());
    }
    let _cleanup_guard =
        app.session_cleanup.enter_mutation(session_id).ok_or_else(|| "session cleanup is in progress".to_owned())?;
    let initial = verify_delivery_target_at(app, endpoint, session_id).await?;
    let checkout_key = crate::worktrees::fence::identity(&initial.owned.checkout);
    let session_key = crate::worktrees::fence::session(session_id);
    if crate::worktrees::fence::is_deleting_root(&checkout_key) {
        return Err("Worktree deletion is in progress".to_owned());
    }
    let _mutation_fence =
        crate::worktrees::fence::admit(&[checkout_key.clone(), session_key]).map_err(|(_, axum::Json(body))| {
            body["error"].as_str().unwrap_or("worktree deletion or session move is in progress").to_owned()
        })?;

    // Re-verify caller, endpoint, workspace, checkout proof, directory identity, and target
    // identity UNDER the fence (closing any TOCTOU window between initial ownership lookup
    // and fence admission) with synchronous checks immediately after the async lookup.
    let verified = verify_delivery_target_at(app, endpoint, session_id).await?;
    if !verified.matches(&initial, &checkout_key) {
        return Err("target session location changed before delivery".to_owned());
    }
    ensure_delivery_live(app, endpoint, principal, &verified, &checkout_key)?;
    let canonical_dir = verified.owned.directory.clone();

    put_session_environment(app, endpoint, session_id, &env_snapshot.variables).await?;
    // A turn starts: the conversation gets its memory entry first, as before a proxied send.
    if matches!(route, "prompt" | "synthetic") {
        crate::session_instructions::sync(app, endpoint, session_id, env_snapshot.memory_enabled, || async {
            ensure_delivery_live(app, endpoint, principal, &verified, &checkout_key).is_ok()
        })
        .await;
    }

    let mut permission_refreshed = false;
    if crate::sessions::permission_mode::needs_refresh(&verified.record) {
        let budget = ProofReadBudget::single(PRE_SEND_TIMEOUT);
        crate::sessions::permission_mode::refresh_before_send_with_budget(
            app,
            endpoint,
            &verified.record,
            &budget,
            || ensure_delivery_live(app, endpoint, principal, &verified, &checkout_key).is_ok(),
        )
        .await
        .map_err(|(_, axum::Json(body))| {
            body["error"].as_str().unwrap_or("failed to refresh session permissions").to_owned()
        })?;
        permission_refreshed = true;
    }

    // Final fail-closed re-verification right before persisting the attempt and posting the prompt,
    // followed synchronously by liveness checks so no revocation, endpoint switch, or deletion root
    // reservation can land during the async lookup.
    let final_target = verify_delivery_target_at(app, endpoint, session_id).await?;
    if !final_target.matches(&verified, &checkout_key) {
        return Err("target session location changed before delivery".to_owned());
    }
    if (!permission_refreshed && crate::sessions::permission_mode::needs_refresh(&final_target.record))
        || (permission_refreshed
            && !final_target.record["permissions"].is_null()
            && !final_target.record["permissions"].is_array())
    {
        return Err("target session permissions changed before delivery".to_owned());
    }
    ensure_delivery_live(app, endpoint, principal, &final_target, &checkout_key)?;

    before_send()?;

    let encoded_dir =
        percent_encoding::utf8_percent_encode(&canonical_dir, percent_encoding::NON_ALPHANUMERIC).to_string();
    let mut request = app
        .native
        .request_at(endpoint, method, &format!("/api/session/{session_id}/{route}"))
        .header("x-opencode-directory", &encoded_dir)
        .timeout(PROMPT_TIMEOUT);
    if !payload.is_null() {
        request = request.header(header::CONTENT_TYPE, "application/json").json(payload);
    }
    let response = request.send().await.map_err(|_| "failed to deliver message to target session".to_owned())?;

    if !response.status().is_success() {
        return Err(format!("target session rejected message with HTTP {}", response.status().as_u16()));
    }
    if background_after && ensure_delivery_live(app, endpoint, principal, &final_target, &checkout_key).is_ok() {
        let _ = app
            .native
            .request_at(endpoint, Method::POST, &format!("/api/session/{session_id}/background"))
            .header("x-opencode-directory", &encoded_dir)
            .timeout(BACKGROUND_TIMEOUT)
            .send()
            .await;
    }
    Ok(())
}
