//! Outline entry shapes, projection modes (`outline`, `outlineLayout`, `outlineLayoutToolsV1`)
//! and display-layout compression (`MESSAGE_DISPLAY_*`).
use super::parse::{RawPart, bounded_tool_name};
use serde::{Deserialize, Serialize};

const MESSAGE_DISPLAY_LIMIT: usize = 1000;
const MESSAGE_DISPLAY_HEAD: usize = 500;
const MESSAGE_DISPLAY_TAIL: usize = 500;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LayoutMode {
    /// `outline` (`layouts = false`)
    #[cfg_attr(not(test), allow(dead_code))]
    Basic,
    /// `outlineLayout` (`layouts = true`)
    Layout,
    /// `outlineLayoutToolsV1` (`layouts = "tools"`)
    Tools,
}

impl LayoutMode {
    pub(super) fn digest_tag(self) -> &'static str {
        match self {
            LayoutMode::Basic => "false",
            LayoutMode::Layout => "true",
            LayoutMode::Tools => "tools",
        }
    }

    pub(super) fn has_layout(self) -> bool {
        !matches!(self, LayoutMode::Basic)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Cursor {
    pub(super) after: i64,
    pub(super) through: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct KnownCheckpoint {
    pub(super) after: i64,
    pub(super) through: i64,
    pub(super) digest: String,
}

#[derive(Clone, Debug)]
pub(super) struct OutlineRequest {
    pub(super) session_id: String,
    pub(super) cursor: Option<Cursor>,
    pub(super) start_after: i64,
    pub(super) known: Vec<KnownCheckpoint>,
    pub(super) mode: LayoutMode,
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct OutlineCheckpointOut {
    pub(super) after: i64,
    pub(super) through: i64,
    pub(super) digest: String,
    pub(super) changed: bool,
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct Omitted {
    pub(super) reasoning: usize,
    pub(super) text: usize,
    pub(super) continues: bool,
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct OutlineEntry {
    pub(super) id: String,
    pub(super) seq: i64,
    #[serde(rename = "type")]
    pub(super) kind: String,
    pub(super) tools: usize,
    pub(super) reasoning: usize,
    pub(super) text: usize,
    #[serde(rename = "toolName", skip_serializing_if = "Option::is_none")]
    pub(super) tool_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) layout: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) omitted: Option<Omitted>,
    #[serde(rename = "toolNames", skip_serializing_if = "Option::is_none")]
    pub(super) tool_names: Option<Vec<String>>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "status")]
pub(super) enum OutlineResult {
    #[serde(rename = "blocked")]
    Blocked { reason: &'static str },
    #[serde(rename = "outline")]
    Outline { entries: Vec<OutlineEntry>, checkpoints: Vec<OutlineCheckpointOut>, total: i64, cursor: Option<Cursor> },
}

pub(super) fn display_layout<'a, F>(
    kinds: &str,
    tool_names_lookup: Option<F>,
) -> (String, Option<Omitted>, Option<Vec<String>>)
where
    F: Fn(usize) -> Option<&'a str>,
{
    let omitting = kinds.len() > MESSAGE_DISPLAY_LIMIT;
    let tail_start = kinds.len().saturating_sub(MESSAGE_DISPLAY_TAIL);
    let mut omitted = Omitted { reasoning: 0, text: 0, continues: false };
    let mut tool_names = tool_names_lookup.as_ref().map(|_| Vec::new());
    let mut previous: u8 = 0;
    let mut head = String::new();
    let mut tail = String::new();

    for (index, &b) in kinds.as_bytes().iter().enumerate() {
        if b != b'T' && b != b'R' && b != b'X' {
            continue;
        }
        let starts = b == b'X' || b != previous;
        previous = b;
        if !omitting || index < MESSAGE_DISPLAY_HEAD {
            if starts {
                head.push(b as char);
            }
        } else if index < tail_start {
            if starts && b != b'X' {
                if b == b'R' {
                    omitted.reasoning += 1;
                } else {
                    omitted.text += 1;
                }
            }
            continue;
        } else {
            if tail.is_empty() && !starts {
                omitted.continues = true;
            }
            if starts || tail.is_empty() {
                tail.push(b as char);
            }
        }
        if let (Some(out), Some(lookup)) = (tool_names.as_mut(), tool_names_lookup.as_ref())
            && b == b'X'
        {
            out.push(bounded_tool_name(lookup(index)));
        }
    }

    if omitting {
        let mut layout = String::with_capacity(head.len() + 1 + tail.len());
        layout.push_str(&head);
        layout.push('-');
        layout.push_str(&tail);
        (layout, Some(omitted), tool_names)
    } else {
        (head, None, tool_names)
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_assistant_entry(
    id: String,
    seq: i64,
    kind: String,
    active: bool,
    mode: LayoutMode,
    parts: &[RawPart],
    kinds_buf: &mut String,
    tool_names_by_idx: &mut Vec<(usize, Option<String>)>,
) -> OutlineEntry {
    kinds_buf.clear();
    tool_names_by_idx.clear();

    let mut tools = 0usize;
    let mut reasoning = 0usize;
    let mut text = 0usize;
    let mut first_name: Option<&str> = None;

    for part in parts {
        match part {
            RawPart::Tool { name } => {
                let idx = kinds_buf.len();
                kinds_buf.push('X');
                tools += 1;
                if first_name.is_none()
                    && let Some(n) = name.as_deref()
                {
                    first_name = Some(n);
                }
                if mode == LayoutMode::Tools {
                    tool_names_by_idx.push((idx, name.clone()));
                }
            }
            RawPart::Reasoning { non_blank } => {
                kinds_buf.push(if *non_blank { 'R' } else { 'r' });
                reasoning += 1;
            }
            RawPart::Text { non_blank, ordinary } => {
                if active || *ordinary {
                    if *non_blank {
                        kinds_buf.push('T');
                        text += 1;
                    } else {
                        kinds_buf.push('t');
                    }
                }
            }
        }
    }

    let (layout, omitted, tool_names) = if mode.has_layout() {
        let (layout_str, omitted, tool_names) = if mode == LayoutMode::Tools && tools > 1 {
            let slice = tool_names_by_idx.as_slice();
            display_layout(
                kinds_buf,
                Some(|idx: usize| {
                    slice.binary_search_by_key(&idx, |&(i, _)| i).ok().and_then(|pos| slice[pos].1.as_deref())
                }),
            )
        } else {
            display_layout::<fn(usize) -> Option<&'static str>>(kinds_buf, None)
        };
        (Some(layout_str), omitted, tool_names)
    } else {
        (None, None, None)
    };

    OutlineEntry {
        id,
        seq,
        kind,
        tools,
        reasoning,
        text,
        tool_name: (tools > 0).then(|| bounded_tool_name(first_name)),
        layout,
        omitted,
        tool_names,
    }
}

pub(super) fn non_assistant_entry(id: String, seq: i64, kind: String) -> OutlineEntry {
    OutlineEntry {
        id,
        seq,
        kind,
        tools: 0,
        reasoning: 0,
        text: 0,
        tool_name: None,
        layout: None,
        omitted: None,
        tool_names: None,
    }
}

/// The message types the reader knows.
pub(super) fn message_type(kind: &str) -> Option<&'static str> {
    [
        "user",
        "assistant",
        "system",
        "synthetic",
        "skill",
        "shell",
        "compaction",
        "idle",
        "agent-switched",
        "model-switched",
        "location-switched",
    ]
    .into_iter()
    .find(|known| *known == kind)
}

pub(super) fn valid_message_type(kind: &str) -> bool {
    message_type(kind).is_some()
}
