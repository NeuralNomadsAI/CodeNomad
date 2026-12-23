//! The plugin's `listGalleryImages` and `galleryImageReference` (`assets-gallery.ts`): one session's
//! image reads and generations, with what the transcript alone proves about them
//! (`assets-gallery-proof.ts`).
//! One message is parsed at a time, and only what the proof reads of it is kept.
mod coverage;
mod list;
mod paths;
mod proof;
mod reference;
mod summary;

pub(super) use list::read_gallery_images;
pub(super) use reference::read_gallery_reference;

use super::{
    media::check_and_normalize_json,
    project::ReadError,
    storage::BEFORE_REVERT,
    window_rows::{MAX_MSG_DOM_BYTES, ReconstructOutcome, SelectedRow, parts_sql, reconstruct_row_json},
};
use paths::Paths;
use rusqlite::{Connection, Statement, params_from_iter, types::Value as Sql};
use serde_json::Value;
use std::path::Path;
use summary::Message;

/// The assistant messages a page reads.
pub(super) const WINDOW_MESSAGES: usize = 32;
/// The largest notice row decoded, and the largest projection of a message's image calls.
const NOTICE_ROW_LIMIT: i64 = 64 * 1024;

/// The length of the JSON the plugin's `pairingQuery` builds for one tool part `p`.
const PROJECTED_BYTES: &str = "octet_length(json_object('type','tool','name',p.value->'$.name',\
    'time',json_object('ran',p.value->'$.time.ran'),'state',json_object('status',p.value->'$.state.status',\
    'metadata',json_object('jobID',p.value->'$.state.metadata.jobID','path',p.value->'$.state.metadata.path',\
    'toolCalls',json((SELECT json_group_array(json_object('tool',c.value->'$.tool','status',c.value->'$.status',\
    'input',json_object('path',c.value->'$.input.path'))) FROM json_each(\
    CASE WHEN json_type(p.value,'$.state.metadata.toolCalls')='array' THEN p.value END,'$.state.metadata.toolCalls') c \
    WHERE c.type='object' AND json_extract(c.value,'$.tool') IN ('generate_image','experimental_image_generate')))))))";
/// The tool parts that projection keeps.
const PROJECTED: &str = "json_extract(p.value,'$.type')='tool' \
    AND json_extract(p.value,'$.name') IN ('execute','generate_image','experimental_image_generate')";

/// The session whose gallery is read, on one snapshot.
pub(super) struct Gallery<'a> {
    pub(super) conn: &'a Connection,
    pub(super) split: bool,
    pub(super) blobs_dir: Option<&'a Path>,
    pub(super) session_id: &'a str,
    pub(super) project_id: &'a str,
    pub(super) directory: &'a str,
    /// The message ID a staged undo starts at.
    pub(super) boundary: Option<&'a str>,
    pub(super) cancelled: &'a dyn Fn() -> bool,
}

impl Gallery<'_> {
    fn failed(&self, cause: &'static str) -> ReadError {
        if (self.cancelled)() { ReadError::Cancelled } else { ReadError::Fallback(cause) }
    }

    fn check(&self) -> Result<(), ReadError> {
        if (self.cancelled)() { Err(ReadError::Cancelled) } else { Ok(()) }
    }

    fn before(&self) -> &'static str {
        if self.boundary.is_some() { BEFORE_REVERT } else { "" }
    }

    /// The parameters of `session_id=?`, the undo boundary and `values`, in that order.
    fn params(&self, values: &[i64]) -> Vec<Sql> {
        let mut params = vec![Sql::from(self.session_id.to_owned())];
        params.extend(self.boundary.map(|id| Sql::from(id.to_owned())));
        params.extend(values.iter().map(|&value| Sql::from(value)));
        params
    }
}

/// One assistant row and its stored size.
struct Stored {
    id: String,
    seq: i64,
    bytes: i64,
}

struct Reader<'a> {
    gallery: Gallery<'a>,
    paths: Paths,
    raw: Statement<'a>,
    parts: Option<Statement<'a>>,
}

