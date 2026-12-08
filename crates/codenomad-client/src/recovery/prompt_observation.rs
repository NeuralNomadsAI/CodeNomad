//! Exact prompt evidence, independent of the scrolling transcript.
use crate::{
    Receiver, Sender, Wake,
    backend::{Backend, read_json_limited},
    history::valid_id,
    runtime, stream,
    transport::{Event, publish},
};
use std::{
    collections::BTreeSet,
    sync::{Arc, Mutex, atomic::Ordering::SeqCst},
    time::Duration,
};

pub(crate) const READ_DEADLINE: Duration = Duration::from_secs(15);
// The native message may contain the attachments from a legal prompt inline.
const MESSAGE_WIRE_LIMIT: usize = 2 * crate::prompt::MAX_BODY_BYTES;

enum Evidence {
    Found,
    Idle,
}

#[derive(Clone)]
pub struct IdlePromptProof {
    started_at: runtime::Instant,
    fence: crate::backend::HistoryFence,
    wire: Arc<stream::State>,
    stopped: Receiver<()>,
    history: u64,
    execution: u64,
    inbox: crate::inbox::InboxStamp,
}

impl std::fmt::Debug for IdlePromptProof {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.debug_struct("IdlePromptProof").finish_non_exhaustive()
    }
}

impl IdlePromptProof {
    #[cfg(feature = "test-support")]
    pub fn fixture_idle(backend: &Backend) -> (Self, Sender<()>) {
        let wire = Arc::new(stream::State::default());
        let (sender, stopped) = crate::bounded(1);
        (Self::capture(backend, &wire, &stopped), sender)
    }

    fn capture(backend: &Backend, wire: &Arc<stream::State>, stopped: &Receiver<()>) -> Self {
        Self {
            started_at: runtime::Instant::now(),
            fence: backend.history_fence(),
            wire: wire.clone(),
            stopped: stopped.clone(),
            history: wire.history_revision.load(SeqCst),
            execution: wire.execution_revision.load(SeqCst),
            inbox: wire.inbox.capture(),
        }
    }

    pub fn is_current(&self) -> bool {
        !self.stopped.is_closed()
            && self.fence.is_current()
            && !self.wire.placement_closed()
            && self.wire.history_revision.load(SeqCst) == self.history
            && self.wire.execution_revision.load(SeqCst) == self.execution
            && self.wire.inbox.capture() == self.inbox
    }

    pub fn started_at(&self) -> runtime::Instant {
        self.started_at
    }
}

async fn observe(backend: &Backend, id: &str) -> Option<Evidence> {
    // Read the inbox first: input delivered between reads can still be found in history.
    let inbox = runtime::timeout(READ_DEADLINE / 2, backend.inbox_has_prompt(id))
        .await
        .and_then(Result::ok)
        .flatten();
    if inbox == Some(true) {
        return Some(Evidence::Found);
    }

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
    if status.is_success() {
        let body = read_json_limited(response, MESSAGE_WIRE_LIMIT).await.ok()?;
        let row = body.get("data").unwrap_or(&body);
        return (row["type"] == "user" && row["id"] == id).then_some(Evidence::Found);
    }
    if status.as_u16() != 404 || inbox.is_none() {
        return None;
    }
    let error = read_json_limited(response, 4096).await.ok()?;
    if error["_tag"] != "MessageNotFoundError"
        || error["sessionID"] != backend.session
        || error["messageID"] != id
    {
        return None;
    }
    let session = backend.read_activity_session(true).await.ok()?;
    let time = &session["time"];
    let location = &session["location"];
    let idle = match (time["busy"].as_u64(), time["idle"].as_u64()) {
        (Some(busy), Some(idle)) => idle >= busy,
        (None, _) => {
            time["busy"].is_null()
                && time["created"].as_u64().is_some()
                && (time["idle"].is_null() || time["idle"].as_u64().is_some())
        }
        _ => false,
    };
    (idle
        && session["id"] == backend.session
        && location.get("workspaceID").is_none()
        && backend
            .session_directory
            .as_deref()
            .is_none_or(|directory| {
                location["directory"]
                    .as_str()
                    .is_some_and(|current| crate::server_path::same(directory, current))
            }))
    .then_some(Evidence::Idle)
}

