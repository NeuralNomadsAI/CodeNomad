//! What the cleanup routes ask: previews read under a proof, writes made through [`gate`].
use super::{
    super::{
        database,
        lookup::{proven_by, read_proven},
        witness::SessionWitness,
    },
    Selection, Source, Target, gate, preview, prune, trim,
};
use crate::opencode::Endpoint;
use rusqlite::Connection;
use serde_json::{Value, json};
use std::{path::Path, sync::Arc};
use tokio::time::Instant;

pub(crate) use super::gate::Owner;

/// One cleanup the user confirmed.
pub(crate) enum Write {
    Prune { message: String, revision: String, indexes: Vec<usize> },
    Trim { keep_id: String, revision: String, count: u64 },
    Batch { candidates: Vec<Candidate>, only: Option<&'static str> },
}

/// An answer of a batch, with the technical parts it is expected to hold.
pub(crate) struct Candidate {
    pub(crate) message: String,
    pub(crate) revision: String,
    pub(crate) tools: usize,
    pub(crate) reasoning: usize,
}

impl Write {
    /// The reply when nothing was written.
    pub(crate) fn refused(&self, reason: &str) -> Value {
        match self {
            Self::Batch { candidates, .. } => answers(candidates, candidates.iter().map(|_| prune::blocked(reason))),
            _ => prune::blocked(reason),
        }
    }
}

/// A batch's reply: one result per candidate, in order.
fn answers(candidates: &[Candidate], results: impl IntoIterator<Item = Value>) -> Value {
    let results: Vec<Value> = candidates
        .iter()
        .zip(results)
        .map(|(candidate, result)| json!({ "messageID": candidate.message, "result": result }))
        .collect();
    json!({ "results": results })
}

/// The preview of one answer of `session`, or of a trim without `message`. `None` when the database
/// could not be read in time.
pub(crate) async fn read(
    app: &crate::App,
    endpoint: &Arc<Endpoint>,
    session: &Value,
    message: Option<String>,
    deadline: Instant,
) -> Option<Value> {
    let witness = SessionWitness::from_placement_source(session)?;
    if database(app, endpoint).await.is_err() {
        return Some(prune::blocked("unsupported_storage"));
    }
    let proven = proven_by(app, endpoint, "cleanup", deadline, false).await?;
    let blobs_dir = proven.blobs_dir.clone();
    read_proven(app, endpoint, proven, "cleanup", move |conn, split, cancelled| {
        let source = Source { conn, split, blobs_dir: blobs_dir.as_deref(), cancelled };
        let target = Target { session: &witness.id, directory: &witness.directory, project: &witness.project_id };
        match &message {
            Some(message) => preview(&source, &target, message),
            None => trim::preview(&source, &target),
        }
    })
    .await
}

/// Makes `write` in `owner`'s session, tells of what it removed, and gives the route's reply.
pub(crate) async fn write(app: &crate::App, endpoint: &Arc<Endpoint>, owner: Owner, write: Arc<Write>) -> Value {
    let (directory, session) = (owner.directory.clone(), owner.session.clone());
    let job = Arc::clone(&write);
    let reply = gate::write(app, endpoint, owner, move |conn, marker, target, blobs_dir| {
        run(conn, marker, target, blobs_dir, &job)
    })
    .await
    .unwrap_or_else(|reason| write.refused(reason));
    if let Some(removed) = committed(&reply) {
        let data = json!({ "sessionID": session, "messageID": removed["messageID"], "revision": removed["revision"] });
        crate::sessions::pruned::announce(app, endpoint, &directory, data);
    }
    reply
}

fn run(
    conn: &mut Connection,
    marker: &gate::Marker,
    target: &Target<'_>,
    blobs_dir: Option<&Path>,
    write: &Write,
) -> Value {
    match write {
        Write::Prune { message, revision, indexes } => {
            let selection = Selection::Indexes(indexes);
            let request = prune::Request { message, revision, selection, counts: (None, None) };
            prune::message(conn, marker, target, blobs_dir, &request)
        }
        Write::Trim { keep_id, revision, count } => {
            let request = trim::Request { keep_id, count: *count, revision };
            trim::history(conn, marker, target, blobs_dir, &request)
        }
        Write::Batch { candidates, only } => {
            let requests: Vec<_> = candidates
                .iter()
                .map(|candidate| prune::Request {
                    message: &candidate.message,
                    revision: &candidate.revision,
                    selection: only.map_or(Selection::All, Selection::Only),
                    counts: (Some(candidate.tools), Some(candidate.reasoning)),
                })
                .collect();
            answers(candidates, prune::batch(conn, marker, target, blobs_dir, &requests))
        }
    }
}

/// The result of the first message a reply says was pruned.
fn committed(reply: &Value) -> Option<&Value> {
    let pruned = |result: &&Value| result["status"] == "pruned";
    match reply["results"].as_array() {
        Some(results) => results.iter().map(|entry| &entry["result"]).find(pruned),
        None => Some(reply).filter(pruned),
    }
}
