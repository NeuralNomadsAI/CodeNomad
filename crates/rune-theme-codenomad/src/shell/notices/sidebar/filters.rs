use super::MENU_ITEM_GLYPH;
use crate::{
    Length, Space, TextRole, kit,
    layout::{self, Layout},
    select::{Select, SelectOption},
    shell::icons,
    tokens,
};
use rune::{El, Tx, row, text};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectAllState {
    None,
    Partial,
    All,
}

/// Square tertiary icon button toggling selection of all visible sessions (`Square`/`MinusSquare`/`CheckSquare`).
pub fn select_all_button<S: 'static>(
    key: &str,
    state: SelectAllState,
    disabled: bool,
    label: &str,
    tooltip: &str,
    on_press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let glyph = match state {
        SelectAllState::None => &icons::SQUARE,
        SelectAllState::Partial => &icons::MINUS_SQUARE,
        SelectAllState::All => &icons::CHECK_SQUARE,
    };
    let side = t
        .length(if layout::touch_controls() {
            Length::TouchTarget
        } else {
            Length::Control
        })
        .px();
    let visual = crate::icon_button::IconButton::<S>::action(glyph, label)
        .profile(crate::icon_button::IconButtonProfile::CompactBordered)
        .help(tooltip)
        .size(side)
        .icon_size(MENU_ITEM_GLYPH)
        .disabled(disabled)
        .disabled_opacity(0.45)
        .focus_ring_role("accent-primary")
        .build();
    crate::selection_controls::Checkbox::new(label, state == SelectAllState::All)
        .indeterminate(state == SelectAllState::Partial)
        .disabled(disabled)
        .on_toggle_tx(on_press)
        .build_with_visual(visual)
        .key(key)
}

/// Header magnifying-glass toggle for sidebar search & filters using the shared active accent fill
/// (`accent-primary`) when open.
pub fn search_toggle<S: 'static>(
    label: &'static str,
    help: &'static str,
    open: bool,
    touch: bool,
    on_press: impl Fn(&mut S) + 'static,
) -> El {
    crate::icon_button::IconButton::disclosure(&crate::shell::icons::SEARCH, label, open)
        .profile(crate::icon_button::IconButtonProfile::Header { touch })
        .help(help)
        .on_press_tx(move |s, _| on_press(s))
        .build()
}

/// Shared sidebar filter `<select>` control (`surface-control` trigger, `surface-overlay` menu).
#[allow(clippy::too_many_arguments)]
pub fn filter_select<S: 'static>(
    id: &str,
    options: impl IntoIterator<Item = SelectOption>,
    current: Option<&str>,
    aria_label: &str,
    selector_w: f32,
    menu_w: f32,
    open: bool,
    toggle: impl Fn(&mut S) + 'static,
    close: impl Fn(&mut S) + 'static,
    choose: impl Fn(&mut S, &str, &mut Tx) + Clone + 'static,
    overlays: &mut Vec<El>,
) -> El {
    let t = tokens(layout::dark());
    Select::options(id, options)
        .label(aria_label)
        .current(current)
        .width(selector_w)
        .height(33.0)
        .menu_width(menu_w)
        .value_role("text-secondary")
        .trigger_font(t.text(TextRole::Small))
        .open(open)
        .step_closed(true)
        .on_toggle(toggle)
        .on_close(close)
        .on_choose(choose)
        .build(overlays)
}

/// Computes `(trigger_width, menu_width)` for two side-by-side filter selects (Sort + Worktree).
pub fn filter_select_pair_widths(panel_width: f32) -> (f32, f32) {
    let t = tokens(layout::dark());
    let total = crate::primitives::panel_inner_width(panel_width).max(160.0);
    let gap = t.space(Space::Xs).px();
    let half = ((total - gap) * 0.5).floor().max(76.0);
    (half, total.min(half.max(160.0)))
}

/// Two side-by-side filter selects matching Solid `grid grid-cols-2 gap-2`.
pub fn filter_select_row(left: El, right: El) -> El {
    let t = tokens(layout::dark());
    row()
        .w_full()
        .min_w(0.0)
        .items_center()
        .gap(t.space(Space::Xs).px())
        .child(left)
        .child(right)
}

