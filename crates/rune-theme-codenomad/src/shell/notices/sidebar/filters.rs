use super::{INLINE_ACTION_TARGET, MENU_ITEM_GLYPH};
use crate::{
    Length, Space, TextRole, kit,
    layout::{self, Layout, enter_action},
    shell::icons,
    tokens,
};
use rune::{El, Tx, row, text};
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectAllState {
    None,
    Partial,
    All,
}

/// Square row selection checkbox shown at the left of each session row when the filter bar is active.
pub fn row_checkbox<S: 'static>(
    key: &str,
    checked: bool,
    label: &str,
    on_toggle: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let k = kit(dark);
    let (box_fill, box_border) = if checked {
        (t.color("accent-primary"), t.color("accent-primary"))
    } else {
        (t.color("surface-control"), t.color("border-base"))
    };
    let indicator = rune::el()
        .size(14.0, 14.0)
        .center()
        .radius(0.0)
        .fill(box_fill)
        .border(1.0, box_border)
        .border_layout()
        .child(
            rune::icon(k.glyph.check, 10.0)
                .color(t.color("text-on-accent"))
                .opacity(if checked { 1.0 } else { 0.0 }),
        )
        .a11y_hidden();
    let toggle = Rc::new(on_toggle);
    let key_toggle = toggle.clone();
    row()
        .key(key)
        .role("checkbox")
        .checked(checked)
        .label(label)
        .help(label)
        .focusable(true)
        .size(INLINE_ACTION_TARGET, INLINE_ACTION_TARGET)
        .center()
        .hover(t.color("surface-hover"))
        .focus_ring(
            t.metric("windowIconFocus", "outlineWidth").px(),
            -1.0,
            t.color("accent-primary"),
        )
        .child(indicator)
        .on_press_tx(move |s, tx| toggle(s, tx))
        .on_key(move |s: &mut S, key, tx| {
            let activate =
                key.key == rune::Key::Enter || matches!(&key.key, rune::Key::Text(ch) if ch == " ");
            if !activate || key.mods != rune::Mods::default() {
                return false;
            }
            if !tx.key_repeat() {
                key_toggle(s, tx);
            }
            true
        })
}

/// Search field + select-all button row matching Solid `session-list.tsx` filter bar header.
pub fn search_input_row(input: El, select_all: El) -> El {
    let t = tokens(layout::dark());
    row()
        .w_full()
        .min_w(0.0)
        .items_center()
        .gap(t.space(Space::Xs).px())
        .child(input.grow(1.0).shrink().min_w(0.0))
        .child(select_all)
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
    let ink = t.color(if disabled {
        "text-muted"
    } else if state == SelectAllState::None {
        "text-secondary"
    } else {
        "text-primary"
    });
    let side = t.length(Length::ControlSmall).px();
    let action = Rc::new(on_press);
    let press = action.clone();
    let mut btn = row()
        .key(key)
        .role("button")
        .focusable(!disabled)
        .disabled(disabled)
        .label(label)
        .help(tooltip)
        .size(side, side)
        .center()
        .fill(t.color("surface-control"))
        .border(1.0, t.color("border-base"))
        .border_layout()
        .opacity(if disabled { 0.45 } else { 1.0 })
        .focus_ring(
            t.metric("windowIconFocus", "outlineWidth").px(),
            -1.0,
            t.color("accent-primary"),
        )
        .child(rune::icon(glyph, MENU_ITEM_GLYPH).color(ink).a11y_hidden());
    if !disabled {
        btn = btn
            .hover(t.color("surface-hover"))
            .on_press_tx(move |s, tx| press(s, tx))
            .on_key(enter_action(action));
    }
    btn
}

/// Header magnifying-glass toggle for sidebar search & filters using the shared `.icon-toggle`
/// active blue fill (`icon-toggle-active-bg`) when open.
pub fn search_toggle<S: 'static>(
    label: &'static str,
    help: &'static str,
    open: bool,
    touch: bool,
    on_press: impl Fn(&mut S) + 'static,
) -> El {
    let dark = layout::dark();
    let k = crate::shell::icon_toggle_kit(dark, open);
    crate::shell::control(&crate::shell::icons::SEARCH, label, touch)
        .help(help)
        .expanded(open)
        .on_press(on_press)
        .build(&k)
}

