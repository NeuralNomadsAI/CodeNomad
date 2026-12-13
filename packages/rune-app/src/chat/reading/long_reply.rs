use crate::{
    State,
    content::{Part, TextProvenance},
};
use rune::{El, Tx};
use std::{cell::Cell, rc::Rc};

pub(super) struct Measurement {
    message: String,
    target: String,
    top: f32,
    height: f32,
    viewport: [f32; 4],
    window_size: [f32; 2],
    manual_seq: u64,
}

pub(in crate::chat) fn streaming_text(part: &Part) -> bool {
    matches!(part, Part::Text(body) if body.provenance != TextProvenance::Closed && !body.text.trim().is_empty())
}

fn streaming_reply(s: &State) -> Option<&str> {
    if s.phase != crate::Phase::Streaming || s.stream_offline || s.history_detached {
        return None;
    }
    let m = s
        .messages
        .iter()
        .rev()
        .take_while(|m| m.role != "user")
        .find(|m| {
            m.role == "assistant"
                && !m.completed
                && ((m.parts.is_empty() && !m.body.trim().is_empty())
                    || m.parts.iter().any(streaming_text))
        })?;
    Some(&m.id)
}

pub(in crate::chat) fn release(s: &mut State) {
    if let Some(id) = streaming_reply(s).map(str::to_owned) {
        s.transcript_display.reading_mut().released_reply = Some(id);
    }
}

pub(in crate::chat) fn observe(
    s: &State,
    card: El,
    message: &str,
    segment: usize,
    streaming: bool,
) -> El {
    let key = format!("reply-segment-{segment}");
    let card = card.key(key.clone());
    if !streaming || crate::launcher::pending_selection(s).is_some() {
        return card;
    }
    let message = message.to_owned();
    let target = format!("{message}/{key}");
    let scope = s.input_scope.clone();
    card.on_layout_tx(move |s: &mut State, [_, y, _, h], tx| {
        tx.live_only();
        if !s.current_scope(&scope) || streaming_reply(s) != Some(message.as_str()) {
            return;
        }
        let reading = s.transcript_display.reading_mut();
        if reading.released_reply.as_deref() == Some(&message) {
            return;
        }
        reading.measured_reply = Some(Measurement {
            message: message.clone(),
            target: target.clone(),
            top: y,
            height: h,
            viewport: s.tool_diff_preferences.history_bounds.get(),
            window_size: s.window_size,
            manual_seq: reading.manual_scroll_seq(),
        });
        tx.request_poll();
    })
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let reading = s.transcript_display.reading();
    if reading.reply_hold_armed || !eligible(s) {
        return false;
    }
    if tx.input_waiting()
        || reading.reply_input_clock == Some(tx.clock())
        || reading.paging_key_clock == Some(tx.clock())
    {
        tx.wake_after(std::time::Duration::ZERO);
        return false;
    }
    let scroll = reading.scroll_state.get();
    if scroll.last_direct_seq == scroll.seq {
        release(s);
        return false;
    }
    let reading = s.transcript_display.reading_mut();
    reading.reply_hold_probe = reading.reply_hold_probe.wrapping_add(1);
    reading.reply_hold_armed = true;
    true
}

fn eligible(s: &State) -> bool {
    let reading = s.transcript_display.reading();
    let Some(measured) = &reading.measured_reply else {
        return false;
    };
    let scroll = reading.scroll_state.get();
    let bounds = s.tool_diff_preferences.history_bounds.get();
    let [_, top, _, viewport_h] = bounds;
    measured.viewport == bounds
        && measured.window_size == s.window_size
        && !s.tool_diff_preferences.has_pending_resize()
        && viewport_h > 0.0
        && measured.height > 0.0
        && (measured.top < top - 0.5 || measured.height > viewport_h)
        && measured.manual_seq == scroll.manual_seq
        && scroll.max > 0.5
        && !scroll.pending_scroll_commit
        && scroll.at_bottom()
        && reading.following
        && reading.released_reply.as_deref() != Some(&measured.message)
        && !s
            .reader
            .as_ref()
            .is_some_and(|reader| reader.defers_scroll() || reader.has_gap())
        && streaming_reply(s) == Some(measured.message.as_str())
        && crate::settings::hold_long_assistant_replies(s)
}

