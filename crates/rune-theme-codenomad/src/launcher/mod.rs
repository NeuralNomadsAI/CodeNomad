//! Theme primitives for the CodeNomad New tab / Home launcher view.
pub mod dialogs;
mod icons;
pub mod menu;
mod stacked;
pub use crate::shell::icons::GLOBE;
pub use icons::{
    BRAND_LOGO, BRAND_LOGO_BACKING, DISCORD, FOLDER, GIT_BRANCH, GITHUB, HEART, LAPTOP,
    MONITOR_SMARTPHONE, PLUS, SCAN_QR_CODE, STAR, TRASH,
};
pub use stacked::{
    BROWSE_CARD_KEY, RECENT_CARD_KEY, StackedMetrics, measure_stacked, solve_stacked_heights,
};
pub type SourceIcon = rune::Icon;

use crate::{
    Length, Space, TextRole, field_kit, kit,
    layout::{self, Layout, dark},
    tokens,
};
use rune::{Color, El, Icon, ScrollSpec, TextStyle, Tx, col, icon, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize};
use std::rc::Rc;

/// Mirrors `@media (max-width: 639px)` in `styles/components/folder-home.css`.
pub const MOBILE_BREAKPOINT: f32 = 640.0;
/// Mirrors `@media (min-width: 768px)` in `styles/components/folder-home.css`.
pub const CORNER_ACTIONS_BREAKPOINT: f32 = 768.0;
const SHELL_MAX_WIDTH: f32 = 960.0;
const LOGO_SIZE: f32 = 64.0;
const HERO_TITLE_SIZE: f32 = 28.0;
const LAUNCHER_HEADING_SIZE: f32 = 12.5;
const OPEN_BADGE_FONT_SIZE: f32 = 10.0;
const OPEN_BADGE_TRACKING: f32 = 0.5;
const LINK_BUTTON_HEIGHT: f32 = 34.0;
const LINK_ICON_SIZE: f32 = 16.0;
const LINK_CAPTION_GAP: f32 = 6.0;
pub(crate) const PANEL_MIN_HEIGHT: f32 = 256.0;

pub fn viewport_width<S>(cx: &rune::Cx<S>, fallback: f32) -> f32 {
    let window_w = cx.window_size().0;
    if window_w.is_finite() && window_w > 0.0 {
        window_w
    } else {
        fallback
    }
}

pub fn is_stacked(viewport_width: f32) -> bool {
    viewport_width > 0.0 && viewport_width < MOBILE_BREAKPOINT
}

pub fn uses_corner_actions(viewport_width: f32) -> bool {
    viewport_width <= 0.0 || viewport_width >= CORNER_ACTIONS_BREAKPOINT
}

pub fn menu_icon(glyph: &'static Icon) -> El {
    let t = tokens(dark());
    let size = t.length(Length::Icon).px();
    icon(glyph, size).color(t.color("text-secondary"))
}

pub fn menu_viewport_width(width: f32) -> f32 {
    if width > 0.0 { width } else { 1024.0 }
}

pub fn hinted_literal_field(edit: &rune::TextEdit, hint: &str) -> rune_kit::TextInput {
    layout::literal_field(edit).placeholder(hint)
}

pub fn recent_header_right(
    retry: Option<El>,
    source_glyph: &'static Icon,
    source_label: &str,
) -> El {
    let source = source_indicator(source_glyph, source_label);
    match retry {
        Some(retry) => row()
            .center_y()
            .separate(Space::Sm)
            .child(retry)
            .child(source),
        None => source,
    }
}

