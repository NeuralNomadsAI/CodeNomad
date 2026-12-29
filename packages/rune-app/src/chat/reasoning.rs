use super::{
    actions::Display,
    document,
    message_actions::{self, PartTarget},
};
use crate::{
    State,
    content::{Reasoning, TextProvenance},
    screen,
    settings::TranscriptRow,
    strings::{locale, t},
};
use rune::{El, text};
use rune_theme_codenomad::{
    catalogue, layout::Layout, markdown, timeline::search::Query, transcript,
};

#[cfg(test)]
mod streaming_tests;
#[cfg(test)]
mod tests;

pub(crate) fn block_key(message: &str, ordinal: usize) -> String {
    format!("reasoning-{message}:{ordinal}")
}

pub(super) fn duration_ms(part: &Reasoning) -> u64 {
    part.created
        .zip(part.completed)
        .and_then(|(start, end)| end.checked_sub(start))
        .unwrap_or(0)
}

pub(super) struct Summary<'a> {
    pub title: Option<&'a str>,
    pub body: &'a str,
    stripped_units: usize,
}

fn strip_blank_line(rest: &str) -> Option<&str> {
    let rest = rest
        .strip_prefix("\r\n")
        .or_else(|| rest.strip_prefix('\n'))?;
    rest.strip_prefix("\r\n")
        .or_else(|| rest.strip_prefix('\n'))
}

fn bounded_prefix(text: &str, max_units: usize) -> &str {
    let mut units = 0;
    for (index, ch) in text.char_indices() {
        let next = units + ch.len_utf16();
        if next > max_units {
            return &text[..index];
        }
        units = next;
    }
    text
}

fn parse_header_hint(part: &Reasoning) -> (Option<&str>, bool) {
    let content = part.text.trim_start();
    if let Some(source) = content.strip_prefix("**")
        && let Some((title, rest)) = source.split_once("**")
    {
        let trimmed = title.trim();
        if !trimmed.is_empty() && !title.contains(['*', '\n', '\r']) {
            if rest.trim_end().is_empty() {
                return (Some(trimmed), part.units > part.retained_units);
            }
            if let Some(body) = strip_blank_line(rest) {
                return (
                    Some(trimmed),
                    !body.trim_end().is_empty() || part.units > part.retained_units,
                );
            }
        }
    }
    (
        None,
        !content.is_empty() || part.units > part.retained_units,
    )
}

pub(super) fn parse_summary(text: &str) -> Summary<'_> {
    let leading = text.len() - text.trim_start().len();
    let content = text.trim();
    let trailing_start = leading + content.len();
    let trim_units =
        text[..leading].encode_utf16().count() + text[trailing_start..].encode_utf16().count();
    if let Some(source) = content.strip_prefix("**")
        && let Some((title, rest)) = source.split_once("**")
    {
        let trimmed = title.trim();
        let body = if rest.is_empty() {
            Some("")
        } else {
            strip_blank_line(rest).map(str::trim_end)
        };
        if !trimmed.is_empty()
            && !title.contains(['*', '\n', '\r'])
            && let Some(body) = body
        {
            let prefix_len = content.len() - body.len();
            let stripped_units = trim_units + content[..prefix_len].encode_utf16().count();
            return Summary {
                title: Some(trimmed),
                body,
                stripped_units,
            };
        }
    }
    Summary {
        title: None,
        body: content,
        stripped_units: trim_units,
    }
}

pub(super) fn extract_title(text: &str) -> Option<String> {
    parse_summary(text)
        .title
        .map(|title| bounded_prefix(title, document::TOOL_LIMIT).to_owned())
}

fn is_generic_reasoning_title(title: &str) -> bool {
    let trimmed = title.trim();
    if trimmed.is_empty() {
        return true;
    }
    let normalized = trimmed.to_lowercase();
    [
        t("messageBlock.reasoning.thinkingLabel"),
        t("messageBlock.reasoning.thoughtLabel"),
        t("messageBlock.reasoning.thoughtsFallback"),
        "Thinking",
        "Thought",
        "Thoughts",
    ]
    .into_iter()
    .any(|label| label.to_lowercase() == normalized)
}

fn body_totals(part: &Reasoning, summary: &Summary<'_>) -> (usize, usize) {
    (
        part.retained_units.saturating_sub(summary.stripped_units),
        part.units.saturating_sub(summary.stripped_units),
    )
}

fn has_body(part: &Reasoning, summary: &Summary<'_>) -> bool {
    let (retained, total) = body_totals(part, summary);
    !summary.body.is_empty() || total > retained
}

