//! Bordered right-panel tabs and header layout.
use crate::{Length, Space, TextRole, layout, tabs::scroll, tokens};
use rune::{El, Tx, el, row, text};
use std::rc::Rc;

pub const RIGHT_PANEL_TABS_SCROLL_KEY: &str = "right-panel-tabs-scroll";

/// Interactive scroll and drag-to-reorder wiring for right-panel tabs.
pub struct PanelTabsInteraction<'a, S> {
    pub state: &'a scroll::TabStripState,
    pub state_mut: fn(&mut S) -> &mut scroll::TabStripState,
    pub ids: &'a [&'a str],
    pub can_reorder: bool,
    /// Whether a finger drives the strip: when a swipe scrolls it, a tab moves after a hold.
    pub finger: bool,
    pub on_move: Rc<dyn Fn(&mut S, &str, &str, bool, &mut Tx)>,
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
                    Rc::new(move |s: &mut S, _, _, tx| activate_drag(s, index, tx)),
                    ix.on_move.clone(),
                );
                if ix.finger {
                    let on_hold = scroll::tab_hold_handler(ix.state_mut, on_drag.clone());
                    tab = tab.on_long_press_drag(move |s: &mut S, d, tx| on_hold(s, d, tx));
                }
                if !(ix.finger && ix.state.overflows()) {
                    tab = tab.on_drag(move |s: &mut S, d, tx| on_drag(s, d, tx));
                }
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
    let control = super::super::control_size(touch);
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
