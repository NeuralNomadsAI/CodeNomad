use super::{COMPACT_ICON_BTN, DETACH_WINDOW, DOCK_BACK, SETTINGS_2};
use crate::{
    Length, Space,
    icon_button::{IconButton, ToggleAria},
    layout::{self, Layout, enter_action},
    tokens,
};
use rune::{El, Icon, TextStyle, Tx, col, row, text};
use rune_kit::ControlSize;
use std::rc::Rc;

/// Right-panel customize trigger (`.icon-toggle` button with Settings2 sliders icon).
pub fn customize_trigger<S: 'static>(
    label: &str,
    open: bool,
    touch: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    IconButton::toggle(&SETTINGS_2, label, open)
        .toggle_aria(ToggleAria::Expanded)
        .control_size(if touch {
            ControlSize::Large
        } else {
            ControlSize::Regular
        })
        .key("right-panel-customize-toggle")
        .on_press_tx(press)
        .build()
}

/// Detach active right-panel extension to a floating secondary window.
pub fn detach_trigger<S: 'static>(
    label: &str,
    touch: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    IconButton::action(&DETACH_WINDOW, label)
        .control_size(if touch {
            ControlSize::Large
        } else {
            ControlSize::Regular
        })
        .key("right-panel-detach-toggle")
        .on_press_tx(press)
        .build()
}

/// Reattach a floating extension window back to the main window's right panel.
pub fn reattach_trigger<S: 'static>(label: &str, press: impl Fn(&mut S, &mut Tx) + 'static) -> El {
    IconButton::action(&DOCK_BACK, label)
        .control_size(ControlSize::Regular)
        .key("detached-panel-reattach")
        .on_press_tx(press)
        .build()
}

/// Shell chrome for a detached floating right-panel extension window.
pub fn detached_panel_window(title: &str, reattach_btn: El, body: El) -> El {
    let t = tokens(layout::dark());
    let border = t.metric("tabActive", "borderBottomWidth").px();
    let edge = t.color("tab-border");
    col()
        .full_width()
        .full_height()
        .reading_surface()
        .child(
            row()
                .w_full()
                .h(t.length(Length::PanelHeader).px())
                .px(t.space(Space::Sm).px())
                .gap(t.space(Space::Sm).px())
                .items_center()
                .fill(t.color("surface-shade-light"))
                .border_sides([0.0, 0.0, border, 0.0], edge)
                .border_layout()
                .child(
                    text(title)
                        .font(customize_font("font-weight-semibold"))
                        .color(t.color("text-primary"))
                        .truncate()
                        .grow(1.0)
                        .min_w(0.0),
                )
                .child(reattach_btn),
        )
        .child(body.remaining())
}

/// Right-panel header bar with the customize icon button positioned to the left of the tabs.
pub fn right_panel_header(left: bool, right: bool, touch: bool, customize: El, tabs: El) -> El {
    right_panel_header_with_action(left, right, touch, customize, tabs, None)
}

/// Right-panel header bar with optional trailing action (such as detaching an extension tab).
pub fn right_panel_header_with_action(
    left: bool,
    right: bool,
    touch: bool,
    customize: El,
    tabs: El,
    trailing_action: Option<El>,
) -> El {
    let t = tokens(layout::dark());
    let control = t
        .length(if touch {
            Length::TouchCompact
        } else {
            Length::IconButton
        })
        .px();
    let inset = |reserve| {
        if reserve {
            t.space(Space::Xs).px() + control + t.space(Space::Sm).px()
        } else {
            t.space(Space::Sm).px()
        }
    };
    let action_h = t.number("panel-header-action-center").px() * 2.0;
    let border = t.metric("tabActive", "borderBottomWidth").px();
    let edge = t.color("tab-border");
    row()
        .w_full()
        .h(t.length(Length::PanelHeader).px())
        .items_end()
        .fill(t.color("surface-shade-light"))
        .child(
            col()
                .h_full()
                .pl(inset(left))
                .pr(t.space(Space::Xs).px())
                .border_sides([0.0, 0.0, border, 0.0], edge)
                .border_layout()
                .child(row().h(action_h).items_center().child(customize)),
        )
        .child(tabs)
        .child(
            row()
                .grow(1.0)
                .min_w(inset(right))
                .h_full()
                .pr(inset(right))
                .justify_end()
                .items_center()
                .border_sides([0.0, 0.0, border, 0.0], edge)
                .border_layout()
                .children(trailing_action.map(|btn| {
                    row()
                        .key("right-panel-header-trailing")
                        .h(action_h)
                        .items_center()
                        .child(btn)
                })),
        )
}

/// Width of Solid's `.right-panel-customization-popover` (`18rem`).
const CUSTOMIZE_WIDTH: f32 = 288.0;
/// Solid's `.right-panel-customization-row-indent` (`1.5rem`).
const CUSTOMIZE_INDENT: f32 = 24.0;

