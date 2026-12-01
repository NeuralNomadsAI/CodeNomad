//! Full-width composer `/` command and `@` mention picker (`BA64` / `BA65`), matching Solid
//! `UnifiedPicker` and `dropdown.css`.
use crate::{Space, TextRole, kit, layout, tokens};
use rune::{Color, El, Icon, ScrollSource, TextStyle, Tx, col, el, row, text};
use rune_kit::{Placement, popover};

const LIST_MAX_HEIGHT: f32 = 240.0;
const DESCRIBED_ROW_MIN_HEIGHT: f32 = 52.0;
const COMPACT_ROW_PADDING_Y: f32 = 6.0; // Solid `py-1.5`.

pub const LIST_KEY: &str = "prompt-picker-list";
pub const ROW_HEADING_KEY: &str = "heading";

#[derive(Clone, Copy)]
pub enum ManualScroll {
    WheelInput,
    OffsetChanged,
}

pub fn scroll_list(list: El, on_manual_scroll: impl Fn(ManualScroll) + Clone + 'static) -> El {
    let on_wheel = on_manual_scroll.clone();
    popover::fit_scroll(list)
        .key(LIST_KEY)
        .on_wheel_any(move |event, tx| {
            if event.dy != 0.0 {
                on_wheel(ManualScroll::WheelInput);
            }
            tx.live_only();
            false
        })
        .on_scroll_offset(move |pos| {
            if matches!(pos.source, ScrollSource::Direct | ScrollSource::Momentum) {
                on_manual_scroll(ManualScroll::OffsetChanged);
            }
        })
}

pub const COMMAND_LINES: Icon = Icon {
    name: "picker-command-lines",
    view: 24.0,
    body: r#"<path fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" d="M4 6h16M4 12h16M4 18h16"/>"#,
};

pub const FOLDER: Icon = Icon {
    name: "picker-folder",
    view: 24.0,
    body: r#"<path fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" d="M3 7v10a2 2 0 0 0 2 2h14a2 2 0 0 0 2-2V9a2 2 0 0 0-2-2h-6l-2-2H5a2 2 0 0 0-2 2z"/>"#,
};

pub const FILE_TEXT: Icon = Icon {
    name: "picker-file-text",
    view: 24.0,
    body: r#"<path fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" d="M9 12h6m-6 4h6m2 5H7a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5.586a1 1 0 0 1 .707.293l5.414 5.414a1 1 0 0 1 .293.707V19a2 2 0 0 1-2 2z"/>"#,
};

pub const AGENT_USER: Icon = Icon {
    name: "picker-agent-user",
    view: 24.0,
    body: r#"<path fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" d="M16 7a4 4 0 1 1-8 0 4 4 0 0 1 8 0zM12 14a7 7 0 0 0-7 7h14a7 7 0 0 0-7-7z"/>"#,
};

pub const SKILL_SPARK: Icon = Icon {
    name: "picker-skill-spark",
    view: 24.0,
    body: r#"<path fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" d="M12 6V4m0 2a2 2 0 1 0 0 4m0-4a2 2 0 1 1 0 4m-6 8a2 2 0 1 0 0-4m0 4a2 2 0 1 1 0-4m0 4v2m0-6V4m6 6v10m6-2a2 2 0 1 0 0-4m0 4a2 2 0 1 1 0-4m0 4v2m0-6V4"/>"#,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowKind {
    Command,
    Folder,
    File,
    Agent,
    Skill,
}

/// Section header inside the full-width prompt picker (`COMMANDS`, `FILES`, `AGENTS`, `SKILLS`).
pub fn section_heading(key: String, title: &str, top_border: bool) -> El {
    let t = tokens(layout::dark());
    let style = TextStyle::new(
        t.number("font-size-xs").px(),
        t.number("font-weight-semibold").px(),
    )
    .lh((t.number("font-size-xs").px() * t.number("line-height-normal").px()).ceil());
    row()
        .key(key)
        .w_full()
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Xs).px())
        .fill(t.color("surface-secondary"))
        .border_sides(
            [if top_border { 1.0 } else { 0.0 }, 0.0, 1.0, 0.0],
            t.color("border-base"),
        )
        .border_layout()
        .child(
            text(title.to_uppercase())
                .font(style)
                .color(t.color("text-muted"))
                .truncate(),
        )
}

