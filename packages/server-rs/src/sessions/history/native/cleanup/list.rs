//! The answers a prune of a whole session can clean: a page of `queryHistoryPage`
//! (`history-store.ts`) for `purpose: "prune"`, undone messages included.
use super::{
    super::{js::Js, project::ReadError, storage::storage_directory},
    Answers, Source, Target, content, inline_media, revision, with_stored,
};
use rusqlite::params;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

/// Candidates a page lists at most, as the route's contract allows.
const CANDIDATES: usize = 1024;
/// Their bytes at most: the client reads 256 KiB of a reply, directory and cursor included.
const BYTES: usize = 192 * 1024;
/// How long a page reads: it holds one of the two read slots.
const SLICE: Duration = Duration::from_millis(500);

enum Answer {
    /// Nothing to clean.
    Clean,
    Skipped,
    Cleanable(String),
}

/// Answer `id`, with its tool and reasoning parts counted in `found`.
fn answer(
    source: &Source<'_>,
    answers: &mut Answers<'_>,
    target: &Target<'_>,
    id: &str,
    found: &mut (u64, u64),
) -> Result<Answer, ReadError> {
    with_stored(source, answers, target, id, |stored| {
        let Ok((mut message, bytes)) = stored else { return Ok(Answer::Skipped) };
        let Some(Js::Arr(parts)) = message.get("content") else { return Ok(Answer::Skipped) };
        let count = |kind| parts.iter().filter(|part| part.get("type").and_then(Js::str) == Some(kind)).count() as u64;
        *found = (count("tool"), count("reasoning"));
        if *found == (0, 0) {
            return Ok(Answer::Clean);
        }
        if inline_media(source, &mut message, bytes)?.is_some() {
            return Ok(Answer::Skipped);
        }
        Ok(content(&message).map_or(Answer::Skipped, |parts| Answer::Cleanable(revision(parts.iter()))))
    })
}

/// The page after `token`. Rows are walked by `seq`, which the session's index holds in order, so
/// that a page starts at its cursor without sorting. The walk ends at the last row the first page
/// saw, so that a reply in progress does not extend it.
pub(super) fn page(source: &Source<'_>, target: &Target<'_>, token: Option<&str>) -> Result<Value, ReadError> {
    let rows = "FROM session_message raw JOIN session_v2 s ON s.id=raw.session_id \
                WHERE raw.session_id=?1 AND raw.type='assistant' AND s.directory=?2 AND s.project_id=?3 \
                AND s.workspace_id IS NULL";
    let directory = storage_directory(target.directory);
    let (mut after, through): (i64, i64) = match token {
        Some(token) => token
            .split_once(':')
            .and_then(|(after, through)| Some((after.parse().ok()?, through.parse().ok()?)))
            .ok_or(ReadError::Fallback("cleanup_cursor"))?,
        None => {
            let sql = format!("SELECT coalesce(max(raw.seq),0) {rows}");
            let through = source
                .conn
                .query_row(&sql, params![target.session, directory, target.project], |row| row.get(0))
                .map_err(|_| source.failed("cleanup_horizon"))?;
            (i64::MIN, through)
        }
    };
    let sql = format!("SELECT raw.seq, raw.id {rows} AND raw.seq > ?4 AND raw.seq <= ?5 ORDER BY raw.seq");
    let mut answers = source.answers()?;
    let mut statement = source.conn.prepare(&sql).map_err(|_| source.failed("cleanup_list_prepare"))?;
    let mut listed = statement
        .query(params![target.session, directory, target.project, after, through])
        .map_err(|_| source.failed("cleanup_list_query"))?;
    let started = Instant::now();
    let (mut scanned, mut tools, mut reasoning, mut skipped, mut bytes) = (0u64, 0u64, 0u64, 0u64, 0);
    let mut candidates = Vec::new();
    let mut more = false;
    while let Some(row) = listed.next().map_err(|_| source.failed("cleanup_list_step"))? {
        if (source.cancelled)() {
            return Err(ReadError::Cancelled);
        }
        if candidates.len() == CANDIDATES || bytes >= BYTES || (scanned > 0 && started.elapsed() >= SLICE) {
            more = true;
            break;
        }
        after = row.get(0).map_err(|_| source.failed("cleanup_list_column"))?;
        let id: String = row.get(1).map_err(|_| source.failed("cleanup_list_column"))?;
        scanned += 1;
        let mut found = (0, 0);
        let read = answer(source, &mut answers, target, &id, &mut found);
        tools += found.0;
        reasoning += found.1;
        match read {
            Ok(Answer::Clean) => {}
            Ok(Answer::Cleanable(revision)) => {
                let candidate =
                    json!({ "messageID": id, "revision": revision, "toolCount": found.0, "reasoningCount": found.1 });
                bytes += candidate.to_string().len();
                candidates.push(candidate);
            }
            Err(ReadError::Cancelled) => return Err(ReadError::Cancelled),
            // As the plugin, an answer that cannot be read does not end the walk.
            Ok(Answer::Skipped) | Err(ReadError::Fallback(_)) => skipped += 1,
        }
    }
    let sessions: Vec<Value> = (scanned > 0)
        .then(|| {
            json!({ "sessionID": target.session, "directory": directory, "scanned": scanned,
                "tools": tools, "reasoning": reasoning, "skipped": skipped })
        })
        .into_iter()
        .collect();
    Ok(json!({
        "status": "page", "scanned": scanned, "tools": tools, "reasoning": reasoning, "skipped": skipped,
        "hits": [], "candidates": candidates, "cursor": more.then(|| format!("{after}:{through}")),
        "sessions": sessions,
    }))
}
