//! Exact prompt settlement, independent of the scrolling transcript and active-session list.
use crate::{
    Receiver, Sender, Wake,
    backend::{Backend, read_json_limited},
    history::valid_id,
    runtime::{self, Instant},
    transport::{Event, PromptOutcome, publish},
};
use serde_json::Value;
use std::time::Duration;

const READ_DEADLINE: Duration = Duration::from_secs(15);
// A backend without the mutation marker can finish a detached proxy write for 60 seconds.
const DETACHED_WRITE_DRAIN: Duration = Duration::from_secs(60);

fn idle_session(backend: &Backend, session: &Value) -> bool {
    let time = &session["time"];
    let location = &session["location"];
    session["id"] == backend.session
        && location.get("workspaceID").is_none()
        && backend.session_directory.as_deref().is_none_or(|bound| {
            location["directory"]
                .as_str()
                .is_some_and(|seen| crate::server_path::same(bound, seen))
        })
        && match (time["busy"].as_u64(), time["idle"].as_u64()) {
            (Some(busy), Some(idle)) => idle >= busy,
            (None, _) => time["busy"].is_null() && time["created"].as_u64().is_some(),
            _ => false,
        }
}

async fn observe(backend: &Backend, id: &str, drained: bool) -> Option<PromptOutcome> {
    let settled = |(session, pending): &(Value, Option<bool>)| {
        idle_session(backend, session) && !pending.unwrap_or(!drained)
    };
    let before = backend.read_activity_session(true).await.ok();
    let inbox = backend.session_inbox().await.ok().flatten();
    if inbox
        .as_ref()
        .is_some_and(|items| items.iter().any(|item| item.id == id))
    {
        return Some(PromptOutcome::Confirmed(id.into()));
    }

    // Read the inbox first: an item delivered between these reads can still be found in history.
    let response = backend
        .client
        .get(format!(
            "{}workspaces/{}/instance/api/session/{}/message/{id}",
            backend.base, backend.workspace, backend.session,
        ))
        .send()
        .await
        .ok()?;
    let status = response.status();
    let body = read_json_limited(response, crate::history::MAX_BYTES)
        .await
        .ok()?;
    let row = body.get("data").unwrap_or(&body);
    if status.is_success() && row["type"] == "user" && row["id"] == id {
        return Some(PromptOutcome::Confirmed(id.into()));
    }
    if status.as_u16() != 404
        || row["_tag"] != "MessageNotFoundError"
        || row["sessionID"] != backend.session
        || row["messageID"] != id
        || inbox.is_none()
    {
        return None;
    }
    let (before, _) = before.filter(settled)?;
    let (after, _) = backend
        .read_activity_session(true)
        .await
        .ok()
        .filter(settled)?;
    // A turn or placement change between the reads invalidates the combined absence proof.
    (before["time"] == after["time"]
        && before["location"] == after["location"]
        && before["projectID"] == after["projectID"]
        && before["revert"] == after["revert"])
        .then_some(PromptOutcome::Rejected)
}

pub(super) fn watch(
    backend: &Backend,
    out: &Sender<Event>,
    wake: &Wake,
    cancel: &Receiver<()>,
    mut attempts: Vec<String>,
) {
    attempts.retain(|id| valid_id(id));
    if attempts.is_empty() || !valid_id(&backend.workspace) || !valid_id(&backend.session) {
        return;
    }
    let (backend, out, wake, cancel) = (backend.clone(), out.clone(), wake.clone(), cancel.clone());
    runtime::spawn(async move {
        let check = async {
            let started = Instant::now();
            let mut delay = Duration::from_secs(1);
            while !attempts.is_empty() {
                let mut unresolved = Vec::new();
                for id in attempts {
                    if backend.client.server_identity_mismatch() {
                        return;
                    }
                    let fence = backend.history_fence();
                    let drained = started.elapsed() >= DETACHED_WRITE_DRAIN;
                    if fence.is_current()
                        && let Some(Some(outcome)) =
                            runtime::timeout(READ_DEADLINE, observe(&backend, &id, drained)).await
                        && fence.is_current()
                    {
                        if !publish(
                            &out,
                            &wake,
                            Event::PromptAcknowledged {
                                attempted: id,
                                outcome,
                            },
                        )
                        .await
                        {
                            return;
                        }
                    } else {
                        unresolved.push(id);
                    }
                }
                attempts = unresolved;
                if !attempts.is_empty() {
                    runtime::sleep(delay).await;
                    delay = (delay * 2).min(Duration::from_secs(8));
                }
            }
        };
        let _ = runtime::until_closed(
            &out,
            futures_lite::future::or(check, async {
                let _ = cancel.recv().await;
            }),
        )
        .await;
    });
}
