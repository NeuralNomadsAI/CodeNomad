use super::{Backend, HISTORY_PLACEMENT_HEADER};
use crate::history::{self, Page};
use reqwest::Response;
use serde_json::Value;
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicBool, Ordering},
};

pub const FAST_TAIL_LIMIT: usize = 12;

impl Backend {
    pub fn history_fence(&self) -> HistoryFence {
        HistoryFence {
            backend: self.clone(),
            location: self
                .client
                .sse_hub()
                .placement_revision(&self.workspace, &self.session),
            history: self
                .client
                .sse_hub()
                .history_revision(&self.workspace, &self.session),
            transport: self.client.stream_drop_epoch(),
            moved: self
                .client
                .sse_hub()
                .move_revision(&self.workspace, &self.session),
            revoked: Arc::default(),
        }
    }

    /// A clone whose first window read proves the history it returns, taken before that read.
    pub(crate) fn proving(&self) -> Self {
        let mut proving = self.clone();
        self.history_fence().prove(&mut proving, Default::default());
        proving
    }

    /// What the read which made this backend proved of its history, while nothing outdated it.
    pub fn read_proof(&self) -> Option<(HistoryFence, String)> {
        let proof = self.client.read_proof().filter(|proof| {
            proof.workspace == self.workspace
                && proof.session == self.session
                && proof.directory == self.session_directory
        })?;
        let [location, history, transport, moved] = proof.asked;
        let fence = HistoryFence {
            backend: self.clone(),
            location,
            history,
            transport,
            moved,
            revoked: Arc::default(),
        };
        fence
            .is_current()
            .then_some((fence, proof.stamp.get()?.clone()))
    }
}

/// The history identity a read gave for one conversation, and the revisions it was asked under.
pub(crate) struct ReadProof {
    workspace: String,
    session: String,
    directory: Option<String>,
    asked: [u64; 4],
    stamp: OnceLock<String>,
}

impl ReadProof {
    /// Where the identity goes, while no response gave it.
    pub(crate) fn awaited(&self) -> Option<&OnceLock<String>> {
        self.stamp.get().is_none().then_some(&self.stamp)
    }
}

#[derive(Clone)]
pub struct HistoryFence {
    backend: Backend,
    location: u64,
    history: u64,
    transport: u64,
    moved: u64,
    revoked: Arc<AtomicBool>,
}

impl std::fmt::Debug for HistoryFence {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.debug_struct("HistoryFence").finish_non_exhaustive()
    }
}

impl HistoryFence {
    /// Has `bound` carry the history identity `stamp`, read under this fence.
    pub(crate) fn prove(&self, bound: &mut Backend, stamp: OnceLock<String>) {
        bound.client.set_read_proof(ReadProof {
            workspace: bound.workspace.clone(),
            session: bound.session.clone(),
            directory: bound.session_directory.clone(),
            asked: [self.location, self.history, self.transport, self.moved],
            stamp,
        });
    }

    pub(crate) fn subscribe(&self) -> crate::Receiver<()> {
        self.backend.client.sse_hub().subscribe_fence()
    }

    pub(crate) fn watch_window(&self) -> Option<WindowFence> {
        let fence = self.prefetched_window_fence();
        fence.was_observed().then_some(fence)
    }

    pub fn prefetched_window_fence(&self) -> WindowFence {
        let b = &self.backend;
        WindowFence {
            placement: self.clone(),
            changed: b.client.sse_hub().watch_live_window(b),
        }
    }

    pub fn placement_current(&self) -> bool {
        let b = &self.backend;
        self.location
            == b.client
                .sse_hub()
                .placement_revision(&b.workspace, &b.session)
            && self.transport == b.client.stream_drop_epoch()
            && !b.client.has_unattested_stream_drop()
            && !b.client.server_identity_mismatch()
    }

    pub fn is_current(&self) -> bool {
        self.placement_current() && self.history_current()
    }

