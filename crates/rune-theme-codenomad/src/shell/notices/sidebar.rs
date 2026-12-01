//! Session sidebar header, row actions, and session rename/delete dialogs aligned with Solid `session-list.tsx`.
use crate::{
    Length, Space, TextRole, attachment, kit,
    layout::{self, Layout, enter_action},
    shell::icons,
    tokens,
};
use rune::{Color, Direction, El, Icon, KeyEvent, TextStyle, Tx, col, row, text};
use std::rc::Rc;

const DESKTOP_ROW_MIN_HEIGHT: f32 = 29.0;
const COMPACT_ROW_MIN_HEIGHT: f32 = 52.0;
const INLINE_ACTION_TARGET: f32 = 20.0;
const INLINE_ACTION_GLYPH: f32 = 12.0;
const MENU_ITEM_GLYPH: f32 = 14.0;
const EXPANDER_SIZE: f32 = 20.0;
const EXPANDER_GLYPH: f32 = 14.0;
const TREE_STEP_PX: f32 = 16.0;

pub const RENAME_DIALOG: &str = "session-rename-dialog";
pub const RENAME_CANCEL: &str = "session-rename-cancel";
pub const RENAME_CONFIRM: &str = "session-rename-confirm";
pub const DELETE_DIALOG: &str = "session-delete-dialog";
pub const DELETE_CANCEL: &str = "session-delete-cancel";
pub const DELETE_CONFIRM: &str = "session-delete-confirm";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowActionTone {
    Default,
    Favorite,
    Danger,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionBadgeKind {
    Working,
    Compacting,
    Idle,
    Interrupted,
    Permission,
    Retrying,
}

impl SessionBadgeKind {
    pub(crate) fn colors(self, t: &crate::Tokens) -> (Color, Color) {
        match self {
            Self::Working => (
                t.color("session-status-working-fg"),
                t.color("session-status-working-bg"),
            ),
            Self::Compacting => (
                t.color("session-status-compacting-fg"),
                t.color("session-status-compacting-bg"),
            ),
            Self::Idle => (
                t.color("session-status-idle-fg"),
                t.color("session-status-idle-bg"),
            ),
            Self::Interrupted => {
                let fg = t.color("status-warning");
                (fg, fg.alpha(0.12))
            }
            Self::Permission => (
                t.color("session-status-permission-fg"),
                t.color("session-status-permission-bg"),
            ),
            Self::Retrying => (t.color("status-error"), t.color("status-error-bg")),
        }
    }
}

pub type ClearAction<S> = Rc<dyn Fn(&mut S, &mut Tx)>;

/// Styled uppercase pill badge matching Solid `.status-indicator.session-status.session-status-list`.
pub fn session_status_pill<S: 'static>(
    key: &str,
    kind: SessionBadgeKind,
    label: &str,
    tooltip: Option<&str>,
    clear_aria: Option<&str>,
    on_clear: Option<ClearAction<S>>,
) -> El {
    let t = tokens(layout::dark());
    let (fg, bg) = kind.colors(t);
    let font_size = (t.number("font-size-xs").px() * 0.87).max(10.0);
    let font = TextStyle::new(font_size, t.number("font-weight-medium").px()).lh(font_size);
    let leading = if kind == SessionBadgeKind::Permission {
        rune::icon(&icons::SHIELD_ALERT, 12.0)
            .color(fg)
            .a11y_hidden()
    } else {
        rune::el().size(6.0, 6.0).radius(3.0).fill(fg).a11y_hidden()
    };
    let mut pill = row()
        .key(key)
        .center_y()
        .min_h(19.0)
        .gap(t.space(Space::Xs).px())
        .px(t.space(Space::Sm).px())
        .py(t.space(Space::Xxs).px())
        .radius(t.length(Length::ChipRadius).px())
        .fill(bg)
        .border(1.0, fg.alpha(0.28))
        .border_layout()
        .child(leading)
        .child(text(label.to_uppercase()).font(font).color(fg));
    if let Some(tip) = tooltip {
        pill = pill.help(tip);
    }
    if let Some(clear) = on_clear {
        let press = clear.clone();
        let enter = Rc::new(move |s: &mut S, tx: &mut Tx| clear(s, tx));
        pill = pill
            .role("button")
            .focusable(true)
            .label(clear_aria.unwrap_or(label))
            .hover(fg.alpha(0.22))
            .focus_ring(
                t.metric("windowIconFocus", "outlineWidth").px(),
                -1.0,
                t.color("accent-primary"),
            )
            .on_press_tx(move |s, tx| press(s, tx))
            .on_key(enter_action(enter));
    } else {
        pill = pill.role("status").label(label);
    }
    pill
}

