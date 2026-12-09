use super::{icons, legacy_scale, setting_label_style};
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
    crate::git_panel::icon_button(
        &crate::git_panel::REFRESH_CW,
        label,
        disabled,
        None,
        move |s, _| press(s),
    )
}

pub fn remote_header(title: &str, subtitle: &str, scope_badge: El, refresh: El) -> El {
    SectionHeader::new(title)
        .scale(HeaderScale::Card)
        .legacy_scale(legacy_scale())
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
) -> El {
    let t = tokens(layout::dark());
    let dot_tone = match tone {
        "connected" => DotTone::Success,
        "connecting" => DotTone::Warning,
        "error" => DotTone::Danger,
        _ => DotTone::Stopped,
    };
    let content = row()
        .full_width()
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
                .child(
                    text(subtitle)
                        .text_role(if subtitle_mono {
                            TextRole::Mono
                        } else {
                            TextRole::Small
                        })
                        .color(t.color("text-muted"))
                        .wrap()
                        .literal_direction(),
                ),
        );
    Card::inset()
        .key("remote-control-status-card")
        .pad_style(CardPadding::Compact)
        .no_gap()
        .child(content)
        .build()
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
        "refresh-cw" => &crate::git_panel::REFRESH_CW,
        _ => &icons::SERVER,
    };
    let control_h = tokens(layout::dark()).number("control-height").px();
    if icon_key == "trash-2" {
        return crate::icon_button::IconButton::danger(glyph, label)
            .size(control_h)
            .icon_size(16.0)
            .surface(crate::icon_button::IconButtonSurface::Bordered {
                fill_role: "surface-control",
                border_width: 1.0,
            })
            .disabled(disabled)
            .disabled_opacity(0.55)
            .activate_on_space(false)
            .on_press_tx(move |s, _| press(s))
            .build();
    }
    crate::primitives::control_icon_button(
        glyph,
        label,
        control_h,
        disabled,
        0.55,
        false,
        move |s, _| press(s),
    )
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
                                .content_direction()
                                .truncate(),
                        )
                        .child(
                            text(subtitle)
                                .text_role(TextRole::Mono)
                                .color(t.color("text-muted"))
                                .literal_direction()
                                .truncate(),
                        ),
                ),
        )
        .child(row().center_y().separate(Space::Xs).children(actions))
}