pub fn shell(
    stacked: bool,
    corner_actions: bool,
    actions: Option<El>,
    hero: El,
    main: El,
    status: Option<El>,
    footer: Option<El>,
) -> El {
    let t = tokens(dark());
    let pad_x = if stacked {
        t.space(Space::Md).px()
    } else {
        t.space(Space::Xl).px()
    };
    let pad_y = if stacked {
        t.space(Space::Md).px()
    } else {
        t.space(Space::Lg).px()
    };
    let (inline_actions, pinned_actions) = if corner_actions {
        (
            None,
            actions.map(|bar| {
                bar.key(stacked::ACTIONS_KEY)
                    .px(t.space(Space::Xl).px())
                    .pin(Some(0.0), Some(t.space(Space::Lg).px()), Some(0.0), None)
            }),
        )
    } else {
        (actions.map(|bar| bar.key(stacked::ACTIONS_KEY)), None)
    };
    let hero_wrap = col().key(stacked::HERO_KEY).full_width().child(hero);
    let status_wrap = status.map(|block| col().key(stacked::STATUS_KEY).full_width().child(block));
    let footer_wrap = footer.map(|bar| col().key(stacked::FOOTER_KEY).full_width().child(bar));
    let inner = col()
        .key("launcher-home-shell")
        .full_width()
        .max_w(SHELL_MAX_WIDTH)
        .separate(Space::Md)
        .children(inline_actions)
        .child(hero_wrap)
        .child(main.grow(1.0))
        .children(status_wrap)
        .children(footer_wrap);
    let container = row()
        .full_width()
        .grow(1.0)
        .justify_center()
        .px(pad_x)
        .py(pad_y)
        .child(inner)
        .children(pinned_actions);
    let scroll_body = col()
        .key(stacked::VIEWPORT_KEY)
        .full_width()
        .remaining()
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(container);
    col()
        .key("launcher-home-root")
        .full_width()
        .full_height()
        .min_h(0.0)
        .fill(t.color("surface-shade-light"))
        .child(scroll_body)
}

pub struct VersionReleaseLink<'a, S> {
    pub label: &'a str,
    pub tooltip: &'a str,
    pub on_open: Box<dyn Fn(&mut S, &mut Tx) + 'static>,
}

pub fn version_pill<S: 'static>(
    label: Option<&str>,
    release: Option<VersionReleaseLink<'_, S>>,
) -> El {
    let t = tokens(dark());
    let focus_w = t.metric("windowIconFocus", "outlineWidth").px();
    let focus_o = t.metric("windowIconFocus", "outlineOffset").px();
    let mut bar = row()
        .key("launcher-version-pill")
        .full_width()
        .center()
        .gap(t.space(Space::Sm).px());
    if let Some(version_text) = label.filter(|s| !s.is_empty()) {
        bar = bar.child(
            text(version_text)
                .text_role(TextRole::Small)
                .color(t.color("text-muted"))
                .truncate(),
        );
    }
    if let Some(link) = release {
        if label.is_some_and(|s| !s.is_empty()) {
            bar = bar.child(
                text("·")
                    .text_role(TextRole::Small)
                    .color(t.color("text-muted"))
                    .a11y_hidden(),
            );
        }
        let action = Rc::new(link.on_open);
        let on_press = action.clone();
        bar = bar.child(
            row()
                .key("launcher-version-release-link")
                .role("link")
                .focusable(true)
                .label(link.label)
                .help(link.tooltip)
                .focus_ring(focus_w, focus_o, t.color("focus-ring-color"))
                .on_press_tx(move |s, tx| on_press(s, tx))
                .on_key(layout::enter_action(action))
                .child(
                    text(link.label)
                        .text_role(TextRole::Small)
                        .color(t.color("text-primary")),
                ),
        );
    }
    bar
}

pub fn top_actions(left: Option<El>, right: Option<El>) -> El {
    let mut bar = row().full_width().center_y().separate(Space::Sm);
    if let Some(left) = left {
        bar = bar.child(left);
    }
    bar = bar.child(rune::el().grow(1.0));
    if let Some(right) = right {
        bar = bar.child(right);
    }
    bar
}