/// Styled uppercase pill badge matching Solid `.status-indicator.session-status-list` for archived sessions.
pub fn session_archived_pill(key: &str, label: &str, selected: bool) -> El {
    let t = tokens(layout::dark());
    let fg = t.color(if selected {
        "text-primary"
    } else {
        "text-secondary"
    });
    let font_size = (t.number("font-size-xs").px() * 0.87).max(10.0);
    let font = TextStyle::new(font_size, t.number("font-weight-medium").px()).lh(font_size);
    row()
        .key(key)
        .role("status")
        .label(label)
        .help(label)
        .center_y()
        .min_h(19.0)
        .gap(t.space(Space::Xs).px())
        .px(t.space(Space::Sm).px())
        .py(t.space(Space::Xxs).px())
        .radius(t.length(Length::ChipRadius).px())
        .fill(fg.alpha(0.08))
        .border(1.0, fg.alpha(0.28))
        .border_layout()
        .child(rune::icon(&icons::ARCHIVE, 12.0).color(fg).a11y_hidden())
        .child(text(label.to_uppercase()).font(font).color(fg))
}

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

/// Centered session header cluster combining optional status pill (SH3) and heading.
pub fn header_center(status: Option<El>, heading: El) -> El {
    let t = tokens(layout::dark());
    row()
        .items_center()
        .shrink()
        .min_w(0.0)
        .gap(t.space(Space::Sm).px())
        .children(status)
        .child(heading)
}

/// Collapsible parent chevron matching Solid `SessionExpander`.
pub fn row_expander<S: 'static>(
    key: &str,
    expanded: bool,
    activity: Option<SessionBadgeKind>,
    label: &str,
    title: &str,
    toggle: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let color = activity
        .map(|kind| kind.colors(t).0)
        .unwrap_or_else(|| t.color("text-muted"));
    let glyph = if expanded {
        &icons::CHEVRON_DOWN
    } else {
        &icons::CHEVRON_RIGHT
    };
    let toggle = Rc::new(toggle);
    let press = toggle.clone();
    row()
        .key(key)
        .role("button")
        .focusable(true)
        .expanded(expanded)
        .label(label)
        .help(title)
        .size(EXPANDER_SIZE, EXPANDER_SIZE)
        .center()
        .fill(Color::TRANSPARENT)
        .hover(t.color("surface-hover"))
        .focus_ring(
            t.metric("windowIconFocus", "outlineWidth").px(),
            -1.0,
            t.color("accent-primary"),
        )
        .on_press_tx(move |s, tx| press(s, tx))
        .on_key(enter_action(toggle))
        .child(rune::icon(glyph, EXPANDER_GLYPH).color(color).a11y_hidden())
}

/// Empty alignment spacer for rows without children, matching `.session-item-expander--spacer`.
pub fn row_expander_spacer() -> El {
    rune::el().size(EXPANDER_SIZE, EXPANDER_SIZE).a11y_hidden()
}

/// Always-visible blue favorite star shown on favorite rows even outside hover (SH5).
pub fn favorite_indicator(key: &str) -> El {
    let t = tokens(layout::dark());
    row()
        .key(key)
        .size(INLINE_ACTION_TARGET, INLINE_ACTION_TARGET)
        .center()
        .a11y_hidden()
        .child(
            rune::icon(&icons::STAR_FILLED, INLINE_ACTION_GLYPH)
                .color(t.color("accent-primary"))
                .a11y_hidden(),
        )
}

