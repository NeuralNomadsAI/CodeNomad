use super::{
    icons::{CHECK, CHECK_CIRCLE, CIRCLE_ELLIPSIS, LOADER, MINUS_CIRCLE, PAUSE_CIRCLE, X_CIRCLE},
    typography::{duration_font, header_title_font},
};
use crate::{Space, TextRole, catalogue, layout::dark, shell::icons as shell_icons, tokens};
use rune::{El, Family, TextStyle, col, icon, row, text};
use std::{cell::RefCell, collections::HashMap};

const STATUS_ICON_SIZE: f32 = 12.0;
const TODO_ICON_SIZE: f32 = 16.0;
const TODO_PILL_FONT_SIZE: f32 = 10.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolStatus {
    Completed,
    Running,
    Error,
    Pending,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TodoStatus {
    Completed,
    InProgress,
    Pending,
    Cancelled,
}

pub fn tool_status(status: ToolStatus, label: &str) -> El {
    tool_status_compact(status, label, false)
}

pub fn tool_status_compact(status: ToolStatus, label: &str, compact: bool) -> El {
    let t = tokens(dark());
    let (glyph, color) = match status {
        ToolStatus::Completed => (&CHECK, t.color("status-success")),
        ToolStatus::Running => (&LOADER, t.color("status-warning")),
        ToolStatus::Error => (&X_CIRCLE, t.color("status-error")),
        ToolStatus::Pending => (&shell_icons::HOURGLASS, t.color("text-secondary")),
        ToolStatus::Unknown => (&CIRCLE_ELLIPSIS, t.color("text-secondary")),
    };
    if compact && matches!(status, ToolStatus::Completed | ToolStatus::Running) {
        return row()
            .items_center()
            .role("status")
            .label(label)
            .child(icon(glyph, STATUS_ICON_SIZE).color(color).a11y_hidden());
    }
    row()
        .items_center()
        .gap(t.space(Space::Xs).px())
        .role("status")
        .child(icon(glyph, STATUS_ICON_SIZE).color(color).a11y_hidden())
        .child(text(label).font(status_font()).color(color))
}

fn status_font() -> TextStyle {
    let t = tokens(dark());
    t.with_weight(t.text(TextRole::Small), "font-weight-medium")
}

/// Cached width reserving the status icon, widest translated status, and localized `999m 59s`.
pub(crate) fn tool_status_width() -> f32 {
    thread_local! {
        static CACHE: RefCell<HashMap<(&'static str, u32, u32, Family, u32, u32, Family, u32), f32>> =
            RefCell::new(HashMap::new());
    }
    let locale = catalogue::render_locale(|| "en");
    let style = status_font();
    let dur_style = duration_font();
    let xs = tokens(dark()).space(Space::Xs).px();
    let key = (
        locale,
        style.size.to_bits(),
        style.weight.to_bits(),
        style.family,
        dur_style.size.to_bits(),
        dur_style.weight.to_bits(),
        dur_style.family,
        xs.to_bits(),
    );
    CACHE.with(|cache| {
        if let Some(&width) = cache.borrow().get(&key) {
            return width;
        }
        let max_label = [
            "toolCall.status.completed",
            "toolCall.status.running",
            "toolCall.status.error",
            "toolCall.status.pending",
            "toolCall.status.unknown",
        ]
        .into_iter()
        .filter_map(|key| catalogue::message(locale, key))
        .map(|value| rune::text::advance(value, style))
        .fold(0.0, f32::max);
        let unit = |key, count| {
            let digits = crate::usage::numbers::plain(locale, count, 1);
            catalogue::format(locale, key, &[("count", &digits)])
        };
        let minutes = unit("toolCall.duration.minutes", 999);
        let seconds = unit("toolCall.duration.seconds", 59);
        let timer = rune::text::advance(&format!("{minutes} {seconds}"), dur_style);
        let width = STATUS_ICON_SIZE + xs + max_label.ceil() + xs + timer.ceil();
        cache.borrow_mut().insert(key, width);
        width
    })
}

/// Borderless tool container with a single bordered `surface-code` inset body, matching Solid `.tool-call`.
pub fn tool_card(header: El, body: Option<El>, diagnostics: Option<El>) -> El {
    let t = tokens(dark());
    let card = col()
        .w_full()
        .fill(t.color("message-assistant-bg"))
        .child(header);
    let card = if let Some(body) = body {
        card.child(
            col()
                .w_full()
                .pl(t.space(Space::Md).px())
                .pr(t.space(Space::Md).px())
                .pb(t.space(Space::Xs).px())
                .child(
                    crate::card::Card::code()
                        .pad_style(crate::card::CardPadding::Compact)
                        .separate(Space::Sm)
                        .child(body)
                        .build(),
                ),
        )
    } else {
        card
    };
    card.children(diagnostics)
}

/// Borderless tool container for bodies that already draw their own outer `border-base` frame
/// (diffs, framed code blocks, todo lists), avoiding nested double borders.
pub fn tool_card_framed(header: El, body: Option<El>, diagnostics: Option<El>) -> El {
    let t = tokens(dark());
    let card = col()
        .w_full()
        .fill(t.color("message-assistant-bg"))
        .child(header);
    let card = if let Some(body) = body {
        card.child(
            col()
                .w_full()
                .pl(t.space(Space::Md).px())
                .pr(t.space(Space::Md).px())
                .pb(t.space(Space::Xs).px())
                .child(body),
        )
    } else {
        card
    };
    card.children(diagnostics)
}

/// Borderless reasoning card matching Solid `.message-reasoning-card` with `.message-reasoning-body`
/// + `.message-reasoning-output` (`--surface-code` fill, `--border-strong` frame, 12 px padding).
pub fn reasoning_card(header: El, body: Option<El>) -> El {
    let t = tokens(dark());
    let card = col()
        .w_full()
        .fill(t.color("message-assistant-bg"))
        .child(header);
    if let Some(body) = body {
        let inset = t.space(Space::Md).px();
        card.child(
            col().w_full().px(inset).pb(inset).child(
                crate::card::Card::code()
                    .frame_border(crate::card::CardBorder::Strong)
                    .pad_style(crate::card::CardPadding::Regular)
                    .separate(Space::Sm)
                    .child(body)
                    .build(),
            ),
        )
    } else {
        card
    }
}

/// Group container matching Solid `.message-technical-group` (`background-color: var(--message-assistant-bg)`),
/// keeping the indented reasoning/tool rail flush against the assistant surface with no dark canvas gutter.
pub fn technical_group(header: Option<El>, parts: Option<El>) -> El {
    let t = tokens(dark());
    col()
        .w_full()
        .min_w(0.0)
        .fill(t.color("message-assistant-bg"))
        .children(header)
        .children(parts)
}

/// Indented children container for an expanded reasoning group matching Solid
/// `.message-technical-group-parts.message-reasoning-group-parts`.
pub fn reasoning_group_parts(_rtl: bool) -> El {
    let t = tokens(dark());
    let margin = 7.0;
    let pad = t.space(Space::Md).px();
    col()
        .self_stretch()
        .min_w(0.0)
        .gap(1.0)
        .border_sides([0.0, 0.0, 0.0, 1.0], t.color("border-base"))
        .border_layout()
        .ml(margin)
        .pl(pad)
}

/// Indented children container for an expanded tool group matching Solid
/// `.message-technical-group-parts`.
pub fn technical_group_parts(_rtl: bool) -> El {
    let t = tokens(dark());
    let pad = 20.0;
    col()
        .w_full()
        .min_w(0.0)
        .border_sides([0.0, 0.0, 0.0, 1.0], t.color("border-base"))
        .border_layout()
        .pl(pad)
}

/// Bordered todo list matching Solid `.tool-call-todos`.
pub fn todo_list(items: Vec<El>) -> El {
    let t = tokens(dark());
    col()
        .role("list")
        .w_full()
        .border(1.0, t.color("border-base"))
        .border_layout()
        .children(items)
}

/// Single todo item row matching Solid `.tool-call-todo-item` with Lucide status icon and pill.
pub fn todo_item(status: TodoStatus, content: &str, status_label: &str, first: bool) -> El {
    let t = tokens(dark());
    let (glyph, icon_color, text_color, pill_bg, pill_fg) = match status {
        TodoStatus::Completed => (
            &CHECK_CIRCLE,
            t.color("status-success"),
            t.color("text-secondary"),
            t.color("status-ready-bg"),
            t.color("status-success"),
        ),
        TodoStatus::InProgress => (
            &CIRCLE_ELLIPSIS,
            t.color("accent-primary"),
            t.color("text-primary"),
            t.color("badge-neutral-bg"),
            t.color("text-primary"),
        ),
        TodoStatus::Cancelled => (
            &MINUS_CIRCLE,
            t.color("status-error"),
            t.color("text-secondary"),
            t.color("status-error-bg"),
            t.color("status-error"),
        ),
        TodoStatus::Pending => (
            &PAUSE_CIRCLE,
            t.color("text-muted"),
            t.color("text-primary"),
            t.color("surface-hover"),
            t.color("text-muted"),
        ),
    };
    let pill_font = TextStyle::new(TODO_PILL_FONT_SIZE, t.number("font-weight-medium").px())
        .lh((TODO_PILL_FONT_SIZE * t.number("line-height-tight").px()).ceil())
        .tracking(TODO_PILL_FONT_SIZE * 0.08);
    let pill = crate::chip::Chip::new(status_label)
        .tone(crate::chip::ChipTone::Custom {
            bg: pill_bg,
            fg: pill_fg,
            border: None,
        })
        .uppercase()
        .font(pill_font)
        .label_on_text()
        .build();
    let mut item = row()
        .role("listitem")
        .w_full()
        .items_center()
        .gap(t.space(Space::Sm).px())
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Xs).px())
        .fill(t.color("surface-secondary"));
    if !first {
        item = item
            .border_sides([1.0, 0.0, 0.0, 0.0], t.color("border-base"))
            .border_layout();
    }
    item.child(icon(glyph, TODO_ICON_SIZE).color(icon_color).a11y_hidden())
        .child(
            text(content)
                .font(header_title_font())
                .color(text_color)
                .wrap()
                .grow(1.0)
                .shrink()
                .min_w(0.0),
        )
        .child(pill)
}

/// Empty todo list notice matching Solid `.tool-call-todo-empty`.
pub fn todo_empty(label: &str) -> El {
    crate::feedback::EmptyState::row(label)
        .font(header_title_font())
        .pad_xy(Space::Md, Space::Xs)
        .live_status(false)
        .build()
}