pub(super) static DISCLOSURE_CLOSED: Icon = Icon {
    name: "disclosure-closed",
    view: 24.0,
    body: r#"<path fill="currentColor" d="M8 5l11 7-11 7z"/>"#,
};

pub(super) static FILE_ARCHIVE: Icon = Icon {
    name: "lucide-file-archive",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M10 12v-1"/><path d="M10 18v-2"/><path d="M10 7V6"/><path d="M14 2v4a2 2 0 0 0 2 2h4"/><path d="M15.5 22H18a2 2 0 0 0 2-2V7l-5-5H6a2 2 0 0 0-2 2v16a2 2 0 0 0 .274 1.01"/><circle cx="10" cy="20" r="2"/></g>"#,
};

/// A press handler shared by a button and its Enter key.
pub type Press<S> = Rc<dyn Fn(&mut S, &mut Tx)>;
/// An offered action: its label, whether it is disabled, and what it does.
pub type Offer<'a, S> = (&'a str, bool, Press<S>);
/// Moves a row one step up (-1) or down (1).
pub type Move<S> = Rc<dyn Fn(&mut S, i8, &mut Tx)>;

/// The popover's own text: Solid's `.right-panel-customization-label` (`0.75rem`).
pub(super) fn customize_font(weight: &str) -> TextStyle {
    TextStyle::new(12.0, tokens(layout::dark()).number(weight).px())
}

pub(super) fn customize_text(label: &str) -> El {
    text(label)
        .font(customize_font("font-weight-regular"))
        .color(tokens(layout::dark()).color("text-primary"))
        .truncate()
        .shrink()
        .min_w(0.0)
}

/// A paragraph of the Extensions section: it wraps to the popover's width.
pub(super) fn customize_paragraph(message: &str, color: &str) -> El {
    text(message)
        .font(customize_font("font-weight-regular"))
        .color(tokens(layout::dark()).color(color))
        .wrap()
        .w_full()
        .min_w(0.0)
}

/// The app's own checkbox, as in Settings, rather than the browser's that Solid shows here.
pub(super) fn customize_check(checked: bool) -> El {
    crate::settings::checkbox_box(checked, false).a11y_hidden()
}

/// Solid's `.window-action`: a small bordered text button.
pub(super) fn customize_action<S: 'static>(
    key: &str,
    label: &str,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let action = Rc::new(press);
    let on_press = action.clone();
    let button = row()
        .key(key)
        .min_h(COMPACT_ICON_BTN)
        .center()
        .px(t.space(Space::Sm).px())
        .role("button")
        .label(label)
        .disabled(disabled)
        .focusable(!disabled)
        .border(1.0, t.color("border-base"))
        .border_layout()
        .child(
            text(label)
                .font(TextStyle::new(
                    t.number("font-size-xs").px(),
                    t.number("font-weight-medium").px(),
                ))
                .color(t.color("text-secondary")),
        );
    if disabled {
        return button.opacity(0.5);
    }
    button
        .hover(t.color("surface-hover"))
        .focus_ring(1.0, -1.0, t.color("focus-ring-color"))
        .on_press_tx(move |s, tx| on_press(s, tx))
        .on_key(enter_action(action))
}

