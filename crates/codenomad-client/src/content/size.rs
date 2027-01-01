use super::{File, Part, PictureSource};
use serde_json::Value;
use std::mem::size_of;

pub(crate) fn json_bytes(v: &Value) -> usize {
    let (nodes, text) = resident_json(v);
    nodes.saturating_add(text)
}

pub(super) fn resident_json(v: &Value) -> (usize, usize) {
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

pub(super) fn bounded_tool_json(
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
            Part::PriorUsage(p) => totals.bytes += p.gap_bytes(),
            Part::TooLarge => {}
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
                Part::PriorUsage(p) => p.gap_bytes(),
                Part::TooLarge => 0,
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

#[cfg(test)]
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

#[cfg(test)]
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
