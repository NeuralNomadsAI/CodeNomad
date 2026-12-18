use super::*;
use rune::{Cx, Env, Key, KeyEvent, Mods, Runtime, text};

fn find_a11y<'a>(
    node: &'a rune::rune_json::Value,
    key: &str,
) -> Option<&'a rune::rune_json::Value> {
    if node["key"].as_str() == Some(key) {
        return Some(node);
    }
    node["children"]
        .as_array()?
        .iter()
        .find_map(|child| find_a11y(child, key))
}

fn send_key<S: 'static>(rt: &mut Runtime<S>, key: Key) {
    let ev = KeyEvent {
        key,
        mods: Mods::default(),
    };
    rt.key(ev.clone());
    rt.key_up(ev);
    rt.frame(1.0 / 60.0);
}

#[test]
fn disclosure_activates_on_enter_and_space_and_suppresses_when_disabled() {
    #[derive(Default)]
    struct State {
        open: bool,
        disabled_hits: usize,
    }

    fn view(s: &State, cx: &mut Cx<State>) -> El {
        layout::render(cx, |_| {
            col()
                .w_full()
                .child(
                    DisclosureHeader::<State>::new(s.open)
                        .key("active-disc")
                        .label("Details")
                        .chevron(chevron_rtl(s.open, 14.0))
                        .child(text("Details"))
                        .on_toggle(|s| s.open = !s.open)
                        .build(),
                )
                .child(
                    DisclosureHeader::<State>::new(false)
                        .key("disabled-disc")
                        .label("Locked")
                        .disabled(true)
                        .chevron(chevron_rtl(false, 14.0))
                        .child(text("Locked"))
                        .on_toggle(|s| s.disabled_hits += 1)
                        .build(),
                )
        })
    }

    let mut rt = Runtime::new(State::default(), view, (320.0, 200.0), Env::new(true, 1.0));
    rt.frame(0.0);

    let tree = rt.accessibility_json();
    let active = find_a11y(&tree, "active-disc").expect("active disclosure node");
    assert_eq!(active["role"].as_str(), Some("button"));
    assert!(
        active["states"]
            .as_array()
            .is_some_and(|states| states.iter().any(|v| v == "collapsed"))
    );

    let locked = find_a11y(&tree, "disabled-disc").expect("disabled disclosure node");
    assert_eq!(locked["role"].as_str(), Some("button"));
    assert!(
        locked["states"]
            .as_array()
            .is_some_and(|states| states.iter().any(|v| v == "disabled"))
    );

    rt.update(|_, tx| tx.focus("active-disc", true));
    rt.frame(0.01);
    send_key(&mut rt, Key::Enter);
    assert!(rt.state.open, "Enter must open disclosure");
    let expanded = rt.accessibility_json();
    let active = find_a11y(&expanded, "active-disc").expect("active disclosure node");
    assert!(
        active["states"]
            .as_array()
            .is_some_and(|states| states.iter().any(|v| v == "expanded"))
    );

    send_key(&mut rt, Key::Text(" ".into()));
    assert!(!rt.state.open, "Space must close disclosure");

    let (dx, dy) = rt.find("disabled-disc").expect("disabled trigger rect");
    rt.pointer_down(dx, dy);
    rt.pointer_up(dx, dy);
    rt.frame(0.02);
    rt.update(|_, tx| tx.focus("disabled-disc", true));
    rt.frame(0.03);
    send_key(&mut rt, Key::Enter);
    send_key(&mut rt, Key::Text(" ".into()));
    assert_eq!(
        rt.state.disabled_hits, 0,
        "disabled disclosure must ignore input"
    );
}

