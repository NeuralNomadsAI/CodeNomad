//! Refused turns that no plugin hook handled: the account is changed during OpenCode's pause, or
//! once the turn has failed, and then a root conversation is started again.
use std::sync::{Arc, atomic::Ordering};

use axum::http::Method;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::{
    Endpoint,
    quota_recovery::{Ask, decide_retry, is_quota_refusal},
    selection::{ConnectionState, PendingGuard, native_session, native_session_list, on_rate_refusal},
};
use crate::{Shared, auth::Principal, worktrees::ownership::resolve_session_directory};

/// A root and its subagents can be refused together, and the root's turn is the one to restart.
const MAX_RECOVERIES: usize = 32;
/// Marks the message that restarts a turn.
const RESTART_SOURCE: &str = "codenomad.quota-restart";
const RESTART_TEXT: &str =
    "The previous turn stopped on the account's quota. Another account is now active: continue where you stopped.";

#[derive(Clone, Copy)]
enum Refusal {
    /// OpenCode tries again after a pause.
    Retrying { quota: bool },
    /// The turn ended on it.
    Failed,
}

/// Takes `session.retry.scheduled` and `session.execution.failed` off the event stream.
pub(super) fn observe(app: &Shared, endpoint: &Arc<Endpoint>, state: &Arc<ConnectionState>, event: &Value) {
    let data = &event["data"];
    let Some(session_id) = data["sessionID"].as_str().map(str::to_owned) else { return };
    let quota = is_quota_refusal(&data["error"]);
    let refusal = if event["type"] == "session.execution.failed" {
        if !quota {
            return;
        }
        Refusal::Failed
    } else {
        // The hook was asked about this pause: it has already done what could be done.
        if state.inner.lock().unwrap().hooked.remove(&session_id) {
            return;
        }
        if !quota && data["error"]["type"] != "provider.rate-limit" {
            return;
        }
        Refusal::Retrying { quota }
    };
    let accounts = &app.provider_usage.accounts;
    if !accounts.any_enabled(app)
        || event["location"].get("workspaceID").is_some()
        || state
            .recoveries
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| (n < MAX_RECOVERIES).then_some(n + 1))
            .is_err()
    {
        return;
    }
    let (app, endpoint, state) = (Arc::clone(app), Arc::clone(endpoint), Arc::clone(state));
    let error = data["error"].clone();
    tokio::spawn(async move {
        let _pending = PendingGuard(&state.recoveries);
        match refusal {
            Refusal::Retrying { quota: false } => on_rate_refusal(&app, &endpoint, &session_id).await,
            Refusal::Retrying { quota: true } => {
                change_account(&app, &endpoint, &session_id, &error).await;
            }
            Refusal::Failed => {
                if change_account(&app, &endpoint, &session_id, &error).await {
                    restart(&app, &endpoint, &session_id).await;
                }
            }
        }
    });
}

/// True when another account now serves the conversation that was refused.
async fn change_account(app: &Shared, endpoint: &Arc<Endpoint>, session_id: &str, error: &Value) -> bool {
    let Ok(session) = native_session(app, endpoint, session_id).await else { return false };
    let Some(directory) = session["location"]["directory"].as_str() else { return false };
    if resolve_session_directory(app, directory).await.is_none() {
        return false;
    }
    let body = json!({ "error": error });
    let http = app.provider_usage.http();
    decide_retry(app, endpoint, session_id, &session, &body, http, Ask::Server).await["decision"] == "retry"
}