/// Native-style archive state selector (`Unarchived sessions` / `Archived sessions` / `All sessions`).
#[allow(clippy::too_many_arguments)]
pub fn archive_filter_select<S: 'static>(
    options: impl IntoIterator<Item = SelectOption>,
    current: Option<&str>,
    aria_label: &str,
    panel_width: f32,
    open: bool,
    toggle: impl Fn(&mut S) + 'static,
    close: impl Fn(&mut S) + 'static,
    choose: impl Fn(&mut S, &str, &mut Tx) + Clone + 'static,
    overlays: &mut Vec<El>,
) -> El {
    let selector_w = crate::primitives::panel_inner_width(panel_width).max(160.0);
    filter_select(
        "session-archive-filter",
        options,
        current,
        aria_label,
        selector_w,
        selector_w,
        open,
        toggle,
        close,
        choose,
        overlays,
    )
}

/// Wrapping row for `Main sessions` and `Subsessions` checkboxes.
pub fn filter_scope_row(main_cb: El, subsessions_cb: El) -> El {
    let t = tokens(layout::dark());
    row()
        .w_full()
        .min_w(0.0)
        .wrap()
        .items_center()
        .gap(t.space(Space::Sm).px())
        .child(main_cb)
        .child(subsessions_cb)
}

/// Labeled favorites filter.
pub fn filter_favorites_toggle<S: 'static>(
    key: &str,
    label: &str,
    active: bool,
    on_toggle: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let hover_ink = kit(layout::dark()).c.icon_base;
    let mut star = crate::favorite_star::mark(active, MENU_ITEM_GLYPH);
    if !active {
        star = star.group_color(hover_ink);
    }
    let label_text = label.to_owned();
    let mut btn = crate::button::Button::secondary(label)
        .key(key)
        .control_size(crate::button::ControlSize::Small)
        .muted(true)
        .pressed(active)
        .leading(star)
        .label_with(move |_, ink| {
            text(label_text)
                .text_role(TextRole::Small)
                .color(ink)
                .truncate()
                .min_w(0.0)
        })
        .on_press_tx(on_toggle)
        .build()
        .focus_ring(
            t.metric("windowIconFocus", "outlineWidth").px(),
            t.metric("windowIconFocus", "outlineOffset").px(),
            t.color("accent-primary"),
        );
    if !active {
        btn = btn.hover_group_pointer().press_color(hover_ink);
    }
    btn
}

/// Footer row pairing `Favorites only` toggle on the leading side and `Reset` on the trailing side.
pub fn filter_footer_row(favorites: El, reset: El) -> El {
    let t = tokens(layout::dark());
    row()
        .w_full()
        .min_w(0.0)
        .wrap()
        .items_center()
        .justify_between()
        .gap(t.space(Space::Xs).px())
        .child(favorites)
        .child(reset)
}

/// `Reset` tertiary button restoring all sidebar filters, sort, query and selection to defaults.
pub fn filter_reset_button<S: 'static>(
    label: &str,
    on_reset: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    crate::button::Button::secondary(label)
        .control_size(crate::button::ControlSize::Small)
        .muted(true)
        .surface(crate::button::ButtonSurface::Outline)
        .on_press_tx(on_reset)
        .build()
        .key("session-filter-reset")
}

/// Full-width tertiary button revealing search matches hidden by the scope toggles.
pub fn filter_show_hidden_button<S: 'static>(
    label: &str,
    on_press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    crate::button::tertiary_button(label, false, on_press)
        .key("session-filter-show-hidden")
        .w_full()
}

/// Bulk action row (`Delete {count}` + `Clear`) shown in the filter bar when sessions are selected.
pub fn bulk_selection_bar<S: 'static>(
    delete_label: &str,
    delete_aria: &str,
    clear_label: &str,
    clear_aria: &str,
    delete_disabled: bool,
    on_delete: impl Fn(&mut S, &mut Tx) + 'static,
    on_clear: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let delete_btn = crate::button::tertiary_button(delete_label, delete_disabled, on_delete)
        .key("session-bulk-delete")
        .label(delete_aria);
    let clear_btn = crate::button::tertiary_button(clear_label, false, on_clear)
        .key("session-selection-clear")
        .label(clear_aria);
    row()
        .key("session-selection-actions")
        .w_full()
        .items_center()
        .justify_end()
        .gap(t.space(Space::Xs).px())
        .child(delete_btn)
        .child(clear_btn)
}
