//! Event deduplication and resident/page row reconciliation helpers.
use crate::{
    content::{Part, TextProvenance},
    history,
    inbox::QueuedPrompt,
};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet, VecDeque, hash_map::DefaultHasher},
    hash::Hasher,
    sync::Arc,
};

const SEEN_LIMIT: usize = 256;

pub(crate) struct Seen {
    order: VecDeque<(u64, u64)>,
    index: HashSet<(u64, u64)>,
}

impl Seen {
    pub(crate) fn new() -> Self {
        Self {
            order: VecDeque::with_capacity(SEEN_LIMIT),
            index: HashSet::with_capacity(SEEN_LIMIT),
        }
    }

    pub(in crate::recovery) fn clear(&mut self) {
        self.order.clear();
        self.index.clear();
    }

    pub(crate) fn insert(&mut self, event: &Value) -> bool {
        let key = event_digest(event);
        if self.index.contains(&key) {
            return false;
        }
        if self.order.len() == SEEN_LIMIT
            && let Some(oldest) = self.order.pop_front()
        {
            self.index.remove(&oldest);
        }
        self.index.insert(key);
        self.order.push_back(key);
        true
    }
}

struct DualHasher {
    lo: DefaultHasher,
    hi: DefaultHasher,
}

impl DualHasher {
    fn new() -> Self {
        let mut lo = DefaultHasher::new();
        let mut hi = DefaultHasher::new();
        lo.write_u64(0x9e37_79b9_7f4a_7c15);
        hi.write_u64(0xbf58_476d_1ce4_e5b9);
        Self { lo, hi }
    }

    fn write_u8(&mut self, v: u8) {
        self.lo.write_u8(v);
        self.hi.write_u8(v ^ 0xa5);
    }

    fn write_u64(&mut self, v: u64) {
        self.lo.write_u64(v);
        self.hi.write_u64(v.rotate_left(17));
    }

    fn write_bytes(&mut self, bytes: &[u8]) {
        self.lo.write(bytes);
        self.hi.write(bytes);
    }

    fn finish(self) -> (u64, u64) {
        (self.lo.finish(), self.hi.finish())
    }
}

fn event_digest(event: &Value) -> (u64, u64) {
    let mut hasher = DualHasher::new();
    hash_json_value(event, &mut hasher);
    hasher.finish()
}

fn hash_json_value(value: &Value, hasher: &mut DualHasher) {
    match value {
        Value::Null => hasher.write_u8(0),
        Value::Bool(b) => {
            hasher.write_u8(1);
            hasher.write_u8(u8::from(*b));
        }
        Value::Number(n) => {
            hasher.write_u8(2);
            if let Some(u) = n.as_u64() {
                hasher.write_u8(0);
                hasher.write_u64(u);
            } else if let Some(i) = n.as_i64() {
                hasher.write_u8(1);
                hasher.write_u64(i as u64);
            } else if let Some(f) = n.as_f64() {
                hasher.write_u8(2);
                hasher.write_u64(f.to_bits());
            } else {
                hasher.write_u8(3);
            }
        }
        Value::String(s) => {
            hasher.write_u8(3);
            hasher.write_u64(s.len() as u64);
            hasher.write_bytes(s.as_bytes());
        }
        Value::Array(items) => {
            hasher.write_u8(4);
            hasher.write_u64(items.len() as u64);
            for item in items {
                hash_json_value(item, hasher);
            }
        }
        Value::Object(map) => {
            hasher.write_u8(5);
            hasher.write_u64(map.len() as u64);
            for (k, v) in map {
                hasher.write_u64(k.len() as u64);
                hasher.write_bytes(k.as_bytes());
                hash_json_value(v, hasher);
            }
        }
    }
}

pub(in crate::recovery) fn tool_settled(rows: &[history::Row], id: &str, call: &str) -> bool {
    rows.iter()
        .find(|r| r.id == id)
        .and_then(|r| {
            r.parts.iter().find_map(|p| match p {
                Part::Tool(t) if t.id == call => Some(t),
                _ => None,
            })
        })
        .is_some_and(|t| !matches!(t.status.as_str(), "pending" | "streaming" | "running"))
}

pub(in crate::recovery) fn can_restart(row: &crate::Message) -> bool {
    !row.completed
        && row.body.is_empty()
        && row.parts.iter().all(|part| {
            matches!(
                part,
                Part::Text(text) if text.text.is_empty() && text.provenance == TextProvenance::Live
            )
        })
}

pub(in crate::recovery) fn same_synthetic_report(a: &crate::Message, b: &crate::Message) -> bool {
    if a.role != "synthetic" || b.role != "synthetic" {
        return false;
    }
    fn report(row: &crate::Message) -> Option<&crate::content::SubagentReport> {
        row.parts.iter().find_map(|part| match part {
            Part::SubagentReport(r) => Some(r),
            _ => None,
        })
    }
    match (report(a), report(b)) {
        (Some(ra), Some(rb)) => ra.child == rb.child && ra.state == rb.state && ra.body == rb.body,
        _ => false,
    }
}

