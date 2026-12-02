//! Centered modal dialogs with dark translucent backdrop (`BA74`).
use crate::{
    Space, TextRole, kit,
    layout::{self, Layout, enter_action},
    tokens,
};
use rune::{El, KeyEvent, Tx, col, row, text};
use std::rc::Rc;

pub const RENAME_DIALOG: &str = "session-rename-dialog";
pub const RENAME_CANCEL: &str = "session-rename-cancel";
pub const RENAME_CONFIRM: &str = "session-rename-confirm";
pub const DELETE_DIALOG: &str = "session-delete-dialog";
pub const DELETE_CANCEL: &str = "session-delete-cancel";
pub const DELETE_CONFIRM: &str = "session-delete-confirm";

/// Full-viewport dark scrim backdrop centering a modal dialog card horizontally and vertically.
pub(crate) fn centered_modal_backdrop(dialog_key: &str, card: El) -> El {
    let t = tokens(layout::dark());
    col()
        .key(format!("{dialog_key}-backdrop"))
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .center()
        .pad(Space::Md)
        .fill(t.color("overlay-scrim"))
        .child(card)
        .raise()
}

#[allow(clippy::too_many_arguments)]
pub(in crate::shell) fn rename_dialog_card<S: 'static>(
    title: &str,
    description: &str,
    field_label: &str,
    input: El,
    close_control: El,
    cancel_label: &str,
    confirm_label: &str,
    confirm_disabled: bool,
    submitting: bool,
    viewport: (f32, f32),
    on_cancel: Rc<dyn Fn(&mut S, &mut Tx)>,
    on_confirm: impl Fn(&mut S, &mut Tx) + 'static,
) -> (El, f32) {
    let dark = layout::dark();
    let t = tokens(dark);
    let k = kit(dark);
    let inset = t.space(Space::Md).px();
    let vw = if viewport.0 > 0.0 { viewport.0 } else { 1400.0 };
    let width = (vw - inset * 2.0).clamp(0.0, 420.0);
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
    let on_confirm = Rc::new(on_confirm);
    let confirm_press = on_confirm.clone();
    let confirm_btn = rune_kit::Button::new(confirm_label)
        .variant(rune_kit::ButtonVariant::Submit)
        .disabled(confirm_disabled)
        .on_press_tx(move |s, tx| confirm_press(s, tx))
        .build(&k)
        .on_key(enter_action(on_confirm))
        .key(RENAME_CONFIRM);
    let cancel_btn = layout::button_tx(cancel_label, submitting, move |s, tx| on_cancel(s, tx))
        .key(RENAME_CANCEL);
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
            text(field_label)
                .text_role(TextRole::Small)
                .color(t.color("text-secondary")),
        )
        .child(input)
        .child(
            row()
                .full_width()
                .justify_end()
                .separate(Space::Sm)
                .child(cancel_btn)
                .child(confirm_btn),
        );
    let surface = col()
        .key(RENAME_DIALOG)
        .role("dialog")
        .label(title)
        .w(width)
        .fill(t.color("surface-overlay"))
        .border(1.0, t.color("border-base"))
        .border_layout()
        .child(header)
        .child(body);
    (k.elevate(surface, &k.elevation.overlay), width)
}

#[allow(clippy::too_many_arguments)]
pub fn rename_dialog<S: 'static>(
    title: &str,
    description: &str,
    field_label: &str,
    input: El,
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
    let on_cancel: Rc<dyn Fn(&mut S, &mut Tx)> = Rc::new(on_cancel);
    let (elevated, _) = rename_dialog_card(
        title,
        description,
        field_label,
        input,
        close_control,
        cancel_label,
        confirm_label,
        confirm_disabled,
        submitting,
        viewport,
        on_cancel.clone(),
        on_confirm,
    );
    let card = elevated
        .on_key(on_key)
        .modal_tx(true, move |s, tx| on_cancel(s, tx));
    centered_modal_backdrop(RENAME_DIALOG, card)
}

