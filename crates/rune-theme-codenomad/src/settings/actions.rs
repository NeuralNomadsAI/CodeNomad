use super::{blend, icons, legacy_scale};
use crate::{
    Space, TextRole,
    layout::{self, Layout},
    tokens,
};
use rune::{El, el, row, text};

pub fn text_link_button<S: 'static>(
    label: &str,
    disabled: bool,
    press: impl Fn(&mut S, &mut rune::Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let kit = &*crate::kit(dark);
    let action = std::rc::Rc::new(press);
    let click = action.clone();
    let mut btn = el()
        .role("button")
        .label(label)
        .disabled(disabled)
        .focusable(!disabled)
        .px(2.0)
        .py(4.0)
        .child(
            text(label)
                .text_role(TextRole::Body)
                .color(if disabled {
                    t.color("text-muted")
                } else {
                    t.color("accent-primary")
                })
                .a11y_hidden(),
        );
    if !disabled {
        btn = btn
            .hover(t.color("surface-hover-overlay"))
            .on_press_tx(move |s, tx| click(s, tx))
            .on_key(layout::enter_action(action));
    }
    btn.focus_ring(2.0, 2.0, kit.c.border_focus)
}

fn discreet_info_button<S: 'static>(
    label: &str,
    help: &str,
    open: Option<bool>,
    press: impl Fn(&mut S, &mut rune::Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let side = if layout::touch_controls() {
        t.length(crate::Length::TouchTarget).px()
    } else {
        20.0
    };
    let glyph = text("ⓘ").text_role(TextRole::Small).a11y_hidden();
    let press: crate::primitives::TxAction<S> = std::rc::Rc::new(press);
    // Info buttons reveal help only on click: an Action with no hover tooltip, whose text shows
    // while pinned (`info_tip`) or whose press opens a help page (`info_link`).
    let btn = crate::icon_button::IconButton::action(&crate::icons::INFO, label)
        .custom_glyph(glyph)
        .no_help()
        .description(help)
        .size(side)
        .activate_on_space(false)
        .on_press_rc(press.clone())
        .build();
    match open {
        Some(true) => pinned_info(btn, help, press),
        Some(false) => btn.expanded(false),
        None => btn,
    }
}

/// Shows an "i" button's pinned tip. It closes (`toggle`) on Escape or when focus moves
/// elsewhere, a click outside included.
pub(crate) fn pinned_info<S: 'static>(
    btn: El,
    help: &str,
    toggle: crate::primitives::TxAction<S>,
) -> El {
    let enter = layout::enter_action(toggle.clone());
    let escape = toggle.clone();
    btn.expanded(true)
        .help(help)
        .help_open(true)
        .on_key(move |s: &mut S, event, tx| {
            if event.key == rune::Key::Escape {
                escape(s, tx);
                return true;
            }
            enter(s, event, tx)
        })
        .on_focus_change(move |s: &mut S, focused, tx| {
            if !focused {
                toggle(s, tx);
            }
        })
}

pub fn info_link<S: 'static>(help: &str, open: impl Fn(&mut S, &mut rune::Tx) + 'static) -> El {
    discreet_info_button(help, help, None, open)
}

pub fn info_tip<S: 'static>(
    label: &str,
    help: &str,
    open: bool,
    toggle: impl Fn(&mut S) + 'static,
) -> El {
    if crate::status_panel::overlays::in_status() {
        let paragraphs: Vec<_> = std::iter::once((label, ""))
            .chain(help.lines().map(|line| ("", line)))
            .collect();
        return crate::status_panel::info_tip(label, &paragraphs, open, toggle);
    }
    discreet_info_button(label, help, Some(open), move |s, _| toggle(s))
}

