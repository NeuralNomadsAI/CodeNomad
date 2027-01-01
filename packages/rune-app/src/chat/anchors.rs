//! Resolve structural identities to keys actually built by the transcript.
pub(crate) use crate::timeline::{Block, context_visible, reasoning_visible};
use crate::{State, content::Part, history::Row};
use codenomad_client::timeline::{Marker, MarkerKind::*};

pub(super) fn context(row: &crate::Message) -> Option<(String, &'static str)> {
    let label = match row.role.as_str() {
        "compaction" => "messageTimeline.segment.compaction.label",
        "system" => "messageBlock.system.label",
        _ => return None,
    };
    Some((format!("context-{}", row.id), label))
}

pub(crate) fn part_visible(s: &State, rows: &[Row], row: &Row, index: usize) -> bool {
    match &row.parts[index] {
        Part::Tool(tool) => super::tools::visible_in_rows(s, rows, &row.id, tool),
        Part::Reasoning(_) => reasoning_visible(s),
        _ => true,
    }
}

pub(crate) fn blocks(row: &crate::Message, steps: usize, hidden: bool) -> Vec<Block<'_>> {
    let mut out = Vec::new();
    let mut push = |kind, ordinal, continued, key, reveal, tool_name, text, part| {
        out.push(Block {
            marker: Marker {
                message: &row.id,
                kind,
                ordinal,
                continued,
                omitted_before: false,
                tool_name,
            },
            key,
            reveal,
            text,
            part,
        });
    };
    let parts = row.display_parts();
    if row.role != "assistant" || parts.is_empty() {
        if row.role == "shell" {
            push(
                Tool,
                0,
                false,
                super::tools::tool_key(&row.id, &row.id),
                0,
                Some("shell"),
                row.body.as_str(),
                None,
            );
            return out;
        }
        let kind = match row.role.as_str() {
            "user" => User,
            // The transcript draws no row for a reply whose parts the filters all removed.
            "assistant" if row.body.trim().is_empty() => return out,
            "assistant" => Assistant,
            "compaction" => Compaction,
            "system" => System,
            _ => return out,
        };
        push(
            kind,
            0,
            false,
            if let Some((key, _)) = context(row) {
                key
            } else if row.body.is_empty() {
                row.id.clone()
            } else {
                format!("body-{}", row.id)
            },
            0,
            None,
            row.body.as_str(),
            None,
        );
        return out;
    }
    let (head, tail) = super::transcript::part_window(parts.len(), steps);
    // A filtered window can move or remove the gap. A jump from the outline
    // still targets its native tail; resident markers follow the local gap.
    let continuation = row
        .projection()
        .filter(|_| hidden)
        .and_then(|p| p.continuation_part_index);
    let mut text = 0;
    let mut runs = [0, 0];
    let mut active_run_ord = [None, None];
    let mut tool = 0;
    let mut current = None;
    let mut segment = None;
    let mut first_at = 0;
    for (i, part) in parts.iter().enumerate() {
        let omitted = i >= head && i < tail;
        let (kind, family, native_run_ord, native_index, key, source) = match part {
            Part::Text(part) => {
                let fragment = text;
                text += 1;
                if part.text.trim().is_empty() {
                    continue;
                }
                (
                    Assistant,
                    0,
                    part.text_run_ordinal,
                    part.part_index,
                    format!("fragment-{}:{fragment}", row.id),
                    part.text.as_str(),
                )
            }
            Part::Reasoning(part) if part.visible() => (
                Reasoning,
                1,
                part.run_ordinal,
                part.part_index,
                super::reasoning::block_key(&row.id, part.ordinal),
                part.text.as_str(),
            ),
            Part::Reasoning(_) | Part::PriorUsage(_) => continue,
            Part::TooLarge => {
                let key = format!("too-large-{}", row.id);
                push(Assistant, 0, false, key, 0, None, "", Some(i));
                continue;
            }
            Part::Tool(call) => {
                current = None;
                let ord = call.tool_ordinal.unwrap_or(tool);
                if !omitted || hidden {
                    push(
                        Tool,
                        ord as u64,
                        false,
                        super::tools::tool_key(&row.id, &call.id),
                        if omitted { extra_steps(i) } else { 0 },
                        Some(call.name.as_str()),
                        call.name.as_str(),
                        Some(i),
                    );
                }
                tool = ord + 1;
                continue;
            }
            _ => {
                current = None;
                continue;
            }
        };
        let split_by_native = native_run_ord.is_some()
            && active_run_ord[family].is_some_and(|prev| Some(prev) != native_run_ord);
        if current != Some(kind) || split_by_native {
            let next_ord = native_run_ord.unwrap_or(runs[family]);
            runs[family] = next_ord + 1;
            active_run_ord[family] = Some(next_ord);
            current = Some(kind);
            segment = None;
            first_at = i;
        }
        let back = head < tail && i >= tail;
        let hidden_start = (head..tail).contains(&first_at);
        let run_ord =
            active_run_ord[family].unwrap_or_else(|| runs[family].saturating_sub(1)) as u64;
        let resumed = match continuation {
            Some(index) => native_index == Some(index),
            None => segment != Some(back),
        };
        if !omitted && (segment.is_none() || resumed) {
            push(
                kind,
                run_ord,
                segment.is_some(),
                key,
                if hidden_start {
                    extra_steps(first_at)
                } else {
                    0
                },
                None,
                source,
                Some(i),
            );
            segment = Some(back);
        } else if omitted && hidden && first_at == i {
            push(
                kind,
                run_ord,
                false,
                key,
                extra_steps(i),
                None,
                source,
                Some(i),
            );
        }
    }
    if head < tail
        && let Some(after) = out
            .iter_mut()
            .find(|block| block.part.is_some_and(|part| part >= tail))
    {
        after.marker.omitted_before = true;
    }
    out
}

