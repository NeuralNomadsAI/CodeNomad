use super::icons::{
    ARROW_RIGHT_SQUARE, ERASER, LAYERS, LOADER, PLAY, SPLIT, STOP_SQUARE, UNDO, VOLUME_2,
};
use crate::{
    Length, Space, TextRole,
    file_row_actions::icons as file_icons,
    icon_button::{IconButton, IconButtonProfile, IconButtonTemplate},
    icons, kit,
    layout::{Layout, dark},
    shell::icons as shell_icons,
    tokens,
};
use rune::{El, Icon, Tx, text};
use std::rc::Rc;

const PART_MENUS: rune::OverlayTarget = rune::OverlayTarget::new("transcript-part-menus");

pub fn part_menu_host() -> El {
    crate::shell::cover(rune::el().key("part-menu-host")).overlay_target(PART_MENUS)
}

pub fn part_menu(trigger: El, surface: El) -> El {
    trigger.portal(PART_MENUS, surface)
}

fn bare_action_with_template<S: 'static>(
    glyph: &'static Icon,
    label: &str,
    description: Option<&str>,
    template: IconButtonTemplate,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let mut btn = IconButton::with_template(glyph, label, template)
        .profile(IconButtonProfile::Toolbar)
        .help(description.unwrap_or(label))
        .disabled(disabled)
        .activate_on_space(false)
        .on_press_tx(press);
    if let Some(description) = description {
        btn = btn.description(description);
    }
    btn.build()
}

fn bare_action<S: 'static>(
    glyph: &'static Icon,
    label: &str,
    description: Option<&str>,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    bare_action_with_template(
        glyph,
        label,
        description,
        IconButtonTemplate::Action,
        disabled,
        press,
    )
}

#[derive(Clone, Copy)]
pub enum QueuedActionIcon {
    Copy,
    Steer,
    Requeue,
    Edit,
    Remove,
}

impl QueuedActionIcon {
    fn glyph(self) -> &'static Icon {
        match self {
            Self::Copy => kit(dark()).glyph.copy,
            Self::Steer => &PLAY,
            Self::Requeue => &UNDO,
            Self::Edit => &shell_icons::PENCIL,
            Self::Remove => &shell_icons::TRASH,
        }
    }

    pub fn button<S: 'static>(
        self,
        label: &str,
        disabled: bool,
        press: impl Fn(&mut S, &mut Tx) + 'static,
    ) -> El {
        if matches!(self, Self::Copy) {
            return IconButton::action(self.glyph(), label)
                .profile(IconButtonProfile::Toolbar)
                .disabled(disabled)
                .activate_on_space(false)
                .build_copy(dark(), press);
        }
        let template = if matches!(self, Self::Remove) {
            IconButtonTemplate::Danger
        } else {
            IconButtonTemplate::Action
        };
        bare_action_with_template(self.glyph(), label, None, template, disabled, press)
    }

    pub fn menu_icon(self) -> El {
        crate::action_menu::item_icon(self.glyph())
    }
}

/// Borderless message header copy action matching Solid `.message-action-button`.
pub fn copy_action<S: 'static>(label: &str, press: impl Fn(&mut S, &mut Tx) + 'static) -> El {
    QueuedActionIcon::Copy.button(label, false, press)
}

/// Borderless message header fork action matching Solid `.message-action-button`.
pub fn fork_action<S: 'static>(
    label: &str,
    loading: bool,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let glyph = if loading { &LOADER } else { &SPLIT };
    bare_action(glyph, label, None, disabled || loading, press)
}

/// Borderless message header revert/edit action matching Solid `.message-action-button`.
pub fn revert_action<S: 'static>(
    label: &str,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    bare_action(&UNDO, label, None, disabled, press)
}

/// Borderless message header prune technical parts action matching Solid `.message-action-button`.
pub fn prune_action<S: 'static>(
    label: &str,
    description: Option<&str>,
    loading: bool,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let glyph = if loading { &LOADER } else { &ERASER };
    bare_action_with_template(
        glyph,
        label,
        description,
        IconButtonTemplate::Danger,
        disabled || loading,
        press,
    )
}

pub fn busy_menu_trigger(
    label: &str,
    description: &str,
    touch: bool,
) -> crate::action_menu::MenuTrigger {
    let trigger = if crate::layout::touch_sizes(touch) {
        crate::action_menu::MenuTrigger::toolbar(label, true)
    } else {
        crate::action_menu::MenuTrigger::compact(label)
    };
    trigger.glyph(&LOADER).description(description)
}

