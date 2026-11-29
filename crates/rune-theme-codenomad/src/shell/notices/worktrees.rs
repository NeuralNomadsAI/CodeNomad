//! Worktree sidebar bar and create/delete modal layouts.
use crate::{
    Length, Space, TextRole, kit,
    layout::{self, Layout, enter_action},
    shell::icons,
    tokens,
};
use rune::{Color, Direction, El, KeyEvent, ScrollSpec, Tx, col, row, text};
use std::rc::Rc;

pub const SIDEBAR_BAR: &str = "worktree-sidebar-bar";
pub const SIDEBAR_CREATE: &str = "worktree-create-open";
pub const SIDEBAR_DELETE: &str = "worktree-delete-open";

pub const CREATE_DIALOG: &str = "worktree-create-dialog";
pub const CREATE_CANCEL: &str = "worktree-create-cancel";
pub const CREATE_CONFIRM: &str = "worktree-create-confirm";

pub const DELETE_DIALOG: &str = "worktree-delete-dialog";
pub const DELETE_CANCEL: &str = "worktree-delete-cancel";
pub const DELETE_CONFIRM: &str = "worktree-delete-confirm";
pub const DELETE_FORCE: &str = "worktree-delete-force";
pub const DELETE_COPY_RAW: &str = "worktree-delete-copy-raw";
pub const DELETE_COPY_SANITIZED: &str = "worktree-delete-copy-sanitized";

pub struct WorktreeOption<'a> {
    pub slug: &'a str,
    pub label: &'a str,
    pub selected: bool,
}

pub struct DeleteErrorView<'a> {
    pub title: &'a str,
    pub cause_label: &'a str,
    pub cause: &'a str,
    pub next_step_label: &'a str,
    pub next_step: &'a str,
    pub raw_message: &'a str,
    pub copy_raw_label: &'a str,
    pub copy_sanitized_label: &'a str,
}

#[allow(clippy::too_many_arguments)]
pub fn sidebar_bar<S: 'static>(
    current_label: &str,
    current_tooltip: &str,
    create_label: &str,
    delete_label: &str,
    create_disabled: bool,
    delete_disabled: bool,
    touch: bool,
    on_create: impl Fn(&mut S, &mut Tx) + 'static,
    on_delete: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let border_w = t.metric("tabActive", "borderBottomWidth").px();
    let btn_size = if touch {
        t.length(Length::TouchTarget).px()
    } else {
        24.0
    };
    let icon_size = t.length(Length::Icon).px();

    let on_create = Rc::new(on_create);
    let create_press = on_create.clone();
    let mut create_btn = row()
        .key(SIDEBAR_CREATE)
        .role("button")
        .focusable(true)
        .disabled(create_disabled)
        .label(create_label)
        .help(create_label)
        .size(btn_size, btn_size)
        .center()
        .fill(Color::TRANSPARENT)
        .hover(if create_disabled {
            Color::TRANSPARENT
        } else {
            t.color("surface-hover")
        })
        .opacity(if create_disabled { 0.35 } else { 0.85 })
        .focus_ring(
            t.metric("windowIconFocus", "outlineWidth").px(),
            -1.0,
            t.color("accent-primary"),
        )
        .child(
            rune::icon(&icons::PLUS, icon_size)
                .color(t.color("text-primary"))
                .a11y_hidden(),
        );
    if !create_disabled {
        create_btn = create_btn
            .on_press_tx(move |s, tx| create_press(s, tx))
            .on_key(enter_action(on_create));
    }

    let on_delete = Rc::new(on_delete);
    let delete_press = on_delete.clone();
    let mut delete_btn = row()
        .key(SIDEBAR_DELETE)
        .role("button")
        .focusable(true)
        .disabled(delete_disabled)
        .label(delete_label)
        .help(delete_label)
        .size(btn_size, btn_size)
        .center()
        .fill(Color::TRANSPARENT)
        .hover(if delete_disabled {
            Color::TRANSPARENT
        } else {
            t.color("status-error").alpha(0.12)
        })
        .opacity(if delete_disabled { 0.35 } else { 0.85 })
        .focus_ring(
            t.metric("windowIconFocus", "outlineWidth").px(),
            -1.0,
            t.color("accent-primary"),
        )
        .child(
            rune::icon(&icons::TRASH, icon_size)
                .color(t.color("text-primary"))
                .a11y_hidden(),
        );
    if !delete_disabled {
        delete_btn = delete_btn
            .on_press_tx(move |s, tx| delete_press(s, tx))
            .on_key(enter_action(on_delete));
    }

    row()
        .key(SIDEBAR_BAR)
        .full_width()
        .min_w(0.0)
        .center_y()
        .px(t.space(Space::Sm).px())
        .py(t.space(Space::Xs).px())
        .gap(t.space(Space::Xs).px())
        .border_sides([border_w, 0.0, 0.0, 0.0], t.color("border-base"))
        .border_layout()
        .child(
            rune::icon(&icons::GIT_BRANCH, icon_size)
                .color(t.color("text-muted"))
                .a11y_hidden(),
        )
        .child(
            text(current_label)
                .text_role(TextRole::Small)
                .color(t.color("text-secondary"))
                .help(current_tooltip)
                .truncate()
                .min_w(0.0)
                .grow(1.0)
                .shrink()
                .dir(Direction::Auto),
        )
        .child(create_btn)
        .child(delete_btn)
}

