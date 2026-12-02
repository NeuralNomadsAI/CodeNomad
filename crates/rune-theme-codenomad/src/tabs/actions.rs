use crate::{Length, catalogue, layout, tokens};
use rune::{El, Icon, Tx};
use std::rc::Rc;

pub(super) const TOUCH_BAR_TARGET: f32 = 44.0;

pub enum BarAction {
    Settings,
    Conversation,
    Remote,
}

impl BarAction {
    fn icon(self) -> &'static Icon {
        use crate::shell::icons;
        match self {
            Self::Settings => &icons::SETTINGS,
            Self::Conversation => &icons::CONVERSATION,
            Self::Remote => &icons::REMOTE,
        }
    }

    pub fn button<S: 'static>(
        self,
        touch: bool,
        label: &'static str,
        invoke: impl Fn(&mut S) + 'static,
    ) -> El {
        let help = if matches!(self, Self::Settings) {
            let locale = catalogue::render_locale(|| "en");
            if catalogue::message(locale, "settings.title") == Some(label) {
                catalogue::message(locale, "settings.open.title").unwrap_or(label)
            } else {
                label
            }
        } else {
            label
        };
        bar_action_button(self.icon(), label, help, touch, false, move |s, _| {
            invoke(s)
        })
    }

    pub fn button_tx<S: 'static>(
        self,
        touch: bool,
        label: &str,
        help: &str,
        active: bool,
        invoke: impl Fn(&mut S, &mut Tx) + 'static,
    ) -> El {
        bar_action_button(self.icon(), label, help, touch, active, invoke)
    }
}

pub(crate) fn bar_action_button<S: 'static>(
    icon: &'static Icon,
    label: &str,
    help: &str,
    touch: bool,
    active: bool,
    invoke: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let side = if touch {
        TOUCH_BAR_TARGET
    } else {
        tokens(layout::dark()).length(Length::TouchCompact).px()
    };
    bar_button_state(icon, label, help, side, active, invoke)
}

pub(crate) fn bar_action_button_compact<S: 'static>(
    icon: &'static Icon,
    label: &str,
    help: &str,
    touch: bool,
    active: bool,
    invoke: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let side = if touch {
        TOUCH_BAR_TARGET
    } else {
        tokens(layout::dark()).length(Length::Control).px()
    };
    bar_button_state(icon, label, help, side, active, invoke)
}

pub(super) fn bar_button<S: 'static>(
    icon: &'static Icon,
    label: &str,
    help: &str,
    side: f32,
    invoke: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    bar_button_state(icon, label, help, side, false, invoke)
}

fn bar_button_state<S: 'static>(
    icon: &'static Icon,
    label: &str,
    help: &str,
    side: f32,
    active: bool,
    invoke: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let (fill, hover) = if active {
        t.icon_toggle_active_fills()
    } else {
        (t.color("new-tab-bg"), t.color("new-tab-hover-bg"))
    };
    let invoke = Rc::new(invoke);
    let press = invoke.clone();
    rune::row()
        .role("button")
        .focusable(true)
        .label(label)
        .help(help)
        .size(side, side)
        .center()
        .fill(fill)
        .hover(hover)
        .focus_ring(
            t.metric("windowIconFocus", "outlineWidth").px(),
            t.metric("button", "borderTopWidth").px(),
            t.color("accent-primary"),
        )
        .on_press_tx(move |s, tx| press(s, tx))
        .on_key(layout::enter_action(invoke))
        .child(
            rune::icon(icon, t.length(Length::Icon).px())
                .color(t.color(if active {
                    "text-primary"
                } else {
                    "new-tab-text"
                }))
                .a11y_hidden(),
        )
}
