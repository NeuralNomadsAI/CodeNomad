use super::{
    ARROW_UP_RIGHT, META_ICON_SIZE, StatusTone, TOOLBAR_BUTTON_SIZE, TOOLBAR_ICON_SIZE,
    status_badge,
};
use crate::{
    Space, TextRole,
    icon_button::IconButton,
    layout::{self, Layout, dark},
    tokens,
};
use rune::{El, TextStyle, Tx, col, icon, row, text};
use std::rc::Rc;

/// Left-aligned narrow reading column (`~640px`, matching Solid `.mission-reader article` `90ch`).
pub fn reader_column(content: El) -> El {
    let t = tokens(dark());
    row().full_width().instant_changes().child(
        content
            .full_width()
            .max_w(640.0)
            .pl(13.0)
            .pr(t.space(Space::Md).px())
            .py(t.space(Space::Sm).px()),
    )
}

/// Standalone info icon row rendered below the Mission Reader header band. Like every "i", it
/// shows its tip on click only.
pub fn reader_info_row<S: 'static>(tip: &str, open: bool, toggle: impl Fn(&mut S) + 'static) -> El {
    let toggle: crate::primitives::TxAction<S> = std::rc::Rc::new(move |s, _| toggle(s));
    let button = IconButton::disclosure(&crate::timeline::icons::INFO, tip, open)
        .neutral_treatment()
        .key("mission-reader-info")
        .size(20.0)
        .icon_size(14.0)
        .no_help()
        .description(tip)
        .activate_on_space(false)
        .on_press_rc(toggle.clone())
        .build();
    let button = if open {
        crate::settings::pinned_info(button, tip, toggle)
    } else {
        button
    };
    row().full_width().center_y().child(button)
}

/// Section heading inside the Mission Reader body, rendered in white body text.
pub fn reader_section_heading(label: &str) -> El {
    let t = tokens(dark());
    text(label)
        .font(t.text(TextRole::Body))
        .color(t.color("text-primary"))
        .role("heading")
}

/// Mission Reader top toolbar with heading, optional status pill, optional subtitle,
/// optional header action (e.g. Open conversation for a task), and close button.
pub fn reader_header(
    title: &str,
    status: Option<(&str, StatusTone)>,
    subtitle: Option<&str>,
    header_action: Option<El>,
    close_button: El,
) -> El {
    let t = tokens(dark());
    let title_size = t.number("font-size-base").px();
    let title_style = TextStyle::new(title_size, t.number("font-weight-semibold").px())
        .lh(title_size * t.number("line-height-tight").px());
    let mut heading_row = row()
        .full_width()
        .min_w(0.0)
        .flex_wrap()
        .center_y()
        .gap(t.space(Space::Xs).px())
        .child(
            text(title)
                .font(title_style)
                .color(t.color("text-primary"))
                .role("heading")
                .help(title)
                .truncate()
                .shrink()
                .min_w(0.0),
        );
    if let Some((status_label, status_tone)) = status {
        heading_row = heading_row.child(status_badge(status_label, status_tone));
    }
    let mut left = col()
        .remaining()
        .min_w(0.0)
        .separate(Space::Xxs)
        .child(heading_row);
    if let Some(sub) = subtitle {
        left = left.child(
            text(sub)
                .text_role(TextRole::Small)
                .color(t.color("text-secondary"))
                .help(sub)
                .truncate(),
        );
    }
    let mut bar = row()
        .full_width()
        .min_w(0.0)
        .center_y()
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Sm).px())
        .gap(t.space(Space::Sm).px())
        .fill(t.color("surface-secondary"))
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"))
        .child(left);
    if let Some(act) = header_action {
        bar = bar.child(act);
    }
    bar.child(close_button)
}

/// Compact header action button in Mission Reader (`Open conversation`, matching Solid
/// `.window-action.mission-reader-open`).
pub fn reader_open_conversation_button<S: 'static>(
    label: &str,
    on_press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(dark());
    let size = t.number("font-size-sm").px();
    let style = TextStyle::new(size, t.number("font-weight-regular").px())
        .lh(size * t.number("line-height-tight").px());
    let action = Rc::new(on_press);
    let click = action.clone();
    row()
        .shrink()
        .min_h(TOOLBAR_BUTTON_SIZE)
        .center_y()
        .px(t.space(Space::Sm).px())
        .py(t.space(Space::Xxs).px())
        .gap(t.space(Space::Xs).px())
        .fill(t.color("surface-control"))
        .border(1.0, t.color("border-base"))
        .hover(t.color("surface-hover-overlay"))
        .focus_ring(1.0, -1.0, t.color("focus-ring-color"))
        .focusable(true)
        .role("button")
        .label(label)
        .on_press_tx(move |s, tx| click(s, tx))
        .on_key(layout::enter_action(action))
        .child(
            icon(&ARROW_UP_RIGHT, TOOLBAR_ICON_SIZE)
                .color(t.color("text-primary"))
                .a11y_hidden(),
        )
        .child(text(label).font(style).color(t.color("text-primary")))
}

