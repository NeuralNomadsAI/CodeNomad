use super::super::{Part, PictureSource, Tool, media, resident_json};
use super::execute::trim_execute_progress;
use super::{LIVE_BYTES, StreamState, measure, no_progress};
use crate::Message;
use serde_json::Value;
use std::{mem::size_of, sync::Arc};

pub(crate) enum Fit {
    Applied(Arc<Tool>),
    Settled(Arc<Tool>),
    Drop,
    Repair,
}

#[cfg(test)]
pub(super) fn apply(row: &mut Message, kind: &str, data: &Value) -> Fit {
    apply_at(row, kind, data, None)
}

fn extract_inline_text(items: &[Value], needs_backfill: &mut bool) -> Option<String> {
    let mut out = String::new();
    let mut fits = true;
    let mut text_count = 0usize;
    for item in items {
        if item["type"] != "text" {
            *needs_backfill = true;
            continue;
        }
        let Some(text) = item["text"].as_str() else {
            *needs_backfill = true;
            continue;
        };
        if !fits {
            continue;
        }
        let sep = usize::from(text_count > 0);
        let add = text.len().saturating_add(sep);
        if out.len().saturating_add(add) > LIVE_BYTES {
            fits = false;
            *needs_backfill = true;
            continue;
        }
        if sep > 0 {
            out.push('\n');
        }
        out.push_str(text);
        text_count += 1;
    }
    fits.then_some(out)
}

fn check_and_commit_tool_totals(
    totals: Option<&mut crate::history::RowTotals>,
    prior: &Tool,
    next: &Tool,
) -> bool {
    let Some(t) = totals else {
        return true;
    };
    let candidate = crate::history::RowTotals {
        resident: t
            .resident
            .saturating_sub(prior.bytes)
            .saturating_add(next.bytes),
        reasoning: t.reasoning,
        attachments: t.attachments,
        media: t
            .media
            .saturating_sub(prior.media_bytes())
            .saturating_add(next.media_bytes()),
        tool_text: t
            .tool_text
            .saturating_sub(prior.output_bytes)
            .saturating_add(next.output_bytes),
    };
    if candidate.within_limits().is_err() {
        return false;
    }
    *t = candidate;
    true
}

pub(crate) fn apply_at(row: &mut Message, kind: &str, data: &Value, at: Option<u64>) -> Fit {
    apply_inner(row, None, kind, data, at).0
}

pub(crate) fn apply_at_checked(
    row: &mut Message,
    totals: &mut crate::history::RowTotals,
    kind: &str,
    data: &Value,
    at: Option<u64>,
) -> (Fit, bool) {
    apply_inner(row, Some(totals), kind, data, at)
}