pub fn top_action_button<S: 'static>(
    key: &str,
    glyph: &'static Icon,
    label: &str,
    help: String,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(dark());
    let min_h = t.length(Length::ControlSmall).px();
    let font_size = t.number("font-size-xs").px();
    let label_style = TextStyle::new(font_size, t.number("font-weight-medium").px())
        .lh(font_size * t.number("line-height-normal").px());
    let ink = t.color(if disabled {
        "text-muted"
    } else {
        "text-secondary"
    });
    let focus_w = t.metric("windowIconFocus", "outlineWidth").px();
    let focus_o = t.metric("windowIconFocus", "outlineOffset").px();
    let mut btn = row()
        .key(key.to_owned())
        .role("button")
        .label(label)
        .help(help)
        .disabled(disabled)
        .focusable(!disabled)
        .min_h(min_h)
        .px(t.space(Space::Sm).px())
        .center()
        .gap(t.space(Space::Xs).px())
        .radius(0.0)
        .fill(t.color("surface-control"))
        .border(1.0, t.color("border-base"))
        .border_layout()
        .focus_ring(focus_w, focus_o, t.color("focus-ring-color"))
        .child(icon(glyph, LINK_ICON_SIZE).color(ink).a11y_hidden())
        .child(text(label).font(label_style).color(ink));
    if disabled {
        btn
    } else {
        let action = Rc::new(press);
        let on_press = action.clone();
        btn = btn
            .hover(t.color("surface-interactive-hover"))
            .on_press_tx(move |s, tx| on_press(s, tx))
            .on_key(layout::enter_action(action));
        btn
    }
}

pub fn hero(logo_alt: &str, title: &str, links: Vec<El>) -> El {
    let is_dark = dark();
    let t = tokens(is_dark);
    // Match `CodeNomad-Logo-OnDark.svg` (#fff mark on #000 hex backing) and `OnLight` inverse.
    let (backing_color, mark_color) = if is_dark {
        (Color::BLACK, Color::WHITE)
    } else {
        (Color::WHITE, Color::BLACK)
    };
    let logo = rune::el()
        .key("launcher-hero-logo")
        .w(LOGO_SIZE)
        .h(LOGO_SIZE)
        .role("img")
        .label(logo_alt)
        .child(
            icon(&BRAND_LOGO_BACKING, LOGO_SIZE)
                .key("launcher-hero-logo-backing")
                .absolute(0.0, 0.0)
                .color(backing_color)
                .a11y_hidden(),
        )
        .child(
            icon(&BRAND_LOGO, LOGO_SIZE)
                .key("launcher-hero-logo-mark")
                .absolute(0.0, 0.0)
                .color(mark_color)
                .a11y_hidden(),
        );
    let title_style = TextStyle::new(HERO_TITLE_SIZE, t.number("font-weight-semibold").px())
        .lh(HERO_TITLE_SIZE * t.number("line-height-tight").px());
    let mut link_bar = row().center_y().separate(Space::Sm);
    for link in links {
        link_bar = link_bar.child(link);
    }
    col()
        .full_width()
        .items_center()
        .separate(Space::Sm)
        .child(logo)
        .child(
            text(title)
                .key("launcher-hero-title")
                .font(title_style)
                .color(t.color("text-primary"))
                .role("heading"),
        )
        .child(link_bar)
}

pub fn link_button<S: 'static>(
    key: &str,
    glyph: &'static Icon,
    label_text: Option<&str>,
    a11y_label: &str,
    tooltip: &str,
    compact_caption: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(dark());
    let action = Rc::new(press);
    let on_press = action.clone();
    let mut btn = row()
        .h(LINK_BUTTON_HEIGHT)
        .min_w(LINK_BUTTON_HEIGHT)
        .center()
        .gap(LINK_CAPTION_GAP)
        .fill(t.color("surface-control"))
        .border(1.0, t.color("border-base"))
        .hover(t.color("surface-hover"))
        .role("button")
        .help(tooltip)
        .on_press_tx(move |s, tx| on_press(s, tx))
        .on_key(layout::enter_action(action))
        .key(key.to_owned())
        .child(
            icon(glyph, LINK_ICON_SIZE)
                .color(t.color("text-primary"))
                .a11y_hidden(),
        );
    match label_text {
        Some(caption) => {
            let size = t
                .number(if compact_caption {
                    "font-size-sm"
                } else {
                    "font-size-base"
                })
                .px();
            let weight = t.number("font-weight-medium").px();
            let line_height = size * t.number("line-height-normal").px();
            let caption_style = TextStyle::new(size, weight).lh(line_height);
            btn = btn.px(t.space(Space::Md).px()).child(
                text(caption)
                    .font(caption_style)
                    .color(t.color("text-primary")),
            );
            if caption != a11y_label {
                btn = btn.label(a11y_label).description(caption);
            }
            btn
        }
        None => btn.label(a11y_label),
    }
}

