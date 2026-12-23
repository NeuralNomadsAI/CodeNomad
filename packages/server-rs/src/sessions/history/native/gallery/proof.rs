//! Which generation wrote a file that was read, and how a generation ended, as
//! `assets-gallery-proof.ts` proves them. Any ambiguity proves nothing.
use super::super::project::ReadError;
use super::{
    coverage::{Coverage, LOOKBACK_BYTES, LOOKBACK_MESSAGES, Notice},
    paths::Paths,
    summary::{Call, Times},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use sha2::{Digest, Sha256};
use std::{collections::HashSet, rc::Rc};

/// `key`: 22 base64url characters of the SHA-256 of the values.
pub(super) fn key(values: &[&str]) -> String {
    let mut key = URL_SAFE_NO_PAD.encode(Sha256::digest(values.join("\0")));
    key.truncate(22);
    key
}

/// `generationDigest`: what a target pins of its call, `job` being the one the proof found.
pub(super) fn generation_digest(call: &Call, job: Option<&str>) -> String {
    let part_id = &call.part_id;
    let pinned = match call.index {
        Some(index) => format!("{part_id}\0{index}\0{}", job.unwrap_or("")),
        None => {
            let job = call.job.as_deref().filter(|_| call.status == "completed").unwrap_or("");
            format!("{part_id}\0{job}")
        }
    };
    format!("{:x}", Sha256::digest(pinned.as_bytes()))
}

/// Whether the call may write `stem`.
pub(super) fn writes(call: &Call, stem: &str) -> bool {
    call.stem.as_deref().is_none_or(|own| own == stem)
}

pub(super) fn same_call(a: &Call, b: &Call) -> bool {
    (a.seq, a.part, a.index) == (b.seq, b.part, b.index)
}

/// The writer can precede its notice by 32 assistant messages: the lowest `seq` that walking back
/// from the notice through them reaches.
fn notice_floor(coverage: &Coverage, notice: i64) -> i64 {
    if notice >= coverage.first_unseen {
        return i64::MAX;
    }
    let mut bytes = 0;
    for (count, row) in coverage.rows.iter().filter(|row| row.seq < notice).enumerate() {
        if count >= LOOKBACK_MESSAGES || bytes + row.bytes > LOOKBACK_BYTES {
            return row.seq;
        }
        bytes += row.bytes;
    }
    if coverage.floor == 0 { 0 } else { i64::MAX }
}

/// The one notice of a completed Code Mode call, by its file's stem and the calls writing it in turn.
fn match_notice<'a>(coverage: &'a Coverage, call: &Call) -> Option<&'a Notice> {
    let stem = call.stem.as_deref()?;
    let ran = call.times.ran();
    let floor = coverage.floor_for(call.seq);
    if call.index.is_none() || call.status != "completed" || !ran.is_finite() || floor == i64::MAX || coverage.capped {
        return None;
    }
    if coverage.undecoded.iter().any(|&(_, time)| time >= ran) {
        return None;
    }
    let notices: Vec<&Notice> = coverage.notices.iter().filter(|notice| notice.stem.as_deref() == Some(stem)).collect();
    let first = notices.iter().find(|notice| notice.seq >= call.seq && notice.time > ran)?;
    let earliest = notice_floor(coverage, first.seq);
    if earliest > call.seq {
        return None;
    }
    let range = floor.min(earliest)..=notices.last()?.seq;
    let scoped = || coverage.calls.iter().map(Rc::as_ref).filter(|other| range.contains(&other.seq));
    // A direct call without a job ID that could write this file breaks uniqueness.
    if scoped().any(|other| other.index.is_none() && other.job.is_none() && writes(other, stem)) {
        return None;
    }
    let mut competitors: Vec<&Call> =
        scoped().filter(|other| other.index.is_some() && other.status != "error" && writes(other, stem)).collect();
    if competitors.iter().any(|other| other.stem.is_none() || !other.times.ran().is_finite()) {
        return None;
    }
    competitors.sort_by(|a, b| a.times.ran().total_cmp(&b.times.ran()));
    if competitors.windows(2).any(|pair| pair[0].times.ran() == pair[1].times.ran()) {
        return None;
    }
    let index = competitors.iter().position(|other| same_call(other, call))?;
    let direct: HashSet<&str> =
        coverage.calls.iter().filter(|other| other.index.is_none()).filter_map(|other| other.job.as_deref()).collect();
    // Every earlier call to the file must have settled before the next one started.
    for (at, current) in competitors.iter().enumerate().take(index + 1) {
        let start = current.times.ran();
        let end = competitors.get(at + 1).map_or(f64::INFINITY, |next| next.times.ran());
        let mut matched = notices
            .iter()
            .filter(|notice| !direct.contains(notice.job.as_str()) && notice.time > start && notice.time < end);
        let (Some(&found), None) = (matched.next(), matched.next()) else { return None };
        if crate::shared::js_trim(&found.job).is_empty()
            || found.seq < current.seq
            || notice_floor(coverage, found.seq) > current.seq
            || coverage.notices.iter().any(|other| !std::ptr::eq(other, found) && other.job == found.job)
            || coverage.rows.iter().any(|row| row.seq > current.seq && row.seq < found.seq && !row.projectable)
        {
            return None;
        }
        if at == index {
            return Some(found);
        }
    }
    None
}

/// The native state of a call, and the outcome its one notice gives.
pub(super) struct State<'a> {
    pub(super) tool: &'static str,
    pub(super) outcome: &'static str,
    pub(super) job: Option<&'a str>,
    pub(super) notice: Option<&'a Notice>,
}

