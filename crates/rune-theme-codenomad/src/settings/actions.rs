use super::{blend, icons, legacy_scale};
use crate::{
    TextRole,
    button::{Button, ButtonVariant, ControlSize},
    layout, tokens,
};
use rune::{El, el, row, text};

pub fn text_link_button<S: 'static>(
    label: &str,
    disabled: bool,
    press: impl Fn(&mut S, &mut rune::Tx) + 'static,
) -> El {
    Button::link(label)
        .disabled(disabled)
        .on_press_tx(press)
        .build()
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
    use crate::icon_button::IconButton;
    let button = match open {
        Some(open) => IconButton::disclosure(&crate::icons::INFO, label, open).neutral_treatment(),
        None => IconButton::action(&crate::icons::INFO, label),
    };
    let btn = button
        .custom_glyph(glyph)
        .no_help()
        .description(help)
        .size(side)
        .activate_on_space(false)
        .on_press_rc(press.clone())
        .build();
    match open {
        Some(true) => pinned_info(btn, help, press),
        _ => btn,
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
    btn.help(help)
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

fn action_size() -> ControlSize {
    if legacy_scale() {
        ControlSize::Large
    } else {
        ControlSize::Regular
    }
}

fn build_settings_action<S: 'static>(
    label: &str,
    variant: ButtonVariant,
    icon: Option<ActionIcon>,
    disabled: bool,
    press: impl Fn(&mut S, &mut rune::Tx) + 'static,
) -> El {
    let mut btn = Button::new(label, variant)
        .control_size(action_size())
        .disabled(disabled)
        .on_press_tx(press);
    if let Some(icon) = icon {
        let glyph = match icon {
            ActionIcon::Link => &icons::LINK_2,
            ActionIcon::Unplug => &icons::UNPLUG,
        };
        btn = btn.icon(glyph);
    }
    btn.build()
}

pub fn primary_action_icon<S: 'static>(
    label: &str,
    icon: ActionIcon,
    disabled: bool,
    press: impl Fn(&mut S) + 'static,
) -> El {
    build_settings_action(
        label,
        ButtonVariant::Primary,
        Some(icon),
        disabled,
        move |s, _| press(s),
    )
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
    build_settings_action(label, ButtonVariant::Primary, None, disabled, press)
}

/// Secondary action button for settings rows, delegated to the shared themed Button matrix.
pub fn secondary_action_icon<S: 'static>(
    label: &str,
    icon: ActionIcon,
    disabled: bool,
    press: impl Fn(&mut S) + 'static,
) -> El {
    build_settings_action(
        label,
        ButtonVariant::Secondary,
        Some(icon),
        disabled,
        move |s, _| press(s),
    )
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
    build_settings_action(label, ButtonVariant::Secondary, None, disabled, press)
}

/// Secondary action button with a leading icon (for Voice test dictation / test playback).
pub fn icon_label_action<S: 'static>(
    icon_kind: &str,
    label: &str,
    disabled: bool,
    press: impl Fn(&mut S, &mut rune::Tx) + 'static,
) -> El {
    let glyph: &'static rune::Icon = match icon_kind {
        "mic" => &icons::MIC,
        "volume" => &icons::VOLUME_2,
        "back" => &icons::ARROW_LEFT,
        _ => &icons::INFO,
    };
    Button::secondary(label)
        .control_size(action_size())
        .icon(glyph)
        .icon_size(14.0)
        .mirror_icon_in_rtl(icon_kind == "back")
        .disabled(disabled)
        .on_press_tx(press)
        .build()
}