pub fn columns(stacked: bool, stacked_metrics: StackedMetrics, left: El, right: El) -> El {
    if stacked {
        let browse = left.h(stacked_metrics.browse_height.unwrap_or(PANEL_MIN_HEIGHT));
        let recent = right.h(stacked_metrics.recent_height.unwrap_or(PANEL_MIN_HEIGHT));
        col()
            .key(stacked::STACKED_COLUMNS_KEY)
            .full_width()
            .min_h(stacked::stacked_main_min_height())
            .separate(Space::Md)
            .instant_changes()
            .child(browse)
            .child(recent)
    } else {
        row()
            .key("launcher-home-columns-desktop")
            .full_width()
            .min_h(PANEL_MIN_HEIGHT)
            .separate(Space::Md)
            .instant_changes()
            .child(col().grow(1.0).shrink().min_w(0.0).child(left.remaining()))
            .child(col().grow(1.0).shrink().min_w(0.0).child(right.remaining()))
    }
}

pub fn single_column(card: El) -> El {
    col()
        .full_width()
        .items_center()
        .child(card.full_width().max_w(480.0))
}

#[allow(clippy::too_many_arguments)]
pub fn card(
    key: &str,
    aria_label: &str,
    title: &str,
    count: Option<String>,
    header_right: Option<El>,
    body: El,
    footer: Option<El>,
    scrollable: bool,
) -> El {
    let t = tokens(dark());
    let pad_x = t.space(Space::Md).px();
    let pad_y = t.space(Space::Sm).px();
    let title_style = TextStyle::new(LAUNCHER_HEADING_SIZE, t.number("font-weight-semibold").px())
        .lh(LAUNCHER_HEADING_SIZE * t.number("line-height-tight").px());
    let mut title_block = col().shrink().min_w(0.0).separate(Space::Xxs).child(
        text(title)
            .key(format!("{key}-title"))
            .font(title_style)
            .color(t.color("text-primary"))
            .role("heading")
            .truncate(),
    );
    if let Some(count) = count {
        title_block = title_block.child(
            text(count)
                .key(format!("{key}-count"))
                .text_role(TextRole::Small)
                .color(t.color("text-muted"))
                .truncate(),
        );
    }
    let mut header = row()
        .key(format!("{key}-header"))
        .full_width()
        .min_h(50.0)
        .center_y()
        .justify_between()
        .px(pad_x)
        .py(pad_y)
        .separate(Space::Sm)
        .fill(t.color("surface-secondary"))
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"))
        .child(title_block);
    if let Some(right) = header_right {
        header = header.child(right);
    }
    let body_wrap = if scrollable {
        col()
            .key(format!("{key}-scroll"))
            .full_width()
            .remaining()
            .min_h(0.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(col().key(format!("{key}-content")).full_width().child(body))
    } else {
        col().full_width().min_h(0.0).child(body)
    };
    let mut panel = col()
        .key(key.to_owned())
        .full_width()
        .min_w(0.0)
        .min_h(0.0)
        .fill(t.color("surface-canvas"))
        .border(1.0, t.color("border-base"))
        .role("region")
        .label(aria_label)
        .child(header)
        .child(body_wrap);
    if let Some(footer) = footer {
        panel = panel.child(
            col()
                .key(format!("{key}-footer"))
                .full_width()
                .child(footer),
        );
    }
    panel
}

/// Borderless input kit for the Browse footer server-add field, matching `.server-add-field-input`.
pub fn server_add_input_kit(dark_mode: bool) -> rune_kit::Kit {
    let mut k = field_kit(dark_mode).clone();
    k.c.bg_base = Color::TRANSPARENT;
    k.c.surface_base = Color::TRANSPARENT;
    k.c.border_base = Color::TRANSPARENT;
    k.c.border_hover = Color::TRANSPARENT;
    k.c.border_focus = Color::TRANSPARENT;
    k.c.border_active = Color::TRANSPARENT;
    k.c.std_border = Color::TRANSPARENT;
    k.elevation = k.elevation.with_input(Vec::new());
    if let Some(field) = &mut k.metrics.field {
        field.focus_width = 0.0;
        field.padding_x = 0.0;
    }
    k
}

#[allow(clippy::too_many_arguments)]
pub fn server_add_field<S: 'static>(
    input: El,
    input_focused: bool,
    submit_key: &str,
    submit_label: &str,
    submit_disabled: bool,
    on_submit: impl Fn(&mut S, &mut Tx) + 'static,
    on_submit_hold: Option<Box<dyn Fn(&mut S, bool, &mut Tx) + 'static>>,
    error: Option<&str>,
    extra_option: Option<El>,
) -> El {
    let t = tokens(dark());
    let btn_size = t.length(Length::Control).px();
    let focus_w = t.metric("windowIconFocus", "outlineWidth").px();
    let focus_o = t.metric("windowIconFocus", "outlineOffset").px();
    let mut submit_btn = row()
        .key(submit_key.to_owned())
        .role("button")
        .label(submit_label)
        .help(submit_label)
        .disabled(submit_disabled)
        .focusable(!submit_disabled)
        .size(btn_size, btn_size)
        .center()
        .radius(0.0)
        .fill(Color::TRANSPARENT)
        .focus_ring(focus_w, focus_o, t.color("focus-ring-color"))
        .child(
            icon(&PLUS, LINK_ICON_SIZE)
                .color(t.color(if submit_disabled {
                    "text-muted"
                } else {
                    "text-secondary"
                }))
                .a11y_hidden(),
        );
    if !submit_disabled {
        let action = Rc::new(on_submit);
        let on_press = action.clone();
        submit_btn = submit_btn
            .hover(t.color("surface-interactive-hover"))
            .on_press_tx(move |s, tx| on_press(s, tx))
            .on_key(layout::enter_action(action));
        if let Some(on_hold) = on_submit_hold {
            submit_btn = submit_btn
                .touch_drag_axis(true)
                .on_drag(move |s: &mut S, drag, tx| match drag.phase {
                    rune::Phase::Down => {
                        on_hold(s, true, tx);
                        tx.instant();
                    }
                    rune::Phase::Move => tx.live_only(),
                    rune::Phase::Up => on_hold(s, false, tx),
                });
        }
    }
    let mut field_row = row()
        .key("launcher-server-add-row")
        .full_width()
        .center_y()
        .pl(t.space(Space::Sm).px())
        .gap(t.space(Space::Xs).px())
        .fill(t.color("surface-field"))
        .child(rune::el().grow(1.0).shrink().min_w(0.0).child(input))
        .child(submit_btn);
    field_row = if input_focused {
        field_row.border(1.0, t.color("focus-ring-color"))
    } else {
        field_row.border_sides([1.0, 0.0, 0.0, 0.0], t.color("border-base").alpha(0.5))
    };
    let mut root = col().full_width().min_w(0.0).child(field_row);
    if let Some(err) = error.filter(|s| !s.is_empty()) {
        root = root.child(
            row()
                .role("alert")
                .full_width()
                .px(t.space(Space::Sm).px())
                .py(t.space(Space::Xs).px())
                .child(error_text(err)),
        );
    }
    if let Some(option) = extra_option {
        root = root.child(
            row()
                .full_width()
                .px(t.space(Space::Sm).px())
                .pb(t.space(Space::Xs).px())
                .child(option),
        );
    }
    root
}

