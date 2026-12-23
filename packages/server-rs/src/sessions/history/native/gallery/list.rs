//! One page of `listGalleryImages`, with the plugin's cursor so that either side can continue it.
use super::super::{
    media::{BlobStorage, MediaPlan, media_sources, usable_storage},
    project::ReadError,
    storage::MESSAGE_LIMIT,
    window_rows::bytes_expr,
};
use super::{
    Gallery, Reader,
    coverage::{Coverage, Notice, Preloaded},
    paths::cut_utf16,
    proof::{annotate, generation_state, key},
    summary::{Call, Image, Message},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use rusqlite::params_from_iter;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::rc::Rc;

const WINDOW_BYTES: i64 = 32 * 1024 * 1024;
const PAGE_ENTRIES: usize = 64;
const RESPONSE_LIMIT: usize = 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Cursor {
    binding: String,
    through: i64,
    sequence: i64,
    offset: usize,
}

/// `None` for what only the plugin's lenient decoder or schema can judge.
fn decode(token: &Value) -> Option<Cursor> {
    let bytes = URL_SAFE_NO_PAD.decode(token.as_str().filter(|token| token.len() <= 4096)?).ok()?;
    let cursor: Cursor = serde_json::from_slice(&bytes).ok()?;
    let valid = cursor.binding.len() == 64 && cursor.through >= 0 && cursor.sequence >= 0 && cursor.offset <= 100_000;
    valid.then_some(cursor)
}

/// `JSON.stringify(["images", scope, boundary])`, hashed.
fn binding(gallery: &Gallery<'_>) -> Result<String, ReadError> {
    let quoted = |value: &str| serde_json::to_string(value).map_err(|_| ReadError::Fallback("serialize_error"));
    let scope = format!(
        r#"["images",{{"directory":{},"projectID":{},"sessionID":{}}},{}]"#,
        quoted(gallery.directory)?,
        quoted(gallery.project_id)?,
        quoted(gallery.session_id)?,
        gallery.boundary.map(quoted).transpose()?.unwrap_or_else(|| "null".into())
    );
    Ok(format!("{:x}", Sha256::digest(scope.as_bytes())))
}

/// An entry of the page, in part, call and file order.
enum Item<'a> {
    Call(&'a Call),
    Image(&'a Image),
}

fn items(message: &Message) -> Vec<Item<'_>> {
    let calls = message.calls.iter().map(|call| Item::Call(call));
    let mut items: Vec<Item<'_>> = calls.chain(message.images.iter().map(Item::Image)).collect();
    items.sort_by_key(|item| match item {
        Item::Call(call) => (call.part, call.index, None),
        Item::Image(image) => (image.part, None, Some(image.index)),
    });
    items
}

/// `promptFields`
fn prompt_fields(entry: &mut Value, call: &Call, notice: Option<&Notice>) {
    if let Some((prompt, truncated)) = &call.prompt {
        entry["prompt"] = prompt.as_str().into();
        if *truncated {
            entry["promptTruncated"] = true.into();
        }
    }
    if let Some(model) = call.model.as_deref().or_else(|| notice.and_then(|notice| notice.model.as_deref())) {
        entry["model"] = cut_utf16(model, 256).into();
    }
}

impl Reader<'_> {
    /// The highest visible assistant or synthetic `seq`, which the next pages keep.
    fn through(&self) -> Result<i64, ReadError> {
        let sql = format!(
            "SELECT coalesce(max(seq),0) FROM session_message \
             WHERE session_id=? AND type IN ('assistant','synthetic'){}",
            self.gallery.before()
        );
        self.gallery
            .conn
            .query_row(&sql, params_from_iter(self.gallery.params(&[])), |row| row.get(0))
            .map_err(|_| self.gallery.failed("gallery_through"))
    }

    /// Whether prompts may show: the root conversation of the Design companion.
    fn companion(&self) -> Result<bool, ReadError> {
        let (root, metadata) = self
            .gallery
            .conn
            .query_row(
                "SELECT parent_id IS NULL, metadata FROM session_v2 WHERE id=?",
                [self.gallery.session_id],
                |row| Ok((row.get::<_, bool>(0)?, row.get::<_, Option<String>>(1)?)),
            )
            .map_err(|_| self.gallery.failed("gallery_session"))?;
        let metadata = metadata.and_then(|text| serde_json::from_str::<Value>(&text).ok());
        Ok(root && metadata.is_some_and(|metadata| metadata["codenomad.companion"] == "design"))
    }

    /// Leaves out the images whose blob is gone, as native reads show those as text.
    fn drop_missing(&self, message: &mut Message, storage: &mut Option<BlobStorage>) -> Result<(), ReadError> {
        if message.blobs.is_empty() {
            return Ok(());
        }
        let refused = |plan: MediaPlan| match plan {
            MediaPlan::Cancelled => ReadError::Cancelled,
            MediaPlan::Fallback(cause) => ReadError::Fallback(cause),
            _ => ReadError::Fallback("gallery_blob_storage"),
        };
        let Gallery { conn, blobs_dir, cancelled, .. } = self.gallery;
        let storage = usable_storage(conn, blobs_dir, storage, cancelled).map_err(refused)?;
        message.blobs.sort_unstable();
        message.blobs.dedup();
        let stored = media_sources(conn, storage, &message.blobs, cancelled).map_err(refused)?;
        message.images.retain(|image| image.blob.as_ref().is_none_or(|hash| stored.contains_key(hash)));
        Ok(())
    }

    fn describe(
        &self,
        coverage: &Coverage,
        message: &Message,
        item: &Item<'_>,
        prompts: bool,
    ) -> Result<Value, ReadError> {
        let session_id = self.gallery.session_id;
        let series = key(&[&message.id]);
        Ok(match item {
            Item::Call(call) => {
                let state = generation_state(coverage, call);
                let (part_id, job) = (&call.part_id, state.job.unwrap_or(""));
                let digest = match call.index {
                    Some(index) => format!("{part_id}\0{index}\0{job}"),
                    None => {
                        let job = call.job.as_deref().filter(|_| call.status == "completed").unwrap_or("");
                        format!("{part_id}\0{job}")
                    }
                };
                let (part, index) = (call.part.to_string(), call.index.map(|index| index.to_string()));
                let entry_key = match (state.job.filter(|job| !job.is_empty()), &index) {
                    (Some(job), _) => key(&[session_id, job]),
                    (None, Some(index)) => key(&[session_id, &message.id, &part, index]),
                    (None, None) => key(&[session_id, &message.id, &part]),
                };
                let digest = format!("{:x}", Sha256::digest(digest.as_bytes()));
                let mut target = json!({ "messageID": message.id, "part": call.part, "digest": digest });
                if let Some(index) = call.index {
                    target["call"] = index.into();
                }
                let mut entry = json!({
                    "kind": "generation", "target": target, "series": series, "time": call.times.operation(),
                    "key": entry_key, "tool": state.tool, "outcome": state.outcome,
                });
                if prompts {
                    prompt_fields(&mut entry, call, state.notice);
                }
                entry
            }
            Item::Image(image) => {
                let file = match &image.name {
                    Some(name) => self.paths.resolve(name)?,
                    None => None,
                };
                let inside = file.as_deref().filter(|file| self.paths.inside(file).is_some());
                let proof = annotate(coverage, &self.paths, session_id, message.seq, &image.times, file.as_deref())?;
                let mut entry = json!({
                    "kind": "image",
                    "target": {
                        "messageID": message.id, "part": image.part, "index": image.index, "digest": image.digest,
                    },
                    "series": series, "time": image.times.operation(),
                    "label": inside.map(|file| self.paths.label(file)), "mime": image.mime,
                    "origin": if proof.is_some() { "proven" } else { "unverifiable" },
                });
                if let Some(proof) = proof {
                    entry["generationKey"] = proof.key.into();
                    entry["parentKeys"] = proof.parents.into();
                    entry["otherRefs"] = proof.others.into();
                    if prompts {
                        prompt_fields(&mut entry, proof.call, Some(proof.notice));
                    }
                }
                entry
            }
        })
    }
}

