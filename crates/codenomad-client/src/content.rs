//! Ordered native message blocks. Tool data is passive; this module never executes calls.
use crate::history::Result;
use serde_json::Value;
use std::{mem::size_of, sync::Arc};
mod media;
mod reasoning;
mod subagent;
pub use media::{Picture, PictureSource};
mod tool_live;
mod usage;
mod user;
pub use reasoning::{Reasoning, ReasoningEvent, apply_window as apply_reasoning};
pub use subagent::SubagentReport;
pub(crate) use subagent::decode as decode_subagent_report;
pub(crate) use tool_live::Fit as ToolFit;
pub use tool_live::install as install_tool;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolEventOutcome {
    Applied,
    Drop,
    Pending,
}

pub fn apply_tool_event(
    rows: &mut Vec<crate::history::Row>,
    message_id: Option<&str>,
    kind: &str,
    data: &Value,
    at: Option<u64>,
) -> ToolEventOutcome {
    let call_id = data["id"].as_str().unwrap_or_default();
    let idx = if let Some(msg) = message_id {
        rows.iter().rposition(|r| r.id == msg)
    } else if !call_id.is_empty() {
        rows.iter().rposition(|r| {
            r.role == "assistant"
                && r.parts
                    .iter()
                    .any(|p| matches!(p, Part::Tool(t) if t.id == call_id))
        })
    } else {
        None
    };
    let idx = match idx {
        Some(idx) => idx,
        None if kind == "session.tool.input.started"
            && rows.len() < crate::history::MAX_ROWS
            && message_id.is_some_and(crate::history::valid_id) =>
        {
            let msg = message_id.unwrap_or_default();
            rows.push(Arc::new(crate::Message {
                id: msg.into(),
                role: "assistant".into(),
                completed: false,
                body: String::new(),
                usage: None,
                parts: vec![],
            }));
            rows.len() - 1
        }
        None => return ToolEventOutcome::Pending,
    };
    let row = Arc::make_mut(&mut rows[idx]);
    match tool_live::apply_at(row, kind, data, at) {
        ToolFit::Applied(_) | ToolFit::Settled(_) => ToolEventOutcome::Applied,
        ToolFit::Drop => ToolEventOutcome::Drop,
        ToolFit::Repair => ToolEventOutcome::Pending,
    }
}

pub(crate) fn apply_tool_checked_with_totals(
    resident: &mut [crate::history::Row],
    totals: &mut crate::history::RowTotals,
    row_idx: usize,
    kind: &str,
    data: &Value,
    at: Option<u64>,
) -> (ToolFit, bool) {
    tool_live::apply_at_checked(
        Arc::make_mut(&mut resident[row_idx]),
        totals,
        kind,
        data,
        at,
    )
}

#[cfg(test)]
pub(crate) fn apply_text_checked(
    resident: &mut [crate::history::Row],
    row_idx: usize,
    event: &TextEvent,
) -> Result<(TextFit, bool)> {
    let mut totals = crate::history::RowTotals::of_rows(resident);
    apply_text_checked_with_totals(resident, &mut totals, row_idx, event)
}

pub(crate) fn apply_text_checked_with_totals(
    resident: &mut [crate::history::Row],
    totals: &mut crate::history::RowTotals,
    row_idx: usize,
    event: &TextEvent,
) -> Result<(TextFit, bool)> {
    enum Undo {
        Truncate(usize),
        Delta { index: usize, text_len: usize },
        Replace { index: usize, part: Text },
        None,
    }
    let old_body_len = resident[row_idx].body.len();
    let old_parts_len = resident[row_idx].parts.len();
    let undo = {
        let row = &resident[row_idx];
        match event {
            TextEvent::Start { .. } => Undo::Truncate(row.parts.len()),
            TextEvent::Delta { ordinal, .. } | TextEvent::End { ordinal, .. } => {
                let target = match ordinal {
                    Some(o) => row
                        .parts
                        .iter()
                        .enumerate()
                        .filter(|(_, p)| matches!(p, Part::Text(_)))
                        .nth(*o)
                        .map(|(i, _)| i),
                    None => row.parts.iter().rposition(|p| matches!(p, Part::Text(_))),
                };
                match target.and_then(|i| match &row.parts[i] {
                    Part::Text(prior) => Some((i, prior)),
                    _ => None,
                }) {
                    Some((index, prior)) if matches!(event, TextEvent::Delta { .. }) => {
                        Undo::Delta {
                            index,
                            text_len: prior.text.len(),
                        }
                    }
                    Some((index, prior)) => Undo::Replace {
                        index,
                        part: prior.clone(),
                    },
                    None => Undo::None,
                }
            }
        }
    };
    let fit = apply_text(Arc::make_mut(&mut resident[row_idx]), event)?;
    if matches!(fit, TextFit::Applied | TextFit::Settlement) {
        let next_resident = {
            let row = &resident[row_idx];
            match &undo {
                Undo::Truncate(_) => {
                    let added_slots = row
                        .parts
                        .len()
                        .saturating_sub(old_parts_len)
                        .saturating_mul(size_of::<Part>());
                    totals
                        .resident
                        .saturating_sub(old_body_len)
                        .saturating_add(row.body.len())
                        .saturating_add(added_slots)
                }
                Undo::Delta { index, text_len } => {
                    let new_len = match row.parts.get(*index) {
                        Some(Part::Text(t)) => t.text.len(),
                        _ => *text_len,
                    };
                    totals
                        .resident
                        .saturating_sub(old_body_len.saturating_add(*text_len))
                        .saturating_add(row.body.len().saturating_add(new_len))
                }
                Undo::Replace { index, part } => {
                    let old_len = part.text.len();
                    let new_len = match row.parts.get(*index) {
                        Some(Part::Text(t)) => t.text.len(),
                        _ => old_len,
                    };
                    totals
                        .resident
                        .saturating_sub(old_body_len.saturating_add(old_len))
                        .saturating_add(row.body.len().saturating_add(new_len))
                }
                Undo::None => totals.resident,
            }
        };
        if next_resident > crate::history::MAX_BYTES {
            let row = Arc::make_mut(&mut resident[row_idx]);
            match undo {
                Undo::Truncate(len) => {
                    row.parts.truncate(len);
                    // Mark any preceding text fragment bounded so a later ordinal-None delta drops
                    // instead of appending onto the previous fragment across the missing Start.
                    if let Some(Part::Text(prev)) = row
                        .parts
                        .iter_mut()
                        .rev()
                        .find(|p| matches!(p, Part::Text(_)))
                    {
                        prev.provenance = TextProvenance::Partial;
                        prev.bounded = true;
                    }
                }
                Undo::Delta { index, text_len } => {
                    if let Some(Part::Text(part)) = row.parts.get_mut(index) {
                        part.text.truncate(text_len);
                        // Mark gapped/bounded so subsequent smaller deltas drop instead of appending
                        // across the rolled-back gap until server resync replaces the fragment.
                        part.provenance = TextProvenance::Partial;
                        part.bounded = true;
                    }
                }
                Undo::Replace { index, mut part } => {
                    part.provenance = TextProvenance::Partial;
                    part.bounded = true;
                    if index < row.parts.len() {
                        row.parts[index] = Part::Text(part);
                    }
                }
                Undo::None => {}
            }
            row.body = text_body(&row.parts);
            totals.resident = totals
                .resident
                .saturating_sub(old_body_len)
                .saturating_add(row.body.len());
            return Ok((fit, false));
        }
        totals.resident = next_resident;
    }
    Ok((fit, true))
}