pub fn server_add_skip_tls<S: 'static>(
    key: &str,
    label: &str,
    checked: bool,
    disabled: bool,
    on_toggle: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(dark());
    let focus_w = t.metric("windowIconFocus", "outlineWidth").px();
    let focus_o = t.metric("windowIconFocus", "outlineOffset").px();
    let indicator = rune::el()
        .size(14.0, 14.0)
        .radius(0.0)
        .fill(if checked {
            t.color("accent-primary")
        } else {
            t.color("surface-field")
        })
        .border(
            1.0,
            t.color(if checked {
                "accent-primary"
            } else {
                "border-base"
            }),
        )
        .a11y_hidden();
    let mut item = row()
        .key(key.to_owned())
        .role("checkbox")
        .checked(checked)
        .label(label)
        .disabled(disabled)
        .focusable(!disabled)
        .center_y()
        .gap(t.space(Space::Sm).px())
        .focus_ring(focus_w, focus_o, t.color("focus-ring-color"))
        .child(indicator)
        .child(
            text(label)
                .text_role(TextRole::Small)
                .color(t.color("text-secondary")),
        );
    if !disabled {
        let action = Rc::new(on_toggle);
        let on_press = action.clone();
        item = item
            .on_press_tx(move |s, tx| on_press(s, tx))
            .on_key(move |s, key, tx| {
                let activate = matches!(key.key, rune::Key::Enter)
                    || matches!(&key.key, rune::Key::Text(text) if text == " ");
                if !activate || key.mods != rune::Mods::default() {
                    return false;
                }
                if !tx.key_repeat() {
                    action(s, tx);
                }
                true
            });
    }
    item
}

