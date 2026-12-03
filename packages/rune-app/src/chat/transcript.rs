use super::{actions::Display, document, tool_groups::Groups, tools};
use crate::{
    State,
    content::{Part, TextProvenance},
    screen,
    strings::{locale, t},
};
use rune::{El, col, text};
use rune_theme_codenomad::{
    catalogue,
    layout::{self, Layout},
    transcript,
};

pub(super) const PART_LIMIT: usize = 1000;

mod context;
#[cfg(test)]
mod first_frame_tests;
#[cfg(test)]
mod shell_tests;
#[cfg(test)]
mod tests;

#[cfg(feature = "test-support")]
pub(crate) fn load_scene(s: &mut State) {
    let native = serde_json::from_str(include_str!("../../fixtures/transcript.json"))
        .expect("transcript fixture JSON");
    s.messages = vec![
        crate::history::decode_message(&native)
            .expect("transcript fixture record")
            .into(),
    ];
    s.phase = crate::Phase::Ready;
    crate::settings::fixture_transcript(
        s,
        serde_json::from_str(include_str!("../../fixtures/transcript-settings.json"))
            .expect("transcript fixture preferences"),
    );
}

pub(super) fn part_window(len: usize, steps: usize) -> (usize, usize) {
    let initial = if len > PART_LIMIT {
        PART_LIMIT / 2
    } else {
        len
    };
    (
        initial.saturating_add(steps.saturating_mul(PART_LIMIT)),
        len.saturating_sub(PART_LIMIT / 2),
    )
}

pub(super) fn paints_row(s: &State, index: usize) -> bool {
    let rows = s.transcript_display.messages.visible(&s.messages);
    rows.get(index).is_some_and(|row| paints_message(s, row))
}

pub(super) fn paints_message(s: &State, row: &crate::Message) -> bool {
    !is_hidden_control_row(row) && super::anchors::context_visible(s, &row.role)
}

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
            if row.parts.is_empty() {
                return !row.body.trim().is_empty();
            }
            if row.parts.len() > PART_LIMIT {
                return true;
            }
            let (head, tail) = part_window(row.parts.len(), super::anchors::steps(s, &row.id));
            let show_reasoning = super::anchors::reasoning_visible(s);
            row.parts.iter().enumerate().any(|(i, part)| {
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

pub(super) fn paints_part(s: &State, row: usize, part: usize) -> bool {
    if !paints_row(s, row) {
        return false;
    }
    let row = &s.messages[row];
    let (head, tail) = part_window(row.parts.len(), super::anchors::steps(s, &row.id));
    part < head || part >= tail
}

pub(super) fn reasoning_body_visible(s: &State, row: usize, part: usize) -> bool {
    paints_part(s, row, part)
        && super::anchors::reasoning_visible(s)
        && super::tool_groups::Groups::project(s)
            .collapsed_target(s, row, part)
            .is_none()
}

const ESTIMATE_SAMPLE_ROWS: usize = 16;
const ESTIMATE_MAX_PARTS_PER_ROW: usize = 32;
const ESTIMATE_ROW_TEXT_BYTES: usize = 1_024;
const ESTIMATE_TOTAL_TEXT_BYTES: usize = ESTIMATE_SAMPLE_ROWS * ESTIMATE_ROW_TEXT_BYTES;
const ESTIMATE_MAX_UNCONFIRMED_ROWS: usize = ESTIMATE_SAMPLE_ROWS / 4;
const ESTIMATE_MAX_LIVE_ROWS: usize = 2;

#[cfg(test)]
static TEST_ROW_BUILD_ACTIVE: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);
#[cfg(test)]
static TEST_ROW_BUILD_COUNTERS: std::sync::Mutex<Vec<(std::thread::ThreadId, usize, usize)>> =
    std::sync::Mutex::new(Vec::new());

#[cfg(test)]
pub(super) fn with_row_build_counts<T>(f: impl FnOnce() -> T) -> (T, usize, usize) {
    use std::sync::atomic::Ordering;
    let me = std::thread::current().id();
    {
        let mut slots = TEST_ROW_BUILD_COUNTERS
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        slots.retain(|(id, _, _)| *id != me);
        slots.push((me, 0, 0));
    }
    TEST_ROW_BUILD_ACTIVE.fetch_add(1, Ordering::Relaxed);
    struct Reset(std::thread::ThreadId);
    impl Drop for Reset {
        fn drop(&mut self) {
            TEST_ROW_BUILD_ACTIVE.fetch_sub(1, Ordering::Relaxed);
            let mut slots = TEST_ROW_BUILD_COUNTERS
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            slots.retain(|(id, _, _)| *id != self.0);
        }
    }
    let _reset = Reset(me);
    let value = f();
    let (total, painted) = TEST_ROW_BUILD_COUNTERS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|(id, _, _)| *id == me)
        .map_or((0, 0), |&(_, total, painted)| (total, painted));
    (value, total, painted)
}

