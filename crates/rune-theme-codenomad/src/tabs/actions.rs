use crate::{
    Length, action_menu, catalogue,
    icon_button::{IconButton, IconButtonSurface},
    layout, tokens,
};
use rune::{El, Icon, TextStyle, Tx, row, text};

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
        .icon_size(if touch { 8.0 } else { 6.0 })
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

/// Overflow `…` trigger for the project tab strip's trailing bar actions on narrow viewports.
#[allow(clippy::too_many_arguments)]
pub fn overflow_trigger<S: 'static>(
    label: &str,
    unread: Option<(String, String)>,
    open: bool,
    touch: bool,
    skip_tab: bool,
    trigger_key: &str,
    menu_key: &str,
    first: Option<String>,
    last: Option<String>,
    change: impl Fn(&mut S, bool, &mut Tx) -> bool + 'static,
) -> El {
    let t = tokens(layout::dark());
    let side = if touch {
        TOUCH_BAR_TARGET
    } else {
        t.length(Length::TouchCompact).px()
    };
    let name = unread.as_ref().map_or_else(
        || label.to_owned(),
        |(_, count)| format!("{label} · {count}"),
    );
    let trigger = action_menu::MenuTrigger::toolbar(name, touch)
        .help(label)
        .size(side)
        .icon_size(t.length(Length::Icon).px())
        .surface(IconButtonSurface::Fill("new-tab-bg"))
        .focus_ring_role("accent-primary");
    let button =
        action_menu::trigger_view(trigger, open, trigger_key, menu_key, first, last, change)
            .tab_index(if skip_tab { -1 } else { 0 });
    row()
        .center_y()
        .child(button)
        .children(unread.map(|(count, _)| {
            let color = if open {
                crate::kit(layout::dark()).c.icon_contrast
            } else {
                t.color("accent-primary")
            };
            text(count)
                .key("notification-bell-badge")
                .font(TextStyle::new(9.0, t.number("font-weight-bold").px()).lh(9.0))
                .color(color)
                .pin(None, Some(2.0), Some(2.0), None)
                .inert()
                .a11y_hidden()
        }))
}
