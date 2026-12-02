use super::{card_title, icons, info_tip, setting_row_with_info, settings_kit};
use crate::{
    Length, Space, TextRole,
    layout::{self, Layout},
    tokens,
};
use rune::{El, col, el, row, text};

pub fn binary_list(items: impl IntoIterator<Item = El>) -> El {
    let t = tokens(layout::dark());
    let mut list = col()
        .full_width()
        .min_w(0.0)
        .border(1.0, t.color("border-base"));
    for (index, item) in items.into_iter().enumerate() {
        list = list.child(if index == 0 {
            item
        } else {
            el().full_width()
                .min_w(0.0)
                .border_sides([1.0, 0.0, 0.0, 0.0], t.color("border-row"))
                .child(item)
        });
    }
    list
}

#[allow(clippy::too_many_arguments)]
pub fn binary_row_item<S: 'static>(
    label: &str,
    path: Option<&str>,
    caption: Option<&str>,
    selected: bool,
    disabled: bool,
    key: String,
    select: impl Fn(&mut S) + 'static,
    remove: Option<(String, &str, impl Fn(&mut S) + 'static)>,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let kit = &*crate::kit(dark);
    let select_rc = std::rc::Rc::new(move |s: &mut S, _: &mut rune::Tx| select(s));
    let click = select_rc.clone();
    let mut details = col()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .separate(Space::Xxs)
        .child(
            row()
                .full_width()
                .min_w(0.0)
                .center_y()
                .separate(Space::Sm)
                .child(
                    rune::icon(&icons::CHECK, 14.0)
                        .color(t.color("text-primary"))
                        .opacity(if selected { 1.0 } else { 0.0 })
                        .a11y_hidden(),
                )
                .child(
                    text(label)
                        .text_role(TextRole::Body)
                        .color(t.color("text-primary"))
                        .grow(1.0)
                        .shrink()
                        .truncate()
                        .a11y_hidden(),
                ),
        );
    if let Some(path) = path {
        details = details.child(
            el().pl(22.0).child(
                text(path)
                    .text_role(TextRole::Mono)
                    .color(t.color("text-muted"))
                    .literal_direction()
                    .truncate(),
            ),
        );
    }
    if let Some(caption) = caption {
        details = details.child(
            el().pl(22.0).child(
                text(caption)
                    .text_role(TextRole::Small)
                    .color(t.color("text-muted"))
                    .role("status"),
            ),
        );
    }
    let mut content_btn = row().key(key).role("button").label(label);
    if let Some(path) = path.filter(|p| *p != label) {
        content_btn = content_btn.description(path);
    }
    content_btn = content_btn
        .checked(selected)
        .disabled(disabled)
        .focusable(!disabled)
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .px(t.space(Space::Sm).px())
        .py(t.space(Space::Sm).px())
        .child(details);
    if !disabled {
        content_btn = content_btn
            .hover(t.color("surface-hover-overlay"))
            .on_press_tx(move |s, tx| click(s, tx))
            .on_key(layout::enter_action(select_rc));
    }
    let content_btn = content_btn.focus_ring(1.0, 0.0, kit.c.border_focus);
    let fill = if selected {
        t.color("selection-neutral-strong-bg")
    } else {
        rune::Color::TRANSPARENT
    };
    let mut line = row()
        .full_width()
        .min_w(0.0)
        .center_y()
        .fill(fill)
        .child(content_btn);
    if let Some((remove_key, remove_label, on_remove)) = remove {
        let on_remove_rc = std::rc::Rc::new(move |s: &mut S, _: &mut rune::Tx| on_remove(s));
        let click_rm = on_remove_rc.clone();
        let rm_btn = rune_kit::IconButton::new(&icons::TRASH_2)
            .variant(rune_kit::IconButtonVariant::GhostMuted)
            .control_size(rune_kit::ControlSize::Small)
            .label(remove_label)
            .help(remove_label)
            .disabled(disabled)
            .on_press_tx(move |s, tx| click_rm(s, tx))
            .build(kit)
            .key(remove_key);
        let rm_btn = if disabled {
            rm_btn
        } else {
            rm_btn.on_key(layout::enter_action(on_remove_rc))
        };
        line = line.child(el().pr(t.space(Space::Xs).px()).child(rm_btn));
    }
    line
}

pub fn color_scheme(
    title: &str,
    mode: &str,
    segments: El,
    contrast: El,
    workbench: El,
    name_editor: Option<El>,
    error: Option<El>,
) -> El {
    let t = tokens(layout::dark());
    let mode_group = row()
        .center_y()
        .flex_wrap()
        .separate(Space::Sm)
        .child(
            text(mode)
                .text_role(TextRole::Label)
                .color(t.color("text-muted")),
        )
        .child(segments);
    col()
        .full_width()
        .separate(Space::Sm)
        .child(card_title(title))
        .child(
            row()
                .full_width()
                .min_w(0.0)
                .flex_wrap()
                .center_y()
                .justify_between()
                .separate(Space::Sm)
                .pb(t.space(Space::Sm).px())
                .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"))
                .child(mode_group)
                .child(contrast),
        )
        .child(workbench)
        .children(name_editor)
        .children(error)
}

