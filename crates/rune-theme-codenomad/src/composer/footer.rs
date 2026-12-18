use super::{Action, icons};
use crate::{Length, Space, icon_button::IconButton, layout, tokens};
use rune::{Color, El, KeyEvent, TextStyle, Tx, col, el, row};
use std::rc::Rc;

pub const PREFIX_HIDE_BREAKPOINT: f32 = 640.0;
pub const COMPACT_PADDING_BREAKPOINT: f32 = 460.0;

pub(crate) fn bar_height() -> f32 {
    let t = tokens(layout::dark());
    t.length(if layout::touch_controls() {
        Length::TouchTarget
    } else {
        Length::Control
    })
    .px()
}

fn xs_regular() -> TextStyle {
    let t = tokens(layout::dark());
    TextStyle::new(
        t.number("font-size-xs").px(),
        t.number("font-weight-regular").px(),
    )
    .lh(t.metric("secondary", "lineHeight").px())
}

pub fn context_divider() -> El {
    crate::primitives::vertical_divider().h(bar_height())
}

/// Single-row bottom control bar (`--surface-chrome`) separated by a 1 px `--border-divider`.
pub fn footer_bar(context: El, trailing: El) -> El {
    let t = tokens(layout::dark());
    let h = bar_height();
    let mut footer = col()
        .key("composer-footer-section")
        .w_full()
        .child(crate::primitives::horizontal_divider())
        .child(
            row()
                .key("composer-footer")
                .w_full()
                .min_w(0.0)
                .min_h(h)
                .center_y()
                .fill(t.color("surface-chrome"))
                .motion(rune::Spring::NONE)
                .child(context)
                .child(context_divider())
                .child(trailing),
        );
    if layout::touch_controls() {
        footer = footer
            .fill(t.color("surface-chrome"))
            .pb(t.space(Space::Sm).px());
    }
    footer
}

/// Left single-row strip holding worktree, agent, model, thinking, and optional inline recovery controls.
pub fn context_row() -> El {
    row()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .min_h(bar_height())
        .center_y()
        .clip_soft(0.0)
        .motion(rune::Spring::NONE)
}

/// Configuration for an inline selector trigger inside the composer footer.
pub struct Selector<'a> {
    pub key: &'static str,
    pub role: &'static str,
    pub aria_label: String,
    pub help: &'a str,
    pub prefix: &'a str,
    pub value: &'a str,
    pub show_prefix: bool,
    pub open: bool,
    pub disabled: bool,
    pub weight: f32,
    pub compact: bool,
}

/// Compact inline selector cell in the composer footer with custom keyboard handling
/// (used by the Agent and Thinking comboboxes for arrow navigation, Enter selection, and Escape dismissal).
pub fn selector_trigger_with_keys<S: 'static>(
    props: Selector<'_>,
    press: impl Fn(&mut S, &mut Tx) + 'static,
    on_key: impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static,
) -> El {
    crate::select::inline_trigger_with_keys(
        crate::select::InlineTrigger {
            key: props.key,
            role: props.role,
            aria_label: props.aria_label,
            help: props.help,
            prefix: props.prefix,
            value: props.value,
            show_prefix: props.show_prefix,
            open: props.open,
            disabled: props.disabled,
            weight: props.weight,
            compact: props.compact,
            height: bar_height(),
            font: xs_regular(),
        },
        press,
        on_key,
    )
}

/// Compact inline button-style selector cell in the composer footer (Enter / Space toggle).
pub fn selector_trigger<S: 'static>(
    props: Selector<'_>,
    toggle: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let action: Action<S> = Rc::new(toggle);
    let click = action.clone();
    selector_trigger_with_keys(
        props,
        move |s, tx| click(s, tx),
        crate::primitives::enter_or_space_action(action),
    )
}

/// Flush `…` overflow trigger for the composer footer (32×28, transparent, hover overlay).
pub fn more_trigger(label: &str) -> crate::action_menu::MenuTrigger {
    let t = tokens(layout::dark());
    let h = bar_height();
    crate::action_menu::MenuTrigger::compact(label)
        .dimensions(h + t.space(Space::Xs).px(), h)
        .icon_size(15.0)
        .flush_plate()
        .no_motion()
}

