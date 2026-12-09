//! Modal dialogs owned by the launcher: Clone repository (A6) and Instance disconnected.
use crate::{
    Length, Space, TextRole,
    button::{Button, confirm_footer, modal_footer},
    kit,
    layout::{self, Layout, dark},
    tokens,
};
use rune::{El, KeyEvent, TextStyle, Tx, col, row, text};
use std::rc::Rc;

pub const CLONE_DIALOG: &str = "clone-repository-dialog";
pub const CLONE_REPO_FIELD: &str = "clone-dialog-repo-url";
pub const CLONE_DEST_FIELD: &str = "clone-dialog-dest-path";
pub const CLONE_BROWSE_BUTTON: &str = "clone-dialog-browse";
pub const CLONE_CLEANUP_CHECKBOX: &str = "clone-dialog-cleanup";
pub const CLONE_CANCEL_BUTTON: &str = "clone-dialog-cancel";
pub const CLONE_SUBMIT_BUTTON: &str = "clone-dialog-submit";

pub const DISCONNECTED_DIALOG: &str = "instance-disconnected-dialog";
pub const DISCONNECTED_CLOSE_BUTTON: &str = "instance-disconnected-close";

fn centered_modal<S: 'static>(
    key: &str,
    role: &'static str,
    title: &str,
    max_width: f32,
    viewport: (f32, f32),
    body: El,
    on_key: impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static,
    on_backdrop: Option<Rc<dyn Fn(&mut S, &mut Tx)>>,
) -> El {
    let t = tokens(dark());
    let k = kit(dark());
    let inset = t.space(Space::Md).px();
    let vw = if viewport.0 > 0.0 { viewport.0 } else { 1280.0 };
    let vh = if viewport.1 > 0.0 { viewport.1 } else { 800.0 };
    let width = (vw - inset * 2.0).clamp(0.0, max_width);
    let max_h = (vh - inset * 2.0).max(160.0);

    let mut card = col()
        .key(key.to_owned())
        .w(width)
        .max_h(max_h)
        .pad(Space::Lg)
        .separate(Space::Md)
        .fill(t.color("surface-overlay"))
        .border(1.0, t.color("border-base"))
        .border_layout()
        .role(role)
        .label(title)
        .focus_group()
        .focusable(true)
        .tab_index(-1)
        .on_key(on_key)
        .child(body);
    card = k.elevate(card, &k.elevation.floating);
    let card = if let Some(dismiss) = on_backdrop {
        card.modal_tx(true, move |s, tx| dismiss(s, tx))
    } else {
        card.modal_tx(true, |_: &mut S, _| {})
    };
    col()
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .center()
        .fill(t.color("overlay-scrim"))
        .child(card)
        .raise()
}

