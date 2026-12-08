//! Conversation header chrome (context meter, connection indicator) and bordered right-panel tabs.
use super::ServiceDot;
use crate::{Length, Space, TextRole, layout, tabs::scroll, tokens};
use rune::{El, Icon, Tx, el, icon, row, text};
use rune_kit::ScrollBar;
use std::rc::Rc;

pub const RIGHT_PANEL_TABS_SCROLL_KEY: &str = "right-panel-tabs-scroll";

/// Interactive scroll and drag-to-reorder wiring for right-panel tabs.
pub struct PanelTabsInteraction<'a, S> {
    pub state: &'a scroll::TabStripState,
    pub state_mut: fn(&mut S) -> &mut scroll::TabStripState,
    pub ids: &'a [&'a str],
    pub can_reorder: bool,
    pub on_move: Rc<dyn Fn(&mut S, &str, &str, bool, &mut Tx)>,
}

const DIAL_SIZE: f32 = 22.0;
const DIAL_DIAMETER: f32 = 18.0;
const DIAL_RADIUS: f32 = 9.0;
const METER_LABEL_SIZE: f32 = 10.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContextMeterDensity {
    Full,
    Compact,
    DialOnly,
}

static SECTOR_FULL: Icon = Icon {
    name: "context-sector-36",
    view: 22.0,
    body: r#"<circle cx="11" cy="11" r="9" fill="currentColor"/>"#,
};

static SECTORS: [Icon; 35] = [
    Icon {
        name: "context-sector-01",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 0 1 12.56 2.14 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-02",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 0 1 14.08 2.54 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-03",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 0 1 15.5 3.21 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-04",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 0 1 16.79 4.11 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-05",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 0 1 17.89 5.21 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-06",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 0 1 18.79 6.5 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-07",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 0 1 19.46 7.92 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-08",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 0 1 19.86 9.44 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-09",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 0 1 20 11 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-10",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 0 1 19.86 12.56 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-11",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 0 1 19.46 14.08 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-12",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 0 1 18.79 15.5 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-13",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 0 1 17.89 16.79 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-14",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 0 1 16.79 17.89 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-15",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 0 1 15.5 18.79 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-16",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 0 1 14.08 19.46 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-17",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 0 1 12.56 19.86 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-18",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 0 1 11 20 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-19",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 1 1 9.44 19.86 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-20",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 1 1 7.92 19.46 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-21",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 1 1 6.5 18.79 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-22",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 1 1 5.21 17.89 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-23",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 1 1 4.11 16.79 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-24",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 1 1 3.21 15.5 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-25",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 1 1 2.54 14.08 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-26",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 1 1 2.14 12.56 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-27",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 1 1 2 11 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-28",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 1 1 2.14 9.44 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-29",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 1 1 2.54 7.92 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-30",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 1 1 3.21 6.5 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-31",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 1 1 4.11 5.21 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-32",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 1 1 5.21 4.11 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-33",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 1 1 6.5 3.21 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-34",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 1 1 7.92 2.54 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-35",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 1 1 9.44 2.14 Z" fill="currentColor"/>"#,
    },
];

fn sector_icon(ratio: f32) -> Option<&'static Icon> {
    if ratio <= 0.001 {
        return None;
    }
    if ratio >= 0.999 {
        return Some(&SECTOR_FULL);
    }
    let step = ((ratio.clamp(0.0, 1.0) * 36.0).round() as usize).clamp(1, 35);
    Some(&SECTORS[step - 1])
}

pub fn panel_tabs<S: 'static>(
    title: &str,
    labels: &[&str],
    chosen: usize,
    activate: impl Fn(&mut S, usize, &mut Tx) + Clone + 'static,
) -> El {
    panel_tabs_in_direction(title, labels, chosen, false, activate)
}

pub fn panel_tabs_in_direction<S: 'static>(
    title: &str,
    labels: &[&str],
    chosen: usize,
    rtl: bool,
    activate: impl Fn(&mut S, usize, &mut Tx) + Clone + 'static,
) -> El {
    panel_tabs_interactive(title, labels, chosen, rtl, None, activate)
}

