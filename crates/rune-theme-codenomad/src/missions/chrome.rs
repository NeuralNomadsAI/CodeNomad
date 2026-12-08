use super::{
    ARROW_UP_RIGHT, ActionTone, EYE, MORE_HORIZONTAL, PLAY, SQUARE, TOOLBAR_BUTTON_SIZE,
    TOOLBAR_ICON_SIZE, TRASH,
};
use crate::{
    Length, Space, TextRole,
    icon_button::{ButtonIntent, IconButton},
    kit,
    layout::{self, Layout, dark},
    tokens,
};
use rune::{El, Icon, Tx, col, icon, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize};
use std::rc::Rc;

const OVERFLOW_MENU_MIN_WIDTH: f32 = 200.0;

/// Solid-parity Missions header (`MissionPanelHeader` in `mission-picker.tsx`):
/// row 1 is the right-aligned panel-wide toolbar (Create, Preferences, Refresh);
/// row 2 is the selected-mission toolbar + mission search field. No panel title row.
pub fn header_band(
    actions_label: &str,
    create_button: El,
    preferences_button: El,
    refresh_button: El,
    selection_toolbar: El,
    search_field: Option<El>,
) -> El {
    let t = tokens(dark());
    let panel_actions = row()
        .full_width()
        .min_w(0.0)
        .center_y()
        .gap(2.0)
        .role("toolbar")
        .label(actions_label)
        .child(row().remaining())
        .child(create_button)
        .child(preferences_button)
        .child(refresh_button);
    let mut selection_line = row()
        .full_width()
        .min_w(0.0)
        .center_y()
        .gap(t.space(Space::Xs).px())
        .child(selection_toolbar);
    if let Some(field) = search_field {
        // Keep the filter field inline to the right of the toolbar icons even when the
        // Missions panel is narrow instead of wrapping onto a second line.
        selection_line = selection_line.child(row().remaining().min_w(40.0).child(field));
    }
    col()
        .full_width()
        .min_w(0.0)
        .px(t.space(Space::Sm).px())
        .py(t.space(Space::Sm).px())
        .separate(Space::Xs)
        .fill(t.color("surface-secondary"))
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"))
        .child(panel_actions)
        .child(selection_line)
}

/// Compact square icon button for the Missions panel and selection toolbars
/// (mirrors `.mission-control-icon-button` in `mission-control.css` / `mission-action-bar.tsx`):
/// Action (`active: None`), Toggle (`active: Some(on)`), or Danger (`ActionTone::Danger`).
pub fn toolbar_icon_button<S: 'static>(
    glyph: &'static Icon,
    label: &str,
    tone: ActionTone,
    disabled: bool,
    focusable_when_disabled: bool,
    active: Option<bool>,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let button = match tone {
        ActionTone::Danger => IconButton::danger(glyph, label),
        ActionTone::Primary | ActionTone::Neutral | ActionTone::Ghost => {
            IconButton::new(glyph, label, ButtonIntent::value_toggle(active))
        }
    };
    build_toolbar_icon(button, disabled, focusable_when_disabled, press)
}

pub fn toolbar_menu_button<S: 'static>(
    label: &str,
    open: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    build_toolbar_icon(
        IconButton::disclosure(&MORE_HORIZONTAL, label, open),
        false,
        false,
        press,
    )
    .has_popup(rune::HasPopup::Menu)
}

fn build_toolbar_icon<S: 'static>(
    button: IconButton<S>,
    disabled: bool,
    focusable_when_disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    button
        .size(TOOLBAR_BUTTON_SIZE)
        .icon_size(TOOLBAR_ICON_SIZE)
        .disabled(disabled)
        .disabled_opacity(0.35)
        .focusable_when_disabled(focusable_when_disabled)
        .on_press_tx(press)
        .build()
}

/// Disabled idle selection toolbar matching `.mission-picker-idle-actions`
/// when no Mission is selected (exact 6-button Solid layout).
#[allow(clippy::too_many_arguments)]
pub fn idle_action_bar<S: 'static>(
    toolbar_label: &str,
    start_label: &str,
    stop_label: &str,
    overview_label: &str,
    open_label: &str,
    delete_label: &str,
    more_label: &str,
) -> El {
    let noop = |_: &mut S, _: &mut Tx| {};
    row()
        .center_y()
        .gap(2.0)
        .role("toolbar")
        .label(toolbar_label)
        .child(
            toolbar_icon_button(
                &PLAY,
                start_label,
                ActionTone::Neutral,
                true,
                false,
                None,
                noop,
            )
            .key("mission-control-primary"),
        )
        .child(
            toolbar_icon_button(
                &SQUARE,
                stop_label,
                ActionTone::Neutral,
                true,
                false,
                None,
                noop,
            )
            .key("mission-control-stop"),
        )
        .child(
            toolbar_icon_button(
                &EYE,
                overview_label,
                ActionTone::Neutral,
                true,
                false,
                Some(false),
                noop,
            )
            .key("mission-toolbar-overview"),
        )
        .child(
            toolbar_icon_button(
                &ARROW_UP_RIGHT,
                open_label,
                ActionTone::Neutral,
                true,
                false,
                None,
                noop,
            )
            .key("mission-toolbar-open-conversation"),
        )
        .child(
            toolbar_icon_button(
                &TRASH,
                delete_label,
                ActionTone::Danger,
                true,
                false,
                None,
                noop,
            )
            .key("mission-toolbar-delete"),
        )
        .child(
            toolbar_icon_button(
                &MORE_HORIZONTAL,
                more_label,
                ActionTone::Neutral,
                true,
                false,
                None,
                noop,
            )
            .key("mission-toolbar-more"),
        )
}

