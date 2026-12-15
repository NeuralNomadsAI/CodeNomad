use super::*;
use crate::layout;
use rune::{Env, Runtime, col};

#[test]
fn overlay_receives_clicks_over_floating_scroll_controls() {
    #[derive(Default)]
    struct State {
        overlay_open: bool,
        clicked: &'static str,
    }

    let mut rt = Runtime::new(
        State::default(),
        |state, _| {
            let latest = scroll_button("latest", "Latest", false, false, |state: &mut State, _| {
                state.clicked = "latest";
            });
            let transcript = crate::timeline::transcript_lane_with_controls(
                col().w_full().grow(1.0),
                scroll_controls("en", None, Some(latest)),
            );
            let overlay = state.overlay_open.then(|| {
                rune::el()
                    .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                    .on_press(|state: &mut State| state.clicked = "overlay")
            });
            layout::with_overlays(transcript, overlay.into_iter().collect())
        },
        (400.0, 300.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.016);
    let (x, y) = rt.find("latest").expect("floating Latest button");
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.016);
    assert_eq!(rt.state.clicked, "latest");

    rt.update(|state, _| state.overlay_open = true);
    rt.frame(0.016);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.016);
    assert_eq!(rt.state.clicked, "overlay");
}

#[test]
fn error_dialog_renders_alertdialog_and_dismisses_on_ok_enter_and_escape() {
    for mode in ["click", "enter", "escape"] {
        let mut rt = Runtime::new(
            true,
            |open, cx| {
                layout::render(cx, |_| {
                    if *open {
                        error_dialog(
                            "Removal failed",
                            "Failed to remove tools and reasoning",
                            "OK",
                            |open: &mut bool, _| *open = false,
                        )
                    } else {
                        col()
                    }
                })
            },
            (640.0, 480.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let elements = rt.elements();
        assert!(elements.iter().any(|el| el.role == "alertdialog"));
        assert!(elements.iter().any(|el| {
            el.role == "alert" && el.text.as_deref() == Some("Failed to remove tools and reasoning")
        }));
        match mode {
            "click" => {
                let (x, y) = rt.find("message-action-error-ok").expect("OK button");
                rt.pointer_down(x, y);
                rt.pointer_up(x, y);
            }
            "enter" => {
                rt.key(rune::Key::Enter.into());
            }
            "escape" => {
                rt.key(rune::Key::Escape.into());
            }
            _ => unreachable!(),
        }
        rt.frame(0.016);
        assert!(!rt.state, "error_dialog must dismiss on {mode}");
    }
}

#[test]
fn running_tool_groups_use_distinct_spinner_keys() {
    let mut rt = Runtime::new(
        (),
        |_, cx| {
            layout::render(cx, |_| {
                col()
                    .w(400.0)
                    .child(group_header_with_actions(
                        "toggle-group-1".into(),
                        None,
                        "Exploring",
                        None,
                        Vec::new(),
                        Vec::new(),
                        false,
                        true,
                        false,
                        false,
                        |_: &mut ()| {},
                    ))
                    .child(group_header_with_actions(
                        "toggle-group-2".into(),
                        None,
                        "Running commands",
                        None,
                        Vec::new(),
                        Vec::new(),
                        false,
                        true,
                        false,
                        false,
                        |_: &mut ()| {},
                    ))
            })
        },
        (400.0, 160.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.016);
    assert!(rt.find("toggle-group-1-spinner").is_some());
    assert!(rt.find("toggle-group-2-spinner").is_some());
    assert!(rt.find("tool-group-spinner").is_none());
}
