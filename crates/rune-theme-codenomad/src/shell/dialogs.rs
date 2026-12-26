//! Centered modal dialogs with dark translucent backdrop.
use crate::{
    Space, TextRole,
    button::{Button, confirm_footer, modal_footer},
    layout::{self, Layout},
    tokens,
    window_frame::{
        HeaderSurface, UtilityHeader, WindowElevation, WindowFrame, centered_dialog,
        clamped_modal_width,
    },
};
use rune::{El, KeyEvent, ScrollSpec, Tx, col, text};
use std::rc::Rc;

const RENAME_DIALOG: &str = "session-rename-dialog";
pub const RENAME_CANCEL: &str = "session-rename-cancel";
const RENAME_CONFIRM: &str = "session-rename-confirm";
pub const DELETE_DIALOG: &str = "session-delete-dialog";
pub const DELETE_CANCEL: &str = "session-delete-cancel";
pub const DELETE_CONFIRM: &str = "session-delete-confirm";

#[allow(clippy::too_many_arguments)]
fn rename_dialog_card<S: 'static>(
    title: &str,
    description: &str,
    field_label: &str,
    input: El,
    close_control: El,
    cancel_label: &str,
    confirm_label: &str,
    confirm_disabled: bool,
    submitting: bool,
    error: Option<&str>,
    viewport: (f32, f32),
    on_cancel: Rc<dyn Fn(&mut S, &mut Tx)>,
    on_confirm: impl Fn(&mut S, &mut Tx) + 'static,
) -> (El, f32) {
    let dark = layout::dark();
    let t = tokens(dark);
    let width = clamped_modal_width(viewport.0, 420.0, 1400.0);
    let header = UtilityHeader::new(title)
        .surface(HeaderSurface::Chrome)
        .title_role(TextRole::Label)
        .pad_uniform(Space::Sm)
        .close_control(close_control)
        .build_for(dark);
    let confirm_btn = Button::primary(confirm_label)
        .disabled(confirm_disabled)
        .key(RENAME_CONFIRM)
        .on_press_tx(on_confirm)
        .build();
    let cancel_btn = Button::secondary(cancel_label)
        .disabled(submitting)
        .key(RENAME_CANCEL)
        .on_press_tx(move |s, tx| on_cancel(s, tx))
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
        .child(crate::form_controls::labeled_field(field_label, input))
        .children(error.map(crate::feedback::inline_error))
        .child(confirm_footer(cancel_btn, confirm_btn));
    let dialog = WindowFrame::new(title)
        .key(RENAME_DIALOG)
        .width_px(width)
        .header(header)
        .child(body)
        .elevation(WindowElevation::Overlay)
        .build_for(dark);
    (dialog, width)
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
    error: Option<&str>,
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
        error,
        viewport,
        on_cancel.clone(),
        on_confirm,
    );
    let dismiss =
        (!submitting).then(|| rune::TxHandler::new(move |s: &mut S, tx| on_cancel(s, tx)));
    centered_dialog(RENAME_DIALOG, "dialog", elevated.on_key(on_key), dismiss)
}

/// A modal form: labelled fields that scroll under a fixed title and footer. An outside click stays inert, so
/// that typed text is never lost to it.
#[allow(clippy::too_many_arguments)]
pub fn form_dialog<S: 'static>(
    key: &str,
    title: &str,
    close_control: El,
    fields: impl IntoIterator<Item = El>,
    footer: [El; 2],
    viewport: (f32, f32),
    on_key: impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let width = clamped_modal_width(viewport.0, 520.0, 1400.0);
    let inset = t.space(Space::Md).px();
    let vh = if viewport.1 > 0.0 { viewport.1 } else { 900.0 };
    let header = UtilityHeader::new(title)
        .surface(HeaderSurface::Chrome)
        .title_role(TextRole::Label)
        .pad_uniform(Space::Sm)
        .close_control(close_control)
        .build_for(dark);
    let body = col()
        .full_width()
        .min_h(0.0)
        .shrink()
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .pad(Space::Md)
        .separate(Space::Sm)
        .children(fields);
    let dialog = WindowFrame::new(title)
        .key(key)
        .width_px(width)
        .max_height_px(vh * 0.9)
        .header(header)
        .child(body)
        .footer(modal_footer(footer).px(inset).pb(inset))
        .elevation(WindowElevation::Overlay)
        .build_for(dark);
    centered_dialog(key, "dialog", dialog.on_key_preview(on_key), None)
}

