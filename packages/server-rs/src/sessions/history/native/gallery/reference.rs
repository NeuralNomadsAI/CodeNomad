//! The plugin's `galleryImageReference` (`assets-gallery.ts`): the location-relative path of a gallery
//! image's file, given while the transcript proves who wrote it and nothing later may have.
use super::super::{
    gallery_image::{self, is_gallery_mime, is_mime, pinned, position, read_target},
    project::ReadError,
    storage::MESSAGE_LIMIT,
    window_rows::bytes_expr,
};
use super::{
    Gallery, Reader, Stored,
    coverage::{Coverage, Preloaded},
    proof::{annotate, generation_digest, generation_state, same_call, writes},
    summary::{Call, Message, summarize},
};
use rusqlite::{OptionalExtension, params_from_iter};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::rc::Rc;

/// The longest path the plugin's result schema lets through, in UTF-16 units.
const PATH_LIMIT: usize = 4096;

/// A generation target: its message, part, `toolCalls` place and digest.
struct Generation<'a> {
    message: &'a str,
    part: usize,
    call: Option<usize>,
    digest: &'a str,
}

/// `None` for what the plugin's input schema refuses.
fn generation_target(target: &Map<String, Value>) -> Option<Generation<'_>> {
    let call = match target.get("call") {
        Some(_) => Some(position(target, "call")?),
        None => None,
    };
    if target.len() != 3 + usize::from(call.is_some()) {
        return None;
    }
    let (message, part, digest) = pinned(target)?;
    Some(Generation { message, part, call, digest })
}

/// A proven file: the message naming it, when it was written and the coverage up to the snapshot.
struct Written {
    seq: i64,
    file: String,
    start: f64,
    later: Coverage,
}

/// `Err` is the reason the reference is refused.
type Checked<T> = Result<Result<T, &'static str>, ReadError>;

/// Whether the call may have run before `start`, an unknown time included.
fn may_precede(call: &Call, start: f64) -> bool {
    let ran = call.times.ran();
    ran.is_nan() || ran < start
}

/// Whether the call may have run since `start`, an unknown time included.
fn may_follow(call: &Call, start: f64) -> bool {
    let ran = call.times.ran();
    ran.is_nan() || ran >= start
}

