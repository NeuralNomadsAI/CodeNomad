//! Which selected rows a filtered window returns within its byte budget, and the usage added to
//! them. Mirrors `navigation-store/filtered-window.ts`; rows are measured here and written after.
use super::{
    media::json_byte_len,
    project::ReadError,
    storage::MESSAGE_LIMIT,
    user_files::USER_FILES_REFERENCE,
    window::{NavigationTarget, WINDOW_BYTES},
    window_project::{Projector, Stop, fallback, fits, within},
    window_rows::SelectedRow,
    window_usage::{PriorUsage, Summary},
};
use serde_json::{Map, Value, json};
use std::{
    collections::{HashMap, HashSet},
    ops::Range,
};

/// Usage to add to a message, with the size the message was assembled with.
pub(super) struct Added {
    pub(super) fields: Map<String, Value>,
    pub(super) bytes: usize,
    pub(super) floats: usize,
}

pub(super) struct Assembly {
    pub(super) range: Range<usize>,
    /// By row index.
    pub(super) usage: HashMap<usize, Added>,
    pub(super) floats: usize,
    pub(super) older: bool,
    pub(super) newer: bool,
}

struct Entry {
    bytes: usize,
    base_bytes: usize,
    text_bytes: usize,
    floats: usize,
    usage_keys: bool,
    usage: Option<Summary>,
}

impl Entry {
    fn total_floats(&self) -> usize {
        self.floats + self.usage.as_ref().map_or(0, |(_, floats)| *floats)
    }
}

#[derive(PartialEq)]
enum Edge {
    Low,
    High,
}

pub(super) struct Assembler<'a, 'c, 'u> {
    pub(super) rows: &'a [SelectedRow],
    pub(super) boundary: &'a HashSet<i64>,
    pub(super) target: &'a NavigationTarget,
    pub(super) sequence: Option<i64>,
    pub(super) projector: &'a mut Projector<'c>,
    pub(super) usage: PriorUsage<'u>,
    pub(super) reference_files: bool,
    pub(super) older: bool,
    pub(super) newer: bool,
}

/// The rows held so far: `lo..end` of the selection, and their measured size.
struct Held {
    entries: Vec<Option<Entry>>,
    lo: usize,
    end: usize,
    /// The anchor's index, for a target naming a message.
    cut: usize,
    bytes: usize,
    floats: usize,
    count: usize,
    budget: usize,
}