pub(super) fn delta_header(part: &Reasoning) -> (bool, Option<String>, bool) {
    let summary = parse_summary(&part.text);
    (
        part.visible(),
        summary
            .title
            .map(|title| bounded_prefix(title, document::TOOL_LIMIT).to_owned()),
        has_body(part, &summary),
    )
}

pub(super) struct GroupView<'a> {
    pub key: &'a str,
    pub keys: &'a [String],
    pub members: &'a [PartTarget],
    pub count: usize,
    pub duration_ms: u64,
    pub title: Option<&'a str>,
    pub agent_meta: Option<&'a str>,
    pub touch: bool,
    pub completed: bool,
    pub all_completed: bool,
    pub message_completed: bool,
    pub expanded: bool,
    pub search_id: Option<u64>,
    pub first: bool,
}

fn reasoning_header_focused(s: &State, toggle_key: &str, fragment: &str) -> bool {
    let Some(focused) = s.transcript_display.focused_key() else {
        return false;
    };
    focused == toggle_key
        || focused
            .strip_prefix("copy-")
            .or_else(|| focused.strip_prefix("delete-"))
            .is_some_and(|rest| rest == fragment)
}

fn group_header_focused(s: &State, key: &str) -> bool {
    let Some(focused) = s.transcript_display.focused_key() else {
        return false;
    };
    focused
        .strip_prefix("toggle-")
        .or_else(|| focused.strip_prefix("delete-group-"))
        .is_some_and(|rest| rest == key)
}

/// Resolve a rail run to the first displayed fragment of its visible segment.
pub(crate) fn run_anchor(
    message: &crate::Message,
    omitted: std::ops::Range<usize>,
    run: usize,
    continuation: bool,
) -> Option<String> {
    use crate::content::Part;
    let mut next = 0;
    let mut current = None;
    let mut emitted = false;
    for (index, part) in message.parts.iter().enumerate() {
        match part {
            Part::Reasoning(part) if part.visible() => {
                let split_by_native = part.run_ordinal.is_some()
                    && current.is_some_and(|prev| Some(prev) != part.run_ordinal);
                if current.is_none() || split_by_native {
                    let ordinal = part.run_ordinal.unwrap_or(next);
                    next = ordinal + 1;
                    current = Some(ordinal);
                    emitted = false;
                }
                let ordinal = current.unwrap();
                if ordinal == run && !omitted.contains(&index) {
                    let resumed = emitted && index >= omitted.end && !omitted.is_empty();
                    if (!emitted || resumed) && continuation == resumed {
                        return Some(block_key(&message.id, part.ordinal));
                    }
                    emitted = true;
                }
            }
            Part::Reasoning(_) | Part::PriorUsage(_) => {}
            Part::Text(text) if text.text.trim().is_empty() => {}
            _ => current = None,
        }
    }
    None
}