/// Modal error alert dialog for failed message actions with accessible `alertdialog` role,
/// `alert` message text, and Escape/Enter/OK dismissal.
pub fn error_dialog<S: 'static>(
    title: &str,
    message: &str,
    ok_label: &str,
    dismiss: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = dark();
    let t = tokens(dark);
    let dismiss = Rc::new(dismiss);
    let ok = crate::button::Button::primary(ok_label)
        .key("message-action-error-ok")
        .autofocus(true)
        .on_press_tx({
            let dismiss = dismiss.clone();
            move |s, tx| dismiss(s, tx)
        })
        .build_for(dark);
    let enter = dismiss.clone();
    let card = crate::window_frame::WindowFrame::new(title)
        .alert()
        .max_width_px(t.length(Length::TouchTarget).px() * 10.0)
        .pad_style(crate::card::CardPadding::Comfortable)
        .separate(Space::Md)
        .child(
            text(title)
                .text_role(TextRole::Title)
                .color(t.color("status-error"))
                .role("heading")
                .wrap(),
        )
        .child(crate::feedback::inline_alert(message).key("message-action-error"))
        .child(crate::button::modal_footer([ok]))
        .build_surface_for(dark)
        .on_key(move |s: &mut S, key, tx| {
            if key.key != rune::Key::Enter || key.mods != rune::Mods::default() {
                return false;
            }
            if !tx.key_repeat() {
                enter(s, tx);
            }
            true
        });
    crate::window_frame::CenteredDialog::alert("message-action-error-dialog", card)
        .backdrop_key("message-action-error-backdrop")
        .click_outside(true)
        .on_close_tx(move |s, tx| dismiss(s, tx))
        .build_for(dark)
}

/// Borderless message header TTS read-aloud toggle matching Solid `SpeechActionButton`.
pub fn speak_action<S: 'static>(
    label: &str,
    loading: bool,
    playing: bool,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let glyph = if loading {
        &LOADER
    } else if playing {
        &STOP_SQUARE
    } else {
        &VOLUME_2
    };
    icon_toggle(glyph, label, playing, disabled, press)
}

fn icon_action<S: 'static>(
    glyph: &'static Icon,
    label: &str,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    bare_action(glyph, label, None, disabled, press)
}

fn icon_toggle<S: 'static>(
    glyph: &'static Icon,
    label: &str,
    active: bool,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    IconButton::toggle(glyph, label, active)
        .profile(IconButtonProfile::Toolbar)
        .disabled(disabled)
        .activate_on_space(false)
        .on_press_tx(press)
        .build()
}

pub fn wrap_button<S: 'static>(
    label: &str,
    active: bool,
    disabled: bool,
    press: impl Fn(&mut S) + 'static,
) -> El {
    IconButton::toggle(&icons::WRAP_TEXT, label, active)
        .profile(IconButtonProfile::RowInline)
        .disabled(disabled)
        .activate_on_space(false)
        .on_press_tx(move |s, _| press(s))
        .build()
}

pub fn diff_mode_button<S: 'static>(
    label: &str,
    split: bool,
    press: impl Fn(&mut S) + 'static,
) -> El {
    let glyph = if split { &icons::COLUMNS } else { &icons::ROWS };
    IconButton::action(glyph, label)
        .profile(IconButtonProfile::RowInline)
        .activate_on_space(false)
        .on_press_tx(move |s, _| press(s))
        .build()
}

pub fn arguments_button<S: 'static>(
    label: &str,
    active: Option<bool>,
    press: impl Fn(&mut S) + 'static,
) -> El {
    match active {
        Some(open) => IconButton::disclosure(&ARROW_RIGHT_SQUARE, label, open)
            .profile(IconButtonProfile::Toolbar)
            .activate_on_space(false)
            .on_press_tx(move |s, _| press(s))
            .build(),
        None => icon_action(&ARROW_RIGHT_SQUARE, label, false, move |s, _| press(s)),
    }
}

pub fn arguments_menu_icon() -> El {
    crate::action_menu::item_icon(&ARROW_RIGHT_SQUARE)
}

pub fn goto_session_button<S: 'static>(
    label: &str,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    icon_action(&file_icons::EXTERNAL_LINK, label, disabled, press)
}

pub fn background_button<S: 'static>(label: &str, press: impl Fn(&mut S) + 'static) -> El {
    icon_action(&LAYERS, label, false, move |s, _| press(s))
}

pub fn delete_button<S: 'static>(
    label: &str,
    disabled: bool,
    loading: bool,
    press: impl Fn(&mut S) + 'static,
) -> El {
    let glyph = if loading {
        &LOADER
    } else {
        &crate::launcher::TRASH
    };
    bare_action_with_template(
        glyph,
        label,
        None,
        IconButtonTemplate::Danger,
        disabled || loading,
        move |s, _| press(s),
    )
}