pub fn panel_tabs_interactive<S: 'static>(
    title: &str,
    labels: &[&str],
    chosen: usize,
    rtl: bool,
    interaction: Option<PanelTabsInteraction<'_, S>>,
    activate: impl Fn(&mut S, usize, &mut Tx) + Clone + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let height = t.metric("tabActive", "height").px();
    let top_w = t.metric("tabActive", "borderTopWidth").px();
    let bottom_w = t.metric("tabActive", "borderBottomWidth").px();
    let start_edge = t.metric("tabActive", "borderLeftWidth").px();
    let end_edge = t.metric("tabActive", "borderRightWidth").px();
    let pad_x = t.space(Space::Lg).px();
    let edge = t.color("tab-border");
    let hover = t.color("surface-hover-overlay");
    let ring_width = t.metric("tabFocus", "ringWidth").px();
    let ring_color = t.color("accent-primary");
    let label_font = t.text(TextRole::Body);
    let tab_count = labels.len();
    let scroll_key = interaction
        .as_ref()
        .map_or(RIGHT_PANEL_TABS_SCROLL_KEY, |ix| ix.state.scroll_key());

    let owned_ids: Vec<String> = interaction
        .as_ref()
        .filter(|ix| ix.ids.len() == tab_count)
        .map(|ix| ix.ids.iter().map(|id| (*id).to_owned()).collect())
        .unwrap_or_else(|| (0..tab_count).map(|i| i.to_string()).collect());
    if let Some(ref ix) = interaction {
        let id_refs: Vec<&str> = owned_ids.iter().map(String::as_str).collect();
        ix.state.retain_tabs(&id_refs);
    }

    let drag_preview = interaction
        .as_ref()
        .and_then(|ix| ix.state.drag_preview_for(&owned_ids, rtl));
    let mut items = Vec::with_capacity(tab_count);

    for (index, &label) in labels.iter().enumerate() {
        let active = index == chosen;
        let start_w = if index == 0 { start_edge } else { 0.0 };
        let background = t.color(if active {
            "surface-secondary"
        } else {
            "surface-shade-light"
        });
        let ink = t.color(if active {
            "tab-active-text"
        } else {
            "tab-inactive-text"
        });
        let activate_click = activate.clone();
        let activate_key = activate.clone();
        let tab_id = owned_ids[index].clone();
        let key = format!("right-panel-tab-{tab_id}");
        let press_key = key.clone();
        let click_tab_id = tab_id.clone();
        let key_reorder = interaction
            .as_ref()
            .filter(|_| tab_count > 1)
            .map(|ix| (ix.state_mut, ix.on_move.clone()));
        let nav_ids = owned_ids.clone();
        let state_mut_click = interaction.as_ref().map(|ix| ix.state_mut);
        let state_mut_esc = interaction.as_ref().map(|ix| ix.state_mut);
        // Pass logical [top, end, bottom, start]; Rune's mirror_visual flips left/right in RTL.
        let mut tab = row()
            .key(key)
            .role("tab")
            .label(label)
            .focusable(true)
            .focus_selected(active)
            .checked(active)
            .position_in_set(index + 1, tab_count)
            .h(height)
            .px(pad_x)
            .center()
            .radius(0.0)
            .fill(background)
            .hover(hover)
            .border_sides(
                [
                    top_w,
                    end_edge,
                    if active { 0.0 } else { bottom_w },
                    start_w,
                ],
                edge,
            )
            .border_layout()
            .focus_ring(ring_width, -ring_width, ring_color)
            .on_press_tx(move |s, tx| {
                if let Some(state_mut) = state_mut_click
                    && (state_mut)(s).take_suppressed_press(&click_tab_id)
                {
                    return;
                }
                activate_click(s, index, tx);
                tx.focus(press_key.clone(), false);
                tx.scroll_into_view_in(scroll_key, press_key.clone());
            })
            .on_key(move |s, event, tx| {
                if event.mods.alt
                    && event.mods.shift
                    && !event.mods.ctrl
                    && !event.mods.cmd
                    && matches!(event.key, rune::Key::Left | rune::Key::Right)
                    && let Some((state_mut, on_move)) = &key_reorder
                {
                    (state_mut)(s).cancel_drag();
                    let move_forward = if rtl {
                        event.key == rune::Key::Left
                    } else {
                        event.key == rune::Key::Right
                    };
                    let moved = if move_forward && index + 1 < tab_count {
                        let from = &nav_ids[index];
                        let target = &nav_ids[index + 1];
                        on_move(s, from, target, true, tx);
                        Some(from.clone())
                    } else if !move_forward && index > 0 {
                        let from = &nav_ids[index];
                        let target = &nav_ids[index - 1];
                        on_move(s, from, target, false, tx);
                        Some(from.clone())
                    } else {
                        None
                    };
                    if let Some(moved_id) = moved {
                        let target_key = format!("right-panel-tab-{moved_id}");
                        tx.focus(target_key.clone(), true);
                        tx.scroll_into_view_in(scroll_key, target_key);
                    }
                    return true;
                }
                if event.mods != rune::Mods::default() {
                    return false;
                }
                if event.key == rune::Key::Escape
                    && let Some(state_mut) = state_mut_esc
                    && (state_mut)(s).cancel_drag()
                {
                    tx.instant();
                    return true;
                }
                match event.key {
                    rune::Key::Enter => {
                        activate_key(s, index, tx);
                        true
                    }
                    rune::Key::Text(ref value) if value == " " => {
                        activate_key(s, index, tx);
                        true
                    }
                    rune::Key::Left if tab_count > 1 => {
                        let target = if rtl {
                            (index + 1) % tab_count
                        } else {
                            (index + tab_count - 1) % tab_count
                        };
                        activate_key(s, target, tx);
                        let target_key = format!("right-panel-tab-{}", nav_ids[target]);
                        tx.focus(target_key.clone(), true);
                        tx.scroll_into_view_in(scroll_key, target_key);
                        true
                    }
                    rune::Key::Right if tab_count > 1 => {
                        let target = if rtl {
                            (index + tab_count - 1) % tab_count
                        } else {
                            (index + 1) % tab_count
                        };
                        activate_key(s, target, tx);
                        let target_key = format!("right-panel-tab-{}", nav_ids[target]);
                        tx.focus(target_key.clone(), true);
                        tx.scroll_into_view_in(scroll_key, target_key);
                        true
                    }
                    rune::Key::Home if tab_count > 0 => {
                        activate_key(s, 0, tx);
                        let target_key = format!("right-panel-tab-{}", nav_ids[0]);
                        tx.focus(target_key.clone(), true);
                        tx.scroll_into_view_in(scroll_key, target_key);
                        true
                    }
                    rune::Key::End if tab_count > 0 => {
                        let last = tab_count - 1;
                        activate_key(s, last, tx);
                        let target_key = format!("right-panel-tab-{}", nav_ids[last]);
                        tx.focus(target_key.clone(), true);
                        tx.scroll_into_view_in(scroll_key, target_key);
                        true
                    }
                    _ => false,
                }
            })
            .child(text(label).font(label_font).color(ink).a11y_hidden());

        if let Some(ref ix) = interaction {
            let tab_rect = ix.state.tab_rect(&tab_id);
            tab = tab.drawn_rect_into(&tab_rect);
            let dragging = drag_preview.as_ref().is_some_and(|p| p.tab_id == tab_id);
            let offset_x = drag_preview
                .as_ref()
                .map_or(0.0, |p| p.offset_for(&tab_id, index));
            tab = tab.offset(offset_x, 0.0).offset_motion(if dragging {
                rune::Anim::INSTANT
            } else {
                scroll::sibling_slide_anim()
            });
            if dragging {
                tab = tab
                    .opacity(scroll::DRAGGED_TAB_OPACITY)
                    .paint_order(scroll::DRAGGED_TAB_PAINT_ORDER);
            }
            if ix.can_reorder && tab_count > 1 {
                let state_mut = ix.state_mut;
                let on_move = ix.on_move.clone();
                let activate_drag = activate.clone();
                let drag_focus_key = format!("right-panel-tab-{tab_id}");
                let drag_id = tab_id;
                let all_ids = owned_ids.clone();
                tab = tab.on_drag(move |s: &mut S, drag: &mut rune::Drag, tx: &mut Tx| {
                    match (state_mut)(s).handle_tab_drag(&drag_id, &all_ids, rtl, drag, tx) {
                        scroll::TabDragOutcome::None => {}
                        scroll::TabDragOutcome::Activate(_) => {
                            activate_drag(s, index, tx);
                            tx.focus(drag_focus_key.clone(), false);
                            tx.scroll_into_view_in(scroll_key, drag_focus_key.clone());
                        }
                        scroll::TabDragOutcome::Reorder {
                            from,
                            target,
                            after,
                        } => {
                            on_move(s, &from, &target, after, tx);
                        }
                    }
                });
            }
        }
        items.push(tab);
    }

    let mut list = row().focus_group().items_end().children(items);
    let bar_rect = interaction.as_ref().map(|ix| ix.state.bar_rect().clone());
    let scroller_height = height + scroll::scrollbar_lane(dark);
    let scroller = if let Some(ix) = interaction {
        let state_mut = ix.state_mut;
        list = list.drawn_rect_into(ix.state.content_rect()).on_layout_tx(
            move |s: &mut S, rect, tx| {
                if !(state_mut)(s).note_content_layout(rect, rtl, tx) {
                    tx.live_only();
                }
            },
        );
        row()
            .key(scroll_key)
            .shrink()
            .min_w(0.0)
            .h(scroller_height)
            .items_end()
            .scroll_x()
            .drawn_rect_into(ix.state.viewport_rect())
            .on_scroll_offset(scroll::observe_scroll(ix.state.live_scroll_handle(), None))
            .on_layout_tx(move |s: &mut S, rect, tx| {
                if !(state_mut)(s).note_viewport_layout(rect, tx) {
                    tx.live_only();
                }
            })
            .on_wheel(move |s: &mut S, ev, tx| (state_mut)(s).handle_wheel(ev, tx))
            .child(list)
            .scroll_bar_styled(scroll::overlay_scrollbar_style(dark, height))
    } else {
        row()
            .key(scroll_key)
            .shrink()
            .min_w(0.0)
            .h(scroller_height)
            .items_end()
            .scroll_x()
            .child(list)
            .scroll_bar_styled(scroll::overlay_scrollbar_style(dark, height))
    };

    let mut host = row()
        .role("tablist")
        .label(title)
        .shrink()
        .min_w(0.0)
        .h(scroller_height)
        .items_end()
        .child(scroller);
    if let Some(rect) = bar_rect {
        host = host.drawn_rect_into(&rect);
    }
    host
}