/// Anchored overflow menu popover for the Missions `…` More actions button.
pub fn overflow_menu<S: 'static>(
    anchor: &str,
    bounds: &str,
    label: &str,
    items: Vec<El>,
    dismiss: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let is_dark = dark();
    let t = tokens(is_dark);
    let body = col()
        .key("mission-toolbar-more-menu")
        .role("menu")
        .label(label)
        .focus_group()
        .focusable(true)
        .tab_index(-1)
        .focus_return(anchor)
        .modal_tx(true, dismiss)
        .min_w(OVERFLOW_MENU_MIN_WIDTH)
        .py(t.space(Space::Xxs).px())
        .fill(t.color("surface-overlay"))
        .border(1.0, t.color("border-base"))
        .border_layout()
        .children(items);
    let k = kit(is_dark);
    let body = k.elevate(body, &k.elevation.floating);
    rune_kit::popover::anchored(
        &k,
        body,
        anchor,
        rune_kit::Placement::BottomEnd,
        t.popover_gap(),
    )
    .anchored_in(bounds)
}

/// Single menu item inside the Missions `…` More actions popover.
pub fn overflow_menu_item<S: 'static>(
    key: &'static str,
    glyph: &'static Icon,
    label: &str,
    help: Option<&str>,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(dark());
    let fg = if disabled {
        t.color("text-muted")
    } else {
        t.color("text-primary")
    };
    let icon_fg = if disabled {
        t.color("text-muted")
    } else {
        t.color("text-secondary")
    };
    let mut item = row()
        .key(key)
        .full_width()
        .min_h(28.0)
        .center_y()
        .px(t.space(Space::Sm).px())
        .py(t.space(Space::Xxs).px())
        .gap(t.space(Space::Xs).px())
        .role("menuitem")
        .label(label)
        .aria_disabled(disabled)
        .focusable(true)
        .child(icon(glyph, TOOLBAR_ICON_SIZE).color(icon_fg).a11y_hidden())
        .child(
            text(label)
                .text_role(TextRole::Small)
                .color(fg)
                .truncate()
                .remaining()
                .min_w(0.0),
        );
    if let Some(tip) = help {
        item = item.help(tip).description(tip);
    }
    if disabled {
        return item.opacity(0.45);
    }
    let action = Rc::new(press);
    let on_press = action.clone();
    item.hover(t.color("menu-item-hover-bg"))
        .focus_highlight(t.color("menu-item-hover-bg"))
        .on_press_tx(move |s, tx| on_press(s, tx))
        .on_key(layout::enter_action(action))
}

/// Horizontal wrapper for the live selection toolbar in the header.
pub fn selection_toolbar(toolbar_label: &str) -> El {
    row()
        .center_y()
        .gap(2.0)
        .role("toolbar")
        .label(toolbar_label)
}

pub fn action_bar() -> El {
    let t = tokens(dark());
    row()
        .full_width()
        .min_w(0.0)
        .flex_wrap()
        .center_y()
        .gap(t.space(Space::Xs).px())
}

/// Compact icon+label Mission lifecycle / briefing action button.
pub fn action_button<S: 'static>(
    glyph: &'static Icon,
    label: &str,
    tone: ActionTone,
    disabled: bool,
    focusable_when_disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let variant = match tone {
        ActionTone::Primary => ButtonVariant::Submit,
        ActionTone::Neutral => ButtonVariant::Neutral,
        ActionTone::Danger => ButtonVariant::Danger,
        ActionTone::Ghost => ButtonVariant::Ghost,
    };
    let k = kit(dark());
    if disabled && focusable_when_disabled {
        let btn = Button::new(label)
            .variant(variant)
            .control_size(ControlSize::Small)
            .icon(glyph)
            .disabled(true)
            .build(&k);
        return btn.focusable(true);
    }
    let action = Rc::new(press);
    let on_press = action.clone();
    let btn = Button::new(label)
        .variant(variant)
        .control_size(ControlSize::Small)
        .icon(glyph)
        .disabled(disabled)
        .on_press_tx(move |s, tx| on_press(s, tx))
        .build(&k);
    if disabled {
        btn
    } else {
        btn.on_key(layout::enter_action(action))
    }
}

/// Compact Missions filter field height matching Solid `.mission-picker-search`
/// (`--control-height-sm`, rising to `--touch-target-size` on coarse pointers).
pub fn search_field_height(touch: bool) -> f32 {
    tokens(dark())
        .length(if touch {
            Length::TouchTarget
        } else {
            Length::ControlSmall
        })
        .px()
}