/// Sidebar search input with an embedded magnifying-glass icon inside the `--surface-field` box,
/// matching Solid `session-list.tsx`.
pub fn search_input(input: rune_kit::TextInput, key: &str) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let mut k = crate::field_kit(dark).clone();
    k.c.hover = rune::Color::TRANSPARENT;
    k.c.border_focus = rune::Color::TRANSPARENT;
    k.elevation = k.elevation.with_input(Vec::new());
    row()
        .key(format!("{key}-box"))
        .full_width()
        .min_w(0.0)
        .min_h(33.0)
        .center_y()
        .pl(t.space(Space::Sm).px())
        .pr(t.space(Space::Xs).px())
        .gap(t.space(Space::Xs).px())
        .fill(t.color("surface-field"))
        .border(1.0, t.color("border-base"))
        .border_layout()
        .focus_within_ring(1.0, -1.0, t.color("focus-ring-color"))
        .child(
            rune::icon(&crate::shell::icons::SEARCH, t.length(Length::Icon).px())
                .key(format!("{key}-icon"))
                .color(t.color("text-muted"))
                .a11y_hidden(),
        )
        .child(input.build(&k).key(key).grow(1.0).shrink().min_w(0.0))
}

/// Shared sidebar filter `<select>` control (`surface-control` trigger, `surface-overlay` menu).
#[allow(clippy::too_many_arguments)]
pub fn filter_select<S: 'static>(
    id: &str,
    labels: &[String],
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
    let dark = layout::dark();
    let t = tokens(dark);
    let mut trigger_kit = kit(dark).clone();
    trigger_kit.c.bg_base = t.color("surface-control");
    trigger_kit.c.text_base = t.color("text-secondary");
    trigger_kit.c.icon_muted = t.color("text-muted");
    trigger_kit.ty.ui_compact = t.text(TextRole::Small);

    let trigger = rune_kit::Select::new(id, labels)
        .current(current)
        .label(aria_label)
        .appearance(rune_kit::SelectAppearance::Field)
        .width(selector_w)
        .open(open)
        .step_closed(true)
        .on_toggle(toggle)
        .on_choose(choose.clone())
        .trigger(&trigger_kit)
        .h(33.0)
        .has_popup(rune::HasPopup::Listbox)
        .controls(format!("{id}-content"));

    if open {
        let mut menu_kit = kit(dark).clone();
        menu_kit.c.layer_01 = t.color("surface-overlay");
        menu_kit.c.text_base = t.color("text-primary");
        menu_kit.ty.ui_compact = t.text(TextRole::Body);
        let _ = rune_kit::Select::new(id, labels)
            .current(current)
            .label(aria_label)
            .appearance(rune_kit::SelectAppearance::Field)
            .width(selector_w)
            .menu_width(menu_w)
            .open(true)
            .on_close(close)
            .on_choose(choose)
            .build(&menu_kit, overlays);
    }

    trigger
}

