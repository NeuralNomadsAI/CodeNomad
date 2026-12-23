//! Voice call controls inside Direct.
use crate::{
    Length, Space, TextRole,
    icon_button::{IconButton, IconButtonProfile},
    icons,
    layout::{self, Layout},
    live_voice::{self, CallStatus, icon_action, label_style, status_line, text_action},
    tokens,
};
use rune::{El, Tx, col, el, row, text};
use std::rc::Rc;

pub struct CallBar<'a> {
    pub label: &'a str,
    pub status: CallStatus<'a>,
    pub mute_label: &'a str,
    pub interrupt_label: &'a str,
    pub hang_up_label: &'a str,
    pub can_interrupt: bool,
}

pub fn call_button<S: 'static>(
    label: &str,
    active: bool,
    invoke: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    IconButton::toggle(&icons::PHONE, label, active)
        .profile(IconButtonProfile::Compact)
        .key("direct-call")
        .help(label)
        .size(t.length(Length::ControlSmall).px())
        .icon_size(t.length(Length::Icon).px())
        .on_press_tx(invoke)
        .build()
}

fn strip(key: &'static str) -> El {
    let t = tokens(layout::dark());
    col()
        .key(key)
        .role("region")
        .full_width()
        .min_w(0.0)
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Xs).px())
        .fill(t.color("surface-subtle"))
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-divider"))
}

pub fn call_bar<S: 'static>(
    props: CallBar<'_>,
    on_mute: impl Fn(&mut S, &mut Tx) + 'static,
    on_interrupt: impl Fn(&mut S, &mut Tx) + 'static,
    on_hang_up: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    strip("direct-call-bar").label(props.label).child(
        row()
            .full_width()
            .center_y()
            .separate(Space::Xs)
            .child(status_line("direct-call-status", &props.status).shrink())
            .child(el().grow(1.0))
            .child(icon_action(
                "direct-call-mute",
                props.mute_label,
                &live_voice::icons::MIC_OFF,
                Some(props.status.muted),
                !props.status.live,
                Rc::new(on_mute),
                None,
            ))
            .child(icon_action(
                "direct-call-interrupt",
                props.interrupt_label,
                &live_voice::icons::VOLUME_X,
                None,
                !props.can_interrupt,
                Rc::new(on_interrupt),
                None,
            ))
            .child(icon_action(
                "direct-call-hang-up",
                props.hang_up_label,
                &icons::PHONE_OFF,
                None,
                false,
                Rc::new(on_hang_up),
                None,
            )),
    )
}

/// What the first call with a provider shares, asked once.
pub fn call_consent<S: 'static>(
    title: &str,
    lines: [&str; 3],
    cancel_label: &str,
    confirm_label: &str,
    on_cancel: impl Fn(&mut S, &mut Tx) + 'static,
    on_confirm: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let cancel: live_voice::Action<S> = Rc::new(on_cancel);
    strip("direct-call-consent")
        .label(title)
        .separate(Space::Xs)
        .child(
            text(title)
                .font(t.text(TextRole::Title))
                .color(t.color("text-primary"))
                .role("heading"),
        )
        .children(lines.map(|line| {
            text(line)
                .font(label_style())
                .color(t.color("text-secondary"))
                .wrap()
        }))
        .child(crate::button::confirm_footer(
            text_action(
                "direct-call-consent-cancel",
                cancel_label,
                false,
                false,
                cancel.clone(),
                Some(cancel.clone()),
            )
            .autofocus(),
            text_action(
                "direct-call-consent-confirm",
                confirm_label,
                true,
                false,
                Rc::new(on_confirm),
                Some(cancel),
            ),
        ))
}
