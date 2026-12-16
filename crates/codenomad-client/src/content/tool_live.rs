//! The native tool event transitions used before the authoritative page settles.
use super::{Part, Tool, media, resident_json};
use crate::Message;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{mem::size_of, sync::Arc};

const LIVE_BYTES: usize = 256 * 1024;

type TrimmedPatch = (usize, [u8; 32]);

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct StreamState {
    input_gapped: bool,
    trimmed_patches: Vec<TrimmedPatch>,
}

fn no_progress(metadata: &Value) -> bool {
    metadata.is_null() || metadata.as_object().is_some_and(|fields| fields.is_empty())
}

fn execute_calls(metadata: &Value) -> &[Value] {
    metadata["toolCalls"].as_array().map_or(&[], Vec::as_slice)
}

fn execute_files_array(metadata: &Value) -> Option<&[Value]> {
    metadata
        .get("files")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
}

#[cfg(test)]
fn execute_files(metadata: &Value) -> &[Value] {
    execute_files_array(metadata).unwrap_or(&[])
}

fn file_entry_path(file: &Value) -> Option<&str> {
    ["file", "relativePath", "filePath", "path"]
        .into_iter()
        .find_map(|key| file[key].as_str().filter(|p| !p.is_empty()))
}

fn has_file_patch(file: &Value) -> bool {
    file.get("patch").and_then(Value::as_str).is_some()
        || file.get("diff").and_then(Value::as_str).is_some()
}

fn merge_execute_files(
    published: Option<&[Value]>,
    live: &Tool,
    live_calls_ahead: bool,
    http_calls_ahead: bool,
) -> Option<Vec<Value>> {
    let saved = execute_files_array(&live.metadata)?;
    if http_calls_ahead {
        return None;
    }
    let use_saved = if live_calls_ahead {
        true
    } else {
        match published {
            None => !saved.is_empty(),
            Some(published) => saved.len() > published.len(),
        }
    };
    if !use_saved {
        return None;
    }
    let published = published.unwrap_or(&[]);
    let merged = saved
        .iter()
        .enumerate()
        .map(|(index, sse)| {
            let trimmed = &live.stream.trimmed_patches;
            if has_file_patch(sse) || !trimmed.iter().any(|&(i, _)| i == index) {
                return sse.clone();
            }
            let Some(path) = file_entry_path(sse) else {
                return sse.clone();
            };
            let Some(http) = published.iter().find(|http| {
                file_entry_path(http) == Some(path)
                    && http["status"] == sse["status"]
                    && http["additions"] == sse["additions"]
                    && http["deletions"] == sse["deletions"]
                    && has_file_patch(http)
            }) else {
                return sse.clone();
            };
            let mut combined = sse.clone();
            if let (Some(dst), Some(src)) = (combined.as_object_mut(), http.as_object()) {
                for key in ["patch", "diff"] {
                    // Repeated edits can have the same path and line counts.
                    if let Some(val) = src.get(key).and_then(Value::as_str)
                        && trimmed.contains(&(index, Sha256::digest(val).into()))
                    {
                        dst.insert(key.into(), val.into());
                    }
                }
            }
            combined
        })
        .collect();
    Some(merged)
}

fn drop_largest_fields(items: &mut [Value], keys: &[&str], mut over: usize) -> Vec<TrimmedPatch> {
    let mut trimmed = Vec::new();
    let mut by_size: Vec<(usize, &str, usize)> = items
        .iter()
        .enumerate()
        .flat_map(|(idx, item)| {
            let obj = item.as_object();
            keys.iter().filter_map(move |&key| {
                let value = obj?.get(key)?;
                let (nodes, bytes) = resident_json(value);
                let size = key
                    .len()
                    .saturating_add(size_of::<String>() * 2)
                    .saturating_add(nodes)
                    .saturating_add(bytes);
                Some((idx, key, size))
            })
        })
        .collect();
    by_size.sort_by(|a, b| b.2.cmp(&a.2));
    for (idx, key, size) in by_size {
        if over == 0 {
            break;
        }
        if let Some(fields) = items[idx].as_object_mut() {
            if let Some(Value::String(patch)) = fields.remove(key)
                && matches!(key, "patch" | "diff")
            {
                trimmed.push((idx, Sha256::digest(patch).into()));
                over = over.saturating_add(size_of::<TrimmedPatch>());
            }
            over = over.saturating_sub(size);
        }
    }
    trimmed
}

fn trim_execute_progress(tool: &mut Tool) {
    if tool.name != "execute" || tool.bytes.saturating_add(tool.output_bytes) <= LIVE_BYTES {
        return;
    }
    let over = tool
        .bytes
        .saturating_add(tool.output_bytes)
        .saturating_sub(LIVE_BYTES);
    if let Some(calls) = tool
        .metadata
        .as_object_mut()
        .and_then(|fields| fields.get_mut("toolCalls"))
        .and_then(Value::as_array_mut)
    {
        drop_largest_fields(calls, &["input"], over);
        measure(tool);
    }
    if tool.bytes.saturating_add(tool.output_bytes) > LIVE_BYTES
        && let Some(files) = tool
            .metadata
            .as_object_mut()
            .and_then(|fields| fields.get_mut("files"))
            .and_then(Value::as_array_mut)
    {
        let over = tool
            .bytes
            .saturating_add(tool.output_bytes)
            .saturating_sub(LIVE_BYTES);
        tool.stream.trimmed_patches = drop_largest_fields(files, &["patch", "diff"], over);
        measure(tool);
    }
}