/// Computes `(trigger_width, menu_width)` for two side-by-side filter selects (Sort + Worktree).
pub fn filter_select_pair_widths(panel_width: f32) -> (f32, f32) {
    let t = tokens(layout::dark());
    let total = crate::git_panel::selector_width(panel_width).max(160.0);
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
    labels: &[String],
    current: Option<&str>,
    aria_label: &str,
    panel_width: f32,
    open: bool,
    toggle: impl Fn(&mut S) + 'static,
    close: impl Fn(&mut S) + 'static,
    choose: impl Fn(&mut S, &str, &mut Tx) + Clone + 'static,
    overlays: &mut Vec<El>,
) -> El {
    let selector_w = crate::git_panel::selector_width(panel_width).max(160.0);
    filter_select(
        "session-archive-filter",
        labels,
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

/// Square labeled filter checkbox (`Main sessions` / `Subsessions`) matching Solid scope toggles.
pub fn filter_checkbox<S: 'static>(
    key: &str,
    label: &str,
    checked: bool,
    on_toggle: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let k = kit(dark);
    let (box_fill, box_border) = if checked {
        (t.color("accent-primary"), t.color("accent-primary"))
    } else {
        (t.color("surface-control"), t.color("border-base"))
    };
    let indicator = rune::el()
        .size(14.0, 14.0)
        .center()
        .radius(0.0)
        .fill(box_fill)
        .border(1.0, box_border)
        .border_layout()
        .child(
            rune::icon(k.glyph.check, 10.0)
                .color(t.color("text-on-accent"))
                .opacity(if checked { 1.0 } else { 0.0 }),
        )
        .a11y_hidden();
    let toggle = Rc::new(on_toggle);
    let key_toggle = toggle.clone();
    row()
        .key(key)
        .role("checkbox")
        .checked(checked)
        .label(label)
        .focusable(true)
        .items_center()
        .gap(t.space(Space::Xs).px())
        .py(t.space(Space::Xxs).px())
        .px(t.space(Space::Xxs).px())
        .hover(t.color("surface-hover"))
        .focus_ring(
            t.metric("windowIconFocus", "outlineWidth").px(),
            -1.0,
            t.color("accent-primary"),
        )
        .child(indicator)
        .child(
            text(label)
                .text_role(TextRole::Small)
                .color(t.color("text-secondary")),
        )
        .on_press_tx(move |s, tx| toggle(s, tx))
        .on_key(move |s: &mut S, key, tx| {
            let activate =
                key.key == rune::Key::Enter || matches!(&key.key, rune::Key::Text(ch) if ch == " ");
            if !activate || key.mods != rune::Mods::default() {
                return false;
            }
            if !tx.key_repeat() {
                key_toggle(s, tx);
            }
            true
        })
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

/// Square `Favorites only` toggle button sharing the standard `.icon-toggle` active surface tint.
pub fn filter_favorites_toggle<S: 'static>(
    key: &str,
    label: &str,
    active: bool,
    on_toggle: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let (fill, hover_bg, border, ink, glyph) = if active {
        let (active_bg, active_hover) = t.icon_toggle_active_fills();
        (
            active_bg,
            active_hover,
            t.color("border-base"),
            t.color("text-primary"),
            &icons::STAR_FILLED,
        )
    } else {
        (
            t.color("surface-control"),
            t.color("surface-hover"),
            t.color("border-base"),
            t.color("text-secondary"),
            &icons::STAR,
        )
    };
    let toggle = Rc::new(on_toggle);
    let key_toggle = toggle.clone();
    row()
        .key(key)
        .role("button")
        .checked(active)
        .label(label)
        .focusable(true)
        .items_center()
        .min_h(t.length(Length::ControlSmall).px())
        .px(t.space(Space::Sm).px())
        .gap(t.space(Space::Xs).px())
        .fill(fill)
        .hover(hover_bg)
        .border(1.0, border)
        .border_layout()
        .focus_ring(
            t.metric("windowIconFocus", "outlineWidth").px(),
            -1.0,
            t.color("accent-primary"),
        )
        .child(rune::icon(glyph, MENU_ITEM_GLYPH).color(ink).a11y_hidden())
        .child(
            text(label)
                .text_role(TextRole::Small)
                .color(ink)
                .truncate()
                .min_w(0.0),
        )
        .on_press_tx(move |s, tx| toggle(s, tx))
        .on_key(move |s: &mut S, key, tx| {
            let activate =
                key.key == rune::Key::Enter || matches!(&key.key, rune::Key::Text(ch) if ch == " ");
            if !activate || key.mods != rune::Mods::default() {
                return false;
            }
            if !tx.key_repeat() {
                key_toggle(s, tx);
            }
            true
        })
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
    crate::git_panel::tertiary_button(label, false, on_reset).key("session-filter-reset")
}

/// Full-width tertiary button revealing search matches hidden by the scope toggles.
pub fn filter_show_hidden_button<S: 'static>(
    label: &str,
    on_press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    crate::git_panel::tertiary_button(label, false, on_press)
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
    let delete_btn = crate::git_panel::tertiary_button(delete_label, delete_disabled, on_delete)
        .key("session-bulk-delete")
        .label(delete_aria);
    let clear_btn = crate::git_panel::tertiary_button(clear_label, false, on_clear)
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
