use super::viewport::VIEWPORT_TRIGGER;
use super::*;
use rune::{Env, Key, KeyEvent, Runtime};

#[test]
fn viewport_strip_shifts_viewport_down_and_supports_keyboard_and_rtl() {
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
    let closed_viewport = rt.presented("web-preview-viewport").unwrap().0;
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
    let open_viewport = rt.presented("web-preview-viewport").unwrap().0;
    let strip_rect = rt
        .presented("web-preview-viewport-picker-content")
        .expect("inline strip presented")
        .0;
    assert!(
        strip_rect[3] >= 28.0 && open_viewport[1] >= strip_rect[1] + strip_rect[3] - 0.5,
        "inline strip must sit above the shifted viewport: strip={strip_rect:?} viewport={open_viewport:?}"
    );
    assert!(
        open_viewport[1] > closed_viewport[1] && open_viewport[3] > 100.0,
        "viewport must shift down and remain live: closed={closed_viewport:?} open={open_viewport:?}"
    );
    for (idx, (expected_label, _)) in OPTIONS.iter().enumerate() {
        let opt_rect = rt
            .presented(&format!("web-preview-viewport-option-{idx}"))
            .expect("option presented")
            .0;
        assert!(
            opt_rect[2] >= 120.0,
            "preset option {expected_label} must display its full readable label: {opt_rect:?}"
        );
    }
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains(r#""role":"list-box""#), "{tree}");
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

type PreviewState = (TextEdit, bool);

fn preview_toolbar((edit, compact): &PreviewState, detached: bool, base: Option<&str>) -> El {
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
        *compact,
        detached,
        base,
        edit,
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
        |s| &mut s.0,
        noop,
        [
            picker,
            comment_button("Comment", false, false, noop),
            detach_button("Floating window", detached, noop),
        ],
        crate::window_control::close_button(
            crate::window_control::CloseKind::Window,
            "Close",
            noop,
        )
        .key("preview-test-close"),
    )
}

#[test]
fn preview_reserves_the_guest_above_the_composer_with_mouse_or_touch() {
    for width in [240.0, 640.0, 180.0] {
        for touch in [false, true] {
            let compact = compact_toolbar(width);
            let reserve = layout::with_touch_controls(touch, || minimum_session_height(compact));
            let mut rt = Runtime::new(
                (TextEdit::new("https://example.test/"), compact),
                |state, cx| {
                    layout::render(cx, |_| {
                        let bar = preview_toolbar(state, false, None);
                        let preview =
                            viewport_shell(bar, None, None, el(), |_: &mut PreviewState, _, tx| {
                                tx.live_only()
                            });
                        let session = crate::interruption::SessionLayout::default();
                        crate::interruption::session_surface(session)
                            .child(in_session(preview, session, state.1))
                            .child(el().key("composer").h(44.0))
                    })
                },
                (width, reserve + 44.0),
                Env::new(true, 1.0),
            );
            rt.set_touch_controls(touch);
            rt.frame(0.0);
            let bar = rt.presented("web-preview-toolbar").unwrap().0;
            let guest = rt.presented("web-preview-viewport").unwrap().0;
            let dock = rt.presented("composer").unwrap().0;
            let min = minimum_canvas_height();
            assert!(
                bar[3] + min <= reserve && guest[3] >= min && guest[1] + guest[3] <= dock[1],
                "{width}px touch={touch} reserve={reserve} bar={bar:?} guest={guest:?} composer={dock:?}"
            );
            if compact {
                let (x, y) = rt.find("web-preview-navigation").unwrap();
                rt.set_wheel_glide(false);
                rt.wheel(x, y, -200.0);
                for _ in 0..20 {
                    rt.frame(1.0 / 60.0);
                }
                let detach = rt
                    .elements()
                    .into_iter()
                    .find(|e| e.key.as_deref() == Some("web-preview-detach"))
                    .unwrap();
                assert!(
                    detach.visible[3] >= detach.rect[3] - 0.5,
                    "{width}px touch={touch} last control {:?} visible {:?}",
                    detach.rect,
                    detach.visible
                );
            }
        }
    }
}

#[test]
fn dragging_compact_navigation_scrollbar_reveals_detach() {
    let mut rt = Runtime::new(
        (TextEdit::new("https://example.test/"), true),
        |state, cx| {
            layout::render(cx, |_| {
                let bar = preview_toolbar(state, false, None);
                viewport_shell(bar, None, None, el(), |_: &mut PreviewState, _, tx| {
                    tx.live_only()
                })
            })
        },
        (155.0, minimum_session_height(true)),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let [_, top, _, height] = rt.presented("web-preview-navigation").unwrap().0;
    assert!(rt.presented("web-preview-detach").unwrap().0[1] >= top + height);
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
    let [_, y, _, h] = rt.presented("web-preview-detach").unwrap().0;
    assert!(y >= top && y + h <= top + height + 0.5);
}

#[test]
fn preview_still_has_a_viewport_in_a_short_scrolling_session() {
    let mut rt = Runtime::new(
        (),
        |_, cx| {
            layout::render(cx, |_| {
                let session = crate::interruption::SessionLayout {
                    scroll_stack: true,
                    ..Default::default()
                };
                let preview = viewport_shell(
                    dismiss_toolbar("Web preview", el()),
                    None,
                    None,
                    el(),
                    |_: &mut (), _, tx| tx.live_only(),
                );
                crate::interruption::session_surface(session)
                    .child(in_session(preview, session, false))
                    .child(el().h(44.0))
            })
        },
        (320.0, 56.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.0);
    let (rect, _) = rt.presented("web-preview-viewport").unwrap();
    assert!(
        rect[3] > 1.0,
        "the web guest must have scrollable space: {rect:?}"
    );
}

#[test]
fn web_preview_address_remains_editable_next_to_the_picker_on_a_narrow_canvas() {
    let mut rt = Runtime::new(
        TextEdit::new("http://localhost:3000/"),
        |edit, cx| {
            layout::render(cx, |_| {
                let picker = viewport_trigger(
                    "Viewport size",
                    "Dimensions only",
                    (0, "Responsive", ViewportIcon::Responsive),
                    false,
                    |_: &mut TextEdit, _| {},
                );
                let bar = toolbar(
                    "Web preview",
                    true,
                    false,
                    None,
                    edit,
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
                    |_, _| {},
                    |_, _| {},
                    |_, _| {},
                    |e| e,
                    |_, _| {},
                    Some(picker),
                    crate::window_control::close_button(
                        crate::window_control::CloseKind::Window,
                        "Close",
                        |_: &mut TextEdit, _| {},
                    )
                    .key("preview-test-close"),
                );
                viewport_shell(
                    bar,
                    None,
                    None,
                    status_card("Preview open in another tab", None, Vec::new()),
                    |_: &mut TextEdit, _, _| {},
                )
            })
        },
        (240.0, 640.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    assert!(
        rt.find("preview-test-close")
            .is_some_and(|(x, _)| x < 240.0)
    );
    let (x, y) = rt.find("web-preview-address").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.01);
    rt.key(rune::KeyEvent {
        key: rune::Key::Text("x".into()),
        mods: Default::default(),
    });
    rt.frame(0.02);
    assert!(rt.state.text.contains('x'));
}

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
#[test]
fn floating_preview_window_uses_standard_chrome_without_traffic_light_overlap() {
    let mut app = rune::App::new(rune::AppSpec::new(
        "Main",
        (640.0, 480.0),
        || std::cell::Cell::new(None::<f32>),
        |_, _| el(),
    ));
    let _preview = app.shared_window(floating_window_spec(
        "session-web-preview",
        "Web preview",
        (640.0, 480.0),
        (480.0, 360.0),
        None,
        |slot, cx| {
            slot.set(Some(cx.titlebar_inset()));
            el()
        },
        |_| {},
        |_, _, _| {},
        |_, _| {},
        None,
    ));
    let mut rt = app.headless_runtime_with_on_ready((640.0, 480.0), Env::new(true, 1.0));
    assert!(
        rt.with_window("session-web-preview", |w| w.frame(0.0))
            .is_some()
    );
    assert_eq!(rt.state.get(), Some(0.0));
}

#[test]
fn toolbar_tooltips_stay_outside_the_web_viewport() {
    // Docked toolbar sits below header chrome: tooltips open above the toolbar.
    let mut docked = Runtime::new(
        (TextEdit::new("https://example.test/"), false),
        |state, cx| {
            layout::render(cx, |_| {
                let bar = preview_toolbar(state, false, None);
                col()
                    .full_width()
                    .full_height()
                    .child(el().h(72.0))
                    .child(viewport_shell(
                        bar,
                        None,
                        None,
                        el(),
                        |_: &mut PreviewState, _, tx| tx.live_only(),
                    ))
            })
        },
        (720.0, 420.0),
        Env::new(true, 1.0),
    );
    docked.frame(0.0);
    let docked_vp = docked.presented("web-preview-viewport").unwrap().0;
    for key in [
        "web-preview-back",
        "web-preview-go",
        VIEWPORT_TRIGGER,
        "web-preview-detach",
        "preview-test-close",
    ] {
        let (x, y) = docked.find(key).unwrap();
        docked.pointer_move(x, y);
        docked.frame(0.01);
        docked.frame(1.0);
        let (_, tip) = docked
            .help_tooltip()
            .unwrap_or_else(|| panic!("expected tooltip for docked {key}"));
        assert!(
            tip[1] + tip[3] <= docked_vp[1] + 0.5,
            "docked tooltip for {key} overlapped viewport: tip={tip:?} vp={docked_vp:?}"
        );
    }

    // Detached toolbar sits at y=0: leading nav opens right, trailing controls open left.
    let mut detached = Runtime::new(
        (TextEdit::new("https://example.test/"), false),
        |state, cx| {
            layout::render(cx, |_| {
                let bar = preview_toolbar(state, true, None);
                viewport_shell(bar, None, None, el(), |_: &mut PreviewState, _, tx| {
                    tx.live_only()
                })
            })
        },
        (720.0, 420.0),
        Env::new(true, 1.0),
    );
    detached.frame(0.0);
    let detached_vp = detached.presented("web-preview-viewport").unwrap().0;
    let back_rect = detached.presented("web-preview-back").unwrap().0;
    detached.pointer_move(
        back_rect[0] + back_rect[2] / 2.0,
        back_rect[1] + back_rect[3] / 2.0,
    );
    detached.frame(0.01);
    detached.frame(1.0);
    let (_, back_tip) = detached
        .help_tooltip()
        .expect("expected tooltip for detached back");
    assert!(
        back_tip[0] >= back_rect[0] + back_rect[2] - 0.5
            && back_tip[1] + back_tip[3] <= detached_vp[1] + 0.5,
        "detached back tooltip must stay to the right inside toolbar: tip={back_tip:?} back={back_rect:?} vp={detached_vp:?}"
    );
    let detach_rect = detached.presented("web-preview-detach").unwrap().0;
    detached.pointer_move(
        detach_rect[0] + detach_rect[2] / 2.0,
        detach_rect[1] + detach_rect[3] / 2.0,
    );
    detached.frame(0.01);
    detached.frame(1.0);
    let (_, detach_tip) = detached
        .help_tooltip()
        .expect("expected tooltip for detached detach");
    assert!(
        detach_tip[0] + detach_tip[2] <= detach_rect[0] + 0.5
            && detach_tip[1] + detach_tip[3] <= detached_vp[1] + 0.5,
        "detached trailing tooltip must stay to the left inside toolbar: tip={detach_tip:?} btn={detach_rect:?} vp={detached_vp:?}"
    );
}
