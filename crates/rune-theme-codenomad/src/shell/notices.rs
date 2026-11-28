use crate::{
    Length, Space, TextRole, kit,
    layout::{self, Layout},
    tokens,
};
use rune::{Color, El, Icon, ScrollSpec, TextStyle, Tx, col, icon, row, text};
use std::rc::Rc;

const EMPTY_BELL_SIZE: f32 = 24.0;
const HEADER_ICON_SIZE: f32 = 14.0;

pub const ANCHOR: &str = "notification-history-toggle";

pub fn bell<S: 'static>(
    label: &'static str,
    unread: Option<(String, String)>,
    open: bool,
    touch: bool,
    skip_tab: bool,
    invoke: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    bell_button(label, unread, open, touch, skip_tab, false, invoke)
}

pub fn compact_bell<S: 'static>(
    label: &'static str,
    unread: Option<(String, String)>,
    open: bool,
    touch: bool,
    skip_tab: bool,
    invoke: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    bell_button(label, unread, open, touch, skip_tab, true, invoke)
}

fn bell_button<S: 'static>(
    label: &'static str,
    unread: Option<(String, String)>,
    open: bool,
    touch: bool,
    skip_tab: bool,
    compact: bool,
    invoke: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let name = unread
        .as_ref()
        .map_or_else(|| label.into(), |(_, count)| format!("{label} · {count}"));
    let button = if compact {
        crate::tabs::bar_action_button_compact(
            &super::icons::BELL,
            &name,
            label,
            touch,
            open,
            invoke,
        )
    } else {
        crate::tabs::bar_action_button(&super::icons::BELL, &name, label, touch, open, invoke)
    }
    .expanded(open)
    .tab_index(if skip_tab { -1 } else { 0 })
    .key(ANCHOR);
    row()
        .center_y()
        .child(button)
        .children(unread.map(|(count, _)| text(count).text_role(TextRole::Small).a11y_hidden()))
}

pub fn title(title: &str) -> El {
    text(title)
        .text_role(TextRole::Button)
        .wrap_anywhere()
        .max_lines(2)
}

pub fn record(
    title: El,
    body: &str,
    toolbar: El,
    bubble_height: Option<f32>,
    skip_tab: bool,
) -> El {
    col()
        .full_width()
        .pad(Space::Sm)
        .separate(Space::Xs)
        .fill(tokens(layout::dark()).color("surface-overlay"))
        .child(title)
        .child(if let Some(height) = bubble_height {
            col()
                .key("notification-text")
                .focusable(true)
                .tab_index(if skip_tab { -1 } else { 0 })
                .max_h((height * 0.15).max(32.0))
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(text(body).wrap_anywhere().role("status"))
        } else {
            text(body).wrap_anywhere()
        })
        .child(toolbar)
}

pub fn bubbles(cards: impl IntoIterator<Item = El>, viewport: f32) -> El {
    super::floating_notice(
        col()
            .w(viewport.min(320.0))
            .separate(Space::Sm)
            .children(cards),
    )
}

pub fn toolbar_icon_button<S: 'static>(
    key: &str,
    glyph: &'static Icon,
    label: &'static str,
    danger: bool,
    invoke: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let side = t.length(Length::ControlSmall).px();
    let focus_w = t.metric("windowIconFocus", "outlineWidth").px();
    let ink = t.color(if danger { "status-error" } else { "text-muted" });
    let invoke = Rc::new(invoke);
    let press = invoke.clone();
    row()
        .key(key)
        .role("button")
        .focusable(true)
        .label(label)
        .help(label)
        .size(side, side)
        .center()
        .fill(Color::TRANSPARENT)
        .hover(t.color("surface-hover"))
        .focus_ring(focus_w, -focus_w, t.color("focus-ring-color"))
        .on_press_tx(move |s, tx| press(s, tx))
        .on_key(layout::enter_action(invoke))
        .child(icon(glyph, HEADER_ICON_SIZE).color(ink).a11y_hidden())
}

pub fn empty_state(label: &str) -> El {
    let t = tokens(layout::dark());
    let ink = t.color("text-secondary");
    col()
        .key("notification-history-empty")
        .full_width()
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Lg).px())
        .gap(t.space(Space::Sm).px())
        .center()
        .child(
            icon(&super::icons::BELL, EMPTY_BELL_SIZE)
                .color(ink)
                .opacity(0.4)
                .a11y_hidden(),
        )
        .child(text(label).text_role(TextRole::Small).color(ink))
}

#[allow(clippy::too_many_arguments)]
pub fn history<S: 'static>(
    label: &str,
    unread: Option<(String, String)>,
    close_control: El,
    toolbar: Vec<El>,
    records: impl IntoIterator<Item = El>,
    empty: bool,
    viewport: (f32, f32),
    close: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let k = kit(dark);
    let inset = t.space(Space::Sm).px();
    let heading_style = TextStyle {
        weight: 600.0,
        ..t.text(TextRole::Small)
    };
    let badge = unread.map(|(count, aria)| {
        let mut badge_style = t.text(TextRole::Small);
        badge_style.weight = 500.0;
        row()
            .px(t.space(Space::Xs).px())
            .min_w(16.0)
            .min_h(16.0)
            .center()
            .fill(t.color("accent-primary"))
            .label(aria)
            .child(
                text(count)
                    .font(badge_style)
                    .color(t.color("text-on-accent")),
            )
    });
    let header = row()
        .full_width()
        .min_h(t.length(Length::Chrome).px())
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Xs).px())
        .gap(t.space(Space::Sm).px())
        .center_y()
        .justify_between()
        .fill(t.color("surface-chrome"))
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-divider"))
        .border_layout()
        .child(
            row()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .center_y()
                .gap(t.space(Space::Sm).px())
                .child(
                    icon(&super::icons::BELL, HEADER_ICON_SIZE)
                        .color(t.color("text-muted"))
                        .a11y_hidden(),
                )
                .child(
                    text(label)
                        .font(heading_style)
                        .color(t.color("text-primary"))
                        .truncate()
                        .role("heading"),
                )
                .children(badge),
        )
        .child(close_control);
    let actions_bar = (!toolbar.is_empty()).then(|| {
        row()
            .key("notification-history-toolbar")
            .full_width()
            .min_h(t.length(Length::Control).px())
            .px(t.space(Space::Md).px())
            .py(t.space(Space::Xs).px())
            .gap(t.space(Space::Xs).px())
            .center_y()
            .justify_end()
            .fill(t.color("surface-chrome"))
            .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-divider"))
            .border_layout()
            .children(toolbar)
    });
    let mut body = col()
        .key("notification-history-list")
        .full_width()
        .max_h((viewport.1 - 128.0).clamp(0.0, 480.0))
        .scroll(ScrollSpec {
            stick_bottom: false,
        });
    if !empty {
        body = body.pad(Space::Sm).separate(Space::Sm);
    }
    let body = body.children(records);
    let surface = col()
        .key("notification-history")
        .role("dialog")
        .label(label)
        .fill(t.color("surface-overlay"))
        .border(1.0, t.color("border-base"))
        .border_layout()
        .w((viewport.0 - inset * 2.0).clamp(0.0, 380.0))
        .child(header)
        .children(actions_bar)
        .child(body)
        .modal_tx(true, close);
    let surface = k.elevate(surface, &k.elevation.floating);
    rune_kit::popover::anchored(&k, surface, ANCHOR, rune_kit::Placement::BottomEnd, inset)
        .transition(rune::Transition::identity())
}
