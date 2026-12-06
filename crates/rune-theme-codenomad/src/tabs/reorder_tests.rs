use super::{
    ProjectTab, Status, StripInteraction,
    scroll::{self, TabStripState},
    strip_interactive,
};
use crate::{catalogue, layout};
use rune::{Cx, El, Env, Key, KeyEvent, Mods, Runtime, WheelEvent};
use std::rc::Rc;

struct StripApp {
    tabs: Vec<(String, String)>,
    active: String,
    closed: Vec<String>,
    new_count: usize,
    locale: &'static str,
    touch: bool,
    dark: bool,
    strip: TabStripState,
}

impl StripApp {
    fn new(locale: &'static str, dark: bool, count: usize) -> Self {
        let tabs = (0..count)
            .map(|i| (format!("tab-{i}"), format!("Project Alpha {i:02}")))
            .collect();
        Self {
            tabs,
            active: "tab-0".into(),
            closed: Vec::new(),
            new_count: 0,
            locale,
            touch: false,
            dark,
            strip: TabStripState::new(),
        }
    }

    fn order(&self) -> Vec<&str> {
        self.tabs.iter().map(|(id, _)| id.as_str()).collect()
    }
}

fn view(s: &StripApp, cx: &mut Cx<StripApp>) -> El {
    layout::render_with_dark(cx, s.dark, |_| {
        let descriptors: Vec<ProjectTab<'_>> = s
            .tabs
            .iter()
            .map(|(id, title)| ProjectTab {
                id: id.as_str(),
                title: title.as_str(),
                help: None,
                blank: false,
                status: Some(Status::Idle),
                closable: true,
                temporary: false,
            })
            .collect();
        let word = |key| catalogue::message(s.locale, key).expect("generated tab catalogue key");
        rune::col().w_full().h_full().child(strip_interactive(
            s.touch,
            s.locale,
            &descriptors,
            Some(s.active.as_str()),
            word("instanceTabs.new.title"),
            word("instanceTab.actions.close.ariaLabel"),
            false,
            StripInteraction {
                on_tab_context: None,
                on_new_context: None,
                state: &s.strip,
                state_mut: |s: &mut StripApp| &mut s.strip,
                wake: None,
                can_reorder: !s.touch && descriptors.len() > 1,
                on_move: Rc::new(|s: &mut StripApp, from, target, after, tx| {
                    let Some(from_idx) = s.tabs.iter().position(|(id, _)| id == from) else {
                        return;
                    };
                    let moved = s.tabs.remove(from_idx);
                    let Some(target_idx) = s.tabs.iter().position(|(id, _)| id == target) else {
                        s.tabs.insert(from_idx, moved);
                        return;
                    };
                    let insert_at = if after { target_idx + 1 } else { target_idx };
                    s.tabs.insert(insert_at, moved);
                    tx.scroll_into_view_in(scroll::SCROLL_KEY, format!("t-{from}"));
                }),
            },
            |s: &mut StripApp, id, _| s.active = id.to_owned(),
            |s: &mut StripApp, id, _| s.closed.push(id.to_owned()),
            |s: &mut StripApp, _| s.new_count += 1,
            [],
        ))
    })
}

fn runtime(app: StripApp, width: f32) -> Runtime<StripApp> {
    let dark = app.dark;
    let mut rt = Runtime::new(app, view, (width, 120.0), Env::new(dark, 1.0));
    rt.poll = Some(|s, _, tx| s.strip.poll_scroll(tx));
    rt.frame(0.0);
    for _ in 0..6 {
        rt.frame(1.0 / 60.0);
    }
    rt
}

fn center(rt: &Runtime<StripApp>, key: &str) -> (f32, f32) {
    let el = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("missing element {key}"));
    (el.rect[0] + el.rect[2] * 0.5, el.rect[1] + el.rect[3] * 0.5)
}

fn rect(rt: &Runtime<StripApp>, key: &str) -> [f32; 4] {
    rt.elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("missing element {key}"))
        .rect
}

fn has_key(rt: &Runtime<StripApp>, key: &str) -> bool {
    rt.elements().iter().any(|e| e.key.as_deref() == Some(key))
}