pub(crate) fn probe(s: &State) -> Option<El> {
    let reading = s.transcript_display.reading();
    if !reading.reply_hold_armed {
        return None;
    }
    let id = reading.reply_hold_probe;
    let scope = reading.scope();
    let measured = reading.measured_reply.as_ref()?;
    let target = measured.target.clone();
    let previous_height = measured.height;
    Some(
        rune_theme_codenomad::layout::layout_probe(format!("long-reply-hold-{id}")).on_mount(
            move |s: &mut State, tx| {
                tx.live_only();
                let reading = s.transcript_display.reading();
                if !reading.same_scope(&scope) || reading.reply_hold_probe != id {
                    return;
                }
                // Mount runs after this frame's layout. Read scrolled positions
                // now, including input Rune consumed without an app callback.
                let viewport = Rc::new(Cell::new(None));
                let rows = Rc::new(Cell::new(None));
                let viewport_rect = viewport.clone();
                let rows_rect = rows.clone();
                tx.read_layout("history", move |_: &mut State, rect, _| {
                    viewport_rect.set(rect)
                });
                tx.read_layout("rows", move |_: &mut State, rect, _| rows_rect.set(rect));
                tx.read_layout(target.clone(), move |s: &mut State, card, tx| {
                    let reading = s.transcript_display.reading_mut();
                    reading.reply_hold_armed = false;
                    let [
                        Some([_, top, _, viewport_h]),
                        Some([_, rows_y, _, rows_h]),
                        Some([_, y, _, h]),
                    ] = [viewport.get(), rows.get(), card]
                    else {
                        return;
                    };
                    let room_below_rows = (top + viewport_h) - (rows_y + rows_h);
                    // Layout already includes this frame's delta; bottom-follow still
                    // has last frame's offset. Only excess distance indicates a scroll.
                    let growth = (h - previous_height).max(0.0);
                    let reply_top_at_bottom = y + room_below_rows;
                    if reading.reply_input_clock == Some(tx.clock())
                        || reading.paging_key_clock == Some(tx.clock())
                        || room_below_rows < -growth - 0.5
                        || !(h > 0.0
                            && viewport_h > 0.0
                            && (reply_top_at_bottom < top - 0.5 || h > viewport_h))
                        || !eligible(s)
                    {
                        return;
                    }
                    let reading = s.transcript_display.reading_mut();
                    if let Some(measured) = reading.measured_reply.take() {
                        reading.released_reply = Some(measured.message);
                        reading.following = false;
                        reading.note_programmatic_scroll();
                        tx.scroll_key_to(measured.target, 0.0);
                    }
                });
            },
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Message, Phase,
        content::{Text, TextEvent},
        history::Row,
    };
    use codenomad_client::{bounded, transport::Event};
    use rune::{Env, Runtime};
    use serde_json::json;

    fn reply(lines: usize) -> Row {
        let body = "A paragraph of the streaming answer.\n\n".repeat(lines);
        Message {
            id: "answer".into(),
            role: "assistant".into(),
            parts: vec![Part::Text(Text::new(
                Some(0),
                body.clone(),
                TextProvenance::Live,
            ))],
            body,
            completed: false,
            usage: None,
        }
        .into()
    }

    fn settle(rt: &mut Runtime<State>) {
        for _ in 0..100 {
            rt.update_if(poll);
            rt.update_if(crate::timeline::poll_edge);
            rt.frame(0.03);
        }
    }

    fn runtime(enabled: bool, lines: usize) -> Runtime<State> {
        let mut s = crate::init();
        crate::settings::fixture_transcript(&mut s, json!({"holdLongAssistantReplies": enabled}));
        s.phase = Phase::Streaming;
        s.messages = (0..15)
            .map(|i| {
                crate::history::decode_message(
                    &json!({"id": format!("prompt-{i}"), "type": "user", "text": "Question"}),
                )
                .unwrap()
                .into()
            })
            .chain([reply(lines)])
            .collect();
        let mut rt = Runtime::new(
            s,
            |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
            (1000.0, 900.0),
            Env::new(false, 1.0),
        );
        settle(&mut rt);
        rt
    }

    fn append(rt: &mut Runtime<State>, lines: usize) {
        rt.update(|s, _| {
            let current = s.messages.last().unwrap().body.matches("\n\n").count();
            let (events, incoming) = bounded(1);
            s.incoming = Some(incoming);
            events
                .try_send(Event::Text(
                    "answer".into(),
                    TextEvent::Delta {
                        ordinal: Some(0),
                        text: "A paragraph of the streaming answer.\n\n".repeat(lines - current),
                    },
                ))
                .unwrap();
            assert!(crate::chat::events::poll_chat(s, 1));
            s.incoming = None;
        });
    }

    fn grow(rt: &mut Runtime<State>, lines: usize) {
        append(rt, lines);
        settle(rt);
    }

    #[test]
    fn a_delta_every_frame_holds_the_reply_start_before_the_stream_pauses() {
        let mut rt = runtime(true, 1);
        for lines in 2..70 {
            append(&mut rt, lines);
            rt.update_if(poll);
            rt.frame(0.018);
        }
        assert!(at_reply_start(&rt));
    }

    fn at_reply_start(rt: &Runtime<State>) -> bool {
        let Some(card) = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("reply-segment-0"))
        else {
            return false;
        };
        (card.rect[1] - rt.state.tool_diff_preferences.history_bounds.get()[1]).abs() <= 2.0
    }

    #[test]
    fn long_stream_holds_at_reply_start_and_latest_resumes_following() {
        for enabled in [false, true] {
            let mut rt = runtime(enabled, 1);
            assert_eq!(rt.scroll_at_bottom("history"), Some(true));
            grow(&mut rt, 38);
            let reading = rt.state.transcript_display.reading();
            assert_eq!(
                rt.scroll_at_bottom("history"),
                Some(!enabled),
                "enabled={enabled}, scroll={:?}, measured={:?}, released={:?}",
                reading.scroll_state.get(),
                reading
                    .measured_reply
                    .as_ref()
                    .map(|m| (m.top, m.height, m.manual_seq)),
                reading.released_reply
            );
            assert_eq!(at_reply_start(&rt), enabled);
            if !enabled {
                continue;
            }
            grow(&mut rt, 42);
            assert!(at_reply_start(&rt));

            let [x, y, w, h] = rt.state.tool_diff_preferences.history_bounds.get();
            rt.wheel(x + w * 0.5, y + h * 0.5, -150.0);
            settle(&mut rt);
            assert!(
                !at_reply_start(&rt),
                "manual scrolling moves away from the held start"
            );
            grow(&mut rt, 45);
            assert!(!at_reply_start(&rt));

            let (x, y) = rt.find("latest").expect("return-to-bottom button");
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            settle(&mut rt);
            grow(&mut rt, 48);
            assert_eq!(rt.scroll_at_bottom("history"), Some(true));
        }
    }

    #[test]
    fn a_resize_can_trigger_the_hold_and_keeps_the_reply_start() {
        let mut rt = runtime(true, 12);
        assert_eq!(rt.scroll_at_bottom("history"), Some(true));
        rt.set_viewport((1000.0, 410.0), 1.0);
        settle(&mut rt);
        assert!(at_reply_start(&rt));
        rt.set_viewport((820.0, 360.0), 1.0);
        settle(&mut rt);
        assert!(at_reply_start(&rt));
    }

    #[test]
    fn enabling_hold_reevaluates_the_current_reply_without_a_delta() {
        let mut rt = runtime(false, 38);
        assert_eq!(rt.scroll_at_bottom("history"), Some(true));
        rt.update(|s, _| {
            crate::settings::fixture_transcript(s, json!({"holdLongAssistantReplies": true}))
        });
        settle(&mut rt);
        assert!(at_reply_start(&rt));
    }

    #[test]
    fn a_wheel_or_larger_viewport_wins_over_a_pending_hold() {
        for resize in [false, true] {
            let mut rt = runtime(false, 38);
            rt.update(|s, _| {
                crate::settings::fixture_transcript(s, json!({"holdLongAssistantReplies": true}));
            });
            rt.update_if(poll);
            assert!(rt.state.transcript_display.reading().reply_hold_armed);
            let (_, before, _) = rt.state.transcript_display.reading().scroll_snapshot();
            if resize {
                rt.set_viewport((1050.0, 2500.0), 1.0);
            } else {
                let [x, y, w, h] = rt.state.tool_diff_preferences.history_bounds.get();
                rt.wheel(x + w * 0.5, y + h * 0.5, 120.0);
            }
            settle(&mut rt);
            assert_eq!(rt.scroll_at_bottom("history"), Some(resize));
            if !resize {
                let (_, after, _) = rt.state.transcript_display.reading().scroll_snapshot();
                assert!((before - after - 120.0).abs() <= 2.0, "{before} → {after}");
            }
        }
    }
}
