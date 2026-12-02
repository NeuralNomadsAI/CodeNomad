use super::{
    icons::ARROW_DOWN,
    typography::{
        HEADER_BAR_MIN_HEIGHT, TIMESTAMP_FONT_SIZE, chevron, focus_outline, hover_actions,
    },
};
use crate::{
    Length, Space, TextRole,
    layout::{self, Layout, dark},
    shell::icons as shell_icons,
    timeline::icons as timeline_icons,
    tokens,
};
use rune::{El, TextStyle, Tx, col, icon, row, text};
use std::rc::Rc;

const SPEAKER_ICON_SIZE: f32 = 14.0;
const SCROLL_BUTTON_SIZE: f32 = 28.0;
pub(super) const SCROLL_BUTTON_RADIUS: f32 = 14.0;
const SCROLL_ICON_SIZE: f32 = 14.0;

pub fn message_header(
    is_user: bool,
    speaker: &str,
    timestamp: Option<&str>,
    actions: Vec<El>,
    reveal_actions: bool,
) -> El {
    message_header_with_status(is_user, speaker, timestamp, None, actions, reveal_actions)
}

pub fn message_header_with_status(
    is_user: bool,
    speaker: &str,
    timestamp: Option<&str>,
    status: Option<El>,
    actions: Vec<El>,
    reveal_actions: bool,
) -> El {
    let t = tokens(dark());
    let (glyph, accent) = if is_user {
        (&timeline_icons::USER, t.color("message-user-border"))
    } else {
        (&timeline_icons::BOT, t.color("message-assistant-border"))
    };
    let speaker_size = t.number("font-size-sm").px();
    let speaker_style = TextStyle::new(speaker_size, t.number("font-weight-semibold").px())
        .lh((speaker_size * t.number("line-height-tight").px()).ceil());
    let timestamp_style = TextStyle::new(TIMESTAMP_FONT_SIZE, t.number("font-weight-regular").px())
        .lh((TIMESTAMP_FONT_SIZE * t.number("line-height-tight").px()).ceil());
    let speaker_group = row()
        .items_center()
        .shrink()
        .min_w(0.0)
        .gap(t.space(Space::Xxs).px())
        .child(icon(glyph, SPEAKER_ICON_SIZE).color(accent).a11y_hidden())
        .child(text(speaker).font(speaker_style).color(accent).truncate());
    let left = row()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .items_center()
        .gap(t.space(Space::Xs).px())
        .child(speaker_group)
        .children(timestamp.map(|stamp| {
            text(stamp)
                .font(timestamp_style)
                .color(t.color("text-muted"))
                .shrink()
                .min_w(0.0)
                .truncate()
        }));
    row()
        .w_full()
        .items_center()
        .justify_between()
        .gap(t.space(Space::Sm).px())
        .child(left)
        .children(status)
        .children((!actions.is_empty()).then(|| hover_actions(actions, reveal_actions)))
}

/// Solid `.message-queued-badge`: the already-localized queue label on the primary accent.
pub fn queued_badge(label: &str) -> El {
    let t = tokens(dark());
    let size = t.number("font-size-xs").px();
    row()
        .center_y()
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Xs).px())
        .radius(t.length(Length::ChipRadius).px())
        .fill(t.color("accent-primary"))
        .child(
            text(label)
                .font(
                    TextStyle::new(size, t.number("font-weight-bold").px())
                        .lh(size)
                        .tracking(size * 0.025),
                )
                .color(t.color("text-inverted")),
        )
}

pub fn message_action_error(label: &str) -> El {
    text(label)
        .text_role(TextRole::Small)
        .color(tokens(dark()).color("status-error"))
        .wrap()
        .role("alert")
}

/// Message stream block matching Solid `.message-stream-block` (1px vertical gap + bottom hairline
/// separating consecutive messages, including consecutive assistant messages).
pub fn message_block(key: String) -> El {
    let t = tokens(dark());
    col()
        .key(key)
        .w_full()
        .gap(1.0)
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"))
        .border_layout()
}

pub fn message_card(key: String, is_user: bool, header: El) -> El {
    let t = tokens(dark());
    let (bg, accent) = if is_user {
        ("message-user-bg", "message-user-border")
    } else {
        ("message-assistant-bg", "message-assistant-border")
    };
    let card = col()
        .key(key)
        .w_full()
        .fill(t.color(bg))
        .border_sides([0.0, 0.0, 0.0, 1.0], t.color(accent))
        .border_layout()
        .box_shadow(rune::Shadow {
            y: -1.0,
            color: t.color("border-base"),
            inset: true,
            ..Default::default()
        })
        .gap(t.space(Space::Sm).px())
        .hover_group();
    let card = if is_user {
        card.padding(t.space(Space::Md).px())
    } else {
        card.py(9.6).pl(10.4).pr(t.space(Space::Md).px())
    };
    card.child(header)
}