#[allow(clippy::too_many_arguments)]
pub fn create_dialog<S: 'static>(
    title: &str,
    description: &str,
    source_summary: &str,
    field_label: &str,
    input: El,
    error: Option<&str>,
    close_control: El,
    cancel_label: &str,
    confirm_label: &str,
    confirm_disabled: bool,
    submitting: bool,
    viewport: (f32, f32),
    on_key: impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static,
    on_cancel: impl Fn(&mut S, &mut Tx) + 'static,
    on_confirm: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let k = kit(dark);
    let inset = t.space(Space::Md).px();
    let vw = if viewport.0 > 0.0 { viewport.0 } else { 1400.0 };
    let vh = if viewport.1 > 0.0 { viewport.1 } else { 900.0 };
    let width = (vw - inset * 2.0).clamp(0.0, 440.0);
    let left = ((vw - width) / 2.0).max(inset);
    let top = (vh * 0.16).clamp(inset, 128.0);

    let on_cancel = Rc::new(on_cancel);
    let cancel_press = on_cancel.clone();
    let dismiss_action = on_cancel;
    let on_confirm = Rc::new(on_confirm);
    let confirm_press = on_confirm.clone();

    let header = row()
        .full_width()
        .center_y()
        .justify_between()
        .pad(Space::Sm)
        .separate(Space::Sm)
        .fill(t.color("surface-chrome"))
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-divider"))
        .border_layout()
        .child(
            text(title)
                .text_role(TextRole::Label)
                .color(t.color("text-primary"))
                .role("heading")
                .truncate(),
        )
        .child(close_control);

    let confirm_btn = rune_kit::Button::new(confirm_label)
        .variant(rune_kit::ButtonVariant::Submit)
        .disabled(confirm_disabled)
        .on_press_tx(move |s, tx| confirm_press(s, tx))
        .build(&k)
        .on_key(enter_action(on_confirm))
        .key(CREATE_CONFIRM);
    let cancel_btn = layout::button_tx(cancel_label, submitting, move |s, tx| cancel_press(s, tx))
        .key(CREATE_CANCEL);

    let mut body = col()
        .full_width()
        .pad(Space::Md)
        .separate(Space::Sm)
        .child(
            text(description)
                .text_role(TextRole::Small)
                .color(t.color("text-secondary"))
                .wrap(),
        )
        .child(
            text(source_summary)
                .text_role(TextRole::Small)
                .color(t.color("text-muted"))
                .truncate(),
        )
        .child(
            text(field_label)
                .text_role(TextRole::Small)
                .color(t.color("text-secondary")),
        )
        .child(input);

    if let Some(err) = error.filter(|e| !e.is_empty()) {
        body = body.child(
            text(err)
                .text_role(TextRole::Small)
                .color(t.color("status-error"))
                .role("alert")
                .wrap(),
        );
    }

    let body = body.child(
        row()
            .full_width()
            .justify_end()
            .separate(Space::Sm)
            .child(cancel_btn)
            .child(confirm_btn),
    );

    let surface = col()
        .key(CREATE_DIALOG)
        .role("dialog")
        .label(title)
        .w(width)
        .fill(t.color("surface-overlay"))
        .border(1.0, t.color("border-base"))
        .border_layout()
        .child(header)
        .child(body);
    k.elevate(surface, &k.elevation.overlay)
        .pin(Some(left), Some(top), None, None)
        .on_key(on_key)
        .modal_tx(true, move |s, tx| dismiss_action(s, tx))
        .raise()
}

