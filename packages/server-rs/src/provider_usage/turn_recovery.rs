//! Refused turns: the account is changed during OpenCode's pause, or once the turn has failed, and then a root
//! conversation is started again, at once or, with every account full, at the reset (`quota_wait.rs`). A provider
//! without an account adapter has no account to change: its conversation only waits for the reset.
use std::sync::{Arc, atomic::Ordering};

use axum::http::Method;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::{
    Endpoint,
    quota_recovery::{
        Ask, SnapshotReset, announced_delay, decide_retry, extract_reset_from_snapshot, is_quota_refusal,
        schedule_retry,
    },
    quota_wait::{Wait, Waits},
    read_snapshot_for_session,
    selection::{
        Checked, ConnectionState, PendingGuard, adapter_for_provider, before_restart, native_provider, native_session,
        native_session_list, on_rate_refusal,
    },
};
use crate::{Shared, auth::Principal, shared::now_ms, worktrees::ownership::resolve_session_directory};

/// A root and its subagents can be refused together, and the root's turn is the one to restart.
const MAX_RECOVERIES: usize = 32;
/// Marks the message that restarts a turn.
const RESTART_SOURCE: &str = "codenomad.quota-restart";
const RESTART_TEXT: &str = "The previous turn stopped on the account's quota. Continue where you stopped.";
/// Before trying again when the conversation or its account could not be checked: doubled at each
/// try, up to the second.
const AGAIN_MS: u64 = 60_000;
const AGAIN_MAX_MS: u64 = 30 * 60_000;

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
        if !quota && data["error"]["type"] != "provider.rate-limit" {
            return;
        }
        Refusal::Retrying { quota }
    };
    let accounts = &app.provider_usage.accounts;
    // Only a stopped turn can concern a provider without accounts to choose from. A pause after the user changed
    // account is looked at all the same: the retry that follows belongs to the account they chose.
    let changed = || state.inner.lock().unwrap().marks.manual_change_after_step(&session_id, now_ms() as f64);
    if (matches!(refusal, Refusal::Retrying { .. }) && !accounts.any_enabled(app) && !changed())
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
    // Noted on the event stream: whatever arrives after this refusal cancels what it may bring.
    let since = app.provider_usage.waits.mark();
    tokio::spawn(async move {
        let _pending = PendingGuard(&state.recoveries);
        match refusal {
            Refusal::Retrying { quota: false } => on_rate_refusal(&app, &endpoint, &session_id).await,
            Refusal::Retrying { quota: true } => {
                change_account(&app, &endpoint, &session_id, &error, Ask::Server, since).await;
            }
            Refusal::Failed => {
                let changed = change_account(&app, &endpoint, &session_id, &error, Ask::Stopped, since).await;
                let Some((decision, noted, previous)) = changed else { return };
                let waits = &app.provider_usage.waits;
                let mut left = None;
                match (decision["decision"].as_str(), decision["delayMs"].as_u64()) {
                    (Some("retry"), _) => {
                        // Put off: the timer tries it, and the notice shows it, with Cancel.
                        if !restart(&app, &endpoint, &session_id, noted.waited(), &noted, since).await {
                            let put_off = Wait { tries: 1, ..noted.clone() };
                            let _ = waits.replace(&app, &session_id, &noted, Some(put_off)).await;
                            return;
                        }
                    }
                    (Some("wait"), Some(delay)) => {
                        wait_for_reset(&app, &endpoint, &session_id, &noted, delay, since).await;
                    }
                    // Nothing comes of this refusal: what was owed before it still is.
                    _ => left = previous,
                }
                let _ = waits.replace(&app, &session_id, &noted, left).await;
            }
        }
    });
}