pub fn source_indicator(glyph: &'static Icon, label: &str) -> El {
    let t = tokens(dark());
    let size = t.length(Length::Icon).px();
    icon(glyph, size)
        .color(t.color("text-muted"))
        .role("img")
        .label(label)
        .help(label)
}

pub fn browse_row<S: 'static>(
    key: &str,
    glyph: &'static Icon,
    label: &str,
    meta: Option<&str>,
    help: Option<String>,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(dark());
    let icon_size = t.length(Length::Icon).px();
    let pad_x = t.space(Space::Md).px();
    let pad_y = t.space(Space::Sm).px();
    let mut content = row()
        .full_width()
        .center_y()
        .separate(Space::Sm)
        .min_w(0.0)
        .child(icon(glyph, icon_size).color(t.color("text-muted")))
        .child(
            text(label)
                .text_role(TextRole::Body)
                .color(if disabled {
                    t.color("text-muted")
                } else {
                    t.color("text-primary")
                })
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        );
    if let Some(meta) = meta {
        content = content.child(
            text(meta)
                .text_role(TextRole::Small)
                .color(t.color("text-muted"))
                .truncate(),
        );
    }
    let mut item = content
        .px(pad_x)
        .py(pad_y)
        .role("button")
        .label(label)
        .disabled(disabled)
        .key(key.to_owned());
    if let Some(help) = help {
        item = item.help(help);
    }
    if !disabled {
        let action = Rc::new(press);
        let on_press = action.clone();
        item = item
            .hover(t.color("menu-item-hover-bg"))
            .on_press_tx(move |s, tx| on_press(s, tx))
            .on_key(layout::enter_action(action));
    }
    item
}

pub fn inline_row(field: El, action: El) -> El {
    row()
        .full_width()
        .center_y()
        .separate(Space::Xs)
        .min_w(0.0)
        .child(rune::el().grow(1.0).shrink().min_w(0.0).child(field))
        .child(action)
}

