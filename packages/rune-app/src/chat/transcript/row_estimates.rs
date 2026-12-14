use super::{PART_LIMIT, paints_message, part_window};
use crate::{
    State,
    chat::{anchors, tool_groups::Groups, tools},
    content::Part,
};
use rune_theme_codenomad::transcript::EMPTY_ROW_ESTIMATE_PX;

/// True when `row` paints at least one visible block under the active Message content filter.
pub(crate) fn row_has_visible_content(s: &State, row: &crate::Message) -> bool {
    if !paints_message(s, row) {
        return false;
    }
    match row.role.as_str() {
        "user" | "compaction" | "system" => true,
        "shell" => {
            row.parts.iter().any(|part| matches!(part, Part::Shell(_)))
                || tools::shell_fallback(row).is_some()
        }
        _ => {
            let parts = row.display_parts();
            if parts.is_empty() {
                return !row.body.trim().is_empty();
            }
            if parts.len() > PART_LIMIT {
                return true;
            }
            let (head, tail) = part_window(parts.len(), anchors::steps(s, &row.id));
            let show_reasoning = anchors::reasoning_visible(s);
            parts.iter().enumerate().any(|(i, part)| {
                if !(i < head || i >= tail) {
                    return false;
                }
                match part {
                    Part::Text(body) => !body.text.trim().is_empty(),
                    Part::Skill(_) | Part::File(_) => true,
                    Part::Tool(tool) => tools::visible(s, &row.id, tool),
                    Part::Reasoning(fragment) => show_reasoning && fragment.visible(),
                    Part::SubagentReport(_)
                    | Part::System(_)
                    | Part::Shell(_)
                    | Part::PriorUsage(_) => false,
                }
            })
        }
    }
}

/// Returns the start index in `rows` whose suffix contains at least `target_visible` rows that
/// actually paint under the active Message content filter (or `0` if fewer exist).
pub(crate) fn tail_start_for_visible_rows(
    s: &State,
    rows: &[crate::history::Row],
    target_visible: usize,
) -> usize {
    if target_visible == 0 || rows.len() <= target_visible {
        return 0;
    }
    let mut visible = 0usize;
    for (index, row) in rows.iter().enumerate().rev() {
        if row_has_visible_content(s, row) {
            visible += 1;
            if visible >= target_visible {
                return index;
            }
        }
    }
    0
}

/// Version key for `virtual_row_estimates`: stays constant across streaming in-place text deltas
/// (so Rune skips `0..count` scans per token) while invalidating on stream completion, filter
/// visibility changes, group toggles, part-gap reveals, and list/scope changes.
pub(super) fn estimates_version(
    s: &State,
    row_keys_ver: (usize, usize, u64, usize),
) -> ((usize, usize, u64, usize), u64, u32, u64, bool) {
    (
        row_keys_ver,
        s.transcript_display.groups_revision(s.revision),
        crate::settings::transcript_visibility_mask(s),
        s.transcript_display.revealed_revision(),
        s.history_detached,
    )
}

pub(super) fn preview_estimates_version(
    s: &State,
    session_id: String,
    count: usize,
    first_ptr: Option<usize>,
    last_ptr: Option<usize>,
) -> (String, usize, Option<usize>, Option<usize>, u64, u32, u64) {
    (
        session_id,
        count,
        first_ptr,
        last_ptr,
        s.transcript_display.groups_revision(s.revision),
        crate::settings::transcript_visibility_mask(s),
        s.transcript_display.revealed_revision(),
    )
}