fn outcome(notice: &Notice) -> &'static str {
    match notice.state.as_deref() {
        Some("completed") => "completed",
        Some("error") => "error",
        Some("cancelled") => "cancelled",
        _ => "unknown",
    }
}

/// `generationState`
pub(super) fn generation_state<'a>(coverage: &'a Coverage, call: &'a Call) -> State<'a> {
    let state = |tool, outcome| State { tool, outcome, job: None, notice: None };
    if call.status != "completed" {
        return state(call.status, "none");
    }
    let (job, found) = if call.index.is_none() {
        let Some(job) = call.job.as_deref() else { return state("unknown", "none") };
        if coverage.calls.iter().any(|other| other.job.as_deref() == Some(job) && !same_call(other, call)) {
            return state(call.status, "unknown");
        }
        let mut own = coverage.notices.iter().filter(|notice| notice.job == job);
        let ran = call.times.ran();
        // An undecodable row created at or after the call started may be another notice of this job.
        let hidden = !ran.is_finite() || coverage.undecoded.iter().any(|&(_, time)| time >= ran);
        let found = match (own.next(), own.next()) {
            (Some(notice), None) if !coverage.capped && !hidden => Some(notice),
            _ => None,
        };
        (job, found)
    } else {
        let Some(notice) = match_notice(coverage, call) else { return state(call.status, "unknown") };
        (notice.job.as_str(), Some(notice))
    };
    let outcome = found.map_or("unknown", outcome);
    State { tool: call.status, outcome, job: Some(job), notice: found.filter(|_| outcome != "unknown") }
}

/// The single write of `file` provably finished before `span` starts, with no other possible write
/// until it ends: the call, its job and its notice.
fn prove_writer<'a>(
    coverage: &'a Coverage,
    paths: &Paths,
    file: &str,
    span: Option<(f64, f64)>,
    upto: i64,
    floor: i64,
) -> Result<Option<(&'a Call, &'a str, &'a Notice)>, ReadError> {
    let Some((begin, end)) = span else { return Ok(None) };
    if floor > upto || coverage.capped {
        return Ok(None);
    }
    // An undecodable notice that may precede the end of the interval is relevant, whatever its job.
    if coverage.undecoded.iter().any(|&(seq, time)| seq >= floor && time <= end) {
        return Ok(None);
    }
    let stem = paths.stem_of(file)?;
    // A failed job's notice comes once its run has settled: that call is out of the way when the notice
    // precedes the remaining writer's start. A cancelled job's notice can precede the end of a write.
    let (mut writers, mut failed) = (Vec::new(), Vec::new());
    for call in coverage.calls.iter().map(Rc::as_ref) {
        let ran = call.times.ran();
        if call.seq < floor || call.seq > upto || !writes(call, &stem) || ran > end {
            continue;
        }
        let state = generation_state(coverage, call);
        if state.outcome == "error" {
            failed.push(state.notice.map_or(f64::NAN, |notice| notice.time));
        } else {
            writers.push(call);
        }
    }
    let [writer] = writers[..] else { return Ok(None) };
    let state = generation_state(coverage, writer);
    let ran = writer.times.ran();
    let Some(job) = state.job else { return Ok(None) };
    if state.tool != "completed" || !ran.is_finite() || ran >= begin {
        return Ok(None);
    }
    if failed.iter().any(|&time| time.is_nan() || time >= ran) {
        return Ok(None);
    }
    let mut own = coverage.notices.iter().filter(|notice| notice.job == job);
    let (Some(notice), None) = (own.next(), own.next()) else { return Ok(None) };
    let file = paths.norm(file)?;
    let named = notice.names(paths, &file);
    if notice.state.as_deref() != Some("completed") || !named || notice.time >= begin || ran >= notice.time {
        return Ok(None);
    }
    // Another delivered write of the file between ours and the end of the interval; ties overlap.
    let overlapped = coverage
        .notices
        .iter()
        .any(|other| other.job != job && other.names(paths, &file) && other.time >= notice.time && other.time <= end);
    Ok((!overlapped).then_some((writer, job, notice)))
}

/// The references proven per generation, the rest counting as `others`: far more than a generation
/// takes, and few enough that an entry always fits a page, so the cursor always moves.
const REFERENCES: usize = 64;

/// What a proven read image knows of the generation that wrote it.
pub(super) struct Proof<'a> {
    pub(super) key: String,
    pub(super) parents: Vec<String>,
    pub(super) others: usize,
    pub(super) call: &'a Call,
    pub(super) notice: &'a Notice,
}

/// `annotate`: the generation behind the `file` a `read` part returned, its parents proven by the
/// same rule over the generation's own interval.
pub(super) fn annotate<'a>(
    coverage: &'a Coverage,
    paths: &Paths,
    session_id: &str,
    seq: i64,
    read: &Times,
    file: Option<&str>,
) -> Result<Option<Proof<'a>>, ReadError> {
    let floor = coverage.floor_for(seq);
    let Some(file) = file else { return Ok(None) };
    let Some((call, job, notice)) = prove_writer(coverage, paths, file, read.interval(), seq, floor)? else {
        return Ok(None);
    };
    let (mut parents, mut others) = (Vec::new(), call.refs.len().saturating_sub(REFERENCES));
    for reference in call.refs.iter().take(REFERENCES) {
        let parent = match reference {
            Some(name) => paths.resolve(name)?,
            None => None,
        };
        let writer = match parent {
            Some(parent) => prove_writer(coverage, paths, &parent, call.times.interval(), call.seq, floor)?,
            None => None,
        };
        match writer {
            Some((_, job, _)) => parents.push(key(&[session_id, job])),
            None => others += 1,
        }
    }
    Ok(Some(Proof { key: key(&[session_id, job]), parents, others, call, notice }))
}
