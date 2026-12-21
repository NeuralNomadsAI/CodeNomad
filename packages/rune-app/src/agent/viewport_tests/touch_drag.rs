use super::{element_rect, resize, seed_passages, settle, state, visible};
use crate::{agent_api::Permission, view};
use rune::{Env, Runtime, TouchPhase, edit::TextEdit};

#[test]
fn ultra_short_touch_drag_reaches_permission_and_shallow_height_only_resize_never_drifts() {
    ultra_short_touch_drag_cases_1_to_5();
    ultra_short_touch_drag_cases_6_to_9();
    super::touch_drag_followups::ultra_short_touch_drag_cases_10_to_13();
    super::touch_drag_followups::ultra_short_touch_drag_cases_14_to_17();
}

fn ultra_short_touch_drag_cases_1_to_5() {
    // 1. Touch drag at 720x160 CSS px (stack <= 64px) reaches permission actions via exposed chrome strip.
    let mut s = state();
    seed_passages(&mut s, 36);
    let ui = s.agent.as_mut().unwrap();
    ui.selected = "perm-1".into();
    ui.permissions.push(Permission {
        session_id: String::new(),
        tool: None,
        diff: None,
        id: "perm-1".into(),
        action: "edit".into(),
        resources: (0..12).map(|i| format!("/synthetic/file-{i}.rs")).collect(),
        message: "Approve synthetic edit".into(),
        supported: true,
        save: vec!["*".into()],
        can_save: true,
        detail: None,
        review_v2: false,
    });
    ui.reasons.insert("perm-1".into(), TextEdit::new(""));
    let mut rt = Runtime::new(s, view, (720.0, 320.0), Env::new(false, 1.0));
    settle(&mut rt);
    // Size the window so session-stack is 56px tall (equivalent to 720x160 CSS px on web).
    let chrome_h = 320.0 - element_rect(&rt, "session-stack")[3];
    resize(&mut rt, (720.0, chrome_h + 56.0));
    let stack = element_rect(&rt, "session-stack");
    let history = element_rect(&rt, "history");
    assert!(
        stack[3] <= 64.0 && stack[3] >= 54.0,
        "expected ultra-short stack ~56px (<= 64px), got {stack:?}"
    );
    let top_strip = (history[1] - stack[1]).max(0.0);
    let bottom_strip = (stack[1] + stack[3] - (history[1] + history[3])).max(0.0);
    assert!(
        history[3] > 0.0 && top_strip + bottom_strip >= 24.0,
        "history must leave a touch-draggable chrome strip in session-stack: stack={stack:?}, history={history:?}, top_strip={top_strip}, bottom_strip={bottom_strip}"
    );
    // A real touch drag starting on the exposed non-scrollable chrome strip (top controls or
    // agent-panel top padding strip above inner pending-content) must scroll session-stack down to reject.
    let start_x = stack[0] + stack[2] * 0.5;
    let start_y = if top_strip >= 12.0 {
        stack[1] + (top_strip * 0.5).max(6.0)
    } else {
        let pending_top = element_rect(&rt, "pending-content-perm-1")[1];
        let strip_top = history[1] + history[3];
        if pending_top > strip_top + 2.0 {
            (strip_top + pending_top) * 0.5
        } else {
            stack[1] + stack[3] - 6.0
        }
    };
    assert!(start_y < history[1] || start_y > history[1] + history[3]);
    let mut t = 1.0;
    let mut reached_reject = false;
    rt.touch(1, TouchPhase::Started, start_x, start_y, t);
    rt.frame(1.0 / 60.0);
    for step in 1..=20 {
        t += 0.016;
        rt.touch(
            1,
            TouchPhase::Moved,
            start_x,
            start_y - step as f32 * 8.0,
            t,
        );
        rt.frame(1.0 / 60.0);
        if rt.elements().iter().any(|n| {
            n.key.as_deref() == Some("reject") && n.visible[3] >= n.rect[3].min(20.0) - 0.5
        }) {
            // Pause >= FLING_HOLD (0.1s) before lifting so the controlled pan settles on reject.
            t += 0.15;
            rt.touch(
                1,
                TouchPhase::Ended,
                start_x,
                start_y - step as f32 * 8.0,
                t,
            );
            settle(&mut rt);
            reached_reject = rt.elements().iter().any(|n| {
                n.key.as_deref() == Some("reject") && n.visible[3] >= n.rect[3].min(20.0) - 0.5
            });
            break;
        }
    }
    assert!(
        reached_reject,
        "real touch drag from exposed chrome strip must scroll session-stack to permission actions at 56px stack"
    );

    // 2. Shallow (< 24px visible) anchor near tail must not drift on height-only clamped grow/shrink.
    let mut s = state();
    seed_passages(&mut s, 36);
    let mut rt = Runtime::new(s, view, (390.0, 420.0), Env::new(false, 1.0));
    settle(&mut rt);
    rt.update(|_, tx| {
        tx.scroll_key_to("passage-28", 0.0);
        tx.instant();
    });
    settle(&mut rt);
    let row_h = element_rect(&rt, "passage-28")[3];
    let shallow_offset = -(row_h - 8.0);
    rt.update(move |_, tx| {
        tx.scroll_key_to("passage-28", shallow_offset);
        tx.instant();
    });
    settle(&mut rt);
    let before_offset = element_rect(&rt, "passage-28")[1] - element_rect(&rt, "history")[1];
    assert!((before_offset - shallow_offset).abs() <= 2.0);
    resize(&mut rt, (390.0, 844.0));
    resize(&mut rt, (390.0, 420.0));
    let after_offset = element_rect(&rt, "passage-28")[1] - element_rect(&rt, "history")[1];
    assert!(
        (after_offset - before_offset).abs() <= 2.0,
        "shallow non-rotated anchor must not drift across clamped height-only round-trip: {before_offset} -> {after_offset}"
    );

    // 3. Reconnecting / switching chat without unmounting history preserves first-resize anchor restore.
    rt.update(|s, _| {
        s.renew_scope();
        s.revision += 1;
    });
    settle(&mut rt);
    resize(&mut rt, (390.0, 844.0));
    resize(&mut rt, (390.0, 420.0));
    let reconnect_after = element_rect(&rt, "passage-28")[1] - element_rect(&rt, "history")[1];
    assert!(
        (reconnect_after - before_offset).abs() <= 2.0,
        "first resize after same-session scope renewal must still preserve anchor: {before_offset} -> {reconnect_after}"
    );

    // 4. Focused composer without interruption auto-scrolls into view when stack shrinks to 56px
    // without calling reveal("composer").
    let mut s = state();
    seed_passages(&mut s, 24);
    let mut rt = Runtime::new(s, view, (760.0, 360.0), Env::new(false, 1.0));
    settle(&mut rt);
    let (cx, cy) = rt.find("composer").unwrap();
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    settle(&mut rt);
    assert!(rt.state.draft.focused);
    let chrome_h = 360.0 - element_rect(&rt, "session-stack")[3];
    resize(&mut rt, (720.0, chrome_h + 56.0));
    assert!(rt.state.draft.focused);
    visible(&rt, "composer");

    // 5. Rotating a very tall paragraph (> 1000px) scrolled near its tail rescues it even when
    // the old negative offset would fall outside virtualization overscan.
    let mut s = state();
    seed_passages(&mut s, 10);
    s.messages.push(
        crate::Message {
            usage: None,
            id: "huge-anchor".into(),
            role: "assistant".into(),
            completed: true,
            body: "Very long wrapping paragraph to force virtualization eviction on rotation. "
                .repeat(48),
            parts: vec![],
        }
        .into(),
    );
    for i in 10..60 {
        s.messages.push(
            crate::Message {
                usage: None,
                id: format!("huge-tail-{i:02}"),
                role: "assistant".into(),
                completed: true,
                body: format!("Trailing passage {i} below the very long paragraph."),
                parts: vec![],
            }
            .into(),
        );
    }
    let mut rt = Runtime::new(s, view, (320.0, 720.0), Env::new(false, 1.0));
    settle(&mut rt);
    rt.update(|_, tx| {
        tx.scroll_key_to("huge-anchor", 0.0);
        tx.instant();
    });
    settle(&mut rt);
    let narrow = element_rect(&rt, "huge-anchor");
    assert!(
        narrow[3] > 900.0,
        "expected > 900px paragraph in 320px portrait, got {}",
        narrow[3]
    );
    let deep_offset = -(narrow[3] - 30.0);
    rt.update(move |_, tx| {
        tx.scroll_key_to("huge-anchor", deep_offset);
        tx.instant();
    });
    settle(&mut rt);
    resize(&mut rt, (844.0, 390.0));
    let history = element_rect(&rt, "history");
    let wide = element_rect(&rt, "huge-anchor");
    assert!(
        wide[1] < history[1] && ((wide[1] + wide[3]) - (history[1] + 24.0)).abs() <= 4.0,
        "rotation rescue must clamp shortened huge-anchor near 24px visible (not offset 0): wide={wide:?}, history={history:?}"
    );
}

