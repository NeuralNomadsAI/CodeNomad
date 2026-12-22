use super::{icons, setting_label_style};
use crate::{
    Space, TextRole,
    card::{Card, CardPadding},
    chip::{Chip, ChipTone},
    layout::{self, Layout},
    section_header::{HeaderScale, SectionHeader},
    status_dot::{DotTone, StatusDot},
    tokens,
};
use rune::{El, col, el, row, text};

pub fn server_scope_badge(label: &str) -> El {
    Chip::new(label)
        .tone(ChipTone::AccentSoft)
        .padding(8.0, 3.0)
        .text_role(TextRole::Small)
        .build()
}

pub fn refresh_icon_button<S: 'static>(
    label: &str,
    disabled: bool,
    press: impl Fn(&mut S) + 'static,
) -> El {
    crate::icon_button::IconButton::action(&crate::icons::REFRESH_CW, label)
        .profile(crate::icon_button::IconButtonProfile::Toolbar)
        .disabled(disabled)
        .on_press_tx(move |s, _| press(s))
        .build()
}

pub fn remote_header(title: &str, subtitle: &str, scope_badge: El, refresh: El) -> El {
    SectionHeader::new(title)
        .scale(HeaderScale::Card)
        .icon(&icons::MONITOR_UP)
        .icon_size_px(16.0)
        .icon_top_aligned(true)
        .subtitle(subtitle)
        .trailing_items([scope_badge, refresh])
        .build()
}

pub fn remote_status_card(
    tone: &str,
    state_label: &str,
    info: Option<El>,
    subtitle: &str,
    subtitle_mono: bool,
    trailing: Option<El>,
    error: Option<El>,
) -> El {
    remote_status_card_with_key(
        "remote-control-status-card",
        tone,
        state_label,
        info,
        subtitle,
        subtitle_mono,
        trailing,
        error,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn remote_status_card_with_key(
    key: &'static str,
    tone: &str,
    state_label: &str,
    info: Option<El>,
    subtitle: &str,
    subtitle_mono: bool,
    trailing: Option<El>,
    error: Option<El>,
) -> El {
    let t = tokens(layout::dark());
    let dot_tone = match tone {
        "connected" => DotTone::Success,
        "connecting" => DotTone::Warning,
        "error" => DotTone::Danger,
        _ => DotTone::Stopped,
    };
    let mut subtitle_el = text(subtitle)
        .text_role(if subtitle_mono {
            TextRole::Mono
        } else {
            TextRole::Small
        })
        .color(t.color("text-muted"))
        .selectable(subtitle_mono)
        .wrap();
    if subtitle_mono {
        subtitle_el = subtitle_el.literal_direction();
    }
    let status_body = row()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .separate(Space::Sm)
        .child(
            el().pt(5.0)
                .a11y_hidden()
                .child(StatusDot::new(dot_tone).build()),
        )
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .separate(Space::Xxs)
                .child(
                    row()
                        .center_y()
                        .separate(Space::Xs)
                        .child(
                            text(state_label)
                                .text_role(TextRole::Button)
                                .role("status")
                                .wrap(),
                        )
                        .children(info),
                )
                .child(subtitle_el),
        );
    let stacked = super::stacked_controls() && trailing.is_some();
    let content = if stacked {
        col()
            .full_width()
            .min_w(0.0)
            .separate(Space::Xs)
            .child(status_body)
            .children(trailing.map(|action| layout::action_row().child(action)))
    } else {
        row()
            .full_width()
            .min_w(0.0)
            .center_y()
            .justify_between()
            .separate(Space::Sm)
            .child(status_body)
            .children(trailing)
    };
    let mut card = Card::inset().key(key).pad_style(CardPadding::Compact);
    if error.is_none() {
        card = card.no_gap();
    } else {
        card = card.separate(Space::Xs);
    }
    card.child(content).children(error).build()
}

/// Square icon button for Servers & Data Profile actions matching Solid `.window-icon-button` / `.selector-button-secondary`.
pub fn server_action_icon_button<S: 'static>(
    icon_key: &str,
    label: &str,
    disabled: bool,
    press: impl Fn(&mut S) + 'static,
) -> El {
    let glyph = match icon_key {
        "plus" => &icons::PLUS,
        "terminal" => &icons::TERMINAL,
        "external-link" => &icons::EXTERNAL_LINK,
        "pencil" => &icons::PENCIL,
        "trash-2" => &icons::TRASH_2,
        "refresh-cw" => &crate::icons::REFRESH_CW,
        _ => &icons::SERVER,
    };
    let button = if icon_key == "trash-2" {
        crate::icon_button::IconButton::danger(glyph, label)
    } else {
        crate::icon_button::IconButton::action(glyph, label)
    };
    button
        .profile(crate::icon_button::IconButtonProfile::ControlToolbar)
        .disabled(disabled)
        .on_press_tx(move |s, _| press(s))
        .build()
}