pub fn setting_switch<S: 'static>(
    label: &str,
    checked: bool,
    disabled: bool,
    toggle: impl Fn(&mut S) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let kit = &*crate::kit(dark);
    let accent = t.color("accent-primary");
    let surface = t.color("surface-secondary");
    let track_fill = if checked {
        blend(accent, surface, if dark { 0.45 } else { 0.48 })
    } else {
        blend(
            t.color("text-muted"),
            surface,
            if dark { 0.34 } else { 0.28 },
        )
    };
    let thumb_fill = if checked {
        accent
    } else if dark {
        t.color("text-primary")
    } else {
        t.color("surface-base")
    };
    let mut thumb = el()
        .size(16.0, 16.0)
        .radius(8.0)
        .fill(thumb_fill)
        .a11y_hidden();
    if !checked {
        thumb = thumb.border(1.0, t.color("border-base"));
    }
    let track = el()
        .w(26.0)
        .h(10.0)
        .radius(5.0)
        .fill(track_fill)
        .a11y_hidden();
    let thumb_slot = row()
        .w(40.0)
        .h(24.0)
        .px(4.0)
        .center_y()
        .justify_end()
        .a11y_hidden();
    let thumb_overlay = if checked {
        thumb_slot.child(thumb)
    } else {
        row()
            .w(40.0)
            .h(24.0)
            .px(4.0)
            .center_y()
            .justify_start()
            .a11y_hidden()
            .child(thumb)
    };
    let mut sw = el()
        .role("switch")
        .label(label)
        .checked(checked)
        .disabled(disabled)
        .focusable(!disabled)
        .w(40.0)
        .h(24.0)
        .cursor(if disabled {
            rune::Cursor::Default
        } else {
            rune::Cursor::Pointer
        })
        .child(el().w(40.0).h(24.0).center().a11y_hidden().child(track))
        .child(thumb_overlay.absolute(0.0, 0.0))
        .motion(rune::Spring::NONE);
    if disabled {
        sw = sw.opacity(0.5);
    } else {
        let toggle = std::rc::Rc::new(toggle);
        let press = toggle.clone();
        sw = sw.on_press(move |s| press(s)).on_key(move |s, event, tx| {
            if event.mods != rune::Mods::default() {
                return false;
            }
            match event.key {
                rune::Key::Enter => {
                    if !tx.key_repeat() {
                        toggle(s);
                    }
                    true
                }
                rune::Key::Text(ref ch) if ch == " " => {
                    if !tx.key_repeat() {
                        toggle(s);
                    }
                    true
                }
                _ => false,
            }
        });
    }
    sw.focus_ring(2.0, 2.0, kit.c.border_focus)
}

#[derive(Clone, Copy)]
pub enum ActionIcon {
    Link,
    Unplug,
}

fn action_label(
    label: &str,
    icon: Option<ActionIcon>,
    style: rune::TextStyle,
    ink: rune::Color,
) -> El {
    let text = text(label).font(style).color(ink);
    if let Some(icon) = icon {
        let icon = match icon {
            ActionIcon::Link => &icons::LINK_2,
            ActionIcon::Unplug => &icons::UNPLUG,
        };
        row()
            .center()
            .separate(Space::Xs)
            .child(rune::icon(icon, 16.0).color(ink))
            .child(text)
            .a11y_hidden()
    } else {
        text.a11y_hidden()
    }
}

pub fn primary_action_icon<S: 'static>(
    label: &str,
    icon: ActionIcon,
    disabled: bool,
    press: impl Fn(&mut S) + 'static,
) -> El {
    primary_action_with_icon(label, Some(icon), disabled, move |s, _| press(s))
}

pub fn primary_action<S: 'static>(
    label: &str,
    disabled: bool,
    press: impl Fn(&mut S) + 'static,
) -> El {
    primary_action_tx(label, disabled, move |s, _| press(s))
}

pub fn primary_action_tx<S: 'static>(
    label: &str,
    disabled: bool,
    press: impl Fn(&mut S, &mut rune::Tx) + 'static,
) -> El {
    primary_action_with_icon(label, None, disabled, press)
}

fn primary_action_with_icon<S: 'static>(
    label: &str,
    icon: Option<ActionIcon>,
    disabled: bool,
    press: impl Fn(&mut S, &mut rune::Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let kit = &*crate::kit(dark);
    let action = std::rc::Rc::new(press);
    let click = action.clone();
    let accent = t.color("accent-primary");
    let (style, min_h, px) = if legacy_scale() {
        (
            rune::TextStyle::new(14.0, t.number("font-weight-medium").px()).lh(20.0),
            34.0,
            14.0,
        )
    } else {
        (
            rune::TextStyle::new(
                t.number("font-size-base").px(),
                t.number("font-weight-medium").px(),
            )
            .lh(18.0),
            30.0,
            12.0,
        )
    };
    let mut btn = el()
        .role("button")
        .label(label)
        .disabled(disabled)
        .focusable(!disabled)
        .min_h(min_h)
        .px(px)
        .center()
        .fill(accent)
        .border(1.0, accent)
        .motion(rune::Spring::NONE)
        .child(action_label(label, icon, style, t.color("text-on-accent")));
    if disabled {
        btn = btn.opacity(0.5);
    } else {
        btn = btn
            .hover(t.color("accent-hover"))
            .on_press_tx(move |s, tx| click(s, tx))
            .on_key(move |s, event, tx| {
                if event.mods != rune::Mods::default() {
                    return false;
                }
                match event.key {
                    rune::Key::Enter => {
                        if !tx.key_repeat() {
                            action(s, tx);
                        }
                        true
                    }
                    rune::Key::Text(ref ch) if ch == " " => {
                        if !tx.key_repeat() {
                            action(s, tx);
                        }
                        true
                    }
                    _ => false,
                }
            });
    }
    btn.focus_ring(2.0, 2.0, kit.c.border_focus)
}