/// Muted uppercase small-caps section heading matching `.session-sidebar-title`.
pub fn title(label: &str) -> El {
    let t = tokens(layout::dark());
    let size = t.number("font-size-sm").px();
    let line = t.number("line-height-tight").px();
    let font = TextStyle::new(size, t.number("font-weight-semibold").px()).lh(size * line);
    text(label.to_uppercase())
        .font(font)
        .color(t.color("text-muted").alpha(0.6))
        .truncate()
        .min_w(0.0)
        .shrink()
        .role("heading")
        .label(label)
}

/// Icon rendered inside `action_menu::Item` entries for session row actions.
pub fn menu_icon(icon: &'static Icon) -> El {
    let t = tokens(layout::dark());
    rune::icon(icon, MENU_ITEM_GLYPH)
        .color(t.color("text-secondary"))
        .a11y_hidden()
}

/// Accent-tinted icon rendered inside `action_menu::Item` (e.g. active favorite star).
pub fn menu_icon_accent(icon: &'static Icon) -> El {
    let t = tokens(layout::dark());
    rune::icon(icon, MENU_ITEM_GLYPH)
        .color(t.color("accent-primary"))
        .a11y_hidden()
}

/// Inline action button shown on docked desktop rows (active / hovered).
pub fn row_action<S: 'static>(
    key: &str,
    icon: &'static Icon,
    label: &str,
    disabled: bool,
    tone: RowActionTone,
    activate: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let activate = Rc::new(activate);
    let press = activate.clone();
    let (ink, hover_bg, base_opacity) = match tone {
        RowActionTone::Default => (t.color("text-primary"), t.color("surface-hover"), 0.65),
        RowActionTone::Favorite => (t.color("accent-primary"), t.color("surface-hover"), 1.0),
        RowActionTone::Danger => (
            t.color("text-primary"),
            t.color("status-error").alpha(0.12),
            0.65,
        ),
    };
    let mut btn = row()
        .key(key)
        .role("button")
        .focusable(true)
        .disabled(disabled)
        .label(label)
        .help(label)
        .size(INLINE_ACTION_TARGET, INLINE_ACTION_TARGET)
        .center()
        .fill(Color::TRANSPARENT)
        .hover(if disabled {
            Color::TRANSPARENT
        } else {
            hover_bg
        })
        .opacity(if disabled { 0.3 } else { base_opacity })
        .focus_ring(
            t.metric("windowIconFocus", "outlineWidth").px(),
            -1.0,
            t.color("accent-primary"),
        )
        .child(
            rune::icon(icon, INLINE_ACTION_GLYPH)
                .color(ink)
                .a11y_hidden(),
        );
    if !disabled {
        btn = btn
            .on_press_tx(move |s, tx| press(s, tx))
            .on_key(enter_action(activate));
    }
    btn
}

/// Visible `…` trigger for the session row overflow action menu on phone / floating drawers
/// or compact docked desktop rows (e.g. badged rows, matching Solid `useSessionRowOverflow`).
pub fn overflow_trigger(label: &str, comfortable: bool) -> El {
    let t = tokens(layout::dark());
    let (side, glyph) = if comfortable {
        (
            t.length(Length::TouchTarget).px(),
            t.length(Length::Icon).px(),
        )
    } else {
        (INLINE_ACTION_TARGET, MENU_ITEM_GLYPH)
    };
    row()
        .role("button")
        .focusable(true)
        .label(label)
        .help(label)
        .size(side, side)
        .center()
        .fill(Color::TRANSPARENT)
        .hover(t.color("surface-hover"))
        .focus_ring(
            t.metric("windowIconFocus", "outlineWidth").px(),
            -1.0,
            t.color("accent-primary"),
        )
        .child(
            rune::icon(&icons::MORE_HORIZONTAL, glyph)
                .color(t.color("text-muted"))
                .a11y_hidden(),
        )
}