#[test]
fn trigger_only_clears_controls_unless_explicitly_supplied() {
    fn view(_: &(), cx: &mut Cx<()>) -> El {
        layout::render(cx, |_| {
            col()
                .w_full()
                .child(
                    Disclosure::<()>::new(true)
                        .key("bare")
                        .label("Bare")
                        .trigger(row().child(text("Bare")))
                        .build_trigger(),
                )
                .child(
                    col()
                        .key("bare-content")
                        .role("region")
                        .child(text("Ignored")),
                )
                .child(
                    Disclosure::<()>::new(true)
                        .key("linked")
                        .controls("panel-content")
                        .label("Linked")
                        .trigger(row().child(text("Linked")))
                        .build_trigger(),
                )
                .child(
                    col()
                        .key("panel-content")
                        .role("region")
                        .child(text("Body")),
                )
        })
    }

    let mut rt = Runtime::new((), view, (320.0, 200.0), Env::new(true, 1.0));
    rt.frame(0.0);
    let tree = rt.accessibility_json();
    let bare = find_a11y(&tree, "bare").expect("bare trigger");
    assert!(
        bare.get("controls").is_none(),
        "trigger-only disclosure must clear aria-controls by default: {bare}"
    );
    let linked = find_a11y(&tree, "linked").expect("linked trigger");
    assert_eq!(
        linked["controls"],
        rune::rune_json::json!(["panel-content"])
    );
}

#[test]
fn header_wraps_long_title_and_keeps_trailing_actions_outside_toggle() {
    #[derive(Default)]
    struct State {
        toggles: usize,
        pinned_clicks: usize,
        hover_clicks: usize,
    }

    fn view(_: &State, cx: &mut Cx<State>) -> El {
        layout::render(cx, |_| {
            col()
                .w_full()
                .child(
                    DisclosureHeader::<State>::new(false)
                        .key("short-trigger")
                        .min_h(26.0)
                        .chevron(chevron_rtl(false, 12.0))
                        .child(text("Short").wrap().grow(1.0).shrink().min_w(0.0))
                        .on_toggle(|s| s.toggles += 1)
                        .build(),
                )
                .child(
                    DisclosureHeader::<State>::new(false)
                        .key("long-trigger")
                        .min_h(26.0)
                        .chevron(chevron_rtl(false, 12.0))
                        .child(
                            text("A very long disclosure summary title that wraps across multiple lines inside a narrow container")
                                .wrap()
                                .grow(1.0)
                                .shrink()
                                .min_w(0.0),
                        )
                        .trailing([crate::button::Button::<State>::secondary("Pin")
                            .key("pinned-action")
                            .on_press(|s| s.pinned_clicks += 1)
                            .build()])
                        .hover_actions_keyed(
                            "hover-actions",
                            vec![
                                crate::button::Button::<State>::secondary("Copy")
                                    .key("hover-action")
                                    .on_press(|s| s.hover_clicks += 1)
                                    .build(),
                            ],
                            2.0,
                            true,
                        )
                        .on_toggle(|s| s.toggles += 1)
                        .build(),
                )
        })
    }

    let mut rt = Runtime::new(State::default(), view, (220.0, 240.0), Env::new(true, 1.0));
    rt.frame(0.0);

    let elements = rt.elements();
    let short_h = elements
        .iter()
        .find(|e| e.key.as_deref() == Some("short-trigger"))
        .expect("short trigger")
        .rect[3];
    let long_h = elements
        .iter()
        .find(|e| e.key.as_deref() == Some("long-trigger"))
        .expect("long trigger")
        .rect[3];
    assert!(
        long_h > short_h,
        "wrapping title must expand header height beyond single-line min_h ({long_h} <= {short_h})"
    );

    let (px, py) = rt.find("pinned-action").expect("pinned action rect");
    rt.pointer_down(px, py);
    rt.pointer_up(px, py);
    rt.frame(0.01);
    assert_eq!(rt.state.pinned_clicks, 1);
    assert_eq!(
        rt.state.toggles, 0,
        "clicking trailing action must not toggle disclosure"
    );

    let (hx, hy) = rt.find("hover-action").expect("hover action rect");
    rt.pointer_down(hx, hy);
    rt.pointer_up(hx, hy);
    rt.frame(0.02);
    assert_eq!(rt.state.hover_clicks, 1);
    assert_eq!(
        rt.state.toggles, 0,
        "clicking hover action must not toggle disclosure"
    );

    let (tx, ty) = rt.find("long-trigger").expect("long trigger rect");
    rt.pointer_down(tx, ty);
    rt.pointer_up(tx, ty);
    rt.frame(0.03);
    assert_eq!(
        rt.state.toggles, 1,
        "clicking trigger must toggle disclosure"
    );
}

