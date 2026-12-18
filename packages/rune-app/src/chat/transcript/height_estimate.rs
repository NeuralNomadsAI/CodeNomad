use super::{PART_LIMIT, paints_message};
use crate::{State, content::Part};
use rune_theme_codenomad::transcript;

const ESTIMATE_SAMPLE_ROWS: usize = 16;
const ESTIMATE_MAX_PARTS_PER_ROW: usize = 32;
const ESTIMATE_ROW_TEXT_BYTES: usize = 1_024;
const ESTIMATE_TOTAL_TEXT_BYTES: usize = ESTIMATE_SAMPLE_ROWS * ESTIMATE_ROW_TEXT_BYTES;
const ESTIMATE_MAX_UNCONFIRMED_ROWS: usize = ESTIMATE_SAMPLE_ROWS / 4;
const ESTIMATE_MAX_LIVE_ROWS: usize = 2;

fn is_decorative_markdown_line(trimmed: &str) -> bool {
    !trimmed.is_empty()
        && trimmed
            .bytes()
            .all(|b| matches!(b, b'-' | b'=' | b'*' | b'_' | b' ' | b'\t'))
}

fn fence_delimiter(trimmed: &str) -> Option<(u8, usize)> {
    let first = *trimmed.as_bytes().first()?;
    if first != b'`' && first != b'~' {
        return None;
    }
    let count = trimmed.bytes().take_while(|&b| b == first).count();
    (count >= 3).then_some((first, count))
}

fn is_groupable_tool(tool: &crate::content::Tool) -> bool {
    tool.name.eq_ignore_ascii_case("read")
        || tool.name.eq_ignore_ascii_case("glob")
        || tool.name.eq_ignore_ascii_case("grep")
        || tool.name.eq_ignore_ascii_case("bash")
        || tool.name.eq_ignore_ascii_case("shell")
}

fn estimate_text_height(
    text: &str,
    metrics: transcript::RowEstimateMetrics,
    row_budget: &mut usize,
    total_budget: &mut usize,
) -> Option<f32> {
    if text.is_empty() {
        return Some(0.0);
    }
    let cap = text.len().min(*row_budget).min(*total_budget);
    if cap == 0 {
        return None;
    }
    let end = text.floor_char_boundary(cap);
    if end == 0 {
        return None;
    }
    *row_budget -= end;
    *total_budget -= end;
    let prefix = &text[..end];
    let mut lines = 0usize;
    let mut in_fence: Option<(u8, usize)> = None;
    let mut fence_blocks = 0usize;
    let mut has_visible = false;
    for raw_line in prefix.split('\n') {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        let trimmed = line.trim();
        if let Some((fence_ch, fence_len)) = in_fence {
            if let Some((ch, count)) = fence_delimiter(trimmed)
                && ch == fence_ch
                && count >= fence_len
                && trimmed.as_bytes()[count..]
                    .iter()
                    .all(|b| b.is_ascii_whitespace())
            {
                in_fence = None;
                continue;
            }
            if !trimmed.is_empty() {
                has_visible = true;
                let cols = trimmed.chars().count();
                lines += 1 + cols / metrics.chars_per_line;
            }
            continue;
        }
        if let Some((ch, count)) = fence_delimiter(trimmed)
            && (ch != b'`' || !trimmed[count..].contains('`'))
        {
            in_fence = Some((ch, count));
            fence_blocks += 1;
            continue;
        }
        let content = trimmed.trim_start_matches(['>', ' ', '\t']);
        if content.is_empty() || is_decorative_markdown_line(content) {
            continue;
        }
        // Raw HTML/comments (`<...`, `<!--`) and Markdown link reference or footnote definitions
        // (`]:`) can suppress arbitrary source lines in CommonMark, so leave height unconfirmed.
        if content.starts_with('<') || content.contains("<!--") || content.contains("]:") {
            return None;
        }
        has_visible = true;
        if content.contains("](") {
            // Inline links/images hide their URL destination, so never extrapolate wrap lines.
            lines += 1;
            continue;
        }
        let mut collapsed_cols = 0usize;
        let mut prev_space = false;
        for ch in content.chars() {
            if ch.is_whitespace() {
                if !prev_space {
                    collapsed_cols += 1;
                    prev_space = true;
                }
            } else {
                collapsed_cols += 1;
                prev_space = false;
            }
        }
        lines += 1 + collapsed_cols / metrics.chars_per_line;
    }
    if !has_visible {
        return if end == text.len() { Some(0.0) } else { None };
    }
    let fence_overhead = if fence_blocks > 0 && lines >= 3 {
        metrics.code_fence_overhead
    } else {
        0.0
    };
    Some(lines as f32 * metrics.line_height + fence_overhead)
}

