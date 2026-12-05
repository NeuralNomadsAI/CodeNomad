use super::{bordered_control, changes};
use crate::{
    Space, TextRole,
    layout::{Layout, dark},
    tokens,
};
use rune::{El, Tx, col, row, text};
use std::rc::Rc;

pub fn file_row(selected: bool) -> El {
    let t = tokens(dark());
    let body = row()
        .full_width()
        .items_center()
        .hover_group()
        .hover_motion(rune::Anim::INSTANT, rune::Anim::INSTANT);
    if selected {
        body.fill(t.color("selection-neutral-bg"))
    } else {
        body.hover(t.color("surface-hover-overlay"))
    }
}

pub fn file_row_actions(reveal: bool) -> El {
    let t = tokens(dark());
    row()
        .items_center()
        .pr(t.space(Space::Xs).px())
        .gap(t.metric("fileRowActions", "gap").px())
        .motion(rune::Spring::NONE)
        .group_opacity(if reveal { 1.0 } else { 0.0 }, 1.0)
}

pub fn change_section_button<S: 'static>(
    name: &str,
    count: usize,
    open: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(dark());
    let title = |property| t.metric("gitSectionTitle", property).px();
    let chip = |property| t.metric("gitSectionCount", property).px();
    let title_font =
        rune::TextStyle::new(title("fontSize"), title("fontWeight")).lh(title("lineHeight"));
    let focus_width = t.metric("windowIconFocus", "outlineWidth").px();
    let label = format!("{name} · {count}");
    let ink = t.color("text-secondary");
    let counter = text(count.to_string())
        .font(
            rune::TextStyle::new(chip("fontSize"), t.number("font-weight-regular").px())
                .lh(chip("lineHeight")),
        )
        .color(t.color("text-muted"))
        .fill(t.color("surface-inset"))
        .radius(t.number("chip-radius").px())
        .opacity(chip("opacity"))
        .px(chip("paddingLeft"))
        .py(chip("paddingTop"))
        .border(chip("borderTopWidth"), t.color("border-base"))
        .border_layout()
        .a11y_hidden();
    let press = Rc::new(press);
    let key_press = press.clone();
    row()
        .full_width()
        .px(t.space(Space::Sm).px())
        .py(t.space(Space::Xs).px())
        .items_center()
        .gap(t.metric("gitSection", "columnGap").px())
        .hover(t.color("surface-hover"))
        .focus_ring(focus_width, -focus_width, t.color("focus-ring-color"))
        .role("button")
        .label(label)
        .expanded(open)
        .focusable(true)
        .child(crate::disclosure::chevron(open, t.length(crate::Length::Icon).px()).color(ink))
        .child(
            text(name.to_uppercase())
                .key("git-section-title")
                .font(title_font)
                .color(ink)
                .truncate()
                .remaining()
                .a11y_hidden(),
        )
        .child(counter)
        .on_press_tx(move |s, tx| press(s, tx))
        .on_key(move |s: &mut S, key, tx| {
            if key.key != rune::Key::Enter || key.mods != rune::Mods::default() {
                return false;
            }
            if !tx.key_repeat() {
                key_press(s, tx);
            }
            true
        })
}

pub fn panel_more_button<S: 'static>(
    label: impl Into<String>,
    help: Option<String>,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(dark());
    let focus_width = t.metric("windowIconFocus", "outlineWidth").px();
    let label = label.into();
    let mut button = row()
        .full_width()
        .justify_center()
        .items_center()
        .pad(Space::Sm)
        .role("button")
        .label(label.clone())
        .focusable(!disabled)
        .disabled(disabled)
        .focus_ring(focus_width, -focus_width, t.color("focus-ring-color"))
        .child(
            text(label)
                .text_role(TextRole::Small)
                .color(t.color("text-secondary"))
                .truncate()
                .content_direction()
                .a11y_hidden(),
        );
    if let Some(help) = help {
        button = button.help(help);
    }
    if disabled {
        button.opacity(0.5)
    } else {
        let press = Rc::new(press);
        let key_press = press.clone();
        button
            .hover(t.color("surface-hover"))
            .on_press_tx(move |s, tx| press(s, tx))
            .on_key(move |s: &mut S, key, tx| {
                let activate = key.key == rune::Key::Enter
                    || matches!(&key.key, rune::Key::Text(ch) if ch == " ");
                if !activate || key.mods != rune::Mods::default() {
                    return false;
                }
                if !tx.key_repeat() {
                    key_press(s, tx);
                }
                true
            })
    }
}

