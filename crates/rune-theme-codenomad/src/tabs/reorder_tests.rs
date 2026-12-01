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
        strip_interactive(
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
        )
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
fn overflow_mounts_scroll_buttons_and_clicking_steps_across_both_edges() {
    // 2 tabs fit comfortably in 800px: no scroll buttons.
    let fit = runtime(StripApp::new("en", false, 2), 800.0);
    assert!(!has_key(&fit, scroll::SCROLL_PREV_KEY));
    assert!(!has_key(&fit, scroll::SCROLL_NEXT_KEY));

    // 8 tabs overflow 420px: only trailing scroll button appears at offset 0.
    let mut rt = runtime(StripApp::new("en", true, 8), 420.0);
    assert!(
        !has_key(&rt, scroll::SCROLL_PREV_KEY),
        "start chevron must stay hidden at offset 0"
    );
    assert!(
        has_key(&rt, scroll::SCROLL_NEXT_KEY),
        "end chevron must appear when tabs overflow"
    );
    assert!(rt.state.strip.scroll_max() > 50.0);

    // Click end chevron: scrolls right and mounts start chevron.
    let next_pt = center(&rt, scroll::SCROLL_NEXT_KEY);
    tap(&mut rt, next_pt);
    assert!(
        rt.state.strip.scroll_offset() > 50.0,
        "offset must advance: {}",
        rt.state.strip.scroll_offset()
    );
    assert!(
        has_key(&rt, scroll::SCROLL_PREV_KEY),
        "start chevron must mount after scrolling past 0"
    );

    // Click end chevron until reaching max scroll: end chevron disappears.
    for _ in 0..10 {
        if !has_key(&rt, scroll::SCROLL_NEXT_KEY) {
            break;
        }
        let pt = center(&rt, scroll::SCROLL_NEXT_KEY);
        tap(&mut rt, pt);
    }
    assert!(
        !has_key(&rt, scroll::SCROLL_NEXT_KEY),
        "end chevron must hide at max scroll (offset={}, max={})",
        rt.state.strip.scroll_offset(),
        rt.state.strip.scroll_max()
    );
    assert!(has_key(&rt, scroll::SCROLL_PREV_KEY));

    // Click start chevron until returning to 0: start chevron hides and end chevron returns.
    for _ in 0..10 {
        if !has_key(&rt, scroll::SCROLL_PREV_KEY) {
            break;
        }
        let pt = center(&rt, scroll::SCROLL_PREV_KEY);
        tap(&mut rt, pt);
    }
    assert!(
        !has_key(&rt, scroll::SCROLL_PREV_KEY),
        "start chevron must hide back at 0"
    );
    assert!(has_key(&rt, scroll::SCROLL_NEXT_KEY));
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
    assert!(has_key(&rt, scroll::SCROLL_PREV_KEY));

    // Vertical wheel up (positive dy) scrolls back toward 0.
    rt.wheel_event(WheelEvent::new(0.0, 200.0).at(mid.0, mid.1));
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    assert!(rt.state.strip.scroll_offset() <= 0.5);
    assert!(!has_key(&rt, scroll::SCROLL_PREV_KEY));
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
    rt.pointer_up(b.0 + 3.0, b.1);
    rt.frame(1.0 / 60.0);
    assert_eq!(
        rt.state.active, "tab-1",
        "sub-threshold tap must select tab"
    );
    assert_eq!(rt.state.order(), ["tab-0", "tab-1", "tab-2"]);

    // 2. Drag inactive tab-0 right past tab-2: drop indicator mounts, order becomes [tab-1, tab-2, tab-0],
    //    and active tab stays tab-1.
    let a = center(&rt, "t-tab-0");
    let c_rect = rect(&rt, "occurrence-tab-2");
    let drop_after_c = (c_rect[0] + c_rect[2] - 4.0, a.1);
    rt.pointer_down(a.0, a.1);
    rt.pointer_move(drop_after_c.0, drop_after_c.1);
    rt.frame(1.0 / 60.0);
    assert!(
        has_key(&rt, scroll::DROP_INDICATOR_KEY),
        "drop indicator must mount while dragging over a valid slot"
    );
    rt.pointer_up(drop_after_c.0, drop_after_c.1);
    for _ in 0..3 {
        rt.frame(1.0 / 60.0);
    }
    assert!(!has_key(&rt, scroll::DROP_INDICATOR_KEY));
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
    rt.pointer_up(drop_before_b.0, drop_before_b.1);
    for _ in 0..3 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(rt.state.order(), ["tab-0", "tab-1", "tab-2"]);

    // 4. Pressing/dragging on close button c-tab-2 closes without triggering reorder.
    let close_pt = center(&rt, "c-tab-2");
    tap(&mut rt, close_pt);
    assert_eq!(rt.state.closed, ["tab-2"]);
    assert_eq!(rt.state.order(), ["tab-0", "tab-1", "tab-2"]);
}

#[test]
fn rtl_overflow_scroll_and_drag_reorder_work_in_dark_and_light() {
    for dark in [false, true] {
        // Overflow + chevrons in Hebrew RTL: trailing button is visually on the left.
        let mut rt = runtime(StripApp::new("he", dark, 8), 420.0);
        assert!(has_key(&rt, scroll::SCROLL_NEXT_KEY));
        assert!(!has_key(&rt, scroll::SCROLL_PREV_KEY));
        let next_rect = rect(&rt, scroll::SCROLL_NEXT_KEY);
        let scroll_rect = rect(&rt, scroll::SCROLL_KEY);
        assert!(
            next_rect[0] < scroll_rect[0],
            "in RTL, trailing scroll-next chevron must sit on the visual left (dark={dark})"
        );

        let next_pt = (
            next_rect[0] + next_rect[2] * 0.5,
            next_rect[1] + next_rect[3] * 0.5,
        );
        tap(&mut rt, next_pt);
        assert!(rt.state.strip.scroll_offset() > 50.0);
        assert!(has_key(&rt, scroll::SCROLL_PREV_KEY));
        let prev_rect = rect(&rt, scroll::SCROLL_PREV_KEY);
        let scroll_rect_after = rect(&rt, scroll::SCROLL_KEY);
        assert!(
            prev_rect[0] >= scroll_rect_after[0] + scroll_rect_after[2] - 1.0,
            "in RTL, leading scroll-prev chevron must sit on the visual right (dark={dark}, prev={prev_rect:?}, scroll={scroll_rect_after:?})"
        );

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
        rtl_drag.pointer_up(end.0, end.1);
        for _ in 0..3 {
            rtl_drag.frame(1.0 / 60.0);
        }
        assert_eq!(rtl_drag.state.order(), ["tab-1", "tab-2", "tab-0"]);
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
