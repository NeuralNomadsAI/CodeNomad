//! Positive prompt evidence, independent of the scrolling transcript.
use crate::{
    Receiver, Sender, Wake,
    backend::{Backend, read_json_limited},
    history::valid_id,
    runtime,
    transport::{Event, publish},
};
use std::time::Duration;

const READ_DEADLINE: Duration = Duration::from_secs(15);
// A legal prompt may hold 20 MiB of files before base64 encoding, plus text and metadata.
const MESSAGE_WIRE_LIMIT: usize = 2 * crate::prompt::MAX_BODY_BYTES;

async fn observe(backend: &Backend, id: &str) -> bool {
    let inbox = async {
        if backend
            .session_inbox()
            .await
            .ok()
            .flatten()
            .is_some_and(|items| items.iter().any(|item| item.id == id))
        {
            return true;
        }
        std::future::pending().await
    };
    let message = async {
        let evidence = async {
            let response = backend
                .client
                .get(format!(
                    "{}workspaces/{}/instance/api/session/{}/message/{id}",
                    backend.base, backend.workspace, backend.session,
                ))
                .send()
                .await
                .ok()?
                .error_for_status()
                .ok()?;
            read_json_limited(response, MESSAGE_WIRE_LIMIT).await.ok()
        }
        .await;
        if evidence.as_ref().is_some_and(|body| {
            let row = body.get("data").unwrap_or(body);
            row["type"] == "user" && row["id"] == id
        }) {
            return true;
        }
        std::future::pending().await
    };
    // Both reads can confirm independently. Absence can also mean pre-dispatch or a committed revert.
    runtime::timeout(READ_DEADLINE, futures_lite::future::or(inbox, message))
        .await
        .unwrap_or(false)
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
            let mut delay = Duration::from_secs(1);
            for _ in 0..4 {
                let mut unresolved = Vec::new();
                for id in attempts {
                    if backend.client.server_identity_mismatch() {
                        return;
                    }
                    let fence = backend.history_fence();
                    if fence.is_current() && observe(&backend, &id).await && fence.is_current() {
                        if !publish(&out, &wake, Event::PromptObserved { id }).await {
                            return;
                        }
                    } else {
                        unresolved.push(id);
                    }
                }
                attempts = unresolved;
                if attempts.is_empty() {
                    break;
                }
                runtime::sleep(delay).await;
                delay *= 2;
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