/// Returns a minimal (`1.0` pt) unmeasured row estimate for completed rows known to paint empty
/// under the active filter and group projection, and `None` (uniform fallback) for all visible
/// or in-progress rows.
pub(super) fn empty_row_estimate(
    s: &State,
    row: &crate::Message,
    index: usize,
    groups: &Groups,
) -> Option<f32> {
    if !row.completed {
        return None;
    }
    if !paints_message(s, row) {
        return Some(EMPTY_ROW_ESTIMATE_PX);
    }
    match row.role.as_str() {
        "user" | "compaction" | "system" => None,
        "shell" => (!(row.parts.iter().any(|part| matches!(part, Part::Shell(_)))
            || tools::shell_fallback(row).is_some()))
        .then_some(EMPTY_ROW_ESTIMATE_PX),
        _ => {
            let parts = row.display_parts();
            if parts.is_empty() {
                return row.body.trim().is_empty().then_some(EMPTY_ROW_ESTIMATE_PX);
            }
            if parts.len() > PART_LIMIT {
                return None;
            }
            let (head, tail) = part_window(parts.len(), anchors::steps(s, &row.id));
            let show_reasoning = anchors::reasoning_visible(s);
            let paints = parts.iter().enumerate().any(|(part_index, part)| {
                if !(part_index < head || part_index >= tail) {
                    return false;
                }
                match part {
                    Part::Text(body) => !body.text.trim().is_empty(),
                    Part::Skill(_) | Part::File(_) => true,
                    Part::Tool(tool) => {
                        (tools::visible(s, &row.id, tool) || groups.awaiting(&row.id, &tool.id))
                            && (groups.get(index, part_index).is_some_and(|c| c.first)
                                || groups.collapsed_target(s, index, part_index).is_none())
                    }
                    Part::Reasoning(fragment) => {
                        show_reasoning
                            && fragment.visible()
                            && groups.get(index, part_index).is_some_and(|c| {
                                c.first || groups.collapsed_target(s, index, part_index).is_none()
                            })
                    }
                    Part::SubagentReport(_)
                    | Part::System(_)
                    | Part::Shell(_)
                    | Part::PriorUsage(_) => false,
                }
            });
            (!paints).then_some(EMPTY_ROW_ESTIMATE_PX)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::actions::Display;
    use serde_json::json;

    fn decode(payload: serde_json::Value) -> crate::history::Row {
        crate::history::decode_message(&payload)
            .expect("fixture message")
            .into()
    }

    #[test]
    fn empty_row_estimate_flags_only_completed_empty_rows() {
        let mut s = crate::init();
        crate::settings::fixture_transcript(
            &mut s,
            json!({
                "toolCallExpansionDefaults": {
                    "tools": { "read": "hidden", "edit": "collapsed" }
                }
            }),
        );
        s.messages = vec![
            decode(json!({
                "id": "m-hidden",
                "type": "assistant",
                "time": {"created": 1, "completed": 2},
                "content": [{"type": "tool", "id": "t-read", "name": "read", "state": {"status": "completed", "input": {"filePath": "a.rs"}}}]
            })),
            decode(json!({
                "id": "m-ws",
                "type": "assistant",
                "time": {"created": 3, "completed": 4},
                "content": [{"type": "text", "text": "   \n\t  "}]
            })),
            decode(json!({
                "id": "m-streaming",
                "type": "assistant",
                "time": {"created": 5},
                "content": [{"type": "text", "text": "   "}]
            })),
            decode(json!({
                "id": "m-visible",
                "type": "assistant",
                "time": {"created": 6, "completed": 7},
                "content": [{"type": "text", "text": "Hello"}]
            })),
            decode(json!({
                "id": "m-edit",
                "type": "assistant",
                "time": {"created": 8, "completed": 9},
                "content": [{"type": "tool", "id": "t-edit", "name": "edit", "state": {"status": "completed", "input": {"filePath": "b.rs"}, "content": [{"type": "text", "text": "ok"}]}}]
            })),
        ];
        let groups = Groups::project(&s);
        assert_eq!(
            empty_row_estimate(&s, &s.messages[0], 0, &groups),
            Some(EMPTY_ROW_ESTIMATE_PX)
        );
        assert_eq!(
            empty_row_estimate(&s, &s.messages[1], 1, &groups),
            Some(EMPTY_ROW_ESTIMATE_PX)
        );
        assert_eq!(empty_row_estimate(&s, &s.messages[2], 2, &groups), None);
        assert_eq!(empty_row_estimate(&s, &s.messages[3], 3, &groups), None);
        assert_eq!(empty_row_estimate(&s, &s.messages[4], 4, &groups), None);

        // Locally collapsed exploration group: header keeps None, continuation gets 1.0 pt;
        // once expanded, continuation returns to None.
        let mut s = crate::init();
        crate::settings::fixture_transcript(&mut s, json!({ "toolGroupVisibility": "expanded" }));
        s.messages = (0..3)
            .map(|i| {
                decode(json!({
                    "id": format!("g-{i}"),
                    "type": "assistant",
                    "time": {"created": i as u64, "completed": (i + 1) as u64},
                    "content": [{"type": "tool", "id": format!("r-{i}"), "name": "read", "state": {"status": "completed", "input": {"filePath": format!("f{i}.rs")}}}]
                }))
            })
            .collect();
        let keys: Vec<String> = (0..3)
            .map(|i| {
                format!(
                    "group-{}",
                    tools::tool_key(&format!("g-{i}"), &format!("r-{i}"))
                )
            })
            .collect();
        Display::set_group_expanded(&mut s, &keys, false);
        let groups = Groups::project(&s);
        assert_eq!(empty_row_estimate(&s, &s.messages[0], 0, &groups), None);
        assert_eq!(
            empty_row_estimate(&s, &s.messages[1], 1, &groups),
            Some(EMPTY_ROW_ESTIMATE_PX)
        );
        Display::set_group_expanded(&mut s, &keys, true);
        let groups = Groups::project(&s);
        assert_eq!(empty_row_estimate(&s, &s.messages[1], 1, &groups), None);
    }

    #[test]
    fn estimates_version_stays_stable_on_streaming_deltas_and_invalidates_on_visibility_or_completion()
     {
        let mut s = crate::init();
        let version = |s: &State| {
            let row_keys_ver = s.transcript_display.row_keys_version(
                s.revision,
                s.messages.len(),
                0,
                &s.input_scope,
            );
            estimates_version(s, row_keys_ver)
        };
        let initial = version(&s);

        // Counter-example: in-place streaming token delta leaves estimates_version unchanged so
        // Rune skips scanning 0..count on every token.
        s.transcript_display.note_in_place_row_update();
        s.transcript_display.note_group_neutral_delta();
        s.revision += 1;
        assert_eq!(version(&s), initial);

        // Stream completion (s.revision += 1 without group-neutral delta) invalidates estimates.
        s.revision += 1;
        let after_completion = version(&s);
        assert_ne!(after_completion, initial);

        // Visibility filter change invalidates estimates.
        crate::settings::fixture_transcript(
            &mut s,
            json!({ "toolCallExpansionDefaults": { "tools": { "read": "hidden" } } }),
        );
        let after_filter = version(&s);
        assert_ne!(after_filter, after_completion);

        // Local group toggle invalidates estimates.
        Display::set_group_expanded(&mut s, &[String::from("group-1")], false);
        assert_ne!(version(&s), after_filter);
    }
}
