use crate::transport::{
    HistoryEdge,
    HistoryEdge::{After, Before},
};
use crate::{
    Phase, State, screen,
    strings::{locale, t},
};
use rune::El;
use rune_theme_codenomad::{
    layout,
    timeline::{self, icons},
    transcript,
};

#[derive(Default, Clone, Copy)]
pub(super) struct Scroll {
    pub transcript: u64,
    pub rail: u64,
    pub programmatic_rail: Option<f32>,
    pub rail_glide: Option<f32>,
    pub rail_glide_last: f32,
    pub rail_glide_stalled_at: Option<f64>,
    pub rail_glide_interrupted: bool,
    pub halt_rail_glide: bool,
    pub rail_wheel: timeline::RailWheelOverride,
    pub last_hand_rail: bool,
    pub wheel_last_rail: Option<bool>,
    pub wheel_pending_commit: Option<f64>,
    #[cfg(test)]
    pub last_rail_wheel_taken: bool,
    pub at: timeline::ScrollPosition,
    pub(super) viewport: timeline::ScrollPosition,
    in_edge_return: bool,
    edge: Option<HistoryEdge>,
    direction: Option<HistoryEdge>,
}

pub(crate) fn poll_edge(s: &mut State, tx: &mut rune::Tx) -> bool {
    let scroll = s.transcript_display.timeline.scroll.clone();
    let mut position = scroll.get();
    let edge = position.edge.take();
    let direction = position.direction.take();
    scroll.set(position);
    let msg_count = s.messages.len();
    let prev_seen = s.transcript_display.timeline.scroll_seen_messages;
    s.transcript_display.timeline.scroll_seen_messages = msg_count;
    let next_edges = if msg_count == 0 {
        (false, false, false)
    } else if prev_seen == 0 && position.viewport.max[1] <= 0.5 {
        // Wait one layout pass after messages first populate so viewport/max reflect them.
        tx.wake_after(std::time::Duration::ZERO);
        (false, false, false)
    } else {
        scroll_edge_flags(position.viewport)
    };
    let edges_changed = s.transcript_display.timeline.scroll_edges != next_edges;
    if edges_changed {
        s.transcript_display.timeline.scroll_edges = next_edges;
    }
    let was_paging = s.paging;
    if let Some(direction) = direction {
        turn_page_gesture(s, direction);
    }
    if !s.history_error
        && let Some(edge) = edge
        && super::request_page(s, edge)
    {
        announce_paging(tx);
    }
    edges_changed || s.paging != was_paging
}

pub(crate) fn announce_paging(tx: &mut rune::Tx) {
    layout::announce_polite(tx, crate::strings::t("history.navigation.loading"));
}

fn turn_page_gesture(s: &mut State, direction: HistoryEdge) {
    if direction == After
        && let Some(reader) = &mut s.reader
    {
        reader.cancel_oldest_resume(s.transcript_display.reading(), s.history_detached);
    }
    if s.transcript_display
        .timeline
        .paging
        .as_ref()
        .is_some_and(|(_, pending)| {
            matches!(pending, Before | HistoryEdge::Oldest) != (direction == Before)
        })
    {
        super::cancel_page(s);
    }
}
fn boundary(pos: timeline::ScrollPosition, direction: f32) -> Option<HistoryEdge> {
    if pos.viewport[1] <= 0.0 {
        return None;
    }
    if direction < 0.0 && pos.offset[1] <= 0.5 {
        Some(Before)
    } else if direction > 0.0 && pos.offset[1] >= pos.max[1] - 0.5 {
        Some(After)
    } else {
        None
    }
}

fn directed_delta(
    previous: timeline::ScrollPosition,
    now: timeline::ScrollPosition,
) -> Option<f32> {
    let delta = now.offset[1] - previous.offset[1];
    (delta != 0.0).then_some(delta)
}

