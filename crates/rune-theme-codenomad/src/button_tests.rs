use super::*;
use rune::{Env, Runtime};

#[test]
fn all_variants_share_square_corners_and_roles() {
    fn view(_: &(), cx: &mut rune::Cx<()>) -> El {
        layout::render(cx, |_| {
            rune::col()
                .child(Button::<()>::primary("Save").key("b-primary").build())
                .child(Button::<()>::secondary("Cancel").key("b-secondary").build())
                .child(Button::<()>::ghost("More").key("b-ghost").build())
                .child(Button::<()>::danger("Delete").key("b-danger").build())
                .child(Button::<()>::link("Clear").key("b-link-btn").build())
                .child(
                    Button::<()>::link("Release notes")
                        .navigation_link(true)
                        .key("b-link-nav")
                        .build(),
                )
        })
    }
    for dark in [false, true] {
        let mut rt = Runtime::new((), view, (480.0, 320.0), Env::new(dark, 1.0));
        rt.frame(0.0);
        let els = rt.elements();
        for (key, expected_role) in [
            ("b-primary", "button"),
            ("b-secondary", "button"),
            ("b-ghost", "button"),
            ("b-danger", "button"),
            ("b-link-btn", "button"),
            ("b-link-nav", "link"),
        ] {
            let node = els
                .iter()
                .find(|e| e.key.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("missing {key}"));
            assert_eq!(node.role, expected_role, "{key} role");
            assert_eq!(node.radius, 0.0, "{key} must stay square");
        }
        let primary = els
            .iter()
            .find(|e| e.key.as_deref() == Some("b-primary"))
            .unwrap();
        let secondary = els
            .iter()
            .find(|e| e.key.as_deref() == Some("b-secondary"))
            .unwrap();
        let danger = els
            .iter()
            .find(|e| e.key.as_deref() == Some("b-danger"))
            .unwrap();
        assert_eq!(primary.rect[3], secondary.rect[3]);
        assert_eq!(secondary.rect[3], danger.rect[3]);
        let danger_label = els
            .iter()
            .find(|e| e.key.as_deref() == Some("label") && e.path.starts_with(&danger.path))
            .unwrap();
        assert_eq!(
            danger_label.text_color,
            Some(tokens(dark).color("status-error-fg"))
        );
    }
}

#[test]
fn link_button_activates_on_enter_and_space_while_navigation_link_uses_enter() {
    #[derive(Default)]
    struct Hits {
        action: usize,
        nav: usize,
        disabled: usize,
    }
    fn view(_: &Hits, cx: &mut rune::Cx<Hits>) -> El {
        layout::render(cx, |_| {
            rune::col()
                .child(
                    Button::<Hits>::link("Clear")
                        .key("act")
                        .on_press(|h| h.action += 1)
                        .build(),
                )
                .child(
                    Button::<Hits>::link("Docs")
                        .navigation_link(true)
                        .key("nav")
                        .on_press(|h| h.nav += 1)
                        .build(),
                )
                .child(
                    Button::<Hits>::link("Locked")
                        .disabled(true)
                        .key("dis")
                        .on_press(|h| h.disabled += 1)
                        .build(),
                )
        })
    }
    let mut rt = Runtime::new(Hits::default(), view, (320.0, 200.0), Env::new(true, 1.0));
    rt.frame(0.0);

    rt.update(|_, tx| tx.focus("act", true));
    rt.frame(0.01);
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    rt.key(KeyEvent {
        key: Key::Text(" ".into()),
        mods: Mods::default(),
    });
    rt.frame(0.02);
    assert_eq!(rt.state.action, 2);

    rt.update(|_, tx| tx.focus("nav", true));
    rt.frame(0.03);
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    rt.key(KeyEvent {
        key: Key::Text(" ".into()),
        mods: Mods::default(),
    });
    rt.frame(0.04);
    assert_eq!(rt.state.nav, 1);

    let (dx, dy) = rt.find("dis").unwrap();
    rt.pointer_down(dx, dy);
    rt.pointer_up(dx, dy);
    rt.frame(0.05);
    assert_eq!(rt.state.disabled, 0);
}

#[test]
fn confirm_footer_orders_cancel_before_confirm_at_trailing_edge() {
    fn view(_: &(), cx: &mut rune::Cx<()>) -> El {
        layout::render(cx, |_| {
            confirm_footer(
                Button::<()>::secondary("Cancel").key("cancel").build(),
                Button::<()>::danger("Delete").key("confirm").build(),
            )
        })
    }
    let mut rt = Runtime::new((), view, (420.0, 100.0), Env::new(true, 1.0));
    rt.frame(0.0);
    let els = rt.elements();
    let cancel = els
        .iter()
        .find(|e| e.key.as_deref() == Some("cancel"))
        .unwrap();
    let confirm = els
        .iter()
        .find(|e| e.key.as_deref() == Some("confirm"))
        .unwrap();
    assert!(cancel.rect[0] + cancel.rect[2] < confirm.rect[0]);
    assert!((confirm.rect[0] + confirm.rect[2] - 420.0).abs() <= 1.0);
}

#[test]
fn focusable_disabled_button_stays_inert_and_still_handles_escape() {
    #[derive(Default)]
    struct EscState {
        pressed: usize,
        escaped: usize,
    }
    fn view(_: &EscState, cx: &mut rune::Cx<EscState>) -> El {
        layout::render(cx, |_| {
            Button::<EscState>::secondary("Locked")
                .key("locked")
                .disabled(true)
                .focusable_when_disabled(true)
                .on_press_tx(|s, _| s.pressed += 1)
                .on_escape_opt(Some(Rc::new(|s: &mut EscState, _| s.escaped += 1)))
                .build()
        })
    }
    let send_key = |rt: &mut Runtime<EscState>, key: Key| {
        let ev = KeyEvent {
            key,
            mods: Mods::default(),
        };
        rt.key(ev.clone());
        rt.key_up(ev);
    };
    let mut rt = Runtime::new(
        EscState::default(),
        view,
        (320.0, 100.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let els = rt.elements();
    let locked = els
        .iter()
        .find(|e| e.key.as_deref() == Some("locked"))
        .unwrap();
    assert!(locked.focusable);
    assert!(
        rt.accessibility_tree()
            .nodes
            .iter()
            .any(|(_, node)| node.label() == Some("Locked") && node.is_disabled())
    );

    let (x, y) = rt.find("locked").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.05);
    assert_eq!(rt.state.pressed, 0);

    send_key(&mut rt, Key::Tab);
    rt.frame(0.05);
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.key.as_deref() == Some("locked") && e.focused)
    );

    send_key(&mut rt, Key::Enter);
    send_key(&mut rt, Key::Text(" ".into()));
    rt.frame(0.05);
    assert_eq!(rt.state.pressed, 0);

    send_key(&mut rt, Key::Escape);
    rt.frame(0.05);
    assert_eq!(rt.state.escaped, 1);
}