/// Identifies resident prefix rows evicted past a shared live-window boundary.
/// Missing rows after that boundary may still be waiting for persistence.
pub(super) fn evicted_live_prefix<'a>(
    resident: &'a [history::Row],
    page: &history::Page,
) -> HashSet<&'a str> {
    if page.newer.is_none()
        && let Some(older) = &page.older
        && let Some(first) = page.rows.first()
        && older["messageID"] == first.id
        && let Some(start) = resident.iter().position(|r| r.id == first.id)
        && start > 0
        && history::order_consistent(resident, &page.rows)
    {
        resident[..start].iter().map(|r| r.id.as_str()).collect()
    } else {
        HashSet::new()
    }
}

pub(super) fn collect_unsettled_turn_tools(
    rows: &[history::Row],
    ended_at: Option<u64>,
    owed_tools: &mut HashMap<(String, String), u8>,
    frozen_tools: &mut HashMap<(String, String), u64>,
) {
    let turn_start = rows
        .iter()
        .rposition(|r| r.role == "user")
        .map_or(0, |idx| idx + 1);
    for row in &rows[turn_start..] {
        for part in &row.parts {
            if let Part::Tool(tool) = part
                && matches!(tool.status.as_str(), "pending" | "streaming" | "running")
            {
                let key = (row.id.clone(), tool.id.clone());
                if owed_tools.len() < 64 {
                    owed_tools.entry(key.clone()).or_insert(0);
                }
                if let Some(ts) = ended_at
                    .filter(|&ts| tool.started.is_none_or(|start| start <= ts))
                    .or_else(|| tool.started)
                    && (frozen_tools.contains_key(&key) || frozen_tools.len() < 64)
                {
                    frozen_tools.entry(key).or_insert(ts);
                }
            }
        }
    }
}

pub(super) fn reconcile_owed_synthetics(
    resident: &[history::Row],
    page: &mut history::Page,
    owed_synthetics: &mut HashMap<String, (u8, usize)>,
) {
    if owed_synthetics.is_empty() || page.newer.is_some() {
        return;
    }
    owed_synthetics.retain(|id, (_, prior_matches)| {
        if page.rows.iter().any(|r| &r.id == id) {
            return false;
        }
        if id.starts_with("msg_") {
            return true;
        }
        let Some(resident_row) = resident
            .iter()
            .find(|r| &r.id == id && r.role == "synthetic")
        else {
            return true;
        };
        let page_matches = page
            .rows
            .iter()
            .filter(|p| same_synthetic_report(p, resident_row))
            .count();
        page_matches <= *prior_matches
    });
    let pending_rows: Vec<_> = resident
        .iter()
        .filter(|r| {
            r.role == "synthetic"
                && owed_synthetics.contains_key(&r.id)
                && !page.rows.iter().any(|p| p.id == r.id)
        })
        .cloned()
        .collect();
    for row in pending_rows {
        if page.rows.len() < history::MAX_ROWS {
            page.rows.push(row);
            if history::check(&page.rows).is_err() {
                page.rows.pop();
                break;
            }
        }
    }
}

pub(super) fn apply_frozen_tool_end_times(
    rows: &mut [history::Row],
    frozen_tools: &HashMap<(String, String), u64>,
) {
    if frozen_tools.is_empty() {
        return;
    }
    for row in rows {
        if !row.parts.iter().any(|p| {
            matches!(
                p,
                Part::Tool(t)
                    if matches!(t.status.as_str(), "streaming" | "running")
                        && t.ended.is_none()
                        && frozen_tools.contains_key(&(row.id.clone(), t.id.clone()))
            )
        }) {
            continue;
        }
        let row = Arc::make_mut(row);
        for part in &mut row.parts {
            if let Part::Tool(tool) = part
                && matches!(tool.status.as_str(), "streaming" | "running")
                && tool.ended.is_none()
                && let Some(&ts) = frozen_tools.get(&(row.id.clone(), tool.id.clone()))
                && tool.started.is_none_or(|start| start <= ts)
            {
                Arc::make_mut(tool).ended = Some(ts);
            }
        }
    }
}

pub(super) fn retain_unclosed_owed_text(
    owed: &mut HashSet<(String, usize)>,
    rows: &[history::Row],
) {
    owed.retain(|(id, ordinal)| {
        !rows
            .iter()
            .find(|r| &r.id == id)
            .and_then(|r| {
                r.parts
                    .iter()
                    .filter_map(|p| match p {
                        Part::Text(t) => Some(t),
                        _ => None,
                    })
                    .nth(*ordinal)
            })
            .is_some_and(|t| t.provenance == TextProvenance::Closed)
    });
}