/// Sends the one message that resumes a failed root turn, unless anything else already moved the
/// conversation. Its ID comes from the failed step, so OpenCode accepts it once.
async fn restart(app: &Shared, endpoint: &Arc<Endpoint>, session_id: &str) {
    let work = async {
        let session = native_session(app, endpoint, session_id).await.ok()?;
        let driven = crate::missions::engine::drives(app, session_id).await;
        // The inbox first: what leaves it between the two reads shows in the messages.
        let inbox = native_session_list(app, endpoint, session_id, "inbox").await.ok()?;
        let messages = native_session_list(app, endpoint, session_id, "message?order=desc&limit=20").await.ok()?;
        restart_point(&session, driven, &inbox, &messages).map(str::to_owned)
    };
    let timeout = app.provider_usage.accounts.preflight_timeout;
    let Ok(Some(failed)) = tokio::time::timeout(timeout, work).await else { return };
    let payload = json!({
        "id": format!("{failed}_quota"),
        "text": RESTART_TEXT,
        "metadata": { "source": RESTART_SOURCE },
    });
    let principal = Principal(CancellationToken::new());
    let sent = crate::direct::delivery::send_guarded(
        app,
        endpoint,
        &principal,
        session_id,
        Method::POST,
        "synthetic",
        &payload,
        || Ok(()),
    )
    .await;
    if let Err(message) = sent {
        crate::host::log_file::warn("accounts", &format!("A turn stopped on quota was not restarted: {message}"));
    }
}

/// The failed step to restart from. None for a subagent (its parent receives the failure), for a Mission
/// conversation, when the refusal is not the last thing that happened, or when the previous restart got
/// nowhere. `driven` is this server's own answer about Missions; without one, the mark the plugin leaves
/// on the conversations it creates decides.
fn restart_point<'a>(
    session: &Value,
    driven: Option<bool>,
    inbox: &[Value],
    newest_first: &'a [Value],
) -> Option<&'a str> {
    if !session["parentID"].is_null()
        || !session["revert"].is_null()
        || !inbox.is_empty()
        || driven.unwrap_or_else(|| !session["metadata"]["codenomad.mission"].is_null())
    {
        return None;
    }
    let mut messages =
        newest_first.iter().filter(|message| !matches!(message["type"].as_str(), Some("idle" | "system")));
    let failed = messages.next().filter(|m| m["type"] == "assistant" && is_quota_refusal(&m["error"]))?;
    for message in messages {
        match message["type"].as_str() {
            Some("assistant") if message["error"].is_null() => break,
            Some("user") => break,
            Some("synthetic") if message["metadata"]["source"] == RESTART_SOURCE => return None,
            _ => {}
        }
    }
    failed["id"].as_str()
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::{RESTART_SOURCE, restart_point};

    fn refused(id: &str) -> Value {
        json!({"id": id, "type": "assistant", "error": {"type": "provider.quota"}})
    }

    #[test]
    fn only_a_root_conversation_left_on_its_refusal_is_restarted_and_only_once() {
        let root = json!({"id": "ses_1"});
        let prompt = json!({"id": "msg_1", "type": "user"});
        let idle = json!({"id": "msg_3", "type": "idle", "outcome": "failed"});
        let restart = json!({"id": "msg_4", "type": "synthetic", "metadata": {"source": RESTART_SOURCE}});
        let stopped = [idle.clone(), refused("msg_2"), prompt.clone()];
        assert_eq!(restart_point(&root, None, &[], &stopped), Some("msg_2"));
        // A Mission conversation: known by this server's record, else by the plugin's mark.
        let marked = json!({"id": "ses_1", "metadata": {"codenomad.mission": {"missionID": "msn_1"}}});
        assert_eq!(restart_point(&marked, None, &[], &stopped), None);
        assert_eq!(restart_point(&root, Some(true), &[], &stopped), None);

        let subagent = json!({"id": "ses_2", "parentID": "ses_1"});
        assert_eq!(restart_point(&subagent, None, &[], &stopped), None);
        // Something was sent meanwhile, still waiting or already in the conversation.
        assert_eq!(restart_point(&root, None, std::slice::from_ref(&prompt), &stopped), None);
        assert_eq!(restart_point(&root, None, &[], &[prompt.clone(), refused("msg_2")]), None);
        // The restart was refused in its turn: nothing more.
        let again = [refused("msg_5"), restart.clone(), idle.clone(), refused("msg_2"), prompt];
        assert_eq!(restart_point(&root, None, &[], &again), None);
        // A restart that worked leaves the next exhaustion to be handled.
        let worked = json!({"id": "msg_5", "type": "assistant"});
        let later = [refused("msg_6"), worked, restart, refused("msg_2")];
        assert_eq!(restart_point(&root, None, &[], &later), Some("msg_6"));
    }
}