fn tap(rt: &mut Runtime<StripApp>, point: (f32, f32)) {
    rt.pointer_down(point.0, point.1);
    rt.pointer_up(point.0, point.1);
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
}

#[test]
fn overflow_uses_overlay_scrollbar_without_arrows_or_top_margin() {
    // 2 tabs fit comfortably in 800px: no overflow and no arrow buttons.
    let fit = runtime(StripApp::new("en", false, 2), 800.0);
    assert!(!fit.state.strip.has_overflow());
    assert!(!has_key(&fit, "project-tabs-scroll-prev"));
    assert!(!has_key(&fit, "project-tabs-scroll-next"));
    let bar = rect(&fit, "project-tabs");
    let tab = rect(&fit, "occurrence-tab-0");
    assert!(
        tab[1] <= 1.0,
        "desktop project tabs must sit flush at top without reserved scrollbar lane (bar={bar:?}, tab={tab:?})"
    );

    // 8 tabs overflow 420px: scrollable horizontally without mounting chevron buttons.
    let rt = runtime(StripApp::new("en", true, 8), 420.0);
    assert!(!has_key(&rt, "project-tabs-scroll-prev"));
    assert!(!has_key(&rt, "project-tabs-scroll-next"));
    assert!(rt.state.strip.has_overflow());
    assert!(rt.state.strip.scroll_max() > 50.0);
}

#[test]
fn vertical_wheel_scrolls_overflowing_tab_strip_horizontally() {
    let mut rt = runtime(StripApp::new("en", false, 8), 420.0);
    let vp = rect(&rt, scroll::SCROLL_KEY);
    let mid = (vp[0] + vp[2] * 0.5, vp[1] + vp[3] * 0.5);
    assert_eq!(rt.state.strip.scroll_offset(), 0.0);

    // Vertical wheel down (negative dy in Rune) scrolls toward inline-end.
    rt.wheel_event(WheelEvent::new(0.0, -140.0).at(mid.0, mid.1));
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        rt.state.strip.scroll_offset() > 100.0,
        "vertical wheel down must advance horizontal offset: {}",
        rt.state.strip.scroll_offset()
    );

    // Vertical wheel up (positive dy) scrolls back toward 0.
    rt.wheel_event(WheelEvent::new(0.0, 200.0).at(mid.0, mid.1));
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    assert!(rt.state.strip.scroll_offset() <= 0.5);
}