/// Secondary action button for settings rows: 14px medium weight (500) and primary ink on the
/// bordered control surface, matching Solid's `.selector-button.selector-button-secondary`.
pub fn secondary_action_icon<S: 'static>(
    label: &str,
    icon: ActionIcon,
    disabled: bool,
    press: impl Fn(&mut S) + 'static,
) -> El {
    secondary_action_with_icon(label, Some(icon), disabled, move |s, _| press(s))
}

pub fn secondary_action<S: 'static>(
    label: &str,
    disabled: bool,
    press: impl Fn(&mut S) + 'static,
) -> El {
    secondary_action_tx(label, disabled, move |s, _| press(s))
}

pub fn secondary_action_tx<S: 'static>(
    label: &str,
    disabled: bool,
    press: impl Fn(&mut S, &mut rune::Tx) + 'static,
) -> El {
    secondary_action_with_icon(label, None, disabled, press)
}

fn secondary_action_with_icon<S: 'static>(
    label: &str,
    icon: Option<ActionIcon>,
    disabled: bool,
    press: impl Fn(&mut S, &mut rune::Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let kit = &*crate::kit(dark);
    let action = std::rc::Rc::new(press);
    let click = action.clone();
    let (style, min_h, px) = if legacy_scale() {
        (
            rune::TextStyle::new(14.0, t.number("font-weight-medium").px()).lh(20.0),
            34.0,
            14.0,
        )
    } else {
        (
            rune::TextStyle::new(
                t.number("font-size-base").px(),
                t.number("font-weight-medium").px(),
            )
            .lh(18.0),
            30.0,
            12.0,
        )
    };
    let ink = if disabled {
        t.color("text-muted")
    } else {
        t.color("text-primary")
    };
    let mut btn = el()
        .role("button")
        .label(label)
        .disabled(disabled)
        .focusable(!disabled)
        .min_h(min_h)
        .px(px)
        .center()
        .fill(t.color("surface-control"))
        .border(1.0, t.color("border-base"))
        .motion(rune::Spring::NONE)
        .child(action_label(label, icon, style, ink));
    if disabled {
        btn = btn.opacity(0.55);
    } else {
        btn = btn
            .hover(t.color("surface-hover"))
            .on_press_tx(move |s, tx| click(s, tx))
            .on_key(move |s, event, tx| {
                if event.mods != rune::Mods::default() {
                    return false;
                }
                match event.key {
                    rune::Key::Enter => {
                        if !tx.key_repeat() {
                            action(s, tx);
                        }
                        true
                    }
                    rune::Key::Text(ref ch) if ch == " " => {
                        if !tx.key_repeat() {
                            action(s, tx);
                        }
                        true
                    }
                    _ => false,
                }
            });
    }
    btn.focus_ring(2.0, 2.0, kit.c.border_focus)
}

/// Secondary action button with a leading icon (for Voice test dictation / test playback).
pub fn icon_label_action<S: 'static>(
    icon_kind: &str,
    label: &str,
    disabled: bool,
    press: impl Fn(&mut S, &mut rune::Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let kit = &*crate::kit(dark);
    let glyph: &'static rune::Icon = match icon_kind {
        "mic" => &icons::MIC,
        "volume" => &icons::VOLUME_2,
        "back" => &icons::ARROW_LEFT,
        _ => &icons::INFO,
    };
    let action = std::rc::Rc::new(press);
    let click = action.clone();
    let style = rune::TextStyle::new(14.0, t.number("font-weight-medium").px()).lh(20.0);
    let ink = if disabled {
        t.color("text-muted")
    } else {
        t.color("text-primary")
    };
    let mut glyph_el = rune::icon(glyph, 14.0).color(ink).a11y_hidden();
    if icon_kind == "back" {
        glyph_el = glyph_el.mirror_in_rtl();
    }
    let mut btn = row()
        .role("button")
        .label(label)
        .disabled(disabled)
        .focusable(!disabled)
        .min_h(34.0)
        .px(12.0)
        .center_y()
        .separate(Space::Xs)
        .fill(t.color("surface-control"))
        .border(1.0, t.color("border-base"))
        .motion(rune::Spring::NONE)
        .child(glyph_el)
        .child(text(label).font(style).color(ink).a11y_hidden());
    if disabled {
        btn = btn.opacity(0.55);
    } else {
        btn = btn
            .hover(t.color("surface-hover"))
            .on_press_tx(move |s, tx| click(s, tx))
            .on_key(move |s, event, tx| {
                if event.mods != rune::Mods::default() {
                    return false;
                }
                match event.key {
                    rune::Key::Enter => {
                        if !tx.key_repeat() {
                            action(s, tx);
                        }
                        true
                    }
                    rune::Key::Text(ref ch) if ch == " " => {
                        if !tx.key_repeat() {
                            action(s, tx);
                        }
                        true
                    }
                    _ => false,
                }
            });
    }
    btn.focus_ring(2.0, 2.0, kit.c.border_focus)
}