pub fn stage_action_button<S: 'static>(
    action: impl Into<String>,
    path: Option<&str>,
    help: Option<String>,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(dark());
    let focus_width = t.metric("windowIconFocus", "outlineWidth").px();
    let action = action.into();
    let accessible = match path {
        Some(path) => format!("{action} · {path}"),
        None => action.clone(),
    };
    let ink = t.color("text-secondary");
    let mut verb = text(action)
        .key("git-stage-action-verb")
        .text_role(TextRole::Small)
        .color(ink)
        .truncate()
        .content_direction()
        .a11y_hidden();
    if path.is_none() {
        verb = verb.shrink().min_w(0.0);
    }
    let mut content = row()
        .items_center()
        .justify_center()
        .w_full()
        .shrink()
        .min_w(0.0)
        .child(verb);
    if let Some(path) = path {
        content = content
            .child(
                text(" · ")
                    .text_role(TextRole::Small)
                    .color(ink)
                    .a11y_hidden(),
            )
            .child(
                text(path)
                    .key("git-stage-action-path")
                    .text_role(TextRole::Small)
                    .color(ink)
                    .truncate()
                    .shrink()
                    .min_w(0.0)
                    .literal_direction()
                    .a11y_hidden(),
            );
    }
    let mut button = row()
        .full_width()
        .justify_center()
        .items_center()
        .pad(Space::Sm)
        .fill(rune::Color::TRANSPARENT)
        .role("button")
        .label(accessible)
        .focusable(!disabled)
        .disabled(disabled)
        .focus_ring(focus_width, -focus_width, t.color("focus-ring-color"))
        .child(content);
    if let Some(help) = help {
        button = button.help(help);
    }
    if disabled {
        button.opacity(0.5)
    } else {
        let press = Rc::new(press);
        let key_press = press.clone();
        button
            .cursor(rune::Cursor::Pointer)
            .hover(t.color("surface-hover"))
            .on_press_tx(move |s, tx| press(s, tx))
            .on_key(move |s: &mut S, key, tx| {
                let activate = key.key == rune::Key::Enter
                    || matches!(&key.key, rune::Key::Text(ch) if ch == " ");
                if !activate || key.mods != rune::Mods::default() {
                    return false;
                }
                if !tx.key_repeat() {
                    key_press(s, tx);
                }
                true
            })
    }
}

#[allow(clippy::too_many_arguments)]
pub fn file_item<S: 'static>(
    path: String,
    kind: String,
    colored_status: bool,
    counts: Option<(u64, u64)>,
    help: String,
    disabled: bool,
    selected: bool,
    multi_select: bool,
    click: impl Fn(&mut S, rune::Mods, &mut Tx) + 'static,
) -> El {
    let t = tokens(dark());
    let small = t.text(TextRole::Small);
    let focus_width = t.metric("windowIconFocus", "outlineWidth").px();
    let label = counts.map_or_else(
        || format!("{kind} {path}"),
        |(a, d)| format!("{kind} {path} +{a} −{d}"),
    );
    let status_ink = if colored_status {
        match kind.as_str() {
            "A" => t.color("status-success"),
            "D" => t.color("status-error"),
            _ => t.color("text-muted"),
        }
    } else {
        t.color("text-muted")
    };
    let mut item = row()
        .remaining()
        .shrink()
        .min_w(0.0)
        .min_h(t.length(crate::Length::TouchCompact).px())
        .items_center()
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Sm).px())
        .gap(t.space(Space::Sm).px())
        .role("button")
        .label(label)
        .help(help)
        .focusable(!disabled)
        .disabled(disabled)
        .checked(selected)
        .focus_ring(focus_width, -focus_width, t.color("focus-ring-color"))
        .child(
            text(kind)
                .w(t.length(crate::Length::Icon).px())
                .font(small.mono())
                .color(status_ink)
                .a11y_hidden(),
        )
        .child(
            text(path)
                .font(small)
                .color(t.color("text-primary"))
                .truncate()
                .remaining()
                .shrink()
                .min_w(0.0)
                .literal_direction()
                .a11y_hidden(),
        )
        .child(counts.map_or_else(rune::el, |(plus, minus)| {
            changes(plus, minus)
                .opacity(t.metric("gitCount", "opacity").px())
                .a11y_hidden()
        }));
    if disabled {
        item.opacity(0.5)
    } else {
        let click = Rc::new(click);
        let key_click = click.clone();
        item = item
            .on_press_tx(move |s, tx| click(s, tx.mods(), tx))
            .on_key(move |s: &mut S, key, tx| {
                let activate = key.key == rune::Key::Enter
                    || matches!(&key.key, rune::Key::Text(ch) if ch == " ");
                let allowed_mods = if multi_select {
                    !key.mods.alt
                } else {
                    key.mods == rune::Mods::default()
                };
                if !activate || !allowed_mods {
                    return false;
                }
                if !tx.key_repeat() {
                    key_click(s, key.mods, tx);
                }
                true
            });
        item
    }
}

pub fn filter_bar(input: El) -> El {
    let t = tokens(dark());
    col()
        .full_width()
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Sm).px())
        .child(input)
}

pub fn filter_input<S: 'static>(
    value: &rune::edit::TextEdit,
    label: &str,
    edit: impl for<'a> Fn(&'a mut S) -> &'a mut rune::edit::TextEdit + 'static,
) -> El {
    let dark = dark();
    let t = tokens(dark);
    let small = t.text(TextRole::Small);
    let height = small.line_px() + 2.0 * t.space(Space::Xs).px();
    bordered_control(
        crate::layout::hinted_field(value, label)
            .label(label)
            .text_style(small)
            .height(height)
            .input_mode(rune::InputMode::Search)
            .autofill(rune::Autofill::Off)
            .on_edit(edit)
            .build(&crate::field_kit(dark)),
    )
    .key("git-filter")
}