/// What `decide_retry` did about the conversation that was refused, with the provider, model and
/// integration it had then: all that follows is about those. The returned wait is the restart owed, recorded
/// for a stopped turn before the account changes, and the last value is the one it replaced.
async fn change_account(
    app: &Shared,
    endpoint: &Arc<Endpoint>,
    session_id: &str,
    error: &Value,
    ask: Ask,
    since: u64,
) -> Option<(Value, Wait, Option<Wait>)> {
    let session = native_session(app, endpoint, session_id).await.ok()?;
    let directory = session["location"]["directory"].as_str()?;
    resolve_session_directory(app, directory).await?;
    let provider = session["model"]["providerID"].as_str()?;
    let model = session["model"]["id"].as_str()?;
    let adapter = adapter_for_provider(&native_provider(app, endpoint, provider, directory).await.ok()?);
    let usage_only = adapter.is_none();
    let integration = adapter.map_or(provider, |adapter| adapter.integration_id);
    let [integration, provider, model] = [integration, provider, model].map(str::to_owned);
    let now = now_ms();
    // Without accounts, nothing tells better than the error when to restart a server killed before Usage is read.
    let announced = if usage_only { announced_delay(session_id, error, now) } else { None };
    // Else later than the checks below take: the timer only sees to it if they end without an answer.
    let at = now + announced.unwrap_or(AGAIN_MS);
    let immediate = announced.is_none();
    let mut noted = Wait { at, due: at, tries: 0, integration, usage_only, provider, model, immediate, write: 0 };
    let mut previous = None;
    let driven = crate::missions::engine::drives(app, session_id).await;
    let never = excluded(&session, driven);
    if ask == Ask::Stopped && !never && (usage_only || app.provider_usage.accounts.is_enabled(app, &noted.integration))
    {
        // A restart already owed at a reset keeps that standing: a server killed now may still follow an
        // immediate one. The file alone may hold it, and one that cannot be read is not "nothing owed".
        let read = Waits::take_in(app).await;
        if !read || app.provider_usage.waits.get(session_id).is_some_and(|wait| !wait.immediate) {
            noted.immediate = false;
        }
        let (replaced, saved) = app.provider_usage.waits.set(app, session_id, &mut noted, since);
        // What may be owed unseen: this row then stays when the refusal comes to nothing.
        previous = if read { replaced } else { Some(noted.clone()) };
        // The account changes even when this cannot be written: holding it back would lose the restart for
        // sure, going on loses it only if the server is also killed before a later write succeeds.
        let _ = saved.await;
    }
    let body = json!({ "error": error });
    let http = app.provider_usage.http();
    let decision = decide_retry(app, endpoint, session_id, &session, &body, http, ask).await;
    // The account changes for a conversation that is never restarted, nothing else follows.
    (!never).then_some((decision, noted, previous))
}

/// Keeps the restart of a turn no account can serve yet, unless it was cancelled meanwhile. A conversation
/// that cannot be read now is checked at the reset.
async fn wait_for_reset(
    app: &Shared,
    endpoint: &Arc<Endpoint>,
    session_id: &str,
    noted: &Wait,
    delay: u64,
    since: u64,
) {
    match point(app, endpoint, session_id, true).await {
        Ok(Some((_, model))) if noted.is_on(&model) => {}
        Ok(_) => return,
        Err(()) => {}
    }
    let at = now_ms() + delay;
    let mut wait = Wait { at, due: at, immediate: false, ..noted.clone() };
    let _ = app.provider_usage.waits.set(app, session_id, &mut wait, since).1.await;
}

/// At the reset: the account is read once, and the conversation restarted if one can serve it. The
/// returned wait is the next try: at the next reset with every account still full, or shortly when
/// something could not be checked.
pub(super) async fn resume(app: &Shared, session_id: &str, wait: &Wait, now: u64, since: u64) -> Option<Wait> {
    if !wait.usage_only && !app.provider_usage.accounts.is_enabled(app, &wait.integration) {
        return None;
    }
    let again = (AGAIN_MS << wait.tries.min(5)).min(AGAIN_MAX_MS);
    let later = || Some(Wait { at: now + again, tries: wait.tries.saturating_add(1), ..wait.clone() });
    let deadline = tokio::time::Instant::now() + app.provider_usage.accounts.preflight_timeout;
    let Ok(endpoint) = app.native.acquire(deadline).await else { return later() };
    let waited = wait.waited();
    match point(app, &endpoint, session_id, waited).await {
        Ok(Some((_, model))) if wait.is_on(&model) => {}
        Ok(_) => return None,
        Err(()) => return later(),
    }
    let checked = if wait.usage_only {
        quota_back(app, &endpoint, session_id, wait, now).await
    } else {
        before_restart(app, &endpoint, session_id).await
    };
    match checked {
        Checked::Ready => {
            let settled = restart(app, &endpoint, session_id, waited, wait, since).await;
            if settled { None } else { later() }
        }
        Checked::Later => later(),
        Checked::AllFull(reset_at) => {
            let active = SnapshotReset { exhausted: true, reset_at };
            match schedule_retry(session_id, true, None, active, None, now, now)["delayMs"].as_u64() {
                Some(delay) => {
                    let at = now + delay;
                    Some(Wait { at, due: at, tries: 0, immediate: false, ..wait.clone() })
                }
                // The announced reset passed while the accounts were being read.
                None if reset_at.is_some_and(|at| at <= now) => later(),
                None => None,
            }
        }
        Checked::GivenUp => None,
    }
}

