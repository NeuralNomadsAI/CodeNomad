use super::{PART_LIMIT, paints_message, part_window};
use crate::{
    State,
    chat::{
        anchors,
        tool_groups::{Chunk, Groups},
        tools,
    },
    content::Part,
    settings::TranscriptRow,
};
use rune_theme_codenomad::transcript::EMPTY_ROW_ESTIMATE_PX;
use std::collections::HashMap;

/// Pass-scoped memo of [`Chunk::expanded`] keyed by shared `Rc<Summary>` address so a single long
/// group spanning `n` messages scans its `summary.keys` at most once per estimate pass instead of
/// `O(n^2)`. Invalidated automatically whenever [`VisibilityFingerprint`] changes and dropped with
/// the frame's `virtual_row_estimates` closure (never stored globally).
#[derive(Default)]
pub(super) struct GroupExpansionMemo {
    fingerprint: Option<VisibilityFingerprint>,
    expanded: HashMap<usize, bool>,
}

impl GroupExpansionMemo {
    fn expanded(&mut self, s: &State, chunk: &Chunk) -> bool {
        let fp = visibility_fingerprint(s);
        if self.fingerprint != Some(fp) {
            self.expanded.clear();
            self.fingerprint = Some(fp);
        }
        *self
            .expanded
            .entry(chunk.group_id())
            .or_insert_with(|| chunk.expanded(s))
    }
}

fn row_paints_visible(
    s: &State,
    row: &crate::Message,
    mut groups: Option<(usize, &Groups, &mut GroupExpansionMemo)>,
) -> bool {
    if !paints_message(s, row) {
        return false;
    }
    match row.role.as_str() {
        "user" | "compaction" | "system" => true,
        "shell" => {
            row.parts
                .iter()
                .any(|part| matches!(part, Part::Shell(_) | Part::TooLarge))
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
            let mut group_end = 0usize;
            for (part_index, part) in parts.iter().enumerate() {
                if !(part_index < head || part_index >= tail) || part_index < group_end {
                    continue;
                }
                let visible = match part {
                    Part::Text(body) => !body.text.trim().is_empty(),
                    Part::Skill(_) | Part::File(_) | Part::TooLarge => true,
                    Part::Tool(tool) => match groups.as_mut() {
                        None => tools::visible(s, &row.id, tool),
                        Some((row_index, g, memo)) => {
                            if tools::visible(s, &row.id, tool) || g.awaiting(&row.id, &tool.id) {
                                match g.get(*row_index, part_index) {
                                    Some(chunk) => {
                                        group_end = chunk.end;
                                        chunk.first || memo.expanded(s, chunk)
                                    }
                                    None => true,
                                }
                            } else {
                                false
                            }
                        }
                    },
                    Part::Reasoning(fragment) if show_reasoning && fragment.visible() => {
                        match groups.as_mut() {
                            None => true,
                            Some((row_index, g, memo)) => match g.get(*row_index, part_index) {
                                Some(chunk) => {
                                    group_end = chunk.end;
                                    chunk.first || memo.expanded(s, chunk)
                                }
                                None => false,
                            },
                        }
                    }
                    Part::Reasoning(_)
                    | Part::SubagentReport(_)
                    | Part::System(_)
                    | Part::Shell(_)
                    | Part::PriorUsage(_) => false,
                };
                if visible {
                    return true;
                }
            }
            false
        }
    }
}

