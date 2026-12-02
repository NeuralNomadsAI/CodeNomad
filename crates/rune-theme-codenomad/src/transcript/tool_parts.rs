use super::{
    icons::{CHECK, CHECK_CIRCLE, CIRCLE_ELLIPSIS, LOADER, MINUS_CIRCLE, PAUSE_CIRCLE, X_CIRCLE},
    typography::{
        HEADER_BAR_MIN_HEIGHT, chevron, focus_outline, header_title_font, header_type_font,
        hover_actions, part_header_text, reasoning_model_font,
    },
};
use crate::{
    Space, TextRole,
    layout::{self, Layout, dark},
    shell::icons as shell_icons,
    tokens,
};
use rune::{El, TextStyle, Tx, col, icon, row, text};
use std::rc::Rc;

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
    let t = tokens(dark());
    let (glyph, color) = match status {
        ToolStatus::Completed => (Some(&CHECK), t.color("status-success")),
        ToolStatus::Running => (Some(&LOADER), t.color("status-warning")),
        ToolStatus::Error => (Some(&X_CIRCLE), t.color("status-error")),
        ToolStatus::Pending => (Some(&shell_icons::HOURGLASS), t.color("text-secondary")),
        ToolStatus::Unknown => (None, t.color("text-secondary")),
    };
    let mut style = t.text(TextRole::Small);
    style.weight = t.number("font-weight-medium").px();
    row()
        .items_center()
        .gap(t.space(Space::Xs).px())
        .role("status")
        .children(glyph.map(|g| icon(g, STATUS_ICON_SIZE).color(color).a11y_hidden()))
        .child(text(label).font(style).color(color))
}

