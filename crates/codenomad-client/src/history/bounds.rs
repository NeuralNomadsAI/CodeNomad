use super::{
    MAX_BYTES, MAX_ROWS, MAX_TOOL_TEXT_BYTES, ReasoningLimit, ResidentLimit, Result, Row,
    WINDOW_BYTES, row_resident_bytes,
};
use crate::{
    Message,
    content::{Part, Text, TextProvenance},
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{collections::HashSet, sync::Arc};

pub(super) fn trim_window(
    rows: &[Row],
    anchor: usize,
    bias_older: bool,
    kind: &Value,
) -> (usize, usize) {
    let (mut start, mut end) = (anchor, anchor + 1);
    // A continuation retains its overlap anchor and makes progress.
    start -= usize::from(kind == "before" && start > 0);
    end += usize::from(kind == "after" && end < rows.len());
    let mut left_resident = MAX_BYTES.saturating_sub(resident_bytes(&rows[start..end]));
    let mut left_reasoning = MAX_BYTES.saturating_sub(reasoning_bytes(&rows[start..end]));
    let mut left_attachments = WINDOW_BYTES.saturating_sub(attachment_bytes(&rows[start..end]));
    let mut left_media = WINDOW_BYTES.saturating_sub(media_bytes(&rows[start..end]));
    let mut left_tool_text = MAX_TOOL_TEXT_BYTES.saturating_sub(tool_text_bytes(&rows[start..end]));
    loop {
        let previous = (start, end);
        for take_older in [bias_older, !bias_older] {
            if end - start >= MAX_ROWS {
                break;
            }
            let index = if take_older {
                start.checked_sub(1)
            } else {
                (end < rows.len()).then_some(end)
            };
            if let Some(index) = index {
                let row = &rows[index];
                let resident = row_resident_bytes(row);
                let reasoning = crate::content::reasoning_bytes(&row.parts);
                let attachments = crate::content::attachment_bytes(&row.parts);
                let media = crate::content::media_bytes(&row.parts);
                let tool_text = crate::content::tool_text_bytes(&row.parts);
                if resident <= left_resident
                    && reasoning <= left_reasoning
                    && attachments <= left_attachments
                    && media <= left_media
                    && tool_text <= left_tool_text
                {
                    left_resident -= resident;
                    left_reasoning -= reasoning;
                    left_attachments -= attachments;
                    left_media -= media;
                    left_tool_text -= tool_text;
                    if take_older {
                        start -= 1;
                    } else {
                        end += 1;
                    }
                }
            }
        }
        if previous == (start, end) {
            return previous;
        }
    }
}

pub(super) fn bound_window_rows(rows: &mut [Row]) {
    if resident_bytes(rows) <= MAX_BYTES || rows.is_empty() {
        return;
    }
    // Water-fill: rows that already fit within their fair share keep their full size,
    // so zero-cost rows (e.g. `idle`) never shrink an oversized anchor.
    let sizes: Vec<usize> = rows.iter().map(|r| row_resident_bytes(r)).collect();
    let mut remaining = MAX_BYTES;
    let mut pending: Vec<usize> = (0..rows.len()).collect();
    let mut caps = vec![0usize; rows.len()];
    while !pending.is_empty() {
        let share = remaining / pending.len();
        let (small, large): (Vec<usize>, Vec<usize>) =
            pending.into_iter().partition(|&i| sizes[i] <= share);
        if small.is_empty() {
            let extra = remaining % large.len();
            for (pos, idx) in large.into_iter().enumerate() {
                caps[idx] = share + usize::from(pos < extra);
            }
            break;
        }
        for idx in small {
            caps[idx] = sizes[idx];
            remaining -= sizes[idx];
        }
        pending = large;
    }
    for (i, row) in rows.iter_mut().enumerate() {
        if sizes[i] > caps[i] {
            *row = Arc::new(bound_message(row, caps[i]));
        }
    }
}

pub(super) fn bound_message(row: &Message, budget: usize) -> Message {
    if row_resident_bytes(row) <= budget {
        return row.clone();
    }
    let mut out = row.clone();
    let derives_body = !matches!(
        out.role.as_str(),
        "user" | "system" | "compaction" | "shell"
    );
    let max_parts = budget / size_of::<Part>();
    out.parts.truncate(max_parts);
    if out.role == "user"
        && out.body.len() > budget.saturating_sub(std::mem::size_of_val(out.parts.as_slice()))
    {
        // Charge the truncation marker to this row's share, just like the attachment slots.
        out.parts.truncate(max_parts.saturating_sub(1));
        out.parts.push(Part::Text(Text {
            user_digest: Some(Sha256::digest(out.body.as_bytes()).into()),
            bounded: true,
            ..Text::new(None, String::new(), TextProvenance::Partial)
        }));
    }
    let parts_overhead = std::mem::size_of_val(out.parts.as_slice());
    let mut remaining = budget.saturating_sub(parts_overhead);
    if let Some(Part::PriorUsage(p)) = out.parts.last_mut() {
        if p.gap_bytes() > remaining {
            p.prior_gap = None;
        }
        remaining -= p.gap_bytes();
    }
    if !derives_body {
        let end = out.body.floor_char_boundary(out.body.len().min(remaining));
        out.body.truncate(end);
        if out.role == "user" {
            out.body.shrink_to_fit();
        }
        remaining = remaining.saturating_sub(out.body.len());
    }
    let mut text_parts = 0usize;
    let mut bounded_parts = Vec::with_capacity(out.parts.len());
    for part in out.parts {
        match part {
            crate::content::Part::Text(mut text) => {
                if derives_body {
                    let sep = usize::from(text_parts > 0);
                    if remaining < sep {
                        continue;
                    }
                    let max_text = (remaining - sep) / 2;
                    if text.text.len() > max_text {
                        let end = text.text.floor_char_boundary(max_text);
                        text.text.truncate(end);
                    }
                    remaining -= text.text.len() * 2 + sep;
                    text_parts += 1;
                } else {
                    if text.text.len() > remaining {
                        let end = text.text.floor_char_boundary(remaining);
                        text.text.truncate(end);
                    }
                    remaining -= text.text.len();
                }
                bounded_parts.push(crate::content::Part::Text(text));
            }
            crate::content::Part::Tool(tool) => {
                if tool.resident_bytes() <= remaining {
                    remaining -= tool.resident_bytes();
                    bounded_parts.push(crate::content::Part::Tool(tool));
                } else if tool.min_resident_bytes() <= remaining {
                    let trimmed = tool.with_resident_budget(remaining);
                    remaining = remaining.saturating_sub(trimmed.resident_bytes());
                    bounded_parts.push(crate::content::Part::Tool(Arc::new(trimmed)));
                }
            }
            crate::content::Part::System(mut ctx) => {
                if ctx.description.len() > remaining {
                    let end = ctx.description.floor_char_boundary(remaining);
                    ctx.description.truncate(end);
                }
                remaining -= ctx.description.len();
                bounded_parts.push(crate::content::Part::System(ctx));
            }
            crate::content::Part::Shell(shell) => {
                if shell.resident_bytes() <= remaining {
                    remaining -= shell.resident_bytes();
                    bounded_parts.push(crate::content::Part::Shell(shell));
                } else if shell.min_resident_bytes() <= remaining {
                    let trimmed = shell.with_resident_budget(remaining);
                    remaining = remaining.saturating_sub(trimmed.resident_bytes());
                    bounded_parts.push(crate::content::Part::Shell(Arc::new(trimmed)));
                }
            }
            other => bounded_parts.push(other),
        }
    }
    out.parts = bounded_parts;
    if derives_body {
        out.body = crate::content::text_body(&out.parts);
    }
    out
}

fn resident_bytes(rows: &[Row]) -> usize {
    rows.iter().map(|row| row_resident_bytes(row)).sum()
}

pub(super) fn reasoning_bytes(rows: &[Row]) -> usize {
    rows.iter()
        .map(|row| crate::content::reasoning_bytes(&row.parts))
        .sum()
}

fn attachment_bytes(rows: &[Row]) -> usize {
    rows.iter()
        .map(|row| crate::content::attachment_bytes(&row.parts))
        .sum()
}

fn media_bytes(rows: &[Row]) -> usize {
    rows.iter()
        .map(|row| crate::content::media_bytes(&row.parts))
        .sum()
}

fn tool_text_bytes(rows: &[Row]) -> usize {
    rows.iter()
        .map(|row| crate::content::tool_text_bytes(&row.parts))
        .sum()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct RowTotals {
    pub(crate) resident: usize,
    pub(crate) reasoning: usize,
    pub(crate) attachments: usize,
    pub(crate) media: usize,
    pub(crate) tool_text: usize,
}

impl RowTotals {
    pub(crate) fn of_row(row: &Message) -> Self {
        let b = crate::content::part_bytes(&row.parts);
        Self {
            resident: row
                .body
                .len()
                .saturating_add(b.bytes)
                .saturating_sub(b.attachment)
                .saturating_sub(b.reasoning),
            reasoning: b.reasoning,
            attachments: b.attachment,
            media: b.media,
            tool_text: b.tool_text,
        }
    }

    pub(crate) fn of_rows(rows: &[Row]) -> Self {
        let mut totals = Self::default();
        for row in rows {
            totals.add_assign(Self::of_row(row));
        }
        totals
    }

    pub(crate) fn add(self, other: Self) -> Self {
        Self {
            resident: self.resident.saturating_add(other.resident),
            reasoning: self.reasoning.saturating_add(other.reasoning),
            attachments: self.attachments.saturating_add(other.attachments),
            media: self.media.saturating_add(other.media),
            tool_text: self.tool_text.saturating_add(other.tool_text),
        }
    }

    pub(crate) fn add_assign(&mut self, other: Self) {
        *self = self.add(other);
    }

    pub(crate) fn within_limits(&self) -> Result<()> {
        if self.resident > MAX_BYTES {
            return Err(ResidentLimit.into());
        }
        if self.reasoning > WINDOW_BYTES {
            return Err(ReasoningLimit.into());
        }
        if self.attachments > WINDOW_BYTES {
            return Err("resident attachments exceed their bound".into());
        }
        if self.media > WINDOW_BYTES {
            return Err("resident image references exceed their bound".into());
        }
        if self.tool_text > MAX_TOOL_TEXT_BYTES {
            return Err("resident tool text limit reached".into());
        }
        Ok(())
    }
}

pub fn check(rows: &[Row]) -> Result<()> {
    if rows.len() > MAX_ROWS {
        return Err(ResidentLimit.into());
    }
    RowTotals::of_rows(rows).within_limits()?;
    let mut ids = HashSet::with_capacity(rows.len());
    if rows.iter().any(|row| !ids.insert(&row.id)) {
        return Err("duplicate native row".into());
    }
    Ok(())
}