#[cfg(test)]
#[test]
fn shell_tools_use_terminal_icon_in_timeline() {
    for name in [
        "bash",
        "shell",
        "terminal",
        "command",
        "opencode_bash",
        "SHELL",
    ] {
        assert_eq!(
            timeline::tool_icon(Some(name)).name,
            icons::TERMINAL.name,
            "expected terminal icon for tool {name}"
        );
    }
    for name in ["question", "opencode_question", "QUESTION"] {
        assert_eq!(
            timeline::tool_icon(Some(name)).name,
            icons::HELP_CIRCLE.name,
            "expected help-circle icon for tool {name}"
        );
    }
    assert_eq!(
        timeline::tool_icon(Some("read")).name,
        rune_theme_codenomad::icons::BOOK_OPEN.name
    );
    assert_eq!(timeline::tool_icon(None).name, icons::LAYOUT_GRID.name);
}

#[cfg(test)]
#[test]
fn only_outward_motion_on_a_measured_edge_requests_a_page() {
    let mut pos = timeline::ScrollPosition::default();
    assert_eq!(boundary(pos, -1.0), None);
    pos.viewport[1] = 480.0;
    pos.max[1] = 1200.0;
    assert_eq!(boundary(pos, 0.0), None);
    assert_eq!(boundary(pos, 1.0), None);
    assert_eq!(boundary(pos, -1.0), Some(Before));
    pos.offset[1] = 1200.0;
    assert_eq!(boundary(pos, -1.0), None);
    assert_eq!(boundary(pos, 1.0), Some(After));
}

pub(crate) fn observe_history_wheel(
    s: &mut State,
    scope: &std::rc::Rc<()>,
    event: &rune::WheelEvent,
    tx: &mut rune::Tx,
    allow_edge_page: bool,
) {
    if !s.current_scope(scope) {
        return;
    }
    let wheel_scroll = s.transcript_display.timeline.scroll.clone();
    let mut state = wheel_scroll.get();
    let (dx, dy) = crate::scroll_hover::effective_wheel_delta(event);
    state.last_hand_rail = false;
    if dy != 0.0 {
        state.wheel_last_rail = Some(false);
        state.wheel_pending_commit = Some(tx.clock());
    }
    wheel_scroll.set(state);
    super::navigation::hand_scrolled(s, false);
    if dy != 0.0 && dy.abs() > dx.abs() {
        let direction = if dy > 0.0 { Before } else { After };
        turn_page_gesture(s, direction);
        if allow_edge_page
            && !s.history_error
            && !event.momentum
            && let Some(edge) = boundary(wheel_scroll.get().viewport, -dy)
            && super::request_page(s, edge)
        {
            announce_paging(tx);
        }
    }
}

const SCROLL_EDGE_EPSILON: f32 = 2.0;

fn scroll_edge_flags(pos: timeline::ScrollPosition) -> (bool, bool, bool) {
    let measured = pos.viewport[1] > 0.0;
    let overflows = pos.max[1] > 0.5;
    (
        measured,
        overflows && pos.offset[1] > SCROLL_EDGE_EPSILON,
        overflows && pos.offset[1] < pos.max[1] - SCROLL_EDGE_EPSILON,
    )
}

pub(crate) fn scroll_button_visibility(s: &State) -> (bool, bool) {
    let has_items = !s.messages.is_empty();
    let (measured, not_at_top, not_at_bottom) = if s.transcript_display.timeline.scroll_edges.0 {
        s.transcript_display.timeline.scroll_edges
    } else {
        scroll_edge_flags(s.transcript_display.timeline.scroll.get().viewport)
    };
    let show_oldest = s.can_older
        || (has_items
            && ((measured && not_at_top)
                || s.reader
                    .as_ref()
                    .is_some_and(|reader| reader.resuming_latest())));
    let show_latest = s.history_detached || (has_items && measured && not_at_bottom);
    (show_oldest, show_latest)
}

