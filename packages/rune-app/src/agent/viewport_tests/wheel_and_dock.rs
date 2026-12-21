use super::{element_rect, resize, reveal_element, seed_passages, settle, state};
use crate::{State, agent_api::Permission, view};
use rune::{Env, Runtime, edit::TextEdit};

#[test]
fn wheel_after_bottom_clamped_resize_and_dynamic_dock_reveals() {
    wheel_after_bottom_clamped_resize_cases_22_to_25();
    super::wheel_and_dock_reveals::wheel_after_bottom_clamped_resize_cases_26_to_30();
    super::wheel_and_dock_reveals::wheel_after_bottom_clamped_resize_cases_31_to_34();
}

fn wheel_after_bottom_clamped_resize_cases_22_to_25() {
    // 22. A manual wheel gesture between Frame 1 and Frame 2 after a bottom-clamped resize must
    // win over the saved anchor (both for headless rt.wheel and real host wheel_event).
    let top_passage_key = |rt: &Runtime<State>| -> Option<String> {
        let hist = element_rect(rt, "history");
        let probe = hist[1] + 0.5;
        rt.elements().into_iter().find_map(|e| {
            let key = e.key?;
            (key.starts_with("passage-")
                && e.rect[3] > 0.0
                && e.rect[1] <= probe
                && e.rect[1] + e.rect[3] > probe)
                .then_some(key)
        })
    };
    let mut landed = Vec::new();
    for use_wheel_event in [false, true] {
        let mut s = state();
        seed_passages(&mut s, 32);
        let mut rt = Runtime::new(s, view, (390.0, 420.0), Env::new(false, 1.0));
        settle(&mut rt);
        rt.update(|_, tx| {
            tx.instant();
            tx.scroll_key_to("passage-28", -12.0);
        });
        settle(&mut rt);
        assert_eq!(top_passage_key(&rt).as_deref(), Some("passage-28"));
        resize(&mut rt, (390.0, 1600.0));
        assert_eq!(rt.scroll_at_bottom("history"), Some(true));
        rt.set_viewport((390.0, 420.0), 1.0);
        rt.frame(0.02); // Frame 1: bottom-stuck layout at 390x420, queues Action::Layout("history")
        let hist_22 = element_rect(&rt, "history");
        let (hx, hy) = (hist_22[0] + hist_22[2] / 2.0, hist_22[1] + hist_22[3] / 2.0);
        if use_wheel_event {
            rt.wheel_event(rune::WheelEvent::new(0.0, 520.0).at(hx, hy));
            rt.frame(0.02); // Frame 2 itself must apply the user's wheel (0-frame blip)
            assert_eq!(
                rt.scroll_at_bottom("history"),
                Some(false),
                "wheel_event between Frame 1 and Frame 2 must leave bottom on Frame 2"
            );
            let f2_top = top_passage_key(&rt).expect("visible passage on Frame 2");
            assert_ne!(
                f2_top, "passage-28",
                "wheel_event between Frame 1 and Frame 2 must not snap back to passage-28 on Frame 2: {f2_top:?}"
            );
        } else {
            rt.wheel(hx, hy, 520.0);
        }
        settle(&mut rt);
        let after_22 = top_passage_key(&rt).expect("visible passage after settle");
        assert_eq!(rt.scroll_at_bottom("history"), Some(false));
        assert_ne!(
            after_22, "passage-28",
            "manual wheel between Frame 1 and Frame 2 (wheel_event={use_wheel_event}) must not be overwritten by passage-28: {after_22:?}"
        );
        landed.push(after_22);
    }
    assert_eq!(
        landed[0], landed[1],
        "rt.wheel and wheel_event must settle on the same passage: {landed:?}"
    );

    // 22b. Downward wheel between Frame 1 and Frame 2 on a scrollable session-stack:
    // - After a bottom-clamped resize from a detached anchor (`ScrollState::let_down`), Rune keeps
    //   history unpinned when shrinking back, so a downward wheel scrolls history downward and
    //   cancels the saved passage-28 anchor instead of snapping back to passage-28.
    // - When history is pinned at the bottom boundary on Frame 1 of the shrink, a downward wheel
    //   between Frame 1 and Frame 2 chains to session-stack (not swallowed) and keeps history at
    //   the bottom.
    let make_22b = || {
        let mut s = state();
        seed_passages(&mut s, 32);
        let ui = s.agent.as_mut().unwrap();
        ui.selected = "perm-22b".into();
        ui.permissions.push(Permission {
            session_id: String::new(),
            tool: None,
            diff: None,
            id: "perm-22b".into(),
            action: "edit".into(),
            resources: vec!["/synthetic/22b.rs".into()],
            message: "Boundary wheel chaining test".into(),
            supported: true,
            save: vec!["*".into()],
            can_save: true,
            detail: None,
            review_v2: false,
        });
        ui.reasons.insert("perm-22b".into(), TextEdit::new(""));
        let mut rt = Runtime::new(s, view, (390.0, 260.0), Env::new(false, 1.0));
        settle(&mut rt);
        rt
    };
    let mut rt = make_22b();
    rt.update(|_, tx| {
        tx.instant();
        tx.scroll_key_to("passage-28", -12.0);
    });
    settle(&mut rt);
    assert_eq!(top_passage_key(&rt).as_deref(), Some("passage-28"));
    resize(&mut rt, (390.0, 1600.0));
    assert_eq!(rt.scroll_at_bottom("history"), Some(true));
    rt.set_viewport((390.0, 260.0), 1.0);
    rt.frame(0.02); // Frame 1: let_down keeps history unpinned above bottom, queues Layout
    let hist_22b_unpinned = element_rect(&rt, "history");
    let before_top_22b = top_passage_key(&rt).expect("visible passage on Frame 1");
    let before_y_22b = element_rect(&rt, &before_top_22b)[1] - hist_22b_unpinned[1];
    rt.wheel_event(rune::WheelEvent::new(0.0, -120.0).at(
        hist_22b_unpinned[0] + hist_22b_unpinned[2] / 2.0,
        hist_22b_unpinned[1] + hist_22b_unpinned[3] / 2.0,
    ));
    settle(&mut rt);
    let after_top_22b = top_passage_key(&rt).expect("visible passage after downward wheel");
    let advanced = after_top_22b != before_top_22b
        || (element_rect(&rt, &before_top_22b)[1] - element_rect(&rt, "history")[1])
            < before_y_22b - 60.0;
    assert!(
        advanced && after_top_22b != "passage-28",
        "downward wheel during let_down shrink must advance history downward and cancel passage-28 anchor: before={before_top_22b}@{before_y_22b}, after={after_top_22b}"
    );

    let mut rt = make_22b();
    resize(&mut rt, (390.0, 1600.0));
    rt.update(|_, tx| tx.scroll_to_bottom_instant("history"));
    settle(&mut rt);
    assert_eq!(rt.scroll_at_bottom("history"), Some(true));
    rt.set_viewport((390.0, 260.0), 1.0);
    rt.frame(0.02); // Frame 1: bottom-pinned history on scrollable session-stack, queues Layout
    let hist_22b = element_rect(&rt, "history");
    let stack_before_22b = rt.state.tool_diff_preferences.stack_scroll.get().0;
    rt.wheel_event(rune::WheelEvent::new(0.0, -120.0).at(
        hist_22b[0] + hist_22b[2] / 2.0,
        hist_22b[1] + hist_22b[3] / 2.0,
    ));
    settle(&mut rt);
    let stack_after_22b = rt.state.tool_diff_preferences.stack_scroll.get().0;
    assert!(
        stack_after_22b > stack_before_22b + 20.0,
        "downward wheel at bottom boundary of history must chain to session-stack: before={stack_before_22b}, after={stack_after_22b}"
    );
    assert_eq!(
        rt.scroll_at_bottom("history"),
        Some(true),
        "downward wheel at bottom boundary must keep history at bottom"
    );

    // 23. A second interruption arriving while a permission reason field is focused near the
    // bottom of a 56px session-stack must re-reveal the focused field after prev/next nav mounts.
    let mut s = state();
    seed_passages(&mut s, 16);
    let ui = s.agent.as_mut().unwrap();
    ui.selected = "perm-r2b3-1".into();
    ui.permissions.push(Permission {
        session_id: String::new(),
        tool: None,
        diff: None,
        id: "perm-r2b3-1".into(),
        action: "edit".into(),
        resources: vec!["/synthetic/r2b3.rs".into()],
        message: "Approve synthetic permission 1".into(),
        supported: true,
        save: vec!["*".into()],
        can_save: true,
        detail: None,
        review_v2: false,
    });
    ui.reasons.insert("perm-r2b3-1".into(), TextEdit::new(""));
    let mut rt = Runtime::new(s, view, (720.0, 260.0), Env::new(false, 1.0));
    settle(&mut rt);
    let header_23 = 260.0 - element_rect(&rt, "session-stack")[3];
    resize(&mut rt, (720.0, header_23 + 56.0));
    reveal_element(&mut rt, "pending-content-perm-r2b3-1");
    reveal_element(&mut rt, "reason-perm-r2b3-1");
    let (rx, ry) = rt.find("reason-perm-r2b3-1").unwrap();
    rt.pointer_down(rx, ry);
    rt.pointer_up(rx, ry);
    settle(&mut rt);
    assert!(
        rt.state
            .agent
            .as_ref()
            .unwrap()
            .reasons
            .get("perm-r2b3-1")
            .is_some_and(|e| e.focused),
        "reason-perm-r2b3-1 must be focused"
    );
    rt.update(|s, _| {
        let ui = s.agent.as_mut().unwrap();
        ui.permissions.push(Permission {
            session_id: String::new(),
            tool: None,
            diff: None,
            id: "perm-r2b3-2".into(),
            action: "bash".into(),
            resources: vec!["/synthetic/r2b3-2.rs".into()],
            message: "Second permission arrives".into(),
            supported: true,
            save: vec!["*".into()],
            can_save: true,
            detail: None,
            review_v2: false,
        });
        ui.reasons.insert("perm-r2b3-2".into(), TextEdit::new(""));
    });
    settle(&mut rt);
    assert!(
        rt.state
            .agent
            .as_ref()
            .unwrap()
            .reasons
            .get("perm-r2b3-1")
            .is_some_and(|e| e.focused),
        "reason-perm-r2b3-1 must retain focus when 2nd permission arrives"
    );
    let stack_23 = element_rect(&rt, "session-stack");
    let reason_23 = element_rect(&rt, "reason-perm-r2b3-1");
    let vis_23 = (reason_23[1] + reason_23[3]).min(stack_23[1] + stack_23[3])
        - reason_23[1].max(stack_23[1]);
    assert!(
        vis_23 >= 20.0,
        "focused permission reason must remain visible in 56px stack after 2nd permission mounts prev/next nav: reason={reason_23:?}, stack={stack_23:?}, vis={vis_23}"
    );

    // 24. Width-only grow that unwraps a 2-row agent error row to 1 row must keep a focused
    // permission reason editor visible inside a short session-stack.
    let mut s = state();
    seed_passages(&mut s, 16);
    let ui = s.agent.as_mut().unwrap();
    ui.selected = "perm-24".into();
    ui.permissions.push(Permission {
        session_id: String::new(),
        tool: None,
        diff: None,
        id: "perm-24".into(),
        action: "edit".into(),
        resources: vec![],
        message: "Edit".into(),
        supported: true,
        save: vec!["*".into()],
        can_save: true,
        detail: None,
        review_v2: false,
    });
    ui.reasons.insert("perm-24".into(), TextEdit::new(""));
    // Mount the control-error row above the permission so it wraps at 160px and unwraps at 600px
    // across all locales (including English, which fits on one line at 220px).
    ui.error = true;
    // 360 + 13 px for the 49 px project tab strip keeps the same short session-stack height.
    let mut rt = Runtime::new(s, view, (160.0, 373.0), Env::new(false, 1.0));
    settle(&mut rt);
    let error_narrow = element_rect(&rt, "agent-error-row");
    reveal_element(&mut rt, "reason-perm-24");
    let (mx, my) = rt.find("reason-perm-24").unwrap();
    rt.pointer_down(mx, my);
    rt.pointer_up(mx, my);
    settle(&mut rt);
    // Position reason-perm-24 right at the top of session-stack.
    let stack_24_before = element_rect(&rt, "session-stack");
    let search_24_before = element_rect(&rt, "reason-perm-24");
    let cur_stack_y_24 = rt.state.tool_diff_preferences.stack_scroll.get().0;
    let delta_24 = search_24_before[1] - stack_24_before[1];
    rt.update(move |_, tx| {
        tx.instant();
        tx.scroll_to_y("session-stack", (cur_stack_y_24 + delta_24).max(0.0));
    });
    settle(&mut rt);
    assert!(
        rt.state
            .agent
            .as_ref()
            .unwrap()
            .reasons
            .get("perm-24")
            .is_some_and(|e| e.focused)
    );
    resize(&mut rt, (600.0, 373.0));
    let error_wide = element_rect(&rt, "agent-error-row");
    assert!(
        error_wide[3] < error_narrow[3] - 4.0,
        "expected agent-error-row to unwrap on width grow: narrow={error_narrow:?}, wide={error_wide:?}"
    );
    assert!(
        rt.state
            .agent
            .as_ref()
            .unwrap()
            .reasons
            .get("perm-24")
            .is_some_and(|e| e.focused)
    );
    let stack_24 = element_rect(&rt, "session-stack");
    let search_24 = element_rect(&rt, "reason-perm-24");
    assert!(
        search_24[1] >= stack_24[1] - 1.0
            && search_24[1] + search_24[3] <= stack_24[1] + stack_24[3] + 1.0,
        "focused reason-perm-24 must remain visible after width-only grow unwraps agent-error-row: reason={search_24:?}, stack={stack_24:?}"
    );

    // 25. Clearing attachments.error while the composer is focused near the top of a scrolling
    // session-stack must re-reveal the composer instead of clipping its top edge.
    let mut s = state();
    seed_passages(&mut s, 16);
    s.attachments.error = true;
    let ui = s.agent.as_mut().unwrap();
    ui.selected = "perm-r1m3".into();
    ui.permissions.push(Permission {
        session_id: String::new(),
        tool: None,
        diff: None,
        id: "perm-r1m3".into(),
        action: "edit".into(),
        resources: vec!["/synthetic/r1m3.rs".into()],
        message: "Attachment error disappearance test".into(),
        supported: true,
        save: vec!["*".into()],
        can_save: true,
        detail: None,
        review_v2: false,
    });
    ui.reasons.insert("perm-r1m3".into(), TextEdit::new(""));
    let mut rt = Runtime::new(s, view, (390.0, 220.0), Env::new(false, 1.0));
    settle(&mut rt);
    reveal_element(&mut rt, "composer");
    let (cx, cy) = rt.find("composer").unwrap();
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    settle(&mut rt);
    // Position composer right at the top of session-stack while still having room below.
    let stack_25_before = element_rect(&rt, "session-stack");
    let comp_25_before = element_rect(&rt, "composer");
    let cur_stack_y_25 = rt.state.tool_diff_preferences.stack_scroll.get().0;
    let delta_25 = comp_25_before[1] - stack_25_before[1];
    rt.update(move |_, tx| {
        tx.instant();
        tx.scroll_to_y("session-stack", (cur_stack_y_25 + delta_25).max(0.0));
    });
    settle(&mut rt);
    assert!(rt.state.draft.focused);
    rt.update(|s, _| {
        s.attachments.error = false;
    });
    settle(&mut rt);
    assert!(rt.state.draft.focused);
    let stack_25 = element_rect(&rt, "session-stack");
    let comp_25 = element_rect(&rt, "composer");
    assert!(
        comp_25[1] >= stack_25[1] - 1.0
            && comp_25[1] + comp_25[3] <= stack_25[1] + stack_25[3] + 1.0,
        "focused composer must remain visible when attachment error clears: comp={comp_25:?}, stack={stack_25:?}"
    );
}
