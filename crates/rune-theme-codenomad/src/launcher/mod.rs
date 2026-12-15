//! Theme primitives for the CodeNomad New tab / Home launcher view.
pub mod dialogs;
mod icons;
mod remote;
mod stacked;
pub use crate::settings::icons::SERVER;
pub use crate::shell::icons::{GLOBE, PENCIL};
pub use icons::{
    ARROW_LEFT, ARROW_RIGHT, ARROW_UP, BRAND_LOGO, BRAND_LOGO_BACKING, DISCORD, FOLDER, GIT_BRANCH,
    GITHUB, HEART, LAPTOP, MONITOR_SMARTPHONE, PLUS, REFRESH_CW, SCAN_QR_CODE, TRASH,
};
pub use remote::{
    browse_folders_button, recent_empty_state, remote_error, remote_loading, remote_section,
    source_folder_action, source_row,
};
pub fn source_separator() -> rune::El {
    crate::primitives::horizontal_divider()
        .key("sidecars-separator")
        .a11y_hidden()
}
pub use stacked::{
    BROWSE_CARD_KEY, RECENT_CARD_KEY, StackedMetrics, measure_stacked, solve_stacked_heights,
};
pub type SourceIcon = rune::Icon;

use crate::{
    Length, Space, TextRole,
    button::{Button, ButtonSurface, ControlSize},
    icon_button::{IconButton, IconButtonProfile},
    layout::{self, Layout, dark},
    tokens,
};
use rune::{Color, El, Icon, ScrollSpec, TextStyle, Tx, col, icon, row, text};

/// Mirrors `@media (max-width: 639px)` in `styles/components/folder-home.css`.
pub const MOBILE_BREAKPOINT: f32 = 640.0;
const SHELL_MAX_WIDTH: f32 = 960.0;
const LOGO_SIZE: f32 = 64.0;
const HERO_TITLE_SIZE: f32 = 28.0;
const LAUNCHER_HEADING_SIZE: f32 = 12.5;
const LINK_BUTTON_HEIGHT: f32 = 34.0;
const LINK_ICON_SIZE: f32 = 16.0;
const OPEN_BADGE_FONT_SIZE: f32 = 10.0;
const OPEN_BADGE_TRACKING: f32 = 0.5;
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

pub fn menu_viewport_width(width: f32) -> f32 {
    if width > 0.0 { width } else { 1024.0 }
}

pub fn recent_header_right(retry: Option<El>, source: El) -> El {
    let Some(retry) = retry else { return source };
    row()
        .center_y()
        .separate(Space::Sm)
        .min_w(0.0)
        .shrink()
        .child(retry)
        .child(source)
}

pub fn shell(
    stacked: bool,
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
    let pad_y = t.space(Space::Md).px();
    let hero_wrap = col().key(stacked::HERO_KEY).full_width().child(hero);
    let status_wrap = status.map(|block| col().key(stacked::STATUS_KEY).full_width().child(block));
    let footer_wrap = footer.map(|bar| {
        col()
            .key(stacked::FOOTER_KEY)
            .full_width()
            .py(pad_y)
            .child(bar)
    });
    let inner = col()
        .key("launcher-home-shell")
        .full_width()
        .max_w(SHELL_MAX_WIDTH)
        .grow(1.0)
        .separate(Space::Md)
        .child(hero_wrap)
        .child(main.grow(1.0))
        .children(status_wrap)
        .children(footer_wrap);
    let container = col()
        .full_width()
        .grow(1.0)
        .items_center()
        .separate(Space::Md)
        .px(pad_x)
        .py(pad_y)
        .children(actions.map(|bar| bar.key(stacked::ACTIONS_KEY)))
        .child(inner);
    let scroll_body = col()
        .key(stacked::VIEWPORT_KEY)
        .full_width()
        .remaining()
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(container)
        .hover_scrollbar();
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
        let open = link.on_open;
        bar = bar.child(
            Button::link(link.label)
                .navigation_link(true)
                .control_size(ControlSize::Small)
                .help(link.tooltip)
                .key("launcher-version-release-link")
                .on_press_tx(move |s, tx| open(s, tx))
                .build(),
        );
    }
    bar
}

