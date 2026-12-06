use super::icons::{
    ARROW_RIGHT_SQUARE, ERASER, LAYERS, LOADER, PLAY, SPLIT, STOP_SQUARE, UNDO, VOLUME_2,
};
use crate::{
    Length, Space, TextRole,
    file_row_actions::icons as file_icons,
    git_panel,
    icon_button::{IconButton, IconButtonTemplate},
    kit,
    layout::{Layout, dark},
    shell::icons as shell_icons,
    tokens,
};
use rune::{El, Icon, Tx, col, row, text};
use rune_kit::ControlSize;
use std::rc::Rc;

fn bare_action_with_template<S: 'static>(
    glyph: &'static Icon,
    label: &str,
    description: Option<&str>,
    template: IconButtonTemplate,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let mut btn = IconButton::with_template(glyph, label, template)
        .control_size(ControlSize::Small)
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
        let template = if matches!(self, Self::Remove) {
            IconButtonTemplate::Danger
        } else {
            IconButtonTemplate::Action
        };
        bare_action_with_template(self.glyph(), label, None, template, disabled, press)
    }

    pub fn menu_icon(self) -> El {
        crate::launcher::menu_icon(self.glyph())
    }
}

/// Borderless message header copy action matching Solid `.message-action-button`.
pub fn copy_action<S: 'static>(label: &str, press: impl Fn(&mut S, &mut Tx) + 'static) -> El {
    bare_action(kit(dark()).glyph.copy, label, None, false, press)
}

/// Borderless message header fork action matching Solid `.message-action-button`.
pub fn fork_action<S: 'static>(
    label: &str,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    bare_action(&SPLIT, label, None, disabled, press)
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

pub fn pruning_menu_trigger(label: &str, description: &str) -> El {
    IconButton::<()>::action(&LOADER, label)
        .control_size(ControlSize::Small)
        .no_help()
        .description(description)
        .build()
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
    let ok = rune_kit::Button::new(ok_label)
        .variant(rune_kit::ButtonVariant::Submit)
        .on_press_tx({
            let dismiss = dismiss.clone();
            move |s, tx| dismiss(s, tx)
        })
        .build(&kit(dark))
        .key("message-action-error-ok")
        .autofocus();
    let enter = dismiss.clone();
    let card = col()
        .w_full()
        .max_w(t.length(Length::TouchTarget).px() * 10.0)
        .pad(Space::Lg)
        .separate(Space::Md)
        .role("alertdialog")
        .label(title)
        .fill(t.color("surface-overlay"))
        .border(1.0, t.color("border-base"))
        .border_layout()
        .child(
            text(title)
                .text_role(TextRole::Title)
                .color(t.color("status-error"))
                .role("heading")
                .wrap(),
        )
        .child(
            text(message)
                .key("message-action-error")
                .role("alert")
                .wrap(),
        )
        .child(row().w_full().justify_end().child(ok))
        .on_key(move |s: &mut S, key, tx| {
            if key.key != rune::Key::Enter || key.mods != rune::Mods::default() {
                return false;
            }
            if !tx.key_repeat() {
                enter(s, tx);
            }
            true
        })
        .modal_tx(true, move |s, tx| dismiss(s, tx));
    col()
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .center()
        .fill(t.color("overlay-scrim"))
        .child(card)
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

pub fn icon_action<S: 'static>(
    glyph: &'static Icon,
    label: &str,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    bare_action(glyph, label, None, disabled, press)
}

pub fn icon_toggle<S: 'static>(
    glyph: &'static Icon,
    label: &str,
    active: bool,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    IconButton::toggle(glyph, label, active)
        .control_size(ControlSize::Small)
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
    icon_toggle(
        &git_panel::WRAP_TEXT,
        label,
        active,
        disabled,
        move |s, _| {
            press(s);
        },
    )
}

pub fn diff_mode_button<S: 'static>(
    label: &str,
    split: bool,
    press: impl Fn(&mut S) + 'static,
) -> El {
    let glyph = if split {
        &git_panel::ROWS
    } else {
        &git_panel::COLUMNS
    };
    icon_toggle(glyph, label, split, false, move |s, _| press(s))
}

pub fn arguments_button<S: 'static>(
    label: &str,
    active: Option<bool>,
    press: impl Fn(&mut S) + 'static,
) -> El {
    match active {
        Some(open) => icon_toggle(&ARROW_RIGHT_SQUARE, label, open, false, move |s, _| {
            press(s);
        }),
        None => icon_action(&ARROW_RIGHT_SQUARE, label, false, move |s, _| press(s)),
    }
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