#[test]
fn panel_script_section_toggles_on_enter_and_space_and_hides_body_when_collapsed() {
    #[derive(Default)]
    struct State {
        open: bool,
    }

    fn view(s: &State, cx: &mut Cx<State>) -> El {
        layout::render(cx, |_| {
            crate::panel_script::section(
                "Handoffs",
                s.open,
                Some("2"),
                |s: &mut State, _| s.open = !s.open,
                vec![text("Body item")],
            )
        })
    }

    let mut rt = Runtime::new(State::default(), view, (320.0, 200.0), Env::new(true, 1.0));
    rt.frame(0.0);

    let tree = rt.accessibility_json();
    let trigger = find_a11y(&tree, "panel-section-Handoffs").expect("panel script section trigger");
    assert_eq!(trigger["role"].as_str(), Some("button"));
    assert_eq!(trigger["name"].as_str(), Some("Handoffs (2)"));
    assert!(
        trigger["states"]
            .as_array()
            .is_some_and(|states| states.iter().any(|v| v == "collapsed"))
    );
    assert!(!tree.to_string().contains("Body item"));

    rt.update(|_, tx| tx.focus("panel-section-Handoffs", true));
    rt.frame(0.01);
    send_key(&mut rt, Key::Enter);
    assert!(rt.state.open, "Enter must open panel script section");
    let open_tree = rt.accessibility_json();
    let trigger = find_a11y(&open_tree, "panel-section-Handoffs").expect("section after Enter");
    assert!(
        trigger["states"]
            .as_array()
            .is_some_and(|states| states.iter().any(|v| v == "expanded"))
    );
    assert!(open_tree.to_string().contains("Body item"));

    send_key(&mut rt, Key::Text(" ".into()));
    assert!(!rt.state.open, "Space must close panel script section");
    let closed_tree = rt.accessibility_json();
    assert!(!closed_tree.to_string().contains("Body item"));
}

#[test]
fn interruption_external_preview_activates_on_enter_and_space() {
    #[derive(Default)]
    struct State {
        toggles: usize,
        opens: usize,
    }

    fn view(_: &State, cx: &mut Cx<State>) -> El {
        layout::render(cx, |_| {
            crate::interruption::dock_header(crate::interruption::DockHeader::<State> {
                kind: crate::interruption::DockKind::Permission,
                heading: crate::interruption::DockHeading::Own {
                    title: "Permission required",
                    session_title: None,
                },
                collapsed: true,
                toggle_label: "Toggle",
                toggle_tooltip: "Toggle",
                on_toggle: std::rc::Rc::new(|s: &mut State| s.toggles += 1),
                collapsed_pill: None,
                navigation: None,
                origin_actions: None,
                external_preview: Some(crate::interruption::DockExternalPreview {
                    aria_label: "Open external request",
                    origin_label: "Subagent",
                    count: 2,
                    on_open: std::rc::Rc::new(|s: &mut State| s.opens += 1),
                }),
            })
        })
    }

    let mut rt = Runtime::new(State::default(), view, (360.0, 200.0), Env::new(true, 1.0));
    rt.frame(0.0);

    let tree = rt.accessibility_json();
    let preview =
        find_a11y(&tree, "pending-external-preview").expect("external preview disclosure");
    assert_eq!(preview["role"].as_str(), Some("button"));
    assert!(
        preview["states"]
            .as_array()
            .is_some_and(|states| states.iter().any(|v| v == "collapsed"))
    );

    rt.update(|_, tx| tx.focus("pending-external-preview", true));
    rt.frame(0.01);
    send_key(&mut rt, Key::Enter);
    assert_eq!(rt.state.opens, 1, "Enter must activate external preview");
    send_key(&mut rt, Key::Text(" ".into()));
    assert_eq!(rt.state.opens, 2, "Space must activate external preview");

    let (px, py) = rt
        .find("pending-external-preview")
        .expect("external preview rect");
    rt.pointer_down(px, py);
    rt.pointer_up(px, py);
    rt.frame(0.02);
    assert_eq!(rt.state.opens, 3, "click must activate external preview");
    assert_eq!(
        rt.state.toggles, 0,
        "activating external preview must not toggle dock header"
    );
}