pub(super) fn merge(live: &Arc<Tool>, fetched: &mut Arc<Tool>, images: &mut usize) {
    let replace = match (live.status.as_str(), fetched.status.as_str()) {
        ("streaming", "streaming" | "pending") => {
            if let Some(input) = live.input.as_str()
                && (fetched.input.is_null()
                    || fetched.input.as_str().is_some_and(|prefix| {
                        input.starts_with(prefix)
                            && (input != prefix
                                || live.stream.input_gapped
                                || fetched.status == "pending")
                    }))
            {
                let snapshot = Arc::make_mut(fetched);
                snapshot.input.clone_from(&live.input);
                snapshot.stream.input_gapped = live.stream.input_gapped;
                snapshot.status.clone_from(&live.status);
                measure(snapshot);
            }
            false
        }
        ("running", "streaming" | "pending") => true,
        ("completed" | "error", "streaming" | "pending" | "running") => true,
        ("running", "running")
            if no_progress(&fetched.metadata) && !no_progress(&live.metadata) =>
        {
            // Native history can retain the initial {} after SSE-only progress.
            let snapshot = Arc::make_mut(fetched);
            snapshot.metadata = live.metadata.clone();
            snapshot.stream.clone_from(&live.stream);
            measure(snapshot);
            false
        }
        ("running", "running") if live.name == "execute" && fetched.name == "execute" => {
            let saved = execute_calls(&live.metadata);
            let published = execute_calls(&fetched.metadata);
            if saved.len() >= published.len()
                && saved
                    .iter()
                    .zip(published)
                    .all(|(a, b)| a["tool"] == b["tool"])
            {
                let live_calls_ahead = saved.len() > published.len()
                    || published.iter().zip(saved).any(|(http, sse)| {
                        http["status"] == "running" && sse["status"] != "running"
                    });
                let http_calls_ahead = published
                    .iter()
                    .zip(saved)
                    .any(|(http, sse)| sse["status"] == "running" && http["status"] != "running");
                let calls = (!saved.is_empty()).then(|| {
                    published
                        .iter()
                        .zip(saved)
                        .map(|(http, sse)| {
                            if http["status"] == "running" && sse["status"] != "running" {
                                let mut merged = sse.clone();
                                if let (Some(dst), Some(src)) =
                                    (merged.as_object_mut(), http.as_object())
                                    && !dst.contains_key("input")
                                    && let Some(input) = src.get("input")
                                {
                                    dst.insert("input".into(), input.clone());
                                }
                                merged
                            } else {
                                http.clone()
                            }
                        })
                        .chain(saved.iter().skip(published.len()).cloned())
                        .collect()
                });
                let files = merge_execute_files(
                    execute_files_array(&fetched.metadata),
                    live,
                    live_calls_ahead,
                    http_calls_ahead,
                );
                if calls.is_some() || files.is_some() {
                    let snapshot = Arc::make_mut(fetched);
                    if let Some(fields) = snapshot.metadata.as_object_mut() {
                        if let Some(calls) = calls {
                            fields.insert("toolCalls".into(), Value::Array(calls));
                        }
                        if let Some(files) = files {
                            fields.insert("files".into(), Value::Array(files));
                            snapshot.stream.clone_from(&live.stream);
                        }
                    }
                    measure(snapshot);
                }
            }
            false
        }
        _ => false,
    };
    if replace {
        let index = fetched.part_index;
        let fetched_tool_ordinal = fetched.tool_ordinal;
        let fetched_started = fetched.started;
        let fetched_message_created = fetched.message_created;
        *fetched = live.clone();
        let merged = Arc::make_mut(fetched);
        merged.part_index = index;
        if merged.tool_ordinal.is_none() {
            merged.tool_ordinal = fetched_tool_ordinal;
        }
        if merged.started.is_none() {
            merged.started = fetched_started;
        }
        if merged.message_created.is_none() {
            merged.message_created = fetched_message_created;
        }
        media::fit_images(fetched, images);
    } else if fetched.is_active() {
        if live.is_active() && fetched.started.is_none() && live.started.is_some() {
            Arc::make_mut(fetched).started = live.started;
        }
        if fetched.ended.is_none() && live.ended.is_some() {
            Arc::make_mut(fetched).ended = live.ended;
        }
    }
}

pub(crate) enum Fit {
    Applied(Arc<Tool>),
    Settled(Arc<Tool>),
    Drop,
    Repair,
}