impl Reader<'_> {
    /// The visible assistant row `id`.
    fn target(&self, id: &str) -> Checked<Stored> {
        let sql = format!(
            "SELECT seq, {} FROM session_message raw WHERE session_id=? AND type='assistant' AND id=?{}",
            bytes_expr(self.gallery.split),
            self.gallery.before()
        );
        let params = [self.gallery.session_id, id].into_iter().chain(self.gallery.boundary);
        let found = self
            .gallery
            .conn
            .query_row(&sql, params_from_iter(params), |row| {
                Ok(Stored { id: id.to_owned(), seq: row.get(0)?, bytes: row.get(1)? })
            })
            .optional()
            .map_err(|_| self.gallery.failed("gallery_target"))?;
        Ok(match found {
            None => Err("missing"),
            Some(stored) if stored.bytes > MESSAGE_LIMIT => Err("unverifiable"),
            Some(stored) => Ok(stored),
        })
    }

    /// The coverage proving what `message` holds, `later` being the one at the snapshot.
    fn around(&mut self, mut message: Message, through: i64, later: &Coverage) -> Result<Coverage, ReadError> {
        message.projectable = later.rows.iter().any(|row| row.seq == message.seq && row.projectable);
        let top = message.seq;
        let preloaded = Preloaded::from([(message.id.clone(), Rc::new(message))]);
        self.coverage(top, through, &preloaded, Some(later))
    }

    /// The file a proven `read` image names.
    fn written_file(&mut self, target: &gallery_image::Target<'_>, through: i64) -> Checked<Written> {
        let stored = match self.target(target.message)? {
            Ok(stored) => stored,
            Err(reason) => return Ok(Err(reason)),
        };
        let value = self.value(&stored)?;
        let tool = &value["content"][target.part];
        let file = &tool["state"]["content"][target.index];
        let (Some(uri), Some(mime)) = (file["uri"].as_str(), file["mime"].as_str()) else { return Ok(Err("changed")) };
        if tool["type"] != "tool"
            || file["type"] != "file"
            || !is_mime(mime)
            || format!("{:x}", Sha256::digest(uri.as_bytes())) != target.digest
        {
            return Ok(Err("changed"));
        }
        if tool["name"] != "read" || !is_gallery_mime(mime) {
            return Ok(Err("not-gallery"));
        }
        let mut message = summarize(&value, &stored.id, stored.seq, &self.paths)?;
        drop(value);
        self.drop_missing(&mut message, &mut None)?;
        let Some(image) = message.images.iter().find(|image| (image.part, image.index) == (target.part, target.index))
        else {
            return Ok(Err("missing"));
        };
        let times = image.times.clone();
        let file = match &image.name {
            Some(name) => self.paths.resolve(name).unwrap_or_default(),
            None => None,
        };
        let later = self.coverage(through, through, &Preloaded::new(), None)?;
        let coverage = self.around(message, through, &later)?;
        let session_id = self.gallery.session_id;
        let proven = annotate(&coverage, &self.paths, session_id, stored.seq, &times, file.as_deref())?.is_some();
        Ok(match (file, times.interval()) {
            (Some(file), Some((start, _))) if proven => Ok(Written { seq: stored.seq, file, start, later }),
            _ => Err("unverifiable"),
        })
    }

    /// The file a proven generation saved.
    fn written_generation(&mut self, target: &Generation<'_>, through: i64) -> Checked<Written> {
        let stored = match self.target(target.message)? {
            Ok(stored) => stored,
            Err(reason) => return Ok(Err(reason)),
        };
        let message = summarize(&self.value(&stored)?, &stored.id, stored.seq, &self.paths)?;
        let named = |call: &&Rc<Call>| (call.part, call.index) == (target.part, target.call);
        let Some(own) = message.calls.iter().find(named).cloned() else { return Ok(Err("changed")) };
        let later = self.coverage(through, through, &Preloaded::new(), None)?;
        let coverage = self.around(message, through, &later)?;
        let state = generation_state(&coverage, &own);
        if own.index.is_some() && state.job.is_none() {
            return Ok(Err("unverifiable"));
        }
        if generation_digest(&own, state.job) != target.digest {
            return Ok(Err("changed"));
        }
        let notice = state.notice.filter(|_| state.outcome == "completed");
        let Some((notice, file)) = notice.and_then(|notice| Some((notice, notice.file.as_deref()?))) else {
            return Ok(Err("unverifiable"));
        };
        let start = notice.time;
        let tied = coverage.notices.iter().any(|other| {
            Some(other.job.as_str()) != state.job && other.time == start && other.names(&self.paths, file)
        });
        let floor = coverage.floor_for(stored.seq);
        if tied || floor == i64::MAX {
            return Ok(Err("unverifiable"));
        }
        // Cancellation can be reported before a write settles: only a verified completion or error rules it out.
        let stem = self.paths.stem_of(file)?;
        let pending = |source: &Coverage, call: &Call| {
            !same_call(call, &own)
                && writes(call, &stem)
                && may_precede(call, start)
                && (!call.times.completed().is_finite()
                    || !matches!(generation_state(source, call).outcome, "completed" | "error"))
        };
        if coverage.calls.iter().any(|call| (floor..=stored.seq).contains(&call.seq) && pending(&coverage, call))
            || later.calls.iter().any(|call| call.seq > stored.seq && pending(&later, call))
        {
            return Ok(Err("unverifiable"));
        }
        Ok(Ok(Written { seq: stored.seq, file: file.to_owned(), start, later }))
    }

    /// The location-relative path of a proven file that nothing later may have written.
    fn reference(&self, written: &Written) -> Checked<String> {
        let Written { seq, ref file, start, ref later } = *written;
        let Some(path) = self.paths.inside(file) else { return Ok(Err("outside")) };
        // A later call that may write any file leaves the reference unverifiable; one to this file changed it.
        let since = || later.calls.iter().filter(move |call| call.seq >= seq && may_follow(call, start));
        if later.floor > seq
            || later.capped
            || later.undecoded.iter().any(|&(_, time)| time >= start)
            || since().any(|call| call.stem.is_none())
        {
            return Ok(Err("unverifiable"));
        }
        let stem = self.paths.stem_of(file)?;
        if since().any(|call| writes(call, &stem))
            || later.notices.iter().any(|notice| notice.time > start && notice.names(&self.paths, file))
        {
            return Ok(Err("changed"));
        }
        let path = if cfg!(windows) { path.replace('\\', "/") } else { path };
        if path.encode_utf16().count() > PATH_LIMIT {
            return Err(ReadError::Fallback("gallery_path_length"));
        }
        Ok(Ok(path))
    }
}

/// The plugin's answer to `imageReference` for `input`.
pub(in super::super) fn read_gallery_reference(gallery: Gallery<'_>, input: &Value) -> Result<Value, ReadError> {
    let invalid = || ReadError::Fallback("gallery_reference_input");
    let target = input["target"].as_object().ok_or_else(invalid)?;
    let mut reader = Reader::new(gallery)?;
    let through = reader.through()?;
    let written = if target.contains_key("index") {
        reader.written_file(&read_target(input).ok_or_else(invalid)?, through)?
    } else {
        reader.written_generation(&generation_target(target).ok_or_else(invalid)?, through)?
    };
    let path = match written {
        Ok(written) => reader.reference(&written)?,
        Err(reason) => Err(reason),
    };
    Ok(match path {
        Ok(path) => json!({ "status": "path", "path": path }),
        Err(reason) => json!({ "status": "refused", "reason": reason }),
    })
}