/// Floating popover for right-panel tabs and Status sections customization, following
/// Solid's `RightPanelCustomizationPopover`: the tab rows, Reset, then the Extensions section.
/// `panel_width` is the right panel's: the popover is `min(18rem, 100% - 1rem)` wide, and it
/// scrolls once it would pass the panel's bottom edge.
pub fn customization_popover<S: 'static>(
    title: &str,
    panel_width: f32,
    rows: impl IntoIterator<Item = El>,
    reset_label: &str,
    on_reset: impl Fn(&mut S, &mut Tx) + 'static,
    on_dismiss: impl Fn(&mut S, &mut Tx) + 'static,
    extensions: impl IntoIterator<Item = El>,
) -> El {
    let t = tokens(layout::dark());
    let sm = t.space(Space::Sm).px();
    let reset = Rc::new(on_reset);
    let reset_press = reset.clone();
    let reset_btn = row()
        .key("right-panel-customize-reset")
        .w_full()
        .center()
        .mt(sm)
        .px(sm)
        .py(t.space(Space::Xs).px())
        .role("button")
        .label(reset_label)
        .focusable(true)
        .border(1.0, t.color("border-base"))
        .border_layout()
        .hover(t.color("surface-hover"))
        .focus_ring(1.0, -1.0, t.color("focus-ring-color"))
        .on_press_tx(move |s, tx| reset_press(s, tx))
        .on_key(enter_action(reset))
        .child(
            text(reset_label)
                .font(customize_font("font-weight-medium"))
                .color(t.color("text-secondary")),
        );
    let popover = col()
        .key("right-panel-customization-popover")
        .role("dialog")
        .label(title)
        .focusable(true)
        .tab_index(-1)
        .focus_return("right-panel-customize-toggle")
        .modal_tx(true, on_dismiss)
        .w_full()
        .shrink()
        .min_h(0.0)
        .scroll(rune::ScrollSpec {
            stick_bottom: false,
        })
        .raise()
        .fill(t.color("surface-overlay"))
        .border(1.0, t.color("border-base"))
        .border_layout()
        .pad(Space::Sm)
        .on_mount(|_: &mut S, tx| {
            tx.focus("right-panel-customization-popover", tx.focus_visible());
        })
        .on_background_press_tx(|_: &mut S, tx| tx.live_only())
        .child(
            col()
                .key("right-panel-customization-grid")
                .w_full()
                .gap(sm)
                .children(rows),
        )
        .child(reset_btn)
        .children(extensions)
        .instant_changes();
    // Anchor directly below the customize trigger on the shared header action line (44 px),
    // matching Solid `.right-panel-customization-popover`, and shrink to scroll before the bottom edge.
    let top = t.number("panel-header-action-center").px()
        + t.length(Length::IconButton).px() / 2.0
        + t.popover_gap();
    col()
        .pin(Some(sm), Some(top), None, Some(sm))
        .w(CUSTOMIZE_WIDTH.min(panel_width - 2.0 * sm).max(0.0))
        .child(popover)
}

fn touch_reorder_controls<S: 'static>(
    key_prefix: &str,
    label: &str,
    is_section: bool,
    on_move: &Move<S>,
) -> El {
    let locale = crate::catalogue::render_locale(|| "en");
    let up_key = if is_section {
        "instanceShell.rightPanel.customize.moveStatusSectionUp"
    } else {
        "instanceShell.rightPanel.customize.moveTabUp"
    };
    let down_key = if is_section {
        "instanceShell.rightPanel.customize.moveStatusSectionDown"
    } else {
        "instanceShell.rightPanel.customize.moveTabDown"
    };
    let up_label = crate::catalogue::format(locale, up_key, &[("label", label)]);
    let down_label = crate::catalogue::format(locale, down_key, &[("label", label)]);
    let side = tokens(layout::dark()).length(Length::TouchTarget).px();
    let move_up = on_move.clone();
    let move_down = on_move.clone();
    row()
        .key(format!("{key_prefix}-reorder"))
        .items_center()
        .gap(tokens(layout::dark()).space(Space::Xxs).px())
        .child(
            IconButton::action(&super::ARROW_UP, up_label)
                .key(format!("{key_prefix}-move-up"))
                .size(side)
                .icon_size(14.0)
                .activate_on_space(false)
                .on_press_tx(move |s, tx| move_up(s, -1, tx))
                .build(),
        )
        .child(
            IconButton::action(&super::ARROW_DOWN, down_label)
                .key(format!("{key_prefix}-move-down"))
                .size(side)
                .icon_size(14.0)
                .activate_on_space(false)
                .on_press_tx(move |s, tx| move_down(s, 1, tx))
                .build(),
        )
}

/// Parent "Status" row in customization popover with expand chevron.
pub fn customization_status_parent_row<S: 'static>(
    label: &str,
    expanded: bool,
    toggle: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    customization_status_parent_row_movable(label, expanded, toggle, None)
}

/// Parent "Status" row in customization popover with optional keyboard (`ArrowUp`/`ArrowDown`) and
/// touch reorder controls.
pub fn customization_status_parent_row_movable<S: 'static>(
    label: &str,
    expanded: bool,
    toggle: impl Fn(&mut S, &mut Tx) + 'static,
    on_move: Option<Move<S>>,
) -> El {
    let t = tokens(layout::dark());
    let chev = crate::disclosure::chevron_rtl(expanded, 14.0).color(t.color("text-muted"));
    let action = Rc::new(toggle);
    let on_press = action.clone();
    let move_key = on_move.clone();
    let mut trigger = row()
        .key("right-panel-customize-status-group")
        .grow(1.0)
        .min_w(0.0)
        .items_center()
        .gap(t.space(Space::Sm).px())
        .py(t.space(Space::Xs).px())
        .role("button")
        .label(label)
        .expanded(expanded)
        .focusable(true)
        .focus_ring(1.0, 2.0, t.color("focus-ring-color"))
        .on_press_tx(move |s, tx| on_press(s, tx))
        .on_key(move |s: &mut S, event, tx| {
            if event.mods == rune::Mods::default() {
                let step = match event.key {
                    rune::Key::Up => -1,
                    rune::Key::Down => 1,
                    _ => 0,
                };
                if step != 0 {
                    if let Some(on_move) = &move_key {
                        on_move(s, step, tx);
                        return true;
                    }
                    return false;
                }
            }
            enter_action(action.clone())(s, event, tx)
        })
        .child(chev)
        .child(customize_text(label));
    if on_move.is_some() {
        trigger = trigger.shortcut_hint("ArrowUp ArrowDown");
    }
    if let Some(on_move) = on_move
        && layout::touch_controls()
    {
        return row()
            .key("right-panel-customize-status-group-row")
            .w_full()
            .items_center()
            .gap(t.space(Space::Xs).px())
            .child(trigger)
            .child(touch_reorder_controls(
                "customize-tab-status",
                label,
                false,
                &on_move,
            ));
    }
    trigger.w_full()
}