pub fn top_actions(left: Option<El>, right: Option<El>) -> El {
    let mut bar = row()
        .full_width()
        .center_y()
        .flex_wrap()
        .separate(Space::Sm);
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
    Button::secondary(label)
        .surface(ButtonSurface::Canvas)
        .control_size(ControlSize::Large)
        .icon(glyph)
        .icon_size(LINK_ICON_SIZE)
        .help(help)
        .disabled(disabled)
        .key(key)
        .on_press_tx(press)
        .build()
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

pub enum LinkGlyph {
    Icon(&'static Icon),
    Stars,
}

pub fn link_button<S: 'static>(
    key: &str,
    glyph: LinkGlyph,
    label_text: Option<&str>,
    a11y_label: &str,
    tooltip: &str,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let Some(caption) = label_text else {
        let button = match glyph {
            LinkGlyph::Icon(glyph) => IconButton::action(glyph, a11y_label),
            LinkGlyph::Stars => crate::favorite_star::action(a11y_label),
        };
        return button
            .profile(IconButtonProfile::ControlToolbar)
            .key(key)
            .help(tooltip)
            .size(LINK_BUTTON_HEIGHT)
            .icon_size(LINK_ICON_SIZE)
            .activate_on_space(true)
            .on_press_tx(press)
            .build();
    };
    let mut btn = Button::secondary(caption)
        .help(tooltip)
        .key(key)
        .on_press_tx(press);
    btn = match glyph {
        LinkGlyph::Icon(glyph) => btn.icon(glyph).icon_size(LINK_ICON_SIZE),
        LinkGlyph::Stars => btn.leading(crate::favorite_star::mark(false, LINK_ICON_SIZE)),
    };
    if caption != a11y_label {
        btn = btn.accessible_label(a11y_label).description(caption);
    }
    btn.build().h(LINK_BUTTON_HEIGHT).min_w(LINK_BUTTON_HEIGHT)
}

pub fn columns(stacked: bool, stacked_metrics: StackedMetrics, left: El, right: El) -> El {
    if stacked {
        let browse = left.h(stacked_metrics
            .browse_height
            .unwrap_or(PANEL_MIN_HEIGHT.max(stacked_metrics.browse_min)));
        let recent = right.h(stacked_metrics.recent_height.unwrap_or(PANEL_MIN_HEIGHT));
        col()
            .key(stacked::STACKED_COLUMNS_KEY)
            .full_width()
            .min_h(stacked_metrics.stacked_min())
            .separate(Space::Md)
            .instant_changes()
            .child(browse)
            .child(recent)
    } else {
        row()
            .key("launcher-home-columns-desktop")
            .full_width()
            .min_h(PANEL_MIN_HEIGHT.max(stacked_metrics.browse_min))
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
    card_with_toolbar(
        key,
        aria_label,
        title,
        count,
        header_right,
        None,
        body,
        footer,
        scrollable,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn card_with_toolbar(
    key: &str,
    aria_label: &str,
    title: &str,
    count: Option<String>,
    header_right: Option<El>,
    toolbar: Option<El>,
    body: El,
    footer: Option<El>,
    scrollable: bool,
) -> El {
    let t = tokens(dark());
    let pad_x = t.space(Space::Md).px();
    let pad_y = t.space(Space::Sm).px();
    // Both headers reserve the touch target of the optional server info button.
    let header_min = if layout::touch_controls() {
        50.0_f32.max(t.length(Length::TouchTarget).px() + 2.0 * pad_y)
    } else {
        50.0
    };
    let header_content = crate::section_header::SectionHeader::new(title)
        .scale(crate::section_header::HeaderScale::Launcher)
        .title_key(format!("{key}-title"))
        .maybe_subtitle(count)
        .subtitle_key(format!("{key}-count"))
        .truncate_title(true)
        .wrap_row(false)
        .maybe_trailing(header_right)
        .build();
    let header = row()
        .key(format!("{key}-header"))
        .full_width()
        .min_h(header_min)
        .center_y()
        .px(pad_x)
        .py(pad_y)
        .fill(t.color("surface-secondary"))
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"))
        .child(header_content);
    let toolbar_el = toolbar.map(|toolbar| {
        col()
            .key(format!("{key}-toolbar"))
            .full_width()
            .child(toolbar)
    });
    let body_wrap = if scrollable {
        crate::layout::thin_scroll_bar(
            col()
                .key(format!("{key}-scroll"))
                .full_width()
                .remaining()
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(col().key(format!("{key}-content")).full_width().child(body)),
        )
    } else {
        col().full_width().min_h(0.0).child(body)
    };
    let footer_el = footer.map(|footer| {
        col()
            .key(format!("{key}-footer"))
            .full_width()
            .child(footer)
    });
    crate::card::Card::canvas()
        .key(key)
        .role("region")
        .label(aria_label)
        .pad_style(crate::card::CardPadding::None)
        .no_gap()
        .min_height_px(0.0)
        .child(header)
        .maybe_child(toolbar_el)
        .child(body_wrap)
        .maybe_child(footer_el)
        .build()
}

#[allow(clippy::too_many_arguments)]
pub fn server_add_field<S: 'static>(
    input: rune_kit::TextInput,
    input_key: &str,
    submit_key: &str,
    submit_label: &str,
    submit_disabled: bool,
    on_submit: impl Fn(&mut S, &mut Tx) + 'static,
    on_submit_hold: Option<Box<dyn Fn(&mut S, bool, &mut Tx) + 'static>>,
    error: Option<&str>,
    extra_option: Option<El>,
) -> El {
    let t = tokens(dark());
    let btn_size = crate::search_field::FieldSize::Compact.height(dark(), layout::touch_controls());
    let mut submit_btn = IconButton::action(&PLUS, submit_label)
        .key(submit_key)
        .size(btn_size)
        .icon_size(LINK_ICON_SIZE)
        .disabled(submit_disabled)
        .on_press_tx(on_submit)
        .build();
    if !submit_disabled && let Some(on_hold) = on_submit_hold {
        submit_btn =
            submit_btn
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
    let field_row = crate::search_field::SearchField::row(input, input_key)
        .without_leading_icon()
        .row_key("launcher-server-add-row")
        .trailing(submit_btn)
        .bottom_border("border-row")
        .build();
    let pad_x = t.space(Space::Md).px();
    let mut root = col().full_width().min_w(0.0).child(field_row);
    if let Some(err) = error.filter(|s| !s.is_empty()) {
        root = root.child(
            row()
                .full_width()
                .px(pad_x)
                .py(t.space(Space::Xs).px())
                .child(crate::feedback::inline_error(err)),
        );
    }
    if let Some(option) = extra_option {
        root = root.child(
            row()
                .full_width()
                .px(pad_x)
                .py(t.space(Space::Xs).px())
                .child(option),
        );
    }
    root
}

pub fn server_indicator<S: 'static>(
    label: &str,
    help: &str,
    open: bool,
    toggle: impl Fn(&mut S) + 'static,
) -> El {
    crate::info_trigger::icon_tip(
        &SERVER,
        tokens(dark()).length(Length::Icon).px(),
        label,
        help,
        open,
        toggle,
    )
}

pub fn source_indicator(glyph: &'static Icon, label: &str) -> El {
    let t = tokens(dark());
    let size = t.length(Length::Icon).px();
    icon(glyph, size)
        .key("recent-source-indicator")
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
    let dark = dark();
    let t = tokens(dark);
    let icon_size = t.length(Length::Icon).px();
    let pad_x = t.space(Space::Md).px();
    let pad_y = t.space(Space::Sm).px();
    let mut item = crate::list_row::ListRow::button(label)
        .key(key)
        .selection(crate::list_row::RowSelection::Menu)
        .padding(pad_x, pad_y)
        .gap(t.space(Space::Sm).px())
        .disabled(disabled)
        .child(
            icon(glyph, icon_size)
                .color(t.color("text-muted"))
                .a11y_hidden(),
        )
        .child(crate::list_row::row_title(
            label,
            t.text(TextRole::Body),
            if disabled {
                t.color("text-muted")
            } else {
                t.color("text-primary")
            },
        ))
        .on_press_tx(press);
    if let Some(meta) = meta {
        item = item.child(
            text(meta)
                .text_role(TextRole::Small)
                .color(t.color("text-muted"))
                .truncate(),
        );
    }
    if let Some(help) = help {
        item = item.help(help);
    }
    item.build_for(dark)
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
    let badge = crate::chip::Chip::new(badge_text);
    let badge = if disabled {
        badge
            .tone(crate::chip::ChipTone::Control)
            .ink(t.color("text-muted"))
    } else {
        badge.tone(crate::chip::ChipTone::AccentSolid)
    };
    badge
        .key(key)
        .padding(t.space(Space::Sm).px(), 2.0)
        .square()
        .uppercase()
        .font(badge_font)
        .help(help)
        .hide_inner_text()
        .build_button(
            a11y_label,
            disabled,
            Some(t.color("accent-hover")),
            false,
            press,
        )
}

/// Shared display fields for a recent-tab row on both the New Tab page and the `+` popover.
pub struct RecentRow<'a> {
    pub key: &'a str,
    pub glyph: &'static Icon,
    pub display_name: &'a str,
    pub source_prefix: Option<&'a str>,
    pub display_path: &'a str,
    pub literal_subtitle: bool,
    pub relative_time: Option<&'a str>,
    pub open_badge: Option<El>,
    pub open_elsewhere: Option<&'a str>,
    pub a11y_label: &'a str,
    pub disabled: bool,
}

fn recent_row_content(item: RecentRow<'_>, primary: El, pad_right: f32) -> El {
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
            icon(item.glyph, icon_size)
                .color(t.color("text-muted"))
                .a11y_hidden(),
        )
        .child(
            text(item.display_name)
                .key(format!("{}-name", item.key))
                .font(name_style)
                .color(if item.disabled {
                    t.color("text-muted")
                } else {
                    t.color("text-primary")
                })
                .truncate()
                .shrink()
                .min_w(0.0)
                .a11y_hidden(),
        );
    if let Some(badge) = item.open_badge {
        title_line = title_line.child(badge);
    }
    title_line = title_line.child(rune::el().grow(1.0));

    let mut meta_content = row()
        .grow(1.0)
        .shrink()
        .center_y()
        .separate(Space::Xs)
        .min_w(0.0)
        .key(format!("{}-meta", item.key))
        .a11y_hidden();
    if let Some(prefix) = item.source_prefix {
        meta_content = meta_content.child(
            text(prefix)
                .text_role(TextRole::Small)
                .color(t.color("text-muted"))
                .truncate()
                .a11y_hidden(),
        );
    }
    let subtitle = if item.literal_subtitle {
        crate::list_row::row_literal(item.display_path, mono_small, t.color("text-muted"))
    } else {
        crate::list_row::row_title(
            item.display_path,
            t.text(TextRole::Small),
            t.color("text-muted"),
        )
    };
    meta_content = meta_content.child(subtitle.key(format!("{}-path", item.key)).a11y_hidden());
    if let Some(rel) = item.relative_time {
        meta_content = meta_content.child(
            text(rel)
                .text_role(TextRole::Small)
                .color(t.color("text-muted"))
                .a11y_hidden(),
        );
    }

    // Align line 2 under the project name in both LTR and RTL using the same icon width + gap.
    let path_line = row()
        .full_width()
        .center_y()
        .separate(Space::Sm)
        .min_w(0.0)
        .a11y_hidden()
        .child(rune::el().w(icon_size).h(1.0).a11y_hidden())
        .child(meta_content);

    let details = col()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .separate(Space::Xs)
        .child(title_line)
        .child(path_line);

    // Keep the full-row target behind the inline badge so the Web mirror sees independent
    // interactive controls while padding and the open-elsewhere indicator stay inside the hit box.
    let content = row()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .center_y()
        .separate(Space::Sm)
        .pl(pad_x)
        .pr(pad_right)
        .py(pad_y)
        .child(crate::shell::cover(primary))
        .child(details);
    append_open_elsewhere_dot(content, item.key, item.open_elsewhere.is_some())
}

fn append_open_elsewhere_dot(line: El, key: &str, open_elsewhere: bool) -> El {
    if open_elsewhere {
        line.child(
            crate::status_dot::StatusDot::new(crate::status_dot::DotTone::Success)
                .key(format!("{key}-open-elsewhere"))
                .build(),
        )
    } else {
        line
    }
}

pub fn recent_row<S: 'static>(
    item: RecentRow<'_>,
    menu_trigger: Option<El>,
    on_open: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = dark();
    let t = tokens(dark);
    let pad_x = t.space(Space::Md).px();
    let key = item.key;
    let disabled = item.disabled;
    let open_elsewhere = item.open_elsewhere;
    let mut primary = crate::list_row::ListRow::button(item.a11y_label)
        .key(key)
        .selection(crate::list_row::RowSelection::Transparent)
        .help(open_elsewhere.unwrap_or(item.a11y_label))
        .disabled(disabled)
        .on_press_tx(on_open);
    if let Some(elsewhere_label) = open_elsewhere {
        primary = primary.description(elsewhere_label);
    }
    let has_trigger = menu_trigger.is_some();
    let pad_right = if has_trigger {
        t.space(Space::Sm).px()
    } else {
        pad_x
    };
    let content = recent_row_content(item, primary.build_for(dark), pad_right);
    let line = crate::list_row::selectable_row_shell(
        dark,
        false,
        if disabled {
            crate::list_row::RowSelection::Transparent
        } else {
            crate::list_row::RowSelection::Palette
        },
        crate::list_row::RowDivider::Base,
        false,
    )
    .role("listitem")
    .child(content);
    if let Some(trigger) = menu_trigger {
        line.pr(pad_x).child(trigger)
    } else {
        line
    }
}

