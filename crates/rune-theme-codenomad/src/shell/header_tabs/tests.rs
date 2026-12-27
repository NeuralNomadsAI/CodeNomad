use super::{
    PanelTabsInteraction, RIGHT_PANEL_TABS_SCROLL_KEY, panel_tabs_interactive, right_panel_header,
};
use crate::{layout, tabs::scroll};
use rune::El;
use std::rc::Rc;

#[test]
fn panel_tabs_drag_reorder_and_overlay_scroll_work() {
    struct TabApp {
        order: Vec<(&'static str, &'static str)>,
        chosen: usize,
        strip: scroll::TabStripState,
    }

    fn view(app: &TabApp, _: &mut rune::Cx<TabApp>) -> El {
        layout::with_appearance(true, || {
            let ids: Vec<&str> = app.order.iter().map(|(id, _)| *id).collect();
            let labels: Vec<&str> = app.order.iter().map(|(_, label)| *label).collect();
            let tabs = panel_tabs_interactive(
                "Right panel",
                &labels,
                app.chosen,
                false,
                Some(PanelTabsInteraction {
                    state: &app.strip,
                    state_mut: |s: &mut TabApp| &mut s.strip,
                    ids: &ids,
                    can_reorder: true,
                    finger: false,
                    on_move: Rc::new(|s: &mut TabApp, from, target, after, tx| {
                        let Some(from_idx) = s.order.iter().position(|(id, _)| *id == from) else {
                            return;
                        };
                        let item = s.order.remove(from_idx);
                        let Some(target_idx) = s.order.iter().position(|(id, _)| *id == target)
                        else {
                            s.order.insert(from_idx, item);
                            return;
                        };
                        let insert_at = if after { target_idx + 1 } else { target_idx };
                        s.order.insert(insert_at, item);
                        tx.instant();
                    }),
                }),
                |s: &mut TabApp, i, _| s.chosen = i,
            );
            right_panel_header(false, true, false, tabs)
        })
    }

    // 1. Drag-and-drop reorder shows floating ghost + drop indicator and commits new order.
    let mut rt = rune::Runtime::new(
        TabApp {
            order: vec![
                ("status", "Status"),
                ("files", "Files"),
                ("missions", "Missions"),
            ],
            chosen: 0,
            strip: scroll::TabStripState::with_scroll_key(RIGHT_PANEL_TABS_SCROLL_KEY),
        },
        view,
        (380.0, 60.0),
        rune::Env::new(true, 1.0),
    );
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    let t0 = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("right-panel-tab-status"))
        .unwrap()
        .rect;
    let t2 = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("right-panel-tab-missions"))
        .unwrap()
        .rect;
    let t1_before = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("right-panel-tab-files"))
        .unwrap()
        .rect;
    let start = (t0[0] + t0[2] * 0.5, t0[1] + t0[3] * 0.5);
    let end = (t2[0] + t2[2] - 4.0, start.1);
    rt.pointer_down(start.0, start.1);
    rt.pointer_move(end.0, end.1);
    for _ in 0..12 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        rt.state.strip.is_dragging(),
        "right-panel tab drag must activate"
    );
    let t0_drag = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("right-panel-tab-status"))
        .unwrap()
        .rect;
    let t1_drag = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("right-panel-tab-files"))
        .unwrap()
        .rect;
    assert!(
        t0_drag[0] > t0[0] + 40.0,
        "dragged right-panel tab must follow pointer horizontally (before={t0:?}, drag={t0_drag:?})"
    );
    assert!(
        t1_drag[0] < t1_before[0] - 20.0,
        "crossed right-panel sibling must slide left to open target gap (before={t1_before:?}, drag={t1_drag:?})"
    );
    rt.pointer_up(end.0, end.1);
    for _ in 0..3 {
        rt.frame(1.0 / 60.0);
    }
    let ids: Vec<&str> = rt.state.order.iter().map(|(id, _)| *id).collect();
    assert_eq!(ids, ["files", "missions", "status"]);
    assert!(
        rt.elements()
            .iter()
            .any(|el| el.key.as_deref() == Some("right-panel-tab-status") && el.focused),
        "focus must stay on the moved tab identity rather than position 0"
    );
    // Keyboard Alt+Shift+Left reorders the focused right-panel tab without a mouse.
    rt.key(rune::KeyEvent {
        key: rune::Key::Left,
        mods: rune::Mods {
            alt: true,
            shift: true,
            ..rune::Mods::default()
        },
    });
    for _ in 0..3 {
        rt.frame(1.0 / 60.0);
    }
    let ids_after_key: Vec<&str> = rt.state.order.iter().map(|(id, _)| *id).collect();
    assert_eq!(ids_after_key, ["files", "status", "missions"]);
    assert!(
        rt.elements()
            .iter()
            .any(|el| el.key.as_deref() == Some("right-panel-tab-status") && el.focused),
        "focus must remain on the keyboard-reordered right-panel tab"
    );
    // A slightly jittered click (5 pt, above Rune's 4 pt click slop but below DRAG_THRESHOLD)
    // must still activate the clicked tab rather than doing nothing.
    let missions_rect = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("right-panel-tab-missions"))
        .unwrap()
        .rect;
    let mx = missions_rect[0] + missions_rect[2] * 0.5;
    let my = missions_rect[1] + missions_rect[3] * 0.5;
    rt.pointer_down(mx, my);
    rt.pointer_move(mx + 5.0, my);
    rt.pointer_up(mx + 5.0, my);
    for _ in 0..3 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(
        rt.state.chosen, 2,
        "5pt-jittered click must still activate the target right-panel tab"
    );
    assert!(!rt.state.strip.is_dragging());

    // 2. Narrow right panel overflows horizontally without arrows, places the overlay
    // scrollbar above the tabs inside the existing header space, and scrolls via wheel + thumb.
    let mut narrow = rune::Runtime::new(
        TabApp {
            order: vec![
                ("status", "Status"),
                ("files", "Files"),
                ("missions", "Missions"),
                ("ext-1", "Extension Alpha"),
                ("ext-2", "Extension Beta"),
            ],
            chosen: 0,
            strip: scroll::TabStripState::with_scroll_key(RIGHT_PANEL_TABS_SCROLL_KEY),
        },
        view,
        (220.0, 60.0),
        rune::Env::new(true, 1.0),
    );
    for _ in 0..4 {
        narrow.frame(1.0 / 60.0);
    }
    assert!(narrow.state.strip.has_overflow());
    let first_tab = narrow
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("right-panel-tab-status"))
        .unwrap()
        .rect;
    let vp = narrow
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some(RIGHT_PANEL_TABS_SCROLL_KEY))
        .unwrap()
        .rect;
    narrow.pointer_move(first_tab[0] + 10.0, first_tab[1] + 10.0);
    for _ in 0..20 {
        narrow.frame(1.0 / 60.0);
    }
    let thumb = narrow
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("thumb"))
        .unwrap()
        .rect;
    let tx = thumb[0] + thumb[2] * 0.5;
    let ty = thumb[1] + thumb[3] * 0.5;
    narrow.pointer_move(tx, ty);
    narrow.frame(1.0 / 60.0);
    narrow.pointer_down(tx, ty);
    narrow.pointer_move(tx + 50.0, ty);
    narrow.pointer_up(tx + 50.0, ty);
    for _ in 0..4 {
        narrow.frame(1.0 / 60.0);
    }
    assert!(
        narrow.state.strip.scroll_offset() > 30.0,
        "dragging right-panel top scrollbar thumb must scroll tabs: {}",
        narrow.state.strip.scroll_offset()
    );
    narrow.wheel_event(
        rune::WheelEvent::new(0.0, 200.0).at(vp[0] + vp[2] * 0.5, vp[1] + vp[3] * 0.5),
    );
    for _ in 0..4 {
        narrow.frame(1.0 / 60.0);
    }
    assert!(narrow.state.strip.scroll_offset() <= 0.5);
    narrow.wheel_event(
        rune::WheelEvent::new(0.0, -120.0).at(vp[0] + vp[2] * 0.5, vp[1] + vp[3] * 0.5),
    );
    for _ in 0..4 {
        narrow.frame(1.0 / 60.0);
    }
    assert!(narrow.state.strip.scroll_offset() > 40.0);
}