/// Checkbox row in customization popover, for a tab or an indented Status section.
/// `locked` keeps the box checked while the row stays focusable; `on_move` reorders the row with
/// the Up and Down keys (and inline Up/Down buttons in touch mode).
#[allow(clippy::too_many_arguments)]
pub fn customization_item_row<S: 'static>(
    key: String,
    label: &str,
    checked: bool,
    locked: bool,
    disabled: bool,
    indented: bool,
    on_toggle: impl Fn(&mut S, &mut Tx) + 'static,
    on_move: Option<Move<S>>,
) -> El {
    let t = tokens(layout::dark());
    let key_for_touch = key.clone();
    let item = row()
        .key(key)
        .w_full()
        .items_center()
        .gap(t.space(Space::Sm).px())
        .py(t.space(Space::Xs).px())
        .pl(if indented { CUSTOMIZE_INDENT } else { 0.0 })
        .role("checkbox")
        .checked(checked)
        .label(label)
        .disabled(disabled)
        .focusable(!disabled)
        .child(customize_check(checked))
        .child(customize_text(label));
    if disabled {
        return item.opacity(0.55);
    }
    // A locked box cannot be unchecked, yet it keeps the focus: its row still moves.
    let mut item = item.aria_disabled(locked);
    if on_move.is_some() {
        item = item.shortcut_hint("ArrowUp ArrowDown");
    }
    let touch_move = on_move.clone();
    let toggle = Rc::new(on_toggle);
    let press = toggle.clone();
    let trigger = item
        .focus_ring(1.0, 2.0, t.color("focus-ring-color"))
        .on_press_tx(move |s, tx| {
            if !locked {
                press(s, tx);
            }
        })
        .on_key(move |s: &mut S, key, tx| {
            if key.mods != rune::Mods::default() {
                return false;
            }
            let step = match key.key {
                rune::Key::Up => -1,
                rune::Key::Down => 1,
                _ => 0,
            };
            if step != 0 {
                let Some(on_move) = &on_move else {
                    return false;
                };
                on_move(s, step, tx);
                return true;
            }
            let activate =
                key.key == rune::Key::Enter || matches!(&key.key, rune::Key::Text(ch) if ch == " ");
            if !activate {
                return false;
            }
            if !locked && !tx.key_repeat() {
                toggle(s, tx);
            }
            true
        });
    if let Some(on_move) = touch_move
        && layout::touch_controls()
    {
        return row()
            .key(format!("{key_for_touch}-row"))
            .w_full()
            .items_center()
            .gap(t.space(Space::Xs).px())
            .child(trigger.grow(1.0).min_w(0.0))
            .child(touch_reorder_controls(
                &key_for_touch,
                label,
                indented,
                &on_move,
            ));
    }
    trigger
}

/// Solid's `.panel-extension-divider` between Reset and the Extensions section.
pub fn customization_divider() -> El {
    let t = tokens(layout::dark());
    row()
        .key("right-panel-customize-divider")
        .w_full()
        .min_h(1.0)
        .max_h(1.0)
        .my(t.space(Space::Sm).px())
        .fill(t.color("border-divider"))
        .a11y_hidden()
}

/// The Extensions section's summary line, a native disclosure in Solid.
pub fn customization_disclosure<S: 'static>(
    label: &str,
    expanded: bool,
    toggle: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let marker = crate::disclosure::glyph(&DISCLOSURE_CLOSED, expanded, 10.0, true)
        .color(t.color("text-primary"));
    let action = Rc::new(toggle);
    let on_press = action.clone();
    row()
        .key("right-panel-customize-extensions")
        .w_full()
        .items_center()
        .gap(t.space(Space::Xs).px())
        .py(t.space(Space::Xs).px())
        .role("button")
        .label(label)
        .expanded(expanded)
        .focusable(true)
        .focus_ring(1.0, 2.0, t.color("focus-ring-color"))
        .on_press_tx(move |s, tx| on_press(s, tx))
        .on_key(enter_action(action))
        .child(marker)
        .child(customize_text(label))
}
