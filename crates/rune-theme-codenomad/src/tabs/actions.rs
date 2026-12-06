use crate::{
    Length, catalogue,
    icon_button::{IconButton, IconButtonSurface, IconButtonTemplate},
    layout, tokens,
};
use rune::{El, Icon, Tx};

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

    fn resolved_help(&self, label: &'static str) -> &'static str {
        if matches!(self, Self::Settings) {
            let locale = catalogue::render_locale(|| "en");
            if catalogue::message(locale, "settings.title") == Some(label) {
                catalogue::message(locale, "settings.open.title").unwrap_or(label)
            } else {
                label
            }
        } else {
            label
        }
    }

    pub fn button<S: 'static>(
        self,
        touch: bool,
        label: &'static str,
        invoke: impl Fn(&mut S) + 'static,
    ) -> El {
        let help = self.resolved_help(label);
        let side = if touch {
            TOUCH_BAR_TARGET
        } else {
            tokens(layout::dark()).length(Length::TouchCompact).px()
        };
        bar_button(self.icon(), label, help, side, move |s, _| invoke(s))
    }

    pub fn toggle<S: 'static>(
        self,
        touch: bool,
        label: &'static str,
        active: bool,
        invoke: impl Fn(&mut S) + 'static,
    ) -> El {
        let help = self.resolved_help(label);
        let side = if touch {
            TOUCH_BAR_TARGET
        } else {
            tokens(layout::dark()).length(Length::TouchCompact).px()
        };
        bar_button_state(
            self.icon(),
            label,
            help,
            side,
            IconButtonTemplate::Toggle(active),
            move |s, _| invoke(s),
        )
    }

    pub fn button_tx<S: 'static>(
        self,
        touch: bool,
        label: &str,
        help: &str,
        active: bool,
        invoke: impl Fn(&mut S, &mut Tx) + 'static,
    ) -> El {
        let side = if touch {
            TOUCH_BAR_TARGET
        } else {
            tokens(layout::dark()).length(Length::TouchCompact).px()
        };
        let template = if active {
            IconButtonTemplate::Toggle(true)
        } else {
            IconButtonTemplate::Action
        };
        bar_button_state(self.icon(), label, help, side, template, invoke)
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
    bar_button_state(
        icon,
        label,
        help,
        side,
        IconButtonTemplate::Toggle(active),
        invoke,
    )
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
    bar_button_state(
        icon,
        label,
        help,
        side,
        IconButtonTemplate::Toggle(active),
        invoke,
    )
}

pub(super) fn bar_button<S: 'static>(
    icon: &'static Icon,
    label: &str,
    help: &str,
    side: f32,
    invoke: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    bar_button_state(icon, label, help, side, IconButtonTemplate::Action, invoke)
}

fn bar_button_state<S: 'static>(
    icon: &'static Icon,
    label: &str,
    help: &str,
    side: f32,
    template: IconButtonTemplate,
    invoke: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    IconButton::with_template(icon, label, template)
        .help(help)
        .size(side)
        .icon_size(t.length(Length::Icon).px())
        .surface(IconButtonSurface::Fill("new-tab-bg"))
        .focus_ring_role("accent-primary")
        .activate_on_space(false)
        .on_press_tx(invoke)
        .build()
}