fn ultra_short_touch_drag_cases_6_to_9() {
    // 6. First scroll gesture after a height-only resize (390x844 -> 390x514) must not snap back.
    let mut s = state();
    seed_passages(&mut s, 36);
    let mut rt = Runtime::new(s, view, (390.0, 844.0), Env::new(false, 1.0));
    settle(&mut rt);
    rt.update(|_, tx| {
        tx.scroll_key_to("passage-12", -12.0);
        tx.instant();
    });
    settle(&mut rt);
    resize(&mut rt, (390.0, 514.0));
    let hist = element_rect(&rt, "history");
    let before_p14 = element_rect(&rt, "passage-14")[1] - hist[1];
    assert!(before_p14 > 20.0);
    // Scroll down in one wheel gesture to bring passage-14 to the top without reaching bottom.
    rt.wheel(
        hist[0] + hist[2] * 0.5,
        hist[1] + hist[3] * 0.5,
        -(before_p14 + 4.0),
    );
    settle(&mut rt);
    let after_p14 = element_rect(&rt, "passage-14")[1] - element_rect(&rt, "history")[1];
    assert!(
        after_p14 < 12.0,
        "first scroll after height-only resize must advance to passage-14 without snapping back: {before_p14} -> {after_p14}"
    );

    // 7. Rotating a very tall paragraph whose shortened offset both leaves overscan AND clamps at bottom
    // still rescues huge-anchor into view instead of staying stuck at the tail.
    let mut s = state();
    seed_passages(&mut s, 6);
    s.messages.push(
        crate::Message {
            usage: None,
            id: "huge-bottom".into(),
            role: "assistant".into(),
            completed: true,
            body: "Very long wrapping paragraph to force bottom clamp and overscan eviction on rotation. "
                .repeat(96),
            parts: vec![],
        }
        .into(),
    );
    for i in 0..18 {
        s.messages.push(
            crate::Message {
                usage: None,
                id: format!("huge-bottom-tail-{i:02}"),
                role: "assistant".into(),
                completed: true,
                body: format!("Short trailing passage {i} below the very long paragraph."),
                parts: vec![],
            }
            .into(),
        );
    }
    let mut rt = Runtime::new(s, view, (320.0, 720.0), Env::new(false, 1.0));
    settle(&mut rt);
    rt.update(|_, tx| {
        tx.scroll_key_to("huge-bottom", 0.0);
        tx.instant();
    });
    settle(&mut rt);
    let narrow_b = element_rect(&rt, "huge-bottom");
    assert!(narrow_b[3] > 1800.0, "got {}", narrow_b[3]);
    let deep_b = -(narrow_b[3] - 30.0);
    rt.update(move |_, tx| {
        tx.scroll_key_to("huge-bottom", deep_b);
        tx.instant();
    });
    settle(&mut rt);
    assert!(
        !rt.scroll_at_bottom("history").unwrap_or(true),
        "must start above bottom before rotation"
    );
    resize(&mut rt, (844.0, 390.0));
    let history_b = element_rect(&rt, "history");
    let wide_b = element_rect(&rt, "huge-bottom");
    assert!(
        wide_b[1] < history_b[1]
            && (((wide_b[1] + wide_b[3]) - (history_b[1] + 24.0)).abs() <= 4.0
                || (rt.scroll_at_bottom("history") == Some(true)
                    && wide_b[1] + wide_b[3] >= history_b[1] + 20.0)),
        "bottom-clamped rotation rescue must clamp huge-bottom near 24px visible (not offset 0): wide={wide_b:?}, history={history_b:?}"
    );

    // 8. Focused composer WITH an active permission dock, open left sidebar and scrolled history
    // must auto-scroll into view when shrinking 720x320 -> 720x175 (dark=true, scroll_stack=true).
    let mut s = state();
    crate::gallery::shell::fixture(&mut s);
    s.shell.wanted = [Some([true, false]); 2];
    seed_passages(&mut s, 36);
    let ui = s.agent.as_mut().unwrap();
    ui.selected = "perm-short".into();
    ui.permissions.push(Permission {
        session_id: String::new(),
        tool: None,
        diff: None,
        id: "perm-short".into(),
        action: "edit".into(),
        resources: (0..12).map(|i| format!("/synthetic/file-{i}.rs")).collect(),
        message: "Approve synthetic edit".into(),
        supported: true,
        save: vec!["*".into()],
        can_save: true,
        detail: None,
        review_v2: false,
    });
    ui.reasons.insert("perm-short".into(), TextEdit::new(""));
    let mut rt = Runtime::new(s, view, (720.0, 320.0), Env::new(true, 1.0));
    // Simulate Event::Connected renewing input_scope before the initial Action::Layout arrives.
    rt.frame(0.02);
    rt.update(|s, _| s.renew_scope());
    settle(&mut rt);
    rt.update(|_, tx| {
        tx.scroll_key_to("passage-25", 0.0);
        tx.instant();
    });
    settle(&mut rt);
    // Scroll session-stack with wheel so composer sits in the lower half of 720x320.
    let stack0 = element_rect(&rt, "session-stack");
    let comp0 = element_rect(&rt, "composer");
    let dy = (comp0[1] - (stack0[1] + stack0[3] - comp0[3] - 12.0)).max(0.0);
    rt.wheel(
        stack0[0] + stack0[2] * 0.5,
        stack0[1] + stack0[3] - 10.0,
        -dy,
    );
    settle(&mut rt);
    let (cx, cy) = rt.find("composer").unwrap();
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    settle(&mut rt);
    rt.paste("Brouillon permission\nLigne 2\nLigne 3");
    settle(&mut rt);
    assert!(rt.state.draft.focused);
    let stack_before = element_rect(&rt, "session-stack");
    let comp_before = element_rect(&rt, "composer");
    resize(&mut rt, (720.0, 175.0));
    assert!(rt.state.draft.focused);
    let stack_after = element_rect(&rt, "session-stack");
    let comp_after = element_rect(&rt, "composer");
    assert!(
        comp_after[1] < stack_after[1] + stack_after[3] - 20.0
            && comp_after[1] + comp_after[3] > stack_after[1] + 20.0,
        "focused composer must stay visible after shrink with active permission: before={comp_before:?}/{stack_before:?}, after={comp_after:?}/{stack_after:?}"
    );

    // 9. Simultaneous Event::Connected scope renewal during portrait->landscape rotation must
    // still restore and clamp a shortened long paragraph instead of leaving it offscreen.
    let mut s = state();
    seed_passages(&mut s, 10);
    s.messages.push(
        crate::Message {
            usage: None,
            id: "reconnect-long".into(),
            role: "assistant".into(),
            completed: true,
            body: "Long wrapping paragraph rotated while Event::Connected renews input_scope. "
                .repeat(12),
            parts: vec![],
        }
        .into(),
    );
    for i in 10..40 {
        s.messages.push(
            crate::Message {
                usage: None,
                id: format!("reconnect-tail-{i:02}"),
                role: "assistant".into(),
                completed: true,
                body: format!("Trailing passage {i} below reconnect-long."),
                parts: vec![],
            }
            .into(),
        );
    }
    let mut rt = Runtime::new(s, view, (320.0, 720.0), Env::new(false, 1.0));
    settle(&mut rt);
    rt.update(|_, tx| {
        tx.scroll_key_to("reconnect-long", 0.0);
        tx.instant();
    });
    settle(&mut rt);
    let narrow_r = element_rect(&rt, "reconnect-long");
    assert!(narrow_r[3] > 200.0, "got {}", narrow_r[3]);
    let deep_r = -(narrow_r[3] - 24.0);
    rt.update(move |_, tx| {
        tx.scroll_key_to("reconnect-long", deep_r);
        tx.instant();
    });
    settle(&mut rt);
    // Renew input_scope right before the resize frame delivers Action::Layout("history")
    // without rebuilding the tree first, simulating Event::Connected mid-rotation.
    rt.update(|s, _| s.renew_scope());
    resize(&mut rt, (844.0, 390.0));
    // Allow animated width-spring resize triggered by non-instant renew_scope() to rest.
    settle(&mut rt);
    let history_r = element_rect(&rt, "history");
    let wide_r = element_rect(&rt, "reconnect-long");
    assert!(
        wide_r[1] < history_r[1] && ((wide_r[1] + wide_r[3]) - (history_r[1] + 24.0)).abs() <= 4.0,
        "rotation during Event::Connected scope renewal must clamp reconnect-long near 24px visible: wide={wide_r:?}, history={history_r:?}"
    );
}