pub(crate) fn observe_history_scroll(s: &State) -> impl Fn(timeline::ScrollPosition) + 'static {
    let scroll = s.transcript_display.timeline.scroll.clone();
    let wake = s.wake.clone();
    move |at| {
        let mut gesture = scroll.get();
        let previous = gesture.viewport;
        let edges_changed = scroll_edge_flags(previous) != scroll_edge_flags(at);
        gesture.wheel_pending_commit = None;
        gesture.viewport = at;
        // A virtual_rows commit during EdgeReturn clamps offset to 0.0 in Rune without
        // clearing rebound velocity, leaking Programmatic/Momentum until the next Direct input.
        match at.source {
            timeline::ScrollSource::EdgeReturn => gesture.in_edge_return = true,
            timeline::ScrollSource::Momentum | timeline::ScrollSource::Programmatic
                if gesture.in_edge_return => {}
            _ => gesture.in_edge_return = false,
        }
        if !gesture.in_edge_return && timeline::user_scrolled(at) {
            gesture.last_hand_rail = false;
            gesture.transcript = gesture.transcript.wrapping_add(1);
            if let Some(delta) = directed_delta(previous, at) {
                gesture.direction = Some(if delta < 0.0 { Before } else { After });
                if at.source != timeline::ScrollSource::Momentum {
                    gesture.edge = boundary(at, delta);
                }
            }
            scroll.set(gesture);
            wake();
        } else {
            scroll.set(gesture);
            if edges_changed {
                wake();
            }
        }
    }
}

fn rail_scroll(s: &State, el: El) -> El {
    let scroll = s.transcript_display.timeline.scroll.clone();
    let wheel_scroll = scroll.clone();
    let rail_bounds = s.transcript_display.timeline.rail_bounds.0.clone();
    let wake = s.wake.clone();
    let scope = s.input_scope.clone();
    let viewport = el.on_scroll_offset(move |at| {
        let mut gesture = scroll.get();
        let moved = gesture.at != at;
        let programmatic = gesture.programmatic_rail.take().is_some_and(|target| {
            (at.offset[1] - target.clamp(0.0, at.max[1].max(0.0))).abs() <= 0.5
        });
        gesture.rail_wheel.clear_frame();
        gesture.wheel_pending_commit = None;
        gesture.at = at;
        if let Some(aim) = gesture.rail_glide {
            let clamped = aim.clamp(0.0, at.max[1].max(0.0));
            if (at.offset[1] - clamped).abs() <= 0.5 {
                gesture.rail_glide = None;
                gesture.rail_glide_stalled_at = None;
                gesture.rail_glide_interrupted = false;
            } else if (at.offset[1] - gesture.rail_glide_last).abs() > 0.01 {
                gesture.rail_glide_last = at.offset[1];
                gesture.rail_glide_stalled_at = None;
            }
        }
        let user_moved = timeline::rail_scrolled(at) && !programmatic;
        if user_moved {
            if gesture.rail_glide.take().is_some() {
                gesture.rail_glide_stalled_at = None;
                gesture.rail_glide_interrupted = true;
            }
            gesture.last_hand_rail = true;
            gesture.rail = gesture.rail.wrapping_add(1);
            wake();
        } else if gesture.rail_glide_interrupted && !programmatic {
            gesture.rail_glide_interrupted = false;
            gesture.halt_rail_glide = true;
            wake();
        }
        scroll.set(gesture);
        if moved {
            wake();
        }
    });
    // The thumb and the viewport share the same wheel and hover owner.
    timeline::rail_scrollbar(viewport)
        .drawn_rect_into(&rail_bounds)
        .on_wheel(move |s: &mut State, event, tx| {
            if s.current_scope(&scope) {
                let mut state = wheel_scroll.get();
                let rail_rect = rail_bounds.get();
                let has_rail_rect = rail_rect[2] > 0.0 && rail_rect[3] > 0.0;
                let (wx, wy) = (rail_rect[0] + event.x, rail_rect[1] + event.y);
                let covered = has_rail_rect
                    && (super::preview::covers_point(s, wx, wy)
                        || super::search::covers_point(s, wx, wy));
                let inside = !covered
                    && timeline::RailWheelOverride::contains_point(state.at, event.x, event.y);
                if !inside {
                    state.rail_wheel.clear_frame();
                    #[cfg(test)]
                    {
                        state.last_rail_wheel_taken = false;
                    }
                    wheel_scroll.set(state);
                    tx.release_wheel_owner();
                    return false;
                }
                if state.at.viewport[1] > 0.0 && state.at.max[1] <= 0.5 {
                    let (dx, dy) = crate::scroll_hover::effective_wheel_delta(&event);
                    if !event.touch && dy != 0.0 && dy.abs() > dx.abs() {
                        state.rail_wheel.clear_frame();
                        #[cfg(test)]
                        {
                            state.last_rail_wheel_taken = false;
                        }
                        wheel_scroll.set(state);
                        let handled = super::handle_forwarded_history_wheel(s, &event, tx);
                        observe_history_wheel(s, &scope, &event, tx, !handled);
                        if handled {
                            return true;
                        }
                        tx.forward_wheel_to("history");
                    }
                    return false;
                }
                if event.dy != 0.0 {
                    super::navigation::hand_scrolled(s, true);
                    state.last_hand_rail = true;
                    state.wheel_last_rail = Some(true);
                    state.wheel_pending_commit = Some(tx.clock());
                    state.rail_glide = None;
                    state.rail_glide_stalled_at = None;
                    state.rail_glide_interrupted = false;
                    state.halt_rail_glide = false;
                }
                let claim = s.paging || s.transcript_display.timeline.jump.has_flight();
                let taken = if claim {
                    state.rail_wheel.apply_claiming(
                        &mut state.programmatic_rail,
                        state.at,
                        event,
                        tx,
                    )
                } else {
                    state
                        .rail_wheel
                        .apply(&mut state.programmatic_rail, state.at, event, tx)
                };
                #[cfg(test)]
                {
                    state.last_rail_wheel_taken = taken;
                }
                if taken {
                    state.wheel_pending_commit = Some(tx.clock());
                }
                wheel_scroll.set(state);
                if taken {
                    return true;
                }
            }
            false
        })
        .on_hover_change(|s: &mut State, hovered, tx| {
            if hovered {
                s.tool_diff_preferences.hovered_other_scrollers |=
                    crate::scroll_hover::HOVER_TIMELINE;
            } else {
                s.tool_diff_preferences.hovered_other_scrollers &=
                    !crate::scroll_hover::HOVER_TIMELINE;
            }
            tx.live_only();
        })
}