pub fn open_badge_button<S: 'static>(
    key: &str,
    badge_text: &str,
    a11y_label: &str,
    help: &str,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(dark());
    let badge_font = TextStyle {
        tracking: OPEN_BADGE_TRACKING,
        ..TextStyle::new(OPEN_BADGE_FONT_SIZE, t.number("font-weight-medium").px()).lh(12.0)
    };
    let mut badge = row()
        .center_y()
        .px(t.space(Space::Sm).px())
        .py(2.0)
        .radius(0.0)
        .fill(t.color("surface-control"))
        .border(1.0, t.color("border-base"))
        .role("button")
        .label(a11y_label)
        .help(help)
        .disabled(disabled)
        .key(key.to_owned())
        .child(
            text(badge_text.to_uppercase())
                .font(badge_font)
                .color(if disabled {
                    t.color("text-muted")
                } else {
                    t.color("text-secondary")
                }),
        );
    if !disabled {
        let action = Rc::new(press);
        let on_press = action.clone();
        badge = badge
            .hover(t.color("surface-hover"))
            .on_press_tx(move |s, tx| on_press(s, tx))
            .on_key(layout::enter_action(action));
    }
    badge
}

#[allow(clippy::too_many_arguments)]
pub fn recent_row<S: 'static>(
    primary_key: &str,
    glyph: &'static Icon,
    display_name: &str,
    source_prefix: Option<&str>,
    display_path: &str,
    relative_time: Option<&str>,
    open_badge: Option<El>,
    open_elsewhere: Option<&str>,
    menu_trigger: El,
    a11y_label: &str,
    disabled: bool,
    on_open: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(dark());
    let icon_size = t.length(Length::Icon).px();
    let pad_x = t.space(Space::Md).px();
    let pad_y = t.space(Space::Sm).px();
    let small_size = t.number("font-size-xs").px();
    let mono_small = TextStyle::new(small_size, t.number("font-weight-regular").px())
        .lh(small_size * t.number("line-height-normal").px())
        .mono();

    let name_style = TextStyle::new(LAUNCHER_HEADING_SIZE, t.number("font-weight-semibold").px())
        .lh(LAUNCHER_HEADING_SIZE * t.number("line-height-normal").px());

    let mut title_line = row()
        .full_width()
        .center_y()
        .separate(Space::Sm)
        .min_w(0.0)
        .child(
            icon(glyph, icon_size)
                .color(t.color("text-muted"))
                .a11y_hidden(),
        )
        .child(
            text(display_name)
                .key(format!("{primary_key}-name"))
                .font(name_style)
                .color(if disabled {
                    t.color("text-muted")
                } else {
                    t.color("text-primary")
                })
                .truncate()
                .shrink()
                .min_w(0.0),
        );
    if let Some(badge) = open_badge {
        title_line = title_line.child(badge);
    }
    title_line = title_line.child(rune::el().grow(1.0));

    let mut meta_content = row()
        .grow(1.0)
        .shrink()
        .center_y()
        .separate(Space::Xs)
        .min_w(0.0)
        .key(format!("{primary_key}-meta"));
    if let Some(prefix) = source_prefix {
        meta_content = meta_content.child(
            text(prefix)
                .text_role(TextRole::Small)
                .color(t.color("text-muted"))
                .truncate(),
        );
    }
    meta_content = meta_content.child(
        text(display_path)
            .key(format!("{primary_key}-path"))
            .font(mono_small)
            .color(t.color("text-muted"))
            .literal_direction()
            .truncate()
            .grow(1.0)
            .shrink()
            .min_w(0.0),
    );
    if let Some(rel) = relative_time {
        meta_content = meta_content.child(
            text(rel)
                .text_role(TextRole::Small)
                .color(t.color("text-muted")),
        );
    }

    // Align line 2 under the project name in both LTR and RTL using the same icon width + gap.
    let path_line = row()
        .full_width()
        .center_y()
        .separate(Space::Sm)
        .min_w(0.0)
        .child(rune::el().w(icon_size).h(1.0).a11y_hidden())
        .child(meta_content);

    let mut primary = col()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .separate(Space::Xs)
        .py(pad_y)
        .role("button")
        .label(a11y_label)
        .help(open_elsewhere.unwrap_or(a11y_label))
        .disabled(disabled)
        .key(primary_key.to_owned())
        .child(title_line)
        .child(path_line);
    if let Some(elsewhere_label) = open_elsewhere {
        primary = primary.description(elsewhere_label);
    }
    if !disabled {
        let action = Rc::new(on_open);
        let on_press = action.clone();
        primary = primary
            .on_press_tx(move |s, tx| on_press(s, tx))
            .on_key(layout::enter_action(action));
    }

    let mut line = row()
        .full_width()
        .center_y()
        .separate(Space::Sm)
        .px(pad_x)
        .min_w(0.0)
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"))
        .role("listitem")
        .child(primary);
    if !disabled {
        line = line.hover(t.color("menu-item-hover-bg"));
    }
    if open_elsewhere.is_some() {
        line = line.child(
            rune::el()
                .key(format!("{primary_key}-open-elsewhere"))
                .size(8.0, 8.0)
                .radius(4.0)
                .fill(t.color("status-success"))
                .a11y_hidden(),
        );
    }
    line.child(menu_trigger)
}