#[test]
fn drag_reorder_moves_left_to_right_and_right_to_left_without_breaking_click_or_close() {
    let mut rt = runtime(StripApp::new("en", false, 3), 800.0);
    assert_eq!(rt.state.order(), ["tab-0", "tab-1", "tab-2"]);
    assert_eq!(rt.state.active, "tab-0");

    // 1. Sub-threshold jitter (< 6px) acts as a normal click and does NOT reorder.
    let b = center(&rt, "t-tab-1");
    rt.pointer_down(b.0, b.1);
    rt.pointer_move(b.0 + 3.0, b.1);
    rt.frame(1.0 / 60.0);
    assert!(!has_key(&rt, scroll::DROP_INDICATOR_KEY));
    assert!(!has_key(&rt, scroll::DRAG_GHOST_KEY));
    rt.pointer_up(b.0 + 3.0, b.1);
    rt.frame(1.0 / 60.0);
    assert_eq!(
        rt.state.active, "tab-1",
        "sub-threshold tap must select tab"
    );
    assert_eq!(rt.state.order(), ["tab-0", "tab-1", "tab-2"]);

    // 2. Drag inactive tab-0 right past tab-2: both drop indicator and floating drag ghost mount,
    //    order becomes [tab-1, tab-2, tab-0], and active tab stays tab-1.
    let a = center(&rt, "t-tab-0");
    let c_rect = rect(&rt, "occurrence-tab-2");
    let drop_after_c = (c_rect[0] + c_rect[2] - 4.0, a.1);
    rt.pointer_down(a.0, a.1);
    rt.pointer_move(drop_after_c.0, drop_after_c.1);
    rt.frame(1.0 / 60.0);
    let indicator_idx = rt
        .elements()
        .iter()
        .position(|e| e.key.as_deref() == Some(scroll::DROP_INDICATOR_KEY))
        .expect("drop indicator must mount while dragging over a valid slot");
    let ghost_idx = rt
        .elements()
        .iter()
        .position(|e| e.key.as_deref() == Some(scroll::DRAG_GHOST_KEY))
        .expect("floating drag ghost must follow the pointer during drag");
    assert!(
        indicator_idx > ghost_idx,
        "drop indicator must paint above drag ghost (indicator={indicator_idx}, ghost={ghost_idx})"
    );
    rt.pointer_up(drop_after_c.0, drop_after_c.1);
    for _ in 0..3 {
        rt.frame(1.0 / 60.0);
    }
    assert!(!has_key(&rt, scroll::DROP_INDICATOR_KEY));
    assert!(!has_key(&rt, scroll::DRAG_GHOST_KEY));
    assert_eq!(rt.state.order(), ["tab-1", "tab-2", "tab-0"]);
    assert_eq!(
        rt.state.active, "tab-1",
        "reordering an inactive tab preserves the active tab"
    );

    // 3. Drag tab-0 back from right to left before tab-1: order becomes [tab-0, tab-1, tab-2].
    let a2 = center(&rt, "t-tab-0");
    let b_rect = rect(&rt, "occurrence-tab-1");
    let drop_before_b = (b_rect[0] + 4.0, a2.1);
    rt.pointer_down(a2.0, a2.1);
    rt.pointer_move(drop_before_b.0, drop_before_b.1);
    rt.frame(1.0 / 60.0);
    assert!(has_key(&rt, scroll::DROP_INDICATOR_KEY));
    assert!(has_key(&rt, scroll::DRAG_GHOST_KEY));
    rt.pointer_up(drop_before_b.0, drop_before_b.1);
    for _ in 0..3 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(rt.state.order(), ["tab-0", "tab-1", "tab-2"]);

    // 4. Dragging over the trailing New Project button clears the indicator and does not reorder.
    let before_new_drop: Vec<String> = rt.state.order().into_iter().map(str::to_owned).collect();
    let new_pt = center(&rt, "project-tabs-new");
    let first_pt = center(&rt, "t-tab-0");
    rt.pointer_down(first_pt.0, first_pt.1);
    rt.pointer_move(new_pt.0, new_pt.1);
    rt.frame(1.0 / 60.0);
    assert!(
        !has_key(&rt, scroll::DROP_INDICATOR_KEY),
        "drop indicator must clear when pointer moves onto the New Project button"
    );
    rt.pointer_up(new_pt.0, new_pt.1);
    for _ in 0..3 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(
        rt.state.order(),
        before_new_drop,
        "releasing on the New Project button must not reorder tabs"
    );

    // 5. Pressing/dragging on close button c-tab-2 closes without triggering reorder.
    let close_pt = center(&rt, "c-tab-2");
    tap(&mut rt, close_pt);
    assert_eq!(rt.state.closed, ["tab-2"]);
    assert_eq!(rt.state.order(), ["tab-0", "tab-1", "tab-2"]);
}

