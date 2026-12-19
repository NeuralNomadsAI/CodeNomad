use super::*;
use rune::{Env, Key, KeyEvent, Mods, Runtime, row, text};

fn click<S: 'static>(rt: &mut Runtime<S>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
}

fn focused_key<S: 'static>(rt: &mut Runtime<S>) -> Option<String> {
    let mut out = None;
    rt.update(|_, tx| out = tx.focused().map(str::to_owned));
    out
}

fn send_escape<S: 'static>(rt: &mut Runtime<S>) {
    let esc = KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    };
    rt.key(esc.clone());
    rt.frame(0.02);
    rt.key_up(esc);
    rt.frame(0.02);
}

#[test]
fn non_blocking_popover_toggles_cleanly_dismisses_outside_and_returns_focus() {
    #[derive(Default)]
    struct State {
        open: bool,
        toggles: usize,
        outside_clicks: usize,
    }

    let mut rt = Runtime::new(
        State::default(),
        |s, cx| {
            layout::render(cx, |_| {
                let mut layers = Vec::new();
                if s.open {
                    let panel = overlay_chrome(
                        non_blocking_surface("pop-trigger", |s: &mut State, _| s.open = false)
                            .key("pop-panel")
                            .role("dialog")
                            .label("Filters")
                            .w(180.0)
                            .on_key(|s: &mut State, event, _| {
                                if event.key == Key::Escape && event.mods == Mods::default() {
                                    s.open = false;
                                    return true;
                                }
                                false
                            })
                            .child(
                                layout::button("Inner", false, |_: &mut State| {}).key("pop-inner"),
                            ),
                        layout::dark(),
                        PopoverBorder::Base,
                        false,
                    );
                    layers.push(anchor_surface(
                        panel,
                        "pop-trigger",
                        Placement::BottomStart,
                        4.0,
                        None,
                        PopoverElevation::Panel,
                        PopoverTransition::None,
                    ));
                }
                let content = row()
                    .w(480.0)
                    .h(320.0)
                    .gap(16.0)
                    .child(
                        layout::button("Toggle", false, |s: &mut State| {
                            s.open = !s.open;
                            s.toggles += 1;
                        })
                        .key("pop-trigger"),
                    )
                    .child(
                        layout::button("Outside", false, |s: &mut State| {
                            s.outside_clicks += 1;
                        })
                        .key("outside-btn"),
                    );
                layout::with_overlays(content, layers)
            })
        },
        (480.0, 320.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    // Clicking trigger opens the popover.
    click(&mut rt, "pop-trigger");
    assert!(rt.state.open);
    assert_eq!(rt.state.toggles, 1);
    assert!(rt.find("pop-panel").is_some());
    let panel_el = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("pop-panel"))
        .expect("open dialog");
    assert_eq!(panel_el.role, "dialog");
    assert_eq!(panel_el.label.as_deref(), Some("Filters"));

    // Clicking inside keeps the popover open.
    click(&mut rt, "pop-inner");
    assert!(rt.state.open);
    assert_eq!(rt.state.outside_clicks, 0);

    // Clicking the trigger itself toggles closed without double-dismissing and re-opening.
    click(&mut rt, "pop-trigger");
    assert!(!rt.state.open);
    assert_eq!(rt.state.toggles, 2);

    // Escape while focused inside closes and returns focus to the anchor via focus_return.
    click(&mut rt, "pop-trigger");
    assert!(rt.state.open);
    rt.update(|_, tx| tx.focus("pop-inner", true));
    rt.frame(0.02);
    assert_eq!(focused_key(&mut rt).as_deref(), Some("pop-inner"));
    send_escape(&mut rt);
    assert!(!rt.state.open);
    assert_eq!(focused_key(&mut rt).as_deref(), Some("pop-trigger"));

    // Clicking outside dismisses AND passes the click through to the outside button.
    click(&mut rt, "pop-trigger");
    assert!(rt.state.open);
    click(&mut rt, "outside-btn");
    assert!(!rt.state.open);
    assert_eq!(rt.state.outside_clicks, 1);
}

#[test]
fn scrim_popover_tracks_anchor_clamps_to_bounds_and_suppresses_when_anchor_vanishes() {
    struct State {
        open: bool,
        anchor_mounted: bool,
        anchor_x: f32,
        outside_clicks: usize,
    }

    let mut rt = Runtime::new(
        State {
            open: true,
            anchor_mounted: true,
            anchor_x: 10.0,
            outside_clicks: 0,
        },
        |s, cx| {
            layout::render(cx, |_| {
                let mut layers = Vec::new();
                if s.open {
                    let long_list = col()
                        .w_full()
                        .children((0..30).map(|i| text(format!("Row {i}")).h(24.0)));
                    let surface = overlay_chrome(
                        col()
                            .key("scrim-panel")
                            .role("dialog")
                            .label("Bounded")
                            .w(220.0)
                            .min_h(0.0)
                            .child(
                                layout::button("Action", false, |_: &mut State| {})
                                    .key("scrim-inner"),
                            )
                            .child(popover::fit_scroll(long_list)),
                        layout::dark(),
                        PopoverBorder::Base,
                        false,
                    );
                    mount_scrim_popover(
                        surface,
                        "scrim-backdrop",
                        "anchor-btn",
                        Placement::BottomStart,
                        4.0,
                        Some("safe-bounds"),
                        PopoverElevation::Panel,
                        PopoverTransition::None,
                        |s: &mut State, _| s.open = false,
                        &mut layers,
                    );
                }
                let bounds = col()
                    .key("safe-bounds")
                    .absolute(20.0, 20.0)
                    .size(320.0, 180.0)
                    .children(s.anchor_mounted.then(|| {
                        layout::button("Anchor", false, |s: &mut State| s.open = !s.open)
                            .key("anchor-btn")
                            .absolute(s.anchor_x, 8.0)
                    }));
                let root = col().size(480.0, 300.0).child(bounds).child(
                    layout::button("Outside", false, |s: &mut State| s.outside_clicks += 1)
                        .key("outside-btn")
                        .absolute(380.0, 240.0),
                );
                layout::with_overlays(root, layers)
            })
        },
        (480.0, 300.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    rt.frame(0.02);

    let bounds = rt.presented("safe-bounds").expect("safe bounds").0;
    let pop_initial = rt.presented("scrim-panel").expect("initial popover").0;
    assert!(
        pop_initial[0] >= bounds[0] - 0.5
            && pop_initial[0] + pop_initial[2] <= bounds[0] + bounds[2] + 0.5,
        "initial popover {pop_initial:?} must fit horizontally inside {bounds:?}"
    );
    assert!(
        pop_initial[1] >= bounds[1] - 0.5
            && pop_initial[1] + pop_initial[3] <= bounds[1] + bounds[3] + 0.5,
        "long popover {pop_initial:?} must fit vertically inside {bounds:?}"
    );

    // Moving the anchor near the right edge moves the popover and keeps it clamped inside bounds.
    rt.update(|s, _| s.anchor_x = 260.0);
    rt.frame(0.02);
    rt.frame(0.02);
    let pop_moved = rt.presented("scrim-panel").expect("moved popover").0;
    assert!(
        pop_moved[0] > pop_initial[0],
        "popover must follow moved anchor ({pop_initial:?} -> {pop_moved:?})"
    );
    assert!(
        pop_moved[0] + pop_moved[2] <= bounds[0] + bounds[2] + 0.5,
        "moved popover {pop_moved:?} must stay clamped inside {bounds:?}"
    );

    // Blocking scrim intercepts outside click without passing through to outside button.
    let (ox, oy) = rt.find("outside-btn").expect("outside button");
    rt.pointer_down(ox, oy);
    rt.pointer_up(ox, oy);
    rt.frame(0.02);
    assert!(!rt.state.open, "scrim press must dismiss popover");
    assert_eq!(
        rt.state.outside_clicks, 0,
        "blocking scrim must consume outside click"
    );

    // Unmounting while inner control is focused returns focus to anchor-btn.
    rt.update(|s, _| s.open = true);
    rt.frame(0.02);
    rt.update(|_, tx| tx.focus("scrim-inner", true));
    rt.frame(0.02);
    assert_eq!(focused_key(&mut rt).as_deref(), Some("scrim-inner"));
    rt.update(|s, _| s.open = false);
    rt.frame(0.02);
    assert_eq!(focused_key(&mut rt).as_deref(), Some("anchor-btn"));

    // When the anchor disappears while open, both popover and anchored scrim are suppressed once
    // the anchor finishes unmounting.
    rt.update(|s, _| s.open = true);
    rt.frame(0.04);
    rt.update(|s, _| s.anchor_mounted = false);
    rt.frame(0.06);
    rt.frame(1.0);
    assert!(
        rt.presented("scrim-panel")
            .is_none_or(|(r, _)| r[2] == 0.0 && r[3] == 0.0),
        "popover surface must suppress when anchor vanishes"
    );
    assert!(
        rt.presented("scrim-backdrop")
            .is_none_or(|(r, _)| r[2] == 0.0 && r[3] == 0.0),
        "anchored scrim must suppress when anchor vanishes"
    );
    click(&mut rt, "outside-btn");
    assert_eq!(
        rt.state.outside_clicks, 1,
        "suppressed scrim must not trap clicks after anchor vanishes"
    );
}

#[test]
fn nested_select_inside_non_blocking_popover_closes_inner_before_outer() {
    #[derive(Default)]
    struct State {
        outer_open: bool,
        select_open: bool,
        chosen: String,
    }
    const OPTIONS: [&str; 2] = ["Balanced", "Everything"];

    let mut rt = Runtime::new(
        State {
            outer_open: false,
            select_open: false,
            chosen: "Balanced".into(),
        },
        |s, cx| {
            layout::render(cx, |_| {
                let mut layers = Vec::new();
                let mut nested_layers = Vec::new();
                if s.outer_open {
                    let picker = crate::select::Select::new("nested-select", &OPTIONS)
                        .label("Preset")
                        .current(Some(&s.chosen))
                        .open(s.select_open)
                        .on_toggle(|s: &mut State| s.select_open = !s.select_open)
                        .on_close(|s: &mut State| s.select_open = false)
                        .on_choose(|s: &mut State, v, _| {
                            s.chosen = v.to_owned();
                            s.select_open = false;
                        })
                        .build(&mut nested_layers);
                    let panel = overlay_chrome(
                        non_blocking_surface("outer-trigger", |s: &mut State, _| {
                            s.outer_open = false;
                            s.select_open = false;
                        })
                        .key("outer-panel")
                        .role("dialog")
                        .label("Outer")
                        .w(240.0)
                        .on_key(|s: &mut State, event, _| {
                            if event.key == Key::Escape
                                && event.mods == Mods::default()
                                && !s.select_open
                            {
                                s.outer_open = false;
                                return true;
                            }
                            false
                        })
                        .child(picker),
                        layout::dark(),
                        PopoverBorder::Subtle,
                        false,
                    );
                    layers.push(anchor_surface(
                        panel,
                        "outer-trigger",
                        Placement::BottomStart,
                        4.0,
                        None,
                        PopoverElevation::None,
                        PopoverTransition::None,
                    ));
                    layers.extend(nested_layers);
                }
                let root = col().size(480.0, 320.0).child(
                    layout::button("Open outer", false, |s: &mut State| {
                        s.outer_open = !s.outer_open;
                        if !s.outer_open {
                            s.select_open = false;
                        }
                    })
                    .key("outer-trigger"),
                );
                layout::with_overlays(root, layers)
            })
        },
        (480.0, 320.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    click(&mut rt, "outer-trigger");
    assert!(rt.state.outer_open);
    click(&mut rt, "nested-select-trigger");
    assert!(rt.state.select_open);

    // First Escape closes only the inner Select and returns focus to its trigger.
    send_escape(&mut rt);
    assert!(!rt.state.select_open);
    assert!(rt.state.outer_open);
    assert_eq!(
        focused_key(&mut rt).as_deref(),
        Some("nested-select-trigger")
    );

    // Second Escape closes the outer popover and returns focus to outer-trigger.
    send_escape(&mut rt);
    assert!(!rt.state.outer_open);
    assert_eq!(focused_key(&mut rt).as_deref(), Some("outer-trigger"));
}

#[test]
fn anchored_popover_paints_and_hit_tests_above_shell_panel_toggles() {
    #[derive(Default)]
    struct State {
        popover_open: bool,
        toggle_hits: usize,
        popover_hits: usize,
    }

    let mut rt = Runtime::new(
        State::default(),
        |s, cx| {
            layout::render(cx, |_| {
                let frame = crate::shell::frame()
                    .child(crate::shell::toggle(
                        &crate::shell::icons::RIGHT,
                        "Right panel",
                        "right-panel-toggle",
                        false,
                        false,
                        true,
                        |s: &mut State, _| s.toggle_hits += 1,
                    ))
                    .child(
                        crate::shell::columns().child(
                            col()
                                .w_full()
                                .h_full()
                                .pt(108.0)
                                .items_end()
                                .pr(12.0)
                                .child(
                                    layout::button("Info", false, |s: &mut State| {
                                        s.popover_open = !s.popover_open;
                                    })
                                    .key("status-info-anchor"),
                                ),
                        ),
                    );
                let mut layers = Vec::new();
                if s.popover_open {
                    let surface = overlay_chrome(
                        col()
                            .key("status-info-popover")
                            .w(260.0)
                            .h(96.0)
                            .on_press(|s: &mut State| s.popover_hits += 1)
                            .child(text("Usage details")),
                        true,
                        PopoverBorder::Base,
                        true,
                    );
                    layers.push(anchor_surface(
                        surface,
                        "status-info-anchor",
                        Placement::Top,
                        4.0,
                        None,
                        PopoverElevation::Floating,
                        PopoverTransition::Identity,
                    ));
                }
                layout::with_overlays(frame, layers)
            })
        },
        (360.0, 240.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    // Without the popover open, the fixed toggle stays clickable above its sibling columns.
    let (rx, ry) = rt.find("right-panel-toggle").expect("right-panel-toggle");
    rt.pointer_down(rx, ry);
    rt.pointer_up(rx, ry);
    rt.frame(0.02);
    assert_eq!(rt.state.toggle_hits, 1);

    // Open the anchored top popover so it overlaps the right-panel toggle rect.
    click(&mut rt, "status-info-anchor");
    assert!(rt.state.popover_open);
    let popover = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("status-info-popover"))
        .expect("status-info-popover");
    let [px, py, pw, ph] = popover.rect;
    assert!(
        rx >= px && rx <= px + pw && ry >= py && ry <= py + ph,
        "popover ({px}, {py}, {pw}x{ph}) must overlap right-panel-toggle ({rx}, {ry})"
    );

    // Clicking at the toggle coordinates while covered by the popover must hit the popover, not
    // the panel toggle underneath.
    rt.pointer_down(rx, ry);
    rt.pointer_up(rx, ry);
    rt.frame(0.04);
    assert_eq!(rt.state.popover_hits, 1);
    assert_eq!(rt.state.toggle_hits, 1);
}
