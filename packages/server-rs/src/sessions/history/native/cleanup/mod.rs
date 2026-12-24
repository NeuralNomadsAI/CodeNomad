//! What cleanup reads before it writes, as the plugin reads it: the preview of one answer
//! (`preview`, `planner.ts`), the plan of a prune (`planPrune`) and the history a trim removes
//! ([`trim`]), read only; then the writes behind [`gate`]: the technical prune ([`prune`]) and
//! the trim. The routes reach both through [`serve`].

mod audit;
mod gate;
#[cfg(test)]
mod gate_tests;
mod list;
mod prune;
#[cfg(test)]
mod prune_tests;
pub(crate) mod serve;
#[cfg(test)]
mod tests;
mod trim;
#[cfg(test)]
mod trim_tests;

use super::{
    js::{Js, canonical_object, mask_for_writing, unmask_lone_surrogates},
    media::{BlobSource, DiskBlobRead, MediaPlan, base64_len, is_hex64, media_sources, read_disk_blob, usable_storage},
    project::ReadError,
    search::Stored,
    storage::{MESSAGE_LIMIT, storage_directory},
    window_rows::{bytes_expr, parts_sql},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use rusqlite::{Connection, OptionalExtension, Statement, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    path::Path,
};

/// The plugin's `id` schema: 1 to 256 UTF-16 units.
fn is_id(value: &str) -> bool {
    (1..=256).contains(&value.encode_utf16().count())
}

/// The session a cleanup may touch: it must still be where the caller owns it.
pub(super) struct Target<'a> {
    pub(super) session: &'a str,
    pub(super) directory: &'a str,
    pub(super) project: &'a str,
}

/// A database opened for one read, in its snapshot.
pub(super) struct Source<'a> {
    pub(super) conn: &'a Connection,
    pub(super) split: bool,
    pub(super) blobs_dir: Option<&'a Path>,
    pub(super) cancelled: &'a dyn Fn() -> bool,
}

impl Source<'_> {
    fn failed(&self, cause: &'static str) -> ReadError {
        if (self.cancelled)() { ReadError::Cancelled } else { ReadError::Fallback(cause) }
    }
}

/// Why a message has no content to clean.
enum Unreadable {
    /// Not there, not an answer of this session, or larger than cleanup reads.
    Missing,
    TooLarge,
    Unsupported,
}

/// The reply of the plugin's `preview` RPC.
pub(super) fn preview(source: &Source<'_>, target: &Target<'_>, message_id: &str) -> Result<Value, ReadError> {
    with_answer(source, target, message_id, |answer| {
        let reason = match answer.map(content) {
            Ok(Some(parts)) => {
                let technical: Vec<Value> = technical(parts)
                    .map(|(index, kind, part)| json!({ "index": index, "type": kind, "bytes": written_len(part) }))
                    .collect();
                return json!({
                    "status": "preview", "revision": revision(parts.iter()), "liveMutation": true, "parts": technical
                });
            }
            Ok(None) => "not_deletable",
            Err(Unreadable::Unsupported) => "unsupported_storage",
            Err(Unreadable::Missing | Unreadable::TooLarge) => "unavailable",
        };
        json!({ "status": "blocked", "reason": reason })
    })
}