/// Recent-tab row wired as a listbox `option` with controlled keyboard/pointer highlight
/// (used by the tab-strip `+` popover).
pub fn recent_option_row<S: 'static>(
    item: RecentRow<'_>,
    highlighted: bool,
    on_hover: impl Fn(&mut S, bool, &mut Tx) + 'static,
    on_pointer_move: impl Fn(&mut S, (f32, f32)) + 'static,
    on_select: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = dark();
    let pad_x = tokens(dark).space(Space::Md).px();
    let key = item.key;
    let disabled = item.disabled;
    let open_elsewhere = item.open_elsewhere;
    let mut primary = crate::list_row::ListRow::option(item.a11y_label, highlighted)
        .key(key)
        .selection(crate::list_row::RowSelection::Transparent)
        .help(open_elsewhere.unwrap_or(item.a11y_label))
        .disabled(disabled)
        .on_press_tx(on_select);
    if let Some(elsewhere_label) = open_elsewhere {
        primary = primary.description(elsewhere_label);
    }
    let content = recent_row_content(item, primary.build_for(dark), pad_x);
    let mut line = crate::list_row::apply_divider(
        row().full_width().min_w(0.0).center_y().child(content),
        dark,
        crate::list_row::RowDivider::Base,
    );
    let (fill, _) = crate::popup_list::option_row_colors(dark, false, highlighted, disabled);
    if fill != rune::Color::TRANSPARENT {
        line = line.fill(fill);
    }
    if !disabled {
        line = line
            .hover_tracks_bounds()
            .on_hover_change(on_hover)
            .on_pointer_move(move |s, p| on_pointer_move(s, (p.x, p.y)));
    }
    line
}

pub fn section_padding(content: El) -> El {
    col()
        .full_width()
        .pad(Space::Md)
        .separate(Space::Sm)
        .child(content)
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
    let btn = IconButton::action(action.glyph, action.label)
        .profile(crate::icon_button::IconButtonProfile::ControlToolbar)
        .key(action.key)
        .icon_size(LINK_ICON_SIZE)
        .disabled(action.disabled)
        .activate_on_space(true)
        .on_press_tx(move |s, tx| (action.on_press)(s, tx))
        .build();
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
    Button::ghost(label)
        .control_size(ControlSize::Small)
        .disabled(disabled)
        .key(key)
        .on_press_tx(press)
        .build()
}