/// Assistant content segment matching Solid `.message-item-base.assistant-message`, with an
/// optional speaker header (rendered on the first content segment of an assistant message).
pub fn assistant_content_card(header: Option<El>) -> El {
    let t = tokens(dark());
    col()
        .w_full()
        .fill(t.color("message-assistant-bg"))
        .border_sides([0.0, 0.0, 0.0, 1.0], t.color("message-assistant-border"))
        .border_layout()
        .gap(t.space(Space::Sm).px())
        .py(9.6)
        .pl(10.4)
        .pr(t.space(Space::Md).px())
        .hover_group()
        .children(header)
}

/// System context message card matching Solid `system-message.tsx`:
/// bordered `surface-secondary` section with chevron, Info icon, `System` label,
/// optional truncated description, and top-bordered `surface-inset` body when expanded.
pub fn system_card<S: 'static>(
    key: String,
    label: &str,
    description: Option<&str>,
    expanded: bool,
    press: impl Fn(&mut S) + 'static,
    body: Option<El>,
) -> El {
    let t = tokens(dark());
    let (outline, _) = focus_outline();
    let size = t.number("font-size-xs").px();
    let lh = (size * t.number("line-height-tight").px()).ceil();
    let label_font = TextStyle::new(size, t.number("font-weight-medium").px()).lh(lh);
    let desc_font = TextStyle::new(size, t.number("font-weight-regular").px()).lh(lh);
    let fg = t.color("text-secondary");
    let action = Rc::new(move |s: &mut S, _: &mut Tx| press(s));
    let on_press = action.clone();
    let toggle = row()
        .key(format!("toggle-{key}"))
        .w_full()
        .min_h(HEADER_BAR_MIN_HEIGHT)
        .items_center()
        .gap(t.space(Space::Sm).px())
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Sm).px())
        .role("button")
        .expanded(expanded)
        .focusable(true)
        .hover(t.color("message-part-hover"))
        .focus_ring(outline, -outline, t.color("focus-ring-color"))
        .on_press_tx(move |s, tx| on_press(s, tx))
        .on_key(layout::enter_action(action))
        .child(chevron(expanded))
        .child(
            icon(&timeline_icons::INFO, SPEAKER_ICON_SIZE)
                .color(fg)
                .a11y_hidden(),
        )
        .child(text(label).font(label_font).color(fg).nowrap())
        .children(description.map(|desc| {
            text(desc)
                .font(desc_font)
                .color(fg)
                .min_w(0.0)
                .grow(1.0)
                .truncate()
        }));
    let card = col()
        .key(key)
        .w_full()
        .role("region")
        .label(label)
        .fill(t.color("surface-secondary"))
        .border(1.0, t.color("border-base"))
        .border_layout()
        .child(toggle);
    if let Some(body) = body {
        card.child(
            col()
                .w_full()
                .border_sides([1.0, 0.0, 0.0, 0.0], t.color("border-base"))
                .border_layout()
                .fill(t.color("surface-inset"))
                .pad(Space::Md)
                .child(body),
        )
    } else {
        card
    }
}

pub fn scroll_button<S: 'static>(
    key: &'static str,
    label: &str,
    up: bool,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = dark();
    let t = tokens(dark);
    let (outline, offset) = focus_outline();
    let glyph = if up { &shell_icons::UP } else { &ARROW_DOWN };
    let action = Rc::new(press);
    let on_press = action.clone();
    let button = crate::kit(dark)
        .elevate(
            row()
                .key(key)
                .size(SCROLL_BUTTON_SIZE, SCROLL_BUTTON_SIZE)
                .center()
                .radius(SCROLL_BUTTON_RADIUS)
                // Match Solid `.message-scroll-button` (`background-color: transparent`) so
                // transcript text remains readable through the floating circular buttons.
                .fill(rune::Color::TRANSPARENT)
                .border(1.0, t.color("border-base"))
                .hover(t.color("surface-hover"))
                .focus_ring(outline, offset, t.color("focus-ring-color"))
                .role("button")
                .label(label)
                .help(label)
                .disabled(disabled)
                .focusable(!disabled)
                .motion(rune::Spring::NONE)
                .child(
                    icon(glyph, SCROLL_ICON_SIZE)
                        .color(t.color(if disabled {
                            "text-muted"
                        } else {
                            "accent-primary"
                        }))
                        .motion(rune::Spring::NONE)
                        .a11y_hidden(),
                ),
            &t.shadows("scroll-elevation-shadow"),
        )
        .motion(rune::Spring::NONE);
    if disabled {
        button
    } else {
        button
            .on_press_tx(move |s, tx| on_press(s, tx))
            .on_key(layout::enter_action(action))
    }
}

pub fn scroll_controls(_locale: &str, oldest: Option<El>, latest: Option<El>) -> Option<El> {
    if oldest.is_none() && latest.is_none() {
        return None;
    }
    let t = tokens(dark());
    let bottom_inset = t.space(Space::Xxs).px();
    Some(
        row()
            .key("transcript-scroll-controls-slot")
            .pin(Some(0.0), None, Some(0.0), Some(bottom_inset))
            .justify_center()
            .motion(rune::Spring::NONE)
            .child(
                row()
                    .key("transcript-scroll-controls")
                    .items_center()
                    .gap(t.space(Space::Xs).px())
                    .motion(rune::Spring::NONE)
                    .children(oldest)
                    .children(latest)
                    .raise(),
            ),
    )
}
