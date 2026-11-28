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

#[derive(Clone, Copy)]
enum RowSource {
    Committed(usize),
    Pending(usize),
}

pub fn rows(s: &State) -> El {
    let locale = locale();
    let groups = Groups::project(s);
    let visible = s.transcript_display.messages.visible(&s.messages);
    let pending = if s.history_detached {
        &[][..]
    } else {
        s.transcript_display.queue.items()
    };
    let mut order = Vec::with_capacity(visible.len() + pending.len());
    for index in 0..visible.len() {
        order.push(RowSource::Committed(index));
    }
    for (index, item) in pending.iter().enumerate() {
        if !visible.iter().any(|row| row.id == item.id) {
            order.push(RowSource::Pending(index));
        }
    }
    let keys = std::rc::Rc::new(order);
    let rows = keys.clone();
    layout::transcript_rows(
        keys.len(),
        move |s: &State, i| match keys[i] {
            RowSource::Committed(index) => s.messages[index].id.clone().into(),
            RowSource::Pending(index) => {
                s.transcript_display.queue.items()[index].id.clone().into()
            }
        },
        move |s: &State, i| {
            crate::strings::with_locale(locale, || match rows[i] {
                RowSource::Committed(index) => super::reading::row(
                    s,
                    s.messages[index].id.clone(),
                    message_with_groups(s, index, &groups),
                ),
                RowSource::Pending(index) => {
                    let item = &s.transcript_display.queue.items()[index];
                    super::reading::row(s, item.id.clone(), super::queue::message(s, item))
                }
            })
        },
    )
    .key("rows")
    .virtual_rows_version(s.revision)
}

#[cfg(test)]
pub fn message(s: &State, i: usize) -> El {
    message_with_groups(s, i, &Groups::project(s))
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

// Matches Solid's message-item.tsx Date.toLocaleString(locale, { year: "numeric", month: "2-digit",
// day: "2-digit", hour: "2-digit", minute: "2-digit" }).
pub(super) fn format_message_timestamp(millis: f64, locale: &str) -> Option<String> {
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

fn message_with_groups(s: &State, i: usize, groups: &Groups) -> El {
    let m = &s.messages[i];
    if let Some(context) = context::view(s, m) {
        return context;
    }
    if matches!(m.parts.as_slice(), [Part::SubagentReport(_)]) {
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
    let header = transcript::message_header(
        is_user,
        t(if is_user {
            "messageItem.speaker.you"
        } else {
            "messageItem.speaker.assistant"
        }),
        timestamp.as_deref(),
        super::message_actions::actions(s, m),
    );
    let mut view = transcript::message_card(m.id.clone(), is_user, header);
    let mut ordinal = 0;
    let text_claimed = std::cell::Cell::new(false);
    if (m.role == "user" || m.parts.is_empty()) && !m.body.is_empty() {
        let key = format!("body-{}", m.id);
        view = view.child(super::reading::passage(
            s,
            document::prose_claimed(
                s,
                &m.id,
                key.clone(),
                &m.body,
                false,
                None,
                Some(&text_claimed),
            ),
            &m.id,
            key,
            None,
            marker(None),
        ));
    }
    let gap_key = format!("parts-gap-{}", m.id);
    let (initial, _) = part_window(m.parts.len(), 0);
    let (head, tail) = part_window(m.parts.len(), s.transcript_display.steps(&gap_key));
    let usage_after = super::usage::last_text(m).filter(|&index| index < head || index >= tail);
    let mut reveal_start = (head > initial).then(|| head.saturating_sub(PART_LIMIT));
    let mut group_end = 0;
    let mut hidden_continuation = false;
    let mut shows_content = m.role == "user" || m.parts.is_empty();
    for (index, part) in m.parts.iter().enumerate() {
        if index == head && head < tail {
            shows_content = true;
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
            view = view.child(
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
                    ),
            );
        }
        let visible = index < head || index >= tail;
        if index < group_end {
            ordinal += usize::from(matches!(part, Part::Text(_)));
            continue;
        }
        let body = match part {
            Part::Text(body) => {
                let key = format!("fragment-{}:{ordinal}", m.id);
                ordinal += 1;
                if visible && !body.text.trim().is_empty() {
                    Some(super::reading::passage(
                        s,
                        document::prose_claimed(
                            s,
                            &m.id,
                            key.clone(),
                            &body.text,
                            !m.completed && body.provenance != TextProvenance::Closed,
                            body.part_index,
                            Some(&text_claimed),
                        ),
                        &m.id,
                        key,
                        None,
                        marker(Some(index)),
                    ))
                } else {
                    None
                }
            }
            Part::Tool(tool)
                if visible
                    && (tools::visible(s, &m.id, tool) || groups.awaiting(&m.id, &tool.id)) =>
            {
                match groups.get(i, index) {
                    Some(chunk) => {
                        group_end = chunk.end;
                        let body = chunk.view(
                            s,
                            &m.id,
                            m.completed,
                            &m.parts[index..group_end],
                            index,
                            &mut marker,
                        );
                        hidden_continuation |= body.is_none();
                        body
                    }
                    None => Some(super::reading::passage(
                        s,
                        tools::view(s, &m.id, tool),
                        &m.id,
                        tools::tool_key(&m.id, &tool.id),
                        Some(crate::settings::TranscriptRow::tool(&tool.name)),
                        marker(Some(index)),
                    )),
                }
            }
            Part::Tool(_) => None,
            Part::Reasoning(fragment) if visible && fragment.visible() => {
                match groups.get(i, index) {
                    Some(chunk) => {
                        group_end = chunk.end;
                        let body = chunk.view(
                            s,
                            &m.id,
                            m.completed,
                            &m.parts[index..group_end],
                            index,
                            &mut marker,
                        );
                        hidden_continuation |= body.is_none();
                        body
                    }
                    None => None,
                }
            }
            Part::Reasoning(_) => None,
            Part::SubagentReport(_) => None,
            Part::Skill(skill) if visible => Some(super::attachments::skill_chip(skill)),
            Part::File(file) if visible => Some(super::attachments::file_chip(s, file)),
            Part::Skill(_) | Part::File(_) => None,
        };
        if let Some(body) = body {
            shows_content = true;
            if reveal_start.is_some_and(|first| index >= first) {
                view = view.child(
                    col()
                        .key(format!("{gap_key}-start"))
                        .focusable(true)
                        .tab_index(-1)
                        .full_width()
                        .child(body),
                );
                reveal_start = None;
            } else {
                view = view.child(body);
            }
            if usage_after == Some(index) {
                view = view.children(super::usage::message(s, i, index));
            }
        }
    }
    if hidden_continuation && !shows_content {
        col().key(m.id.clone())
    } else {
        view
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