/// Why the open conversation's history can never be read; a retry cannot change it.
pub(crate) fn history_unreadable(s: &State) -> Option<codenomad_client::history::Unreadable> {
    s.transcript_display
        .messages
        .backend()?
        .history_unreadable()
}

pub(crate) fn notice_key(s: &State) -> Option<&'static str> {
    if !super::conversation_shown(s) {
        return None;
    }
    let t = &s.transcript_display.timeline;
    if history_unreadable(s).is_some() {
        Some("history-unreadable")
    } else if t.jump.filtered && !super::search::is_open(s) {
        Some("timeline-destination-filtered")
    } else if t.jump.retry.is_some() {
        Some("timeline-jump-retry")
    } else if super::demanded(s) && (t.outline_error || t.projection_error) && t.scan.is_none() {
        Some("timeline-outline-retry")
    } else {
        None
    }
}

pub(crate) fn first_disabled(s: &State) -> bool {
    s.transcript_display
        .timeline
        .paging
        .as_ref()
        .is_some_and(|(_, edge)| *edge == HistoryEdge::Oldest)
        || (s.can_older
            && (s.phase.reconnecting()
                || s.phase == Phase::Failed
                || s.stream_offline
                || s.reader
                    .as_ref()
                    .is_some_and(|reader| reader.reconnect_sync_pending())))
}