pub fn right_panel_header(left: bool, right: bool, touch: bool, tabs: El) -> El {
    let t = tokens(layout::dark());
    let control = super::control_size(touch);
    let inset = |reserve| {
        if reserve {
            t.space(Space::Xs).px() + control + t.space(Space::Sm).px()
        } else {
            t.space(Space::Sm).px()
        }
    };
    let border = t.metric("tabActive", "borderBottomWidth").px();
    let edge = t.color("tab-border");
    row()
        .key("right-panel-header")
        .w_full()
        .h(t.length(Length::PanelHeader).px())
        .items_end()
        .fill(t.color("surface-shade-light"))
        .child(
            el().w(inset(left))
                .h_full()
                .border_sides([0.0, 0.0, border, 0.0], edge)
                .border_layout(),
        )
        .child(tabs)
        .child(
            el().grow(1.0)
                .min_w(inset(right))
                .h_full()
                .border_sides([0.0, 0.0, border, 0.0], edge)
                .border_layout(),
        )
}

pub fn context_meter(
    used_label: &str,
    used_value: &str,
    available_label: &str,
    available_value: &str,
    ratio: Option<f32>,
    density: ContextMeterDensity,
    tooltip: &str,
) -> El {
    let t = tokens(layout::dark());
    let sector = ratio.and_then(|value| {
        let glyph = sector_icon(value)?;
        let color = if value >= 0.8 {
            t.color("status-error")
        } else if value >= 0.6 {
            t.color("status-warning")
        } else {
            t.color("status-success")
        };
        Some(
            icon(glyph, DIAL_SIZE)
                .key("context-meter-sector")
                .color(color)
                .opacity(0.95)
                .pin(Some(0.0), Some(0.0), None, None)
                .a11y_hidden(),
        )
    });
    let dial = row()
        .key("context-meter-dot")
        .size(DIAL_SIZE, DIAL_SIZE)
        .center()
        .a11y_hidden()
        .child(
            el().size(DIAL_DIAMETER, DIAL_DIAMETER)
                .radius(DIAL_RADIUS)
                .fill(t.color("surface-secondary"))
                .border(1.0, t.color("border-base"))
                .border_layout()
                .a11y_hidden(),
        )
        .children(sector);

    let values = (density != ContextMeterDensity::DialOnly).then(|| {
        let label_font =
            rune::TextStyle::new(METER_LABEL_SIZE, t.number("font-weight-regular").px());
        let value_font = rune::TextStyle::new(
            t.text(TextRole::Small).size,
            t.number("font-weight-semibold").px(),
        );
        let muted = t.color("text-muted");
        let primary = t.color("text-primary");
        let show_labels = density == ContextMeterDensity::Full;
        let used_upper = show_labels.then(|| used_label.to_uppercase());
        let avail_upper = show_labels.then(|| available_label.to_uppercase());
        row()
            .key("context-meter-values")
            .center_y()
            .gap(t.space(Space::Sm).px())
            .px(t.space(Space::Sm).px())
            .py(t.space(Space::Xxs).px())
            .radius(t.length(Length::ChipRadius).px())
            .border(1.0, t.color("border-base"))
            .border_layout()
            .opacity(0.5)
            .a11y_hidden()
            .children(used_upper.map(|label| {
                text(label)
                    .key("context-meter-used-label")
                    .font(label_font)
                    .color(muted)
                    .a11y_hidden()
            }))
            .child(
                text(used_value)
                    .font(value_font)
                    .color(primary)
                    .a11y_hidden(),
            )
            .child(
                text("/")
                    .font(t.text(TextRole::Small))
                    .color(muted)
                    .a11y_hidden(),
            )
            .children(avail_upper.map(|label| {
                text(label)
                    .key("context-meter-avail-label")
                    .font(label_font)
                    .color(muted)
                    .a11y_hidden()
            }))
            .child(
                text(available_value)
                    .font(value_font)
                    .color(primary)
                    .a11y_hidden(),
            )
    });

    let gap = if density == ContextMeterDensity::DialOnly {
        0.0
    } else {
        t.space(Space::Sm).px()
    };
    row()
        .key("context-meter")
        .center_y()
        .gap(gap)
        .label(tooltip)
        .help(tooltip)
        .child(dial)
        .children(values)
}

