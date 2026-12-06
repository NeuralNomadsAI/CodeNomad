use super::{blend, card_title, icons, setting_label_style};
use crate::{
    Length, Space, TextRole,
    layout::{self, Layout},
    tokens,
};
use rune::{El, col, el, row, text};

pub fn server_scope_badge(label: &str) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let accent = t.color("accent-primary");
    el().px(8.0)
        .py(3.0)
        .radius(t.length(Length::ChipRadius).px())
        .fill(blend(accent, t.color("surface-inset"), 0.12))
        .child(text(label).text_role(TextRole::Small).color(accent))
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
    let t = tokens(layout::dark());
    row()
        .full_width()
        .min_w(0.0)
        .flex_wrap()
        .justify_between()
        .separate(Space::Sm)
        .child(
            row()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .separate(Space::Sm)
                .child(
                    el().pt(2.0)
                        .a11y_hidden()
                        .child(rune::icon(&icons::MONITOR_UP, 16.0).color(t.color("text-muted"))),
                )
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .separate(Space::Xxs)
                        .child(card_title(title))
                        .child(
                            text(subtitle)
                                .text_role(TextRole::Small)
                                .color(t.color("text-muted"))
                                .wrap(),
                        ),
                ),
        )
        .child(
            row()
                .center_y()
                .separate(Space::Sm)
                .child(scope_badge)
                .child(refresh),
        )
}

pub fn remote_status_card(
    tone: &str,
    state_label: &str,
    info: Option<El>,
    subtitle: &str,
    subtitle_mono: bool,
) -> El {
    let t = tokens(layout::dark());
    let dot_color = match tone {
        "connected" => t.color("status-success"),
        "connecting" => t.color("status-warning"),
        "error" => t.color("status-error"),
        _ => t.color("text-muted"),
    };
    row()
        .key("remote-control-status-card")
        .full_width()
        .min_w(0.0)
        .fill(t.color("surface-inset"))
        .border(1.0, t.color("border-base"))
        .pad(Space::Sm)
        .separate(Space::Sm)
        .child(
            el().pt(5.0)
                .a11y_hidden()
                .child(el().size(8.0, 8.0).fill(dot_color)),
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
        )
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
