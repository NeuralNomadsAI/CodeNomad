use super::*;
use crate::{
    Space,
    button::{Button, confirm_footer},
    layout::{self, Layout},
    test_ui::find_node as find_a11y,
    window_control::CloseKind,
};
use rune::{Env, Key, KeyEvent, Mods, Runtime, ScrollSpec, col, el, text};

fn has_role_and_name(node: &rune::rune_json::Value, role: &str, name: &str) -> bool {
    if node["role"].as_str() == Some(role) && node["name"].as_str() == Some(name) {
        return true;
    }
    node["children"]
        .as_array()
        .is_some_and(|children| children.iter().any(|c| has_role_and_name(c, role, name)))
}

fn has_state(node: &rune::rune_json::Value, state: &str) -> bool {
    node["states"]
        .as_array()
        .is_some_and(|states| states.iter().any(|s| s.as_str() == Some(state)))
}

fn settle<S: 'static>(rt: &mut Runtime<S>) {
    rt.frame(0.016);
    rt.frame(0.016);
}

fn click_at<S: 'static>(rt: &mut Runtime<S>, x: f32, y: f32) {
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(rt);
}

fn click_key<S: 'static>(rt: &mut Runtime<S>, key: &str) {
    let (x, y) = rt
        .find(key)
        .unwrap_or_else(|| panic!("missing element {key:?}"));
    click_at(rt, x, y);
}

fn press_key<S: 'static>(rt: &mut Runtime<S>, key: Key) {
    rt.key(KeyEvent {
        key,
        mods: Mods::default(),
    });
    settle(rt);
}

