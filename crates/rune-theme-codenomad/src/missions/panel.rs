use super::{
    CalloutTone, FILE_TEXT, META_ICON_SIZE, StatusTone, TASK_STATUS_ICON_SIZE,
    badges::status_colors, callout,
};
use crate::{
    Space,
    layout::{Layout, dark},
    tokens,
};
use rune::{El, Icon, TextStyle, col, icon, row, text};

pub fn panel() -> El {
    col()
        .full_height()
        .min_w(0.0)
        .fill(tokens(dark()).color("surface-secondary"))
}

pub fn panel_with_overlay(panel_el: El, overlay: Option<El>) -> El {
    panel_with_overlays(panel_el, overlay)
}

pub fn panel_with_overlays(panel_el: El, overlays: impl IntoIterator<Item = El>) -> El {
    panel_el.children(overlays)
}

pub fn column() -> El {
    col().full_width().min_w(0.0)
}

pub fn panel_scroll() -> El {
    crate::git_panel::scroll().instant_changes()
}

pub fn section_band() -> El {
    let t = tokens(dark());
    col()
        .full_width()
        .min_w(0.0)
        .pad(Space::Sm)
        .separate(Space::Sm)
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"))
}

/// Inline unfolded container rendered directly beneath the selected mission row
/// (mirrors `.mission-row-children` in `mission-picker.css`: task rows span edge-to-edge).
pub fn selected_detail_shell() -> El {
    let t = tokens(dark());
    col()
        .full_width()
        .min_w(0.0)
        .fill(t.color("surface-secondary"))
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"))
}

/// Recurring mission programming block rendered directly on the panel background with no inset
/// card or border (mirrors Solid `MissionProgramming` / `.mission-unified-schedule`).
pub fn programming_section(label: &str) -> El {
    let t = tokens(dark());
    col()
        .full_width()
        .min_w(0.0)
        .pl(t.space(Space::Md).px())
        .pr(t.space(Space::Sm).px())
        .py(t.space(Space::Xs).px())
        .separate(Space::Sm)
        .role("region")
        .label(label)
}

/// Two-column label/value grid matching Solid `.mission-schedule-facts`
/// (`grid-template-columns: minmax(0, 1fr) minmax(0, 2fr)`).
pub fn schedule_facts(rows: &[(&str, &str)]) -> El {
    let t = tokens(dark());
    let size = t.number("font-size-xs").px();
    let style = TextStyle::new(size, t.number("font-weight-regular").px())
        .lh(size * t.number("line-height-normal").px());
    let label_color = t.color("text-secondary");
    let value_color = t.color("text-primary");
    let mut grid = col().full_width().min_w(0.0).gap(t.space(Space::Xs).px());
    for (label, value) in rows {
        grid = grid.child(
            row()
                .full_width()
                .min_w(0.0)
                .items_start()
                .gap(t.space(Space::Sm).px())
                .child(
                    text(*label)
                        .font(style)
                        .color(label_color)
                        .wrap_anywhere()
                        .w(0.0)
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0),
                )
                .child(
                    text(*value)
                        .font(style)
                        .color(value_color)
                        .wrap_anywhere()
                        .w(0.0)
                        .grow(2.0)
                        .shrink()
                        .min_w(0.0),
                ),
        );
    }
    grid
}

/// Past runs list inside `MissionProgramming`, sitting directly on the panel background
/// (mirrors `.mission-past-runs` in `mission-unified-schedule.css` and `mission-detail.css`:
/// regular-weight `font-size-sm` heading + zero-gap `font-size-sm` list rows = 18 px line stride).
pub fn past_runs_section(heading: &str, empty_label: &str, runs: &[String]) -> El {
    let t = tokens(dark());
    let text_size = t.number("font-size-sm").px();
    let regular_style = TextStyle::new(text_size, t.number("font-weight-regular").px())
        .lh(text_size * t.number("line-height-normal").px());
    let empty_size = t.number("font-size-xs").px();
    let empty_style = TextStyle::new(empty_size, t.number("font-weight-regular").px())
        .lh(empty_size * t.number("line-height-normal").px());
    let mut section = col()
        .full_width()
        .min_w(0.0)
        .key("mission-calendar-history")
        .role("region")
        .label(heading)
        .child(
            text(heading)
                .font(regular_style)
                .color(t.color("text-primary"))
                .role("heading")
                .wrap_anywhere(),
        );
    if runs.is_empty() {
        section = section.child(
            text(empty_label)
                .font(empty_style)
                .color(t.color("text-secondary"))
                .wrap_anywhere(),
        );
    } else {
        let mut list = col().full_width().min_w(0.0);
        for (index, entry) in runs.iter().enumerate() {
            list = list.child(
                text(entry)
                    .key(format!("mission-calendar-history-{index}"))
                    .font(regular_style)
                    .color(t.color("text-primary"))
                    .wrap_anywhere(),
            );
        }
        section = section.child(list);
    }
    section
}

pub fn inset_box() -> El {
    crate::card::Card::inset()
        .frame_border(crate::card::CardBorder::Muted)
        .pad_style(crate::card::CardPadding::Compact)
        .separate(Space::Xs)
        .build()
}

/// Structured Briefing card on `--surface-inset`.
pub fn briefing_card(heading: &str, stale_note: Option<&str>, sections: Vec<El>) -> El {
    let header = crate::section_header::SectionHeader::new(heading)
        .scale(crate::section_header::HeaderScale::Compact)
        .icon_colored(&FILE_TEXT, "accent-primary")
        .icon_size_px(TASK_STATUS_ICON_SIZE)
        .wrap_anywhere(true)
        .wrap_row(false)
        .separate(Space::Xs)
        .build();
    crate::card::Card::inset()
        .pad_style(crate::card::CardPadding::Compact)
        .separate(Space::Sm)
        .child(header)
        .maybe_child(stale_note.map(|stale| callout(stale, CalloutTone::Warning, "status")))
        .children(sections)
        .build()
}

pub fn briefing_group(title: &str, glyph: &'static Icon, tone: StatusTone, body: El) -> El {
    let is_dark = dark();
    let t = tokens(is_dark);
    let (_, accent) = status_colors(tone, is_dark);
    let size = t.number("font-size-xs").px();
    let style = TextStyle::new(size, t.number("font-weight-semibold").px())
        .lh(size * t.number("line-height-tight").px());
    let heading = row()
        .full_width()
        .min_w(0.0)
        .center_y()
        .gap(t.space(Space::Xs).px())
        .child(icon(glyph, META_ICON_SIZE).color(accent).a11y_hidden())
        .child(
            text(title)
                .font(style)
                .color(t.color("text-primary"))
                .wrap_anywhere()
                .remaining()
                .min_w(0.0),
        );
    col()
        .full_width()
        .min_w(0.0)
        .separate(Space::Xxs)
        .child(heading)
        .child(body)
}