#[allow(clippy::too_many_arguments)]
pub fn clone_dialog<S: 'static>(
    title: &str,
    repo_label: &str,
    repo_field: El,
    dest_label: &str,
    dest_field: El,
    browse_label: &str,
    cleanup_label: &str,
    cleanup_checked: bool,
    error: Option<&str>,
    cancel_label: &str,
    submit_label: &str,
    busy: bool,
    viewport: (f32, f32),
    on_key: impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static,
    on_browse: impl Fn(&mut S, &mut Tx) + 'static,
    on_toggle_cleanup: impl Fn(&mut S, &mut Tx) + 'static,
    on_cancel: impl Fn(&mut S, &mut Tx) + 'static,
    on_submit: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(dark());
    let title_style = TextStyle::new(
        t.number("font-size-xl").px(),
        t.number("font-weight-semibold").px(),
    )
    .lh(t.number("font-size-xl").px() * t.number("line-height-tight").px());

    let browse_btn = Button::secondary(browse_label)
        .disabled(busy)
        .key(CLONE_BROWSE_BUTTON)
        .on_press_tx(on_browse)
        .build();

    let cleanup_action = Rc::new(on_toggle_cleanup);
    let cleanup_press = cleanup_action.clone();
    let box_size = t.length(Length::Icon).px();
    let check_box = row()
        .size(box_size, box_size)
        .center()
        .fill(if cleanup_checked {
            t.color("accent-primary")
        } else {
            t.color("surface-field")
        })
        .border(
            1.0,
            if cleanup_checked {
                t.color("accent-primary")
            } else {
                t.color("border-base")
            },
        )
        .border_layout()
        .child(if cleanup_checked {
            text("✓")
                .text_role(TextRole::Small)
                .color(t.color("text-inverted"))
        } else {
            rune::el()
        });
    let mut cleanup_row = row()
        .full_width()
        .center_y()
        .separate(Space::Sm)
        .py(t.space(Space::Xxs).px())
        .role("checkbox")
        .label(cleanup_label)
        .checked(cleanup_checked)
        .disabled(busy)
        .focusable(!busy)
        .key(CLONE_CLEANUP_CHECKBOX)
        .child(check_box)
        .child(
            text(cleanup_label)
                .text_role(TextRole::Small)
                .color(t.color("text-secondary"))
                .wrap()
                .grow(1.0)
                .shrink()
                .min_w(0.0),
        );
    if !busy {
        cleanup_row = cleanup_row
            .on_press_tx(move |s, tx| cleanup_press(s, tx))
            .on_key(layout::enter_action(cleanup_action));
    }

    let cancel_action = Rc::new(on_cancel);
    let cancel_press = cancel_action.clone();
    let cancel_btn = Button::secondary(cancel_label)
        .disabled(busy)
        .key(CLONE_CANCEL_BUTTON)
        .on_press_tx(move |s, tx| cancel_press(s, tx))
        .build();

    let submit_btn = Button::primary(submit_label)
        .disabled(busy)
        .key(CLONE_SUBMIT_BUTTON)
        .on_press_tx(on_submit)
        .build();

    let mut content = col()
        .full_width()
        .separate(Space::Md)
        .child(
            text(title)
                .font(title_style)
                .color(t.color("text-primary"))
                .role("heading"),
        )
        .child(
            col()
                .full_width()
                .separate(Space::Xs)
                .child(
                    text(repo_label)
                        .text_role(TextRole::Small)
                        .color(t.color("text-secondary")),
                )
                .child(repo_field),
        )
        .child(
            col()
                .full_width()
                .separate(Space::Xs)
                .child(
                    text(dest_label)
                        .text_role(TextRole::Small)
                        .color(t.color("text-secondary")),
                )
                .child(super::inline_row(dest_field, browse_btn)),
        )
        .child(cleanup_row);

    if let Some(err) = error {
        content = content.child(
            text(err)
                .text_role(TextRole::Small)
                .color(t.color("status-error"))
                .role("alert")
                .wrap(),
        );
    }

    content = content.child(confirm_footer(cancel_btn, submit_btn));

    let backdrop: Option<Rc<dyn Fn(&mut S, &mut Tx)>> =
        Some(cancel_action as Rc<dyn Fn(&mut S, &mut Tx)>);
    centered_modal(
        CLONE_DIALOG,
        "dialog",
        title,
        512.0,
        viewport,
        content,
        on_key,
        backdrop,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn disconnected_dialog<S: 'static>(
    title: &str,
    description: &str,
    details_title: &str,
    reason: &str,
    folder_label: Option<(&str, &str)>,
    close_label: &str,
    viewport: (f32, f32),
    on_key: impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static,
    on_close: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(dark());
    let title_style = TextStyle::new(
        t.number("font-size-xl").px(),
        t.number("font-weight-semibold").px(),
    )
    .lh(t.number("font-size-xl").px() * t.number("line-height-tight").px());
    let small_size = t.number("font-size-sm").px();
    let mono_style = TextStyle::new(small_size, t.number("font-weight-regular").px())
        .lh(small_size * t.number("line-height-normal").px())
        .mono();

    let mut details = col()
        .full_width()
        .pad(Space::Md)
        .separate(Space::Xs)
        .fill(t.color("surface-secondary"))
        .border(1.0, t.color("border-base"))
        .border_layout()
        .child(
            text(details_title)
                .text_role(TextRole::Label)
                .color(t.color("text-primary")),
        )
        .child(
            text(reason)
                .text_role(TextRole::Small)
                .color(t.color("text-secondary"))
                .wrap(),
        );
    if let Some((prefix, folder)) = folder_label {
        details = details.child(
            col()
                .full_width()
                .separate(Space::Xxs)
                .child(
                    text(prefix)
                        .text_role(TextRole::Small)
                        .color(t.color("text-secondary")),
                )
                .child(
                    text(folder)
                        .font(mono_style)
                        .color(t.color("text-primary"))
                        .literal_direction()
                        .wrap(),
                ),
        );
    }

    let close_btn = Button::primary(close_label)
        .key(DISCONNECTED_CLOSE_BUTTON)
        .autofocus(true)
        .on_press_tx(on_close)
        .build();

    let content = col()
        .full_width()
        .separate(Space::Md)
        .child(
            col()
                .full_width()
                .separate(Space::Xs)
                .child(
                    text(title)
                        .font(title_style)
                        .color(t.color("text-primary"))
                        .role("heading"),
                )
                .child(
                    text(description)
                        .text_role(TextRole::Small)
                        .color(t.color("text-secondary"))
                        .wrap(),
                ),
        )
        .child(details)
        .child(modal_footer([close_btn]));

    centered_modal(
        DISCONNECTED_DIALOG,
        "alertdialog",
        title,
        448.0,
        viewport,
        content,
        on_key,
        None,
    )
}