/// Returns `Some(h)` with `h > 0.0` only when the row is positively confirmed painted from its own
/// content and global visibility settings (independent of cross-message group projection or local
/// disclosure state), `Some(0.0)` when confirmed empty, and `None` when unconfirmed.
fn estimate_message_height(
    s: &State,
    m: &crate::Message,
    metrics: transcript::RowEstimateMetrics,
    total_budget: &mut usize,
) -> Option<f32> {
    if !paints_message(s, m) {
        return Some(0.0);
    }
    let mut row_budget = ESTIMATE_ROW_TEXT_BYTES.min(*total_budget);
    if matches!(m.role.as_str(), "system" | "compaction") {
        // System cards can be locally collapsed, so only unconditionally expanded compaction rows
        // include their body height in the conservative lower bound.
        return Some(if m.role == "compaction" && !m.body.is_empty() {
            let body_h = estimate_text_height(&m.body, metrics, &mut row_budget, total_budget)
                .unwrap_or(0.0);
            (metrics.compact_item + body_h).min(metrics.row_cap)
        } else {
            metrics.compact_item
        });
    }
    if m.role == "shell" {
        return Some(metrics.compact_item);
    }
    let mut height = 0.0f32;
    let mut in_text_segment = false;
    let mut has_attachment = false;
    let mut unconfirmed = false;
    let parts = m.display_parts();
    if parts.len() > PART_LIMIT {
        height += metrics.compact_item;
    }
    if parts.is_empty() {
        match estimate_text_height(&m.body, metrics, &mut row_budget, total_budget) {
            Some(body_h) if body_h > 0.0 => height += metrics.card_overhead + body_h,
            Some(_) => {}
            None => unconfirmed = true,
        }
    } else if m.role == "user" && !m.body.is_empty() {
        let body_h =
            estimate_text_height(&m.body, metrics, &mut row_budget, total_budget).unwrap_or(0.0);
        height += metrics.card_overhead + body_h;
        in_text_segment = true;
    }
    let scan_end = parts.len().min(PART_LIMIT / 2);
    let mut part_index = 0usize;
    let mut parts_inspected = 0usize;
    while part_index < scan_end && parts_inspected < ESTIMATE_MAX_PARTS_PER_ROW {
        parts_inspected += 1;
        let part = &parts[part_index];
        match part {
            Part::Text(body) => {
                match estimate_text_height(&body.text, metrics, &mut row_budget, total_budget) {
                    Some(text_h) if text_h > 0.0 => {
                        if !in_text_segment {
                            height += metrics.card_overhead;
                            in_text_segment = true;
                        }
                        height += text_h;
                    }
                    Some(_) => {}
                    None => unconfirmed = true,
                }
            }
            Part::Skill(_) | Part::File(_) => {
                if !in_text_segment {
                    height += metrics.card_overhead;
                    in_text_segment = true;
                }
                if !has_attachment {
                    height += metrics.compact_item;
                    has_attachment = true;
                }
            }
            Part::Tool(tool)
                if m.role != "user"
                    && crate::settings::transcript_mode(
                        s,
                        crate::settings::TranscriptRow::tool(&tool.name),
                    ) != "hidden" =>
            {
                in_text_segment = false;
                if is_groupable_tool(tool) {
                    // Groupable tools can fold into cross-message groups (0 px continuation rows)
                    // whose boundaries change when neighboring unfinished rows stream, so stay
                    // independent of group projection.
                    unconfirmed = true;
                } else {
                    // Ungroupable tools always paint at least their header card regardless of
                    // local disclosure state or neighboring rows.
                    height += metrics.compact_item;
                }
            }
            Part::Reasoning(_) if m.role != "user" => {
                in_text_segment = false;
                unconfirmed = true;
            }
            _ => {}
        }
        if height >= metrics.row_cap {
            return Some(metrics.row_cap);
        }
        part_index += 1;
    }
    if part_index < scan_end && height == 0.0 {
        unconfirmed = true;
    }
    if m.role == "user" && height == 0.0 {
        Some(metrics.card_overhead)
    } else if height > 0.0 {
        Some(height.min(metrics.row_cap))
    } else if unconfirmed {
        None
    } else {
        Some(0.0)
    }
}

pub(in crate::chat) fn estimate_row_height(
    s: &State,
    visible: &[crate::history::Row],
) -> Option<f32> {
    if visible.is_empty() || s.history_detached {
        return None;
    }
    let metrics = transcript::row_estimate_metrics();
    let mut total_budget = ESTIMATE_TOTAL_TEXT_BYTES;
    let mut sum = 0.0f32;
    let mut probed = 0usize;
    let mut painted = 0usize;
    let mut skipped_live = 0usize;
    // Bound the tail probe to at most ESTIMATE_SAMPLE_ROWS completed rows (skipping up to
    // ESTIMATE_MAX_LIVE_ROWS unfinished rows anywhere in the tail, e.g. a streaming assistant
    // preceding an optimistic steer follow-up) and score each row without cross-row group
    // projection so live deltas never perturb Rune's VirtualList::set_estimate.
    let mut index = visible.len();
    while index > 0 && probed < ESTIMATE_SAMPLE_ROWS {
        index -= 1;
        let row = &visible[index];
        if !row.completed {
            skipped_live += 1;
            if skipped_live > ESTIMATE_MAX_LIVE_ROWS {
                return None;
            }
            continue;
        }
        probed += 1;
        if let Some(h) = estimate_message_height(s, row, metrics, &mut total_budget)
            && h > 0.0
        {
            sum += h;
            painted += 1;
        }
    }
    let unconfirmed = probed.saturating_sub(painted);
    if probed == 0 || painted == 0 || unconfirmed + skipped_live >= ESTIMATE_MAX_UNCONFIRMED_ROWS {
        return None;
    }
    transcript::quantize_row_estimate(sum / probed as f32)
}