    /// At most a lost connection closed this fence: nothing says the rows read under it changed,
    /// so they may still be shown, without authority.
    pub fn content_current(&self) -> bool {
        let b = &self.backend;
        self.history_current()
            && self.moved == b.client.sse_hub().move_revision(&b.workspace, &b.session)
            && !b.client.server_identity_mismatch()
    }

    pub fn matches_backend_connection(&self, candidate: &Backend) -> bool {
        self.backend.base == candidate.base
            && self.backend.workspace == candidate.workspace
            && self.backend.client.same_connection(&candidate.client)
    }

    pub fn history_current(&self) -> bool {
        let b = &self.backend;
        !self.revoked.load(Ordering::SeqCst)
            && self.history
                == b.client
                    .sse_hub()
                    .history_revision(&b.workspace, &b.session)
    }
}

#[derive(Clone, Debug)]
pub struct WindowFence {
    pub(super) placement: HistoryFence,
    changed: Option<crate::Receiver<()>>,
}

impl WindowFence {
    pub fn boundary(&self) -> HistoryFence {
        self.placement.clone()
    }

    pub(crate) fn invalidate(&self) {
        self.placement.revoked.store(true, Ordering::SeqCst);
        self.placement.backend.client.sse_hub().notify_fence();
        if let Some(changed) = &self.changed {
            changed.close();
        }
    }

    pub(crate) fn matches(&self, backend: &Backend) -> bool {
        let candidate = &self.placement.backend;
        candidate.base == backend.base
            && candidate.workspace == backend.workspace
            && candidate.session == backend.session
            && candidate.client.same_connection(&backend.client)
    }

    pub fn is_current(&self) -> bool {
        self.placement.is_current()
            && self
                .changed
                .as_ref()
                .is_some_and(|watch| !watch.is_closed())
    }

    pub fn preview_current(&self) -> bool {
        self.placement.is_current() && self.changed.as_ref().is_none_or(|watch| !watch.is_closed())
    }

    pub(crate) fn was_observed(&self) -> bool {
        self.changed.is_some()
    }

    pub(crate) async fn changed(&self) {
        if let Some(changed) = &self.changed {
            let _ = changed.recv().await;
        } else {
            std::future::pending::<()>().await;
        }
    }
}

pub struct PrefetchedTailPage {
    pub rows: Vec<history::Row>,
    pub has_older: bool,
    metadata: WindowMetadata,
    /// The staged undo read with the rows, when the caller had none to give.
    pub(super) revert_boundary: Option<String>,
}

/// Fewer rows than this before a staged undo do not fill the screen.
const UNDO_FILL: usize = FAST_TAIL_LIMIT / 2;

impl PrefetchedTailPage {
    /// The staged undo leaves too few of these rows, while older ones exist.
    pub fn short_of_undo(&self, revert_boundary: Option<&str>) -> bool {
        self.has_older
            && revert_boundary
                .or(self.revert_boundary.as_deref())
                .is_some_and(|boundary| {
                    let cut = self.rows.iter().position(|row| row.id == boundary);
                    cut.unwrap_or(0) < UNDO_FILL
                })
    }

    pub(crate) fn from_native_value(value: Value, limit: usize) -> Option<Self> {
        let metadata = window_metadata_from_rows(&value["data"], false);
        let (rows, has_older) = history::decode_tail_messages(value, limit).ok()?;
        (!rows.is_empty()).then_some(Self {
            rows,
            has_older,
            metadata,
            revert_boundary: None,
        })
    }

    /// Declines the preview if the staged undo boundary is outside the tail.
    /// Only rows before the boundary in native order publish metadata.
    pub fn apply_revert_and_publish(
        mut self,
        backend: &Backend,
        revert_boundary: Option<&str>,
    ) -> Option<(Vec<history::Row>, bool)> {
        let own = self.revert_boundary.take();
        if let Some(boundary) = revert_boundary.or(own.as_deref()) {
            let cut = self.rows.iter().position(|row| row.id == boundary)?;
            self.rows.truncate(cut);
            self.metadata
                .messages
                .retain(|entry| self.rows.iter().any(|row| row.id == entry.id));
        }
        if self.rows.is_empty() {
            return None;
        }
        self.metadata.publish(backend);
        Some((self.rows, self.has_older))
    }
}

