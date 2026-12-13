use crate::{
    Length, catalogue,
    icon_button::{IconButton, IconButtonSurface},
    layout, tokens,
};
use rune::{El, Icon, Tx};

pub(super) const TOUCH_BAR_TARGET: f32 = 44.0;

pub(super) fn new_tab_menu<S: 'static>(label: &str, touch: bool, open: fn(&mut S, &mut Tx)) -> El {
    static DOWN: Icon = Icon {
        name: "new-tab-menu-down",
        view: 8.0,
        body: r#"<path fill="currentColor" d="M0 2h8L4 7z"/>"#,
    };
    // Keep the centre of the plus and its arms inside the primary target.
    IconButton::action(&DOWN, label)
        .size(if touch { 20.0 } else { 13.0 })
        .icon_size(if touch { 10.0 } else { 8.0 })
        .help(label)
        .on_press_tx(open)
        .build()
        .key("project-tabs-new-menu")
        .has_popup(rune::HasPopup::Dialog)
        .tab_index(-1)
        .on_secondary_press(move |s, _, tx| open(s, tx))
        .pin(None, None, Some(0.0), Some(0.0))
}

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

    pub fn window_action<S: 'static>(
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
            IconButton::action(self.icon(), label).accent_treatment(active),
            help,
            side,
            move |s, _| invoke(s),
        )
    }

    pub fn disclosure<S: 'static>(
        self,
        touch: bool,
        label: &'static str,
        open: bool,
        invoke: impl Fn(&mut S) + 'static,
    ) -> El {
        let help = self.resolved_help(label);
        let side = if touch {
            TOUCH_BAR_TARGET
        } else {
            tokens(layout::dark()).length(Length::TouchCompact).px()
        };
        bar_button_state(
            IconButton::disclosure(self.icon(), label, open),
            help,
            side,
            move |s, _| invoke(s),
        )
    }

    pub fn button_tx<S: 'static>(
        self,
        touch: bool,
        label: &str,
        help: &str,
        invoke: impl Fn(&mut S, &mut Tx) + 'static,
    ) -> El {
        let side = if touch {
            TOUCH_BAR_TARGET
        } else {
            tokens(layout::dark()).length(Length::TouchCompact).px()
        };
        bar_button(self.icon(), label, help, side, invoke)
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
        IconButton::disclosure(icon, label, active),
        help,
        side,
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
        IconButton::disclosure(icon, label, active),
        help,
        side,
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
    bar_button_state(IconButton::action(icon, label), help, side, invoke)
}

fn bar_button_state<S: 'static>(
    button: IconButton<S>,
    help: &str,
    side: f32,
    invoke: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    button
        .help(help)
        .size(side)
        .icon_size(t.length(Length::Icon).px())
        .surface(IconButtonSurface::Fill("new-tab-bg"))
        .focus_ring_role("accent-primary")
        .activate_on_space(false)
        .on_press_tx(invoke)
        .build()
}