pub(super) fn drain_resident_inbox_overlaps(
    inbox: &mut Vec<QueuedPrompt>,
    known: &HashSet<String>,
) -> Vec<String> {
    let mut removed = Vec::new();
    inbox.retain(|item| {
        if known.contains(&item.id) {
            removed.push(item.id.clone());
            false
        } else {
            true
        }
    });
    removed
}

/// One open part as it was read, with the live text received for it since that read began.
struct OverlapPart {
    text: String,
    seen: String,
}

/// Non-empty text and reasoning of the unfinished assistant rows in an HTTP snapshot. The events
/// for its last words can arrive after the read, so each live delta is matched against its end.
#[derive(Default)]
pub(in crate::recovery) struct OverlapSnapshot {
    parts: HashMap<(String, OverlapKind, usize), OverlapPart>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(in crate::recovery) enum OverlapKind {
    Text,
    Reasoning,
}

fn open_texts(row: &history::Row) -> impl Iterator<Item = ((OverlapKind, usize), &str)> {
    let mut texts = 0usize;
    row.parts.iter().filter_map(move |part| match part {
        Part::Text(text) => {
            texts += 1;
            (!text.bounded).then_some(((OverlapKind::Text, texts - 1), text.text.as_str()))
        }
        Part::Reasoning(part) => {
            (!part.bounded).then_some(((OverlapKind::Reasoning, part.ordinal), part.text.as_str()))
        }
        _ => None,
    })
}

impl OverlapSnapshot {
    /// Tracks the open parts of `rows`, except those whose text `live` already holds: the events
    /// still queued only extend them. Text held back for an unchanged part stays held.
    pub(in crate::recovery) fn renewed(
        mut self,
        rows: &[history::Row],
        live: &[history::Row],
    ) -> Self {
        let mut parts = HashMap::new();
        for row in rows {
            if row.role != "assistant" || row.completed {
                continue;
            }
            let known: HashMap<_, _> = live
                .iter()
                .find(|live| live.id == row.id)
                .map(|live| open_texts(live).collect())
                .unwrap_or_default();
            for (key, text) in open_texts(row) {
                let key_here = (row.id.clone(), key.0, key.1);
                let held = self
                    .parts
                    .remove(&key_here)
                    .filter(|part| part.text == text);
                if let Some(part) = held {
                    parts.insert(key_here, part);
                } else if !text.is_empty() && known.get(&key) != Some(&text) {
                    let part = OverlapPart {
                        text: text.to_owned(),
                        seen: String::new(),
                    };
                    parts.insert(key_here, part);
                }
            }
        }
        Self { parts }
    }

    pub(in crate::recovery) fn clear(&mut self) {
        *self = Self::default();
    }

    /// The part of `delta` missing from the snapshot, or `None` for a part it does not track.
    /// While everything received still occurs in the snapshot, the text is held back. Text that
    /// repeats itself exactly at that point can be misjudged until the part's `ended` event, which
    /// carries it whole.
    pub(in crate::recovery) fn unseen(
        &mut self,
        id: &str,
        kind: OverlapKind,
        ordinal: usize,
        delta: &str,
    ) -> Option<String> {
        let key = (id.to_owned(), kind, ordinal);
        let part = self.parts.get_mut(&key)?;
        part.seen.push_str(delta);
        if part.text.contains(&part.seen) {
            return Some(String::new());
        }
        let part = self.parts.remove(&key)?;
        let known = part
            .seen
            .char_indices()
            .map(|(at, _)| at)
            .rev()
            .find(|&at| part.text.ends_with(&part.seen[..at]))
            .unwrap_or(0);
        Some(part.seen[known..].to_owned())
    }
}

/// Preserves tail rows appended live while a background sync was in flight if the fetched
/// snapshot predates their persistence, keeping their relative resident order.
pub(in crate::recovery) fn preserve_live_appended_rows(
    resident: &[history::Row],
    page: &mut history::Page,
    appended_ids: &[String],
) {
    if appended_ids.is_empty() || page.newer.is_some() {
        return;
    }
    for id in appended_ids {
        if page.rows.iter().any(|row| row.id == *id) {
            continue;
        }
        let Some(pos) = resident.iter().position(|row| row.id == *id) else {
            continue;
        };
        let at = resident[pos + 1..]
            .iter()
            .find_map(|next| page.rows.iter().position(|row| row.id == next.id))
            .unwrap_or(page.rows.len());
        if page.rows.len() < history::MAX_ROWS {
            page.rows.insert(at, resident[pos].clone());
            if history::check(&page.rows).is_err() {
                page.rows.remove(at);
            }
        }
    }
}
