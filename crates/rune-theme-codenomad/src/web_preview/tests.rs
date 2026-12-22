use super::viewport::VIEWPORT_TRIGGER;
use super::*;
use rune::{Env, Key, KeyEvent, Runtime};

#[test]
fn viewport_strip_supports_keyboard_selection_and_rtl() {
    const OPTIONS: [(&str, ViewportIcon); 2] = [
        ("Viewport responsive", ViewportIcon::Responsive),
        ("Viewport bureau (1440 x 900)", ViewportIcon::Desktop),
    ];
    let mut rt = Runtime::new(
        (false, 0usize, false),
        |&(open, selected, rtl), cx| {
            layout::render(cx, |_| {
                let (label, device) = OPTIONS[selected];
                let trigger = viewport_trigger(
                    "Taille du viewport",
                    "Dimensions only",
                    (selected, label, device),
                    open,
                    |s: &mut (bool, usize, bool), _| s.0 = !s.0,
                );
                let strip = open.then(|| {
                    viewport_strip(
                        "Taille du viewport",
                        &OPTIONS,
                        label,
                        |s: &mut (bool, usize, bool), _| s.0 = false,
                        |s, chosen, _| {
                            if let Some(idx) = OPTIONS.iter().position(|(l, _)| *l == chosen) {
                                s.1 = idx;
                            }
                            s.0 = false;
                        },
                    )
                });
                let shell = viewport_shell(
                    row().h(40.0).child(trigger),
                    strip,
                    None,
                    el(),
                    |_: &mut (bool, usize, bool), _, tx| tx.live_only(),
                );
                if rtl {
                    shell.dir(rune::Direction::Rtl)
                } else {
                    shell
                }
            })
        },
        (520.0, 420.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains(r#""name":"Taille du viewport""#), "{tree}");
    assert!(tree.contains(r#""value":"Viewport responsive""#), "{tree}");
    assert!(tree.contains(r#""role":"combo-box""#), "{tree}");
    rt.update(|_, tx| tx.focus(VIEWPORT_TRIGGER, true));
    rt.frame(0.01);
    rt.key(KeyEvent {
        key: Key::Down,
        mods: rune::Mods {
            alt: true,
            ..Default::default()
        },
    });
    rt.frame(0.02);
    assert!(rt.state.0);
    assert!(rt.find("web-preview-viewport-picker-content").is_some());
    assert!(rt.find("web-preview-viewport").is_some());
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains(r#""role":"list-box""#), "{tree}");
    assert!(tree.contains(OPTIONS[0].0), "{tree}");
    assert!(tree.contains(OPTIONS[1].0), "{tree}");

    let key = |rt: &mut Runtime<_>, key| {
        rt.key(KeyEvent {
            key,
            mods: Default::default(),
        });
        rt.frame(0.01);
    };
    // Horizontal arrow navigation in LTR moves from option 0 to option 1 and back.
    key(&mut rt, Key::Right);
    assert_eq!(
        rt.presented_focus_key(),
        Some("web-preview-viewport-option-1")
    );
    key(&mut rt, Key::Left);
    assert_eq!(
        rt.presented_focus_key(),
        Some("web-preview-viewport-option-0")
    );
    key(&mut rt, Key::End);
    let focused: Vec<_> = rt
        .elements()
        .into_iter()
        .filter(|el| el.focused)
        .map(|el| (el.role, el.label, el.key))
        .collect();
    assert!(
        rt.elements().iter().any(|el| {
            el.focused && el.role == "option" && el.label.as_deref() == Some(OPTIONS[1].0)
        }),
        "focused={focused:?} presented_focus={:?}",
        rt.presented_focus_key()
    );
    key(&mut rt, Key::Enter);
    assert_eq!(rt.state, (false, 1, false));
    assert_eq!(rt.presented_focus_key(), Some(VIEWPORT_TRIGGER));

    // RTL open + mirrored Right/Left arrow navigation + Escape preserves selection and returns focus.
    rt.update(|s, _| s.2 = true);
    rt.frame(0.01);
    key(&mut rt, Key::Down);
    assert!(rt.state.0);
    assert_eq!(
        rt.presented_focus_key(),
        Some("web-preview-viewport-option-1")
    );
    key(&mut rt, Key::Right);
    assert_eq!(
        rt.presented_focus_key(),
        Some("web-preview-viewport-option-0")
    );
    key(&mut rt, Key::Left);
    assert_eq!(
        rt.presented_focus_key(),
        Some("web-preview-viewport-option-1")
    );
    key(&mut rt, Key::Escape);
    assert_eq!(rt.state, (false, 1, true));
    assert_eq!(rt.presented_focus_key(), Some(VIEWPORT_TRIGGER));
}

struct PreviewState {
    edit: TextEdit,
    compact: bool,
    detached: bool,
    detached_clicks: usize,
    closed_clicks: usize,
}

impl PreviewState {
    fn new(url: &str, compact: bool) -> Self {
        Self {
            edit: TextEdit::new(url),
            compact,
            detached: false,
            detached_clicks: 0,
            closed_clicks: 0,
        }
    }
}

fn preview_toolbar(state: &PreviewState) -> El {
    fn noop(_: &mut PreviewState, _: &mut Tx) {}
    let picker = viewport_trigger(
        "Viewport size",
        "Emulation hint",
        (0, "Responsive", ViewportIcon::Responsive),
        false,
        noop,
    );
    toolbar(
        "Web preview",
        state.compact,
        state.detached,
        None,
        &state.edit,
        "Preview URL",
        "https://staging.example.com",
        true,
        false,
        false,
        "Back",
        "Forward",
        "Refresh",
        "Go",
        "Clear",
        noop,
        noop,
        noop,
        |s: &mut PreviewState| &mut s.edit,
        noop,
        [
            picker,
            comment_button("Comment", false, false, noop),
            detach_button(
                "Floating window",
                state.detached,
                |s: &mut PreviewState, _| {
                    s.detached_clicks += 1;
                },
            ),
        ],
        crate::window_control::close_button(
            crate::window_control::CloseKind::Window,
            "Close",
            |s: &mut PreviewState, _| s.closed_clicks += 1,
        )
        .key("preview-test-close"),
    )
}

#[test]
fn compact_navigation_wheel_reveals_detach_with_mouse_or_touch() {
    let width = 155.0;
    let compact = compact_toolbar(width);
    assert!(compact);
    for touch in [false, true] {
        let reserve = layout::with_touch_controls(touch, || minimum_session_height(compact));
        let mut rt = Runtime::new(
            PreviewState::new("https://example.test/", compact),
            |state, cx| {
                layout::render(cx, |_| {
                    let bar = preview_toolbar(state);
                    let preview =
                        viewport_shell(bar, None, None, el(), |_: &mut PreviewState, _, tx| {
                            tx.live_only()
                        });
                    let session = crate::interruption::SessionLayout::default();
                    crate::interruption::session_surface(session)
                        .child(in_session(preview, session, state.compact))
                        .child(el().key("composer").h(44.0))
                })
            },
            (width, reserve + 44.0),
            Env::new(true, 1.0),
        );
        rt.set_touch_controls(touch);
        rt.frame(0.0);
        assert!(rt.find("web-preview-viewport").is_some());
        assert!(rt.try_click("web-preview-detach").is_err());
        assert_eq!(rt.state.detached_clicks, 0);
        let (x, y) = rt.find("web-preview-navigation").unwrap();
        rt.set_wheel_glide(false);
        rt.wheel(x, y, -200.0);
        for _ in 0..20 {
            rt.frame(1.0 / 60.0);
        }
        rt.click("web-preview-detach");
        assert_eq!(rt.state.detached_clicks, 1);
    }
}

#[test]
fn dragging_compact_navigation_scrollbar_reveals_detach() {
    let mut rt = Runtime::new(
        PreviewState::new("https://example.test/", true),
        |state, cx| {
            layout::render(cx, |_| {
                let bar = preview_toolbar(state);
                viewport_shell(bar, None, None, el(), |_: &mut PreviewState, _, tx| {
                    tx.live_only()
                })
            })
        },
        (155.0, minimum_session_height(true)),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    assert!(rt.try_click("web-preview-detach").is_err());
    assert_eq!(rt.state.detached_clicks, 0);
    let [_, top, _, height] = rt.presented("web-preview-navigation").unwrap().0;
    let (x, y) = rt.find("web-preview-navigation").unwrap();
    rt.pointer_move(x, y);
    for _ in 0..20 {
        rt.frame(1.0 / 60.0);
    }
    let (x, y) = rt.find("thumb").expect("navigation scrollbar on hover");
    rt.pointer_down(x, y);
    rt.pointer_move(x, top + height);
    rt.pointer_up(x, top + height);
    rt.frame(0.1);
    rt.click("web-preview-detach");
    assert_eq!(rt.state.detached_clicks, 1);
}

#[test]
fn web_preview_address_remains_editable_next_to_the_picker_on_a_narrow_canvas() {
    let mut rt = Runtime::new(
        PreviewState::new("http://localhost:3000/", true),
        |state, cx| {
            layout::render(cx, |_| {
                let bar = preview_toolbar(state);
                viewport_shell(
                    bar,
                    None,
                    None,
                    status_card("Preview open in another tab", None, Vec::new()),
                    |_: &mut PreviewState, _, _| {},
                )
            })
        },
        (240.0, 640.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    rt.click("web-preview-address");
    rt.key(KeyEvent {
        key: Key::Text("x".into()),
        mods: Default::default(),
    });
    rt.frame(0.02);
    assert!(rt.state.edit.text.contains('x'));
    rt.click("preview-test-close");
    assert_eq!(rt.state.closed_clicks, 1);
}

#[test]
fn toolbar_controls_show_help_tooltips_on_hover() {
    for detached in [false, true] {
        let mut rt = Runtime::new(
            PreviewState {
                detached,
                ..PreviewState::new("https://example.test/", false)
            },
            |state, cx| {
                layout::render(cx, |_| {
                    let bar = preview_toolbar(state);
                    let shell =
                        viewport_shell(bar, None, None, el(), |_: &mut PreviewState, _, tx| {
                            tx.live_only()
                        });
                    if state.detached {
                        shell
                    } else {
                        col()
                            .full_width()
                            .full_height()
                            .child(el().h(72.0))
                            .child(shell)
                    }
                })
            },
            (720.0, 420.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        for (key, expected) in [
            ("web-preview-back", "Back"),
            ("web-preview-go", "Go"),
            (VIEWPORT_TRIGGER, "Responsive"),
            ("web-preview-detach", "Floating window"),
            ("preview-test-close", "Close"),
        ] {
            let (x, y) = rt.find(key).unwrap();
            rt.pointer_move(x, y);
            rt.frame(0.01);
            rt.frame(1.0);
            let (text, _) = rt
                .help_tooltip()
                .unwrap_or_else(|| panic!("expected tooltip for detached={detached} {key}"));
            assert!(
                text.contains(expected),
                "unexpected tooltip for detached={detached} {key}: {text:?}"
            );
        }
    }
}