#[cfg(test)]
pub(crate) fn apply_reasoning_checked(
    resident: &mut [crate::history::Row],
    id: &str,
    event: &ReasoningEvent,
) -> (TextFit, bool) {
    let Some(row_idx) = resident.iter().rposition(|row| row.id == id) else {
        return (TextFit::Repair, true);
    };
    let mut totals = crate::history::RowTotals::of_rows(resident);
    apply_reasoning_checked_with_totals(resident, &mut totals, row_idx, event)
}

pub(crate) fn apply_reasoning_checked_with_totals(
    resident: &mut [crate::history::Row],
    totals: &mut crate::history::RowTotals,
    row_idx: usize,
    event: &ReasoningEvent,
) -> (TextFit, bool) {
    enum Undo {
        Truncate(usize),
        Delta {
            index: usize,
            text_len: usize,
            units: usize,
            retained_units: usize,
        },
        Replace {
            index: usize,
            part: Reasoning,
        },
        None,
    }
    let old_parts_len = resident[row_idx].parts.len();
    let undo = {
        let row = &resident[row_idx];
        match event {
            ReasoningEvent::Start { .. } => Undo::Truncate(row.parts.len()),
            ReasoningEvent::Delta { ordinal, .. } | ReasoningEvent::End { ordinal, .. } => {
                let target = row
                    .parts
                    .iter()
                    .enumerate()
                    .rev()
                    .find_map(|(i, p)| match p {
                        Part::Reasoning(part) if part.ordinal == *ordinal => Some((i, part)),
                        _ => None,
                    });
                match target {
                    Some((index, part)) if matches!(event, ReasoningEvent::Delta { .. }) => {
                        Undo::Delta {
                            index,
                            text_len: part.text.len(),
                            units: part.units,
                            retained_units: part.retained_units,
                        }
                    }
                    Some((index, part)) => Undo::Replace {
                        index,
                        part: part.clone(),
                    },
                    None => Undo::None,
                }
            }
        }
    };
    let fit = reasoning::apply_with_window_reasoning(
        Arc::make_mut(&mut resident[row_idx]),
        totals.reasoning,
        event,
    );
    if fit == TextFit::Applied {
        let mut next = *totals;
        {
            let row = &resident[row_idx];
            match &undo {
                Undo::Truncate(_) => {
                    let added_slots = row
                        .parts
                        .len()
                        .saturating_sub(old_parts_len)
                        .saturating_mul(size_of::<Part>());
                    next.resident = next.resident.saturating_add(added_slots);
                }
                Undo::Delta {
                    index, text_len, ..
                } => {
                    let new_len = match row.parts.get(*index) {
                        Some(Part::Reasoning(p)) => p.text.len(),
                        _ => *text_len,
                    };
                    next.reasoning = next
                        .reasoning
                        .saturating_sub(*text_len)
                        .saturating_add(new_len);
                }
                Undo::Replace { index, part } => {
                    let old_len = part.text.len();
                    let new_len = match row.parts.get(*index) {
                        Some(Part::Reasoning(p)) => p.text.len(),
                        _ => old_len,
                    };
                    next.reasoning = next
                        .reasoning
                        .saturating_sub(old_len)
                        .saturating_add(new_len);
                }
                Undo::None => {}
            }
        }
        if next.within_limits().is_err() {
            let row = Arc::make_mut(&mut resident[row_idx]);
            match undo {
                Undo::Truncate(len) => row.parts.truncate(len),
                Undo::Delta {
                    index,
                    text_len,
                    units,
                    retained_units,
                } => {
                    if let Some(Part::Reasoning(part)) = row.parts.get_mut(index) {
                        let delta_units = match event {
                            ReasoningEvent::Delta { text, .. } => text.encode_utf16().count(),
                            _ => 0,
                        };
                        part.text.truncate(text_len);
                        part.retained_units = retained_units;
                        // Keep units > retained_units so reasoning::apply never appends later deltas
                        // onto the pre-gap prefix.
                        part.units = units
                            .saturating_add(delta_units)
                            .max(retained_units.saturating_add(1));
                        part.provenance = TextProvenance::Partial;
                        part.bounded = true;
                    }
                }
                Undo::Replace { index, mut part } => {
                    let end_units = match event {
                        ReasoningEvent::End { text, .. } => text.encode_utf16().count(),
                        _ => 0,
                    };
                    part.units = part
                        .units
                        .max(end_units)
                        .max(part.retained_units.saturating_add(1));
                    part.provenance = TextProvenance::Partial;
                    part.bounded = true;
                    if index < row.parts.len() {
                        row.parts[index] = Part::Reasoning(part);
                    }
                }
                Undo::None => {}
            }
            return (fit, false);
        }
        *totals = next;
    }
    (fit, true)
}
pub use usage::{FAMILY_LIMIT, Family, FamilyChange, FamilyMember, FamilySnapshot, Usage};
pub use user::{File, Reference, Skill};
pub(crate) use user::{decode_payload as decode_user_payload, digest as attachment_digest};
#[derive(Clone, Debug, PartialEq)]
pub struct SystemContext {
    pub description: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Shell {
    pub command: String,
    pub status: String,
    pub exit: Option<i64>,
    pub output: Option<String>,
    pub created: Option<u64>,
    pub completed: Option<u64>,
}

impl Shell {
    pub(crate) fn resident_bytes(&self) -> usize {
        size_of::<Self>() + self.command.len() + self.status.len()
    }