impl<'a> Reader<'a> {
    fn new(gallery: Gallery<'a>) -> Result<Self, ReadError> {
        let paths = Paths::new(gallery.directory, cfg!(windows))?;
        let conn = gallery.conn;
        let raw = conn
            .prepare(
                "SELECT CASE WHEN octet_length(data) <= 16777216 THEN data END \
                 FROM session_message WHERE +session_id=? AND id=?",
            )
            .map_err(|_| gallery.failed("gallery_raw_prepare"))?;
        let parts = if gallery.split {
            Some(conn.prepare(&parts_sql()).map_err(|_| gallery.failed("gallery_parts_prepare"))?)
        } else {
            None
        };
        Ok(Self { gallery, paths, raw, parts })
    }

    /// The visible assistant rows that `tail` selects, with the size `size` measures.
    fn assistants(&self, size: &str, tail: &str, values: &[i64]) -> Result<Vec<Stored>, ReadError> {
        let sql = format!(
            "SELECT id, seq, {size} FROM session_message raw WHERE session_id=? AND type='assistant'{} {tail}",
            self.gallery.before()
        );
        let failed = |_| self.gallery.failed("gallery_rows");
        let mut statement = self.gallery.conn.prepare(&sql).map_err(failed)?;
        let rows = statement
            .query_map(params_from_iter(self.gallery.params(values)), |row| {
                Ok(Stored { id: row.get(0)?, seq: row.get(1)?, bytes: row.get(2)? })
            })
            .map_err(failed)?;
        rows.collect::<Result<_, _>>().map_err(failed)
    }

    /// One stored assistant message, split parts included.
    fn value(&mut self, stored: &Stored) -> Result<Value, ReadError> {
        let row = SelectedRow { id: stored.id.clone(), kind: "assistant".into(), seq: stored.seq, bytes: stored.bytes };
        let mut value = match reconstruct_row_json(
            self.gallery.conn,
            self.gallery.session_id,
            &row,
            self.gallery.split,
            &mut self.raw,
            &mut self.parts,
            MAX_MSG_DOM_BYTES,
            self.gallery.cancelled,
        ) {
            ReconstructOutcome::Ok { value, .. } => value,
            ReconstructOutcome::Conflict => return Err(ReadError::Fallback("gallery_conflict")),
            ReconstructOutcome::Cancelled => return Err(ReadError::Cancelled),
            ReconstructOutcome::Fallback(cause) => return Err(ReadError::Fallback(cause)),
        };
        // The numbers are written back as JavaScript writes them.
        check_and_normalize_json(&mut value).map_err(ReadError::Fallback)?;
        Ok(value)
    }

    /// The message reduced to what the gallery reads of it.
    fn load(&mut self, stored: &Stored) -> Result<Message, ReadError> {
        let mut message = summary::summarize(&self.value(stored)?, &stored.id, stored.seq, &self.paths)?;
        message.projectable = message.projectable || self.projectable(&stored.id)?;
        Ok(message)
    }

    /// Whether the plugin's projection of the message's image calls fits one notice row. Its JSON is
    /// measured part by part, the inline ones and the split ones.
    fn projectable(&self, id: &str) -> Result<bool, ReadError> {
        let inline = format!(
            "SELECT {PROJECTED_BYTES} FROM session_message raw, json_each(raw.data,'$.content') p \
             WHERE raw.id=?1 AND p.type='object' AND {PROJECTED}"
        );
        let split = format!(
            "SELECT {PROJECTED_BYTES} FROM (SELECT data AS value FROM session_part WHERE message_id=?1) p \
             WHERE {PROJECTED}"
        );
        let failed = |_| self.gallery.failed("gallery_projection");
        let (mut parts, mut bytes) = (0i64, 0i64);
        for sql in [Some(inline), self.gallery.split.then_some(split)].into_iter().flatten() {
            let mut statement = self.gallery.conn.prepare(&sql).map_err(failed)?;
            let mut rows = statement.query([id]).map_err(failed)?;
            while let Some(row) = rows.next().map_err(failed)? {
                bytes += row.get::<_, i64>(0).map_err(failed)?;
                parts += 1;
            }
        }
        // The brackets and the commas of the array around them.
        let projected = if parts == 0 { 2 } else { bytes + parts + 1 };
        Ok(projected <= NOTICE_ROW_LIMIT)
    }
}