/// Which technical parts a prune removes.
pub(super) enum Selection<'a> {
    Indexes(&'a [usize]),
    All,
    /// Every `tool` or every `reasoning` part.
    Only(&'a str),
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Plan {
    /// Positions in the message's content, split parts first.
    pub(super) indexes: Vec<usize>,
    /// Revision of the content once they are gone.
    pub(super) revision: String,
}

/// `applyPruneInTransaction` up to its writes. `counts` are the tool and reasoning parts a batch
/// candidate expects. The inner `Err` is the plugin's `blocked` reason.
pub(super) fn plan(
    source: &Source<'_>,
    target: &Target<'_>,
    message_id: &str,
    expected: &str,
    selection: &Selection<'_>,
    counts: (Option<usize>, Option<usize>),
) -> Result<Result<Plan, &'static str>, ReadError> {
    with_answer(source, target, message_id, |answer| {
        let parts = match answer.map(content) {
            Ok(Some(parts)) => parts,
            Err(Unreadable::Unsupported) => return Err("unsupported_storage"),
            Ok(None) | Err(Unreadable::Missing | Unreadable::TooLarge) => return Err("not_deletable"),
        };
        let found: Vec<(usize, &str)> = technical(parts).map(|(index, kind, _)| (index, kind)).collect();
        if counts != (None, None) {
            let tools = found.iter().filter(|(_, kind)| *kind == "tool").count();
            if counts != (Some(tools), Some(found.len() - tools)) {
                return Err("conflict");
            }
        }
        let indexes: Vec<usize> = match selection {
            Selection::Indexes(indexes) => indexes.to_vec(),
            Selection::All => found.iter().map(|(index, _)| *index).collect(),
            Selection::Only(only) => found.iter().filter(|(_, kind)| kind == only).map(|(index, _)| *index).collect(),
        };
        if indexes.is_empty() {
            return Err("not_deletable");
        }
        if revision(parts.iter()) != expected {
            return Err("conflict");
        }
        let technical: HashSet<usize> = found.iter().map(|(index, _)| *index).collect();
        if indexes.iter().any(|index| !technical.contains(index)) {
            return Err("not_deletable");
        }
        let removed: HashSet<usize> = indexes.iter().copied().collect();
        // Refused by the plugin's request schema, `contract.ts`.
        if removed.len() != indexes.len() {
            return Err("not_deletable");
        }
        let kept = parts.iter().enumerate().filter(|(index, _)| !removed.contains(index)).map(|(_, part)| part);
        Ok(Plan { revision: revision(kept), indexes })
    })
}

/// Gives `then` an answer of the session as native reads return it (`readPruningPreview`).
fn with_answer<T>(
    source: &Source<'_>,
    target: &Target<'_>,
    message_id: &str,
    then: impl FnOnce(Result<&Js<'_>, Unreadable>) -> T,
) -> Result<T, ReadError> {
    with_stored(source, &mut source.answers()?, target, message_id, |stored| {
        let (mut message, bytes) = match stored {
            Ok(found) => found,
            Err(unreadable) => return Ok(then(Err(unreadable))),
        };
        Ok(match inline_media(source, &mut message, bytes)? {
            None => then(Ok(&message)),
            Some(unreadable) => then(Err(unreadable)),
        })
    })
}

/// The statements of [`with_stored`], prepared once for all the answers of one read.
struct Answers<'c> {
    row: Statement<'c>,
    parts: Option<Statement<'c>>,
}

impl<'c> Source<'c> {
    fn answers(&self) -> Result<Answers<'c>, ReadError> {
        let bytes = if self.split { bytes_expr(true) } else { "octet_length(raw.data)".into() };
        let sql = format!(
            "SELECT CASE WHEN octet_length(raw.data) <= {MESSAGE_LIMIT} THEN raw.data END, {bytes} \
             FROM session_message raw JOIN session_v2 s ON s.id=raw.session_id \
             WHERE raw.id=?1 AND raw.session_id=?2 AND raw.type='assistant' AND s.directory=?3 AND s.project_id=?4 \
             AND s.workspace_id IS NULL"
        );
        let row = self.conn.prepare(&sql).map_err(|_| self.failed("cleanup_row_query"))?;
        let parts = if self.split {
            Some(self.conn.prepare(&parts_sql()).map_err(|_| self.failed("cleanup_parts_prepare"))?)
        } else {
            None
        };
        Ok(Answers { row, parts })
    }
}

/// Gives `then` an answer of the session as it is stored, with its stored size.
fn with_stored<T>(
    source: &Source<'_>,
    answers: &mut Answers<'_>,
    target: &Target<'_>,
    message_id: &str,
    then: impl FnOnce(Result<(Js<'_>, i64), Unreadable>) -> Result<T, ReadError>,
) -> Result<T, ReadError> {
    let directory = storage_directory(target.directory);
    let row = answers
        .row
        .query_row(params![message_id, target.session, directory, target.project], |row| {
            Ok((row.get::<_, Option<String>>(0)?, row.get::<_, i64>(1)?))
        })
        .optional()
        .map_err(|_| source.failed("cleanup_row_query"))?;
    let Some((Some(data), bytes)) = row else {
        return then(Err(Unreadable::Missing));
    };
    if bytes > MESSAGE_LIMIT {
        return then(Err(Unreadable::Missing));
    }
    let stored = Stored::read(
        answers.parts.as_mut(),
        target.session,
        "assistant",
        message_id,
        &data,
        mask_for_writing,
        source.cancelled,
    )?;
    let Some(stored) = &stored else {
        return then(Err(Unreadable::Missing));
    };
    // The stored text is within `MESSAGE_LIMIT`, which bounds the parsed value: like the plugin,
    // cleanup refuses no message below it.
    let Some(message) = stored.value_within(source.conn, usize::MAX)? else {
        return then(Err(Unreadable::Missing));
    };
    then(Ok((message, bytes)))
}

/// The content of an answer that `previewContent` accepts.
fn content<'v, 'a>(message: &'v Js<'a>) -> Option<&'v [Js<'a>]> {
    let completed = message.get("time")?.get("completed")?;
    if !matches!(completed, Js::Num(at) if at.is_finite() && *at > 0.0) {
        return None;
    }
    let Js::Arr(content) = message.get("content")? else { return None };
    let cleanable = content.len() <= 100_001
        && content.iter().all(|part| match part.get("type").and_then(Js::str) {
            Some("text" | "reasoning") => true,
            Some("tool") => settled(part),
            _ => false,
        });
    cleanable.then_some(content.as_slice())
}

fn settled(tool: &Js<'_>) -> bool {
    matches!(tool.get("state").and_then(|state| state.get("status")).and_then(Js::str), Some("completed" | "error"))
}

/// The parts that are not text: position, type and value.
fn technical<'v, 'a>(content: &'v [Js<'a>]) -> impl Iterator<Item = (usize, &'v str, &'v Js<'a>)> {
    content.iter().enumerate().filter_map(|(index, part)| {
        let kind = part.get("type").and_then(Js::str)?;
        (kind != "text").then_some((index, kind, part))
    })
}