#[test]
fn panel_tabs_rtl_keyboard_reorder_escape_cancel_and_locked_reorder() {
    struct TabApp {
        order: Vec<(&'static str, &'static str)>,
        chosen: usize,
        rtl: bool,
        can_reorder: bool,
        finger: bool,
        strip: scroll::TabStripState,
    }

    fn view(app: &TabApp, _: &mut rune::Cx<TabApp>) -> El {
        layout::with_appearance(true, || {
            let ids: Vec<&str> = app.order.iter().map(|(id, _)| *id).collect();
            let labels: Vec<&str> = app.order.iter().map(|(_, label)| *label).collect();
            let tabs = panel_tabs_interactive(
                "Right panel",
                &labels,
                app.chosen,
                app.rtl,
                Some(PanelTabsInteraction {
                    state: &app.strip,
                    state_mut: |s: &mut TabApp| &mut s.strip,
                    ids: &ids,
                    can_reorder: app.can_reorder,
                    finger: app.finger,
                    on_move: Rc::new(|s: &mut TabApp, from, target, after, tx| {
                        let Some(from_idx) = s.order.iter().position(|(id, _)| *id == from) else {
                            return;
                        };
                        let item = s.order.remove(from_idx);
                        let Some(target_idx) = s.order.iter().position(|(id, _)| *id == target)
                        else {
                            s.order.insert(from_idx, item);
                            return;
                        };
                        let insert_at = if after { target_idx + 1 } else { target_idx };
                        s.order.insert(insert_at, item);
                        tx.instant();
                    }),
                }),
                |s: &mut TabApp, i, _| s.chosen = i,
            );
            right_panel_header(false, true, false, tabs)
        })
    }

    let mut rt = rune::Runtime::new(
        TabApp {
            order: vec![
                ("status", "Status"),
                ("files", "Files"),
                ("missions", "Missions"),
            ],
            chosen: 0,
            rtl: true,
            can_reorder: true,
            finger: false,
            strip: scroll::TabStripState::with_scroll_key(RIGHT_PANEL_TABS_SCROLL_KEY),
        },
        view,
        (380.0, 60.0),
        rune::Env::new(true, 1.0),
    );
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);

    // Verify WAI-ARIA tablist, tab roles, and posinset/setsize from aria_tab.
    let mirror: Vec<serde_json::Value> = serde_json::from_str(&rt.a11y_json()).unwrap();
    assert!(
        mirror
            .iter()
            .any(|e| e["o"] == "tablist" && e["t"] == "Right panel")
    );
    let tabs: Vec<_> = mirror.iter().filter(|e| e["o"] == "tab").collect();
    assert_eq!(tabs.len(), 3);
    assert!(
        tabs.iter()
            .any(|e| e["t"] == "Status" && e["n"] == serde_json::json!([1, 3]))
    );
    assert!(
        tabs.iter()
            .any(|e| e["t"] == "Files" && e["n"] == serde_json::json!([2, 3]))
    );
    assert!(
        tabs.iter()
            .any(|e| e["t"] == "Missions" && e["n"] == serde_json::json!([3, 3]))
    );

    // In RTL, ArrowLeft advances to the next tab (Files), and Alt+Shift+Left reorders it forward.
    rt.update(|_, tx| tx.focus("right-panel-tab-status", true));
    rt.frame(1.0 / 60.0);
    rt.key(rune::KeyEvent {
        key: rune::Key::Left,
        mods: rune::Mods::default(),
    });
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.chosen, 1);

    let alt_shift = rune::Mods {
        alt: true,
        shift: true,
        ..rune::Mods::default()
    };
    rt.key(rune::KeyEvent {
        key: rune::Key::Left,
        mods: alt_shift,
    });
    rt.frame(1.0 / 60.0);
    let ids: Vec<&str> = rt.state.order.iter().map(|(id, _)| *id).collect();
    assert_eq!(ids, ["status", "missions", "files"]);
    assert!(
        rt.elements()
            .iter()
            .any(|el| el.key.as_deref() == Some("right-panel-tab-files") && el.focused),
        "focus must stay on the RTL keyboard-reordered right-panel tab"
    );

    // Escape cancels an active drag without reordering.
    let start = rt.find("right-panel-tab-files").unwrap();
    let end = rt.find("right-panel-tab-status").unwrap();
    rt.pointer_down(start.0, start.1);
    rt.pointer_move(end.0, end.1);
    rt.frame(1.0 / 60.0);
    assert!(rt.state.strip.is_dragging());
    rt.key(rune::KeyEvent {
        key: rune::Key::Escape,
        mods: rune::Mods::default(),
    });
    rt.frame(1.0 / 60.0);
    assert!(!rt.state.strip.is_dragging());
    rt.pointer_up(end.0, end.1);
    rt.frame(1.0 / 60.0);
    let ids: Vec<&str> = rt.state.order.iter().map(|(id, _)| *id).collect();
    assert_eq!(ids, ["status", "missions", "files"]);

    // With can_reorder = false, both Alt+Shift+Arrow and pointer drag are blocked while arrow selection still works.
    rt.state.can_reorder = false;
    rt.frame(1.0 / 60.0);
    rt.update(|_, tx| tx.focus("right-panel-tab-status", true));
    rt.frame(1.0 / 60.0);
    rt.key(rune::KeyEvent {
        key: rune::Key::Left,
        mods: alt_shift,
    });
    rt.frame(1.0 / 60.0);
    let ids: Vec<&str> = rt.state.order.iter().map(|(id, _)| *id).collect();
    assert_eq!(ids, ["status", "missions", "files"]);
    rt.key(rune::KeyEvent {
        key: rune::Key::Left,
        mods: rune::Mods::default(),
    });
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.chosen, 1);

    // Under a finger, a swipe moves the tab, unless it has tabs to scroll: then a hold does.
    rt.update(|s, _| {
        s.can_reorder = true;
        s.finger = true;
        s.rtl = false;
    });
    for (width, hold, moves) in [
        (500.0, false, true),
        (200.0, false, false),
        (200.0, true, true),
    ] {
        rt.set_viewport((width, 60.0), 1.0);
        for _ in 0..60 {
            rt.frame(1.0 / 60.0);
        }
        let (first, second) = (rt.state.order[0].0, rt.state.order[1].0);
        let start = rt.find(&format!("right-panel-tab-{first}")).unwrap();
        let end = rt.find(&format!("right-panel-tab-{second}")).unwrap();
        let time = rt.clock();
        rt.touch(1, rune::TouchPhase::Started, start.0, start.1, time);
        if hold {
            rt.frame(0.6);
        }
        for x in [start.0 + 10.0, start.0 + 30.0, end.0 + 20.0] {
            let time = rt.clock();
            rt.touch(1, rune::TouchPhase::Moved, x, start.1, time);
            rt.frame(1.0 / 60.0);
        }
        let time = rt.clock();
        rt.touch(1, rune::TouchPhase::Ended, end.0 + 20.0, start.1, time);
        rt.frame(1.0 / 60.0);
        assert_eq!(
            rt.state.order[1].0 == first,
            moves,
            "width {width}, hold {hold}: {start:?} to {end:?}, {:?}",
            rt.state.order
        );
    }
}