/// True when `row` paints at least one visible block under the active Message content filter.
pub(crate) fn row_has_visible_content(s: &State, row: &crate::Message) -> bool {
    row_paints_visible(s, row, None)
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct VisibilityFingerprint {
    groups_revision: u64,
    visibility_mask: u32,
    groups_expanded: bool,
    thinking_expanded: bool,
    revealed_revision: u64,
    search_hit_id: Option<u64>,
}

fn visibility_fingerprint(s: &State) -> VisibilityFingerprint {
    VisibilityFingerprint {
        groups_revision: s.transcript_display.groups_revision(s.revision),
        visibility_mask: crate::settings::transcript_visibility_mask(s),
        groups_expanded: crate::settings::transcript_mode(s, TranscriptRow::Groups) == "expanded",
        thinking_expanded: crate::settings::transcript_mode(s, TranscriptRow::Thinking)
            == "expanded",
        revealed_revision: s.transcript_display.revealed_revision(),
        search_hit_id: s
            .transcript_display
            .search_highlight
            .as_ref()
            .map(|hit| hit.id),
    }
}

/// Version key for `virtual_row_estimates`: stays constant across streaming in-place text deltas
/// (so Rune skips `0..count` scans per token) while invalidating on stream completion, filter
/// visibility and group-expansion mode changes, local group toggles, search-hit expansion,
/// pending permission/form changes (`waiting_fingerprint` from [`Groups::project`]), part-gap
/// reveals, and list/scope changes.
pub(super) fn estimates_version(
    s: &State,
    row_keys_ver: (usize, usize, u64, usize),
    waiting_fingerprint: u64,
) -> ((usize, usize, u64, usize), VisibilityFingerprint, u64, bool) {
    (
        row_keys_ver,
        visibility_fingerprint(s),
        waiting_fingerprint,
        s.history_detached,
    )
}

pub(super) fn preview_estimates_version(
    s: &State,
    session_id: String,
    count: usize,
    first_ptr: Option<usize>,
    last_ptr: Option<usize>,
) -> (
    String,
    usize,
    Option<usize>,
    Option<usize>,
    VisibilityFingerprint,
) {
    (
        session_id,
        count,
        first_ptr,
        last_ptr,
        visibility_fingerprint(s),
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
    memo: &mut GroupExpansionMemo,
) -> Option<f32> {
    (row.completed && !row_paints_visible(s, row, Some((index, groups, memo))))
        .then_some(EMPTY_ROW_ESTIMATE_PX)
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
        let mut memo = GroupExpansionMemo::default();
        assert_eq!(
            empty_row_estimate(&s, &s.messages[0], 0, &groups, &mut memo),
            Some(EMPTY_ROW_ESTIMATE_PX)
        );
        assert_eq!(
            empty_row_estimate(&s, &s.messages[1], 1, &groups, &mut memo),
            Some(EMPTY_ROW_ESTIMATE_PX)
        );
        assert_eq!(
            empty_row_estimate(&s, &s.messages[2], 2, &groups, &mut memo),
            None
        );
        assert_eq!(
            empty_row_estimate(&s, &s.messages[3], 3, &groups, &mut memo),
            None
        );
        assert_eq!(
            empty_row_estimate(&s, &s.messages[4], 4, &groups, &mut memo),
            None
        );

        // Multi-row group shares one GroupExpansionMemo entry across all continuations and
        // invalidates automatically when mode or local expansion toggles change.
        let mut s = crate::init();
        crate::settings::fixture_transcript(&mut s, json!({ "toolGroupVisibility": "collapsed" }));
        s.messages = (0..4)
            .map(|i| {
                decode(json!({
                    "id": format!("g-{i}"),
                    "type": "assistant",
                    "time": {"created": i as u64, "completed": (i + 1) as u64},
                    "content": [{"type": "tool", "id": format!("r-{i}"), "name": "read", "state": {"status": "completed", "input": {"filePath": format!("f{i}.rs")}}}]
                }))
            })
            .collect();
        let groups = Groups::project(&s);
        let mut memo = GroupExpansionMemo::default();
        assert_eq!(
            empty_row_estimate(&s, &s.messages[0], 0, &groups, &mut memo),
            None
        );
        for i in 1..4 {
            assert_eq!(
                empty_row_estimate(&s, &s.messages[i], i, &groups, &mut memo),
                Some(EMPTY_ROW_ESTIMATE_PX)
            );
        }
        assert_eq!(memo.expanded.len(), 1);

        // Reusing the same memo after switching global mode clears stale state immediately.
        crate::settings::fixture_transcript(&mut s, json!({ "toolGroupVisibility": "expanded" }));
        assert_eq!(
            empty_row_estimate(&s, &s.messages[1], 1, &groups, &mut memo),
            None
        );
        assert_eq!(memo.expanded.len(), 1);

        // Local override back to collapsed updates the estimate via fingerprint invalidation.
        let keys: Vec<String> = (0..4)
            .map(|i| {
                format!(
                    "group-{}",
                    tools::tool_key(&format!("g-{i}"), &format!("r-{i}"))
                )
            })
            .collect();
        Display::set_group_expanded(&mut s, &keys, false);
        assert_eq!(
            empty_row_estimate(&s, &s.messages[2], 2, &groups, &mut memo),
            Some(EMPTY_ROW_ESTIMATE_PX)
        );
    }

    #[test]
    fn estimates_version_stays_stable_on_streaming_deltas_and_invalidates_on_visibility_or_completion()
     {
        let mut s = crate::init();
        crate::settings::fixture_transcript(
            &mut s,
            json!({
                "toolGroupVisibility": "collapsed",
                "showThinkingBlocks": true,
                "thinkingBlocksExpansion": "collapsed",
                "toolCallExpansionDefaults": { "tools": { "read": "collapsed" } }
            }),
        );
        let version = |s: &State| {
            let row_keys_ver = s.transcript_display.row_keys_version(
                s.revision,
                s.messages.len(),
                0,
                &s.input_scope,
            );
            let groups = Groups::project(s);
            estimates_version(s, row_keys_ver, groups.waiting_fingerprint)
        };
        let initial = version(&s);
        let initial_fp = visibility_fingerprint(&s);
        assert!(!initial_fp.groups_expanded);
        assert!(!initial_fp.thinking_expanded);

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

        // Group default collapsed -> expanded keeps visibility_mask identical but flips
        // VisibilityFingerprint::groups_expanded.
        crate::settings::fixture_transcript(
            &mut s,
            json!({
                "toolGroupVisibility": "expanded",
                "showThinkingBlocks": true,
                "thinkingBlocksExpansion": "collapsed",
                "toolCallExpansionDefaults": { "tools": { "read": "collapsed" } }
            }),
        );
        let groups_expanded_fp = visibility_fingerprint(&s);
        assert_eq!(
            groups_expanded_fp.visibility_mask,
            initial_fp.visibility_mask
        );
        assert!(groups_expanded_fp.groups_expanded);
        assert!(!groups_expanded_fp.thinking_expanded);
        let after_groups_mode = version(&s);
        assert_ne!(after_groups_mode, after_completion);

        // Thinking default collapsed -> expanded also keeps visibility_mask identical while
        // flipping VisibilityFingerprint::thinking_expanded.
        crate::settings::fixture_transcript(
            &mut s,
            json!({
                "toolGroupVisibility": "expanded",
                "showThinkingBlocks": true,
                "thinkingBlocksExpansion": "expanded",
                "toolCallExpansionDefaults": { "tools": { "read": "collapsed" } }
            }),
        );
        let thinking_expanded_fp = visibility_fingerprint(&s);
        assert_eq!(
            thinking_expanded_fp.visibility_mask,
            groups_expanded_fp.visibility_mask
        );
        assert!(thinking_expanded_fp.thinking_expanded);
        let after_thinking_mode = version(&s);
        assert_ne!(after_thinking_mode, after_groups_mode);

        // Hiding a tool changes visibility_mask and invalidates estimates.
        crate::settings::fixture_transcript(
            &mut s,
            json!({
                "toolGroupVisibility": "expanded",
                "showThinkingBlocks": true,
                "thinkingBlocksExpansion": "expanded",
                "toolCallExpansionDefaults": { "tools": { "read": "hidden" } }
            }),
        );
        let hidden_fp = visibility_fingerprint(&s);
        assert_ne!(
            hidden_fp.visibility_mask,
            thinking_expanded_fp.visibility_mask
        );
        let after_filter = version(&s);
        assert_ne!(after_filter, after_thinking_mode);

        // Local group toggle invalidates estimates.
        Display::set_group_expanded(&mut s, &[String::from("group-1")], false);
        let after_local_toggle = version(&s);
        assert_ne!(after_local_toggle, after_filter);

        // Arriving pending permission invalidates estimates without incrementing s.revision
        // and turns a hidden tool row from empty estimate into visible (None).
        s.messages = vec![decode(json!({
            "id": "m-await",
            "type": "assistant",
            "time": {"created": 1, "completed": 2},
            "content": [{"type": "tool", "id": "t-await", "name": "read", "state": {"status": "running", "input": {"filePath": "a.rs"}}}]
        }))];
        let before_perm = version(&s);
        let revision_before = s.revision;
        let groups_before = Groups::project(&s);
        let mut memo = GroupExpansionMemo::default();
        assert_eq!(
            empty_row_estimate(&s, &s.messages[0], 0, &groups_before, &mut memo),
            Some(EMPTY_ROW_ESTIMATE_PX)
        );
        let mut agent = crate::agent::Ui::new(crate::agent::Handle::test_for_session("own"));
        agent.apply_permissions(Some(vec![crate::agent_api::Permission {
            id: "p1".into(),
            session_id: "own".into(),
            action: "read".into(),
            resources: vec![],
            message: String::new(),
            tool: Some(crate::agent_api::ToolSource {
                message: "m-await".into(),
                call: "t-await".into(),
            }),
            diff: None,
            save: vec!["*".into()],
            can_save: true,
            supported: true,
            detail: None,
            review_v2: false,
        }]));
        s.agent = Some(agent);
        assert_eq!(s.revision, revision_before);
        assert_ne!(version(&s), before_perm);
        let groups_after = Groups::project(&s);
        assert_eq!(
            empty_row_estimate(&s, &s.messages[0], 0, &groups_after, &mut memo),
            None
        );
    }
}