#[test]
fn rtl_overflow_scroll_and_drag_reorder_work_in_dark_and_light() {
    for dark in [false, true] {
        // Overflow in Hebrew RTL scrolls smoothly with wheel and has no chevron buttons.
        let mut rt = runtime(StripApp::new("he", dark, 8), 420.0);
        assert!(rt.state.strip.has_overflow());
        let vp = rect(&rt, scroll::SCROLL_KEY);
        let mid = (vp[0] + vp[2] * 0.5, vp[1] + vp[3] * 0.5);
        rt.wheel_event(WheelEvent::new(0.0, -140.0).at(mid.0, mid.1));
        for _ in 0..4 {
            rt.frame(1.0 / 60.0);
        }
        assert!(rt.state.strip.scroll_offset() > 50.0);

        // Drag-reorder in RTL: tab-0 is rightmost, tab-2 is leftmost; dragging tab-0 leftward past tab-2 moves it to end.
        let mut rtl_drag = runtime(StripApp::new("he", dark, 3), 800.0);
        let r0 = rect(&rtl_drag, "occurrence-tab-0");
        let r2 = rect(&rtl_drag, "occurrence-tab-2");
        assert!(r0[0] > r2[0], "RTL tab-0 must sit to the right of tab-2");
        let start = center(&rtl_drag, "t-tab-0");
        let end = (r2[0] + 4.0, start.1);
        rtl_drag.pointer_down(start.0, start.1);
        rtl_drag.pointer_move(end.0, end.1);
        rtl_drag.frame(1.0 / 60.0);
        assert!(has_key(&rtl_drag, scroll::DROP_INDICATOR_KEY));
        assert!(has_key(&rtl_drag, scroll::DRAG_GHOST_KEY));
        let ghost_left_rect = rect(&rtl_drag, scroll::DRAG_GHOST_KEY);
        // Move back toward the right edge and verify the RTL ghost tracks the pointer physically (not mirrored).
        let right_x = r0[0] + r0[2] - 8.0;
        rtl_drag.pointer_move(right_x, start.1);
        rtl_drag.frame(1.0 / 60.0);
        let ghost_right_rect = rect(&rtl_drag, scroll::DRAG_GHOST_KEY);
        assert!(
            ghost_right_rect[0] > ghost_left_rect[0] + 40.0,
            "RTL drag ghost must move right when pointer moves right (left={:?}, right={:?})",
            ghost_left_rect,
            ghost_right_rect
        );
        // Return to the left drop slot and release to commit reorder.
        rtl_drag.pointer_move(end.0, end.1);
        rtl_drag.frame(1.0 / 60.0);
        rtl_drag.pointer_up(end.0, end.1);
        for _ in 0..3 {
            rtl_drag.frame(1.0 / 60.0);
        }
        assert_eq!(rtl_drag.state.order(), ["tab-1", "tab-2", "tab-0"]);

        // Dragging past a valid slot then releasing outside the tab bar clears the indicator and does not reorder.
        let before_abort: Vec<String> = rtl_drag
            .state
            .order()
            .into_iter()
            .map(str::to_owned)
            .collect();
        let a_pt = center(&rtl_drag, "t-tab-1");
        let c_rect = rect(&rtl_drag, "occurrence-tab-0");
        rtl_drag.pointer_down(a_pt.0, a_pt.1);
        rtl_drag.pointer_move(c_rect[0] + 4.0, a_pt.1);
        rtl_drag.frame(1.0 / 60.0);
        assert!(has_key(&rtl_drag, scroll::DROP_INDICATOR_KEY));
        // Move pointer below the tab bar into the body area.
        rtl_drag.pointer_move(c_rect[0] + 4.0, a_pt.1 + 60.0);
        rtl_drag.frame(1.0 / 60.0);
        assert!(
            !has_key(&rtl_drag, scroll::DROP_INDICATOR_KEY),
            "drop indicator must clear when pointer leaves the tab bar"
        );
        rtl_drag.pointer_up(c_rect[0] + 4.0, a_pt.1 + 60.0);
        for _ in 0..3 {
            rtl_drag.frame(1.0 / 60.0);
        }
        assert_eq!(
            rtl_drag.state.order(),
            before_abort,
            "releasing outside the tab strip must not commit a reorder"
        );
    }
}

#[test]
fn keyboard_alt_shift_arrows_reorder_tabs_in_ltr_and_rtl() {
    let mut mods = Mods::default();
    mods.alt = true;
    mods.shift = true;

    // LTR: Alt+Shift+Right moves tab-0 forward.
    let mut ltr = runtime(StripApp::new("en", false, 3), 800.0);
    ltr.update(|_, tx| tx.focus("t-tab-0", true));
    ltr.frame(1.0 / 60.0);
    ltr.key(KeyEvent {
        key: Key::Right,
        mods,
    });
    ltr.frame(1.0 / 60.0);
    assert_eq!(ltr.state.order(), ["tab-1", "tab-0", "tab-2"]);

    // RTL: Alt+Shift+Left moves tab-0 forward (toward inline-end).
    let mut rtl = runtime(StripApp::new("he", true, 3), 800.0);
    rtl.update(|_, tx| tx.focus("t-tab-0", true));
    rtl.frame(1.0 / 60.0);
    rtl.key(KeyEvent {
        key: Key::Left,
        mods,
    });
    rtl.frame(1.0 / 60.0);
    assert_eq!(rtl.state.order(), ["tab-1", "tab-0", "tab-2"]);
}