/// The check before the restart of a provider without accounts to choose from: a fresh Usage reading. An unreadable one
/// restarts, as for an account that cannot be read.
async fn quota_back(app: &Shared, endpoint: &Arc<Endpoint>, session_id: &str, wait: &Wait, now: u64) -> Checked {
    let Ok(session) = native_session(app, endpoint, session_id).await else { return Checked::Later };
    let Some(directory) = session["location"]["directory"].as_str() else { return Checked::Later };
    let until = tokio::time::Instant::now() + app.provider_usage.accounts.preflight_timeout;
    let (provider, model) = (&wait.provider, Some(wait.model.as_str()));
    let snapshot = read_snapshot_for_session(app, endpoint, session_id, directory, provider, model, until).await;
    match snapshot.map(|snapshot| extract_reset_from_snapshot(&snapshot, model, false, now)) {
        // A spent window whose date has passed is asked again shortly.
        Some(SnapshotReset { exhausted: true, reset_at }) => Checked::AllFull(Some(reset_at.unwrap_or(now))),
        _ => Checked::Ready,
    }
}

/// The failed step a restart would answer, after a wait (`waited`) or at once, with the
/// conversation's model. `Err` when the conversation could not be read.
async fn point(
    app: &Shared,
    endpoint: &Arc<Endpoint>,
    session_id: &str,
    waited: bool,
) -> Result<Option<(String, Value)>, ()> {
    let work = async {
        let session = native_session(app, endpoint, session_id).await.map_err(drop)?;
        let directory = session["location"]["directory"].as_str().ok_or(())?;
        resolve_session_directory(app, directory).await.ok_or(())?;
        let driven = crate::missions::engine::drives(app, session_id).await;
        // The inbox first: what leaves it between the two reads shows in the messages.
        let inbox = native_session_list(app, endpoint, session_id, "inbox").await.map_err(drop)?;
        let messages = native_session_list(app, endpoint, session_id, "message?order=desc&limit=20");
        let messages = messages.await.map_err(drop)?;
        let failed = restart_point(&session, driven, &inbox, &messages, waited);
        Ok(failed.map(|failed| (failed.to_owned(), session["model"].clone())))
    };
    let timeout = app.provider_usage.accounts.preflight_timeout;
    tokio::time::timeout(timeout, work).await.unwrap_or(Err(()))
}

/// Sends the one message that resumes a failed root turn, unless anything else already moved the
/// conversation or it left the model that was refused. Its ID comes from the failed step, so OpenCode
/// accepts it once. False when it could not be checked or sent, which a later try may mend.
async fn restart(
    app: &Shared,
    endpoint: &Arc<Endpoint>,
    session_id: &str,
    waited: bool,
    noted: &Wait,
    since: u64,
) -> bool {
    let failed = match point(app, endpoint, session_id, waited).await {
        Ok(Some((failed, model))) if noted.is_on(&model) => failed,
        Ok(_) => return true,
        Err(()) => return false,
    };
    let payload = json!({
        "id": format!("{failed}_quota"),
        "text": RESTART_TEXT,
        "metadata": { "source": RESTART_SOURCE, "waited": waited },
    });
    let principal = Principal(CancellationToken::new());
    // Asked again right before the message leaves: a stop leaves no trace in the conversation.
    let wanted = || {
        if app.provider_usage.waits.cancelled(since, session_id, &noted.integration) {
            return Err("the conversation moved on".to_owned());
        }
        Ok(())
    };
    let sent = crate::direct::delivery::send_guarded(
        app,
        endpoint,
        &principal,
        session_id,
        Method::POST,
        "synthetic",
        &payload,
        wanted,
    )
    .await;
    if let Err(message) = &sent {
        crate::host::log_file::warn("accounts", &format!("A turn stopped on quota was not restarted: {message}"));
    }
    sent.is_ok()
}

