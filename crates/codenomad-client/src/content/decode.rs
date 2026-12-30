use super::{
    Part, ProjectionMetadata, Shell, SystemContext, Text, TextProvenance, Tool, Usage, media,
    reasoning,
    size::{bounded_tool_json, resident_json},
    subagent, user,
};
use crate::history::Result;
use serde_json::Value;
use std::{mem::size_of, sync::Arc};

fn prior_gap(v: &Value) -> Option<(Box<str>, Usage)> {
    v["priorGapAfter"]
        .as_str()
        .filter(|id| crate::history::valid_id(id))
        .zip(v.get("priorGapUsage").and_then(Usage::decode))
        .map(|(id, usage)| (id.into(), usage))
}

pub(crate) fn notice_gap(v: &Value) -> Option<Part> {
    Some(Part::PriorUsage(ProjectionMetadata {
        prior_gap: Some(prior_gap(v)?),
        ..Default::default()
    }))
}

fn projection_metadata(v: &Value, parts: &[Value]) -> Option<ProjectionMetadata> {
    if v["type"] != "assistant" {
        return None;
    }
    let prior = v.get("priorTurnUsage").and_then(Usage::decode);
    let prior_turn_complete = prior.is_some() && v["priorTurnComplete"] == true;
    let prior_gap = prior_gap(v);
    let completed = !v["time"]["completed"].is_null();
    let separated_answer = completed && v["separatedAnswer"] == true;
    let position = |key: &str| {
        v.get(key)
            .filter(|_| completed)
            .and_then(Value::as_u64)
            .and_then(|n| usize::try_from(n).ok())
    };
    let continuation_part_index = position("continuationPartIndex");
    // Assistant files bound usage without allocating attachment slots or splitting visual runs.
    let mut named_file_bounds = None;
    let mut slots = 0;
    for part in parts {
        match part["type"].as_str() {
            Some("tool" | "reasoning") => slots += 1,
            Some("text") if part["text"].is_string() => slots += 1,
            Some("file") if part["name"].as_str().is_some_and(|name| !name.is_empty()) => {
                named_file_bounds.get_or_insert((slots, slots)).1 = slots;
            }
            _ => {}
        }
    }
    let hidden_technical_after = position("hiddenTechnicalAfter").filter(|&n| n <= slots);
    if prior.is_none()
        && prior_gap.is_none()
        && hidden_technical_after.is_none()
        && named_file_bounds.is_none()
        && continuation_part_index.is_none()
        && !separated_answer
    {
        return None;
    }
    Some(ProjectionMetadata {
        has_prior: prior.is_some(),
        prior: prior.unwrap_or_default(),
        prior_turn_complete,
        prior_gap,
        hidden_technical_after,
        named_file_bounds,
        separated_answer,
        continuation_part_index,
    })
}

pub fn decode(v: &Value) -> Result<Vec<Part>> {
    if v["tooLarge"] == true {
        let mut parts = vec![Part::TooLarge];
        parts.extend(projection_metadata(v, &[]).map(Part::PriorUsage));
        return Ok(parts);
    }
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
                    missing_next: false,
                    user_digest: None,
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
            let output_text_bytes = text_parts
                .clone()
                .map(|text| text.len() + 1)
                .sum::<usize>()
                .saturating_sub(1);
            let output_bytes = metadata_text + error.len() + output_text_bytes;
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
            let mut output = String::with_capacity(output_text_bytes);
            for (idx, text) in text_parts.enumerate() {
                if idx > 0 {
                    output.push('\n');
                }
                output.push_str(text);
            }
            result.push(Part::Tool(Arc::new(Tool {
                part_index: Some(native_index),
                tool_ordinal,
                id: id.into(),
                name: name.into(),
                status: status.into(),
                input: state["input"].clone(),
                metadata: state["metadata"].clone(),
                output,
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
                stream: Default::default(),
                bytes,
                output_bytes,
            })));
        }
    }
    if let Some(usage) = projection_metadata(v, parts) {
        charge(&mut resident, usage.resident_bytes())?;
        result.push(Part::PriorUsage(usage));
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
    let usage = projection_metadata(v, parts).filter(|p| budget >= p.resident_bytes());
    let budget = budget - usage.as_ref().map_or(0, ProjectionMetadata::resident_bytes);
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
                    missing_next: false,
                    user_digest: None,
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
                stream: Default::default(),
                bytes,
                output_bytes,
            })));
        }
    }
    result.extend(usage.map(Part::PriorUsage));
    Ok(result)
}

fn charge(resident: &mut usize, added: usize) -> Result<()> {
    *resident = resident.saturating_add(added);
    if *resident > crate::history::MAX_BYTES {
        return Err(crate::history::ResidentLimit.into());
    }
    Ok(())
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