#[test]
fn inline_confirm_guards_busy_escape_outside_click_double_click_and_restores_focus() {
    #[derive(Default)]
    struct State {
        open: bool,
        busy: bool,
        confirms: usize,
        cancels: usize,
    }

    let mut rt = Runtime::new(
        State::default(),
        |s, cx| {
            layout::render(cx, |_| {
                let mut root = col().full_width().full_height().separate(Space::Sm).child(
                    Button::<State>::secondary("Delete item")
                        .key("delete-trigger")
                        .on_press(|s| s.open = true)
                        .build(),
                );
                if s.open {
                    root = root.child(
                        InlineConfirm::<State>::new("inline-delete-confirm", "Delete item?")
                            .message("This action cannot be undone.")
                            .busy(s.busy)
                            .focus_return("delete-trigger")
                            .cancel("Cancel", |s| {
                                s.cancels += 1;
                                s.open = false;
                            })
                            .cancel_key("inline-delete-cancel")
                            .confirm_danger("Delete", |s| {
                                s.confirms += 1;
                                s.busy = true;
                            })
                            .confirm_key("inline-delete-accept")
                            .build(),
                    );
                }
                root
            })
        },
        (640.0, 480.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    // Open inline confirmation from the trigger button.
    click_key(&mut rt, "delete-trigger");
    assert!(rt.state.open);

    let tree = rt.accessibility_json();
    let dlg = find_a11y(&tree, "inline-delete-confirm").expect("inline alertdialog");
    assert_eq!(dlg["role"], "alert-dialog");
    assert_eq!(dlg["name"], "Delete item?");
    assert_eq!(dlg["description"], "This action cannot be undone.");
    assert!(has_state(dlg, "modal"));
    assert_eq!(
        rt.presented_focus_key(),
        Some("inline-delete-cancel"),
        "Cancel must receive initial focus so reflex Enter does not destroy data"
    );

    // Pressing Escape while idle cancels and restores focus to the trigger.
    press_key(&mut rt, Key::Escape);
    assert!(!rt.state.open);
    assert_eq!(rt.state.cancels, 1);
    assert_eq!(rt.state.confirms, 0);
    assert_eq!(rt.presented_focus_key(), Some("delete-trigger"));

    // Reopen and confirm once -> transitions into busy state; double-click, Cancel, Escape,
    // and outside clicks must all be blocked while busy.
    click_key(&mut rt, "delete-trigger");
    assert!(rt.state.open);
    click_key(&mut rt, "inline-delete-accept");
    assert_eq!(rt.state.confirms, 1);
    assert!(rt.state.busy);
    assert!(rt.state.open);

    click_key(&mut rt, "inline-delete-accept");
    click_key(&mut rt, "inline-delete-cancel");
    press_key(&mut rt, Key::Escape);
    click_at(&mut rt, 630.0, 470.0);

    assert_eq!(
        rt.state.confirms, 1,
        "double-click while busy must not re-fire destructive confirmation"
    );
    assert_eq!(
        rt.state.cancels, 1,
        "Cancel, Escape, and outside clicks must be blocked while busy"
    );
    assert!(rt.state.open);
    let busy_tree = rt.accessibility_json();
    let busy_dlg = find_a11y(&busy_tree, "inline-delete-confirm").expect("busy alertdialog");
    assert!(has_state(busy_dlg, "modal"));
}

#[test]
fn inline_confirm_shows_error_without_losing_controls() {
    struct State {
        open: bool,
        error: Option<String>,
        retries: usize,
    }

    let mut rt = Runtime::new(
        State {
            open: true,
            error: Some("Permission denied".into()),
            retries: 0,
        },
        |s, cx| {
            layout::render(cx, |_| {
                let mut root = col().full_width().full_height();
                if s.open {
                    root = root.child(
                        InlineConfirm::<State>::new("error-confirm", "Remove item?")
                            .message("Item will be removed.")
                            .maybe_error(s.error.clone())
                            .cancel("Cancel", |s| s.open = false)
                            .cancel_key("error-confirm-cancel")
                            .confirm_danger("Retry", |s| {
                                s.retries += 1;
                                s.error = None;
                            })
                            .confirm_key("error-confirm-retry")
                            .build(),
                    );
                }
                root
            })
        },
        (640.0, 480.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    settle(&mut rt);

    let tree = rt.accessibility_json();
    let dlg = find_a11y(&tree, "error-confirm").expect("alertdialog");
    assert_eq!(dlg["role"], "alert-dialog");
    assert!(
        has_role_and_name(dlg, "alert", "Permission denied"),
        "inline error alert must appear inside the dialog: {dlg}"
    );
    assert!(find_a11y(dlg, "error-confirm-cancel").is_some());
    assert!(find_a11y(dlg, "error-confirm-retry").is_some());

    // Confirm remains interactive while error is shown; Cancel still dismisses afterward.
    click_key(&mut rt, "error-confirm-retry");
    assert_eq!(rt.state.retries, 1);
    assert!(rt.state.open);
    click_key(&mut rt, "error-confirm-cancel");
    assert!(!rt.state.open);
}

#[test]
fn centered_alert_dialog_blocks_outside_click_guards_busy_and_restores_focus() {
    #[derive(Default)]
    struct State {
        open: bool,
        busy: bool,
        confirms: usize,
        cancels: usize,
    }

    let mut rt = Runtime::new(
        State::default(),
        |s, cx| {
            layout::render(cx, |_| {
                let trigger = Button::<State>::secondary("Discard")
                    .key("discard-trigger")
                    .on_press(|s| s.open = true)
                    .build();
                let mut layers = Vec::new();
                if s.open {
                    let cancel_btn = Button::<State>::secondary("Cancel")
                        .key("centered-cancel")
                        .disabled(s.busy)
                        .autofocus(true)
                        .on_press(|s| {
                            s.cancels += 1;
                            s.open = false;
                        })
                        .build();
                    let confirm_btn = Button::<State>::danger("Discard")
                        .key("centered-confirm")
                        .disabled(s.busy)
                        .on_press(|s| {
                            s.confirms += 1;
                            s.busy = true;
                        })
                        .build();
                    let header = UtilityHeader::new("Discard changes")
                        .surface(HeaderSurface::Overlay)
                        .pad_uniform(Space::Sm)
                        .build();
                    let body = col()
                        .full_width()
                        .pad(Space::Md)
                        .separate(Space::Md)
                        .child(text("Uncommitted edits will be lost.").wrap())
                        .child(confirm_footer(cancel_btn, confirm_btn));
                    let card = WindowFrame::new("Discard changes")
                        .alert()
                        .key("discard-test-dialog")
                        .max_width_px(360.0)
                        .header(header)
                        .child(body)
                        .build_surface();
                    layers.push(
                        CenteredDialog::alert("discard-test-dialog", card)
                            .close_disabled(s.busy)
                            .focus_return("discard-trigger")
                            .on_close_tx(|s: &mut State, _| {
                                s.cancels += 1;
                                s.open = false;
                            })
                            .build(),
                    );
                }
                layout::with_overlays(col().full_width().full_height().child(trigger), layers)
            })
        },
        (640.0, 480.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    click_key(&mut rt, "discard-trigger");
    assert!(rt.state.open);
    let tree = rt.accessibility_json();
    let dlg = find_a11y(&tree, "discard-test-dialog").expect("centered alertdialog");
    assert_eq!(dlg["role"], "alert-dialog");
    assert!(has_state(dlg, "modal"));
    assert!(
        find_a11y(&tree, "discard-test-scrim").is_none(),
        "backdrop scrim must stay hidden from assistive technology"
    );

    // Outside click on scrim does not dismiss an alertdialog by default.
    click_at(&mut rt, 10.0, 10.0);
    assert!(rt.state.open);
    assert_eq!(rt.state.cancels, 0);

    // Escape dismisses when not busy and restores focus to the trigger.
    press_key(&mut rt, Key::Escape);
    assert!(!rt.state.open);
    assert_eq!(rt.state.cancels, 1);
    assert_eq!(rt.presented_focus_key(), Some("discard-trigger"));

    // Reopen, confirm -> enters busy state where Escape and second confirm click are blocked.
    click_key(&mut rt, "discard-trigger");
    click_key(&mut rt, "centered-confirm");
    assert_eq!(rt.state.confirms, 1);
    assert!(rt.state.busy);
    click_key(&mut rt, "centered-confirm");
    press_key(&mut rt, Key::Escape);
    assert!(rt.state.open);
    assert_eq!(rt.state.confirms, 1);
    assert_eq!(rt.state.cancels, 1);
}

#[test]
fn persistent_dialog_and_waiting_modal_enforce_distinct_close_contracts() {
    #[derive(Default)]
    struct State {
        persistent_open: bool,
        persistent_busy: bool,
        waiting_open: bool,
        closes: usize,
    }

    let mut rt = Runtime::new(
        State::default(),
        |s, cx| {
            layout::render(cx, |_| {
                let trigger = Button::<State>::secondary("Open tool")
                    .key("open-persistent")
                    .on_press(|s| s.persistent_open = true)
                    .build();
                let mut layers = Vec::new();
                if s.persistent_open {
                    let header = UtilityHeader::new("Tool inspector")
                        .surface(HeaderSurface::Chrome)
                        .close_button_with_disabled(
                            CloseKind::Window,
                            "Close tool",
                            s.persistent_busy,
                            Some("persistent-close"),
                            |s: &mut State, _| {
                                s.closes += 1;
                                s.persistent_open = false;
                            },
                        )
                        .build();
                    let card = WindowFrame::new("Tool inspector")
                        .key("inspector-dialog")
                        .width_px(360.0)
                        .header(header)
                        .child(col().full_width().pad(Space::Md).child(text("Details")))
                        .elevation(WindowElevation::Overlay)
                        .build();
                    layers.push(
                        CenteredDialog::dialog("inspector-dialog", card)
                            .click_outside(false)
                            .close_disabled(s.persistent_busy)
                            .focus_return("open-persistent")
                            .on_close_tx(|s: &mut State, _| {
                                s.closes += 1;
                                s.persistent_open = false;
                            })
                            .build(),
                    );
                }
                if s.waiting_open {
                    layout::mount_dialog(
                        layout::waiting_dialog("saving-drain", "Saving settings")
                            .open(true)
                            .child(col().full_width().pad(Space::Md).child(text("Working..."))),
                        &mut layers,
                    );
                }
                layout::with_overlays(col().full_width().full_height().child(trigger), layers)
            })
        },
        (640.0, 480.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    // Persistent dialog: role="dialog", top-right close control, Escape closes when idle,
    // outside click stays inert (not a transient popup).
    click_key(&mut rt, "open-persistent");
    let tree = rt.accessibility_json();
    let dlg = find_a11y(&tree, "inspector-dialog").expect("persistent dialog");
    assert_eq!(dlg["role"], "dialog");
    assert!(has_state(dlg, "modal"));
    assert!(has_role_and_name(dlg, "button", "Close tool"));

    click_at(&mut rt, 10.0, 10.0);
    assert!(
        rt.state.persistent_open,
        "persistent dialog must not dismiss as a transient popup on outside click"
    );

    press_key(&mut rt, Key::Escape);
    assert!(!rt.state.persistent_open);
    assert_eq!(rt.state.closes, 1);
    assert_eq!(rt.presented_focus_key(), Some("open-persistent"));

    // Busy persistent dialog locks both header close button and Escape.
    rt.update(|s, _| {
        s.persistent_open = true;
        s.persistent_busy = true;
    });
    settle(&mut rt);
    click_key(&mut rt, "persistent-close");
    press_key(&mut rt, Key::Escape);
    assert!(rt.state.persistent_open);
    assert_eq!(rt.state.closes, 1);

    // Waiting modal: role="dialog", modal trap, heading title, no close button, Escape ignored.
    rt.update(|s, _| {
        s.persistent_open = false;
        s.persistent_busy = false;
        s.waiting_open = true;
    });
    settle(&mut rt);
    let wait_tree = rt.accessibility_json();
    let wait_dlg = find_a11y(&wait_tree, "saving-drain-dialog").expect("waiting dialog");
    assert_eq!(wait_dlg["role"], "dialog");
    assert!(has_state(wait_dlg, "modal"));
    assert!(has_role_and_name(wait_dlg, "heading", "Saving settings"));
    assert!(find_a11y(wait_dlg, "close").is_none());
    press_key(&mut rt, Key::Escape);
    click_at(&mut rt, 10.0, 10.0);
    assert!(rt.state.waiting_open);
}

#[test]
fn inline_confirm_opened_below_the_visible_page_scrolls_into_view() {
    const HEIGHT: f32 = 240.0;
    let mut rt = Runtime::new(
        false,
        |open: &bool, cx| {
            layout::render(cx, |_| {
                let mut page = col()
                    .key("page")
                    .full_width()
                    .full_height()
                    .scroll(ScrollSpec::default())
                    .child(el().size(80.0, HEIGHT - 60.0))
                    .child(
                        Button::<bool>::secondary("Delete item")
                            .key("trigger")
                            .on_press(|open| *open = true)
                            .build(),
                    );
                if *open {
                    page = page.child(
                        InlineConfirm::<bool>::new("confirm", "Delete item?")
                            .message("This action cannot be undone.")
                            .cancel("Cancel", |open| *open = false)
                            .confirm_danger("Delete", |_| {})
                            .confirm_key("accept")
                            .build(),
                    );
                }
                page
            })
        },
        (420.0, HEIGHT),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    click_key(&mut rt, "trigger");
    for _ in 0..120 {
        rt.frame(0.016);
    }
    let (_, y) = rt.find("accept").expect("confirm action");
    assert!((0.0..HEIGHT).contains(&y), "confirm action at y={y}");
}
