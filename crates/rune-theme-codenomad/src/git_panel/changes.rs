use super::changes;
use crate::{
    Space, TextRole,
    button::{Button, ControlSize},
    kit,
    layout::{Layout, dark},
    tokens,
};
use rune::{El, Tx, col, row, text};
use std::rc::Rc;

pub fn file_row(selected: bool) -> El {
    crate::list_row::selectable_row_shell(
        dark(),
        selected,
        crate::list_row::RowSelection::Neutral,
        crate::list_row::RowDivider::None,
        true,
    )
}

pub fn file_row_actions(reveal: bool) -> El {
    let t = tokens(dark());
    crate::list_row::RowActions::new(crate::list_row::RowActionReveal::from_always(reveal))
        .pr(t.space(Space::Xs).px())
        .build()
}

pub fn change_section_button<S: 'static>(
    name: &str,
    count: usize,
    open: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(dark());
    let title = |property| t.metric("gitSectionTitle", property).px();
    let title_font =
        rune::TextStyle::new(title("fontSize"), title("fontWeight")).lh(title("lineHeight"));
    let label = format!("{name} · {count}");
    let ink = t.color("text-secondary");
    let counter = crate::chip::section_counter(count, true);
    crate::disclosure::DisclosureHeader::new(open)
        .label(label)
        .px(t.space(Space::Sm).px())
        .py(t.space(Space::Xs).px())
        .gap(t.metric("gitSection", "columnGap").px())
        .hover(crate::disclosure::HoverFill::Surface)
        .chevron(crate::disclosure::chevron(open, t.length(crate::Length::Icon).px()).color(ink))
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
        .on_toggle_tx(press)
        .build()
}

pub fn panel_more_button<S: 'static>(
    label: impl Into<String>,
    help: Option<String>,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark_mode = dark();
    let t = tokens(dark_mode);
    let focus_width = t.metric("windowIconFocus", "outlineWidth").px();
    let hover = t.color("surface-hover");
    let skin =
        rune_kit::ButtonSkin::for_variant(&kit(dark_mode), rune_kit::ButtonVariant::GhostMuted)
            .hover(hover)
            .pressed(hover);
    let label = label.into();
    let text_label = label.clone();
    let mut btn = Button::ghost(label)
        .muted(true)
        .control_size(ControlSize::Small)
        .skin(skin)
        .label_with(move |style, ink| {
            text(text_label)
                .font(style)
                .color(ink)
                .truncate()
                .content_direction()
        })
        .disabled(disabled)
        .on_press_tx(press);
    if let Some(help) = help {
        btn = btn.help(help);
    }
    btn.build_for(dark_mode)
        .full_width()
        .h(t.length(crate::Length::Control).px())
        .px(t.space(Space::Sm).px())
        .focus_ring(focus_width, -focus_width, t.color("focus-ring-color"))
}

pub fn stage_action_button<S: 'static>(
    action: impl Into<String>,
    path: Option<&str>,
    help: Option<String>,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark_mode = dark();
    let t = tokens(dark_mode);
    let focus_width = t.metric("windowIconFocus", "outlineWidth").px();
    let hover = t.color("surface-hover");
    let skin =
        rune_kit::ButtonSkin::for_variant(&kit(dark_mode), rune_kit::ButtonVariant::GhostMuted)
            .hover(hover)
            .pressed(hover);
    let action = action.into();
    let path = path.map(str::to_owned);
    let accessible = match path.as_deref() {
        Some(path) => format!("{action} · {path}"),
        None => action.clone(),
    };
    let mut btn = Button::ghost(accessible)
        .muted(true)
        .control_size(ControlSize::Small)
        .skin(skin)
        .label_with(move |style, ink| {
            let mut verb = text(action)
                .key("git-stage-action-verb")
                .font(style)
                .color(ink)
                .truncate()
                .content_direction();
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
                content = content.child(text(" · ").font(style).color(ink)).child(
                    text(path)
                        .key("git-stage-action-path")
                        .font(style)
                        .color(ink)
                        .truncate()
                        .shrink()
                        .min_w(0.0)
                        .literal_direction(),
                );
            }
            content
        })
        .disabled(disabled)
        .on_press_tx(press);
    if let Some(help) = help {
        btn = btn.help(help);
    }
    btn.build_for(dark_mode)
        .full_width()
        .h(t.length(crate::Length::Control).px())
        .px(t.space(Space::Sm).px())
        .focus_ring(focus_width, -focus_width, t.color("focus-ring-color"))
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
    let mut item = crate::list_row::apply_focus_ring(
        row()
            .remaining()
            .shrink()
            .min_w(0.0)
            .min_h(t.length(crate::Length::TouchCompact).px())
            .items_center()
            .px(t.space(Space::Md).px())
            .py(t.space(Space::Sm).px())
            .gap(t.space(Space::Sm).px())
            .role("option")
            .label(label)
            .help(help)
            .focusable(!disabled)
            .disabled(disabled)
            .checked(selected),
        dark(),
        crate::list_row::RowFocusRing::Default,
    )
    .child(
        text(kind)
            .w(t.length(crate::Length::Icon).px())
            .font(small.mono())
            .color(status_ink)
            .a11y_hidden(),
    )
    .child(crate::list_row::row_literal(&path, small, t.color("text-primary")).a11y_hidden())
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
            .on_press(move |s: &mut S, tx: &mut rune::Tx| click(s, tx.mods(), tx))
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
