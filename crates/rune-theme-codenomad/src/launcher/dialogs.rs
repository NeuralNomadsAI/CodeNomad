//! Modal dialogs owned by the launcher: Clone repository (A6) and Instance disconnected.
use crate::{
    Space, TextRole,
    button::{Button, confirm_footer, modal_footer},
    kit,
    layout::{Layout, dark},
    selection_controls::Checkbox,
    tokens,
};
use rune::{El, KeyEvent, ScrollSpec, TextStyle, Tx, col, text};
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
    let vh = if viewport.1 > 0.0 { viewport.1 } else { 800.0 };
    let width = crate::window_frame::clamped_modal_width(viewport.0, max_width, 1280.0);
    let max_h = (vh - inset * 2.0).max(160.0);
    let scroll_body = col()
        .full_width()
        .min_h(0.0)
        .shrink()
        .max_h((max_h - 2.0).max(120.0))
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .pad(Space::Lg)
        .separate(Space::Md)
        .child(body);

    let card = crate::window_frame::WindowFrame::new(title)
        .key(key)
        .role(role)
        .width_px(width)
        .min_height_px(0.0)
        .max_height_px(max_h)
        .pad_style(crate::card::CardPadding::None)
        .no_gap()
        .child(scroll_body)
        .build_surface()
        .focus_group()
        .focusable(true)
        .tab_index(-1)
        .on_key(on_key);
    let card = k.elevate(card, &k.elevation.floating);
    let card = if let Some(dismiss) = on_backdrop {
        card.modal_tx(true, move |s, tx| dismiss(s, tx))
    } else {
        card.modal_tx(true, |_: &mut S, _| {})
            .modal_click_outside(false)
    };
    crate::window_frame::centered_backdrop(format!("{key}-backdrop"), card)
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

    let cleanup_row = Checkbox::new(cleanup_label, cleanup_checked)
        .wrapping_label()
        .disabled(busy)
        .on_toggle_tx(on_toggle_cleanup)
        .build()
        .key(CLONE_CLEANUP_CHECKBOX);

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
        content = content.child(crate::feedback::inline_error(err));
    }

    content = content.child(confirm_footer(cancel_btn, submit_btn));

    let backdrop: Option<Rc<dyn Fn(&mut S, &mut Tx)>> =
        (!busy).then_some(cancel_action as Rc<dyn Fn(&mut S, &mut Tx)>);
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

    let mut details = crate::card::Card::inset()
        .pad_style(crate::card::CardPadding::Regular)
        .separate(Space::Xs)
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
    let details = details.build();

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout;
    use rune::{Env, Runtime, el};

    #[test]
    fn clone_dialog_blocks_backdrop_dismiss_while_busy_and_scrolls_on_short_viewport() {
        #[derive(Default)]
        struct CloneState {
            busy: bool,
            cancelled: usize,
        }
        let mut rt = Runtime::new(
            CloneState {
                busy: true,
                cancelled: 0,
            },
            |s, cx| {
                layout::render(cx, |_| {
                    clone_dialog::<CloneState>(
                        "Clone repository",
                        "Repository URL",
                        el().h(32.0).w_full(),
                        "Destination",
                        el().h(32.0).w_full(),
                        "Browse",
                        "Clean up on failure",
                        false,
                        None,
                        "Cancel",
                        "Clone",
                        s.busy,
                        (640.0, 220.0),
                        |_, _, _| false,
                        |_, _| {},
                        |_, _| {},
                        |s, _| s.cancelled += 1,
                        |_, _| {},
                    )
                })
            },
            (640.0, 220.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        assert!(
            rt.elements().iter().any(|n| n.scroll_axes[1]),
            "clone dialog body must be vertically scrollable on short viewports"
        );
        rt.pointer_down(8.0, 8.0);
        rt.pointer_up(8.0, 8.0);
        rt.frame(0.02);
        assert_eq!(
            rt.state.cancelled, 0,
            "backdrop click must not close clone dialog while busy"
        );
        rt.update(|s, _| s.busy = false);
        rt.frame(0.02);
        rt.pointer_down(8.0, 8.0);
        rt.pointer_up(8.0, 8.0);
        rt.frame(0.02);
        assert_eq!(
            rt.state.cancelled, 1,
            "backdrop click must close clone dialog when idle"
        );
    }

    #[test]
    fn disconnected_dialog_details_card_uses_inset_surface() {
        let mut rt = Runtime::new(
            (),
            |_, cx| {
                layout::render_with_dark(cx, true, |_| {
                    disconnected_dialog::<()>(
                        "Disconnected",
                        "The instance stopped.",
                        "Details",
                        "Process exited",
                        Some(("Folder", "/repo")),
                        "Close",
                        (640.0, 480.0),
                        |_, _, _| false,
                        |_, _| {},
                    )
                })
            },
            (640.0, 480.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let t = tokens(true);
        assert!(
            rt.elements()
                .iter()
                .any(|n| n.fill == t.color("surface-inset")),
            "disconnected_dialog details card must use surface-inset"
        );
    }
}
