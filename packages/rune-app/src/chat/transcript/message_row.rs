use super::super::{anchors, attachments, message_actions, reading, tools, usage};
use super::{
    Display, Groups, PART_LIMIT, context, document, is_hidden_control_row, message_header_focused,
    metadata::{message_agent_meta, message_timestamp},
    part_window,
};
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

pub(super) fn build_message_with_groups(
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
        return (context, anchors::context_visible(s, &m.role));
    }
    if is_hidden_control_row(m) {
        return (col().key(m.id.clone()), false);
    }
    let tracks = !preview && crate::timeline::demanded(s);
    let blocks = tracks
        .then(|| anchors::blocks(m, anchors::steps(s, &m.id), false))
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
    let too_large = m.parts.contains(&Part::TooLarge);
    if m.role == "shell" && !too_large {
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
        let passage = reading::passage(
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
        let touch = message_actions::touch_input(s, touch);
        let reveal_message_actions = touch
            || s.transcript_display.messages.has_open_menu(scope_id)
            || s.transcript_display.messages.pruning(&m.id)
            || message_header_focused(s, scope_id);
        transcript::message_header(
            is_user,
            speaker,
            timestamp.as_deref(),
            message_actions::actions_with_id(s, m, scope_id, touch),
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
    let parts = m.display_parts();
    let (initial, _) = part_window(parts.len(), 0);
    let (head, tail) = part_window(parts.len(), s.transcript_display.steps(&gap_key));
    let usage_after = usage::last_text(m).filter(|&index| index < head || index >= tail);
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
                reading::passage(s, body, &m.id, key, mode, block)
            }
        };
    let render_file_chip = |file: &crate::content::File| {
        if preview {
            attachments::file_chip_static(s, file)
        } else {
            attachments::file_chip(s, file)
        }
    };

    if too_large {
        let notice = wrap_passage(
            text(t("toolCall.output.tooLarge")).role("status"),
            format!("too-large-{}", m.id),
            None,
            marker((!is_user).then_some(0)),
        );
        let block = if is_user {
            transcript::message_card(m.id.clone(), true, make_header(false, &m.id)).child(notice)
        } else {
            let header = Some(make_header(true, &m.id));
            transcript::message_block(m.id.clone())
                .child(transcript::assistant_content_card(header).child(notice))
        };
        return (block, true);
    }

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
        let mut gallery: Option<super::super::media::GalleryScope<'_>> = None;
        let flush_attachments = |view: El,
                                 attachments: &mut Vec<El>,
                                 gallery: &mut Option<super::super::media::GalleryScope<'_>>|
         -> El {
            *gallery = None;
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
                view = flush_attachments(view, &mut attachments, &mut gallery);
                view = view.child(make_gap_row());
            }
            let visible = index < head || index >= tail;
            match part {
                Part::Text(body) => {
                    let key = format!("fragment-{}:{ordinal}", m.id);
                    ordinal += 1;
                    if visible && !body.text.trim().is_empty() {
                        view = flush_attachments(view, &mut attachments, &mut gallery);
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
                        attachments::skill_chip(skill),
                        index,
                        &mut reveal_start,
                    ));
                }
                Part::File(file) if visible => {
                    if !preview && gallery.is_none() {
                        gallery = Some(super::super::media::GalleryScope::enter(
                            &s.transcript_display.pictures,
                        ));
                    }
                    attachments.push(wrap_reveal(
                        render_file_chip(file),
                        index,
                        &mut reveal_start,
                    ));
                }
                _ => {}
            }
        }
        view = flush_attachments(view, &mut attachments, &mut gallery);
        return (view, true);
    }

    // Assistant messages match Solid message-block.tsx: every content segment gets a speaker
    // header + left border (agent/model meta on the first segment, "Assistant" on subsequent
    // segments), while reasoning and tool/group rows render directly in the stream block (and
    // fully filtered/empty messages emit no orphan header).
    let _gallery = (!preview)
        .then(|| super::super::media::GalleryScope::enter(&s.transcript_display.pictures));
    let mut items: Vec<El> = Vec::new();
    let mut pending_content: Vec<El> = Vec::new();
    let mut content_segments: usize = 0;
    let mut agent_meta_attached = false;
    let streaming_part = (!m.completed)
        .then(|| {
            m.parts
                .iter()
                .enumerate()
                .rfind(|(i, part)| (*i < head || *i >= tail) && reading::streaming_text(part))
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
            reading::observe_long_reply(s, card, &m.id, content_segments, is_streaming)
        });
        content_segments += 1;
    };

    if parts.is_empty() && !m.body.trim().is_empty() {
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

    for (index, part) in parts.iter().enumerate() {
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
                        pending_content.extend(usage::message_in(s, rows, i, index));
                    }
                }
            }
            Part::Skill(skill) if visible => {
                let el = attachments::skill_chip(skill);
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
            | Part::PriorUsage(_)
            | Part::TooLarge => {}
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