pub(crate) fn transcript_area(
    s: &State,
    history: El,
    layout: rune_theme_codenomad::interruption::SessionLayout,
) -> El {
    let locale = locale();
    let scroll_controls = if super::uses_scroll_corner(s) {
        None
    } else {
        let (show_oldest, show_latest) = scroll_button_visibility(s);
        let oldest = show_oldest.then(|| {
            transcript::scroll_button(
                "oldest",
                crate::strings::t("messageSection.scroll.toFirstAriaLabel"),
                true,
                first_disabled(s),
                screen::action_tx(&s.input_scope, |s, tx| {
                    super::oldest(s, tx);
                }),
            )
        });
        let latest = show_latest.then(|| {
            transcript::scroll_button(
                "latest",
                crate::strings::t("rune.latest"),
                false,
                false,
                screen::action_tx(&s.input_scope, crate::latest),
            )
        });
        transcript::scroll_controls(locale, oldest, latest)
    };
    let area = timeline::conversation(layout).child(timeline::transcript_lane_with_controls(
        history,
        scroll_controls,
    ));
    let notice = match notice_key(s) {
        Some(key @ "history-unreadable") => history_unreadable(s)
            .map(|cause| timeline::filtered_notice(key, crate::strings::t(cause.message_key()))),
        Some("timeline-destination-filtered") => Some(timeline::filtered_notice(
            "timeline-destination-filtered",
            crate::strings::t("history.destinationFiltered"),
        )),
        Some(key) => {
            let (label, action) = if key == "timeline-jump-retry" {
                (
                    "history.sessionUnavailable",
                    super::navigation::retry as fn(&mut State, &mut rune::Tx),
                )
            } else {
                (
                    "history.navigation.outlineUnavailable",
                    retry_outline as fn(&mut State, &mut rune::Tx),
                )
            };
            Some(timeline::status_notice(
                key,
                crate::strings::t(label),
                crate::strings::t("messageSection.search.retry"),
                screen::action_tx(&s.input_scope, action),
            ))
        }
        None => None,
    };
    timeline::panel(layout, notice, area)
}

pub(crate) fn wrap_session_with_rail(s: &State, cx: &rune::Cx<State>, session: El) -> El {
    let t = &s.transcript_display.timeline;
    let scope = s.input_scope.clone();
    let locale = locale();
    let measured_fits = cx.layout_with("conversation-history", |rect| timeline::fits(rect[2]));
    let threshold_probe = measured_fits
        .filter(|&fits| fits != timeline::fits(t.width))
        .and_then(|fits| {
            let width = layout::layout_rect(cx, "conversation-history")?[2];
            let scope = s.input_scope.clone();
            let key = format!(
                "timeline-width-{}-{}",
                if fits { "fits" } else { "narrow" },
                t.width_probe.0,
            );
            Some(
                layout::layout_probe(key).on_layout_tx(move |s: &mut State, _, tx| {
                    if !s.current_scope(&scope) {
                        super::bump_width_probe(s);
                    } else if !super::apply_width(s, width, tx) {
                        tx.live_only();
                    }
                }),
            )
        });
    let rail_scope = s.input_scope.clone();
    let rail_version = t.rail_version() ^ super::search::marker_version(s);
    let rail_col = (super::demanded(s) && t.has_rail())
        .then(|| {
            timeline::view(
                t.width,
                locale,
                t.rail_len(),
                rail_version,
                |s: &State, i| {
                    let t = &s.transcript_display.timeline;
                    t.markers[t.source_index(i)].id.as_str().into()
                },
                move |s: &State, i| {
                    crate::strings::with_locale(locale, || {
                        glyph(s, s.transcript_display.timeline.source_index(i))
                    })
                },
                move |s, id, tx| {
                    if s.current_scope(&rail_scope) {
                        super::dismiss_preview(s);
                        super::navigation::select(s, id, tx);
                    }
                },
                move |s, i, button| {
                    let t = &s.transcript_display.timeline;
                    let index = t.source_index(i);
                    let button = if t.temporary(index)
                        && t.jump.active.as_ref() != Some(&t.markers[index].id)
                        && super::search::marker_match(s, &t.markers[index])
                            == timeline::SearchMark::None
                    {
                        timeline::temporary_marker(button)
                    } else {
                        button
                    };
                    crate::strings::with_locale(locale, || super::preview::marker(s, index, button))
                },
            )
        })
        .flatten()
        .map(|rail| {
            let scroll_corner = (!s.no_session_composer_active() && super::uses_scroll_corner(s))
                .then(|| {
                    let (show_first, show_latest) = scroll_button_visibility(s);
                    timeline::scroll_corner(
                        crate::strings::t("messageSection.scroll.toFirstAriaLabel"),
                        !show_first,
                        first_disabled(s),
                        screen::action_tx(&s.input_scope, |s, tx| {
                            super::oldest(s, tx);
                        }),
                        crate::strings::t("messageSection.scroll.toLatestAriaLabel"),
                        !show_latest,
                        screen::action_tx(&s.input_scope, crate::latest),
                    )
                });
            timeline::rail_column(rail_scroll(s, rail), scroll_corner)
        });
    timeline::session_with_rail(session, rail_col)
        .key("conversation-history")
        .on_layout_tx(move |s: &mut State, [_, _, width, _], tx| {
            if !s.current_scope(&scope) {
                super::bump_width_probe(s);
            } else if !super::apply_width(s, width, tx) {
                tx.live_only();
            }
        })
        .children(threshold_probe)
}