pub fn startup_state_card(
    title: &str,
    info: El,
    switch: El,
    clear_button: El,
    feedback: Option<(&str, bool)>,
) -> El {
    startup_state_card_with_profiles(title, info, switch, clear_button, feedback, None)
}

pub fn startup_state_card_with_profiles(
    title: &str,
    info: El,
    switch: El,
    clear_button: El,
    feedback: Option<(&str, bool)>,
    profiles: Option<El>,
) -> El {
    let t = tokens(layout::dark());
    let notice = feedback.map(|(message, is_error)| {
        let color = if is_error {
            t.color("status-error")
        } else {
            t.color("text-muted")
        };
        text(message)
            .role(if is_error { "alert" } else { "status" })
            .text_role(TextRole::Label)
            .color(color)
            .key("startup-state-feedback")
    });
    col()
        .key("startup-state-settings")
        .full_width()
        .separate(Space::Sm)
        .child(setting_row_with_info(title, Some(info), switch))
        .child(row().full_width().justify_end().child(clear_button))
        .children(notice)
        .children(profiles)
}

/// Sober pill chip badge for memory status counts matching Solid `.agent-memory-badge` (`PR20`).
pub fn memory_badge(label: &str, _warning: bool) -> El {
    let t = tokens(layout::dark());
    let style = rune::TextStyle::new(11.2, t.number("font-weight-medium").px()).lh(14.0);
    el().px(6.0)
        .py(2.0)
        .radius(t.length(Length::ChipRadius).px())
        .fill(t.color("surface-inset"))
        .child(text(label).font(style).color(t.color("text-primary")))
}

/// Inline Tidy button + info icon group sized to content so it stays on the same toolbar row
/// as the scope selector and wraps cleanly on narrow widths (`PR20`, matching Solid `.agent-memory-tidy`).
pub fn memory_tidy_group(button: El, info: El) -> El {
    row()
        .center_y()
        .separate(Space::Sm)
        .child(button)
        .child(info)
}

/// Memory toolbar: scope selector on the left, Tidy button + info icon aligned to the right (`PR20`).
pub fn memory_toolbar(left: El, right: El) -> El {
    row()
        .full_width()
        .min_w(0.0)
        .flex_wrap()
        .center_y()
        .justify_between()
        .separate(Space::Sm)
        .child(left)
        .child(right)
}

/// Top toolbar for Config Files: file selector on the left, status + icon buttons on the right (`PR34`).
pub fn config_files_toolbar(picker: El, status: Option<El>, save_btn: El, reload_btn: El) -> El {
    row()
        .full_width()
        .min_w(0.0)
        .flex_wrap()
        .center_y()
        .justify_between()
        .separate(Space::Sm)
        .child(el().grow(1.0).shrink().min_w(200.0).child(picker))
        .child(
            row()
                .center_y()
                .separate(Space::Xs)
                .children(status)
                .child(save_btn)
                .child(reload_btn),
        )
}

/// Multi-line scrollable monospace code editor for Config Files (`PR34`).
/// Never clamps to 1 line (`auto_grow(1, 1)` is never applied here).
pub fn code_editor<S: 'static>(
    edit: &rune::TextEdit,
    label: &str,
    placeholder: &str,
    disabled: bool,
    on_edit: impl for<'a> Fn(&'a mut S) -> &'a mut rune::TextEdit + 'static,
    on_change: impl Fn(&mut S, &mut rune::Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let mut kit = settings_kit(dark);
    let mono = rune::TextStyle::new(13.0, t.number("font-weight-regular").px())
        .lh(19.5)
        .mono();
    kit.ty.ui = mono;
    kit.ty.ui_compact = mono;
    kit.c.bg_base = t.color("surface-canvas");
    kit.c.border_muted = t.color("border-base");
    kit.elevation = kit.elevation.with_input(vec![rune::Shadow {
        inset: true,
        spread: 1.0,
        color: t.color("border-base"),
        ..Default::default()
    }]);
    rune_kit::TextArea::new(edit)
        .label(label)
        .placeholder(placeholder)
        .width(None)
        .rows(24)
        .max_height(540.0)
        .scroll_bar(true)
        .disabled(disabled)
        .on_edit(on_edit)
        .on_change(on_change)
        .build(&kit)
        .literal_direction()
}

pub fn contrast_controls<S: 'static>(
    label: &str,
    help: &str,
    help_open: bool,
    controls: El,
    toggle: impl Fn(&mut S) + 'static,
) -> El {
    let t = tokens(layout::dark());
    row()
        .flex_wrap()
        .center_y()
        .separate(Space::Xs)
        .child(
            text(label)
                .text_role(TextRole::Label)
                .color(t.color("text-muted")),
        )
        .child(info_tip(label, help, help_open, toggle).key("contrast-info"))
        .child(controls)
}