pub fn connection_indicator(state: ServiceDot, label: &str, show_label: bool) -> El {
    let t = tokens(layout::dark());
    let dot_size = t.space(Space::Sm).px();
    let dot_color = match state {
        ServiceDot::Ready => t.color("status-success"),
        ServiceDot::Pending => t.color("status-warning"),
        ServiceDot::Error => t.color("status-error"),
        ServiceDot::Stopped => t.color("text-muted"),
    };
    let dot = el()
        .key("connection-status-dot")
        .size(dot_size, dot_size)
        .radius(dot_size * 0.5)
        .fill(dot_color)
        .a11y_hidden();
    row()
        .key("connection-status")
        .center_y()
        .gap(t.space(Space::Xs).px() + t.space(Space::Xxs).px())
        .role("img")
        .label(label)
        .help(label)
        .child(dot)
        .children(show_label.then(|| {
            text(label)
                .font(t.text(TextRole::Small))
                .color(t.color("text-muted"))
                .a11y_hidden()
        }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Direction, col};

    #[test]
    fn context_meter_and_right_panel_header_adapt_in_light_and_dark_and_rtl() {
        struct Case {
            chosen: usize,
            dark: bool,
            rtl: bool,
            ratio: Option<f32>,
            density: ContextMeterDensity,
        }
        fn view(case: &Case, _: &mut rune::Cx<Case>) -> El {
            layout::with_appearance(case.dark, || {
                let tabs = panel_tabs(
                    "Right panel",
                    &["Status", "Files", "Missions"],
                    case.chosen,
                    |s: &mut Case, i, _| s.chosen = i,
                );
                let content = col()
                    .child(right_panel_header(false, true, false, tabs))
                    .child(context_meter(
                        "Used",
                        "28",
                        "Avail",
                        "128K",
                        case.ratio,
                        case.density,
                        "Used: 28 / Avail: 128,000",
                    ))
                    .child(connection_indicator(ServiceDot::Ready, "Connected", true));
                if case.rtl {
                    content.dir(Direction::Rtl)
                } else {
                    content
                }
            })
        }
        let run = |dark: bool, rtl: bool, ratio: Option<f32>, density: ContextMeterDensity| {
            let mut rt = rune::Runtime::new(
                Case {
                    chosen: 0,
                    dark,
                    rtl,
                    ratio,
                    density,
                },
                view,
                (380.0, 140.0),
                rune::Env::new(dark, 1.0),
            );
            rt.frame(0.0);
            let elements = rt.elements();
            let active = elements
                .iter()
                .find(|el| el.key.as_deref() == Some("right-panel-tab-0"))
                .expect("active tab");
            let inactive = elements
                .iter()
                .find(|el| el.key.as_deref() == Some("right-panel-tab-1"))
                .expect("inactive tab");
            assert_eq!(active.radius, 0.0);
            assert_ne!(active.fill, inactive.fill);
            if rtl {
                assert!(
                    active.rect[0] > inactive.rect[0],
                    "RTL tab 0 must sit to the right of tab 1: {:?} vs {:?}",
                    active.rect,
                    inactive.rect
                );
            } else {
                assert!(
                    active.rect[0] < inactive.rect[0],
                    "LTR tab 0 must sit to the left of tab 1: {:?} vs {:?}",
                    active.rect,
                    inactive.rect
                );
            }
            let has_sector = elements
                .iter()
                .any(|el| el.key.as_deref() == Some("context-meter-sector"));
            let has_values = elements
                .iter()
                .any(|el| el.key.as_deref() == Some("context-meter-values"));
            let has_used_label = elements
                .iter()
                .any(|el| el.key.as_deref() == Some("context-meter-used-label"));
            (active.fill, has_sector, has_values, has_used_label)
        };

        let (light_active, light_sector, light_vals, light_lbl) =
            run(false, false, Some(0.25), ContextMeterDensity::Full);
        let (dark_active, dark_sector, dark_vals, dark_lbl) =
            run(true, true, Some(0.85), ContextMeterDensity::Compact);
        let (_, empty_sector, dial_only_vals, dial_only_lbl) =
            run(true, false, None, ContextMeterDensity::DialOnly);

        assert_ne!(light_active, dark_active, "tab fill adapts light vs dark");
        assert!(light_sector && dark_sector, "non-zero ratio draws sector");
        assert!(!empty_sector, "missing ratio omits sector");
        assert!(light_vals && light_lbl, "Full shows values and labels");
        assert!(
            dark_vals && !dark_lbl,
            "Compact shows values without labels"
        );
        assert!(!dial_only_vals && !dial_only_lbl, "DialOnly hides pill");

        assert!(sector_icon(0.0).is_none());
        assert_eq!(sector_icon(0.25).map(|i| i.name), Some("context-sector-09"));
        assert_eq!(sector_icon(0.5).map(|i| i.name), Some("context-sector-18"));
        assert_eq!(sector_icon(1.0).map(|i| i.name), Some("context-sector-36"));

        fn dot_view(state: &(bool, ServiceDot), _: &mut rune::Cx<(bool, ServiceDot)>) -> El {
            layout::with_appearance(state.0, || connection_indicator(state.1, "Status", true))
        }
        for dark in [false, true] {
            let palette = tokens(dark);
            for (dot_state, token_name) in [
                (ServiceDot::Ready, "status-success"),
                (ServiceDot::Pending, "status-warning"),
                (ServiceDot::Error, "status-error"),
            ] {
                let mut rt = rune::Runtime::new(
                    (dark, dot_state),
                    dot_view,
                    (180.0, 40.0),
                    rune::Env::new(dark, 1.0),
                );
                rt.frame(0.0);
                let dot = rt
                    .elements()
                    .into_iter()
                    .find(|el| el.key.as_deref() == Some("connection-status-dot"))
                    .expect("connection-status-dot");
                assert_eq!(
                    dot.fill,
                    palette.color(token_name),
                    "connection dot must use {token_name} (dark={dark})"
                );
            }
        }
    }

    #[test]
    fn panel_tabs_drag_reorder_and_overlay_scroll_work() {
        struct TabApp {
            order: Vec<(&'static str, &'static str)>,
            chosen: usize,
            strip: scroll::TabStripState,
        }

        fn view(app: &TabApp, _: &mut rune::Cx<TabApp>) -> El {
            layout::with_appearance(true, || {
                let ids: Vec<&str> = app.order.iter().map(|(id, _)| *id).collect();
                let labels: Vec<&str> = app.order.iter().map(|(_, label)| *label).collect();
                let tabs = panel_tabs_interactive(
                    "Right panel",
                    &labels,
                    app.chosen,
                    false,
                    Some(PanelTabsInteraction {
                        state: &app.strip,
                        state_mut: |s: &mut TabApp| &mut s.strip,
                        ids: &ids,
                        can_reorder: true,
                        on_move: Rc::new(|s: &mut TabApp, from, target, after, tx| {
                            let Some(from_idx) = s.order.iter().position(|(id, _)| *id == from)
                            else {
                                return;
                            };
                            let item = s.order.remove(from_idx);
                            let Some(target_idx) = s.order.iter().position(|(id, _)| *id == target)
                            else {
                                s.order.insert(from_idx, item);
                                return;
                            };
                            let insert_at = if after { target_idx + 1 } else { target_idx };
                            s.order.insert(insert_at, item);
                            tx.instant();
                        }),
                    }),
                    |s: &mut TabApp, i, _| s.chosen = i,
                );
                right_panel_header(false, true, false, tabs)
            })
        }

        // 1. Drag-and-drop reorder shows floating ghost + drop indicator and commits new order.
        let mut rt = rune::Runtime::new(
            TabApp {
                order: vec![
                    ("status", "Status"),
                    ("files", "Files"),
                    ("missions", "Missions"),
                ],
                chosen: 0,
                strip: scroll::TabStripState::with_scroll_key(RIGHT_PANEL_TABS_SCROLL_KEY),
            },
            view,
            (380.0, 60.0),
            rune::Env::new(true, 1.0),
        );
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        let t0 = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("right-panel-tab-status"))
            .unwrap()
            .rect;
        let t2 = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("right-panel-tab-missions"))
            .unwrap()
            .rect;
        let t1_before = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("right-panel-tab-files"))
            .unwrap()
            .rect;
        let start = (t0[0] + t0[2] * 0.5, t0[1] + t0[3] * 0.5);
        let end = (t2[0] + t2[2] - 4.0, start.1);
        rt.pointer_down(start.0, start.1);
        rt.pointer_move(end.0, end.1);
        for _ in 0..12 {
            rt.frame(1.0 / 60.0);
        }
        assert!(
            rt.state.strip.is_dragging(),
            "right-panel tab drag must activate"
        );
        let t0_drag = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("right-panel-tab-status"))
            .unwrap()
            .rect;
        let t1_drag = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("right-panel-tab-files"))
            .unwrap()
            .rect;
        assert!(
            t0_drag[0] > t0[0] + 40.0,
            "dragged right-panel tab must follow pointer horizontally (before={t0:?}, drag={t0_drag:?})"
        );
        assert!(
            t1_drag[0] < t1_before[0] - 20.0,
            "crossed right-panel sibling must slide left to open target gap (before={t1_before:?}, drag={t1_drag:?})"
        );
        rt.pointer_up(end.0, end.1);
        for _ in 0..3 {
            rt.frame(1.0 / 60.0);
        }
        let ids: Vec<&str> = rt.state.order.iter().map(|(id, _)| *id).collect();
        assert_eq!(ids, ["files", "missions", "status"]);
        assert!(
            rt.elements()
                .iter()
                .any(|el| el.key.as_deref() == Some("right-panel-tab-status") && el.focused),
            "focus must stay on the moved tab identity rather than position 0"
        );
        // Keyboard Alt+Shift+Left reorders the focused right-panel tab without a mouse.
        rt.key(rune::KeyEvent {
            key: rune::Key::Left,
            mods: rune::Mods {
                alt: true,
                shift: true,
                ..rune::Mods::default()
            },
        });
        for _ in 0..3 {
            rt.frame(1.0 / 60.0);
        }
        let ids_after_key: Vec<&str> = rt.state.order.iter().map(|(id, _)| *id).collect();
        assert_eq!(ids_after_key, ["files", "status", "missions"]);
        assert!(
            rt.elements()
                .iter()
                .any(|el| el.key.as_deref() == Some("right-panel-tab-status") && el.focused),
            "focus must remain on the keyboard-reordered right-panel tab"
        );
        // A slightly jittered click (5 pt, above Rune's 4 pt click slop but below DRAG_THRESHOLD)
        // must still activate the clicked tab rather than doing nothing.
        let missions_rect = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("right-panel-tab-missions"))
            .unwrap()
            .rect;
        let mx = missions_rect[0] + missions_rect[2] * 0.5;
        let my = missions_rect[1] + missions_rect[3] * 0.5;
        rt.pointer_down(mx, my);
        rt.pointer_move(mx + 5.0, my);
        rt.pointer_up(mx + 5.0, my);
        for _ in 0..3 {
            rt.frame(1.0 / 60.0);
        }
        assert_eq!(
            rt.state.chosen, 2,
            "5pt-jittered click must still activate the target right-panel tab"
        );
        assert!(!rt.state.strip.is_dragging());

        // 2. Narrow right panel overflows horizontally without arrows, places the overlay
        // scrollbar above the tabs inside the existing header space, and scrolls via wheel + thumb.
        let mut narrow = rune::Runtime::new(
            TabApp {
                order: vec![
                    ("status", "Status"),
                    ("files", "Files"),
                    ("missions", "Missions"),
                    ("ext-1", "Extension Alpha"),
                    ("ext-2", "Extension Beta"),
                ],
                chosen: 0,
                strip: scroll::TabStripState::with_scroll_key(RIGHT_PANEL_TABS_SCROLL_KEY),
            },
            view,
            (220.0, 60.0),
            rune::Env::new(true, 1.0),
        );
        for _ in 0..4 {
            narrow.frame(1.0 / 60.0);
        }
        assert!(narrow.state.strip.has_overflow());
        let header = narrow
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("right-panel-header"))
            .unwrap()
            .rect;
        let first_tab = narrow
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("right-panel-tab-status"))
            .unwrap()
            .rect;
        assert_eq!(header[3], tokens(true).length(Length::PanelHeader).px());
        let vp = narrow
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some(RIGHT_PANEL_TABS_SCROLL_KEY))
            .unwrap()
            .rect;
        narrow.pointer_move(first_tab[0] + 10.0, first_tab[1] + 10.0);
        for _ in 0..20 {
            narrow.frame(1.0 / 60.0);
        }
        let track = narrow
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("scroll-bar"))
            .unwrap()
            .rect;
        let thumb = narrow
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("thumb"))
            .unwrap()
            .rect;
        assert!(
            track[1] >= header[1] && track[1] + track[3] <= first_tab[1] + 0.01,
            "right-panel scrollbar track {track:?} must sit above tab {first_tab:?} inside header {header:?}"
        );
        assert!(
            thumb[3] > 0.0 && thumb[1] >= header[1] && thumb[1] + thumb[3] <= first_tab[1] + 0.01,
            "right-panel scrollbar thumb {thumb:?} must sit strictly above tab {first_tab:?}"
        );
        let tx = thumb[0] + thumb[2] * 0.5;
        let ty = thumb[1] + thumb[3] * 0.5;
        narrow.pointer_move(tx, ty);
        narrow.frame(1.0 / 60.0);
        narrow.pointer_down(tx, ty);
        narrow.pointer_move(tx + 50.0, ty);
        narrow.pointer_up(tx + 50.0, ty);
        for _ in 0..4 {
            narrow.frame(1.0 / 60.0);
        }
        assert!(
            narrow.state.strip.scroll_offset() > 30.0,
            "dragging right-panel top scrollbar thumb must scroll tabs: {}",
            narrow.state.strip.scroll_offset()
        );
        narrow.wheel_event(
            rune::WheelEvent::new(0.0, 200.0).at(vp[0] + vp[2] * 0.5, vp[1] + vp[3] * 0.5),
        );
        for _ in 0..4 {
            narrow.frame(1.0 / 60.0);
        }
        assert!(narrow.state.strip.scroll_offset() <= 0.5);
        narrow.wheel_event(
            rune::WheelEvent::new(0.0, -120.0).at(vp[0] + vp[2] * 0.5, vp[1] + vp[3] * 0.5),
        );
        for _ in 0..4 {
            narrow.frame(1.0 / 60.0);
        }
        assert!(narrow.state.strip.scroll_offset() > 40.0);
    }
}
