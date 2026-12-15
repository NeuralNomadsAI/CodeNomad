//! Conversation header chrome (context meter, connection indicator) and bordered right-panel tabs.
use super::ServiceDot;
use crate::{Length, Space, TextRole, layout, tabs::scroll, tokens};
use rune::{El, Icon, Tx, el, icon, row, text};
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
    panel_tabs_interactive_with_badges(title, labels, None, chosen, rtl, interaction, activate)
}

pub fn panel_tabs_interactive_with_badges<S: 'static>(
    title: &str,
    labels: &[&str],
    badges: Option<&[Option<&str>]>,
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
        let tab_id = owned_ids[index].clone();
        let key = format!("right-panel-tab-{tab_id}");
        let press_key = key.clone();
        let click_tab_id = tab_id.clone();
        let state_mut_click = interaction.as_ref().map(|ix| ix.state_mut);
        let badge = badges
            .and_then(|list| list.get(index))
            .copied()
            .flatten()
            .map(str::trim)
            .filter(|b| !b.is_empty());
        let a11y_label = match badge {
            Some(badge) => format!("{label} ({badge})"),
            None => label.to_owned(),
        };
        // Pass logical [top, end, bottom, start]; Rune's mirror_visual flips left/right in RTL.
        let mut tab = row()
            .key(key.clone())
            .label(a11y_label)
            .checked(active)
            .h(height)
            .px(pad_x)
            .gap(t.space(Space::Xs).px())
            .center()
            .radius(0.0)
            .fill(background)
            .cursor(rune::Cursor::Pointer)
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
            .on_press(move |s: &mut S, tx: &mut rune::Tx| {
                if let Some(state_mut) = state_mut_click
                    && (state_mut)(s).take_suppressed_press(&click_tab_id)
                {
                    return;
                }
                activate_click(s, index, tx);
                tx.focus(press_key.clone(), false);
                tx.scroll_into_view_in(scroll_key, press_key.clone());
            })
            .child(text(label).font(label_font).color(ink).a11y_hidden());
        if let Some(badge) = badge {
            tab = tab.child(
                crate::chip::Chip::new(badge)
                    .tone(crate::chip::ChipTone::AccentSoft)
                    .hide_inner_text()
                    .build(),
            );
        }

        if let Some(ref ix) = interaction {
            let tab_rect = ix.state.tab_rect(&tab_id);
            tab = tab.drawn_rect_into(&tab_rect);
            let dragging = drag_preview.as_ref().is_some_and(|p| p.tab_id == tab_id);
            let offset_x = drag_preview
                .as_ref()
                .map_or(0.0, |p| p.offset_for(&tab_id, index));
            tab = scroll::apply_drag_transform(tab, dragging, offset_x);
            if ix.can_reorder && tab_count > 1 {
                let activate_drag = activate.clone();
                let on_drag = scroll::tab_drag_handler(
                    ix.state_mut,
                    tab_id,
                    owned_ids.clone(),
                    rtl,
                    scroll_key,
                    key,
                    true,
                    Rc::new(move |s: &mut S, _, tx| activate_drag(s, index, tx)),
                    ix.on_move.clone(),
                );
                tab = tab.on_drag(move |s: &mut S, d, tx| on_drag(s, d, tx));
            }
        }
        tab = rune_kit::headless::tab_strip::aria_tab(tab, index, tab_count, active, true);
        items.push(tab);
    }

    let can_reorder = interaction
        .as_ref()
        .is_some_and(|ix| ix.can_reorder && tab_count > 1);
    let activate_key = activate;
    let list = scroll::attach_tab_list_keys(
        row().focus_group().items_end().children(items),
        scroll::TabKeyConfig {
            ids: owned_ids,
            active_index: chosen.min(tab_count.saturating_sub(1)),
            rtl,
            scroll_key,
            key_prefix: "right-panel-tab-",
            close_prefix: None,
            activate_enter_space: true,
            state_mut: interaction.as_ref().map(|ix| ix.state_mut),
            can_reorder,
            can_select: None,
            on_select: Rc::new(move |s, index, _, tx| activate_key(s, index, tx)),
            on_move: interaction
                .as_ref()
                .filter(|ix| ix.can_reorder && tab_count > 1)
                .map(|ix| ix.on_move.clone()),
        },
    );
    let bar_rect = interaction.as_ref().map(|ix| ix.state.bar_rect().clone());
    let scroller_height = height + scroll::scrollbar_lane(dark);
    let scroller = scroll::horizontal_scroller(
        dark,
        rtl,
        height,
        scroll_key,
        list,
        interaction.as_ref().map(|ix| (ix.state, ix.state_mut)),
    );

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
    let dot = crate::status_dot::StatusDot::connection(state)
        .key("connection-status-dot")
        .build();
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
        let first_tab = narrow
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("right-panel-tab-status"))
            .unwrap()
            .rect;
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
        let thumb = narrow
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("thumb"))
            .unwrap()
            .rect;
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

    #[test]
    fn panel_tabs_rtl_keyboard_reorder_escape_cancel_and_locked_reorder() {
        struct TabApp {
            order: Vec<(&'static str, &'static str)>,
            chosen: usize,
            rtl: bool,
            can_reorder: bool,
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
                    app.rtl,
                    Some(PanelTabsInteraction {
                        state: &app.strip,
                        state_mut: |s: &mut TabApp| &mut s.strip,
                        ids: &ids,
                        can_reorder: app.can_reorder,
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

        let mut rt = rune::Runtime::new(
            TabApp {
                order: vec![
                    ("status", "Status"),
                    ("files", "Files"),
                    ("missions", "Missions"),
                ],
                chosen: 0,
                rtl: true,
                can_reorder: true,
                strip: scroll::TabStripState::with_scroll_key(RIGHT_PANEL_TABS_SCROLL_KEY),
            },
            view,
            (380.0, 60.0),
            rune::Env::new(true, 1.0),
        );
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);

        // Verify WAI-ARIA tablist, tab roles, and posinset/setsize from aria_tab.
        let mirror: Vec<serde_json::Value> = serde_json::from_str(&rt.a11y_json()).unwrap();
        assert!(
            mirror
                .iter()
                .any(|e| e["o"] == "tablist" && e["t"] == "Right panel")
        );
        let tabs: Vec<_> = mirror.iter().filter(|e| e["o"] == "tab").collect();
        assert_eq!(tabs.len(), 3);
        assert!(
            tabs.iter()
                .any(|e| e["t"] == "Status" && e["n"] == serde_json::json!([1, 3]))
        );
        assert!(
            tabs.iter()
                .any(|e| e["t"] == "Files" && e["n"] == serde_json::json!([2, 3]))
        );
        assert!(
            tabs.iter()
                .any(|e| e["t"] == "Missions" && e["n"] == serde_json::json!([3, 3]))
        );

        // In RTL, ArrowLeft advances to the next tab (Files), and Alt+Shift+Left reorders it forward.
        rt.update(|_, tx| tx.focus("right-panel-tab-status", true));
        rt.frame(1.0 / 60.0);
        rt.key(rune::KeyEvent {
            key: rune::Key::Left,
            mods: rune::Mods::default(),
        });
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.chosen, 1);

        let alt_shift = rune::Mods {
            alt: true,
            shift: true,
            ..rune::Mods::default()
        };
        rt.key(rune::KeyEvent {
            key: rune::Key::Left,
            mods: alt_shift,
        });
        rt.frame(1.0 / 60.0);
        let ids: Vec<&str> = rt.state.order.iter().map(|(id, _)| *id).collect();
        assert_eq!(ids, ["status", "missions", "files"]);
        assert!(
            rt.elements()
                .iter()
                .any(|el| el.key.as_deref() == Some("right-panel-tab-files") && el.focused),
            "focus must stay on the RTL keyboard-reordered right-panel tab"
        );

        // Escape cancels an active drag without reordering.
        let start = rt.find("right-panel-tab-files").unwrap();
        let end = rt.find("right-panel-tab-status").unwrap();
        rt.pointer_down(start.0, start.1);
        rt.pointer_move(end.0, end.1);
        rt.frame(1.0 / 60.0);
        assert!(rt.state.strip.is_dragging());
        rt.key(rune::KeyEvent {
            key: rune::Key::Escape,
            mods: rune::Mods::default(),
        });
        rt.frame(1.0 / 60.0);
        assert!(!rt.state.strip.is_dragging());
        rt.pointer_up(end.0, end.1);
        rt.frame(1.0 / 60.0);
        let ids: Vec<&str> = rt.state.order.iter().map(|(id, _)| *id).collect();
        assert_eq!(ids, ["status", "missions", "files"]);

        // With can_reorder = false, both Alt+Shift+Arrow and pointer drag are blocked while arrow selection still works.
        rt.state.can_reorder = false;
        rt.frame(1.0 / 60.0);
        rt.update(|_, tx| tx.focus("right-panel-tab-status", true));
        rt.frame(1.0 / 60.0);
        rt.key(rune::KeyEvent {
            key: rune::Key::Left,
            mods: alt_shift,
        });
        rt.frame(1.0 / 60.0);
        let ids: Vec<&str> = rt.state.order.iter().map(|(id, _)| *id).collect();
        assert_eq!(ids, ["status", "missions", "files"]);
        rt.key(rune::KeyEvent {
            key: rune::Key::Left,
            mods: rune::Mods::default(),
        });
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.chosen, 1);
    }
}