/// The plugin's answer to `images` for `input`. A page reads at most `window` assistant messages:
/// 32, less only to compare page sizes.
pub(in super::super) fn read_gallery_images(
    gallery: Gallery<'_>,
    input: &Value,
    window: usize,
) -> Result<Value, ReadError> {
    let bound = binding(&gallery)?;
    let previous = match input.get("cursor") {
        Some(token) => Some(decode(token).ok_or(ReadError::Fallback("gallery_cursor"))?),
        None => None,
    };
    if previous.as_ref().is_some_and(|cursor| cursor.binding != bound) {
        return Ok(json!({ "status": "blocked", "reason": "conflict" }));
    }
    let mut reader = Reader::new(gallery)?;
    let prompts = input["prompts"] == true && reader.companion()?;
    let through = match &previous {
        Some(cursor) => cursor.through,
        None => reader.through()?,
    };
    let size = bytes_expr(reader.gallery.split);
    let tail = "AND seq<=? AND seq<=? ORDER BY seq DESC LIMIT ?";
    let top = previous.as_ref().map_or(through, |cursor| cursor.sequence);
    let rows = reader.assistants(&size, tail, &[through, top, window as i64])?;
    let (mut page, mut preloaded, mut blobs) = (Vec::new(), Preloaded::new(), None);
    let (mut examined, mut next) = (0, None);
    for stored in &rows {
        reader.gallery.check()?;
        if stored.bytes > MESSAGE_LIMIT {
            return Ok(json!({ "status": "blocked", "reason": "limit" }));
        }
        // A row the byte budget refuses is the continuation.
        if examined > 0 && examined + stored.bytes > WINDOW_BYTES {
            next = Some((stored.seq, 0));
            break;
        }
        examined += stored.bytes;
        let mut message = reader.load(stored)?;
        reader.drop_missing(&mut message, &mut blobs)?;
        let message = Rc::new(message);
        preloaded.insert(stored.id.clone(), message.clone());
        page.push(message);
    }
    let coverage = reader.coverage(page.first().map_or(0, |message| message.seq), through, &preloaded)?;
    let (mut entries, mut size) = (Vec::new(), 256);
    'page: for message in &page {
        let offset =
            previous.as_ref().filter(|cursor| cursor.sequence == message.seq).map_or(0, |cursor| cursor.offset);
        for (at, item) in items(message).iter().enumerate().skip(offset) {
            reader.gallery.check()?;
            if entries.len() == PAGE_ENTRIES {
                next = Some((message.seq, at));
                break 'page;
            }
            let entry = reader.describe(&coverage, message, item, prompts)?;
            let bytes = serde_json::to_vec(&entry).map_err(|_| ReadError::Fallback("serialize_error"))?.len() + 1;
            if size + bytes > RESPONSE_LIMIT {
                next = Some((message.seq, at));
                break 'page;
            }
            entries.push(entry);
            size += bytes;
        }
    }
    if next.is_none()
        && let Some(last) = rows.last()
    {
        let older = reader.assistants("0", "AND seq<? ORDER BY seq DESC LIMIT 1", &[last.seq])?;
        next = older.first().map(|older| (older.seq, 0));
    }
    let cursor = next.map(|(sequence, offset)| {
        URL_SAFE_NO_PAD
            .encode(format!(r#"{{"binding":"{bound}","through":{through},"sequence":{sequence},"offset":{offset}}}"#))
    });
    let mut answer = json!({ "status": "page", "cursor": cursor });
    // Moved in: `json!` would copy the prompts.
    answer["entries"] = entries.into();
    Ok(answer)
}