pub(crate) fn reasoning_key(row: &Row, steps: usize, run: u64, continued: bool) -> Option<String> {
    let (head, tail) = super::transcript::part_window(row.display_parts().len(), steps);
    super::reasoning::run_anchor(row, head..tail, run.try_into().ok()?, continued)
}

pub(crate) fn visible_rows(s: &State) -> &[Row] {
    s.transcript_display.messages.visible(&s.messages)
}

pub(crate) fn visible_slice<'a>(s: &State, rows: &'a [Row]) -> &'a [Row] {
    // Inspect an incoming broker page for a landing before it is installed.
    s.transcript_display.messages.broker_rows(rows)
}

#[cfg(test)]
pub(crate) fn collapsed_group_target(
    s: &State,
    rows: &[Row],
    row_index: usize,
    shown_steps: usize,
    part: usize,
) -> Option<(String, String)> {
    collapsed_group_target_at(s, rows, !s.history_detached, row_index, shown_steps, part)
}

pub(crate) fn collapsed_group_target_at(
    s: &State,
    rows: &[Row],
    at_tail: bool,
    row_index: usize,
    shown_steps: usize,
    part: usize,
) -> Option<(String, String)> {
    super::tool_groups::Groups::project_with_steps(s, rows, at_tail, Some((row_index, shown_steps)))
        .collapsed_target(s, row_index, part)
}

pub(super) fn reasoning_changed(
    rows: &[Row],
    id: &str,
    event: &crate::content::ReasoningEvent,
) -> bool {
    use crate::content::ReasoningEvent;
    match event {
        ReasoningEvent::End { .. } => true,
        ReasoningEvent::Delta { ordinal, text } if !text.trim().is_empty() => rows
            .iter()
            .rev()
            .find(|row| row.id == id)
            .and_then(|row| {
                row.parts.iter().rev().find_map(|part| match part {
                    Part::Reasoning(part) if part.ordinal == *ordinal => Some(!part.visible()),
                    _ => None,
                })
            })
            .unwrap_or(false),
        _ => false,
    }
}

fn extra_steps(index: usize) -> usize {
    let step = super::transcript::PART_LIMIT;
    (index - step / 2) / step + 1
}

pub(crate) fn steps(s: &State, id: &str) -> usize {
    s.transcript_display.steps(&format!("parts-gap-{id}"))
}

impl super::actions::Display {
    pub(crate) fn preview_prefix(text: &str, units: usize) -> &str {
        super::document::prefix_only(text, units)
    }