#[derive(Default)]
pub(super) struct Checks {
    pending: Arc<Mutex<BTreeSet<String>>>,
    cancel: Option<Sender<()>>,
}

impl Checks {
    pub fn add(&self, ids: impl IntoIterator<Item = String>) {
        self.pending
            .lock()
            .unwrap()
            .extend(ids.into_iter().filter(|id| valid_id(id)));
    }

    pub fn forget(&self, id: &str) {
        self.pending.lock().unwrap().remove(id);
    }

    pub fn restart(
        &mut self,
        backend: &Backend,
        wire: &Arc<stream::State>,
        out: &Sender<Event>,
        wake: &Wake,
    ) {
        self.cancel = None;
        if self.pending.lock().unwrap().is_empty()
            || !valid_id(&backend.workspace)
            || !valid_id(&backend.session)
        {
            return;
        }
        let (cancel, stopped) = crate::bounded(1);
        self.cancel = Some(cancel);
        let (backend, wire, out, wake, pending) = (
            backend.clone(),
            wire.clone(),
            out.clone(),
            wake.clone(),
            self.pending.clone(),
        );
        runtime::spawn(async move {
            let check = run(backend, wire, &out, wake, pending, &stopped);
            runtime::until_closed(
                &out,
                futures_lite::future::or(check, async {
                    let _ = stopped.recv().await;
                }),
            )
            .await;
        });
    }
}

async fn run(
    backend: Backend,
    wire: Arc<stream::State>,
    out: &Sender<Event>,
    wake: Wake,
    pending: Arc<Mutex<BTreeSet<String>>>,
    stopped: &Receiver<()>,
) {
    let mut delay = Duration::from_secs(2);
    loop {
        let attempts = pending.lock().unwrap().clone();
        if attempts.is_empty() || backend.client.server_identity_mismatch() {
            return;
        }
        // HTTP remains available during an SSE outage. Verify the pinned server over HTTP
        // before granting authority to a read taken after a transport drop.
        if backend.client.has_unattested_stream_drop()
            && !matches!(
                runtime::timeout(READ_DEADLINE, backend.attest_server()).await,
                Some(Ok(_))
            )
        {
            runtime::sleep(delay).await;
            delay = (delay * 2).min(Duration::from_secs(30));
            continue;
        }
        for id in attempts {
            if !pending.lock().unwrap().contains(&id) || backend.client.server_identity_mismatch() {
                continue;
            }
            let proof = IdlePromptProof::capture(&backend, &wire, stopped);
            let observed = runtime::timeout(READ_DEADLINE, observe(&backend, &id))
                .await
                .flatten();
            if stopped.is_closed() || !pending.lock().unwrap().contains(&id) {
                continue;
            }
            if matches!(observed, Some(Evidence::Found)) && proof.fence.is_current() {
                if publish(out, &wake, Event::PromptObserved { id: id.clone() }).await {
                    pending.lock().unwrap().remove(&id);
                }
            } else if matches!(observed, Some(Evidence::Idle)) && proof.is_current() {
                // A missing input may still have run. This grants an explicit draft action only.
                publish(
                    out,
                    &wake,
                    Event::PromptIdle {
                        id,
                        proof: Some(proof),
                    },
                )
                .await;
            } else {
                publish(out, &wake, Event::PromptIdle { id, proof: None }).await;
            }
        }
        if pending.lock().unwrap().is_empty() {
            break;
        }
        runtime::sleep(delay).await;
        delay = (delay * 2).min(Duration::from_secs(30));
    }
}
