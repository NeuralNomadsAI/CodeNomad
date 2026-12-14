use super::*;
use crate::layout;
use rune::{Env, Runtime, col, text};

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
fn reasoning_header_actions_reveal_on_hover() {
    let mut rt = Runtime::new(
        false,
        |reveal, _| {
            reasoning_card(
                reasoning_header(
                    "toggle-r1".into(),
                    "Thinking",
                    part_header_title(text("Thoughts")),
                    Some("Build • Fable 5.2 • high"),
                    vec![
                        copy_action("Copy", |_: &mut bool, _| {}).key("copy-r1"),
                        delete_button("Delete", false, false, |_: &mut bool| {}).key("delete-r1"),
                    ],
                    *reveal,
                    false,
                    false,
                    |_: &mut bool| {},
                ),
                None,
            )
        },
        (720.0, 120.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    rt.pointer_move(710.0, 110.0);
    rt.frame(0.016);
    let actions_opacity = |rt: &Runtime<bool>| {
        let elements = rt.elements();
        let copy = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("copy-r1"))
            .expect("copy action mounted");
        let parent_path = copy.path.rsplit_once('/').map(|(p, _)| p).unwrap_or("");
        elements
            .iter()
            .find(|el| el.path == parent_path)
            .expect("actions wrapper")
            .opacity
    };
    assert_eq!(
        actions_opacity(&rt),
        0.0,
        "reasoning actions hidden at rest"
    );

    let toggle = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("toggle-r1"))
        .expect("reasoning toggle");
    rt.pointer_move(toggle.rect[0] + 16.0, toggle.rect[1] + toggle.rect[3] / 2.0);
    rt.frame(0.016);
    assert_eq!(
        actions_opacity(&rt),
        1.0,
        "hovering reasoning header must reveal actions"
    );
    rt.update(|reveal, _| *reveal = true);
    rt.pointer_move(710.0, 110.0);
    rt.frame(0.016);
    assert_eq!(
        actions_opacity(&rt),
        1.0,
        "reveal_actions=true keeps actions visible without hover"
    );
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