    pub(crate) fn preview_text_run(
        row: &crate::Message,
        steps: usize,
        kind: codenomad_client::timeline::MarkerKind,
        ordinal: u64,
        continued: bool,
        limit: usize,
    ) -> Option<String> {
        let mut iter = blocks(row, steps, false).into_iter();
        let block = iter.find(|b| {
            b.marker.kind == kind && b.marker.ordinal == ordinal && b.marker.continued == continued
        })?;
        let mut text = super::document::prefix_only(block.text, limit).to_owned();
        if kind == Assistant
            && text.len() == block.text.len()
            && let Some(start) = block.part
        {
            let parts = row.display_parts();
            let mut remaining = limit.saturating_sub(text.encode_utf16().count());
            let end = iter.next().and_then(|b| b.part).unwrap_or(parts.len());
            for part in &parts[start + 1..end] {
                let fragment = match part {
                    Part::Text(fragment) => fragment,
                    Part::Reasoning(reasoning) if !reasoning.visible() => continue,
                    Part::PriorUsage(_) => continue,
                    _ => break,
                };
                if fragment.text.trim().is_empty() {
                    continue;
                }
                if remaining <= 2 {
                    break;
                }
                let shown = super::document::prefix_only(&fragment.text, remaining - 2);
                if shown.is_empty() {
                    break;
                }
                text.push_str("\n\n");
                text.push_str(shown);
                remaining = remaining.saturating_sub(shown.encode_utf16().count() + 2);
                if shown.len() < fragment.text.len() {
                    break;
                }
            }
        }
        (!text.trim().is_empty()).then_some(text)
    }

    pub(crate) fn message_steps(&self, id: &str) -> usize {
        self.steps(&format!("parts-gap-{id}"))
    }

    pub(crate) fn anchor_blocks<'a>(
        &self,
        row: &'a crate::Message,
        steps: usize,
        hidden: bool,
    ) -> Vec<Block<'a>> {
        blocks(row, steps, hidden)
    }

    pub(crate) fn part_visible(&self, s: &State, rows: &[Row], row: &Row, index: usize) -> bool {
        part_visible(s, rows, row, index)
    }

    pub(crate) fn reasoning_key(
        &self,
        row: &Row,
        steps: usize,
        run: u64,
        continued: bool,
    ) -> Option<String> {
        reasoning_key(row, steps, run, continued)
    }

    pub(crate) fn collapsed_group_target_at(
        &self,
        s: &State,
        rows: &[Row],
        at_tail: bool,
        row_index: usize,
        shown_steps: usize,
        part: usize,
    ) -> Option<(String, String)> {
        collapsed_group_target_at(s, rows, at_tail, row_index, shown_steps, part)
    }
}

#[cfg(test)]
#[test]
fn a_reply_the_filters_emptied_has_no_timeline_marker() {
    let reply = |body: &str| crate::Message {
        usage: None,
        id: "emptied".into(),
        role: "assistant".into(),
        completed: true,
        body: body.into(),
        parts: vec![],
    };
    assert!(blocks(&reply(" \n"), 0, true).is_empty());
    assert_eq!(blocks(&reply("Done."), 0, true)[0].marker.kind, Assistant);
}

#[cfg(test)]
#[test]
fn shell_rows_emit_addressable_tool_anchors_while_hidden_controls_emit_none() {
    use serde_json::json;

    let shell = crate::history::decode_message(&json!({
        "id": "shell-anchor",
        "type": "shell",
        "command": "echo hi",
        "status": "exited",
        "exit": 0,
        "output": { "output": "hi\n" },
        "time": { "created": 10, "completed": 20 }
    }))
    .unwrap();
    let shell_blocks = blocks(&shell, 0, false);
    assert_eq!(shell_blocks.len(), 1);
    assert_eq!(shell_blocks[0].marker.message, "shell-anchor");
    assert_eq!(shell_blocks[0].marker.kind, Tool);
    assert_eq!(shell_blocks[0].marker.ordinal, 0);
    assert_eq!(shell_blocks[0].marker.tool_name, Some("shell"));
    assert_eq!(
        shell_blocks[0].key,
        super::tools::tool_key("shell-anchor", "shell-anchor")
    );
    assert_eq!(shell_blocks[0].text, "$ echo hi\nhi\n");
    assert_eq!(shell_blocks[0].part, None);

    for role in [
        "synthetic",
        "idle",
        "skill",
        "agent-switched",
        "model-switched",
        "location-switched",
    ] {
        let row = crate::history::decode_message(&json!({
            "id": format!("hidden-{role}"),
            "type": role,
            "text": "never anchored"
        }))
        .unwrap();
        assert!(
            blocks(&row, 0, false).is_empty(),
            "hidden control role {role} must not emit timeline anchors"
        );
    }
}
