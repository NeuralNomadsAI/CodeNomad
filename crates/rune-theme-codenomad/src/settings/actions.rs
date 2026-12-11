use super::{icons, legacy_scale};
use crate::button::{Button, ButtonVariant, ControlSize};
use rune::El;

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

#[derive(Clone, Copy)]
pub enum ActionIcon {
    Link,
    Unplug,
    Refresh,
    ExternalLink,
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
            ActionIcon::Refresh => &crate::git_panel::REFRESH_CW,
            ActionIcon::ExternalLink => &icons::EXTERNAL_LINK,
        };
        btn = btn.icon(glyph);
    }
    let el = btn.build();
    if legacy_scale() { el.h(34.0) } else { el }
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
    secondary_action_icon_tx(label, icon, disabled, move |s, _| press(s))
}

pub fn secondary_action_icon_tx<S: 'static>(
    label: &str,
    icon: ActionIcon,
    disabled: bool,
    press: impl Fn(&mut S, &mut rune::Tx) + 'static,
) -> El {
    build_settings_action(label, ButtonVariant::Secondary, Some(icon), disabled, press)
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

pub(super) fn icon_label_glyph(icon_kind: &str) -> &'static rune::Icon {
    match icon_kind {
        "mic" => &icons::MIC,
        "volume" => &icons::VOLUME_2,
        "stop" => &icons::STOP_SQUARE,
        "back" => &icons::ARROW_LEFT,
        _ => &icons::INFO,
    }
}

/// Secondary action button with a leading icon (for Voice test dictation / test playback).
pub fn icon_label_action<S: 'static>(
    icon_kind: &str,
    label: &str,
    disabled: bool,
    press: impl Fn(&mut S, &mut rune::Tx) + 'static,
) -> El {
    let glyph = icon_label_glyph(icon_kind);
    let el = Button::secondary(label)
        .control_size(action_size())
        .icon(glyph)
        .icon_size(14.0)
        .mirror_icon_in_rtl(icon_kind == "back")
        .disabled(disabled)
        .on_press_tx(press)
        .build();
    if legacy_scale() { el.h(34.0) } else { el }
}