fn retry_outline(s: &mut State, _: &mut rune::Tx) {
    let owner = super::owner(s);
    owner.outline_error = false;
    owner.refresh = true;
    (s.wake)();
}

fn glyph(s: &State, index: usize) -> timeline::Marker<'_> {
    use super::MarkerKind::*;
    let owner = &s.transcript_display.timeline;
    let m = &owner.markers[index];
    let (label, glyph, tone) = match m.kind {
        User => (
            "messageTimeline.tooltip.userFallback",
            &icons::USER,
            timeline::MarkerTone::User,
        ),
        Assistant => (
            "messageTimeline.tooltip.assistantFallback",
            &icons::BOT,
            timeline::MarkerTone::Assistant,
        ),
        Reasoning => (
            "messageBlock.reasoning.thinkingLabel",
            &icons::BRAIN,
            timeline::MarkerTone::Secondary,
        ),
        Tool => (
            "messageTimeline.tool.fallbackLabel",
            timeline::tool_icon(m.tool.as_deref()),
            if m.pending {
                timeline::MarkerTone::Permission
            } else {
                timeline::MarkerTone::Tool
            },
        ),
        Compaction => (
            "messageTimeline.segment.compaction.label",
            &icons::FOLD_VERTICAL,
            timeline::MarkerTone::Compaction,
        ),
        System => (
            "messageBlock.system.label",
            &icons::INFO,
            timeline::MarkerTone::Secondary,
        ),
    };
    timeline::Marker {
        label: super::preview::resident(s, m)
            .map(|(block, _)| excerpt(block.text))
            .filter(|text| !text.is_empty())
            .map(std::borrow::Cow::Owned)
            .unwrap_or_else(|| m.tool.as_deref().unwrap_or_else(|| t(label)).into()),
        current: t("messageTimeline.current"),
        glyph,
        tone,
        active: owner.jump.active.as_deref() == Some(m.id.as_str()),
        search: super::search::marker_match(s, m),
    }
}

pub(super) fn excerpt(source: &str) -> String {
    const LIMIT: usize = 220; // message-timeline-projection.ts:7,76
    let source = source.trim_start();
    let mut end = 0;
    let mut units = 0;
    for (offset, ch) in source.char_indices() {
        if units + ch.len_utf16() > LIMIT {
            if units == LIMIT {
                end -= source[..end].chars().next_back().unwrap().len_utf8();
            }
            return format!("{}…", source[..end].trim_end());
        }
        units += ch.len_utf16();
        end = offset + ch.len_utf8();
    }
    source[..end].trim_end().into()
}
