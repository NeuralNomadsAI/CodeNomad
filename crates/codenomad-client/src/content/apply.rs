use super::{
    Part, Reasoning, ReasoningEvent, Text, TextEvent, TextFit, TextProvenance, ToolFit, apply_text,
    reasoning, text::mark_missing_start, text_body, tool_live,
};
use crate::history::Result;
use serde_json::Value;
use std::{mem::size_of, sync::Arc};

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

#[cfg(all(test, not(target_arch = "wasm32")))]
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
        Remove(usize),
        Delta { index: usize, text_len: usize },
        Replace { index: usize, part: Text },
        None,
    }
    let old_body_len = resident[row_idx].body.len();
    let old_parts_len = resident[row_idx].parts.len();
    let undo = {
        let row = &resident[row_idx];
        match event {
            TextEvent::Start { .. } => Undo::Remove(row.display_parts().len()),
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
                Undo::Remove(_) => {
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
                Undo::Remove(index) => {
                    row.parts.remove(index);
                    mark_missing_start(&mut row.parts);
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

#[cfg(all(test, not(target_arch = "wasm32")))]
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
        Remove(usize),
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
            ReasoningEvent::Start { .. } => Undo::Remove(row.display_parts().len()),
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
                Undo::Remove(_) => {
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
                Undo::Remove(index) => {
                    row.parts.remove(index);
                }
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
