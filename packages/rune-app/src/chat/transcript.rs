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

pub fn rows(s: &State, touch: bool) -> El {
    let locale = locale();
    let groups = Groups::project(s);
    let visible = s.transcript_display.messages.visible(&s.messages);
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
    layout::transcript_rows(
        count,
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
                    super::reading::row(
                        s,
                        s.messages[i].id.clone(),
                        message_with_groups(s, i, &groups, touch),
                    )
                } else {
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

#[cfg(test)]
pub fn message(s: &State, i: usize) -> El {
    message_with_groups(s, i, &Groups::project(s), false)
}

fn message_timestamp(s: &State, m: &crate::Message) -> Option<String> {
    let created_ms = s
        .transcript_display
        .messages
        .backend()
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

fn message_agent_meta(s: &State, m: &crate::Message) -> Option<String> {
    if m.role == "user" {
        return None;
    }
    let meta = s
        .transcript_display
        .messages
        .backend()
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

fn message_with_groups(s: &State, i: usize, groups: &Groups, touch: bool) -> El {
    let m = &s.messages[i];
    if let Some(context) = context::view(s, m) {
        return context;
    }
    if is_hidden_control_row(m) {
        return col().key(m.id.clone());
    }
    let tracks = crate::timeline::demanded(s);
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
    let is_user = m.role == "user";
    let timestamp = message_timestamp(s, m);
    let agent_meta = message_agent_meta(s, m);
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

    if is_user {
        let mut view = transcript::message_card(m.id.clone(), true, make_header(false, &m.id));
        if !m.body.is_empty() {
            let key = format!("body-{}", m.id);
            view = view.child(super::reading::passage(
                s,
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
                &m.id,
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
                        let passage = super::reading::passage(
                            s,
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
                            &m.id,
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
                        super::attachments::file_chip(s, file),
                        index,
                        &mut reveal_start,
                    ));
                }
                _ => {}
            }
        }
        view = flush_attachments(view, &mut attachments);
        return view;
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
        items.push(super::reading::observe_long_reply(
            s,
            card,
            &m.id,
            content_segments,
            std::mem::take(streaming),
        ));
        content_segments += 1;
    };

    if m.parts.is_empty() && !m.body.trim().is_empty() {
        agent_meta_attached = true;
        streaming_segment = !m.completed;
        let key = format!("body-{}", m.id);
        pending_content.push(super::reading::passage(
            s,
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
            &m.id,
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
                    let el = super::reading::passage(
                        s,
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
                        &m.id,
                        key,
                        None,
                        marker(Some(index)),
                    );
                    pending_content.push(wrap_reveal(el, index, &mut reveal_start));
                    if usage_after == Some(index) {
                        pending_content.extend(super::usage::message(s, i, index));
                    }
                }
            }
            Part::Skill(skill) if visible => {
                let el = super::attachments::skill_chip(skill);
                pending_content.push(wrap_reveal(el, index, &mut reveal_start));
            }
            Part::File(file) if visible => {
                let el = super::attachments::file_chip(s, file);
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
                    None => Some(super::reading::passage(
                        s,
                        tools::view(s, &m.id, tool, touch),
                        &m.id,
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
            | Part::Skill(_)
            | Part::File(_) => {}
        }
    }
    flush_content(&mut items, &mut pending_content, &mut streaming_segment);
    if items.is_empty() {
        col().key(m.id.clone())
    } else {
        transcript::message_block(m.id.clone()).children(items)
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