#[derive(Default)]
pub struct SessionRowSlots {
    pub depth: usize,
    pub checkbox: Option<El>,
    pub expander: Option<El>,
    pub archived_pill: Option<(El, &'static str)>,
    pub status_pill: Option<(El, &'static str)>,
    pub status_clearable: bool,
    pub favorite_pin: Option<El>,
    pub inline_actions: Vec<El>,
    pub overflow_trigger: Option<El>,
}

pub fn infer_status_tone(label: &str) -> attachment::SessionStatusTone {
    use crate::catalogue::{SUPPORTED_LOCALES, message, render_locale};
    use attachment::SessionStatusTone;
    use std::{collections::HashMap, sync::OnceLock};

    const KEYS: [(&str, SessionStatusTone); 10] = [
        ("sessionList.status.working", SessionStatusTone::Working),
        ("instanceTab.status.working", SessionStatusTone::Working),
        (
            "sessionList.status.needsPermission",
            SessionStatusTone::Permission,
        ),
        (
            "sessionList.status.needsInput",
            SessionStatusTone::Permission,
        ),
        (
            "instanceTab.status.permission",
            SessionStatusTone::Permission,
        ),
        ("sessionList.status.retrying", SessionStatusTone::Retrying),
        (
            "sessionList.status.compacting",
            SessionStatusTone::Compacting,
        ),
        (
            "instanceTab.status.compacting",
            SessionStatusTone::Compacting,
        ),
        ("sessionList.status.idle", SessionStatusTone::Idle),
        ("instanceTab.status.idle", SessionStatusTone::Idle),
    ];

    let active_locale = render_locale(|| "en");
    for (key, tone) in KEYS {
        if message(active_locale, key) == Some(label) {
            return tone;
        }
    }
    static ALL_LOCALES: OnceLock<HashMap<&'static str, SessionStatusTone>> = OnceLock::new();
    let table = ALL_LOCALES.get_or_init(|| {
        let mut map = HashMap::new();
        for &locale in SUPPORTED_LOCALES {
            for (key, tone) in KEYS {
                if let Some(value) = message(locale, key) {
                    map.entry(value).or_insert(tone);
                }
            }
        }
        map
    });
    table
        .get(label)
        .copied()
        .unwrap_or(SessionStatusTone::Neutral)
}

#[allow(clippy::too_many_arguments)]
pub fn session_row_with_tone<S: 'static>(
    row_key: &str,
    title: &str,
    selected: bool,
    reveal_actions: bool,
    disabled: bool,
    is_last: bool,
    is_subsession: bool,
    comfortable: bool,
    status_badge: Option<(attachment::SessionStatusTone, &'static str, String)>,
    inline_actions: Vec<El>,
    overflow_trigger: Option<El>,
    select: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    session_row(
        row_key,
        title,
        selected,
        reveal_actions,
        disabled,
        is_last,
        is_subsession,
        comfortable,
        SessionRowSlots {
            status_pill: status_badge.map(|(tone, status, badge_key)| {
                (
                    attachment::session_status_badge(tone, status).key(badge_key),
                    status,
                )
            }),
            inline_actions,
            overflow_trigger,
            ..SessionRowSlots::default()
        },
        select,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn session_row<S: 'static>(
    row_key: &str,
    title: &str,
    selected: bool,
    reveal_actions: bool,
    disabled: bool,
    is_last: bool,
    is_subsession: bool,
    comfortable: bool,
    slots: SessionRowSlots,
    select: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let border_w = t.metric("tabActive", "borderBottomWidth").px();
    let min_h = if comfortable {
        COMPACT_ROW_MIN_HEIGHT
    } else {
        DESKTOP_ROW_MIN_HEIGHT
    };
    let pad_y = if comfortable {
        t.space(Space::Sm).px()
    } else {
        t.space(Space::Xxs).px()
    };
    let pad_x = t.space(Space::Sm).px();
    let indent = pad_x + (slots.depth as f32) * TREE_STEP_PX;
    let glyph = if is_subsession {
        &icons::BOT
    } else {
        &icons::USER
    };
    let icon_color = t.color(if is_subsession {
        "message-assistant-border"
    } else {
        "message-user-border"
    });
    let active_bg = t.color(if is_subsession {
        "session-assistant-active-bg"
    } else {
        "session-user-active-bg"
    });
    let ink = t.color(if selected {
        "text-primary"
    } else {
        "text-secondary"
    });
    let mut icon_el = rune::icon(glyph, t.length(Length::Icon).px())
        .color(icon_color)
        .a11y_hidden();
    if !selected {
        icon_el = icon_el.group_opacity(0.5, 1.0);
    }

    let select = Rc::new(select);
    let press = select.clone();
    let mut select_btn = row()
        .key(row_key)
        .role("button")
        .focusable(true)
        .focus_selected(selected)
        .disabled(disabled)
        .label(title)
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .min_h(min_h)
        .py(pad_y)
        .items_center()
        .gap(t.space(Space::Sm).px())
        .focus_ring(
            t.metric("windowIconFocus", "outlineWidth").px(),
            -1.0,
            t.color("accent-primary"),
        )
        .child(icon_el)
        .child(
            text(title)
                .font(t.text(TextRole::UiSmall))
                .color(ink)
                .truncate()
                .help_when_truncated(title)
                .min_w(0.0)
                .grow(1.0)
                .shrink()
                .dir(Direction::Auto),
        );
    let archived_el = if let Some((mut pill, archived_desc)) = slots.archived_pill {
        if slots.status_pill.is_none() {
            select_btn = select_btn.description(archived_desc);
        }
        if !disabled {
            let archived_select = select.clone();
            pill = pill.on_press_tx(move |s, tx| archived_select(s, tx));
        }
        Some(pill)
    } else {
        None
    };
    let status_el = if let Some((mut pill, status_desc)) = slots.status_pill {
        select_btn = select_btn.description(status_desc);
        // Match Solid `session-list.tsx`: non-clearable status badges (e.g. Working)
        // never swallow clicks; clicking them selects/opens the session row.
        if !disabled && !slots.status_clearable {
            let status_select = select.clone();
            pill = pill.on_press_tx(move |s, tx| status_select(s, tx));
        }
        Some(pill)
    } else {
        None
    };
    let favorite_pin = slots.favorite_pin.map(|pin| {
        if disabled {
            pin
        } else {
            let pin_select = select.clone();
            pin.on_press_tx(move |s, tx| pin_select(s, tx))
        }
    });
    if !disabled {
        select_btn = select_btn
            .on_press_tx(move |s, tx| press(s, tx))
            .on_key(enter_action(select.clone()));
    }

    let mut top = row()
        .w_full()
        .min_w(0.0)
        .min_h((min_h - pad_y * 2.0).max(0.0))
        .gap(t.space(Space::Xs).px())
        .items_center()
        .children(slots.checkbox)
        .children(slots.expander)
        .child(select_btn);

    if let Some(pill) = archived_el {
        top = top.child(pill);
    }

    if let Some(pill) = status_el {
        top = top.child(pill);
    }

    let inline_overlay =
        if slots.overflow_trigger.is_none() && !slots.inline_actions.is_empty() && reveal_actions {
            let strip = row()
                .h_full()
                .items_center()
                .pl(t.space(Space::Xs).px())
                .gap(t.space(Space::Xxs).px())
                .fill(if selected {
                    active_bg
                } else {
                    t.color("surface-hover-overlay")
                })
                .children(slots.inline_actions);
            Some(
                row()
                    .pin(None, Some(0.0), Some(pad_x), Some(0.0))
                    .items_center()
                    .fill(t.color("surface-secondary"))
                    .child(strip),
            )
        } else {
            None
        };

    if let Some(trigger) = slots.overflow_trigger {
        if comfortable {
            if let Some(pin) = favorite_pin {
                top = top.child(pin);
            }
            top = top.child(trigger);
        } else if reveal_actions {
            // Docked desktop compact row (e.g. badged row): swap the far-right 20px slot
            // from the star pin (or reserved 20px spacer) to `…` on hover/focus so title & badge never shift.
            top = top.child(trigger);
        } else if let Some(pin) = favorite_pin {
            top = top.child(pin);
        } else {
            top = top.child(
                rune::el()
                    .size(INLINE_ACTION_TARGET, INLINE_ACTION_TARGET)
                    .a11y_hidden(),
            );
        }
    } else if let Some(pin) = favorite_pin {
        top = top.child(pin);
    }

    let mut inner = row()
        .w_full()
        .min_w(0.0)
        .min_h(min_h)
        .pl(indent)
        .pr(pad_x)
        .items_center()
        .hover_group()
        .fill(if selected {
            active_bg
        } else {
            Color::TRANSPARENT
        })
        .hover(if selected {
            active_bg
        } else {
            t.color("surface-hover-overlay")
        })
        .child(top)
        .children(inline_overlay);

    if selected {
        inner = inner
            .border(border_w, t.color("list-item-highlight-border"))
            .border_layout();
    }

    let mut wrapper = row()
        .role("listitem")
        .label(title)
        .w_full()
        .min_w(0.0)
        .child(inner);
    if !is_last {
        wrapper = wrapper
            .border_sides([0.0, 0.0, border_w, 0.0], t.color("border-base"))
            .border_layout();
    }
    wrapper
}

#[allow(clippy::too_many_arguments)]
pub fn rename_dialog<S: 'static>(
    title: &str,
    description: &str,
    field_label: &str,
    input: El,
    close_control: El,
    cancel_label: &str,
    confirm_label: &str,
    confirm_disabled: bool,
    submitting: bool,
    viewport: (f32, f32),
    on_key: impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static,
    on_cancel: impl Fn(&mut S, &mut Tx) + 'static,
    on_confirm: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let k = kit(dark);
    let inset = t.space(Space::Md).px();
    let vw = if viewport.0 > 0.0 { viewport.0 } else { 1400.0 };
    let vh = if viewport.1 > 0.0 { viewport.1 } else { 900.0 };
    let width = (vw - inset * 2.0).clamp(0.0, 420.0);
    let left = ((vw - width) / 2.0).max(inset);
    let top = (vh * 0.16).clamp(inset, 128.0);
    let on_cancel = Rc::new(on_cancel);
    let cancel_btn_action = on_cancel.clone();
    let dismiss_action = on_cancel;
    let header = row()
        .full_width()
        .center_y()
        .justify_between()
        .pad(Space::Sm)
        .separate(Space::Sm)
        .fill(t.color("surface-chrome"))
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-divider"))
        .border_layout()
        .child(
            text(title)
                .text_role(TextRole::Label)
                .color(t.color("text-primary"))
                .role("heading")
                .truncate(),
        )
        .child(close_control);
    let on_confirm = Rc::new(on_confirm);
    let confirm_press = on_confirm.clone();
    let confirm_btn = rune_kit::Button::new(confirm_label)
        .variant(rune_kit::ButtonVariant::Submit)
        .disabled(confirm_disabled)
        .on_press_tx(move |s, tx| confirm_press(s, tx))
        .build(&k)
        .on_key(enter_action(on_confirm))
        .key(RENAME_CONFIRM);
    let cancel_btn = layout::button_tx(cancel_label, submitting, move |s, tx| {
        cancel_btn_action(s, tx)
    })
    .key(RENAME_CANCEL);
    let body = col()
        .full_width()
        .pad(Space::Md)
        .separate(Space::Sm)
        .child(
            text(description)
                .text_role(TextRole::Small)
                .color(t.color("text-secondary"))
                .wrap(),
        )
        .child(
            text(field_label)
                .text_role(TextRole::Small)
                .color(t.color("text-secondary")),
        )
        .child(input)
        .child(
            row()
                .full_width()
                .justify_end()
                .separate(Space::Sm)
                .child(cancel_btn)
                .child(confirm_btn),
        );
    let surface = col()
        .key(RENAME_DIALOG)
        .role("dialog")
        .label(title)
        .w(width)
        .fill(t.color("surface-overlay"))
        .border(1.0, t.color("border-base"))
        .border_layout()
        .child(header)
        .child(body);
    k.elevate(surface, &k.elevation.overlay)
        .pin(Some(left), Some(top), None, None)
        .on_key(on_key)
        .modal_tx(true, move |s, tx| dismiss_action(s, tx))
        .raise()
}

#[allow(clippy::too_many_arguments)]
pub fn delete_dialog<S: 'static>(
    title: &str,
    message: &str,
    detail: Option<&str>,
    cancel_label: &str,
    confirm_label: &str,
    viewport: (f32, f32),
    on_key: impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static,
    on_cancel: impl Fn(&mut S, &mut Tx) + 'static,
    on_confirm: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let k = kit(dark);
    let inset = t.space(Space::Md).px();
    let vw = if viewport.0 > 0.0 { viewport.0 } else { 1400.0 };
    let vh = if viewport.1 > 0.0 { viewport.1 } else { 900.0 };
    let width = (vw - inset * 2.0).clamp(0.0, 440.0);
    let left = ((vw - width) / 2.0).max(inset);
    let top = (vh * 0.16).clamp(inset, 128.0);
    let on_cancel = Rc::new(on_cancel);
    let cancel_press = on_cancel.clone();
    let on_confirm = Rc::new(on_confirm);
    let confirm_press = on_confirm.clone();
    let cancel_btn = layout::button_tx(cancel_label, false, move |s, tx| cancel_press(s, tx))
        .key(DELETE_CANCEL)
        .autofocus();
    let confirm_btn = rune_kit::Button::new(confirm_label)
        .variant(rune_kit::ButtonVariant::Danger)
        .on_press_tx(move |s, tx| confirm_press(s, tx))
        .build(&k)
        .key(DELETE_CONFIRM)
        .on_key(enter_action(on_confirm));
    let header = row()
        .full_width()
        .center_y()
        .justify_between()
        .pad(Space::Sm)
        .separate(Space::Sm)
        .fill(t.color("surface-chrome"))
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-divider"))
        .border_layout()
        .child(
            text(title)
                .text_role(TextRole::Label)
                .color(t.color("text-primary"))
                .role("heading")
                .truncate(),
        );
    let mut body = col().full_width().pad(Space::Md).separate(Space::Md).child(
        text(message)
            .text_role(TextRole::Small)
            .color(t.color("text-secondary"))
            .wrap(),
    );
    if let Some(detail) = detail.filter(|d| !d.is_empty()) {
        body = body.child(
            text(detail)
                .text_role(TextRole::Small)
                .color(t.color("text-secondary"))
                .wrap(),
        );
    }
    let body = body.child(
        row()
            .full_width()
            .justify_end()
            .separate(Space::Sm)
            .child(cancel_btn)
            .child(confirm_btn),
    );
    // Solid opens the delete confirmation with dismissible: false, so outside clicks stay inert.
    let surface = col()
        .key(DELETE_DIALOG)
        .role("alertdialog")
        .label(title)
        .w(width)
        .fill(t.color("surface-overlay"))
        .border(1.0, t.color("border-base"))
        .border_layout()
        .child(header)
        .child(body);
    k.elevate(surface, &k.elevation.overlay)
        .pin(Some(left), Some(top), None, None)
        .on_key(on_key)
        .modal_tx(true, |_: &mut S, _: &mut Tx| {})
        .raise()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    #[test]
    fn ba54_session_row_tooltip_shows_only_when_truncated_and_search_controls_match_solid() {
        let mut rt = Runtime::new(
            rune::edit::TextEdit::new(""),
            |edit, _| {
                layout::with_appearance(true, || {
                    let mut overlays = Vec::new();
                    let sort_labels = vec!["Activity".to_owned(), "Name".to_owned()];
                    col()
                        .w(240.0)
                        .child(
                            search_toggle(
                                "Filter",
                                "Open filters",
                                true,
                                false,
                                |_: &mut rune::edit::TextEdit| {},
                            )
                            .key("toggle-open"),
                        )
                        .child(
                            search_toggle(
                                "Filter",
                                "Open filters",
                                false,
                                false,
                                |_: &mut rune::edit::TextEdit| {},
                            )
                            .key("toggle-closed"),
                        )
                        .child(search_input(
                            crate::layout::hinted_field(edit, "Filter sessions..."),
                            "session-search",
                        ))
                        .child(filter_select(
                            "sort",
                            &sort_labels,
                            Some("Activity"),
                            "Sort",
                            180.0,
                            180.0,
                            false,
                            |_: &mut rune::edit::TextEdit| {},
                            |_: &mut rune::edit::TextEdit| {},
                            |_: &mut rune::edit::TextEdit, _, _| {},
                            &mut overlays,
                        ))
                        .child(session_row(
                            "row-short".into(),
                            "Short",
                            false,
                            true,
                            false,
                            false,
                            false,
                            false,
                            SessionRowSlots::default(),
                            |_: &mut rune::edit::TextEdit, _| {},
                        ))
                        .child(session_row(
                            "row-long".into(),
                            "Very long session title that definitely overflows the narrow 240px sidebar width",
                            false,
                            true,
                            false,
                            false,
                            false,
                            true,
                            SessionRowSlots::default(),
                            |_: &mut rune::edit::TextEdit, _| {},
                        ))
                })
            },
            (260.0, 320.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let elements = rt.elements();
        let t = tokens(true);

        // Active blue icon-toggle fill when search/filters mode is open.
        let open_btn = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("toggle-open"))
            .expect("open search toggle");
        let closed_btn = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("toggle-closed"))
            .expect("closed search toggle");
        assert_eq!(
            open_btn.fill,
            t.color("icon-toggle-active-bg"),
            "open search toggle must paint active blue icon-toggle fill"
        );
        assert_eq!(
            closed_btn.fill.a, 0.0,
            "closed search toggle must stay transparent at rest"
        );

        // Embedded search icon inside the search input box.
        let search_box = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("session-search-box"))
            .expect("search input box");
        let search_icon = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("session-search-icon"))
            .expect("embedded search icon");
        let search_field = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("session-search"))
            .expect("search text input");
        assert!(
            search_icon.rect[0] >= search_box.rect[0]
                && search_icon.rect[0] + search_icon.rect[2] <= search_field.rect[0] + 1.0,
            "search icon must sit inside search box before input: box={:?} icon={:?} field={:?}",
            search_box.rect,
            search_icon.rect,
            search_field.rect
        );

        // Filter selector trigger height is 33px.
        let sort_trigger = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("sort-trigger"))
            .expect("sort filter trigger");
        assert!(
            (sort_trigger.rect[3] - 33.0).abs() <= 0.5,
            "sidebar filter selector height must be 33px, got {:?}",
            sort_trigger.rect
        );

        // BA54: tooltip only on truncated session titles, never on untruncated titles.
        let short_btn = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("row-short"))
            .expect("short session button");
        let long_btn = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("row-long"))
            .expect("long session button");
        assert_eq!(
            short_btn.help, None,
            "BA54: short row button must not set unconditional tooltip"
        );
        assert_eq!(
            long_btn.help, None,
            "BA54: long row button must not set unconditional tooltip"
        );
        let short_text = elements
            .iter()
            .find(|el| el.text.as_deref() == Some("Short"))
            .expect("short title text");
        let long_text = elements
            .iter()
            .find(|el| {
                el.text
                    .as_deref()
                    .is_some_and(|s| s.starts_with("Very long session title"))
            })
            .expect("long title text");
        assert!(!short_text.text_cut, "short title should not truncate");
        assert!(long_text.text_cut, "long title should truncate at 240px");
        assert!(
            long_text
                .help
                .as_deref()
                .is_some_and(|h| h.starts_with("Very long session title")),
            "BA54: truncated session title must expose tooltip: {:?}",
            long_text.help
        );
    }
}