#[allow(clippy::too_many_arguments)]
pub(in crate::shell) fn delete_dialog_card<S: 'static>(
    title: &str,
    message: &str,
    detail: Option<&str>,
    cancel_label: &str,
    confirm_label: &str,
    viewport: (f32, f32),
    on_cancel: impl Fn(&mut S, &mut Tx) + 'static,
    on_confirm: impl Fn(&mut S, &mut Tx) + 'static,
) -> (El, f32) {
    let dark = layout::dark();
    let t = tokens(dark);
    let k = kit(dark);
    let inset = t.space(Space::Md).px();
    let vw = if viewport.0 > 0.0 { viewport.0 } else { 1400.0 };
    let width = (vw - inset * 2.0).clamp(0.0, 440.0);
    let on_cancel = Rc::new(on_cancel);
    let cancel_press = on_cancel.clone();
    let on_confirm = Rc::new(on_confirm);
    let confirm_press = on_confirm.clone();
    let cancel_btn = layout::button_tx(cancel_label, false, move |s, tx| cancel_press(s, tx))
        .key(DELETE_CANCEL)
        .autofocus();
    let confirm_btn = rune_kit::Button::new(confirm_label)
        .variant(rune_kit::ButtonVariant::Danger)
        .on_press_tx(move |s, tx| confirm_press(s, tx))
        .build(&k)
        .key(DELETE_CONFIRM)
        .on_key(enter_action(on_confirm));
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
        );
    let mut body = col().full_width().pad(Space::Md).separate(Space::Md).child(
        text(message)
            .text_role(TextRole::Small)
            .color(t.color("text-secondary"))
            .wrap(),
    );
    if let Some(detail) = detail.filter(|d| !d.is_empty()) {
        body = body.child(
            text(detail)
                .text_role(TextRole::Small)
                .color(t.color("text-secondary"))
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
    // Solid opens the delete confirmation with dismissible: false, so outside clicks stay inert.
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
    (k.elevate(surface, &k.elevation.overlay), width)
}

#[allow(clippy::too_many_arguments)]
pub fn delete_dialog<S: 'static>(
    title: &str,
    message: &str,
    detail: Option<&str>,
    cancel_label: &str,
    confirm_label: &str,
    viewport: (f32, f32),
    on_key: impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static,
    on_cancel: impl Fn(&mut S, &mut Tx) + 'static,
    on_confirm: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let (elevated, _) = delete_dialog_card(
        title,
        message,
        detail,
        cancel_label,
        confirm_label,
        viewport,
        on_cancel,
        on_confirm,
    );
    let card = elevated
        .on_key(on_key)
        .modal_tx(true, |_: &mut S, _: &mut Tx| {});
    centered_modal_backdrop(DELETE_DIALOG, card)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::{
        blank_cleanup, command_palette, notices::worktrees, tab_rename, temporary_close,
    };

    fn assert_centered_with_scrim(dialog_key: &str, build: fn() -> El) {
        let viewport = (1200.0, 800.0);
        let mut rt = rune::Runtime::new(
            build,
            |make, cx| layout::render(cx, |_| col().w_full().h_full().child(make())),
            viewport,
            rune::Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let t = tokens(true);
        let elements = rt.elements();
        let backdrop_key = format!("{dialog_key}-backdrop");
        let backdrop = elements
            .iter()
            .find(|el| el.key.as_deref() == Some(backdrop_key.as_str()))
            .unwrap_or_else(|| panic!("BA74: missing dark backdrop {backdrop_key}"));
        assert_eq!(
            backdrop.fill,
            t.color("overlay-scrim"),
            "BA74: {dialog_key} backdrop must fill with overlay-scrim"
        );
        assert!(
            (backdrop.rect[2] - viewport.0).abs() <= 1.0
                && (backdrop.rect[3] - viewport.1).abs() <= 1.0,
            "BA74: {dialog_key} backdrop must cover full viewport, got {:?}",
            backdrop.rect
        );
        let card = elements
            .iter()
            .find(|el| el.key.as_deref() == Some(dialog_key))
            .unwrap_or_else(|| panic!("BA74: missing dialog card {dialog_key}"));
        let cx = card.rect[0] + card.rect[2] * 0.5;
        let cy = card.rect[1] + card.rect[3] * 0.5;
        assert!(
            (cx - viewport.0 * 0.5).abs() <= 2.0,
            "BA74: {dialog_key} must be centered horizontally (cx={cx}, expected {})",
            viewport.0 * 0.5
        );
        assert!(
            (cy - viewport.1 * 0.5).abs() <= 2.0,
            "BA74: {dialog_key} must be centered vertically (cy={cy}, expected {}, rect={:?})",
            viewport.1 * 0.5,
            card.rect
        );
    }

    #[test]
    fn ba74_all_modal_dialogs_center_with_dark_overlay_scrim() {
        const VP: (f32, f32) = (1200.0, 800.0);
        assert_centered_with_scrim(RENAME_DIALOG, || {
            rename_dialog::<fn() -> El>(
                "Rename Session",
                "Enter a new title",
                "Session title",
                rune::el().h(32.0),
                rune::el().size(24.0, 24.0),
                "Cancel",
                "Rename",
                false,
                false,
                VP,
                |_, _, _| false,
                |_, _| {},
                |_, _| {},
            )
        });
        assert_centered_with_scrim(DELETE_DIALOG, || {
            delete_dialog::<fn() -> El>(
                "Delete Session",
                "Delete this session?",
                Some("Favorite warning"),
                "Cancel",
                "Delete",
                VP,
                |_, _, _| false,
                |_, _| {},
                |_, _| {},
            )
        });
        assert_centered_with_scrim(tab_rename::DIALOG, || {
            tab_rename::dialog::<fn() -> El>(
                "Rename Tab",
                "Tab title",
                rune::el().h(32.0),
                rune::el().size(24.0, 24.0),
                "Cancel",
                "Save",
                VP,
                |_, _, _| false,
                |_, _| {},
                |_, _| {},
            )
        });
        assert_centered_with_scrim(temporary_close::DIALOG, || {
            temporary_close::dialog::<fn() -> El>(
                "Close Temporary Workspace",
                "Keep or discard files?",
                rune::el().size(24.0, 24.0),
                "Cancel",
                "Keep",
                "Discard",
                false,
                VP,
                |_, _, _| false,
                |_, _| {},
                |_, _| {},
                |_, _| {},
            )
        });
        assert_centered_with_scrim(blank_cleanup::DIALOG, || {
            blank_cleanup::dialog::<fn() -> El>(
                "Clean Up Blank Sessions",
                "Delete unused sessions?",
                "2 blank sessions",
                "Cancel",
                "Delete",
                VP,
                |_, _, _| false,
                |_, _| {},
                |_, _| {},
            )
        });
        assert_centered_with_scrim(worktrees::CREATE_DIALOG, || {
            worktrees::create_dialog::<fn() -> El>(
                "New Worktree",
                "Create a new worktree",
                "From rust",
                "Name",
                rune::el().h(32.0),
                None,
                rune::el().size(24.0, 24.0),
                "Cancel",
                "Create",
                false,
                false,
                VP,
                |_, _, _| false,
                |_, _| {},
                |_, _| {},
            )
        });
        assert_centered_with_scrim(worktrees::DELETE_DIALOG, || {
            worktrees::delete_dialog::<fn() -> El>(
                "Delete Worktree",
                "Delete selected worktree?",
                "feat/demo",
                &[],
                false,
                false,
                "Force",
                None,
                rune::el().size(24.0, 24.0),
                "Cancel",
                "Delete",
                false,
                false,
                VP,
                |_, _, _| {},
                |_| {},
                |_, _| {},
                |_, _| {},
                |_, _, _| false,
                |_, _| {},
                |_, _| {},
            )
        });
        assert_centered_with_scrim(command_palette::PRUNE_DIALOG, || {
            command_palette::prune_confirm_dialog::<fn() -> El>(
                "Delete Technical Parts",
                "Remove 2 tools and 1 reasoning?",
                "Cancel",
                "Delete",
                false,
                VP,
                |_, _, _| false,
                |_, _| {},
                |_, _| {},
            )
        });

        // Clicking on the backdrop scrim outside the centered card dismisses the modal.
        let mut rt = rune::Runtime::new(
            false,
            |dismissed, cx| {
                layout::render(cx, |_| {
                    let mut root = col().w_full().h_full();
                    if !*dismissed {
                        root = root.child(rename_dialog::<bool>(
                            "Rename Session",
                            "Enter a new title",
                            "Session title",
                            rune::el().h(32.0),
                            rune::el().size(24.0, 24.0),
                            "Cancel",
                            "Rename",
                            false,
                            false,
                            VP,
                            |_, _, _| false,
                            |dismissed, _| *dismissed = true,
                            |_, _| {},
                        ));
                    }
                    root
                })
            },
            VP,
            rune::Env::new(true, 1.0),
        );
        rt.frame(0.0);
        assert!(rt.find(RENAME_DIALOG).is_some());
        rt.pointer_down(12.0, 12.0);
        rt.pointer_up(12.0, 12.0);
        rt.frame(0.0);
        assert!(
            rt.state,
            "BA74: clicking the dark overlay scrim outside the card must dismiss the dialog"
        );
    }
}