/// Byte length of `JSON.stringify(value)`.
fn written_len(value: &Js<'_>) -> usize {
    let mut out = String::new();
    value.stringify(&mut out);
    unmask_lone_surrogates(out).len()
}

/// `revision` of `planner.ts`: SHA-256 of the content as OpenCode projects it, keys sorted.
fn revision<'v, 'a: 'v>(content: impl Iterator<Item = &'v Js<'a>>) -> String {
    let mut out = String::from("[");
    for (at, part) in content.enumerate() {
        if at > 0 {
            out.push(',');
        }
        projected_part(part, &mut out);
    }
    out.push(']');
    hex(Sha256::digest(unmask_lone_surrogates(out).as_bytes()).as_slice())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

enum Field<'v, 'a> {
    Stored(&'v Js<'a>),
    Written(String),
}

/// A part with the names OpenCode gives those written before 2.1 (`SessionLegacy.part`).
fn projected_part(part: &Js<'_>, out: &mut String) {
    let Js::Obj(entries) = part else { return part.canonical(out) };
    let kind = part.get("type").and_then(Js::str);
    let mut fields: Vec<(&str, &Js<'_>)> = entries.iter().map(|(key, value)| (key.as_ref(), value)).collect();
    let renamed = match kind {
        Some("text" | "reasoning") => Some("state"),
        Some("tool") => Some("providerState"),
        _ => None,
    };
    if let Some(from) = renamed
        && let Some(value) = take(&mut fields, from)
        && !fields.iter().any(|(key, _)| *key == "native")
    {
        fields.push(("native", value));
    }
    // A result's native data merges into the tool's.
    let result = if kind == Some("tool") { take(&mut fields, "providerResultState") } else { None };
    let mut merged = None;
    if let Some(Js::Obj(result)) = result {
        let mut native: Vec<(&str, &Js<'_>)> = match take(&mut fields, "native") {
            Some(Js::Obj(native)) => native.iter().map(|(key, value)| (key.as_ref(), value)).collect(),
            _ => Vec::new(),
        };
        let replaced: HashSet<&str> = result.iter().map(|(key, _)| key.as_ref()).collect();
        native.retain(|(name, _)| !replaced.contains(name));
        native.extend(result.iter().map(|(key, value)| (key.as_ref(), value)));
        let mut written = String::new();
        canonical_object(native, &mut written, |value, out| value.canonical(out));
        merged = Some(written);
    }
    let mut fields: Vec<(&str, Field)> = fields.into_iter().map(|(key, value)| (key, Field::Stored(value))).collect();
    fields.extend(merged.map(|written| ("native", Field::Written(written))));
    canonical_object(fields, out, |field, out| match field {
        Field::Stored(value) => value.canonical(out),
        Field::Written(text) => out.push_str(text),
    });
}

fn take<'v, 'a>(fields: &mut Vec<(&str, &'v Js<'a>)>, name: &str) -> Option<&'v Js<'a>> {
    let at = fields.iter().position(|(key, _)| *key == name)?;
    Some(fields.remove(at).1)
}

fn field_mut<'v, 'a>(value: &'v mut Js<'a>, name: &str) -> Option<&'v mut Js<'a>> {
    match value {
        Js::Obj(entries) => entries.iter_mut().find(|(key, _)| key == name).map(|(_, value)| value),
        _ => None,
    }
}

/// The blob a tool's content item names.
fn file_ref(item: &Js<'_>) -> Option<(String, String)> {
    if item.get("type").and_then(Js::str) != Some("file") || !matches!(item.get("name"), None | Some(Js::Str(_))) {
        return None;
    }
    let hash = item.get("uri").and_then(Js::str)?.strip_prefix("media:").filter(|hash| is_hex64(hash))?;
    Some((hash.to_owned(), item.get("mime").and_then(Js::str)?.to_owned()))
}

/// The content items of the settled tools, where OpenCode stores media.
fn tool_items<'v, 'a>(message: &'v mut Js<'a>) -> impl Iterator<Item = &'v mut Js<'a>> {
    let content = match field_mut(message, "content") {
        Some(Js::Arr(content)) => content.as_mut_slice(),
        _ => &mut [],
    };
    content
        .iter_mut()
        .filter(|part| part.get("type").and_then(Js::str) == Some("tool") && settled(part))
        .filter_map(|part| match field_mut(part, "state").and_then(|state| field_mut(state, "content")) {
            Some(Js::Arr(items)) => Some(items),
            _ => None,
        })
        .flatten()
}

/// What OpenCode reads where the blob is gone.
fn unavailable<'a>(item: &Js<'_>, mime: &str) -> Js<'a> {
    let text = match item.get("name").and_then(Js::str) {
        Some(name) => format!("[media unavailable: {name} ({mime})]"),
        None => format!("[media unavailable: {mime}]"),
    };
    Js::Obj(vec![("type".into(), Js::Str("text".into())), ("text".into(), Js::Str(text.into()))])
}