/// A subagent (its parent receives the failure), a Mission or an archived conversation is never restarted.
/// `driven` is this server's own answer about Missions; without one, the mark on the conversations they
/// create decides.
fn excluded(session: &Value, driven: Option<bool>) -> bool {
    !session["parentID"].is_null()
        || !session["time"]["archived"].is_null()
        || driven.unwrap_or_else(|| !session["metadata"]["codenomad.mission"].is_null())
}

/// The failed step to restart from. None for an excluded conversation, when the refusal is not the last
/// thing that happened, or when the previous restart got nowhere. A restart at a reset (`waited`) may
/// follow an immediate one that got nowhere, not another restart at a reset.
fn restart_point<'a>(
    session: &Value,
    driven: Option<bool>,
    inbox: &[Value],
    newest_first: &'a [Value],
    waited: bool,
) -> Option<&'a str> {
    if excluded(session, driven) || !session["revert"].is_null() || !inbox.is_empty() {
        return None;
    }
    let mut messages =
        newest_first.iter().filter(|message| !matches!(message["type"].as_str(), Some("idle" | "system")));
    let failed = messages.next().filter(|m| m["type"] == "assistant" && is_quota_refusal(&m["error"]))?;
    for message in messages {
        match message["type"].as_str() {
            Some("assistant") if message["error"].is_null() => break,
            Some("user") => break,
            Some("synthetic")
                if message["metadata"]["source"] == RESTART_SOURCE
                    && (!waited || message["metadata"]["waited"] == true) =>
            {
                return None;
            }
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
        assert_eq!(restart_point(&root, None, &[], &stopped, false), Some("msg_2"));
        // A Mission conversation: known by this server's record, else by its mark.
        let marked = json!({"id": "ses_1", "metadata": {"codenomad.mission": {"missionID": "msn_1"}}});
        assert_eq!(restart_point(&marked, None, &[], &stopped, false), None);
        assert_eq!(restart_point(&root, Some(true), &[], &stopped, false), None);

        let subagent = json!({"id": "ses_2", "parentID": "ses_1"});
        assert_eq!(restart_point(&subagent, None, &[], &stopped, false), None);
        let archived = json!({"id": "ses_1", "time": {"archived": 1}});
        assert_eq!(restart_point(&archived, None, &[], &stopped, false), None);
        // Something was sent meanwhile, still waiting or already in the conversation.
        assert_eq!(restart_point(&root, None, std::slice::from_ref(&prompt), &stopped, false), None);
        assert_eq!(restart_point(&root, None, &[], &[prompt.clone(), refused("msg_2")], false), None);
        // The restart was refused in its turn: nothing more.
        let again = [refused("msg_5"), restart.clone(), idle.clone(), refused("msg_2"), prompt];
        assert_eq!(restart_point(&root, None, &[], &again, false), None);
        // A restart that worked leaves the next exhaustion to be handled.
        let worked = json!({"id": "msg_5", "type": "assistant"});
        let later = [refused("msg_6"), worked, restart, refused("msg_2")];
        assert_eq!(restart_point(&root, None, &[], &later, false), Some("msg_6"));
        // A restart at the reset may follow the immediate one that got nowhere, and happens once.
        assert_eq!(restart_point(&root, None, &[], &again, true), Some("msg_5"));
        let at_reset =
            json!({"id": "msg_4", "type": "synthetic", "metadata": {"source": RESTART_SOURCE, "waited": true}});
        assert_eq!(restart_point(&root, None, &[], &[refused("msg_5"), at_reset, refused("msg_2")], true), None);
    }
}