/// Saved remote server row matching Solid `ServersSettingsSection`.
pub fn server_row(row_key: String, name: &str, base_url: &str, actions: Vec<El>) -> El {
    let t = tokens(layout::dark());
    let subtitle = base_url.to_owned();
    row()
        .key(row_key)
        .full_width()
        .min_w(0.0)
        .py(6.0)
        .center_y()
        .justify_between()
        .separate(Space::Sm)
        .child(
            row()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .center_y()
                .separate(Space::Sm)
                .child(
                    rune::icon(&icons::SERVER, 16.0)
                        .color(t.color("text-muted"))
                        .a11y_hidden(),
                )
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .separate(Space::Xxs)
                        .child(
                            text(name)
                                .font(setting_label_style())
                                .color(t.color("text-primary"))
                                .truncate()
                                .content_direction(),
                        )
                        .child(
                            text(subtitle)
                                .text_role(TextRole::Mono)
                                .color(t.color("text-muted"))
                                .truncate()
                                .literal_direction(),
                        ),
                ),
        )
        .child(row().center_y().separate(Space::Xs).children(actions))
}

/// Card heading row for Remote Access sections with a leading icon and optional right-aligned control.
pub fn remote_card_header(icon_key: &str, title: &str, trailing: Option<El>) -> El {
    let glyph = match icon_key {
        "shield-check" => &icons::SHIELD_CHECK,
        "network" => &icons::NETWORK,
        "monitor-up" => &icons::MONITOR_UP,
        "server" => &icons::SERVER,
        "message-square" => &crate::shell::icons::CONVERSATION,
        _ => &icons::INFO,
    };
    SectionHeader::new(title)
        .scale(HeaderScale::Card)
        .icon(glyph)
        .maybe_trailing(trailing)
        .build()
}

/// Direct HTTPS pairing row: single horizontal row on desktop (title left, picker + action right),
/// stacked compactly only when `stacked_controls()` is active.
pub fn remote_direct_pairing_row(title: &str, picker: El, action: El) -> El {
    if super::stacked_controls() {
        return col()
            .key("remote-direct-pairing")
            .full_width()
            .min_w(0.0)
            .py(4.0)
            .separate(Space::Xs)
            .child(text(title).font(setting_label_style()).wrap())
            .child(el().full_width().min_w(0.0).child(picker))
            .child(layout::action_row().child(action));
    }
    row()
        .key("remote-direct-pairing")
        .full_width()
        .min_w(0.0)
        .py(5.0)
        .center_y()
        .justify_between()
        .flex_wrap()
        .separate(Space::Md)
        .child(text(title).font(setting_label_style()).shrink().wrap())
        .child(
            row()
                .shrink()
                .min_w(0.0)
                .center_y()
                .flex_wrap()
                .separate(Space::Sm)
                .child(picker)
                .child(action),
        )
}

/// Paired device card: metadata stack with trailing actions on wide layouts,
/// stacked compactly when `stacked_controls()` is active.
pub fn remote_device_card(
    name: &str,
    origin: &str,
    approved: Option<&str>,
    detail: &str,
    detail_status: bool,
    action: El,
) -> El {
    let t = tokens(layout::dark());
    let copy = col()
        .shrink()
        .min_w(0.0)
        .separate(Space::Xxs)
        .child(
            text(name)
                .font(setting_label_style())
                .color(t.color("text-primary"))
                .wrap()
                .content_direction(),
        )
        .child(
            text(origin)
                .text_role(TextRole::Small)
                .color(t.color("text-muted"))
                .wrap(),
        )
        .children(approved.map(|line| {
            text(line)
                .text_role(TextRole::Small)
                .color(t.color("text-muted"))
                .wrap()
        }))
        .child(
            text(detail)
                .text_role(TextRole::Small)
                .color(t.color("text-muted"))
                .role(if detail_status { "status" } else { "text" })
                .wrap()
                .literal_direction(),
        );
    let body = if super::stacked_controls() {
        col()
            .full_width()
            .min_w(0.0)
            .separate(Space::Xs)
            .child(copy.full_width())
            .child(layout::action_row().min_w(0.0).child(action))
    } else {
        row()
            .full_width()
            .min_w(0.0)
            .center_y()
            .justify_between()
            .flex_wrap()
            .separate(Space::Md)
            .child(copy.grow(1.0))
            .child(action)
    };
    Card::inset()
        .pad_style(CardPadding::Compact)
        .no_gap()
        .child(body)
        .build()
}