pub(super) fn view_chunk<'a>(
    s: &State,
    message: &'a str,
    parts: &[crate::content::Part],
    start: usize,
    group: GroupView<'_>,
    marker: &mut impl FnMut(Option<usize>) -> Option<codenomad_client::timeline::Marker<'a>>,
) -> Option<El> {
    if !super::anchors::reasoning_visible(s) {
        return None;
    }
    if !group.first && !group.expanded {
        return None;
    }
    let mut first_marker = marker(Some(start));
    if group.count == 1 {
        let part = parts.iter().find_map(|part| match part {
            crate::content::Part::Reasoning(part) if part.visible() => Some(part),
            _ => None,
        })?;
        let fragment = block_key(message, part.ordinal);
        let toggle_keys = group.keys.to_vec();
        let expanded = group.expanded;
        let search_id = group.search_id;
        let card = reasoning_card(
            s,
            message,
            &fragment,
            part,
            group.completed,
            group.message_completed,
            group.agent_meta,
            group.touch,
            format!("toggle-{fragment}"),
            None,
            expanded,
            move |s| {
                if let Some(id) = search_id {
                    Display::set_group_search_collapsed(s, id, &toggle_keys, expanded);
                } else {
                    Display::set_group_expanded(s, &toggle_keys, !expanded);
                }
            },
        );
        return Some(super::reading::passage(
            s,
            card,
            message,
            fragment,
            Some(TranscriptRow::Thinking),
            first_marker.take(),
        ));
    }
    if !group.first {
        let rtl = catalogue::direction(locale()) == "rtl";
        let mut container = transcript::reasoning_group_parts(rtl);
        let mut any = false;
        for (offset, part) in parts.iter().enumerate() {
            let crate::content::Part::Reasoning(part) = part else {
                continue;
            };
            if !part.visible() {
                continue;
            }
            let block_marker = if !any {
                first_marker.take()
            } else {
                marker(Some(start + offset))
            };
            any = true;
            let fragment = block_key(message, part.ordinal);
            let card = sub_card(
                s,
                message,
                &fragment,
                part,
                group.completed,
                group.message_completed,
                group.touch,
            );
            container = container.child(super::reading::passage(
                s,
                card,
                message,
                fragment,
                Some(TranscriptRow::Thinking),
                block_marker,
            ));
        }
        return any.then(|| transcript::technical_group(None, Some(container)));
    }
    let distinct_title = group
        .title
        .filter(|title| !is_generic_reasoning_title(title));
    let (base, title) = match distinct_title {
        Some(title) => (t("messageBlock.reasoning.thinkingLabel"), title),
        None => ("", t("messageBlock.reasoning.thoughtsFallback")),
    };
    let steps = catalogue::format(
        locale(),
        "messageBlock.reasoning.steps.other",
        &[("count", &group.count.to_string())],
    );
    let duration = super::tools::duration::caption(group.duration_ms, false);
    let toggle = group.keys.to_vec();
    let expanded = group.expanded;
    let search_id = group.search_id;
    let title = transcript::reasoning_title(transcript::part_header_title(text(title)), duration);
    let mut group_actions = Vec::new();
    let mut group_deleting = false;
    if group.completed
        && group.all_completed
        && group.members.len() == group.count
        && message_actions::has_backend(s)
    {
        let members = group.members.to_vec();
        let delete_key = format!("delete-group-{}", group.key);
        group_deleting = s.transcript_display.messages.pruning_group(&delete_key);
        if message_actions::show_delete_parts(s) || group_deleting {
            let focus_key = delete_key.clone();
            group_actions.push(
                transcript::delete_button(
                    t(if group_deleting {
                        "messagePart.actions.deleting"
                    } else {
                        "messagePart.actions.delete"
                    }),
                    !message_actions::can_delete_parts(s),
                    group_deleting,
                    screen::action(&s.input_scope, move |s| {
                        message_actions::delete_parts_with_focus(
                            s,
                            Some(focus_key.clone()),
                            members.clone(),
                        );
                    }),
                )
                .key(delete_key),
            );
        }
    }
    let reveal_group_actions = super::tools::reveal_header_actions_global(s, group.touch)
        || group_header_focused(s, group.key)
        || group_deleting;
    let header = transcript::group_header_with_actions(
        format!("toggle-{}", group.key),
        group.agent_meta,
        base,
        Some(title),
        vec![steps],
        group_actions,
        reveal_group_actions,
        !group.completed && s.phase == crate::Phase::Streaming,
        expanded,
        false,
        screen::action(&s.input_scope, move |s| {
            if let Some(id) = search_id {
                Display::set_group_search_collapsed(s, id, &toggle, expanded);
            } else {
                Display::set_group_expanded(s, &toggle, !expanded);
            }
        }),
    );
    let expanded_parts = if expanded {
        let rtl = catalogue::direction(locale()) == "rtl";
        let mut group_parts = transcript::reasoning_group_parts(rtl);
        let mut is_first_visible = true;
        for (offset, part) in parts.iter().enumerate() {
            let crate::content::Part::Reasoning(part) = part else {
                continue;
            };
            if !part.visible() {
                continue;
            }
            let fragment = block_key(message, part.ordinal);
            let card = sub_card(
                s,
                message,
                &fragment,
                part,
                group.completed,
                group.message_completed,
                group.touch,
            );
            if is_first_visible {
                is_first_visible = false;
                group_parts = group_parts.child(card);
            } else {
                group_parts = group_parts.child(super::reading::passage(
                    s,
                    card,
                    message,
                    fragment,
                    Some(TranscriptRow::Thinking),
                    marker(Some(start + offset)),
                ));
            }
        }
        Some(group_parts)
    } else {
        None
    };
    let container = transcript::technical_group(Some(header), expanded_parts);
    Some(super::reading::passage(
        s,
        container,
        message,
        group.key.to_owned(),
        Some(TranscriptRow::Thinking),
        first_marker.take(),
    ))
}

