//! Session sidebar header, row actions, and session rename/delete dialogs aligned with Solid `session-list.tsx`.
use crate::{
    Length, Space, TextRole, attachment, kit,
    layout::{self, Layout, enter_action},
    shell::icons,
    tokens,
};
use rune::{Color, Direction, El, Icon, KeyEvent, TextStyle, Tx, col, row, text};
use std::rc::Rc;

const DESKTOP_ROW_MIN_HEIGHT: f32 = 36.0;
const COMPACT_ROW_MIN_HEIGHT: f32 = 52.0;
const INLINE_ACTION_TARGET: f32 = 22.0;
const INLINE_ACTION_GLYPH: f32 = 12.0;
const COMPACT_OVERFLOW_TARGET: f32 = 28.0;
const MENU_ITEM_GLYPH: f32 = 14.0;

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

/// Muted uppercase small-caps section heading matching `.session-sidebar-title`.
pub fn title(label: &str) -> El {
    let t = tokens(layout::dark());
    let base = t.text(TextRole::Small);
    let font = TextStyle::new(base.size, 600.0).lh(base.line_height);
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

/// Visible `…` trigger for the session row overflow action menu on phone / floating drawers.
pub fn overflow_trigger(label: &str, comfortable: bool) -> El {
    let t = tokens(layout::dark());
    let side = if comfortable {
        t.length(Length::TouchTarget).px()
    } else {
        COMPACT_OVERFLOW_TARGET
    };
    let glyph = t.length(Length::Icon).px();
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
    status_badge: Option<(&str, String)>,
    inline_actions: Vec<El>,
    overflow_trigger: Option<El>,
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
        t.space(Space::Xs).px()
    };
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
        .help(title)
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .min_h((min_h - pad_y * 2.0).max(0.0))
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
                .font(t.text(TextRole::Small))
                .color(ink)
                .truncate()
                .min_w(0.0)
                .grow(1.0)
                .shrink()
                .dir(Direction::Auto),
        );
    let status_el = if let Some((status, badge_key)) = status_badge {
        select_btn = select_btn.description(status);
        Some(attachment::status_badge(status).key(badge_key))
    } else {
        None
    };
    if !disabled {
        select_btn = select_btn
            .on_press_tx(move |s, tx| press(s, tx))
            .on_key(enter_action(select));
    }

    let mut inner = row()
        .w_full()
        .min_w(0.0)
        .min_h(min_h)
        .px(t.space(Space::Sm).px())
        .py(pad_y)
        .gap(t.space(Space::Xs).px())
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
        .child(select_btn)
        .children(status_el);

    if selected {
        inner = inner
            .border(border_w, t.color("list-item-highlight-border"))
            .border_layout();
    }

    if let Some(trigger) = overflow_trigger {
        inner = inner.child(trigger);
    } else if !inline_actions.is_empty() {
        let mut actions = row()
            .items_center()
            .gap(t.space(Space::Xxs).px())
            .children(inline_actions);
        actions = actions.group_opacity(if reveal_actions { 1.0 } else { 0.0 }, 1.0);
        inner = inner.child(actions);
    }

    let mut wrapper = row().role("listitem").w_full().min_w(0.0).child(inner);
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
    let mut danger_kit = k.clone();
    let err = t.color("status-error");
    danger_kit.c.bg_contrast = err;
    danger_kit.c.submit_hover = err.alpha(0.85);
    let confirm_btn = rune_kit::Button::new(confirm_label)
        .variant(rune_kit::ButtonVariant::Submit)
        .on_press_tx(move |s, tx| confirm_press(s, tx))
        .build(&danger_kit)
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