/// Intrinsic-width row of actions aligned to the right of a paired device card.
pub fn remote_device_actions(actions: impl IntoIterator<Item = El>) -> El {
    row()
        .shrink()
        .min_w(0.0)
        .center_y()
        .flex_wrap()
        .separate(Space::Xs)
        .children(actions)
}

/// Summary row pairing stacked copy lines on the left with an intrinsic-width action on the right
/// (matching Solid `.settings-password-summary-row`).
pub fn remote_summary_row(lines: impl IntoIterator<Item = El>, action: Option<El>) -> El {
    row()
        .full_width()
        .min_w(0.0)
        .center_y()
        .justify_between()
        .flex_wrap()
        .separate(Space::Md)
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .separate(Space::Xxs)
                .children(lines),
        )
        .children(action)
}

/// Reachable address card: URL and scope metadata on the left, action buttons aligned on the right
/// (wrapping cleanly on narrow widths), with optional QR code and error below.
pub fn remote_address_card(
    key: String,
    url: &str,
    subtitle: &str,
    actions: impl IntoIterator<Item = El>,
    qr: Option<El>,
    error: Option<El>,
) -> El {
    let t = tokens(layout::dark());
    let main_row = row()
        .full_width()
        .min_w(0.0)
        .center_y()
        .justify_between()
        .flex_wrap()
        .separate(Space::Sm)
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .separate(Space::Xxs)
                .child(
                    text(url)
                        .text_role(TextRole::Mono)
                        .color(t.color("text-primary"))
                        .wrap()
                        .literal_direction(),
                )
                .child(
                    text(subtitle)
                        .text_role(TextRole::Small)
                        .color(t.color("text-muted"))
                        .wrap(),
                ),
        )
        .child(
            row()
                .shrink()
                .min_w(0.0)
                .center_y()
                .flex_wrap()
                .separate(Space::Xs)
                .children(actions),
        );
    let body = col()
        .full_width()
        .min_w(0.0)
        .separate(Space::Sm)
        .child(main_row)
        .children(qr.map(|code| row().full_width().center().child(code)))
        .children(error);
    Card::inset()
        .key(key)
        .pad_style(CardPadding::Compact)
        .no_gap()
        .child(body)
        .build()
}

/// Full-width bordered disclosure bar for secondary reachable addresses matching Solid
/// `.remote-address-disclosure-trigger` (centered label, trailing animated chevron).
pub fn remote_address_disclosure_toggle<S: 'static>(
    key: &str,
    label: &str,
    expanded: bool,
    on_toggle: impl Fn(&mut S) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let arrow = crate::disclosure::chevron_rtl(expanded, 14.0).color(t.color("text-secondary"));
    let trigger = row()
        .cursor(rune::Cursor::Pointer)
        .full_width()
        .min_w(0.0)
        .min_h(36.0)
        .px(t.space(Space::Sm).px())
        .py(t.space(Space::Xs).px())
        .center_y()
        .justify_between()
        .separate(Space::Sm)
        .fill(t.color("surface-inset"))
        .border(1.0, t.color("border-base"))
        .child(el().w(16.0).a11y_hidden())
        .child(
            row().grow(1.0).shrink().min_w(0.0).center().child(
                text(label)
                    .font(setting_label_style())
                    .color(t.color("text-primary"))
                    .wrap()
                    .a11y_hidden(),
            ),
        )
        .child(el().size(16.0, 16.0).center().a11y_hidden().child(arrow));
    crate::disclosure::Disclosure::new(expanded)
        .key(key)
        .label(label)
        .focus_ring(crate::disclosure::FocusRing::Outset)
        .trigger(trigger)
        .on_toggle(on_toggle)
        .build_trigger()
}
