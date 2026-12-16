//! Worktree create/delete modal layouts.
use crate::{
    Space, TextRole,
    layout::{self, Layout, enter_action},
    tokens,
    window_frame::{
        HeaderSurface, UtilityHeader, WindowElevation, WindowFrame, clamped_modal_width,
    },
};
use rune::{El, KeyEvent, ScrollSpec, Tx, col, row, text};
use std::rc::Rc;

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
    let width = clamped_modal_width(viewport.0, 440.0, 1400.0);

    let on_cancel = Rc::new(on_cancel);
    let cancel_press = on_cancel.clone();
    let dismiss_action = on_cancel;

    let header = UtilityHeader::new(title)
        .surface(HeaderSurface::Chrome)
        .title_role(TextRole::Label)
        .pad_uniform(Space::Sm)
        .close_control(close_control)
        .build_for(dark);

    let confirm_btn = crate::button::Button::primary(confirm_label)
        .disabled(confirm_disabled)
        .key(CREATE_CONFIRM)
        .on_press_tx(on_confirm)
        .build();
    let cancel_btn = crate::button::Button::secondary(cancel_label)
        .disabled(submitting)
        .key(CREATE_CANCEL)
        .on_press_tx(move |s, tx| cancel_press(s, tx))
        .build();

    let body = col()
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
        .child(crate::form_controls::labeled_field_with(
            field_label,
            input,
            None,
            error,
        ))
        .child(crate::button::confirm_footer(cancel_btn, confirm_btn));

    let card = WindowFrame::new(title)
        .key(CREATE_DIALOG)
        .width_px(width)
        .header(header)
        .child(body)
        .elevation(WindowElevation::Overlay)
        .build_for(dark)
        .on_key(on_key);
    let close = rune::TxHandler::new(move |s: &mut S, tx| dismiss_action(s, tx));
    crate::window_frame::centered_dialog(CREATE_DIALOG, "dialog", card, Some(close))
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
    let width = clamped_modal_width(viewport.0, 480.0, 1400.0);

    let header = UtilityHeader::new(title)
        .surface(HeaderSurface::Chrome)
        .title_role(TextRole::Label)
        .pad_uniform(Space::Sm)
        .close_control(close_control)
        .build_for(dark);

    let mut body = col()
        .key("worktree-delete-body")
        .full_width()
        .shrink()
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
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
        let count = options.len();
        let items = options.iter().enumerate().map(|(idx, opt)| {
            let slug = opt.slug.to_owned();
            let select = Rc::new({
                let on_select = on_select.clone();
                let slug = slug.clone();
                move |s: &mut S, tx: &mut Tx| on_select(s, slug.clone(), tx)
            });
            let press = select.clone();
            let (bg, hover) =
                crate::popup_list::option_row_colors(dark, opt.selected, false, submitting);
            let mut item = crate::list_row::apply_focus_ring(
                crate::popup_list::option_a11y(
                    row()
                        .key(format!("worktree-delete-option-{}", opt.slug))
                        .focusable(!submitting)
                        .full_width()
                        .center_y()
                        .pad(Space::Xs)
                        .fill(bg)
                        .child(
                            text(opt.label)
                                .text_role(TextRole::Small)
                                .color(t.color(if submitting {
                                    "text-muted"
                                } else {
                                    "text-primary"
                                }))
                                .truncate()
                                .a11y_hidden(),
                        ),
                    opt.label,
                    None,
                    None,
                    opt.selected,
                    submitting,
                    Some((idx, count)),
                ),
                dark,
                crate::list_row::RowFocusRing::Default,
            );
            if let Some(hover) = hover {
                item = item.hover(hover);
            }
            if !submitting {
                item = item
                    .cursor(rune::Cursor::Pointer)
                    .on_press(move |s: &mut S, tx: &mut rune::Tx| press(s, tx))
                    .on_key(enter_action(select));
            }
            item
        });
        let list = crate::popup_list::scrollable_listbox(
            "worktree-delete-list",
            title,
            140.0,
            None,
            false,
            items,
        )
        .border(1.0, t.color("border-base"))
        .border_layout();
        body = body.child(list);
    }

    if can_force {
        let force_checkbox = crate::selection_controls::Checkbox::new(force_label, force)
            .primary_label()
            .disabled(submitting)
            .on_toggle(on_toggle_force)
            .build()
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
                crate::feedback::Feedback::inline(crate::feedback::FeedbackTone::Error, err.title)
                    .text_role(TextRole::Label)
                    .build(),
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
                    )
                    .hover_scrollbar(),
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

    let cancel_btn = crate::button::Button::secondary(cancel_label)
        .disabled(submitting)
        .key(DELETE_CANCEL)
        .autofocus(true)
        .on_press_tx(on_cancel)
        .build();
    let confirm_btn = crate::button::Button::danger(confirm_label)
        .disabled(confirm_disabled)
        .key(DELETE_CONFIRM)
        .on_press_tx(on_confirm)
        .build();

    let footer = col()
        .full_width()
        .px(t.space(Space::Md).px())
        .pb(t.space(Space::Md).px())
        .pt(t.space(Space::Sm).px())
        .child(crate::button::confirm_footer(cancel_btn, confirm_btn));

    // Non-dismissible on outside click, matching Solid's destructive confirmation dialog.
    let card = WindowFrame::new(title)
        .alert()
        .key(DELETE_DIALOG)
        .width_px(width)
        .shrink_content()
        .min_height_px(0.0)
        .header(header)
        .child(body.hover_scrollbar())
        .footer(footer)
        .elevation(WindowElevation::Overlay)
        .build_for(dark)
        .on_key(on_key);
    crate::window_frame::centered_dialog(DELETE_DIALOG, "alertdialog", card, None)
}