/// Compact single-line row or an expanded row for entries with secondary text.
#[allow(clippy::too_many_arguments)]
pub fn picker_row<S: 'static>(
    key: String,
    kind: RowKind,
    primary: &str,
    secondary: Option<&str>,
    badge: Option<&str>,
    accessible_label: &str,
    selected: bool,
    on_press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let secondary = secondary.filter(|s| !s.trim().is_empty());
    let (glyph, icon_color) = match kind {
        RowKind::Command => (&COMMAND_LINES, t.color("accent-primary")),
        RowKind::Folder => (&FOLDER, t.color("accent-primary")),
        RowKind::File => (&FILE_TEXT, t.color("text-muted")),
        RowKind::Agent => (&AGENT_USER, t.color("accent-primary")),
        RowKind::Skill => (&SKILL_SPARK, t.color("accent-primary")),
    };
    let primary_style = TextStyle::new(
        t.number("font-size-sm").px(),
        t.number("font-weight-medium").px(),
    )
    .lh((t.number("font-size-sm").px() * t.number("line-height-normal").px()).ceil());

    let mut heading = row()
        .key(ROW_HEADING_KEY)
        .w_full()
        .min_w(0.0)
        .items_center()
        .gap(t.space(Space::Xs).px())
        .child(
            text(primary)
                .font(primary_style)
                .color(t.color("text-primary"))
                .truncate()
                .shrink()
                .min_w(0.0)
                .a11y_hidden(),
        );
    if let Some(badge_text) = badge.filter(|s| !s.trim().is_empty()) {
        let badge_style = TextStyle::new(
            t.number("font-size-xs").px(),
            t.number("font-weight-medium").px(),
        )
        .lh((t.number("font-size-xs").px() * t.number("line-height-normal").px()).ceil());
        heading = heading.child(
            el().px(6.0)
                .py(1.0)
                .radius(t.number("pill-radius").px())
                .fill(t.color("surface-secondary"))
                .border(1.0, t.color("border-base"))
                .a11y_hidden()
                .child(
                    text(badge_text)
                        .font(badge_style)
                        .color(t.color("text-muted")),
                ),
        );
    }

    let mut body = col()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .items_start()
        .gap(2.0)
        .child(heading);
    if let Some(desc) = secondary {
        body = body.child(
            text(desc)
                .font(t.text(TextRole::Small))
                .color(t.color("text-muted"))
                .wrap_anywhere()
                .a11y_hidden(),
        );
    }

    let bg = if selected {
        t.color("menu-item-selected-bg")
    } else {
        Color::TRANSPARENT
    };

    let row = row();
    let (row, icon_height, icon_top) = if secondary.is_some() {
        (
            row.min_h(DESCRIBED_ROW_MIN_HEIGHT)
                .py(t.space(Space::Sm).px())
                .items_start(),
            18.0,
            2.0,
        )
    } else {
        (row.py(COMPACT_ROW_PADDING_Y).items_center(), 16.0, 0.0)
    };

    row.key(key)
        .w_full()
        .min_w(0.0)
        .px(t.space(Space::Md).px())
        .gap(t.space(Space::Sm).px())
        .role("option")
        .label(accessible_label)
        .focus_selected(selected)
        .fill(bg)
        .hover(if selected {
            t.color("menu-item-selected-bg")
        } else {
            t.color("menu-item-hover-bg")
        })
        .cursor(rune::Cursor::Pointer)
        .on_press_tx(on_press)
        .child(
            el().w(16.0)
                .h(icon_height)
                .pt(icon_top)
                .center()
                .a11y_hidden()
                .child(rune::icon(glyph, 16.0).color(icon_color)),
        )
        .child(body)
}

/// Empty/loading/error state shown when no entries match.
pub fn empty_row(message: &str) -> El {
    let t = tokens(layout::dark());
    row()
        .key("prompt-picker-empty")
        .w_full()
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Md).px())
        .justify_center()
        .child(
            text(message)
                .font(t.text(TextRole::Small))
                .color(t.color("text-muted")),
        )
}

/// Full composer-width floating panel anchored directly above the composer (`BA64` / `BA65`).
pub fn popover<S: 'static>(
    key: &'static str,
    anchor: &str,
    width: f32,
    title: &str,
    loading_note: Option<&str>,
    list: El,
    layer: &mut Vec<El>,
) {
    let dark = layout::dark();
    let t = tokens(dark);
    let k = kit(dark);

    let title_style = TextStyle::new(
        t.number("font-size-xs").px(),
        t.number("font-weight-medium").px(),
    )
    .lh((t.number("font-size-xs").px() * t.number("line-height-normal").px()).ceil());

    let mut header = row()
        .key("prompt-picker-header")
        .w_full()
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Sm).px())
        .items_center()
        .justify_between()
        .gap(t.space(Space::Sm).px())
        .fill(t.color("surface-secondary"))
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"))
        .border_layout()
        .child(
            text(title)
                .font(title_style)
                .color(t.color("text-secondary"))
                .truncate(),
        );
    if let Some(note) = loading_note {
        header = header.child(
            text(note)
                .font(t.text(TextRole::Small))
                .color(t.color("text-muted")),
        );
    }

    let scroll = col().w_full().max_h(LIST_MAX_HEIGHT).min_h(0.0).child(list);

    let surface = col()
        .key(key)
        .role("listbox")
        .label(title)
        .w(width.max(280.0))
        .radius(0.0)
        .fill(t.color("surface-overlay"))
        .border(1.0, t.color("border-base"))
        .on_press(|_: &mut S| {})
        .child(header)
        .child(scroll);

    let elevated = k.elevate(surface, &k.elevation.md);
    layer.push(popover::anchored(
        &k,
        elevated,
        anchor,
        Placement::TopStart,
        t.popover_gap(),
    ));
}