#[cfg(test)]
fn note_test_row_build(nonempty: bool) {
    if TEST_ROW_BUILD_ACTIVE.load(std::sync::atomic::Ordering::Relaxed) == 0 {
        return;
    }
    let me = std::thread::current().id();
    let mut slots = TEST_ROW_BUILD_COUNTERS
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some((_, total, non_empty)) = slots.iter_mut().find(|(id, _, _)| *id == me) {
        *total += 1;
        *non_empty += usize::from(nonempty);
    }
}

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
    if m.parts.len() > PART_LIMIT {
        height += metrics.compact_item;
    }
    if m.parts.is_empty() {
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
    let scan_end = m.parts.len().min(PART_LIMIT / 2);
    let mut part_index = 0usize;
    let mut parts_inspected = 0usize;
    while part_index < scan_end && parts_inspected < ESTIMATE_MAX_PARTS_PER_ROW {
        parts_inspected += 1;
        let part = &m.parts[part_index];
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

pub(super) fn estimate_row_height(s: &State, visible: &[crate::history::Row]) -> Option<f32> {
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

pub fn rows(s: &State, touch: bool) -> El {
    let locale = locale();
    let groups = Groups::project(s);
    let visible = s.transcript_display.messages.visible(&s.messages);
    let estimated_height = estimate_row_height(s, visible);
    let instant = s.phase == crate::Phase::Loading
        || s.reader
            .as_ref()
            .is_some_and(crate::chat::reader::Reader::provisional)
        || crate::launcher::pending_selection(s).is_some();
    let pending = if s.history_detached {
        &[][..]
    } else {
        s.transcript_display.queue.items()
    };
    let queued: Vec<_> = pending
        .iter()
        .enumerate()
        .filter_map(|(i, item)| (!visible.iter().any(|row| row.id == item.id)).then_some(i))
        .collect();
    let committed = visible.len();
    let count = committed + queued.len();
    let queued = (!queued.is_empty()).then(|| std::rc::Rc::new(queued));
    let queued_index = move |i| queued.as_deref().map_or(&[][..], Vec::as_slice)[i - committed];
    let queued_row = queued_index.clone();
    transcript::message_rows_with_mode(
        count,
        estimated_height,
        instant,
        move |s: &State, i| {
            if i < committed {
                s.messages[i].id.as_str().into()
            } else {
                s.transcript_display.queue.items()[queued_index(i)]
                    .id
                    .as_str()
                    .into()
            }
        },
        move |s: &State, i| {
            crate::strings::with_locale(locale, || {
                if i < committed {
                    let (body, nonempty) =
                        build_message_with_groups(s, &s.messages, i, None, &groups, touch, false);
                    #[cfg(test)]
                    note_test_row_build(nonempty);
                    #[cfg(not(test))]
                    let _ = nonempty;
                    super::reading::row(s, s.messages[i].id.clone(), body)
                } else {
                    #[cfg(test)]
                    note_test_row_build(true);
                    let item = &s.transcript_display.queue.items()[queued_row(i)];
                    super::reading::row(s, item.id.clone(), super::queue::message(s, item, touch))
                }
            })
        },
    )
    .key("rows")
    .virtual_rows_version((
        s.transcript_display.row_keys_version(
            s.revision,
            visible.len(),
            pending.len(),
            &s.input_scope,
        ),
        touch,
        (!pending.is_empty()).then(|| (super::queue::available(s), super::queue::can_edit(s))),
    ))
}

/// Renders a warm session snapshot synchronously on Frame 0 (while placement confirmation is in
/// flight), sharing row keys (`"rows"`, message IDs), tool grouping, timestamps and agent headers
/// with `rows()` so transitioning into `Screen::Chat` produces zero visual blink or reflow.
pub fn rows_for_preview(
    s: &State,
    preview_rows: &[crate::history::Row],
    backend: &crate::backend::Backend,
    touch: bool,
) -> El {
    let locale = locale();
    let groups = Groups::project_preview(s, preview_rows);
    let estimated_height = estimate_row_height(s, preview_rows);
    let count = preview_rows.len();
    let first_ptr = preview_rows
        .first()
        .map(|r| std::sync::Arc::as_ptr(r) as usize);
    let last_ptr = preview_rows
        .last()
        .map(|r| std::sync::Arc::as_ptr(r) as usize);
    let session_id = backend.session.clone();
    let owned_backend = backend.clone();
    transcript::message_rows_with_mode(
        count,
        estimated_height,
        true,
        move |s: &State, i| {
            crate::launcher::pending_warm_preview(s)
                .and_then(|(snap, _)| snap.messages.get(i))
                .map_or("", |row| row.id.as_str())
                .into()
        },
        move |s: &State, i| {
            crate::strings::with_locale(locale, || {
                let Some((snap, _)) = crate::launcher::pending_warm_preview(s) else {
                    return col();
                };
                if i >= snap.messages.len() {
                    return col();
                }
                let (body, _) = build_message_with_groups(
                    s,
                    &snap.messages,
                    i,
                    Some(&owned_backend),
                    &groups,
                    touch,
                    true,
                );
                body
            })
        },
    )
    .key("rows")
    .virtual_rows_version((session_id, count, first_ptr, last_ptr, touch))
}

#[cfg(test)]
pub fn message(s: &State, i: usize) -> El {
    build_message_with_groups(s, &s.messages, i, None, &Groups::project(s), false, false).0
}

fn message_timestamp(
    s: &State,
    m: &crate::Message,
    backend_override: Option<&crate::backend::Backend>,
) -> Option<String> {
    let created_ms = backend_override
        .or_else(|| s.transcript_display.messages.backend())
        .and_then(|backend| backend.message_created(&m.id))
        .or_else(|| {
            m.parts.iter().find_map(|part| match part {
                Part::Tool(tool) => tool.message_created,
                _ => None,
            })
        })?;
    format_message_timestamp(created_ms as f64, locale())
}

fn capitalize_agent(agent: &str) -> String {
    let mut chars = agent.chars();
    match chars.next() {
        Some(first) if first.is_ascii_lowercase() => {
            format!("{}{}", first.to_ascii_uppercase(), chars.as_str())
        }
        _ => agent.to_owned(),
    }
}

fn message_agent_meta(
    s: &State,
    m: &crate::Message,
    backend_override: Option<&crate::backend::Backend>,
) -> Option<String> {
    if m.role == "user" {
        return None;
    }
    let meta = backend_override
        .or_else(|| s.transcript_display.messages.backend())
        .and_then(|backend| backend.message_meta(&m.id))?;
    let models = s
        .agent
        .as_ref()
        .map(|agent| agent.models.as_slice())
        .unwrap_or(&[]);
    format_agent_meta(&meta, models)
}

fn format_agent_meta(
    meta: &codenomad_client::http::MessageAgentMeta,
    models: &[codenomad_client::agent_api::Model],
) -> Option<String> {
    let mut segments = Vec::with_capacity(3);
    if let Some(agent) = meta.agent.as_deref() {
        segments.push(capitalize_agent(agent));
    }
    if let Some(model_id) = meta.model_id.as_deref() {
        let provider_id = meta.provider_id.as_deref();
        let display_name = models
            .iter()
            .find(|model| {
                model.reference["id"].as_str() == Some(model_id)
                    && (provider_id.is_none()
                        || model.reference["providerID"].as_str() == provider_id)
                    && model
                        .reference
                        .get("variant")
                        .is_none_or(serde_json::Value::is_null)
            })
            .map(|model| {
                model
                    .label
                    .split_once(" · ")
                    .map(|(_, name)| name.to_owned())
                    .unwrap_or_else(|| model.label.clone())
            });
        let base = display_name.unwrap_or_else(|| match provider_id {
            Some(provider) => format!("{provider}/{model_id}"),
            None => model_id.to_owned(),
        });
        segments.push(base);
        if let Some(variant) = meta.variant.as_deref().filter(|v| !v.is_empty()) {
            segments.push(variant.to_owned());
        }
    }
    (!segments.is_empty()).then(|| segments.join(" • "))
}

#[cfg(test)]
#[test]
fn assistant_agent_meta_formats_agent_model_and_variant() {
    let models = vec![codenomad_client::agent_api::Model {
        reference: serde_json::json!({"providerID": "claude-agent", "id": "fable-5-2"}),
        label: "claude-agent · Fable 5.2".into(),
        included: true,
        limit: None,
    }];
    let meta = codenomad_client::http::MessageAgentMeta {
        agent: Some("build".into()),
        provider_id: Some("claude-agent".into()),
        model_id: Some("fable-5-2".into()),
        variant: Some("high".into()),
    };
    assert_eq!(
        format_agent_meta(&meta, &models).as_deref(),
        Some("Build • Fable 5.2 • high")
    );
    let fallback = codenomad_client::http::MessageAgentMeta {
        agent: Some("plan".into()),
        provider_id: Some("openai".into()),
        model_id: Some("gpt-5".into()),
        variant: None,
    };
    assert_eq!(
        format_agent_meta(&fallback, &models).as_deref(),
        Some("Plan • openai/gpt-5")
    );
}

// Matches Solid's message-item.tsx Date.toLocaleString(locale, { year: "numeric", month: "2-digit",
// day: "2-digit", hour: "2-digit", minute: "2-digit" }).
pub(crate) fn format_message_timestamp(millis: f64, locale: &str) -> Option<String> {
    let millis = (millis != 0.0 && millis.abs() <= 8.64e15).then_some(millis)?;
    format_local_timestamp(millis, locale)
}

#[cfg(target_arch = "wasm32")]
fn format_local_timestamp(millis: f64, locale: &str) -> Option<String> {
    use js_sys::{Array, Intl, Object, Reflect};
    use wasm_bindgen::JsValue;
    let options = Object::new();
    for (key, value) in [
        ("year", "numeric"),
        ("month", "2-digit"),
        ("day", "2-digit"),
        ("hour", "2-digit"),
        ("minute", "2-digit"),
    ] {
        Reflect::set(&options, &key.into(), &value.into()).ok()?;
    }
    let locales = Array::of1(&JsValue::from_str(locale));
    Intl::DateTimeFormat::new(&locales, &options)
        .format()
        .call1(&JsValue::UNDEFINED, &millis.into())
        .ok()?
        .as_string()
}

#[cfg(not(target_arch = "wasm32"))]
fn format_local_timestamp(millis: f64, locale: &str) -> Option<String> {
    let local = codenomad_host_process::local_clock((millis / 1000.0).floor() as i64)?;
    Some(format_civil_timestamp(local, locale))
}

#[cfg(not(target_arch = "wasm32"))]
fn format_civil_timestamp(local: (i32, i32, i32, i32, i32), locale: &str) -> String {
    let (year, month, day, hour, minute) = local;
    match locale {
        "en" => format!(
            "{month:02}/{day:02}/{year:04}, {:02}:{minute:02} {}",
            (hour + 11) % 12 + 1,
            if hour < 12 { "AM" } else { "PM" }
        ),
        "es" => format!("{day:02}/{month:02}/{year:04}, {hour:02}:{minute:02}"),
        "fr" => format!("{day:02}/{month:02}/{year:04} {hour:02}:{minute:02}"),
        "ru" | "he" | "de" => format!("{day:02}.{month:02}.{year:04}, {hour:02}:{minute:02}"),
        "tr" => format!("{day:02}.{month:02}.{year:04} {hour:02}:{minute:02}"),
        "ja" | "zh-Hans" => format!("{year:04}/{month:02}/{day:02} {hour:02}:{minute:02}"),
        "ne" => format!("{year:04}-{month:02}-{day:02}, {hour:02}:{minute:02}")
            .chars()
            .map(|ch| {
                ch.to_digit(10)
                    .and_then(|digit| char::from_u32('०' as u32 + digit))
                    .unwrap_or(ch)
            })
            .collect(),
        _ => format!("{day:02}/{month:02}/{year:04} {hour:02}:{minute:02}"),
    }
}

fn message_header_focused(s: &State, id: &str) -> bool {
    let Some(focused) = s.transcript_display.focused_key() else {
        return false;
    };
    focused
        .strip_prefix("copy-message-")
        .or_else(|| focused.strip_prefix("fork-message-"))
        .or_else(|| focused.strip_prefix("revert-message-"))
        .or_else(|| focused.strip_prefix("prune-message-"))
        .or_else(|| focused.strip_prefix("message-actions-"))
        .is_some_and(|rest| rest == id)
}

pub(super) fn is_hidden_control_row(m: &crate::Message) -> bool {
    matches!(
        m.role.as_str(),
        "idle" | "synthetic" | "skill" | "agent-switched" | "model-switched" | "location-switched"
    ) || matches!(m.parts.as_slice(), [Part::SubagentReport(_)])
}

fn build_message_with_groups(
    s: &State,
    rows: &[crate::history::Row],
    i: usize,
    backend_override: Option<&crate::backend::Backend>,
    groups: &Groups,
    touch: bool,
    preview: bool,
) -> (El, bool) {
    let m = &rows[i];
    if let Some(context) = context::view(s, m) {
        return (context, super::anchors::context_visible(s, &m.role));
    }
    if is_hidden_control_row(m) {
        return (col().key(m.id.clone()), false);
    }
    let tracks = !preview && crate::timeline::demanded(s);
    let blocks = tracks
        .then(|| super::anchors::blocks(m, super::anchors::steps(s, &m.id), false))
        .unwrap_or_default();
    let mut blocks = blocks.into_iter().peekable();
    let mut marker = |index| {
        while blocks.peek().is_some_and(|block| block.part < index) {
            blocks.next();
        }
        blocks
            .next_if(|block| block.part == index)
            .map(|block| block.marker)
    };
    if m.role == "shell" {
        let card = if let Some(shell) = m.parts.iter().find_map(|part| match part {
            Part::Shell(shell) => Some(shell),
            _ => None,
        }) {
            tools::view_shell(s, &m.id, shell, touch)
        } else if let Some(shell) = tools::shell_fallback(m) {
            tools::view_shell_fallback(s, &m.id, &shell, touch)
        } else {
            return (col().key(m.id.clone()), false);
        };
        let passage = super::reading::passage(
            s,
            card,
            &m.id,
            tools::tool_key(&m.id, &m.id),
            None,
            marker(None),
        );
        return (transcript::message_block(m.id.clone()).child(passage), true);
    }
    let is_user = m.role == "user";
    let timestamp = message_timestamp(s, m, backend_override);
    let agent_meta = message_agent_meta(s, m, backend_override);
    let make_header = |show_agent_meta: bool, scope_id: &str| {
        let speaker = if is_user {
            t("messageItem.speaker.you")
        } else if show_agent_meta {
            agent_meta
                .as_deref()
                .unwrap_or(t("messageItem.speaker.assistant"))
        } else {
            t("messageItem.speaker.assistant")
        };
        let reveal_message_actions = touch
            || s.transcript_display.messages.has_open_menu(scope_id)
            || s.transcript_display.messages.pruning(&m.id)
            || message_header_focused(s, scope_id);
        transcript::message_header(
            is_user,
            speaker,
            timestamp.as_deref(),
            super::message_actions::actions_with_id(s, m, scope_id),
            reveal_message_actions,
        )
    };
    let mut ordinal = 0;
    let text_claimed = std::cell::Cell::new(false);
    let prose_accent = if is_user {
        rune_theme_codenomad::markdown::ProseAccent::User
    } else {
        rune_theme_codenomad::markdown::ProseAccent::Assistant
    };
    let gap_key = format!("parts-gap-{}", m.id);
    let (initial, _) = part_window(m.parts.len(), 0);
    let (head, tail) = part_window(m.parts.len(), s.transcript_display.steps(&gap_key));
    let usage_after = super::usage::last_text(m).filter(|&index| index < head || index >= tail);
    let mut reveal_start = (head > initial).then(|| head.saturating_sub(PART_LIMIT));
    let mut group_end = 0;
    let wrap_reveal = |body: El, index: usize, reveal_start: &mut Option<usize>| {
        if reveal_start.is_some_and(|first| index >= first) {
            *reveal_start = None;
            col()
                .key(format!("{gap_key}-start"))
                .focusable(true)
                .tab_index(-1)
                .full_width()
                .child(body)
        } else {
            body
        }
    };

    let make_gap_row = || {
        let hidden = tail - head;
        let notice = catalogue::format(
            locale(),
            if hidden == 1 {
                "messageBlock.hiddenParts.one"
            } else {
                "messageBlock.hiddenParts.other"
            },
            &[("count", &hidden.to_string())],
        );
        let label = catalogue::format(
            locale(),
            "messageBlock.hiddenParts.show",
            &[("count", &hidden.min(PART_LIMIT).to_string())],
        );
        let key = gap_key.clone();
        layout::action_row()
            .key(gap_key.clone())
            .child(text(notice))
            .child(
                layout::button_tx(
                    &label,
                    false,
                    screen::action_tx(&s.input_scope, move |s, tx| {
                        tx.scroll_key_to(format!("{key}-start"), 0.0);
                        if tx.by_keys() {
                            tx.focus(format!("{key}-start"), true);
                        }
                        Display::reveal_next(s, &key);
                    }),
                )
                .key(format!("reveal-{gap_key}")),
            )
    };

    let wrap_passage =
        |body: El,
         key: String,
         mode: Option<crate::settings::TranscriptRow>,
         block: Option<codenomad_client::timeline::Marker<'_>>| {
            if preview {
                body.key(key)
            } else {
                super::reading::passage(s, body, &m.id, key, mode, block)
            }
        };
    let render_file_chip = |file: &crate::content::File| {
        if preview {
            super::attachments::file_chip_static(s, file)
        } else {
            super::attachments::file_chip(s, file)
        }
    };

    if is_user {
        let mut view = transcript::message_card(m.id.clone(), true, make_header(false, &m.id));
        if !m.body.is_empty() {
            let key = format!("body-{}", m.id);
            view = view.child(wrap_passage(
                rune_theme_codenomad::markdown::with_prose_accent(prose_accent, || {
                    document::prose_claimed(
                        s,
                        &m.id,
                        key.clone(),
                        &m.body,
                        false,
                        None,
                        Some(&text_claimed),
                    )
                }),
                key,
                None,
                marker(None),
            ));
        }
        let mut attachments = Vec::new();
        let flush_attachments = |view: El, attachments: &mut Vec<El>| -> El {
            if attachments.is_empty() {
                view
            } else {
                view.child(
                    rune_theme_codenomad::attachment::attachments_row()
                        .children(std::mem::take(attachments)),
                )
            }
        };
        for (index, part) in m.parts.iter().enumerate() {
            if index == head && head < tail {
                view = flush_attachments(view, &mut attachments);
                view = view.child(make_gap_row());
            }
            let visible = index < head || index >= tail;
            match part {
                Part::Text(body) => {
                    let key = format!("fragment-{}:{ordinal}", m.id);
                    ordinal += 1;
                    if visible && !body.text.trim().is_empty() {
                        view = flush_attachments(view, &mut attachments);
                        let passage = wrap_passage(
                            rune_theme_codenomad::markdown::with_prose_accent(prose_accent, || {
                                document::prose_claimed(
                                    s,
                                    &m.id,
                                    key.clone(),
                                    &body.text,
                                    false,
                                    body.part_index,
                                    Some(&text_claimed),
                                )
                            }),
                            key,
                            None,
                            marker(Some(index)),
                        );
                        view = view.child(wrap_reveal(passage, index, &mut reveal_start));
                    }
                }
                Part::Skill(skill) if visible => {
                    view = view.child(wrap_reveal(
                        super::attachments::skill_chip(skill),
                        index,
                        &mut reveal_start,
                    ));
                }
                Part::File(file) if visible => {
                    attachments.push(wrap_reveal(
                        render_file_chip(file),
                        index,
                        &mut reveal_start,
                    ));
                }
                _ => {}
            }
        }
        view = flush_attachments(view, &mut attachments);
        return (view, true);
    }

    // Assistant messages match Solid message-block.tsx: every content segment gets a speaker
    // header + left border (agent/model meta on the first segment, "Assistant" on subsequent
    // segments), while reasoning and tool/group rows render directly in the stream block (and
    // fully filtered/empty messages emit no orphan header).
    let mut items: Vec<El> = Vec::new();
    let mut pending_content: Vec<El> = Vec::new();
    let mut content_segments: usize = 0;
    let mut agent_meta_attached = false;
    let streaming_part = (!m.completed)
        .then(|| {
            m.parts
                .iter()
                .enumerate()
                .rfind(|(i, part)| {
                    (*i < head || *i >= tail) && super::reading::streaming_text(part)
                })
                .map(|(i, _)| i)
        })
        .flatten();
    let mut streaming_segment = false;
    let mut flush_content = |items: &mut Vec<El>, pending: &mut Vec<El>, streaming: &mut bool| {
        if pending.is_empty() {
            return;
        }
        let first = content_segments == 0;
        let scope_id = if first {
            m.id.clone()
        } else {
            format!("{}-seg-{content_segments}", m.id)
        };
        let header = Some(make_header(first, &scope_id));
        let card = transcript::assistant_content_card(header).children(std::mem::take(pending));
        let is_streaming = std::mem::take(streaming);
        items.push(if preview {
            card.key(format!("reply-segment-{content_segments}"))
        } else {
            super::reading::observe_long_reply(s, card, &m.id, content_segments, is_streaming)
        });
        content_segments += 1;
    };

    if m.parts.is_empty() && !m.body.trim().is_empty() {
        agent_meta_attached = true;
        streaming_segment = !m.completed;
        let key = format!("body-{}", m.id);
        pending_content.push(wrap_passage(
            rune_theme_codenomad::markdown::with_prose_accent(prose_accent, || {
                document::prose_claimed(
                    s,
                    &m.id,
                    key.clone(),
                    &m.body,
                    false,
                    None,
                    Some(&text_claimed),
                )
            }),
            key,
            None,
            marker(None),
        ));
    }

    for (index, part) in m.parts.iter().enumerate() {
        if index == head && head < tail {
            flush_content(&mut items, &mut pending_content, &mut streaming_segment);
            items.push(make_gap_row());
        }
        let visible = index < head || index >= tail;
        if index < group_end {
            ordinal += usize::from(matches!(part, Part::Text(_)));
            continue;
        }
        match part {
            Part::Text(body) => {
                let key = format!("fragment-{}:{ordinal}", m.id);
                ordinal += 1;
                if visible && !body.text.trim().is_empty() {
                    streaming_segment |= streaming_part == Some(index);
                    agent_meta_attached = true;
                    let el = wrap_passage(
                        rune_theme_codenomad::markdown::with_prose_accent(prose_accent, || {
                            document::prose_claimed(
                                s,
                                &m.id,
                                key.clone(),
                                &body.text,
                                !m.completed && body.provenance != TextProvenance::Closed,
                                body.part_index,
                                Some(&text_claimed),
                            )
                        }),
                        key,
                        None,
                        marker(Some(index)),
                    );
                    pending_content.push(wrap_reveal(el, index, &mut reveal_start));
                    if usage_after == Some(index) {
                        pending_content.extend(super::usage::message_in(s, rows, i, index));
                    }
                }
            }
            Part::Skill(skill) if visible => {
                let el = super::attachments::skill_chip(skill);
                pending_content.push(wrap_reveal(el, index, &mut reveal_start));
            }
            Part::File(file) if visible => {
                let el = render_file_chip(file);
                pending_content.push(wrap_reveal(el, index, &mut reveal_start));
            }
            Part::Tool(tool)
                if visible
                    && (tools::visible(s, &m.id, tool) || groups.awaiting(&m.id, &tool.id)) =>
            {
                flush_content(&mut items, &mut pending_content, &mut streaming_segment);
                let body = match groups.get(i, index) {
                    Some(chunk) => {
                        group_end = chunk.end;
                        chunk.view(
                            s,
                            &m.id,
                            m.completed,
                            &m.parts[index..group_end],
                            index,
                            None,
                            touch,
                            &mut marker,
                        )
                    }
                    None => Some(wrap_passage(
                        tools::view(s, &m.id, tool, touch),
                        tools::tool_key(&m.id, &tool.id),
                        Some(crate::settings::TranscriptRow::tool(&tool.name)),
                        marker(Some(index)),
                    )),
                };
                if let Some(body) = body {
                    items.push(wrap_reveal(body, index, &mut reveal_start));
                }
            }
            Part::Reasoning(fragment) if visible && fragment.visible() => {
                flush_content(&mut items, &mut pending_content, &mut streaming_segment);
                if let Some(chunk) = groups.get(i, index) {
                    group_end = chunk.end;
                    let show_meta = !agent_meta_attached && chunk.first;
                    let meta = show_meta.then_some(agent_meta.as_deref()).flatten();
                    if let Some(body) = chunk.view(
                        s,
                        &m.id,
                        m.completed,
                        &m.parts[index..group_end],
                        index,
                        meta,
                        touch,
                        &mut marker,
                    ) {
                        if show_meta {
                            agent_meta_attached = true;
                        }
                        items.push(wrap_reveal(body, index, &mut reveal_start));
                    }
                }
            }
            Part::Tool(_)
            | Part::Reasoning(_)
            | Part::SubagentReport(_)
            | Part::System(_)
            | Part::Shell(_)
            | Part::Skill(_)
            | Part::File(_)
            | Part::PriorUsage(_) => {}
        }
    }
    flush_content(&mut items, &mut pending_content, &mut streaming_segment);
    if items.is_empty() {
        (col().key(m.id.clone()), false)
    } else {
        (
            transcript::message_block(m.id.clone()).children(items),
            true,
        )
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn message_timestamp_matches_solid_intl_in_all_app_locales() {
    let midnight = (2026, 1, 5, 0, 7);
    let morning = (2026, 3, 9, 8, 5);
    let noon = (2026, 6, 15, 12, 0);
    let evening = (2026, 11, 28, 17, 37);
    for (locale, m0, m1, m2, m3) in [
        (
            "en",
            "01/05/2026, 12:07 AM",
            "03/09/2026, 08:05 AM",
            "06/15/2026, 12:00 PM",
            "11/28/2026, 05:37 PM",
        ),
        (
            "es",
            "05/01/2026, 00:07",
            "09/03/2026, 08:05",
            "15/06/2026, 12:00",
            "28/11/2026, 17:37",
        ),
        (
            "fr",
            "05/01/2026 00:07",
            "09/03/2026 08:05",
            "15/06/2026 12:00",
            "28/11/2026 17:37",
        ),
        (
            "ru",
            "05.01.2026, 00:07",
            "09.03.2026, 08:05",
            "15.06.2026, 12:00",
            "28.11.2026, 17:37",
        ),
        (
            "ja",
            "2026/01/05 00:07",
            "2026/03/09 08:05",
            "2026/06/15 12:00",
            "2026/11/28 17:37",
        ),
        (
            "zh-Hans",
            "2026/01/05 00:07",
            "2026/03/09 08:05",
            "2026/06/15 12:00",
            "2026/11/28 17:37",
        ),
        (
            "he",
            "05.01.2026, 00:07",
            "09.03.2026, 08:05",
            "15.06.2026, 12:00",
            "28.11.2026, 17:37",
        ),
        (
            "de",
            "05.01.2026, 00:07",
            "09.03.2026, 08:05",
            "15.06.2026, 12:00",
            "28.11.2026, 17:37",
        ),
        (
            "tr",
            "05.01.2026 00:07",
            "09.03.2026 08:05",
            "15.06.2026 12:00",
            "28.11.2026 17:37",
        ),
        (
            "ne",
            "२०२६-०१-०५, ००:०७",
            "२०२६-०३-०९, ०८:०५",
            "२०२६-०६-१५, १२:००",
            "२०२६-११-२८, १७:३७",
        ),
    ] {
        assert_eq!(
            format_civil_timestamp(midnight, locale),
            m0,
            "{locale} midnight"
        );
        assert_eq!(
            format_civil_timestamp(morning, locale),
            m1,
            "{locale} morning"
        );
        assert_eq!(format_civil_timestamp(noon, locale), m2, "{locale} noon");
        assert_eq!(
            format_civil_timestamp(evening, locale),
            m3,
            "{locale} evening"
        );
    }
}