#[allow(clippy::too_many_arguments)]
pub fn delete_dialog<S: 'static>(
    title: &str,
    description: &str,
    target_summary: &str,
    options: &[WorktreeOption<'_>],
    can_force: bool,
    force: bool,
    force_label: &str,
    error: Option<DeleteErrorView<'_>>,
    close_control: El,
    cancel_label: &str,
    confirm_label: &str,
    confirm_disabled: bool,
    submitting: bool,
    viewport: (f32, f32),
    on_select: impl Fn(&mut S, String, &mut Tx) + Clone + 'static,
    on_toggle_force: impl Fn(&mut S) + 'static,
    on_copy_raw: impl Fn(&mut S, &mut Tx) + 'static,
    on_copy_sanitized: impl Fn(&mut S, &mut Tx) + 'static,
    on_key: impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static,
    on_cancel: impl Fn(&mut S, &mut Tx) + 'static,
    on_confirm: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let k = kit(dark);
    let inset = t.space(Space::Md).px();
    let vw = if viewport.0 > 0.0 { viewport.0 } else { 1400.0 };
    let vh = if viewport.1 > 0.0 { viewport.1 } else { 900.0 };
    let width = (vw - inset * 2.0).clamp(0.0, 480.0);
    let left = ((vw - width) / 2.0).max(inset);
    let top = (vh * 0.12).clamp(inset, 112.0);

    let on_cancel = Rc::new(on_cancel);
    let cancel_press = on_cancel.clone();
    let on_confirm = Rc::new(on_confirm);
    let confirm_press = on_confirm.clone();

    let header = row()
        .full_width()
        .center_y()
        .justify_between()
        .pad(Space::Sm)
        .separate(Space::Sm)
        .fill(t.color("surface-chrome"))
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-divider"))
        .border_layout()
        .child(
            text(title)
                .text_role(TextRole::Label)
                .color(t.color("text-primary"))
                .role("heading")
                .truncate(),
        )
        .child(close_control);

    let mut body = col()
        .full_width()
        .pad(Space::Md)
        .separate(Space::Sm)
        .child(
            text(description)
                .text_role(TextRole::Small)
                .color(t.color("text-secondary"))
                .wrap(),
        )
        .child(
            text(target_summary)
                .text_role(TextRole::Label)
                .color(t.color("text-primary"))
                .truncate(),
        );

    if options.len() > 1 {
        let mut list = col()
            .role("listbox")
            .label(title)
            .full_width()
            .max_h(140.0)
            .border(1.0, t.color("border-base"))
            .border_layout()
            .scroll(ScrollSpec {
                stick_bottom: false,
            });
        for opt in options {
            let slug = opt.slug.to_owned();
            let select = Rc::new({
                let on_select = on_select.clone();
                let slug = slug.clone();
                move |s: &mut S, tx: &mut Tx| on_select(s, slug.clone(), tx)
            });
            let press = select.clone();
            let mut item = row()
                .key(format!("worktree-delete-option-{}", opt.slug))
                .role("option")
                .focusable(true)
                .disabled(submitting)
                .focus_selected(opt.selected)
                .label(opt.label)
                .full_width()
                .center_y()
                .pad(Space::Xs)
                .fill(if opt.selected {
                    t.color("menu-item-selected-bg")
                } else {
                    Color::TRANSPARENT
                })
                .hover(t.color("menu-item-hover-bg"))
                .child(
                    text(opt.label)
                        .text_role(TextRole::Small)
                        .color(t.color("text-primary"))
                        .truncate()
                        .a11y_hidden(),
                );
            if !submitting {
                item = item
                    .on_press_tx(move |s, tx| press(s, tx))
                    .on_key(enter_action(select));
            }
            list = list.child(item);
        }
        body = body.child(list);
    }

    if can_force {
        let force_checkbox = rune_kit::Checkbox::new(force)
            .label(force_label)
            .disabled(submitting)
            .on_toggle(on_toggle_force)
            .build(&k)
            .key(DELETE_FORCE);
        body = body.child(force_checkbox);
    } else {
        let _ = (force, force_label, on_toggle_force);
    }

    if let Some(err) = error {
        let copy_raw =
            layout::button_tx(err.copy_raw_label, false, on_copy_raw).key(DELETE_COPY_RAW);
        let copy_sanitized = layout::button_tx(err.copy_sanitized_label, false, on_copy_sanitized)
            .key(DELETE_COPY_SANITIZED);
        let err_card = col()
            .key("worktree-delete-error")
            .full_width()
            .pad(Space::Sm)
            .separate(Space::Xs)
            .fill(t.color("surface-inset"))
            .border(1.0, t.color("status-error").alpha(0.45))
            .border_layout()
            .child(
                text(err.title)
                    .text_role(TextRole::Label)
                    .color(t.color("status-error"))
                    .role("alert")
                    .wrap(),
            )
            .child(
                text(format!("{} {}", err.cause_label, err.cause))
                    .text_role(TextRole::Small)
                    .color(t.color("text-primary"))
                    .wrap(),
            )
            .child(
                text(format!("{} {}", err.next_step_label, err.next_step))
                    .text_role(TextRole::Small)
                    .color(t.color("text-secondary"))
                    .wrap(),
            )
            .child(
                col()
                    .key("worktree-delete-error-raw")
                    .full_width()
                    .max_h(96.0)
                    .scroll(ScrollSpec {
                        stick_bottom: false,
                    })
                    .child(
                        text(err.raw_message)
                            .text_role(TextRole::Small)
                            .color(t.color("text-muted"))
                            .wrap_anywhere(),
                    ),
            )
            .child(
                row()
                    .full_width()
                    .justify_end()
                    .separate(Space::Xs)
                    .child(copy_raw)
                    .child(copy_sanitized),
            );
        body = body.child(err_card);
    }

    let cancel_btn = layout::button_tx(cancel_label, submitting, move |s, tx| cancel_press(s, tx))
        .key(DELETE_CANCEL)
        .autofocus();
    let confirm_btn = rune_kit::Button::new(confirm_label)
        .variant(rune_kit::ButtonVariant::Danger)
        .disabled(confirm_disabled)
        .on_press_tx(move |s, tx| confirm_press(s, tx))
        .build(&k)
        .key(DELETE_CONFIRM)
        .on_key(enter_action(on_confirm));

    let body = body.child(
        row()
            .full_width()
            .justify_end()
            .separate(Space::Sm)
            .child(cancel_btn)
            .child(confirm_btn),
    );

    // Non-dismissible on outside click, matching Solid's destructive confirmation dialog.
    let surface = col()
        .key(DELETE_DIALOG)
        .role("alertdialog")
        .label(title)
        .w(width)
        .fill(t.color("surface-overlay"))
        .border(1.0, t.color("border-base"))
        .border_layout()
        .child(header)
        .child(body);
    k.elevate(surface, &k.elevation.overlay)
        .pin(Some(left), Some(top), None, None)
        .on_key(on_key)
        .modal_tx(true, |_: &mut S, _: &mut Tx| {})
        .raise()
}