#[allow(clippy::too_many_arguments)]
pub fn tool_header<S: 'static>(
    toggle_key: String,
    tool_type: &str,
    detail: Option<&str>,
    expanded: bool,
    status: El,
    actions: Vec<El>,
    reveal_actions: bool,
    press: impl Fn(&mut S) + 'static,
) -> El {
    let t = tokens(dark());
    let (outline, _) = focus_outline();
    let action = Rc::new(move |s: &mut S, _: &mut Tx| press(s));
    let on_press = action.clone();
    let toggle = row()
        .key(toggle_key)
        .grow(1.0)
        .min_w(0.0)
        .min_h(HEADER_BAR_MIN_HEIGHT)
        .items_center()
        .gap(t.space(Space::Xs).px())
        .py(t.space(Space::Xs).px())
        .pr(t.space(Space::Sm).px())
        .role("button")
        .expanded(expanded)
        .focusable(true)
        .hover(t.color("message-part-hover"))
        .focus_ring(outline, -outline, t.color("focus-ring-color"))
        .on_press_tx(move |s, tx| on_press(s, tx))
        .on_key(layout::enter_action(action))
        .child(chevron(expanded))
        .child(part_header_text(tool_type, detail))
        .child(status);
    row()
        .w_full()
        .items_center()
        .gap(t.space(Space::Xxs).px())
        .pr(t.space(Space::Md).px())
        .hover(t.color("message-part-hover"))
        .hover_group()
        .child(toggle)
        .children((!actions.is_empty()).then(|| hover_actions(actions, reveal_actions)))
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
                    col()
                        .w_full()
                        .fill(t.color("surface-code"))
                        .border(1.0, t.color("border-base"))
                        .border_layout()
                        .pad(Space::Sm)
                        .separate(Space::Sm)
                        .child(body),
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

/// Reasoning card header matching Solid `.message-reasoning-header`: chevron, muted type label,
/// primary truncated title + duration + optional inline muted agent/model metadata, and borderless
/// right-side actions (Copy / Delete) revealed on hover or keyboard focus on desktop.
#[allow(clippy::too_many_arguments)]
pub fn reasoning_header<S: 'static>(
    toggle_key: String,
    type_label: &str,
    title_el: El,
    agent_meta: Option<&str>,
    actions: Vec<El>,
    reveal_actions: bool,
    expanded: bool,
    disabled: bool,
    press: impl Fn(&mut S) + 'static,
) -> El {
    let t = tokens(dark());
    let (outline, _) = focus_outline();
    let action = Rc::new(move |s: &mut S, _: &mut Tx| press(s));
    let on_press = action.clone();
    let mut toggle = row()
        .key(toggle_key)
        .grow(1.0)
        .min_w(0.0)
        .min_h(HEADER_BAR_MIN_HEIGHT)
        .items_center()
        .gap(t.space(Space::Xs).px())
        .py(t.space(Space::Xs).px())
        .pr(t.space(Space::Sm).px())
        .role("button")
        .expanded(expanded)
        .disabled(disabled)
        .focusable(!disabled)
        .hover(t.color("message-part-hover"))
        .focus_ring(outline, -outline, t.color("focus-ring-color"));
    if !disabled {
        toggle = toggle.child(chevron(expanded));
    }
    if !type_label.is_empty() {
        toggle = toggle.child(
            text(type_label)
                .font(header_type_font())
                .color(t.color("message-part-header-type")),
        );
    }
    toggle = toggle.child(title_el.shrink().min_w(0.0));
    if let Some(meta) = agent_meta.map(str::trim).filter(|m| !m.is_empty()) {
        toggle = toggle.child(
            text(meta)
                .font(reasoning_model_font())
                .color(t.color("text-muted"))
                .truncate()
                .shrink()
                .min_w(0.0),
        );
    }
    let toggle = if disabled {
        toggle
    } else {
        toggle
            .on_press_tx(move |s, tx| on_press(s, tx))
            .on_key(layout::enter_action(action))
    };
    row()
        .w_full()
        .items_center()
        .gap(t.space(Space::Xxs).px())
        .pr(t.space(Space::Md).px())
        .hover(t.color("message-part-hover"))
        .hover_group()
        .child(toggle)
        .children((!actions.is_empty()).then(|| hover_actions(actions, reveal_actions)))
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
                col()
                    .w_full()
                    .fill(t.color("surface-code"))
                    .border(1.0, t.color("border-strong"))
                    .border_layout()
                    .pad(Space::Md)
                    .separate(Space::Sm)
                    .child(body),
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
pub fn reasoning_group_parts(rtl: bool) -> El {
    let t = tokens(dark());
    let margin = 7.0;
    let pad = t.space(Space::Md).px();
    let borders = if rtl {
        [0.0, 1.0, 0.0, 0.0]
    } else {
        [0.0, 0.0, 0.0, 1.0]
    };
    let base = col()
        .w_full()
        .min_w(0.0)
        .gap(1.0)
        .border_sides(borders, t.color("border-base"))
        .border_layout();
    if rtl {
        base.mr(margin).pr(pad)
    } else {
        base.ml(margin).pl(pad)
    }
}

/// Indented children container for an expanded tool group matching Solid
/// `.message-technical-group-parts`.
pub fn technical_group_parts(rtl: bool) -> El {
    let t = tokens(dark());
    let pad = 20.0;
    let borders = if rtl {
        [0.0, 1.0, 0.0, 0.0]
    } else {
        [0.0, 0.0, 0.0, 1.0]
    };
    let base = col()
        .w_full()
        .min_w(0.0)
        .border_sides(borders, t.color("border-base"))
        .border_layout();
    if rtl { base.pr(pad) } else { base.pl(pad) }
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
            t.color("badge-success-bg"),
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
    let pill = row()
        .items_center()
        .px(t.space(Space::Sm).px())
        .py(t.space(Space::Xxs).px())
        .radius(t.length(crate::Length::ChipRadius).px())
        .fill(pill_bg)
        .child(
            text(status_label.to_uppercase())
                .label(status_label)
                .font(pill_font)
                .color(pill_fg),
        );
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
    let t = tokens(dark());
    text(label)
        .font(header_title_font())
        .color(t.color("text-muted"))
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Xs).px())
}