pub fn empty_state(message: &str) -> El {
    let t = tokens(dark());
    col().full_width().pad(Space::Lg).items_center().child(
        text(message)
            .text_role(TextRole::Small)
            .color(t.color("text-muted"))
            .role("status")
            .wrap(),
    )
}

pub fn section_padding(content: El) -> El {
    col()
        .full_width()
        .pad(Space::Md)
        .separate(Space::Sm)
        .child(content)
}

pub fn error_text(message: &str) -> El {
    let t = tokens(dark());
    text(message)
        .text_role(TextRole::Small)
        .color(t.color("status-error"))
        .role("alert")
        .wrap()
}

pub fn status_text(message: &str) -> El {
    let t = tokens(dark());
    text(message)
        .text_role(TextRole::Small)
        .color(t.color("text-muted"))
        .role("status")
        .wrap()
}

pub struct ConnectAddressAction<'a, S> {
    pub key: &'a str,
    pub glyph: &'static Icon,
    pub label: &'a str,
    pub disabled: bool,
    pub on_press: Box<dyn Fn(&mut S, &mut Tx) + 'static>,
}

/// Renders the connect-form address field with an optional compact trailing icon action
/// (used on Android for the QR pairing scanner).
pub fn connect_address_row<S: 'static>(
    input: El,
    action: Option<ConnectAddressAction<'_, S>>,
) -> El {
    let Some(action) = action else {
        return input;
    };
    let t = tokens(dark());
    let btn_size = t.length(Length::Control).px();
    let focus_w = t.metric("windowIconFocus", "outlineWidth").px();
    let focus_o = t.metric("windowIconFocus", "outlineOffset").px();
    let mut btn = row()
        .key(action.key.to_owned())
        .role("button")
        .label(action.label)
        .help(action.label)
        .disabled(action.disabled)
        .focusable(!action.disabled)
        .size(btn_size, btn_size)
        .center()
        .radius(0.0)
        .fill(t.color("surface-control"))
        .border(1.0, t.color("border-base"))
        .border_layout()
        .focus_ring(focus_w, focus_o, t.color("focus-ring-color"))
        .child(
            icon(action.glyph, LINK_ICON_SIZE)
                .color(t.color(if action.disabled {
                    "text-muted"
                } else {
                    "text-primary"
                }))
                .a11y_hidden(),
        );
    if !action.disabled {
        let press = Rc::new(action.on_press);
        let on_press = press.clone();
        btn = btn
            .hover(t.color("surface-interactive-hover"))
            .on_press_tx(move |s, tx| on_press(s, tx))
            .on_key(layout::enter_action(press));
    }
    row()
        .full_width()
        .center_y()
        .separate(Space::Sm)
        .min_w(0.0)
        .child(rune::el().grow(1.0).shrink().min_w(0.0).child(input))
        .child(btn)
}

pub fn subtle_button<S: 'static>(
    key: &str,
    label: &str,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let action = Rc::new(press);
    let on_press = action.clone();
    let btn = Button::new(label)
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Small)
        .disabled(disabled)
        .on_press_tx(move |s, tx| on_press(s, tx))
        .build(&kit(dark()))
        .key(key.to_owned());
    if disabled {
        btn
    } else {
        btn.on_key(layout::enter_action(action))
    }
}
