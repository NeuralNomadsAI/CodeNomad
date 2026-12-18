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

#[derive(Default)]
struct OverlapRow {
    text_ordinals: Vec<usize>,
    reasoning_ordinals: Vec<usize>,
}

/// Non-empty assistant text and reasoning ordinals present in an incomplete HTTP snapshot.
/// Only deltas targeting these parts can duplicate bytes already captured in the snapshot.
#[derive(Default)]
pub(in crate::recovery) struct OverlapSnapshot {
    rows: HashMap<String, OverlapRow>,
}

impl OverlapSnapshot {
    pub(in crate::recovery) fn from_rows(rows: &[history::Row]) -> Self {
        let mut snapshot = Self::default();
        for row in rows {
            if row.role != "assistant" || row.completed {
                continue;
            }
            let mut entry = OverlapRow::default();
            let mut text_ordinal = 0usize;
            for part in &row.parts {
                match part {
                    Part::Text(text) => {
                        if !text.text.is_empty() {
                            entry.text_ordinals.push(text_ordinal);
                        }
                        text_ordinal += 1;
                    }
                    Part::Reasoning(reasoning) => {
                        if !reasoning.text.is_empty() || reasoning.units > 0 {
                            entry.reasoning_ordinals.push(reasoning.ordinal);
                        }
                    }
                    _ => {}
                }
            }
            if !entry.text_ordinals.is_empty() || !entry.reasoning_ordinals.is_empty() {
                snapshot.rows.insert(row.id.clone(), entry);
            }
        }
        snapshot
    }

    pub(in crate::recovery) fn clear(&mut self) {
        self.rows.clear();
    }

    pub(in crate::recovery) fn has_text(&self, id: &str) -> bool {
        self.rows
            .get(id)
            .is_some_and(|row| !row.text_ordinals.is_empty())
    }

    pub(in crate::recovery) fn contains_text(&self, id: &str, ordinal: usize) -> bool {
        self.rows
            .get(id)
            .is_some_and(|row| row.text_ordinals.contains(&ordinal))
    }

    pub(in crate::recovery) fn contains_reasoning(&self, id: &str, ordinal: usize) -> bool {
        self.rows
            .get(id)
            .is_some_and(|row| row.reasoning_ordinals.contains(&ordinal))
    }
}