#[cfg(test)]
fn apply(row: &mut Message, kind: &str, data: &Value) -> Fit {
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
                        && (images
                            .all(|picture| picture.source != super::PictureSource::Unavailable)
                            || !tool.pictures.iter().any(|picture| {
                                picture.is_image()
                                    && picture.source != super::PictureSource::Unavailable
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

fn measure(tool: &mut Tool) {
    let (input_nodes, input_text) = resident_json(&tool.input);
    let (metadata_nodes, metadata_text) = resident_json(&tool.metadata);
    tool.bytes = size_of::<Tool>()
        + tool.id.len()
        + tool.name.len()
        + tool.status.len()
        + std::mem::size_of_val(tool.stream.trimmed_patches.as_slice())
        + input_nodes
        + input_text
        + metadata_nodes;
    tool.output_bytes = metadata_text + tool.output.len() + tool.error.len();
}

pub fn install(row: &mut Message, mut tool: Arc<Tool>) {
    if !tool.pictures.is_empty() {
        let mut images = media::remaining_image_bytes(&row.parts, Some(&tool.id));
        media::fit_images(&mut tool, &mut images);
    }
    if let Some(current) = row.parts.iter_mut().find_map(|part| match part {
        Part::Tool(current) if current.id == tool.id => Some(current),
        _ => None,
    }) {
        *current = tool;
    } else {
        row.append_fragment(Part::Tool(tool));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn large_execute_progress_keeps_statuses_and_pages_recover_missing_calls() {
        let row = |metadata| {
            crate::history::decode_message(&json!({
            "id":"row","type":"assistant","content":[
                {"type":"tool","id":"call","name":"execute","state":{"status":"running","input":{},"metadata":metadata}}
            ]
        })).unwrap()
        };
        let mut live = row(json!({}));
        let calls: Vec<_> = (0..4)
            .map(|index| {
                json!({
                    "tool":"write","status":if index == 3 {"running"} else {"completed"},
                    "input":{"filePath":format!("{index}.txt"),"content":"x".repeat(70 * 1024)}
                })
            })
            .collect();
        let Fit::Applied(tool) = apply(
            &mut live,
            "session.tool.progress",
            &json!({"id":"call","metadata":{"toolCalls":calls}}),
        ) else {
            panic!("large progress snapshot was lost")
        };
        assert_eq!(execute_calls(&tool.metadata).len(), 4);
        assert_eq!(tool.metadata["toolCalls"][3]["status"], "running");
        assert!(
            execute_calls(&tool.metadata)
                .iter()
                .all(|call| call["tool"] == "write")
        );
        assert!(
            execute_calls(&tool.metadata)
                .iter()
                .any(|call| call.get("input").is_none())
        );
        assert!(
            execute_calls(&tool.metadata)
                .iter()
                .any(|call| call.get("input").is_some())
        );
        assert!(tool.bytes + tool.output_bytes <= LIVE_BYTES);

        // Mixed sizes: only oversized inputs are dropped, keeping smaller call titles intact.
        let mut mixed = row(json!({}));
        let Fit::Applied(trimmed) = apply(
            &mut mixed,
            "session.tool.progress",
            &json!({"id":"call","metadata":{"toolCalls":[
                {"tool":"read","status":"completed","input":{"filePath":"small.rs"}},
                {"tool":"write","status":"running","input":{"filePath":"big.txt","content":"x".repeat(LIVE_BYTES)}}
            ]}}),
        ) else {
            panic!("mixed progress snapshot was lost")
        };
        assert_eq!(
            trimmed.metadata["toolCalls"][0]["input"]["filePath"],
            "small.rs"
        );
        assert!(trimmed.metadata["toolCalls"][1].get("input").is_none());
        assert!(trimmed.bytes + trimmed.output_bytes <= LIVE_BYTES);

        let mut behind = [Arc::new(row(
            json!({"title":"HTTP title","toolCalls":calls[..1]}),
        ))];
        crate::content::merge_page(&[Arc::new(live.clone())], &mut behind).unwrap();
        let Part::Tool(restored) = &behind[0].parts[0] else {
            panic!("tool part")
        };
        assert_eq!(execute_calls(&restored.metadata).len(), 4);
        assert_eq!(restored.metadata["title"], "HTTP title");
        assert_eq!(
            restored.metadata["toolCalls"][0]["input"]["content"]
                .as_str()
                .unwrap()
                .len(),
            70 * 1024
        );

        let older = row(json!({"toolCalls":calls[..1]}));
        let mut ahead = [Arc::new(row(json!({"toolCalls":calls})))];
        crate::content::merge_page(&[Arc::new(older)], &mut ahead).unwrap();
        let Part::Tool(restored) = &ahead[0].parts[0] else {
            panic!("tool part")
        };
        assert_eq!(execute_calls(&restored.metadata).len(), 4);
    }

    #[test]
    fn input_appends_but_progress_replaces() {
        let mut row =
            crate::history::decode_message(&json!({"id":"row","type":"assistant"})).unwrap();
        let events = [
            ("input.started", json!({"id":"call","name":"bash"})),
            ("input.delta", json!({"id":"call","delta":"{\"command\":"})),
            ("input.delta", json!({"id":"call","delta":"\"sample\"}"})),
        ];
        for (kind, data) in events {
            assert!(matches!(
                apply(&mut row, &format!("session.tool.{kind}"), &data),
                Fit::Applied(_)
            ));
        }
        let Part::Tool(tool) = &row.parts[0] else {
            panic!("tool part")
        };
        assert_eq!(tool.input, "{\"command\":\"sample\"}");
        for (kind, data) in [
            ("called", json!({"id":"call","input":{"command":"sample"}})),
            (
                "progress",
                json!({"id":"call","metadata":{"output":"first","title":"old"}}),
            ),
            (
                "progress",
                json!({"id":"call","metadata":{"output":"second"}}),
            ),
        ] {
            assert!(matches!(
                apply(&mut row, &format!("session.tool.{kind}"), &data),
                Fit::Applied(_)
            ));
        }
        let Part::Tool(tool) = &row.parts[0] else {
            panic!("tool part")
        };
        assert_eq!(tool.metadata, json!({"output":"second"}));
        assert!(matches!(
            apply(
                &mut row,
                "session.tool.input.delta",
                &json!({"id":"call","delta":"stale"})
            ),
            Fit::Drop
        ));
        assert!(matches!(
            apply(
                &mut row,
                "session.tool.progress",
                &json!({"id":"missing","metadata":{}})
            ),
            Fit::Repair
        ));
    }

    #[test]
    fn running_http_page_without_timestamp_preserves_live_start() {
        let mut live =
            crate::history::decode_message(&json!({"id":"row","type":"assistant"})).unwrap();
        assert!(matches!(
            apply_at(
                &mut live,
                "session.tool.input.started",
                &json!({"id":"call","name":"bash"}),
                Some(1_000)
            ),
            Fit::Applied(_)
        ));
        assert!(matches!(
            apply_at(
                &mut live,
                "session.tool.called",
                &json!({"id":"call","input":{"command":"sleep 5"}}),
                Some(2_000)
            ),
            Fit::Applied(_)
        ));
        let mut fetched = [Arc::new(
            crate::history::decode_message(&json!({
                "id":"row","type":"assistant","content":[
                    {"type":"tool","id":"call","name":"bash","state":{"status":"running","input":{"command":"sleep 5"}}}
                ]
            }))
            .unwrap(),
        )];
        crate::content::merge_page(&[Arc::new(live)], &mut fetched).unwrap();
        let Part::Tool(tool) = &fetched[0].parts[0] else {
            panic!("tool part")
        };
        assert_eq!(tool.started, Some(2_000));
    }

    #[test]
    fn tool_success_and_failed_settle_immediately_with_end_timestamp() {
        let mut live =
            crate::history::decode_message(&json!({"id":"row","type":"assistant"})).unwrap();
        assert!(matches!(
            apply_at(
                &mut live,
                "session.tool.input.started",
                &json!({"id":"a","name":"bash"}),
                Some(1_000)
            ),
            Fit::Applied(_)
        ));
        assert!(matches!(
            apply_at(
                &mut live,
                "session.tool.called",
                &json!({"id":"a","input":{"command":"echo hi"}}),
                Some(2_000)
            ),
            Fit::Applied(_)
        ));
        assert!(matches!(
            apply_at(
                &mut live,
                "session.tool.progress",
                &json!({"id":"a","metadata":{"output":"hi"}}),
                Some(2_500)
            ),
            Fit::Applied(_)
        ));
        let Fit::Settled(done) = apply_at(
            &mut live,
            "session.tool.success",
            &json!({"id":"a","content":[
                {"type":"text","text":"hi"},
                {"type":"file","name":"report.pdf","mime":"application/pdf","uri":"file:///report.pdf"},
                {"type":"file","name":"ready.png","mime":"image/png","uri":"https://example.test/ready.png"},
                {"type":"file","name":"absent.png","mime":"image/png","uri":"file:///absent.png"}
            ]}),
            Some(5_000),
        ) else {
            panic!("expected Settled")
        };
        assert_eq!(done.status, "completed");
        assert_eq!(done.started, Some(2_000));
        assert_eq!(done.ended, Some(5_000));
        assert_eq!(done.output, "hi");
        assert_eq!(done.metadata["output"], "hi");
        assert_eq!(done.pictures.len(), 3);
        assert!(!done.pictures[0].is_image());
        assert!(matches!(
            done.pictures[1].source,
            super::super::PictureSource::Http(_)
        ));

        // A stale running HTTP page must not revert a settled SSE tool or restart its timer.
        let mut stale = [Arc::new(
            crate::history::decode_message(&json!({
                "id":"row","type":"assistant","content":[
                    {"type":"tool","id":"a","name":"bash","time":{"ran":2000},"state":{"status":"running","input":{"command":"echo hi"}}}
                ]
            }))
            .unwrap(),
        )];
        crate::content::merge_page(&[Arc::new(live.clone())], &mut stale).unwrap();
        let Part::Tool(merged) = &stale[0].parts[0] else {
            panic!("tool part")
        };
        assert_eq!(merged.status, "completed");
        assert_eq!(merged.ended, Some(5_000));
        assert_eq!(merged.output, "hi");

        assert!(matches!(
            apply_at(
                &mut live,
                "session.tool.input.started",
                &json!({"id":"b","name":"bash"}),
                Some(6_000)
            ),
            Fit::Applied(_)
        ));
        assert!(matches!(
            apply_at(
                &mut live,
                "session.tool.called",
                &json!({"id":"b","input":{"command":"false"}}),
                Some(6_500)
            ),
            Fit::Applied(_)
        ));
        let Fit::Applied(failed) = apply_at(
            &mut live,
            "session.tool.failed",
            &json!({"id":"b","error":{"message":"exit 1"}}),
            Some(8_000),
        ) else {
            panic!("expected Applied for complete inline failed tool")
        };
        assert_eq!(failed.status, "error");
        assert_eq!(failed.error, "exit 1");
        assert_eq!(failed.ended, Some(8_000));

        // Even if `called` was missed and live stayed `streaming`, a running HTTP page inherits `ended`.
        assert!(matches!(
            apply_at(
                &mut live,
                "session.tool.input.started",
                &json!({"id":"c","name":"bash"}),
                Some(9_000)
            ),
            Fit::Applied(_)
        ));
        assert!(matches!(
            apply_at(
                &mut live,
                "session.tool.success",
                &json!({"id":"c"}),
                Some(11_000)
            ),
            Fit::Settled(_)
        ));
        let mut running_c = [Arc::new(
            crate::history::decode_message(&json!({
                "id":"row","type":"assistant","content":[
                    {"type":"tool","id":"c","name":"bash","time":{"ran":9500},"state":{"status":"running","input":{"command":"true"}}}
                ]
            }))
            .unwrap(),
        )];
        crate::content::merge_page(&[Arc::new(live)], &mut running_c).unwrap();
        let merged_c = running_c[0]
            .parts
            .iter()
            .find_map(|part| match part {
                Part::Tool(tool) if tool.id == "c" => Some(tool),
                _ => None,
            })
            .expect("merged tool c");
        assert_eq!(merged_c.ended, Some(11_000));

        // A terminal SSE event still settles a running tool on a completed assistant row.
        let mut done_row = crate::history::decode_message(&json!({
            "id":"done","type":"assistant","time":{"completed":12_000},"content":[
                {"type":"tool","id":"late","name":"bash","time":{"ran":10_000},"state":{"status":"running","input":{"command":"sleep 1"}}}
            ]
        }))
        .unwrap();
        let Fit::Settled(late) = apply_at(
            &mut done_row,
            "session.tool.success",
            &json!({"id":"late"}),
            Some(13_000),
        ) else {
            panic!("expected Settled on completed row")
        };
        assert_eq!(late.ended, Some(13_000));

        // Late called, progress or duplicate terminal events after settlement are dropped.
        assert!(matches!(
            apply_at(
                &mut done_row,
                "session.tool.progress",
                &json!({"id":"late","metadata":{"output":"overwrite"}}),
                Some(14_000)
            ),
            Fit::Drop
        ));
        assert!(matches!(
            apply_at(
                &mut done_row,
                "session.tool.failed",
                &json!({"id":"late"}),
                Some(15_000)
            ),
            Fit::Drop
        ));
        // Completed HTTP page that still reports the tool running preserves SSE ended.
        let mut stale_done = [Arc::new(
            crate::history::decode_message(&json!({
                "id":"done","type":"assistant","time":{"completed":12_000},"content":[
                    {"type":"tool","id":"late","name":"bash","time":{"ran":10_000},"state":{"status":"running","input":{"command":"sleep 1"}}}
                ]
            }))
            .unwrap(),
        )];
        crate::content::merge_page(&[Arc::new(done_row)], &mut stale_done).unwrap();
        let Part::Tool(merged_late) = &stale_done[0].parts[0] else {
            panic!("tool part")
        };
        assert_eq!(merged_late.ended, Some(13_000));

        // Oversized non-object execute metadata returns Repair without panicking, and equal-length
        // execute toolCalls preserve HTTP inputs while adopting settled SSE statuses.
        let mut exec_row =
            crate::history::decode_message(&json!({"id":"ex","type":"assistant"})).unwrap();
        assert!(matches!(
            apply_at(
                &mut exec_row,
                "session.tool.input.started",
                &json!({"id":"e1","name":"execute"}),
                Some(1_000)
            ),
            Fit::Applied(_)
        ));
        assert!(matches!(
            apply_at(
                &mut exec_row,
                "session.tool.called",
                &json!({"id":"e1","input":{"code":"1"}}),
                Some(1_500)
            ),
            Fit::Applied(_)
        ));
        assert!(matches!(
            apply_at(
                &mut exec_row,
                "session.tool.progress",
                &json!({"id":"e1","metadata":"x".repeat(LIVE_BYTES + 32)}),
                Some(1_600)
            ),
            Fit::Repair
        ));
        assert!(matches!(
            apply_at(
                &mut exec_row,
                "session.tool.progress",
                &json!({"id":"e1","metadata":{"toolCalls":[{"tool":"read","status":"completed"}]}}),
                Some(1_700)
            ),
            Fit::Applied(_)
        ));
        let mut exec_http = [Arc::new(
            crate::history::decode_message(&json!({
                "id":"ex","type":"assistant","content":[
                    {"type":"tool","id":"e1","name":"execute","state":{"status":"running",
                     "metadata":{"toolCalls":[{"tool":"read","status":"running","input":{"filePath":"a.rs"}}]}}}
                ]
            }))
            .unwrap(),
        )];
        crate::content::merge_page(&[Arc::new(exec_row)], &mut exec_http).unwrap();
        let Part::Tool(merged_exec) = &exec_http[0].parts[0] else {
            panic!("tool part")
        };
        assert_eq!(merged_exec.metadata["toolCalls"][0]["status"], "completed");
        assert_eq!(
            merged_exec.metadata["toolCalls"][0]["input"]["filePath"],
            "a.rs"
        );
    }

    #[test]
    fn durable_tool_checkpoint_events_are_dropped_without_triggering_repair() {
        let mut row =
            crate::history::decode_message(&json!({"id":"m1","type":"assistant"})).unwrap();
        assert!(matches!(
            apply_at(
                &mut row,
                "session.tool.input.started",
                &json!({"id":"t1","name":"execute"}),
                Some(1_000)
            ),
            Fit::Applied(_)
        ));
        assert!(matches!(
            apply_at(
                &mut row,
                "session.tool.called",
                &json!({"id":"t1","input":{"code":"1"}}),
                Some(1_100)
            ),
            Fit::Applied(_)
        ));
        assert!(matches!(
            apply_at(
                &mut row,
                "session.tool.durable",
                &json!({"id":"t1","data":{"checkpoint":1}}),
                Some(1_200)
            ),
            Fit::Drop
        ));
    }

    #[test]
    fn merge_page_preserves_fetched_tool_ordinal_when_live_sse_replaces_active_tool() {
        let mut live =
            crate::history::decode_message(&json!({"id":"step","type":"assistant"})).unwrap();
        assert!(matches!(
            apply_at(
                &mut live,
                "session.tool.input.started",
                &json!({"id":"pending","name":"read"}),
                Some(1_000)
            ),
            Fit::Applied(_)
        ));
        assert!(matches!(
            apply_at(
                &mut live,
                "session.tool.called",
                &json!({"id":"pending","input":{"filePath":"a.rs"}}),
                Some(1_500)
            ),
            Fit::Applied(_)
        ));
        // Simulate windowFilteredV1 returning an active tool with native toolOrdinal: 2
        // while live SSE state is newer (running vs streaming, or newer progress) with tool_ordinal: None.
        let mut fetched = [Arc::new(
            crate::history::decode_message(&json!({
                "id":"step","type":"assistant","time":{"completed":2_000},"content":[
                    {"type":"tool","id":"pending","name":"read","partIndex":3,"toolOrdinal":2,
                     "state":{"status":"streaming","input":{}}}
                ]
            }))
            .unwrap(),
        )];
        crate::content::merge_page(&[Arc::new(live)], &mut fetched).unwrap();
        let Part::Tool(merged) = &fetched[0].parts[0] else {
            panic!("tool part")
        };
        assert_eq!(merged.status, "running");
        assert_eq!(merged.part_index, Some(3));
        assert_eq!(merged.tool_ordinal, Some(2));
    }

    #[test]
    fn execute_live_files_survive_stale_reconcile_and_trim_when_oversized() {
        let row = |metadata| {
            crate::history::decode_message(&json!({
                "id":"row","type":"assistant","content":[
                    {"type":"tool","id":"call","name":"execute","state":{"status":"running","input":{"code":"run()"},"metadata":metadata}}
                ]
            }))
            .unwrap()
        };
        let patch_a1 = "@@ -1 +1 @@\n-old\n+v1\n";
        let patch_a2 = "@@ -1 +1,2 @@\n-old\n+v2\n+more\n";
        let patch_b = "@@ -0,0 +1 @@\n+new\n";

        let mut live = row(json!({}));
        let Fit::Applied(_) = apply(
            &mut live,
            "session.tool.progress",
            &json!({
                "id":"call",
                "metadata":{
                    "toolCalls":[
                        {"tool":"edit","status":"completed"},
                        {"tool":"write","status":"running"}
                    ],
                    "files":[
                        {"file":"src/a.rs","status":"modified","additions":2,"deletions":1,"patch":patch_a2},
                        {"file":"src/b.rs","status":"added","additions":1,"deletions":0,"patch":patch_b}
                    ]
                }
            }),
        ) else {
            panic!("expected live execute files progress to apply")
        };

        // Stale HTTP page without `files` preserves live `files` and `toolCalls`.
        let mut stale_no_files = [Arc::new(row(json!({
            "title":"HTTP title",
            "toolCalls":[{"tool":"edit","status":"running","input":{"filePath":"src/a.rs"}}]
        })))];
        crate::content::merge_page(&[Arc::new(live.clone())], &mut stale_no_files).unwrap();
        let Part::Tool(restored) = &stale_no_files[0].parts[0] else {
            panic!("tool part")
        };
        assert_eq!(restored.metadata["title"], "HTTP title");
        assert_eq!(execute_calls(&restored.metadata).len(), 2);
        assert_eq!(execute_files(&restored.metadata).len(), 2);
        assert_eq!(restored.metadata["files"][0]["patch"], patch_a2);
        assert_eq!(restored.metadata["files"][1]["file"], "src/b.rs");

        // Equal file count keeps newer live `files` when live `toolCalls` are ahead.
        let mut live_single = row(json!({}));
        let Fit::Applied(_) = apply(
            &mut live_single,
            "session.tool.progress",
            &json!({
                "id":"call",
                "metadata":{
                    "toolCalls":[{"tool":"edit","status":"completed"}],
                    "files":[{"file":"src/a.rs","status":"modified","additions":2,"deletions":1,"patch":patch_a2}]
                }
            }),
        ) else {
            panic!("expected single file progress to apply")
        };
        let mut stale_same_len = [Arc::new(row(json!({
            "toolCalls":[{"tool":"edit","status":"running"}],
            "files":[{"file":"src/a.rs","status":"modified","additions":1,"deletions":1,"patch":patch_a1}]
        })))];
        crate::content::merge_page(&[Arc::new(live_single)], &mut stale_same_len).unwrap();
        let Part::Tool(updated) = &stale_same_len[0].parts[0] else {
            panic!("tool part")
        };
        assert_eq!(updated.metadata["files"][0]["patch"], patch_a2);

        // Newer HTTP snapshot with more calls/files is not overwritten by older live state.
        let older_live = row(json!({
            "toolCalls":[{"tool":"edit","status":"completed"}],
            "files":[{"file":"src/a.rs","status":"modified","patch":patch_a1}]
        }));
        let mut ahead_http = [Arc::new(row(json!({
            "toolCalls":[
                {"tool":"edit","status":"completed"},
                {"tool":"write","status":"completed"}
            ],
            "files":[
                {"file":"src/a.rs","status":"modified","patch":patch_a2},
                {"file":"src/b.rs","status":"added","patch":patch_b}
            ]
        })))];
        crate::content::merge_page(&[Arc::new(older_live)], &mut ahead_http).unwrap();
        let Part::Tool(kept) = &ahead_http[0].parts[0] else {
            panic!("tool part")
        };
        assert_eq!(execute_files(&kept.metadata).len(), 2);
        assert_eq!(kept.metadata["files"][0]["patch"], patch_a2);

        // Files-only live progress merges into HTTP metadata without inventing empty `toolCalls`.
        let mut files_only_live = row(json!({}));
        let Fit::Applied(_) = apply(
            &mut files_only_live,
            "session.tool.progress",
            &json!({
                "id":"call",
                "metadata":{
                    "files":[{"file":"src/a.rs","status":"modified","patch":patch_a1}]
                }
            }),
        ) else {
            panic!("expected files-only progress")
        };
        let mut http_title_only = [Arc::new(row(json!({"title":"Running"})))];
        crate::content::merge_page(&[Arc::new(files_only_live)], &mut http_title_only).unwrap();
        let Part::Tool(merged_files_only) = &http_title_only[0].parts[0] else {
            panic!("tool part")
        };
        assert_eq!(merged_files_only.metadata["title"], "Running");
        assert!(merged_files_only.metadata.get("toolCalls").is_none());
        assert_eq!(execute_files(&merged_files_only.metadata).len(), 1);

        // Oversized progress trims `toolCalls[*].input` before touching `files[*].patch`.
        let mut trim_inputs_first = row(json!({}));
        let Fit::Applied(kept_patches) = apply(
            &mut trim_inputs_first,
            "session.tool.progress",
            &json!({
                "id":"call",
                "metadata":{
                    "toolCalls":[
                        {"tool":"write","status":"completed","input":{"content":"x".repeat(LIVE_BYTES)}}
                    ],
                    "files":[
                        {"file":"src/a.rs","status":"modified","additions":1,"deletions":1,"patch":patch_a1}
                    ]
                }
            }),
        ) else {
            panic!("expected input-trimmed progress to apply")
        };
        assert!(kept_patches.metadata["toolCalls"][0].get("input").is_none());
        assert_eq!(kept_patches.metadata["files"][0]["patch"], patch_a1);
        assert!(kept_patches.bytes + kept_patches.output_bytes <= LIVE_BYTES);

        // When `files[*].patch` itself exceeds LIVE_BYTES, only the oversized patch is dropped,
        // keeping smaller patches + file stats, and HTTP merge recovers the dropped patch.
        let huge_patch = format!("@@ -1 +1 @@\n-old\n+{}\n", "z".repeat(LIVE_BYTES));
        let mut trim_huge_patch = row(json!({}));
        let Fit::Applied(trimmed_files) = apply(
            &mut trim_huge_patch,
            "session.tool.progress",
            &json!({
                "id":"call",
                "metadata":{
                    "toolCalls":[
                        {"tool":"edit","status":"completed"},
                        {"tool":"write","status":"completed"}
                    ],
                    "files":[
                        {"file":"src/huge.rs","status":"modified","additions":1,"deletions":1,"patch":huge_patch},
                        {"file":"src/small.rs","status":"added","additions":1,"deletions":0,"patch":patch_b}
                    ]
                }
            }),
        ) else {
            panic!("expected patch-trimmed progress to apply")
        };
        assert!(trimmed_files.metadata["files"][0].get("patch").is_none());
        assert_eq!(trimmed_files.metadata["files"][0]["additions"], 1);
        assert_eq!(trimmed_files.metadata["files"][0]["deletions"], 1);
        assert_eq!(trimmed_files.metadata["files"][1]["patch"], patch_b);
        assert!(trimmed_files.bytes + trimmed_files.output_bytes <= LIVE_BYTES);

        let mut http_with_huge = [Arc::new(row(json!({
            "toolCalls":[{"tool":"edit","status":"completed"}],
            "files":[{"file":"src/huge.rs","status":"modified","additions":1,"deletions":1,"patch":huge_patch}]
        })))];
        crate::content::merge_page(&[Arc::new(trim_huge_patch)], &mut http_with_huge).unwrap();
        let Part::Tool(recovered) = &http_with_huge[0].parts[0] else {
            panic!("tool part")
        };
        assert_eq!(execute_files(&recovered.metadata).len(), 2);
        assert_eq!(recovered.metadata["files"][0]["patch"], huge_patch);
        assert_eq!(recovered.metadata["files"][1]["patch"], patch_b);
    }

    #[test]
    fn execute_files_shrinking_respects_which_side_is_ahead_on_tool_calls() {
        let row = |metadata| {
            crate::history::decode_message(&json!({
                "id":"row","type":"assistant","content":[
                    {"type":"tool","id":"call","name":"execute","state":{"status":"running","input":{"code":"run()"},"metadata":metadata}}
                ]
            }))
            .unwrap()
        };
        let patch_v1 = "@@ -1 +1 @@\n-old\n+v1\n";
        let patch_v2 = "@@ -1 +1,2 @@\n-old\n+v2\n+more\n";
        let tmp_patch = "@@ -0,0 +1 @@\n+tmp\n";

        // (a) Stale SSE (`bash` still running, 2 files) vs newer HTTP (`bash` completed, shrunk to 1 file or 0 files) -> keeps HTTP files.
        let stale_sse = row(json!({
            "toolCalls":[{"tool":"bash","status":"running"}],
            "files":[
                {"file":"src/a.rs","status":"modified","additions":1,"deletions":1,"patch":patch_v1},
                {"file":"tmp.txt","status":"added","additions":1,"deletions":0,"patch":tmp_patch}
            ]
        }));
        let mut newer_http_shrunk = [Arc::new(row(json!({
            "toolCalls":[{"tool":"bash","status":"completed"}],
            "files":[
                {"file":"src/a.rs","status":"modified","additions":2,"deletions":1,"patch":patch_v2}
            ]
        })))];
        crate::content::merge_page(&[Arc::new(stale_sse.clone())], &mut newer_http_shrunk).unwrap();
        let Part::Tool(merged) = &newer_http_shrunk[0].parts[0] else {
            panic!("tool part")
        };
        assert_eq!(merged.metadata["toolCalls"][0]["status"], "completed");
        assert_eq!(execute_files(&merged.metadata).len(), 1);
        assert_eq!(merged.metadata["files"][0]["patch"], patch_v2);

        let mut newer_http_empty = [Arc::new(row(json!({
            "toolCalls":[{"tool":"bash","status":"completed"}],
            "files":[]
        })))];
        crate::content::merge_page(&[Arc::new(stale_sse)], &mut newer_http_empty).unwrap();
        let Part::Tool(merged_empty) = &newer_http_empty[0].parts[0] else {
            panic!("tool part")
        };
        assert_eq!(execute_files(&merged_empty.metadata).len(), 0);

        // (b) Newer SSE (`bash` completed, shrunk to 1 file or 0 files) vs stale HTTP (`bash` running, 2 files) -> keeps SSE files.
        let newer_sse_shrunk = row(json!({
            "toolCalls":[{"tool":"bash","status":"completed"}],
            "files":[
                {"file":"src/a.rs","status":"modified","additions":2,"deletions":1,"patch":patch_v2}
            ]
        }));
        let mut stale_http = [Arc::new(row(json!({
            "toolCalls":[{"tool":"bash","status":"running"}],
            "files":[
                {"file":"src/a.rs","status":"modified","additions":1,"deletions":1,"patch":patch_v1},
                {"file":"tmp.txt","status":"added","additions":1,"deletions":0,"patch":tmp_patch}
            ]
        })))];
        crate::content::merge_page(&[Arc::new(newer_sse_shrunk)], &mut stale_http).unwrap();
        let Part::Tool(merged_sse) = &stale_http[0].parts[0] else {
            panic!("tool part")
        };
        assert_eq!(merged_sse.metadata["toolCalls"][0]["status"], "completed");
        assert_eq!(execute_files(&merged_sse.metadata).len(), 1);
        assert_eq!(merged_sse.metadata["files"][0]["patch"], patch_v2);

        let newer_sse_empty = row(json!({
            "toolCalls":[{"tool":"bash","status":"completed"}],
            "files":[]
        }));
        let mut stale_http_for_empty = [Arc::new(row(json!({
            "toolCalls":[{"tool":"bash","status":"running"}],
            "files":[
                {"file":"src/a.rs","status":"modified","additions":1,"deletions":1,"patch":patch_v1},
                {"file":"tmp.txt","status":"added","additions":1,"deletions":0,"patch":tmp_patch}
            ]
        })))];
        crate::content::merge_page(&[Arc::new(newer_sse_empty)], &mut stale_http_for_empty)
            .unwrap();
        let Part::Tool(merged_sse_empty) = &stale_http_for_empty[0].parts[0] else {
            panic!("tool part")
        };
        assert_eq!(execute_files(&merged_sse_empty.metadata).len(), 0);
        assert_eq!(merged_sse_empty.metadata["files"], json!([]));

        // A trimmed newer v2 entry with changed stats must not inherit an older v1 HTTP patch.
        let trimmed_v2_sse = row(json!({
            "toolCalls":[{"tool":"bash","status":"completed"}],
            "files":[
                {"file":"src/a.rs","status":"modified","additions":5,"deletions":2}
            ]
        }));
        let mut stale_http_v1 = [Arc::new(row(json!({
            "toolCalls":[{"tool":"bash","status":"running"}],
            "files":[
                {"file":"src/a.rs","status":"modified","additions":1,"deletions":1,"patch":patch_v1}
            ]
        })))];
        crate::content::merge_page(&[Arc::new(trimmed_v2_sse)], &mut stale_http_v1).unwrap();
        let Part::Tool(no_stale_patch) = &stale_http_v1[0].parts[0] else {
            panic!("tool part")
        };
        assert_eq!(no_stale_patch.metadata["files"][0]["additions"], 5);
        assert!(no_stale_patch.metadata["files"][0].get("patch").is_none());
    }
}