fn apply_inner(
    row: &mut Message,
    totals: Option<&mut crate::history::RowTotals>,
    kind: &str,
    data: &Value,
    at: Option<u64>,
) -> (Fit, bool) {
    // Durable tool checkpoints carry opaque restart state for Code Mode, not transcript UI changes.
    if kind == "session.tool.durable" {
        return (Fit::Drop, true);
    }
    let at = at.filter(|at| *at > 0);
    let Some(id) = data["id"]
        .as_str()
        .filter(|id| !id.is_empty() && id.len() <= 256)
    else {
        return (Fit::Repair, true);
    };
    let terminal = matches!(kind, "session.tool.success" | "session.tool.failed");
    if row.role != "assistant" || (row.completed && !terminal) {
        return (Fit::Drop, true);
    }
    let prior_idx = row
        .parts
        .iter()
        .position(|part| matches!(part, Part::Tool(tool) if tool.id == id));
    if kind == "session.tool.input.started" {
        if prior_idx.is_some() {
            return (Fit::Drop, true);
        }
        let Some(name) = data["name"].as_str().filter(|name| name.len() <= 256) else {
            return (Fit::Repair, true);
        };
        if row.display_parts().len() >= 1000 {
            return (Fit::Repair, true);
        }
        let mut tool = Tool {
            part_index: None,
            tool_ordinal: None,
            id: id.into(),
            name: name.into(),
            status: "streaming".into(),
            input: Value::String(String::new()),
            metadata: Value::Null,
            output: String::new(),
            error: String::new(),
            started: at,
            message_created: None,
            ended: None,
            pictures: Vec::new(),
            stream: StreamState::default(),
            bytes: 0,
            output_bytes: 0,
        };
        measure(&mut tool);
        if let Some(t) = totals {
            let added = size_of::<Part>().saturating_add(tool.bytes);
            let next_resident = t.resident.saturating_add(added);
            if next_resident > crate::history::MAX_BYTES {
                return (Fit::Applied(Arc::new(tool)), false);
            }
            t.resident = next_resident;
        }
        let tool = Arc::new(tool);
        row.append_fragment(Part::Tool(tool.clone()));
        return (Fit::Applied(tool), true);
    }
    let Some(prior_idx) = prior_idx else {
        return (Fit::Repair, true);
    };
    let mut media_budget = if kind == "session.tool.success" {
        media::remaining_image_bytes(&row.parts, Some(id))
    } else {
        0
    };
    let Part::Tool(prior) = &mut row.parts[prior_idx] else {
        unreachable!()
    };
    match kind {
        "session.tool.input.delta" | "session.tool.input.ended" => {
            if prior.status != "streaming" {
                return (Fit::Drop, true);
            }
            let append = kind.ends_with(".delta");
            if append && prior.stream.input_gapped {
                return (Fit::Drop, true);
            }
            let Some(next) = data[if append { "delta" } else { "text" }].as_str() else {
                Arc::make_mut(prior).stream.input_gapped = true;
                return (Fit::Repair, true);
            };
            let Value::String(ref old_input) = prior.input else {
                return (Fit::Repair, true);
            };
            let old_len = old_input.len();
            let new_input_len = if append {
                old_len.saturating_add(next.len())
            } else {
                next.len()
            };
            let new_bytes = prior
                .bytes
                .saturating_sub(old_len)
                .saturating_add(new_input_len);
            if new_bytes.saturating_add(prior.output_bytes) > LIVE_BYTES {
                Arc::make_mut(prior).stream.input_gapped = true;
                return (Fit::Repair, true);
            }
            if let Some(t) = totals {
                let next_resident = t
                    .resident
                    .saturating_sub(prior.bytes)
                    .saturating_add(new_bytes);
                if next_resident > crate::history::MAX_BYTES {
                    Arc::make_mut(prior).stream.input_gapped = true;
                    return (Fit::Applied(prior.clone()), false);
                }
                t.resident = next_resident;
            }
            let tool = Arc::make_mut(prior);
            tool.stream.input_gapped = false;
            if let Value::String(ref mut input) = tool.input {
                if !append {
                    input.clear();
                }
                input.push_str(next);
            }
            tool.bytes = new_bytes;
            return (Fit::Applied(prior.clone()), true);
        }
        "session.tool.called" => {
            if !matches!(prior.status.as_str(), "streaming" | "pending") || prior.ended.is_some() {
                return (Fit::Drop, true);
            }
            let mut tool = (**prior).clone();
            tool.status = "running".into();
            tool.started = at.or(tool.started);
            tool.input = data["input"].clone();
            tool.stream.input_gapped = false;
            tool.metadata = Value::Null;
            measure(&mut tool);
            if tool.bytes.saturating_add(tool.output_bytes) > LIVE_BYTES {
                return (Fit::Repair, true);
            }
            if !check_and_commit_tool_totals(totals, prior, &tool) {
                return (Fit::Applied(Arc::new(tool)), false);
            }
            let tool = Arc::new(tool);
            *prior = tool.clone();
            return (Fit::Applied(tool), true);
        }
        "session.tool.progress" => {
            if prior.ended.is_some() {
                return (Fit::Drop, true);
            }
            if prior.status != "running" {
                return (
                    if prior.status == "streaming" {
                        Fit::Repair
                    } else {
                        Fit::Drop
                    },
                    true,
                );
            }
            let mut tool = (**prior).clone();
            tool.metadata = data["metadata"].clone();
            tool.stream.trimmed_patches = Vec::new();
            measure(&mut tool);
            trim_execute_progress(&mut tool);
            if tool.bytes.saturating_add(tool.output_bytes) > LIVE_BYTES {
                return (Fit::Repair, true);
            }
            if !check_and_commit_tool_totals(totals, prior, &tool) {
                return (Fit::Applied(Arc::new(tool)), false);
            }
            let tool = Arc::new(tool);
            *prior = tool.clone();
            return (Fit::Applied(tool), true);
        }
        "session.tool.success" | "session.tool.failed" => {
            if !prior.is_active() {
                return (Fit::Drop, true);
            }
            let Some(ended) = at.or(prior.ended) else {
                return (Fit::Repair, true);
            };
            let mut needs_backfill =
                prior.status != "running" || row.completed || prior.started.is_none();
            let mut tool = (**prior).clone();
            tool.ended = Some(ended);
            tool.stream = StreamState::default();
            if data.get("truncated").and_then(Value::as_bool) == Some(true)
                || data
                    .get("omitted")
                    .is_some_and(|v| !v.is_null() && v != &Value::Bool(false))
            {
                needs_backfill = true;
            }
            if kind == "session.tool.success" {
                tool.status = "completed".into();
                if data
                    .get("attachments")
                    .and_then(Value::as_array)
                    .is_some_and(|items| !items.is_empty())
                {
                    needs_backfill = true;
                }
                if let Some(items) = data.get("content").and_then(Value::as_array) {
                    if let Some(out) = extract_inline_text(items, &mut needs_backfill) {
                        tool.output = out;
                    }
                    let live_pictures = media::tool_content_pictures(
                        items,
                        &row.id,
                        tool.part_index.unwrap_or(0),
                        &mut media_budget,
                    );
                    let mut images = live_pictures
                        .iter()
                        .filter(|picture| picture.is_image())
                        .peekable();
                    let replaces_images = images.peek().is_some()
                        && (images.all(|picture| picture.source != PictureSource::Unavailable)
                            || !tool.pictures.iter().any(|picture| {
                                picture.is_image() && picture.source != PictureSource::Unavailable
                            }));
                    let replaces_files = live_pictures.iter().any(|picture| !picture.is_image());
                    tool.pictures.retain(|picture| {
                        if picture.is_image() {
                            !replaces_images
                        } else {
                            !replaces_files
                        }
                    });
                    tool.pictures.extend(
                        live_pictures
                            .into_iter()
                            .filter(|picture| !picture.is_image() || replaces_images),
                    );
                } else {
                    needs_backfill = true;
                }
            } else {
                tool.status = "error".into();
                if data
                    .get("attachments")
                    .and_then(Value::as_array)
                    .is_some_and(|items| !items.is_empty())
                {
                    needs_backfill = true;
                }
                if let Some(content) = data.get("content").filter(|v| !v.is_null()) {
                    if let Some(items) = content.as_array() {
                        if let Some(out) = extract_inline_text(items, &mut needs_backfill) {
                            tool.output = out;
                        }
                    } else {
                        needs_backfill = true;
                    }
                }
                match data["error"]["message"]
                    .as_str()
                    .or_else(|| data["error"].as_str())
                {
                    Some(msg) if msg.len() <= LIVE_BYTES => {
                        tool.error = msg.into();
                    }
                    _ => {
                        needs_backfill = true;
                    }
                }
            }
            if let Some(meta) = data.get("metadata").filter(|m| !m.is_null()) {
                let (nodes, bytes) = resident_json(meta);
                if nodes.saturating_add(bytes) <= LIVE_BYTES {
                    tool.metadata = meta.clone();
                } else {
                    needs_backfill = true;
                }
            } else if !no_progress(&tool.metadata) {
                needs_backfill = true;
            }
            measure(&mut tool);
            if tool
                .bytes
                .saturating_add(tool.output_bytes)
                .saturating_add(tool.media_bytes())
                > LIVE_BYTES
            {
                // Keep settled status and frozen timer even when payload awaits HTTP.
                needs_backfill = true;
                tool.output.clear();
                tool.error.clear();
                tool.metadata = Value::Null;
                tool.pictures.clear();
                measure(&mut tool);
            }
            if !check_and_commit_tool_totals(totals, prior, &tool) {
                let tool = Arc::new(tool);
                let fit = if needs_backfill {
                    Fit::Settled(tool)
                } else {
                    Fit::Applied(tool)
                };
                return (fit, false);
            }
            let tool = Arc::new(tool);
            *prior = tool.clone();
            return (
                if needs_backfill {
                    Fit::Settled(tool)
                } else {
                    Fit::Applied(tool)
                },
                true,
            );
        }
        _ => return (Fit::Repair, true),
    }
}