fn sub_card(
    s: &State,
    message: &str,
    fragment: &str,
    part: &Reasoning,
    group_completed: bool,
    message_completed: bool,
    touch: bool,
) -> El {
    let card_key = format!("card-{fragment}");
    let query = super::search_hit::query(
        s,
        message,
        codenomad_client::search::Kind::Reasoning,
        part.part_index,
    );
    let search_id = query.filter(|q| q.active).and_then(|_| {
        s.transcript_display
            .search_highlight
            .as_ref()
            .map(|hit| hit.id)
    });
    let expanded = if let Some(id) = search_id {
        s.transcript_display
            .card_search_expanded(id, &card_key, true)
    } else {
        s.transcript_display.expanded(&card_key, true)
    };
    let toggle_state = card_key.clone();
    reasoning_card(
        s,
        message,
        fragment,
        part,
        group_completed || message_completed || part.completed.is_some(),
        message_completed,
        None,
        touch,
        format!("toggle-card-{fragment}"),
        Some(card_key),
        expanded,
        move |s| {
            if let Some(id) = search_id {
                Display::set_card_search_expanded(s, id, &toggle_state, !expanded);
            } else {
                Display::set_expanded(s, &toggle_state, !expanded);
            }
        },
    )
}

#[allow(clippy::too_many_arguments)]
fn reasoning_card(
    s: &State,
    message: &str,
    fragment: &str,
    part: &Reasoning,
    completed: bool,
    message_completed: bool,
    agent_meta: Option<&str>,
    touch: bool,
    toggle_key: String,
    card_key: Option<String>,
    expanded: bool,
    toggle: impl Fn(&mut State) + 'static,
) -> El {
    let display = &s.transcript_display;
    let streaming = !message_completed && s.phase == crate::Phase::Streaming;
    let throttled = !message_completed
        && part.provenance != TextProvenance::Closed
        && part.units > document::TOOL_LIMIT;
    let live_tick = (part.created.is_some() && part.completed.is_none() && streaming)
        .then(|| (display.tool_clock.epoch(), display.tool_clock.generation()));
    let body_steps = display.steps(&format!("{fragment}-body"));
    let search_hit = display
        .search_highlight
        .as_ref()
        .filter(|hit| hit.message == message);
    let delete_target =
        (message_completed && part.part_index.is_some() && message_actions::has_backend(s))
            .then(|| message_actions::reasoning_target(message, part));
    let deleting = delete_target
        .as_ref()
        .is_some_and(|target| s.transcript_display.messages.pruning_target(target));
    let reveal_actions = super::tools::reveal_header_actions_global(s, touch)
        || reasoning_header_focused(s, &toggle_key, fragment)
        || deleting;
    let stamp = (
        (
            &toggle_key,
            card_key.as_deref(),
            expanded,
            completed,
            message_completed,
            streaming,
            s.history_detached,
            part.part_index,
            part.provenance == TextProvenance::Closed,
            part.created,
            part.completed,
            (!throttled).then_some((part.units, part.retained_units)),
        ),
        (
            (throttled && expanded).then_some(display.stream_version()),
            throttled.then(|| parse_header_hint(part)),
            (!throttled).then_some(part.text.as_str()),
            live_tick,
            body_steps,
            display.search_revealed(fragment),
            search_hit,
            message_actions::has_backend(s),
            (
                message_actions::show_delete_parts(s),
                message_actions::can_delete_parts(s),
                deleting,
            ),
            std::rc::Rc::as_ptr(&s.input_scope) as usize,
            locale(),
        ),
        (agent_meta, reveal_actions),
    );
    let card = markdown::hold_frame(format!("memo-reasoning-{fragment}"), stamp, || {
        let claimed = std::cell::Cell::new(false);
        let query = super::search_hit::query(
            s,
            message,
            codenomad_client::search::Kind::Reasoning,
            part.part_index,
        )
        .map(|q| Query {
            claimed: Some(&claimed),
            ..q
        });
        let summary = parse_summary(&part.text);
        let (retained, total) = body_totals(part, &summary);
        let has_body = has_body(part, &summary);
        let open = has_body && expanded;
        let distinct_title = summary
            .title
            .filter(|title| !is_generic_reasoning_title(title));
        let thinking = t("messageBlock.reasoning.thinkingLabel");
        let (type_label, title_el) = match distinct_title {
            Some(title) => {
                let shown = bounded_prefix(title, document::search_limit_for(s, fragment, query));
                (
                    if card_key.is_some() { "" } else { thinking },
                    transcript::part_header_title(rune_theme_codenomad::timeline::search::ink(
                        text(shown),
                        shown,
                        query,
                    )),
                )
            }
            None => (
                "",
                transcript::part_header_title(text(if completed {
                    t("messageBlock.reasoning.thoughtsFallback")
                } else {
                    thinking
                })),
            ),
        };
        let timing = part
            .created
            .map(|start| (start, part.completed))
            .filter(|(_, end)| end.is_some() || streaming);
        let meta = super::tools::duration::view(
            s,
            fragment,
            timing,
            title_el,
            transcript::reasoning_title,
        );
        let mut card_actions = Vec::new();
        if !part.text.trim().is_empty() {
            let owner = message.to_owned();
            let ordinal = part.ordinal;
            card_actions.push(
                transcript::copy_action(
                    t("messageBlock.reasoning.copyAriaLabel"),
                    screen::action_tx(&s.input_scope, move |s, tx| {
                        s.transcript_display.children.cancel_copy();
                        if let Some(part) =
                            s.messages
                                .iter()
                                .rfind(|row| row.id == owner)
                                .and_then(|row| {
                                    row.parts.iter().find_map(|part| match part {
                                        crate::content::Part::Reasoning(part)
                                            if part.ordinal == ordinal =>
                                        {
                                            Some(part)
                                        }
                                        _ => None,
                                    })
                                })
                        {
                            tx.copy(part.text.trim());
                        }
                    }),
                )
                .key(format!("copy-{fragment}")),
            );
        }
        if let Some(target) = delete_target
            && (message_actions::show_delete_parts(s) || deleting)
        {
            let delete_key = format!("delete-{fragment}");
            let focus_key = delete_key.clone();
            card_actions.push(
                transcript::delete_button(
                    t(if deleting {
                        "messagePart.actions.deleting"
                    } else {
                        "messagePart.actions.delete"
                    }),
                    !message_actions::can_delete_parts(s),
                    deleting,
                    screen::action(&s.input_scope, move |s| {
                        message_actions::delete_parts_with_focus(
                            s,
                            Some(focus_key.clone()),
                            vec![target.clone()],
                        );
                    }),
                )
                .key(delete_key),
            );
        }
        let header = transcript::group_header_with_actions(
            toggle_key.clone(),
            agent_meta,
            type_label,
            Some(meta),
            Vec::new(),
            card_actions,
            reveal_actions,
            card_key.is_none() && streaming && !completed && part.completed.is_none(),
            open,
            !has_body,
            screen::action(&s.input_scope, move |s| {
                if has_body {
                    toggle(s);
                }
            }),
        );
        transcript::reasoning_card(
            header,
            open.then(|| {
                body(
                    s,
                    message,
                    fragment,
                    part,
                    message_completed,
                    summary.body,
                    (retained, total),
                    query,
                )
            }),
        )
    });
    match card_key {
        Some(key) => card.key(key),
        None => card,
    }
}

