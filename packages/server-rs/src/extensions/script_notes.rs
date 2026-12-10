//! `panel.notes` for panel scripts: one note per conversation, filed by the project's agent-memory
//! identity (`memory/identity.rs`), one file per package and project beside the panel-script store.
//! Revisions only grow, deleted notes' included, so a recreated note never takes a stale writer's.

use std::{collections::HashSet, path::PathBuf, sync::Arc};

use futures_util::stream::{self, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{
    Failure, INVALID, UNAVAILABLE,
    scripts::{Call, granted_check, with_store_lock},
};
use crate::{App, Shared, Workspace, opencode, storage};

const NOTE_BYTES: usize = 32 * 1024;
// JSON can use six bytes to represent a single control character.
pub(super) const SET_REQUEST_BYTES: usize = NOTE_BYTES * 6 + 4096;
const NOTES: usize = 256;
const STORE_BYTES: usize = NOTES * (NOTE_BYTES + 4096);
const PAGE: usize = 50;
const TITLE: usize = 256;

#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct Note {
    #[serde(rename = "sessionID")]
    session_id: String,
    title: String,
    text: String,
    revision: u64,
    updated: u64,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Notes {
    version: u8,
    /// The highest revision this project issued, kept after deletions.
    revision: u64,
    notes: Vec<Note>,
}

/// The folder of a package's notes: removing the package deletes it, replacing it keeps it.
pub(super) fn folder(app: &App, id: &str) -> PathBuf {
    app.data.join("panel-script-notes").join(id)
}

fn file(app: &App, id: &str, project: &str) -> PathBuf {
    folder(app, id).join(format!("{project}.json"))
}

/// An inconsistent file (a conversation twice, a revision above the mark) fails closed, like a
/// corrupt one, and is kept.
fn load(app: &App, id: &str, project: &str) -> Result<Notes, Failure> {
    let value =
        storage::read_bounded(&file(app, id, project), json!({"version": 1, "revision": 0, "notes": []}), STORE_BYTES)
            .map_err(|_| UNAVAILABLE)?;
    let notes: Notes = serde_json::from_value(value).map_err(|_| UNAVAILABLE)?;
    let mut sessions = HashSet::new();
    let sound = notes.version == 1
        && notes.notes.len() <= NOTES
        && notes.notes.iter().all(|note| note.revision <= notes.revision && sessions.insert(note.session_id.clone()));
    if sound { Ok(notes) } else { Err(UNAVAILABLE) }
}

fn save(app: &App, id: &str, project: &str, notes: &Value) -> Result<(), Failure> {
    std::fs::create_dir_all(folder(app, id)).map_err(|_| UNAVAILABLE)?;
    storage::write(&file(app, id, project), notes).map_err(|_| UNAVAILABLE)?;
    app.emit(json!({"type": "storage.stateChanged", "owner": "panelScriptNotes", "value": {"id": id}}));
    Ok(())
}

/// A title of at most 256 characters.
fn title(record: &Value) -> String {
    record["title"].as_str().unwrap_or_default().chars().take(TITLE).collect()
}

impl Notes {
    /// Replaces `session`'s note when its revision is `revision` (0 without one); empty text
    /// deletes it. `Some` answer with `changed` when the file must be written.
    fn set(&mut self, session: &str, title: String, text: &str, revision: u64, now: u64) -> (Value, bool) {
        if text.len() > NOTE_BYTES {
            return (json!({"status": "too-large"}), false);
        }
        let current = self.notes.iter().position(|note| note.session_id == session);
        let held = current.map(|i| &self.notes[i]);
        if held.map_or(0, |note| note.revision) != revision {
            let note = held.map(|note| json!({"text": note.text, "revision": note.revision}));
            return (json!({"status": "conflict", "note": note}), false);
        }
        if text.is_empty() {
            let changed = current.map(|i| self.notes.remove(i)).is_some();
            return (json!({"status": "saved", "revision": 0}), changed);
        }
        if current.is_none() && self.notes.len() >= NOTES {
            return (json!({"status": "full"}), false);
        }
        let revision = now.max(self.revision + 1);
        let note = Note { session_id: session.to_owned(), title, text: text.to_owned(), revision, updated: now };
        match current {
            Some(i) => self.notes[i] = note,
            None => self.notes.push(note),
        }
        self.revision = revision;
        (json!({"status": "saved", "revision": revision}), true)
    }

    /// Deletes `session`'s note if it is still at `revision`.
    fn delete(&mut self, session: &str, revision: u64) -> bool {
        let found = self.notes.iter().position(|note| note.session_id == session && note.revision == revision);
        found.map(|i| self.notes.remove(i)).is_some()
    }
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// Answers a `notes.*` call of package `id`, for the displayed conversation `session` (else the
/// workspace's folder, for `list` and `open`).
pub(super) async fn call(
    app: &Shared,
    endpoint: &Arc<opencode::Endpoint>,
    workspace: &Workspace,
    id: &str,
    request: &Call,
) -> Result<Value, Failure> {
    let session = request.session_id.as_deref();
    let input = &request.input;
    let record = match session {
        Some(session) => Some(opencode::session_record_at(app, endpoint, session).await.map_err(|_| UNAVAILABLE)?),
        None => None,
    };
    let directory = match &record {
        Some(record) => record["location"]["directory"].as_str().ok_or(UNAVAILABLE)?.to_owned(),
        None => workspace.location["directory"]
            .as_str()
            .map_or_else(|| workspace.path.to_string_lossy().into_owned(), str::to_owned),
    };
    let location = crate::worktrees::ownership::resolve_checked(app, workspace, &directory, true)
        .await
        .map_err(|_| UNAVAILABLE)?
        .ok_or((axum::http::StatusCode::FORBIDDEN, "forbidden"))?;
    let project = crate::memory::identity::resolve(&location.directory).await.map_err(|_| UNAVAILABLE)?;
    crate::opencode_settings::assert_current(app, endpoint, workspace, None).map_err(|_| UNAVAILABLE)?;
    match request.method.as_str() {
        // Wrapped, so that a missing answer (a failure) never reads as "no note" and lets a draft
        // overwrite one.
        "notes.get" => {
            let Some(session) = session else { return Ok(json!({"note": null})) };
            let notes = load(app, id, &project)?;
            let note = notes.notes.iter().find(|note| note.session_id == session);
            Ok(json!({"note": note.map(|note| json!({"text": note.text, "revision": note.revision}))}))
        }
        "notes.set" => {
            // Debounced drafts may finish after the panel follows another conversation.
            let target = match input.get("sessionID") {
                Some(value) => value.as_str().ok_or(INVALID)?,
                None => match session {
                    Some(session) => session,
                    None => return Ok(json!({"status": "no-session"})),
                },
            };
            let target_record = if Some(target) == session {
                record.ok_or(UNAVAILABLE)?
            } else {
                let target = opencode::session_record_at(app, endpoint, target).await.map_err(|_| UNAVAILABLE)?;
                let directory = target["location"]["directory"].as_str().ok_or(UNAVAILABLE)?;
                let owned = crate::worktrees::ownership::resolve_checked(app, workspace, directory, true)
                    .await
                    .map_err(|_| UNAVAILABLE)?
                    .ok_or((axum::http::StatusCode::FORBIDDEN, "forbidden"))?;
                if crate::memory::identity::resolve(&owned.directory).await.as_deref() != Ok(project.as_str()) {
                    return Err((axum::http::StatusCode::FORBIDDEN, "forbidden"));
                }
                target
            };
            let text = input["text"].as_str().ok_or(INVALID)?.to_owned();
            let revision = input["revision"].as_u64().ok_or(INVALID)?;
            crate::opencode_settings::assert_current(app, endpoint, workspace, None).map_err(|_| UNAVAILABLE)?;
            let target = target.to_owned();
            let note_title = title(&target_record);
            let pkg_id = id.to_owned();
            let digest = request.digest.clone();
            let project_id = project.clone();
            with_store_lock(app, move |app| {
                granted_check(app, &pkg_id, &digest)?;
                let mut notes = load(app, &pkg_id, &project_id)?;
                let (answer, changed) = notes.set(&target, note_title, &text, revision, now());
                if changed {
                    let document = json!(notes);
                    if document.to_string().len() > STORE_BYTES {
                        return Ok(json!({"status": "full"}));
                    }
                    save(app, &pkg_id, &project_id, &document)?;
                }
                Ok(answer)
            })
            .await
        }
        "notes.list" => {
            const ORPHAN_CONCURRENCY: usize = 8;
            let mut notes = load(app, id, &project)?.notes;
            notes.sort_by(|a, b| b.updated.cmp(&a.updated).then(b.revision.cmp(&a.revision)));
            let start = input.as_str().and_then(|cursor| cursor.parse::<usize>().ok()).unwrap_or(0);
            let page: Vec<Note> = notes.iter().skip(start).take(PAGE).cloned().collect();
            let listed: Vec<Value> = stream::iter(page)
                .map(|note| async move {
                    // A conversation that no longer exists leaves its note an orphan.
                    let orphan = matches!(
                        opencode::session_record_at(app, endpoint, &note.session_id).await,
                        Err((status, _)) if status == axum::http::StatusCode::NOT_FOUND
                    );
                    json!({"sessionID": note.session_id, "title": note.title, "text": note.text,
                        "revision": note.revision, "updated": note.updated, "orphan": orphan})
                })
                .buffered(ORPHAN_CONCURRENCY)
                .collect()
                .await;
            let next = start + listed.len();
            Ok(json!({"notes": listed, "cursor": (next < notes.len()).then(|| next.to_string())}))
        }
        "notes.delete" => {
            let session = input["sessionID"].as_str().ok_or(INVALID)?.to_owned();
            let revision = input["revision"].as_u64().ok_or(INVALID)?;
            let pkg_id = id.to_owned();
            let digest = request.digest.clone();
            let project_id = project.clone();
            with_store_lock(app, move |app| {
                granted_check(app, &pkg_id, &digest)?;
                let mut notes = load(app, &pkg_id, &project_id)?;
                if !notes.delete(&session, revision) {
                    return Ok(json!({"status": "conflict"}));
                }
                save(app, &pkg_id, &project_id, &json!(notes))?;
                Ok(json!({"status": "deleted"}))
            })
            .await
        }
        "notes.open" => {
            // A conversation with a note here, still in this project: never another project's.
            let session = input.as_str().ok_or(INVALID)?;
            let noted = load(app, id, &project)?.notes.iter().any(|note| note.session_id == session);
            if !noted {
                return Ok(json!({"opened": false}));
            }
            let here = match opencode::session_record_at(app, endpoint, session).await {
                Ok(record) => match record["location"]["directory"].as_str() {
                    Some(directory) => {
                        match crate::worktrees::ownership::resolve_checked(app, workspace, directory, true).await {
                            Ok(Some(target)) => {
                                crate::memory::identity::resolve(&target.directory).await.is_ok_and(|at| at == project)
                            }
                            _ => false,
                        }
                    }
                    None => false,
                },
                _ => false,
            };
            Ok(if here { json!({"opened": true, "sessionID": session}) } else { json!({"opened": false}) })
        }
        _ => Err(INVALID),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notes() -> Notes {
        Notes { version: 1, ..Notes::default() }
    }

    #[test]
    fn a_note_is_written_over_its_own_revision_only_and_revisions_never_come_back() {
        let mut file = notes();
        assert_eq!(file.set("s1", "T".into(), "Plan", 0, 10).0, json!({"status": "saved", "revision": 10}));
        let (stale, written) = file.set("s1", "T".into(), "Other", 0, 11);
        assert!(!written);
        assert_eq!(stale, json!({"status": "conflict", "note": {"text": "Plan", "revision": 10}}));
        // A clock behind the last revision still issues a greater one.
        assert_eq!(file.set("s1", "T".into(), "Plan 2", 10, 5).0["revision"], 11);
        assert_eq!(file.set("s1", "T".into(), "", 11, 12), (json!({"status": "saved", "revision": 0}), true));
        assert!(file.notes.is_empty());
        assert_eq!(file.set("s1", "T".into(), "Again", 0, 3).0["revision"], 12, "past the deleted note's");
        assert!(!file.delete("s1", 11));
        assert!(file.delete("s1", 12));
    }

    #[test]
    fn a_project_holds_at_most_its_notes_and_a_note_its_bytes() {
        let mut file = notes();
        assert_eq!(file.set("s", "T".into(), &"x".repeat(NOTE_BYTES + 1), 0, 1).0["status"], "too-large");
        for i in 0..NOTES {
            assert_eq!(file.set(&format!("s{i}"), "T".into(), "n", 0, 1).0["status"], "saved");
        }
        assert_eq!(file.set("one-more", "T".into(), "n", 0, 1).0["status"], "full");
        let revision = file.notes[0].revision;
        assert_eq!(file.set("s0", "T".into(), "edit", revision, 1).0["status"], "saved", "an existing note can change");
    }
}
