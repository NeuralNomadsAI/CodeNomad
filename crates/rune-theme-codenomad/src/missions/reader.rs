use super::{ARROW_UP_RIGHT, META_ICON_SIZE, StatusTone, TOOLBAR_ICON_SIZE, status_badge};
use crate::{
    Space, TextRole, info_trigger,
    layout::{Layout, dark},
    segmented::{SegmentedActivation, kit_fit},
    tokens,
};
use rune::{El, TextStyle, Tx, col, row, text};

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

/// Standalone info icon row rendered below the Mission Reader header band.
pub fn reader_info_row<S: 'static>(tip: &str, open: bool, toggle: impl Fn(&mut S) + 'static) -> El {
    row()
        .full_width()
        .center_y()
        .child(info_trigger::tip(tip, tip, open, toggle).key("mission-reader-info"))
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
/// header actions (e.g. Open conversation for a task), and close button.
pub fn reader_header(
    title: &str,
    status: Option<(&str, StatusTone)>,
    subtitle: Option<&str>,
    header_actions: impl IntoIterator<Item = El>,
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
    let bar = row()
        .full_width()
        .min_w(0.0)
        .center_y()
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Sm).px())
        .gap(t.space(Space::Sm).px())
        .fill(t.color("surface-secondary"))
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"))
        .child(left);
    bar.children(header_actions).child(close_button)
}

/// Compact header action button in Mission Reader (`Open conversation`).
pub fn reader_open_conversation_button<S: 'static>(
    label: &str,
    on_press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    crate::button::Button::secondary(label)
        .control_size(rune_kit::ControlSize::Small)
        .icon(&ARROW_UP_RIGHT)
        .icon_size(TOOLBAR_ICON_SIZE)
        .on_press_tx(on_press)
        .build()
        .shrink()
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
    crate::disclosure::DisclosureHeader::new(open)
        .label(label)
        .fit_width(true)
        .min_h(24.0)
        .px(2.0)
        .py(2.0)
        .chevron(crate::disclosure::chevron(open, META_ICON_SIZE).color(t.color("text-secondary")))
        .child(
            text(label)
                .font(style)
                .color(t.color("text-secondary"))
                .wrap_anywhere()
                .shrink()
                .min_w(0.0),
        )
        .on_toggle_tx(on_toggle)
        .build()
}

/// Plain text outcome/status line in the Mission Task Reader body (no pill badge).
pub fn reader_status_line(label: &str) -> El {
    let t = tokens(dark());
    text(label)
        .font(t.text(TextRole::Body))
        .color(t.color("text-primary"))
        .wrap_anywhere()
}

/// Inline dependency / task navigation button inside the Mission Reader.
pub fn reader_task_link<S: 'static>(
    label: &str,
    disabled: bool,
    on_press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    crate::button::Button::link(label)
        .control_size(rune_kit::ControlSize::Mini)
        .disabled(disabled)
        .on_press_tx(on_press)
        .build()
        .self_start()
        .shrink()
        .min_w(0.0)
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

/// Pick between the written summary and the node view.
pub fn reader_mode_switch<S: 'static>(
    label: &str,
    options: [&str; 2],
    selected: usize,
    locale: &str,
    choose: impl Fn(&mut S, usize, &mut Tx) + 'static,
) -> El {
    kit_fit(
        Some("mission-reader-mode"),
        label,
        &options,
        Some(selected),
        false,
        SegmentedActivation::ExplicitCommit,
        Some(locale),
        choose,
    )
    .shrink()
}