#[allow(clippy::too_many_arguments)]
fn body(
    s: &State,
    message: &str,
    key: &str,
    part: &Reasoning,
    message_completed: bool,
    body_text: &str,
    totals: (usize, usize),
    query: Option<Query<'_>>,
) -> El {
    // While the fragment streams, the pane follows its bottom; a settled card opens from its top.
    // Both variants share a key so the reader's position survives the switch.
    let streaming = !message_completed
        && s.phase == crate::Phase::Streaming
        && part.provenance != TextProvenance::Closed;
    let window = document::window_with_total_stable(
        s,
        format!("{key}-body"),
        &[body_text],
        document::search_limit_for(s, key, query),
        Some(totals),
        |shown, units| {
            let build = || {
                #[cfg(test)]
                s.transcript_display
                    .reasoning_body_builds
                    .set(s.transcript_display.reasoning_body_builds.get() + 1);
                transcript::reasoning_text(
                    rune_theme_codenomad::timeline::search::ink(text(shown), shown, query)
                        .full_width()
                        .wrap()
                        .content_direction()
                        .selectable(true),
                )
            };
            let truncated = shown.len() < body_text.len();
            if !message_completed
                && part.provenance != TextProvenance::Closed
                && (units > document::TOOL_LIMIT || truncated)
            {
                markdown::hold_frame(
                    format!("{key}-stream"),
                    (
                        (!truncated).then_some(s.transcript_display.stream_version()),
                        truncated,
                        truncated.then_some((
                            shown.len(),
                            document::sample_bytes(shown),
                            s.transcript_display.session_candidates_revision(),
                            s.transcript_display.non_append_content_revision(),
                        )),
                        s.transcript_display.steps(&format!("{key}-body")),
                        std::rc::Rc::as_ptr(&s.input_scope) as usize,
                        query.is_some_and(|q| q.claimed.is_some_and(|c| c.get())),
                        s.transcript_display
                            .search_highlight
                            .as_ref()
                            .filter(|hit| hit.message == message),
                    ),
                    build,
                )
            } else {
                build()
            }
        },
    );
    let pane = if streaming {
        markdown::following_tool_pane(window, false)
    } else {
        markdown::tool_pane(window, false)
    }
    .key(format!("{key}-body-scroll"));
    crate::chat::reading::inner_scroller(pane, false)
}