/// `projectStoredMedia` for an answer: each media reference of a tool becomes what native reads
/// put there, within `MESSAGE_LIMIT`, which is checked before any blob is loaded.
fn inline_media(source: &Source<'_>, message: &mut Js<'_>, stored: i64) -> Result<Option<Unreadable>, ReadError> {
    if message.masked_key() {
        return Err(ReadError::Fallback("cleanup_surrogate_key"));
    }
    let limit = MESSAGE_LIMIT as usize;
    let mut bytes = written_len(message).max(usize::try_from(stored).unwrap_or(usize::MAX));
    let references: Vec<(String, String)> = tool_items(message).filter_map(|item| file_ref(item)).collect();
    if references.is_empty() {
        return Ok((bytes > limit).then_some(Unreadable::TooLarge));
    }
    let mut hashes: Vec<String> = references.into_iter().map(|(hash, _)| hash).collect();
    hashes.sort();
    hashes.dedup();
    let mut storage = None;
    let found = usable_storage(source.conn, source.blobs_dir, &mut storage, source.cancelled)
        .and_then(|storage| Ok((storage, media_sources(source.conn, storage, &hashes, source.cancelled)?)));
    let (storage, sources) = match found {
        Ok(found) => found,
        Err(MediaPlan::Unsupported) => return Ok(Some(Unreadable::Unsupported)),
        Err(MediaPlan::Fallback(cause)) => return Err(ReadError::Fallback(cause)),
        Err(_) => return Err(source.failed("cleanup_media")),
    };
    for item in tool_items(message) {
        let Some((hash, mime)) = file_ref(item) else { continue };
        let written = written_len(item);
        bytes = match sources.get(&hash) {
            Some(found) => {
                // The data URI replaces the reference; base64 is written as it is.
                let uri = item.get("uri").map_or(0, written_len);
                let prefix = written_len(&Js::Str(format!("data:{mime};base64,").into()));
                let data = base64_len(found.size()) as usize;
                bytes.saturating_add(prefix).saturating_add(data).saturating_sub(uri)
            }
            None => bytes.saturating_add(written_len(&unavailable(item, &mime))).saturating_sub(written),
        };
    }
    if bytes > limit {
        return Ok(Some(Unreadable::TooLarge));
    }
    let mut loaded = HashMap::new();
    for (hash, found) in &sources {
        let data = match found {
            BlobSource::Disk(size) => {
                let dir = storage.blobs_dir.as_deref().ok_or(ReadError::Fallback("blobs_dir_unavailable"))?;
                match read_disk_blob(dir, hash, *size) {
                    DiskBlobRead::Bytes(data) => Some(data),
                    DiskBlobRead::Missing => None,
                    DiskBlobRead::Fallback(cause) => return Err(ReadError::Fallback(cause)),
                }
            }
            BlobSource::Legacy(_) => source
                .conn
                .query_row("SELECT data FROM blob WHERE hash=?", [hash.as_str()], |row| row.get::<_, Vec<u8>>(0))
                .optional()
                .map_err(|_| source.failed("cleanup_blob_query"))?,
        };
        if let Some(data) = data {
            loaded.insert(hash.clone(), STANDARD.encode(data));
        }
    }
    for item in tool_items(message) {
        let Some((hash, mime)) = file_ref(item) else { continue };
        match loaded.get(&hash) {
            Some(base64) => {
                if let Some(uri) = field_mut(item, "uri") {
                    *uri = Js::Str(Cow::Owned(format!("data:{mime};base64,{base64}")));
                }
            }
            None => *item = unavailable(item, &mime),
        }
    }
    Ok(None)
}