pub struct PrefetchedWindowPage {
    pub stamp: String,
    pub page: Page,
    pub(super) metadata: WindowMetadata,
}

pub enum PrefetchedWindowOutcome {
    Page(PrefetchedWindowPage),
    Unavailable,
}

#[derive(Debug)]
pub(crate) struct ColdPlacementChanged;

impl std::fmt::Display for ColdPlacementChanged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("session scope changed")
    }
}

impl std::error::Error for ColdPlacementChanged {}

#[derive(Default)]
pub(crate) struct WindowMetadata {
    latest: bool,
    messages: Vec<WindowMessageMetadata>,
}

struct WindowMessageMetadata {
    id: String,
    created: Option<u64>,
    agent: Option<crate::http::MessageAgentMeta>,
    error: Option<super::SessionError>,
}

impl WindowMetadata {
    pub(crate) fn publish(self, backend: &Backend) {
        for WindowMessageMetadata {
            id,
            created,
            agent,
            error,
        } in self.messages
        {
            if let Some(created) = created {
                backend.record_message_created(&id, created);
            }
            if let Some(meta) = agent {
                backend.record_message_meta(&id, meta);
            }
            if let Some(error) = error {
                backend.record_message_error_detail(&id, error);
            }
        }
        if self.latest {
            backend.set_pending_execution_error(None);
        }
    }
}

pub(super) fn window_metadata(value: &Value) -> WindowMetadata {
    window_metadata_from_rows(&value["messages"], value["latest"].as_bool() == Some(true))
}

fn window_metadata_from_rows(rows: &Value, latest: bool) -> WindowMetadata {
    let messages = rows
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| {
            let id = row["id"].as_str().filter(|id| history::valid_id(id))?;
            let created = row["time"]["created"].as_u64().filter(|ms| *ms > 0);
            let agent = (row["type"].as_str() != Some("user")
                && row["role"].as_str() != Some("user"))
            .then(|| Backend::extract_message_meta(row))
            .flatten();
            let error = Backend::extract_message_error_detail(row);
            (created.is_some() || agent.is_some() || error.is_some()).then(|| {
                WindowMessageMetadata {
                    id: id.to_owned(),
                    created,
                    agent,
                    error,
                }
            })
        })
        .collect();
    WindowMetadata { latest, messages }
}

pub(crate) fn history_stamp_header(response: &Response) -> Option<&str> {
    response
        .headers()
        .get(HISTORY_PLACEMENT_HEADER)?
        .to_str()
        .ok()
}

/// Serializes a JSON value with lexicographically sorted object keys so the
/// stamp matches regardless of whether `serde_json/preserve_order` is enabled.
fn write_canonical_json(value: &Value, out: &mut String) {
    match value {
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {
            out.push_str(&value.to_string());
        }
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_canonical_json(item, out);
            }
            out.push(']');
        }
        Value::Object(map) => {
            let mut entries: Vec<(&str, &Value)> =
                map.iter().map(|(k, v)| (k.as_str(), v)).collect();
            entries.sort_unstable_by_key(|(a, _)| *a);
            out.push('{');
            for (index, (key, item)) in entries.into_iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                out.push_str(&serde_json::to_string(key).unwrap_or_default());
                out.push(':');
                write_canonical_json(item, out);
            }
            out.push('}');
        }
    }
}

pub(crate) fn history_stamp(row: &Value) -> String {
    let mut canonical = String::new();
    canonical.push('[');
    for (index, field) in [
        &row["id"],
        &row["projectID"],
        &row["location"]["directory"],
        &row["revert"],
    ]
    .into_iter()
    .enumerate()
    {
        if index > 0 {
            canonical.push(',');
        }
        write_canonical_json(field, &mut canonical);
    }
    canonical.push(']');
    crate::speech::sha256_bytes_hex(canonical.as_bytes())
}