    pub(crate) fn min_resident_bytes(&self) -> usize {
        size_of::<Self>() + self.status.len()
    }

    pub(crate) fn output_bytes(&self) -> usize {
        self.output.as_ref().map_or(0, String::len)
    }

    pub(crate) fn with_resident_budget(&self, budget: usize) -> Self {
        if self.resident_bytes() <= budget {
            return self.clone();
        }
        let max_cmd = budget.saturating_sub(self.min_resident_bytes());
        let end = self
            .command
            .floor_char_boundary(self.command.len().min(max_cmd));
        Self {
            command: self.command[..end].to_owned(),
            status: self.status.clone(),
            exit: self.exit,
            output: self.output.clone(),
            created: self.created,
            completed: self.completed,
        }
    }

    /// Synthesize a passive `Tool` view for the shared shell renderer.
    /// `failure` carries the localized notice for cancelled, timed-out, or non-zero exits.
    pub fn as_tool(&self, id: &str, failure: Option<String>) -> Tool {
        let status = if self.status == "running" {
            "running"
        } else if failure.is_some() {
            "error"
        } else {
            "completed"
        };
        let input = serde_json::json!({ "command": self.command });
        let metadata = match &self.output {
            Some(output) => serde_json::json!({ "output": output }),
            None => serde_json::json!({}),
        };
        let output = if status == "completed" {
            self.output.clone().unwrap_or_default()
        } else {
            String::new()
        };
        let error = failure.unwrap_or_default();
        let (in_n, in_b) = resident_json(&input);
        let (md_n, md_b) = resident_json(&metadata);
        let bytes =
            size_of::<Tool>() + id.len() + "shell".len() + status.len() + in_n + in_b + md_n;
        let output_bytes = md_b + error.len() + output.len();
        Tool {
            part_index: None,
            tool_ordinal: None,
            id: id.into(),
            name: "shell".into(),
            status: status.into(),
            input,
            metadata,
            output,
            error,
            started: self.created,
            message_created: self.created,
            ended: self.completed,
            pictures: Vec::new(),
            bytes,
            output_bytes,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Part {
    Text(Text),
    Reasoning(Reasoning),
    SubagentReport(SubagentReport),
    System(SystemContext),
    Shell(Arc<Shell>),
    Tool(Arc<Tool>),
    Skill(Skill),
    File(File),
    PriorUsage(Usage),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextProvenance {
    Live,
    Partial,
    Closed,
}
pub(crate) const LIVE_TEXT_BUDGET: usize = 256 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub struct Text {
    pub part_index: Option<usize>,
    pub text_run_ordinal: Option<usize>,
    pub text: String,
    pub provenance: TextProvenance,
    pub(crate) bounded: bool,
}
impl Text {
    pub fn new(part_index: Option<usize>, text: String, provenance: TextProvenance) -> Self {
        Self {
            part_index,
            text_run_ordinal: None,
            text,
            provenance,
            bounded: false,
        }
    }
}
#[derive(Clone, Debug, PartialEq)]
pub enum TextEvent {
    Start {
        ordinal: Option<usize>,
    },
    Delta {
        ordinal: Option<usize>,
        text: String,
    },
    End {
        ordinal: Option<usize>,
        text: String,
    },
}
impl TextEvent {
    pub fn ordinal(&self) -> Option<usize> {
        match self {
            Self::Start { ordinal } | Self::Delta { ordinal, .. } | Self::End { ordinal, .. } => {
                *ordinal
            }
        }
    }
    pub fn is_end(&self) -> bool {
        matches!(self, Self::End { .. })
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextFit {
    Applied,
    Drop,
    Repair,
    Settlement,
}

pub fn text_body(parts: &[Part]) -> String {
    parts
        .iter()
        .filter_map(|p| match p {
            Part::Text(t) => Some(t.text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}
/// Apply the native fragment identity, then derive the display body from those same parts.
pub fn apply_text(row: &mut crate::Message, event: &TextEvent) -> Result<TextFit> {
    if row.role != "assistant" {
        return Ok(TextFit::Repair);
    }
    let started = matches!(event, TextEvent::Start { .. });
    let ordinal = event.ordinal();
    if ordinal.is_some_and(|o| o >= 1000) {
        return Err("text ordinal bound reached".into());
    }
    let mut count = 0usize;
    let mut total_text_bytes = 0usize;
    let mut target_index = None;
    let mut last_text_index = None;
    for (i, part) in row.parts.iter().enumerate() {
        if let Part::Text(t) = part {
            if ordinal == Some(count) {
                target_index = Some(i);
            }
            last_text_index = Some(i);
            total_text_bytes = total_text_bytes.saturating_add(t.text.len());
            count += 1;
        }
    }
    if let Some(o) = ordinal {
        let expected = if started { o } else { o + 1 };
        if count > expected {
            return Ok(TextFit::Drop);
        }
        if count < expected {
            return Ok(TextFit::Repair);
        }
    }
    let expected_body_len = total_text_bytes.saturating_add(count.saturating_sub(1));
    if started {
        if row.parts.len() >= 1000 {
            return Err("message part bound reached".into());
        }
        let exhausted = row.body.len().saturating_add(usize::from(count > 0)) > LIVE_TEXT_BUDGET;
        row.parts.push(Part::Text(Text {
            part_index: None,
            text_run_ordinal: None,
            text: String::new(),
            provenance: if exhausted {
                TextProvenance::Partial
            } else {
                TextProvenance::Live
            },
            bounded: false,
        }));
        if count == 0 && row.body.is_empty() {
            // Empty first part leaves empty body unchanged.
        } else if count > 0 && row.body.len() == expected_body_len {
            row.body.push('\n');
        } else {
            row.body = text_body(&row.parts);
        }
        return Ok(if exhausted {
            TextFit::Settlement
        } else {
            TextFit::Applied
        });
    }
    let Some(index) = (if ordinal.is_some() {
        target_index
    } else {
        last_text_index
    }) else {
        return Ok(TextFit::Repair);
    };
    let is_last_text = last_text_index == Some(index);
    let old_part_len = match &row.parts[index] {
        Part::Text(t) => t.text.len(),
        _ => unreachable!(),
    };
    let other_bytes = total_text_bytes.saturating_sub(old_part_len);
    let fragment_budget =
        LIVE_TEXT_BUDGET.saturating_sub(other_bytes.saturating_add(count.saturating_sub(1)));
    let mut fit = TextFit::Applied;
    match event {
        TextEvent::Delta { text, .. } => {
            let Part::Text(prior) = &mut row.parts[index] else {
                unreachable!()
            };
            if ordinal.is_some() {
                if prior.provenance == TextProvenance::Closed {
                    return Ok(TextFit::Drop);
                }
                if prior.provenance == TextProvenance::Partial {
                    fit = TextFit::Settlement;
                }
            }
            if prior.bounded {
                return Ok(TextFit::Drop);
            }
            let room = fragment_budget.saturating_sub(old_part_len);
            let added = if text.len() > room {
                let cut = text.floor_char_boundary(room);
                fit = TextFit::Settlement;
                prior.provenance = TextProvenance::Partial;
                prior.bounded = true;
                &text[..cut]
            } else if text.is_empty() && prior.provenance == TextProvenance::Partial {
                prior.provenance = TextProvenance::Partial;
                prior.bounded = false;
                ""
            } else {
                prior.provenance = TextProvenance::Live;
                prior.bounded = false;
                text.as_str()
            };
            prior.text.push_str(added);
            if is_last_text && row.body.len() == expected_body_len {
                row.body.push_str(added);
            } else {
                row.body = text_body(&row.parts);
            }
            return Ok(fit);
        }
        TextEvent::End { text, .. } => {
            let Part::Text(prior) = &mut row.parts[index] else {
                unreachable!()
            };
            if text.len() > fragment_budget {
                let cut = text.floor_char_boundary(fragment_budget);
                if prior.provenance == TextProvenance::Closed && prior.text == *text {
                    prior.bounded = false;
                } else if prior.text.len() > cut && text.starts_with(&prior.text) {
                    fit = TextFit::Settlement;
                    prior.provenance = TextProvenance::Partial;
                    prior.bounded = true;
                } else {
                    fit = TextFit::Settlement;
                    prior.text.clear();
                    prior.text.push_str(&text[..cut]);
                    prior.provenance = TextProvenance::Partial;
                    prior.bounded = true;
                }
            } else {
                if prior.text != *text {
                    prior.text.clear();
                    prior.text.push_str(text);
                }
                prior.provenance = TextProvenance::Closed;
                prior.bounded = false;
            }
            row.body = text_body(&row.parts);
            return Ok(fit);
        }
        TextEvent::Start { .. } => unreachable!(),
    }
}

/// Merge open fragments without making an older persisted prefix replace live text.
pub fn merge_page(live: &[crate::history::Row], page: &mut [crate::history::Row]) -> Result<()> {
    for row in page.iter_mut().filter(|r| r.role == "assistant") {
        if row.completed {
            if let Some(prior) = live.iter().find(|r| r.id == row.id)
                && row.parts.iter().any(|p| {
                    matches!(p, Part::Tool(t) if matches!(t.status.as_str(), "streaming" | "running"))
                })
            {
                let live_tools: std::collections::HashMap<&str, &std::sync::Arc<Tool>> = prior
                    .parts
                    .iter()
                    .filter_map(|p| match p {
                        Part::Tool(t) => Some((t.id.as_str(), t)),
                        _ => None,
                    })
                    .collect();
                let row = std::sync::Arc::make_mut(row);
                for part in &mut row.parts {
                    if let Part::Tool(fetched) = part
                        && matches!(fetched.status.as_str(), "streaming" | "running")
                        && let Some(live_tool) = live_tools.get(fetched.id.as_str())
                    {
                        tool_live::merge(live_tool, fetched);
                    }
                }
            }
            continue;
        }
        let Some(prior) = live.iter().find(|r| r.id == row.id) else {
            continue;
        };
        let row = std::sync::Arc::make_mut(row);
        row.usage = row.usage.or(prior.usage);
        let texts: Vec<_> = prior
            .parts
            .iter()
            .filter_map(|p| match p {
                Part::Text(t) => Some(t),
                _ => None,
            })
            .collect();
        let mut ordinal = 0;
        for part in &mut row.parts {
            let Part::Text(fetched) = part else { continue };
            if let Some(live) = texts.get(ordinal) {
                if fetched.provenance != TextProvenance::Closed
                    && live.text.starts_with(&fetched.text)
                    && (live.text != fetched.text || live.bounded)
                {
                    let index = fetched.part_index;
                    *fetched = (*live).clone();
                    fetched.part_index = index;
                }
            }
            ordinal += 1;
        }
        let source_keys = part_keys(&prior.parts);
        let mut keys = part_keys(&row.parts);
        for (i, part) in prior.parts.iter().enumerate() {
            if let Some(target) = keys.iter().position(|key| key == &source_keys[i]) {
                match (part, &mut row.parts[target]) {
                    (Part::Tool(live), Part::Tool(fetched)) => tool_live::merge(live, fetched),
                    (Part::Reasoning(live), Part::Reasoning(fetched))
                        if fetched.provenance != TextProvenance::Closed
                            && live.text.starts_with(&fetched.text)
                            && (live.text.len() > fetched.text.len()
                                || live.units > fetched.units) =>
                    {
                        let index = fetched.part_index;
                        *fetched = live.clone();
                        fetched.part_index = index;
                    }
                    _ => {}
                }
                continue;
            }
            if matches!(
                part,
                Part::Tool(tool)
                    if !matches!(tool.status.as_str(), "streaming" | "running")
                        && tool.part_index.is_some()
            ) {
                continue;
            }
            let after = source_keys[..i]
                .iter()
                .rev()
                .find_map(|key| keys.iter().position(|k| k == key));
            let before = source_keys[i + 1..]
                .iter()
                .find_map(|key| keys.iter().position(|k| k == key));
            let at = after.map(|p| p + 1).or(before).unwrap_or(row.parts.len());
            if row.parts.len() >= 1000 {
                return Err("message part bound reached".into());
            }
            row.parts.insert(at, part.clone());
            keys.insert(at, source_keys[i].clone());
        }
        row.body = text_body(&row.parts);
    }
    crate::history::check(page)
}
fn part_keys(parts: &[Part]) -> Vec<String> {
    let mut ordinal = 0;
    parts
        .iter()
        .map(|p| match p {
            Part::Text(_) => {
                let key = format!("text:{ordinal}");
                ordinal += 1;
                key
            }
            Part::Tool(t) => format!("tool:{}", t.id),
            Part::Reasoning(part) => format!("reasoning:{}", part.ordinal),
            Part::SubagentReport(report) => format!("report:{}", report.child),
            Part::System(_) => "system".into(),
            Part::Shell(_) => "shell".into(),
            Part::Skill(s) => format!("skill:{}", s.id),
            Part::File(f) => format!("file:{}", f.id),
            Part::PriorUsage(_) => "prior_usage".into(),
        })
        .collect()
}
#[derive(Clone, Debug, PartialEq)]
pub struct Tool {
    pub part_index: Option<usize>,
    pub tool_ordinal: Option<usize>,
    pub id: String,
    pub name: String,
    pub status: String,
    pub input: Value,
    pub metadata: Value,
    pub output: String,
    pub error: String,
    pub started: Option<u64>,
    pub message_created: Option<u64>,
    pub ended: Option<u64>,
    pub pictures: Vec<Picture>,
    bytes: usize,
    output_bytes: usize,
}
impl Tool {
    pub fn retained_bytes(&self) -> usize {
        self.bytes + self.output_bytes + self.media_bytes()
    }

    pub(crate) fn resident_bytes(&self) -> usize {
        self.bytes
    }

    pub(crate) fn min_resident_bytes(&self) -> usize {
        self.id.len()
            + self.name.len()
            + self.status.len()
            + size_of::<Tool>()
            + 2 * size_of::<Value>()
    }

    pub(crate) fn with_resident_budget(&self, budget: usize) -> Self {
        if self.bytes <= budget {
            return self.clone();
        }
        let base_bytes = self.id.len() + self.name.len() + self.status.len() + size_of::<Tool>();
        let min_bytes = base_bytes + 2 * size_of::<Value>();
        let rem = budget.saturating_sub(min_bytes);
        let (input, metadata, in_n, in_b, md_n, md_b) =
            bounded_tool_json(&self.input, &self.metadata, rem, usize::MAX);
        Self {
            part_index: self.part_index,
            tool_ordinal: self.tool_ordinal,
            id: self.id.clone(),
            name: self.name.clone(),
            status: self.status.clone(),
            input,
            metadata,
            output_bytes: md_b + self.error.len() + self.output.len(),
            output: self.output.clone(),
            error: self.error.clone(),
            started: self.started,
            message_created: self.message_created,
            ended: self.ended,
            pictures: self.pictures.clone(),
            bytes: base_bytes + in_n + in_b + md_n,
        }
    }

    pub fn with_budget(&self, budget: usize) -> Self {
        if self.retained_bytes() <= budget {
            return self.clone();
        }
        let status = if self.status.len() <= 64 {
            self.status.clone()
        } else {
            "unknown".into()
        };
        let base_bytes = self.id.len() + self.name.len() + status.len() + size_of::<Tool>();
        let mut rem = budget.saturating_sub(base_bytes);

        let take_str = |src: &str, rem: &mut usize| -> String {
            if src.is_empty() || *rem == 0 {
                return String::new();
            }
            let keep = src.len().min(*rem);
            let end = src.floor_char_boundary(keep);
            *rem -= end;
            src[..end].to_owned()
        };

        let (in_n, in_b) = resident_json(&self.input);
        let input = if in_n.saturating_add(in_b) <= rem {
            rem -= in_n + in_b;
            self.input.clone()
        } else {
            Value::Null
        };

        let (md_n, md_b) = resident_json(&self.metadata);
        let metadata = if md_n.saturating_add(md_b) <= rem {
            rem -= md_n + md_b;
            self.metadata.clone()
        } else {
            Value::Null
        };

        let error = take_str(&self.error, &mut rem);
        let output = take_str(&self.output, &mut rem);

        let (in_n, in_b) = resident_json(&input);
        let (md_n, md_b) = resident_json(&metadata);
        Self {
            part_index: self.part_index,
            tool_ordinal: self.tool_ordinal,
            id: self.id.clone(),
            name: self.name.clone(),
            status,
            input,
            metadata,
            output_bytes: md_b + error.len() + output.len(),
            output,
            error,
            started: self.started,
            message_created: self.message_created,
            ended: self.ended,
            pictures: Vec::new(),
            bytes: base_bytes + in_n + in_b + md_n,
        }
    }

    fn media_bytes(&self) -> usize {
        self.pictures
            .iter()
            .map(|item| {
                size_of::<Picture>()
                    + item.mime.len()
                    + item.name.as_ref().map_or(0, String::len)
                    + item.source.retained_bytes()
            })
            .sum()
    }
}
pub fn decode(v: &Value) -> Result<Vec<Part>> {
    if v["type"] == "user" {
        return user::decode(v);
    }
    if v["type"] == "synthetic"
        && let Some(report) = subagent::decode(v)
    {
        return Ok(vec![Part::SubagentReport(report)]);
    }
    if v["type"] == "shell" {
        let shell = decode_shell(v, None)?;
        return Ok(vec![Part::Shell(Arc::new(shell))]);
    }
    let mut result = vec![];
    let mut resident = 0usize;
    if v["type"] == "system"
        && let Some(desc) = v["description"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    {
        charge(&mut resident, size_of::<Part>() + desc.len())?;
        result.push(Part::System(SystemContext {
            description: desc.into(),
        }));
    }
    let Some(parts) = v["content"].as_array() else {
        return Ok(result);
    };
    if parts.len() > crate::history::MAX_BYTES / size_of::<Part>() {
        return Err(crate::history::ResidentLimit.into());
    }
    charge(&mut resident, parts.len() * size_of::<Part>())?;
    let mut tool_text = 0usize;
    let mut ids = std::collections::HashSet::new();
    let mut reasoning_ordinal = 0;
    let mut media_bytes = media::ROW_IMAGE_BYTES;
    for (index, part) in parts.iter().enumerate() {
        let native_index = part
            .get("partIndex")
            .and_then(Value::as_u64)
            .and_then(|n| usize::try_from(n).ok())
            .unwrap_or(index);
        if part["type"] == "text" {
            if let Some(text) = part["text"].as_str() {
                charge(&mut resident, text.len())?;
                let closed = !v["time"]["completed"].is_null()
                    || !part["native"].is_null()
                    || !part["state"].is_null();
                let text_run_ordinal = part
                    .get("textRunOrdinal")
                    .and_then(Value::as_u64)
                    .and_then(|n| usize::try_from(n).ok());
                result.push(Part::Text(Text {
                    part_index: Some(native_index),
                    text_run_ordinal,
                    text: text.into(),
                    provenance: if closed {
                        TextProvenance::Closed
                    } else if text.is_empty() {
                        TextProvenance::Live
                    } else {
                        TextProvenance::Partial
                    },
                    bounded: false,
                }));
            }
        } else if part["type"] == "reasoning" {
            result.push(Part::Reasoning(reasoning::decode(
                part,
                reasoning_ordinal,
                native_index,
                !v["time"]["completed"].is_null(),
            )));
            reasoning_ordinal += 1;
        } else if part["type"] == "tool" {
            let id = part["id"]
                .as_str()
                .filter(|s| !s.is_empty() && s.len() <= 256)
                .ok_or("invalid tool id")?;
            if !ids.insert(id) {
                return Err("duplicate tool id".into());
            }
            let name = part["name"]
                .as_str()
                .filter(|s| s.len() <= 256)
                .ok_or("invalid tool name")?;
            let state = &part["state"];
            let status = match state["status"].as_str() {
                None => "streaming",
                Some(s) if s.len() <= 64 => s,
                Some(_) => "unknown",
            };
            let text_parts = state["content"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|item| item["type"] == "text")
                .filter_map(|item| item["text"].as_str());
            let error = state["error"]["message"].as_str().unwrap_or_default();
            let (input_nodes, input_text) = resident_json(&state["input"]);
            let (metadata_nodes, metadata_text) = resident_json(&state["metadata"]);
            let output_bytes = metadata_text
                + error.len()
                + text_parts
                    .clone()
                    .map(|text| text.len() + 1)
                    .sum::<usize>()
                    .saturating_sub(1);
            let bytes = id.len()
                + name.len()
                + status.len()
                + size_of::<Tool>()
                + input_nodes
                + input_text
                + metadata_nodes;
            charge(&mut resident, bytes)?;
            tool_text = tool_text.saturating_add(output_bytes);
            if tool_text > crate::history::MAX_TOOL_TEXT_BYTES {
                return Err("resident tool text limit reached".into());
            }
            let tool_ordinal = part
                .get("toolOrdinal")
                .and_then(Value::as_u64)
                .and_then(|n| usize::try_from(n).ok());
            result.push(Part::Tool(Arc::new(Tool {
                part_index: Some(native_index),
                tool_ordinal,
                id: id.into(),
                name: name.into(),
                status: status.into(),
                input: state["input"].clone(),
                metadata: state["metadata"].clone(),
                output: text_parts.collect::<Vec<_>>().join("\n"),
                error: error.into(),
                pictures: media::tool_pictures(
                    state,
                    v["id"].as_str().unwrap_or_default(),
                    native_index,
                    &mut media_bytes,
                ),
                started: part["time"]["ran"]
                    .as_u64()
                    .filter(|at| *at > 0)
                    .or_else(|| part["time"]["created"].as_u64())
                    .filter(|at| *at > 0),
                message_created: v["time"]["created"].as_u64().filter(|at| *at > 0),
                ended: part["time"]["completed"].as_u64().filter(|at| *at > 0),
                bytes,
                output_bytes,
            })));
        }
    }
    if let Some(prior) = v.get("priorTurnUsage").and_then(Usage::decode) {
        result.push(Part::PriorUsage(prior));
    }
    Ok(result)
}
pub(crate) fn decode_bounded(v: &Value, budget: usize) -> Result<Vec<Part>> {
    if v["type"] == "user" {
        return user::decode(v);
    }
    if v["type"] == "synthetic"
        && let Some(report) = subagent::decode(v)
    {
        return Ok(vec![Part::SubagentReport(report)]);
    }
    if v["type"] == "shell" {
        let slot = size_of::<Part>();
        let shell = decode_shell(v, Some(budget.saturating_sub(slot)))?;
        return Ok(vec![Part::Shell(Arc::new(shell))]);
    }
    let mut result = Vec::new();
    let mut resident = 0usize;
    if v["type"] == "system"
        && let Some(desc) = v["description"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    {
        let slot = size_of::<Part>();
        if resident.saturating_add(slot) <= budget {
            let avail = budget - resident - slot;
            let end = desc.floor_char_boundary(desc.len().min(avail));
            let kept = &desc[..end];
            resident += slot + kept.len();
            result.push(Part::System(SystemContext {
                description: kept.into(),
            }));
        }
    }
    let Some(parts) = v["content"].as_array() else {
        return Ok(result);
    };
    let mut tool_text = 0usize;
    let mut ids = std::collections::HashSet::new();
    let mut reasoning_ordinal = 0;
    let mut media_bytes = media::ROW_IMAGE_BYTES;
    let null_node = size_of::<Value>();
    for (index, part) in parts.iter().enumerate() {
        let native_index = part
            .get("partIndex")
            .and_then(Value::as_u64)
            .and_then(|n| usize::try_from(n).ok())
            .unwrap_or(index);
        if part["type"] == "text" {
            if let Some(text) = part["text"].as_str() {
                let slot = size_of::<Part>();
                if resident.saturating_add(slot) > budget {
                    continue;
                }
                let avail = budget - resident - slot;
                let end = text.floor_char_boundary(text.len().min(avail));
                let kept = &text[..end];
                resident = resident.saturating_add(slot + kept.len());
                let closed = !v["time"]["completed"].is_null()
                    || !part["native"].is_null()
                    || !part["state"].is_null();
                let text_run_ordinal = part
                    .get("textRunOrdinal")
                    .and_then(Value::as_u64)
                    .and_then(|n| usize::try_from(n).ok());
                result.push(Part::Text(Text {
                    part_index: Some(native_index),
                    text_run_ordinal,
                    text: kept.into(),
                    provenance: if closed {
                        TextProvenance::Closed
                    } else if text.is_empty() {
                        TextProvenance::Live
                    } else {
                        TextProvenance::Partial
                    },
                    bounded: false,
                }));
            }
        } else if part["type"] == "reasoning" {
            let slot = size_of::<Part>();
            if resident.saturating_add(slot) <= budget {
                resident = resident.saturating_add(slot);
                result.push(Part::Reasoning(reasoning::decode(
                    part,
                    reasoning_ordinal,
                    native_index,
                    !v["time"]["completed"].is_null(),
                )));
            }
            reasoning_ordinal += 1;
        } else if part["type"] == "tool" {
            let id = part["id"]
                .as_str()
                .filter(|s| !s.is_empty() && s.len() <= 256)
                .ok_or("invalid tool id")?;
            if !ids.insert(id) {
                return Err("duplicate tool id".into());
            }
            let name = part["name"]
                .as_str()
                .filter(|s| s.len() <= 256)
                .ok_or("invalid tool name")?;
            let state = &part["state"];
            let status = match state["status"].as_str() {
                None => "streaming",
                Some(s) if s.len() <= 64 => s,
                Some(_) => "unknown",
            };
            let base_bytes = id.len() + name.len() + status.len() + size_of::<Tool>();
            let min_tool = size_of::<Part>() + base_bytes + 2 * null_node;
            if resident.saturating_add(min_tool) > budget {
                continue;
            }
            let rem = budget - resident - min_tool;
            let rem_tool_text = crate::history::MAX_TOOL_TEXT_BYTES.saturating_sub(tool_text);
            let (input, metadata, in_n, in_b, md_n, md_b) =
                bounded_tool_json(&state["input"], &state["metadata"], rem, rem_tool_text);
            let mut text_rem =
                crate::history::MAX_TOOL_TEXT_BYTES.saturating_sub(tool_text.saturating_add(md_b));
            let raw_error = state["error"]["message"].as_str().unwrap_or_default();
            let err_end = raw_error.floor_char_boundary(raw_error.len().min(text_rem));
            let error = raw_error[..err_end].to_owned();
            text_rem = text_rem.saturating_sub(error.len());
            let mut output = String::new();
            for (item_index, item) in state["content"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|item| item["type"] == "text")
                .filter_map(|item| item["text"].as_str())
                .enumerate()
            {
                let sep = usize::from(item_index > 0);
                if text_rem < sep {
                    break;
                }
                let take = (text_rem - sep).min(item.len());
                let end = item.floor_char_boundary(take);
                if sep > 0 {
                    output.push('\n');
                }
                output.push_str(&item[..end]);
                text_rem -= sep + end;
                if end < item.len() {
                    break;
                }
            }
            let bytes = base_bytes + in_n + in_b + md_n;
            let output_bytes = md_b + error.len() + output.len();
            resident = resident.saturating_add(size_of::<Part>() + bytes);
            tool_text = tool_text.saturating_add(output_bytes);
            let tool_ordinal = part
                .get("toolOrdinal")
                .and_then(Value::as_u64)
                .and_then(|n| usize::try_from(n).ok());
            result.push(Part::Tool(Arc::new(Tool {
                part_index: Some(native_index),
                tool_ordinal,
                id: id.into(),
                name: name.into(),
                status: status.into(),
                input,
                metadata,
                output,
                error,
                pictures: media::tool_pictures(
                    state,
                    v["id"].as_str().unwrap_or_default(),
                    native_index,
                    &mut media_bytes,
                ),
                started: part["time"]["ran"]
                    .as_u64()
                    .filter(|at| *at > 0)
                    .or_else(|| part["time"]["created"].as_u64())
                    .filter(|at| *at > 0),
                message_created: v["time"]["created"].as_u64().filter(|at| *at > 0),
                ended: part["time"]["completed"].as_u64().filter(|at| *at > 0),
                bytes,
                output_bytes,
            })));
        }
    }
    if let Some(prior) = v.get("priorTurnUsage").and_then(Usage::decode) {
        result.push(Part::PriorUsage(prior));
    }
    Ok(result)
}
fn charge(resident: &mut usize, added: usize) -> Result<()> {
    *resident = resident.saturating_add(added);
    if *resident > crate::history::MAX_BYTES {
        return Err(crate::history::ResidentLimit.into());
    }
    Ok(())
}

pub(crate) fn json_bytes(v: &Value) -> usize {
    let (nodes, text) = resident_json(v);
    nodes.saturating_add(text)
}

fn resident_json(v: &Value) -> (usize, usize) {
    let root = size_of::<Value>();
    match v {
        Value::Array(items) => items.iter().fold((root, 0), |(nodes, text), item| {
            let (child, bytes) = resident_json(item);
            (nodes + child, text + bytes)
        }),
        Value::Object(items) => items.iter().fold((root, 0), |(nodes, text), (key, item)| {
            let (child, bytes) = resident_json(item);
            (
                nodes + key.len() + size_of::<String>() * 2 + child,
                text + bytes,
            )
        }),
        Value::String(s) => (root, s.len()),
        _ => (root, 0),
    }
}

fn bounded_tool_json(
    raw_input: &Value,
    raw_metadata: &Value,
    mut rem: usize,
    rem_tool_text: usize,
) -> (Value, Value, usize, usize, usize, usize) {
    let null_node = size_of::<Value>();
    let (in_n, in_b) = resident_json(raw_input);
    let in_extra = in_n.saturating_add(in_b).saturating_sub(null_node);
    let (input, in_n, in_b) = if in_extra <= rem {
        rem -= in_extra;
        (raw_input.clone(), in_n, in_b)
    } else {
        (Value::Null, null_node, 0)
    };
    let (md_n, md_b) = resident_json(raw_metadata);
    let md_extra = md_n.saturating_sub(null_node);
    let (metadata, md_n, md_b) = if md_extra <= rem && md_b <= rem_tool_text {
        (raw_metadata.clone(), md_n, md_b)
    } else {
        (Value::Null, null_node, 0)
    };
    (input, metadata, in_n, in_b, md_n, md_b)
}

fn decode_shell(v: &Value, budget: Option<usize>) -> Result<Shell> {
    let command = v["command"].as_str().unwrap_or_default();
    let status = match v["status"].as_str() {
        Some(s) if s.len() <= 64 => s,
        Some(_) => "unknown",
        None => "",
    };
    let exit = v["exit"].as_i64();
    let output = v["output"]["output"]
        .as_str()
        .or_else(|| v["output"].as_str());
    let created = v["time"]["created"].as_u64().filter(|at| *at > 0);
    let completed = v["time"]["completed"].as_u64().filter(|at| *at > 0);

    let (command, output) = match budget {
        None => {
            let mut resident = 0usize;
            charge(
                &mut resident,
                size_of::<Part>() + size_of::<Shell>() + command.len() + status.len(),
            )?;
            if let Some(text) = output
                && text.len() > crate::history::MAX_TOOL_TEXT_BYTES
            {
                return Err(crate::history::ResidentLimit.into());
            }
            (command.to_owned(), output.map(str::to_owned))
        }
        Some(budget) => {
            let base = size_of::<Shell>() + status.len();
            let max_cmd = budget.saturating_sub(base);
            let cmd_end = command.floor_char_boundary(command.len().min(max_cmd));
            let kept_output = output.map(|text| {
                let end =
                    text.floor_char_boundary(text.len().min(crate::history::MAX_TOOL_TEXT_BYTES));
                text[..end].to_owned()
            });
            (command[..cmd_end].to_owned(), kept_output)
        }
    };

    Ok(Shell {
        command,
        status: status.into(),
        exit,
        output,
        created,
        completed,
    })
}

pub(crate) struct PartBytes {
    pub(crate) bytes: usize,
    pub(crate) reasoning: usize,
    pub(crate) attachment: usize,
    pub(crate) media: usize,
    pub(crate) tool_text: usize,
}

pub(crate) fn part_bytes(parts: &[Part]) -> PartBytes {
    let mut totals = PartBytes {
        bytes: std::mem::size_of_val(parts),
        reasoning: 0,
        attachment: 0,
        media: 0,
        tool_text: 0,
    };
    for part in parts {
        match part {
            Part::Text(t) => totals.bytes += t.text.len(),
            Part::Reasoning(t) => {
                let len = t.text.len();
                totals.bytes += len;
                totals.reasoning += len;
            }
            Part::SubagentReport(r) => {
                totals.tool_text += r.body.len() + r.child.len() + r.state.len();
            }
            Part::System(s) => totals.bytes += s.description.len(),
            Part::Shell(s) => {
                totals.bytes += s.resident_bytes();
                totals.tool_text += s.output_bytes();
            }
            Part::Tool(t) => {
                totals.bytes += t.bytes;
                totals.tool_text += t.output_bytes;
                totals.media += t.media_bytes();
            }
            Part::Skill(s) => {
                let len = s.id.len() + s.skill_id.len() + s.name.len();
                totals.bytes += len;
                totals.attachment += len;
            }
            Part::File(f) => {
                let len = file_bytes(f);
                totals.bytes += len;
                totals.attachment += len;
            }
            Part::PriorUsage(_) => {}
        }
    }
    totals
}

pub fn bytes(parts: &[Part]) -> usize {
    std::mem::size_of_val(parts)
        + parts
            .iter()
            .map(|p| match p {
                Part::Text(t) => t.text.len(),
                Part::Reasoning(t) => t.text.len(),
                Part::SubagentReport(_) => 0,
                Part::System(s) => s.description.len(),
                Part::Shell(s) => s.resident_bytes(),
                Part::Tool(t) => t.bytes,
                Part::Skill(s) => s.id.len() + s.skill_id.len() + s.name.len(),
                Part::File(f) => file_bytes(f),
                Part::PriorUsage(_) => 0,
            })
            .sum::<usize>()
}

pub(crate) fn reasoning_bytes(parts: &[Part]) -> usize {
    parts
        .iter()
        .filter_map(|part| match part {
            Part::Reasoning(part) => Some(part.text.len()),
            _ => None,
        })
        .sum()
}

pub(crate) fn tool_text_bytes(parts: &[Part]) -> usize {
    parts
        .iter()
        .filter_map(|part| match part {
            Part::Tool(tool) => Some(tool.output_bytes),
            Part::Shell(shell) => Some(shell.output_bytes()),
            Part::SubagentReport(report) => {
                Some(report.body.len() + report.child.len() + report.state.len())
            }
            _ => None,
        })
        .sum()
}
pub fn attachment_bytes(parts: &[Part]) -> usize {
    parts
        .iter()
        .map(|part| match part {
            Part::File(f) => file_bytes(f),
            Part::Skill(s) => s.id.len() + s.skill_id.len() + s.name.len(),
            _ => 0,
        })
        .sum()
}

pub(crate) fn media_bytes(parts: &[Part]) -> usize {
    parts
        .iter()
        .map(|part| match part {
            Part::Tool(tool) => tool.media_bytes(),
            _ => 0,
        })
        .sum()
}
fn file_bytes(file: &File) -> usize {
    file.id.len()
        + file.mime.len()
        + file.name.as_ref().map_or(0, String::len)
        + file
            .picture
            .as_ref()
            .map_or(0, PictureSource::retained_bytes)
        + file
            .reference
            .as_ref()
            .map_or(0, |r| r.message.len() + r.sha256.len())
}