impl Assembler<'_, '_, '_> {
    /// The budget left once the reply's envelope holds its widest cursors.
    fn budget(&self) -> Result<usize, Stop> {
        let mut longest = 2;
        for row in self.rows {
            longest = longest.max(serde_json::to_string(&row.id).map_err(|_| fallback("serialize_error"))?.len());
        }
        let stub = "x".repeat(longest - 2);
        let older =
            (!matches!(self.target, NavigationTarget::Oldest)).then(|| json!({ "kind": "before", "messageID": stub }));
        let newer =
            (!matches!(self.target, NavigationTarget::Latest)).then(|| json!({ "kind": "after", "messageID": stub }));
        let mut output = json!({
            "status": "window",
            "messages": [],
            "older": older,
            "newer": newer,
            "resume": self.target,
            "latest": false,
        });
        if self.reference_files {
            output["userFiles"] = USER_FILES_REFERENCE.into();
        }
        let reserve = json_byte_len(&json!({ "output": output })).map_err(fallback)?;
        Ok(WINDOW_BYTES.saturating_sub(reserve))
    }

    /// Measures one row and holds it; `false` once the budget is full.
    fn include(&mut self, held: &mut Held, idx: usize) -> Result<bool, Stop> {
        let projected = self.projector.project(&self.rows[idx], held.bytes)?;
        let add = projected.bytes + usize::from(held.count > 0);
        let floats = held.floats + projected.floats;
        if !fits(held.bytes + add, held.budget, floats, "window_limit_ambiguous")? {
            return Ok(false);
        }
        held.bytes += add;
        held.floats = floats;
        held.count += 1;
        held.entries[idx] = Some(Entry {
            bytes: projected.bytes,
            base_bytes: projected.bytes,
            text_bytes: projected.text_bytes,
            floats: projected.floats,
            usage_keys: projected.usage_keys,
            usage: None,
        });
        Ok(true)
    }

    fn older_rows(&mut self, held: &mut Held) -> Result<(), Stop> {
        for idx in (0..held.cut).rev() {
            if !self.include(held, idx)? {
                break;
            }
            held.lo = idx;
        }
        Ok(())
    }

    fn newer_rows(&mut self, held: &mut Held) -> Result<(), Stop> {
        for idx in held.cut + 1..self.rows.len() {
            if !self.include(held, idx)? {
                break;
            }
            held.end = idx + 1;
        }
        Ok(())
    }

    /// Fills the budget from the target outwards.
    fn expand(&mut self, held: &mut Held) -> Result<(), Stop> {
        let blocked = || Stop::Blocked("unsupported_storage");
        let len = self.rows.len();
        let target = self.target;
        match target {
            NavigationTarget::Latest => {
                (held.lo, held.end) = (len, len);
                for idx in (0..len).rev() {
                    if !self.include(held, idx)? {
                        break;
                    }
                    held.lo = idx;
                }
                if held.lo == held.end {
                    return Err(blocked());
                }
            }
            NavigationTarget::Oldest => {
                for idx in 0..len {
                    if !self.include(held, idx)? {
                        break;
                    }
                    held.end = idx + 1;
                }
                if held.end == held.lo {
                    return Err(blocked());
                }
            }
            _ => {
                let found = self.sequence.and_then(|seq| self.rows.iter().position(|row| row.seq == seq));
                let cut = found.ok_or(Stop::Blocked("conflict"))?;
                held.cut = cut;
                if !self.include(held, cut)? {
                    return Err(blocked());
                }
                (held.lo, held.end) = (cut, cut + 1);
                match target {
                    NavigationTarget::Before { .. } => {
                        self.older_rows(held)?;
                        if held.cut > 0 && held.lo == held.cut {
                            return Err(blocked());
                        }
                        self.newer_rows(held)?;
                    }
                    NavigationTarget::After { .. } => {
                        self.newer_rows(held)?;
                        if held.cut + 1 < len && held.end == held.cut + 1 {
                            return Err(blocked());
                        }
                        self.older_rows(held)?;
                    }
                    _ => {
                        self.newer_rows(held)?;
                        self.older_rows(held)?;
                    }
                }
            }
        }
        Ok(())
    }

    /// Drops one outer row away from the target.
    fn trim(&self, held: &mut Held) -> Option<Edge> {
        let (lo, end, cut) = (held.lo, held.end, held.cut);
        let edge = match self.target {
            NavigationTarget::Latest => (lo + 1 < end).then_some(Edge::Low),
            NavigationTarget::Oldest => (end > lo + 1).then_some(Edge::High),
            NavigationTarget::Before { .. } => {
                if end > cut + 1 {
                    Some(Edge::High)
                } else {
                    (lo + 1 < cut).then_some(Edge::Low)
                }
            }
            NavigationTarget::After { .. } => {
                if lo < cut {
                    Some(Edge::Low)
                } else {
                    (end > cut + 2).then_some(Edge::High)
                }
            }
            NavigationTarget::Around { .. } => {
                if lo < cut {
                    Some(Edge::Low)
                } else {
                    (end > cut + 1).then_some(Edge::High)
                }
            }
        }?;
        let idx = if edge == Edge::Low { lo } else { end - 1 };
        let entry = held.entries[idx].take()?;
        held.bytes -= entry.bytes + usize::from(end - lo > 1);
        held.floats -= entry.total_floats();
        match edge {
            Edge::Low => held.lo += 1,
            Edge::High => held.end -= 1,
        }
        Some(edge)
    }

    /// Adds the usage of hidden steps to the message that follows them, or that closes the page.
    fn attach_usage(&mut self, held: &mut Held) -> Result<(), Stop> {
        loop {
            let mut again = false;
            let mut previous: Option<(&str, i64)> = None;
            let mut idx = held.lo;
            let rows = self.rows;
            let target = self.target;
            while idx < held.end {
                if (self.usage.cancelled)() {
                    return Err(ReadError::Cancelled.into());
                }
                let at = idx;
                idx += 1;
                let row = &rows[at];
                if self.boundary.contains(&row.seq) {
                    continue;
                }
                let cursor = match (target, self.sequence) {
                    (NavigationTarget::After { message_id }, Some(seq)) if at > held.cut && previous.is_none() => {
                        Some((message_id.as_str(), seq))
                    }
                    _ => None,
                };
                let assistant = row.kind == "assistant";
                let turn = matches!(row.kind.as_str(), "user" | "shell");
                // End an unfinished interval on the outgoing cursor, so the next page completes it.
                let trailing = if at + 1 == held.end && !assistant && !turn && (self.newer || held.end < rows.len()) {
                    previous.or(cursor)
                } else {
                    None
                };
                if trailing.is_some() || (assistant && previous.is_none_or(|(_, seq)| row.seq > seq + 1)) {
                    let after = trailing.or(previous).map(|(_, seq)| seq);
                    let summary = self.usage.read(after, row.seq, trailing.or(cursor))?;
                    self.apply(held, at, summary, &mut again)?;
                    if at < held.lo || at >= held.end {
                        break;
                    }
                }
                if assistant || turn {
                    previous = Some((&row.id, row.seq));
                }
            }
            if !again {
                return Ok(());
            }
        }
    }

    /// Sets or clears the usage of the row at `at`, trimming outer rows that no longer fit.
    fn apply(&self, held: &mut Held, at: usize, summary: Option<Summary>, again: &mut bool) -> Result<(), Stop> {
        let Some(entry) = held.entries[at].as_ref() else { return Ok(()) };
        let (bytes, base_bytes, text_bytes) = (entry.bytes, entry.base_bytes, entry.text_bytes);
        let (usage_keys, floats) = (entry.usage_keys, entry.floats);
        // A revisited row replaces its usage, floats included.
        let replaced = entry.total_floats() - floats;
        let Some((fields, added_floats)) = summary else {
            // Trimming the previous shown row can widen the gap to an unreadable step.
            if let Some(entry) = held.entries[at].as_mut()
                && let Some((_, dropped)) = entry.usage.take()
            {
                held.bytes -= entry.bytes - entry.base_bytes;
                held.floats -= dropped;
                entry.bytes = entry.base_bytes;
            }
            return Ok(());
        };
        if usage_keys {
            return Err(fallback("window_stored_usage"));
        }
        let added = json_byte_len(&Value::Object(fields.clone())).map_err(fallback)?;
        // Appending an object's fields to another replaces two braces with one comma.
        let updated = base_bytes.max(text_bytes + added - 1);
        within(updated, MESSAGE_LIMIT as usize, floats + added_floats, "window_msg_limit_ambiguous")?;
        if updated != bytes {
            while !fits(
                held.bytes - bytes + updated,
                held.budget,
                held.floats - replaced + added_floats,
                "window_limit_ambiguous",
            )? {
                let edge = self.trim(held).ok_or(Stop::Blocked("unsupported_storage"))?;
                *again |= edge == Edge::Low || at >= held.end;
                if at < held.lo || at >= held.end {
                    return Ok(());
                }
            }
        }
        if let Some(entry) = held.entries[at].as_mut() {
            held.bytes = held.bytes - entry.bytes + updated;
            held.floats = held.floats - entry.total_floats() + entry.floats + added_floats;
            entry.bytes = updated;
            entry.usage = Some((fields, added_floats));
        }
        Ok(())
    }

    pub(super) fn assemble(mut self) -> Result<Assembly, Stop> {
        let len = self.rows.len();
        let mut held = Held {
            entries: (0..len).map(|_| None).collect(),
            lo: 0,
            end: 0,
            cut: 0,
            bytes: 0,
            floats: 0,
            count: 0,
            budget: self.budget()?,
        };
        self.expand(&mut held)?;
        self.attach_usage(&mut held)?;
        let range = held.lo..held.end;
        let usage = range
            .clone()
            .filter_map(|idx| {
                let entry = held.entries[idx].as_mut()?;
                let (fields, floats) = entry.usage.take()?;
                Some((idx, Added { fields, bytes: entry.bytes, floats }))
            })
            .collect();
        Ok(Assembly {
            older: self.older || range.start > 0,
            newer: self.newer || range.end < len,
            range,
            usage,
            floats: held.floats,
        })
    }
}