/// Native `<details><summary>` disclosure trigger inside the Mission Reader (`▸ Brief de tâche`,
/// `▸ Détails techniques`), matching Solid `mission-task-reader.tsx` / `mission-reader.css`
/// without a full-width bordered button box.
pub fn reader_disclosure_trigger<S: 'static>(
    label: &str,
    open: bool,
    on_toggle: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(dark());
    let size = t.number("font-size-sm").px();
    let style = TextStyle::new(size, t.number("font-weight-regular").px())
        .lh(size * t.number("line-height-normal").px());
    let action = Rc::new(on_toggle);
    let click = action.clone();
    row()
        .self_start()
        .shrink()
        .min_w(0.0)
        .min_h(24.0)
        .center_y()
        .px(2.0)
        .py(2.0)
        .gap(t.space(Space::Xs).px())
        .hover(t.color("surface-hover-overlay"))
        .focus_ring(1.0, -1.0, t.color("focus-ring-color"))
        .focusable(true)
        .role("button")
        .label(label)
        .expanded(open)
        .on_press_tx(move |s, tx| click(s, tx))
        .on_key(layout::enter_action(action))
        .child(crate::disclosure::chevron(open, META_ICON_SIZE).color(t.color("text-secondary")))
        .child(
            text(label)
                .font(style)
                .color(t.color("text-secondary"))
                .wrap_anywhere()
                .shrink()
                .min_w(0.0),
        )
}

/// Plain text outcome/status line in the Mission Task Reader body (no pill badge).
pub fn reader_status_line(label: &str) -> El {
    let t = tokens(dark());
    text(label)
        .font(t.text(TextRole::Body))
        .color(t.color("text-primary"))
        .wrap_anywhere()
}

/// Inline dependency / task navigation link matching Solid `.mission-task-link`.
pub fn reader_task_link<S: 'static>(
    label: &str,
    disabled: bool,
    on_press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(dark());
    let size = t.number("font-size-sm").px();
    let style = TextStyle::new(size, t.number("font-weight-regular").px())
        .lh(size * t.number("line-height-normal").px());
    let mut link_text = text(label)
        .font(style)
        .color(t.color(if disabled {
            "text-muted"
        } else {
            "text-secondary"
        }))
        .wrap_anywhere()
        .shrink()
        .min_w(0.0);
    if !disabled {
        link_text = link_text.group_color(t.color("accent-primary"));
    }
    let mut btn = row()
        .self_start()
        .shrink()
        .min_w(0.0)
        .center_y()
        .py(2.0)
        .role("button")
        .label(label)
        .disabled(disabled)
        .focusable(!disabled)
        .focus_ring(1.0, -1.0, t.color("focus-ring-color"))
        .child(link_text);
    if disabled {
        return btn.opacity(0.5);
    }
    let action = Rc::new(on_press);
    let click = action.clone();
    btn = btn
        .hover(t.color("surface-hover-overlay"))
        .hover_group()
        .on_press_tx(move |s, tx| click(s, tx))
        .on_key(layout::enter_action(action));
    btn
}

/// Compact technical metadata line (`key · role · status`) inside `▸ Détails techniques`.
pub fn reader_technical_meta(task_key: &str, role: &str, status: &str) -> El {
    let t = tokens(dark());
    let mono_size = t.number("font-size-xs").px();
    let mono_style = TextStyle::new(mono_size, t.number("font-weight-regular").px())
        .family(rune::Family::Mono)
        .lh(mono_size * t.number("line-height-normal").px());
    let mut line = row()
        .full_width()
        .min_w(0.0)
        .flex_wrap()
        .center_y()
        .gap(t.space(Space::Sm).px())
        .child(
            text(task_key)
                .font(mono_style)
                .color(t.color("text-primary"))
                .wrap_anywhere(),
        );
    if !role.is_empty() {
        line = line.child(
            text(role)
                .text_role(TextRole::Small)
                .color(t.color("text-secondary"))
                .wrap_anywhere(),
        );
    }
    line.child(
        text(status)
            .text_role(TextRole::Small)
            .color(t.color("text-secondary"))
            .wrap_anywhere(),
    )
}