#[allow(clippy::too_many_arguments)]
fn delete_dialog_card<S: 'static>(
    title: &str,
    message: &str,
    detail: Option<&str>,
    error: Option<&str>,
    cancel_label: &str,
    confirm_label: &str,
    viewport: (f32, f32),
    on_cancel: impl Fn(&mut S, &mut Tx) + 'static,
    on_confirm: impl Fn(&mut S, &mut Tx) + 'static,
) -> (El, f32) {
    let dark = layout::dark();
    let t = tokens(dark);
    let width = clamped_modal_width(viewport.0, 440.0, 1400.0);
    let cancel_btn = Button::secondary(cancel_label)
        .key(DELETE_CANCEL)
        .autofocus(true)
        .on_press_tx(on_cancel)
        .build();
    let confirm_btn = Button::danger(confirm_label)
        .key(DELETE_CONFIRM)
        .on_press_tx(on_confirm)
        .build();
    let header = UtilityHeader::new(title)
        .surface(HeaderSurface::Chrome)
        .title_role(TextRole::Label)
        .pad_uniform(Space::Sm)
        .build_for(dark);
    let inset = t.space(Space::Md).px();
    let vh = if viewport.1 > 0.0 { viewport.1 } else { 900.0 };
    let paragraph = |s: &str| {
        text(s)
            .text_role(TextRole::Small)
            .color(t.color("text-secondary"))
            .wrap_anywhere()
    };
    let body = col()
        .full_width()
        .min_h(0.0)
        .shrink()
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .pad(Space::Md)
        .separate(Space::Md)
        .child(paragraph(message))
        .children(detail.filter(|s| !s.is_empty()).map(paragraph))
        .children(error.map(crate::feedback::inline_error));
    // Solid opens the delete confirmation with dismissible: false, so outside clicks stay inert.
    let dialog = WindowFrame::new(title)
        .alert()
        .key(DELETE_DIALOG)
        .width_px(width)
        .max_height_px(vh * 0.8)
        .header(header)
        .child(body)
        .footer(confirm_footer(cancel_btn, confirm_btn).px(inset).pb(inset))
        .elevation(WindowElevation::Overlay)
        .build_for(dark);
    (dialog, width)
}