/// Compact two-button scroll corner (`⤒` / `⤓`) at the far right of the composer footer,
/// matching Solid `.session-scroll-corner` (`packages/ui/src/styles/messaging/session-timeline-rail.css`).
#[allow(clippy::too_many_arguments)]
pub fn scroll_corner<S: 'static>(
    first_label: &'static str,
    first_reached: bool,
    first_disabled: bool,
    on_first: impl Fn(&mut S, &mut Tx) + 'static,
    latest_label: &'static str,
    latest_reached: bool,
    on_latest: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    crate::primitives::scroll_corner(
        crate::primitives::ScrollCornerLayout::Centered { width: 40.0 },
        first_label,
        first_reached,
        first_disabled,
        on_first,
        latest_label,
        latest_reached,
        on_latest,
    )
}

/// Trailing footer actions block: optional status badge, optional voice button, `…` menu, divider, Stop, divider, Send, optional scroll corner.
pub fn trailing_actions(
    reading_badge: Option<El>,
    voice: Option<El>,
    more: El,
    stop: El,
    send: El,
    scroll_corner: Option<El>,
) -> El {
    let t = tokens(layout::dark());
    let mut actions = row().center_y().motion(rune::Spring::NONE);
    if let Some(badge) = reading_badge {
        actions = actions.child(el().px(t.space(Space::Xs).px()).child(badge));
    }
    if let Some(mic) = voice {
        actions = actions.child(mic).child(context_divider());
    }
    actions = actions
        .child(more)
        .child(context_divider())
        .child(stop)
        .child(context_divider())
        .child(send);
    if let Some(corner) = scroll_corner {
        actions = actions.child(context_divider()).child(corner);
    }
    actions
}

/// Disabled opacity for the Stop button (Solid visual parity; distinct from neutral 0.5 and submit 0.4).
const STOP_DISABLED_OPACITY: f32 = 0.6;

/// Square red Stop icon button (`■`), always present beside Send (disabled opacity when idle).
pub fn stop_button<S: 'static>(
    label: &str,
    description: &'static str,
    help: &str,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let ink = if dark { Color::BLACK } else { Color::WHITE };
    IconButton::action(&icons::STOP_SQUARE, label)
        .key("composer-stop")
        .description(description)
        .help(help)
        .disabled(disabled)
        .disabled_opacity(STOP_DISABLED_OPACITY)
        .size(bar_height())
        .icon_size(14.0)
        .on_press_tx(press)
        .build_filled(
            t.color("button-danger-bg"),
            t.color("button-danger-hover-bg"),
            ink,
            (1.0, crate::kit(dark).c.border_focus),
        )
}

/// Square Send icon button (`▶` in `--accent-primary`, or `>_` in `--status-success` for shell mode).
pub fn send_button<S: 'static>(
    label: &str,
    description: Option<&'static str>,
    help: String,
    shell_mode: bool,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let (fill, hover_fill, icon, icon_size, ink) = if shell_mode {
        let (fill, ink) = layout::shell_send_colors(t);
        (fill, fill, &icons::SHELL_PROMPT, 15.0, ink)
    } else {
        (
            t.color("accent-primary"),
            t.color("accent-hover"),
            &icons::SEND_PLAY,
            13.0,
            if dark { Color::BLACK } else { Color::WHITE },
        )
    };
    let mut button = IconButton::action(icon, label)
        .key("send")
        .help(help)
        .disabled(disabled)
        .size(bar_height())
        .icon_size(icon_size)
        .on_press_tx(press);
    if let Some(description) = description {
        button = button.description(description);
    }
    if disabled {
        let submit_disabled =
            rune_kit::ButtonSkin::for_variant(&crate::kit(dark), rune_kit::ButtonVariant::Submit)
                .disabled_opacity;
        button = button.disabled_opacity(submit_disabled);
    }
    button.build_filled(fill, hover_fill, ink, (2.0, ink))
}
