//! Shared recent-tab row layout and open-badge button for the New Tab page and the `+` popover.

use crate::{
    Length, Space, TextRole,
    layout::{Layout, dark},
    tokens,
};
use rune::{El, Icon, TextStyle, Tx, col, icon, row, text};

const LAUNCHER_HEADING_SIZE: f32 = 12.5;
const OPEN_BADGE_FONT_SIZE: f32 = 10.0;
const OPEN_BADGE_TRACKING: f32 = 0.5;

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