#[allow(clippy::too_many_arguments)]
pub fn delete_dialog<S: 'static>(
    title: &str,
    message: &str,
    detail: Option<&str>,
    error: Option<&str>,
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
        error,
        cancel_label,
        confirm_label,
        viewport,
        on_cancel,
        on_confirm,
    );
    centered_dialog(DELETE_DIALOG, "alertdialog", elevated.on_key(on_key), None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_ui::find_node as find_a11y;

    #[test]
    fn delete_session_keeps_both_actions_reachable_with_a_long_title() {
        const VP: (f32, f32) = (320.0, 360.0);
        let message = crate::catalogue::format(
            "en",
            "sessionList.delete.confirmMessage",
            &[("label", &"Alpha ".repeat(250))],
        );
        let mut rt = rune::Runtime::new(
            (message, None::<&'static str>),
            |s, cx| {
                layout::render(cx, |_| {
                    col().w_full().h_full().child(delete_dialog(
                        "Delete session",
                        &s.0,
                        None,
                        None,
                        "Cancel",
                        "Delete",
                        VP,
                        |_: &mut (String, Option<&'static str>), _, _| false,
                        |s, _| s.1 = Some(DELETE_CANCEL),
                        |s, _| s.1 = Some(DELETE_CONFIRM),
                    ))
                })
            },
            VP,
            rune::Env::new(false, 1.0),
        );
        rt.frame(0.0);
        for key in [DELETE_CANCEL, DELETE_CONFIRM] {
            let [x, y, w, h] = rt
                .elements()
                .into_iter()
                .find(|e| e.key.as_deref() == Some(key))
                .unwrap()
                .rect;
            assert!(
                x >= 0.0 && y >= 0.0 && x + w <= VP.0 && y + h <= VP.1,
                "{key}"
            );
            let (x, y) = rt.find(key).unwrap();
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(0.016);
            assert_eq!(rt.state.1, Some(key));
        }
    }

    #[test]
    fn modal_dialogs_trap_window_and_modal_scope_isolates_host_only() {
        #[derive(Default)]
        struct ScopeApp {
            outside_clicks: usize,
            host_clicks: usize,
            modal_clicks: usize,
            scoped: bool,
        }
        fn press_key(rt: &mut rune::Runtime<ScopeApp>, key: rune::Key) {
            rt.key(rune::KeyEvent {
                key,
                mods: rune::Mods::default(),
            });
            for _ in 0..4 {
                rt.frame(0.016);
            }
        }
        fn click_key(rt: &mut rune::Runtime<ScopeApp>, key: &str) {
            let (x, y) = rt
                .find(key)
                .unwrap_or_else(|| panic!("missing clickable element {key:?}"));
            rt.pointer_move(x, y);
            rt.frame(0.016);
            rt.pointer_down(x, y);
            rt.frame(0.016);
            rt.pointer_up(x, y);
            for _ in 0..4 {
                rt.frame(0.016);
            }
        }

        let mut rt = rune::Runtime::new(
            ScopeApp::default(),
            |s, cx| {
                layout::render(cx, |_| {
                    let outside = layout::button_tx("Outside", false, |s: &mut ScopeApp, _| {
                        s.outside_clicks += 1;
                    })
                    .key("outside-btn");
                    let host_btn = layout::button_tx("Host", false, |s: &mut ScopeApp, _| {
                        s.host_clicks += 1;
                    })
                    .key("host-btn");
                    let modal_a = layout::button_tx("Modal A", false, |s: &mut ScopeApp, _| {
                        s.modal_clicks += 1;
                    })
                    .key("modal-a")
                    .autofocus();
                    let modal_b = layout::button_tx("Modal B", false, |s: &mut ScopeApp, _| {
                        s.modal_clicks += 1;
                    })
                    .key("modal-b");
                    let mut card = col()
                        .key("scoped-dialog")
                        .role("dialog")
                        .label("Scoped Dialog")
                        .w(220.0)
                        .pad(Space::Sm)
                        .separate(Space::Xs)
                        .fill(tokens(true).color("surface-overlay"))
                        .child(modal_a)
                        .child(modal_b)
                        .modal_tx(false, |_: &mut ScopeApp, _| {});
                    if s.scoped {
                        card = card.modal_scope("dialog-host");
                    }
                    let host = col()
                        .key("dialog-host")
                        .w(360.0)
                        .h(260.0)
                        .child(host_btn)
                        .child(crate::window_frame::centered_backdrop(
                            "scoped-dialog-backdrop",
                            card,
                        ));
                    col()
                        .w_full()
                        .h_full()
                        .separate(Space::Sm)
                        .child(outside)
                        .child(host)
                })
            },
            (600.0, 400.0),
            rune::Env::new(true, 1.0),
        );
        rt.frame(0.0);
        rt.frame(0.016);

        // Whole-window modal (default): outside and host controls are both inert, Tab stays inside modal.
        let tree = rt.accessibility_json();
        assert!(find_a11y(&tree, "outside-btn").is_none());
        assert!(find_a11y(&tree, "host-btn").is_none());
        assert!(find_a11y(&tree, "modal-a").is_some());
        click_key(&mut rt, "outside-btn");
        assert_eq!(rt.state.outside_clicks, 0);
        press_key(&mut rt, rune::Key::Tab);
        assert_eq!(rt.presented_focus_key(), Some("modal-b"));
        press_key(&mut rt, rune::Key::Tab);
        assert_eq!(rt.presented_focus_key(), Some("modal-a"));

        // Host-scoped modal (`El::modal_scope`): only "dialog-host" is inert; "outside-btn" stays live.
        rt.update(|s, _| s.scoped = true);
        rt.frame(0.016);
        rt.frame(0.016);
        let scoped_tree = rt.accessibility_json();
        assert!(
            find_a11y(&scoped_tree, "outside-btn").is_some(),
            "controls outside modal_scope host must remain exposed in AccessKit"
        );
        assert!(
            find_a11y(&scoped_tree, "host-btn").is_none(),
            "controls inside modal_scope host outside the dialog must remain inert"
        );
        click_key(&mut rt, "outside-btn");
        assert_eq!(
            rt.state.outside_clicks, 1,
            "controls outside modal_scope host must stay clickable"
        );
        click_key(&mut rt, "modal-a");
        assert_eq!(rt.state.modal_clicks, 1);
        press_key(&mut rt, rune::Key::Tab);
        assert_eq!(rt.presented_focus_key(), Some("modal-b"));
        press_key(&mut rt, rune::Key::Tab);
        assert_eq!(rt.presented_focus_key(), Some("modal-a"));
    }

    #[test]
    fn rename_dialog_ignores_backdrop_click_while_submitting() {
        #[derive(Default)]
        struct RenameState {
            submitting: bool,
            cancelled: usize,
        }
        let mut rt = rune::Runtime::new(
            RenameState {
                submitting: true,
                cancelled: 0,
            },
            |s, cx| {
                layout::render(cx, |_| {
                    rename_dialog::<RenameState>(
                        "Rename",
                        "Enter a new title",
                        "Title",
                        rune::el().h(32.0).w_full(),
                        rune::el().size(24.0, 24.0),
                        "Cancel",
                        "Save",
                        s.submitting,
                        s.submitting,
                        None,
                        (800.0, 600.0),
                        |_, _, _| false,
                        |s, _| s.cancelled += 1,
                        |_, _| {},
                    )
                })
            },
            (800.0, 600.0),
            rune::Env::new(true, 1.0),
        );
        rt.frame(0.0);
        rt.pointer_down(8.0, 8.0);
        rt.pointer_up(8.0, 8.0);
        rt.frame(0.02);
        assert_eq!(
            rt.state.cancelled, 0,
            "backdrop click must not cancel rename while submitting"
        );
        rt.update(|s, _| s.submitting = false);
        rt.frame(0.02);
        rt.pointer_down(8.0, 8.0);
        rt.pointer_up(8.0, 8.0);
        rt.frame(0.02);
        assert_eq!(
            rt.state.cancelled, 1,
            "backdrop click must cancel rename once no longer submitting"
        );
    }
}