#[test]
fn wheel_scroll_mid_drag_refreshes_drop_indicator_in_ltr_and_rtl() {
    for (locale, nudge_dx) in [("en", 8.0_f32), ("he", -8.0_f32)] {
        let mut rt = runtime(StripApp::new(locale, true, 12), 420.0);
        assert!(
            rt.state.strip.has_overflow(),
            "{locale} strip must overflow"
        );
        let start = center(&rt, "t-tab-0");
        let hold = (start.0 + nudge_dx, start.1);
        rt.pointer_down(start.0, start.1);
        rt.pointer_move(hold.0, hold.1);
        rt.frame(1.0 / 60.0);
        assert!(
            has_key(&rt, scroll::DRAG_GHOST_KEY),
            "{locale}: drag must be active after crossing threshold"
        );
        assert!(
            !has_key(&rt, scroll::DROP_INDICATOR_KEY),
            "{locale}: over origin tab before wheel, drop indicator must be absent"
        );
        // Wheel-scroll the overflowing strip without moving the pointer.
        rt.wheel_event(WheelEvent::new(0.0, -240.0).at(hold.0, hold.1));
        for _ in 0..6 {
            rt.frame(1.0 / 60.0);
        }
        assert!(
            rt.state.strip.scroll_offset() > 100.0,
            "{locale}: wheel must scroll strip during drag"
        );
        assert!(
            has_key(&rt, scroll::DROP_INDICATOR_KEY),
            "{locale}: wheel scroll mid-drag must mount the drop indicator without pointer_move"
        );
        rt.pointer_up(hold.0, hold.1);
        for _ in 0..3 {
            rt.frame(1.0 / 60.0);
        }
        assert_ne!(
            rt.state.order()[0],
            "tab-0",
            "{locale}: releasing after mid-drag wheel must commit the announced reorder"
        );
    }
}

#[test]
fn holding_pointer_near_overflow_edge_keeps_autoscrolling_in_ltr_and_rtl() {
    for locale in ["en", "he"] {
        let rtl = locale == "he";
        let mut rt = runtime(StripApp::new(locale, true, 12), 420.0);
        assert!(
            rt.state.strip.has_overflow(),
            "{locale} strip must overflow"
        );
        let vp = rect(&rt, scroll::SCROLL_KEY);
        let start = center(&rt, "t-tab-0");
        let edge_x = if rtl {
            vp[0] + 10.0
        } else {
            vp[0] + vp[2] - 10.0
        };
        rt.pointer_down(start.0, start.1);
        rt.pointer_move(edge_x, start.1);
        // Keep the pointer completely stationary at the overflow edge across frames.
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
        assert!(
            rt.state.strip.scroll_offset() > 160.0,
            "{locale}: holding pointer stationary at edge must keep auto-scrolling past 16pt (got {})",
            rt.state.strip.scroll_offset()
        );
        assert!(
            has_key(&rt, scroll::DROP_INDICATOR_KEY),
            "{locale}: drop indicator must remain visible after continuous edge auto-scroll"
        );
        rt.pointer_up(edge_x, start.1);
        for _ in 0..3 {
            rt.frame(1.0 / 60.0);
        }
        let new_pos = rt
            .state
            .order()
            .iter()
            .position(|id| *id == "tab-0")
            .unwrap();
        assert!(
            new_pos >= 4,
            "{locale}: releasing after edge auto-scroll must drop tab-0 beyond initially visible slots (pos={new_pos})"
        );
    }
}
