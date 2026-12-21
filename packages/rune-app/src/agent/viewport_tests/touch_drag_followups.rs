use super::{element_rect, resize, reveal_element, seed_passages, settle, state};
use crate::{
    agent_api::{Model, Permission},
    view,
};
use codenomad_client::bounded;
use rune::{Env, Runtime, edit::TextEdit};

pub(super) fn ultra_short_touch_drag_cases_10_to_13() {
    // 10. A wheel gesture arriving AFTER a single frame of a height-only shrink (while
    // Action::Layout is still queued) must NOT be cancelled back to passage-12.
    let mut s = state();
    seed_passages(&mut s, 36);
    let mut rt = Runtime::new(s, view, (390.0, 844.0), Env::new(false, 1.0));
    settle(&mut rt);
    rt.update(|_, tx| {
        tx.scroll_key_to("passage-12", -12.0);
        tx.instant();
    });
    settle(&mut rt);
    rt.set_viewport((390.0, 514.0), 1.0);
    // Single frame only: Action::Layout("history") is queued for the next frame.
    rt.frame(0.02);
    let hist_mid = element_rect(&rt, "history");
    let before_mid_p14 = element_rect(&rt, "passage-14")[1] - hist_mid[1];
    assert!(before_mid_p14 > 20.0);
    rt.wheel(
        hist_mid[0] + hist_mid[2] * 0.5,
        hist_mid[1] + hist_mid[3] * 0.5,
        -(before_mid_p14 + 4.0),
    );
    settle(&mut rt);
    let after_mid_p14 = element_rect(&rt, "passage-14")[1] - element_rect(&rt, "history")[1];
    assert!(
        after_mid_p14 < 12.0,
        "mid-resize wheel gesture must advance to passage-14 without reverting to passage-12: {before_mid_p14} -> {after_mid_p14}"
    );

    // 11. Mid-rotation wheel gesture (320x720 -> 844x390, single frame, then wheel to passage-14
    // before Layout(history) delivers) must NOT revert back to passage-12.
    let mut s = state();
    seed_passages(&mut s, 36);
    let mut rt = Runtime::new(s, view, (320.0, 720.0), Env::new(false, 1.0));
    settle(&mut rt);
    rt.update(|_, tx| {
        tx.scroll_key_to("passage-12", -12.0);
        tx.instant();
    });
    settle(&mut rt);
    rt.set_viewport((844.0, 390.0), 1.0);
    rt.frame(0.02);
    let hist_rot = element_rect(&rt, "history");
    let before_rot_p14 = element_rect(&rt, "passage-14")[1] - hist_rot[1];
    assert!(before_rot_p14 > 20.0);
    rt.wheel(
        hist_rot[0] + hist_rot[2] * 0.5,
        hist_rot[1] + hist_rot[3] * 0.5,
        -(before_rot_p14 + 4.0),
    );
    settle(&mut rt);
    let after_rot_p14 = element_rect(&rt, "passage-14")[1] - element_rect(&rt, "history")[1];
    assert!(
        after_rot_p14 < 12.0,
        "mid-rotation wheel gesture must advance to passage-14 without reverting to passage-12: {before_rot_p14} -> {after_rot_p14}"
    );

    // 12. Width-only shrink without interruption that wraps agent-panel onto 2 lines and flips
    // scroll_stack false -> true at unchanged stack height must auto-scroll focused composer into view.
    let mut s = state();
    seed_passages(&mut s, 20);
    let ui = s.agent.as_mut().unwrap();
    ui.models.push(Model {
        reference: serde_json::json!("m-wrap-12"),
        label: "Model · Long Name For Wrap".into(),
        included: true,
        limit: None,
    });
    ui.current = Some(serde_json::json!("m-wrap-12"));
    ui.error = true;
    let mut rt = Runtime::new(s, view, (720.0, 260.0), Env::new(false, 1.0));
    settle(&mut rt);
    let stack_wide = element_rect(&rt, "session-stack");
    let header_h = 260.0 - stack_wide[3];
    let controls_wide = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("transcript-controls"))
        .map_or(0.0, |el| el.rect[3]);
    let agent_wide = element_rect(&rt, "agent-panel");
    let comp_wide = element_rect(&rt, "session-composer");
    let field_wide = element_rect(&rt, "composer");
    // Measure narrow wrapped agent-panel + composer chrome to choose an exact height where
    // wide (1-row agent-panel) has scroll_stack=false and narrow (2-row agent-panel) flips scroll_stack=true.
    resize(&mut rt, (180.0, 260.0));
    let agent_narrow = element_rect(&rt, "agent-panel");
    let comp_narrow = element_rect(&rt, "session-composer");
    let field_narrow = element_rect(&rt, "composer");
    let chrome_wide = comp_wide[3] - field_wide[3];
    let chrome_narrow = comp_narrow[3] - field_narrow[3];
    assert!(
        agent_narrow[3] + chrome_narrow > agent_wide[3] + chrome_wide + 20.0,
        "narrow width must wrap chrome taller: wide={}/{}, narrow={}/{}",
        agent_wide[3],
        chrome_wide,
        agent_narrow[3],
        chrome_narrow
    );
    let target_stack_h = controls_wide + agent_wide[3] + chrome_wide + 52.0;
    let target_h = header_h + target_stack_h;
    assert!(
        target_stack_h - controls_wide - agent_narrow[3] - chrome_narrow < 44.0,
        "target_stack_h={target_stack_h} must enter scroll_stack when narrowed"
    );
    resize(&mut rt, (720.0, target_h));
    let (cx, cy) = rt.find("composer").unwrap();
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    settle(&mut rt);
    assert!(rt.state.draft.focused);
    assert!(rt.scroll_at_bottom("session-stack").is_none());
    // Shrink WIDTH ONLY at the exact same height.
    resize(&mut rt, (180.0, target_h));
    assert!(rt.state.draft.focused);
    assert!(rt.scroll_at_bottom("session-stack").is_some());
    let stack_w_after = element_rect(&rt, "session-stack");
    let comp_w_after = element_rect(&rt, "composer");
    assert!(
        comp_w_after[1] < stack_w_after[1] + stack_w_after[3] - 16.0
            && comp_w_after[1] + comp_w_after[3] > stack_w_after[1] + 16.0,
        "width-only shrink flipping scroll_stack must reveal focused composer: comp={comp_w_after:?}, stack={stack_w_after:?}"
    );

    // 13. Real Event::Connected delivered via poll_chat during rotation preserves rescue/clamp.
    let mut s = state();
    crate::gallery::shell::fixture(&mut s);
    s.messages.clear();
    seed_passages(&mut s, 10);
    s.messages.push(
        crate::Message {
            usage: None,
            id: "connected-long".into(),
            role: "assistant".into(),
            completed: true,
            body: "Long wrapping paragraph rotated across a real poll_chat Event::Connected. "
                .repeat(12),
            parts: vec![],
        }
        .into(),
    );
    for i in 10..40 {
        s.messages.push(
            crate::Message {
                usage: None,
                id: format!("connected-tail-{i:02}"),
                role: "assistant".into(),
                completed: true,
                body: format!("Trailing passage {i} below connected-long."),
                parts: vec![],
            }
            .into(),
        );
    }
    let (events_tx, incoming_rx) = bounded(4);
    s.incoming = Some(incoming_rx);
    let mut rt = Runtime::new(s, view, (320.0, 720.0), Env::new(false, 1.0));
    settle(&mut rt);
    rt.update(|_, tx| {
        tx.scroll_key_to("connected-long", 0.0);
        tx.instant();
    });
    settle(&mut rt);
    let narrow_c = element_rect(&rt, "connected-long");
    assert!(narrow_c[3] > 200.0, "got {}", narrow_c[3]);
    let deep_c = -(narrow_c[3] - 24.0);
    rt.update(move |_, tx| {
        tx.scroll_key_to("connected-long", deep_c);
        tx.instant();
    });
    settle(&mut rt);
    let scope_before = rt.state.input_scope.clone();
    let backend =
        crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").expect("synthetic backend");
    events_tx
        .try_send(crate::transport::Event::Connected(backend))
        .unwrap();
    rt.update(|s, _| {
        assert!(crate::poll_chat(s, 4));
        assert!(!s.current_scope(&scope_before));
    });
    resize(&mut rt, (844.0, 390.0));
    settle(&mut rt);
    let history_c = element_rect(&rt, "history");
    let wide_c = element_rect(&rt, "connected-long");
    assert!(
        wide_c[1] < history_c[1] && ((wide_c[1] + wide_c[3]) - (history_c[1] + 24.0)).abs() <= 4.0,
        "real Event::Connected during rotation must clamp connected-long near 24px visible: wide={wide_c:?}, history={history_c:?}"
    );
}

pub(super) fn ultra_short_touch_drag_cases_14_to_17() {
    // 14. Active permission dock with agent control error reserves space for agent-error so
    // allow_once / allow_always / reject stay unclipped on short viewports.
    let mut s = state();
    seed_passages(&mut s, 12);
    let ui = s.agent.as_mut().unwrap();
    ui.error = true;
    ui.selected = "perm-err".into();
    ui.permissions.push(Permission {
        session_id: String::new(),
        tool: None,
        diff: None,
        id: "perm-err".into(),
        action: "edit".into(),
        resources: (0..12).map(|i| format!("/synthetic/err-{i}.rs")).collect(),
        message: "Approve synthetic edit with error banner".into(),
        supported: true,
        save: vec!["*".into()],
        can_save: true,
        detail: None,
        review_v2: false,
    });
    ui.reasons.insert("perm-err".into(), TextEdit::new(""));
    let mut rt = Runtime::new(s, view, (360.0, 260.0), Env::new(false, 1.0));
    settle(&mut rt);
    for key in ["agent-error", "allow_once", "allow_always", "reject"] {
        reveal_element(&mut rt, key);
    }

    // 15. A live streaming SSE arrival through poll_chat during bottom-clamped resize restoration
    // must still restore passage-28 immediately on Frame 2, and a manual wheel scroll right after
    // Frame 2 must never be overwritten by any delayed confirmation probe.
    let mut s = state();
    seed_passages(&mut s, 36);
    let (sse_tx, sse_rx) = bounded(8);
    s.incoming = Some(sse_rx);
    let mut rt = Runtime::new(s, view, (390.0, 420.0), Env::new(false, 1.0));
    settle(&mut rt);
    rt.update(|_, tx| {
        tx.scroll_key_to("passage-28", -6.0);
        tx.instant();
    });
    settle(&mut rt);
    let sse_before = element_rect(&rt, "passage-28")[1] - element_rect(&rt, "history")[1];
    assert!((sse_before + 6.0).abs() <= 2.0);
    resize(&mut rt, (390.0, 1600.0));
    assert_eq!(rt.scroll_at_bottom("history"), Some(true));
    rt.set_viewport((390.0, 420.0), 1.0);
    rt.frame(0.02); // Frame 1: relayout at 420, queues Action::Layout("history")
    for event in [
        crate::transport::Event::Message(crate::Message {
            usage: None,
            id: "sse-live-arrival".into(),
            role: "assistant".into(),
            completed: false,
            body: String::new(),
            parts: vec![],
        }),
        crate::transport::Event::Text(
            "sse-live-arrival".into(),
            crate::content::TextEvent::Start { ordinal: Some(0) },
        ),
        crate::transport::Event::Text(
            "sse-live-arrival".into(),
            crate::content::TextEvent::Delta {
                ordinal: Some(0),
                text: "Live streaming SSE chunk arriving during resize restore.\nLine two grows the tail.".into(),
            },
        ),
    ] {
        sse_tx.try_send(event).unwrap();
    }
    rt.update(|s, _| {
        assert!(crate::poll_chat(s, 8));
    });
    rt.frame(0.02); // Frame 2: Layout(history) restores passage-28 directly without Frame-3 probe
    let sse_after = element_rect(&rt, "passage-28")[1] - element_rect(&rt, "history")[1];
    assert!(
        (sse_after - sse_before).abs() <= 2.0,
        "streaming SSE arrival via poll_chat must not lose passage-28 anchor: before={sse_before}, after={sse_after}"
    );
    // Manual scroll immediately after Frame 2 must stick and never be reverted by a stale callback.
    let hist_sse = element_rect(&rt, "history");
    rt.wheel(
        hist_sse[0] + hist_sse[2] * 0.5,
        hist_sse[1] + hist_sse[3] * 0.5,
        140.0,
    );
    settle(&mut rt);
    let after_manual = element_rect(&rt, "passage-28")[1] - element_rect(&rt, "history")[1];
    assert!(
        after_manual > sse_after + 60.0,
        "manual scroll after bottom-clamped resize restore must not be overwritten: sse_after={sse_after}, after_manual={after_manual}"
    );

    // 16. Shrinking a focused 10-line composer to 44px without outer stack scroll (fieldSpace ~= 90)
    // must scroll the inner composer viewport so the active caret on the last line stays visible.
    let mut s = state();
    seed_passages(&mut s, 20);
    let mut rt = Runtime::new(s, view, (720.0, 560.0), Env::new(false, 1.0));
    settle(&mut rt);
    let (cx, cy) = rt.find("composer").unwrap();
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    settle(&mut rt);
    let ten_lines = (1..=10)
        .map(|i| format!("Composer caret line {i}"))
        .collect::<Vec<_>>()
        .join("\n");
    rt.paste(&ten_lines);
    settle(&mut rt);
    assert!(rt.state.draft.focused);
    let comp_tall = element_rect(&rt, "composer");
    assert!(
        comp_tall[3] > 140.0,
        "10-line draft should expand composer, got {}",
        comp_tall[3]
    );
    let header_c = 560.0 - element_rect(&rt, "session-stack")[3];
    let comp_chrome_c = element_rect(&rt, "session-composer")[3] - comp_tall[3];
    // Target fieldSpace = 90px -> scroll_stack = false, composer max_h = 44px.
    let short_caret_h = header_c + comp_chrome_c + 90.0;
    resize(&mut rt, (720.0, short_caret_h));
    assert!(rt.state.draft.focused);
    assert!(
        rt.scroll_at_bottom("session-stack").is_none(),
        "fieldSpace ~= 90px must keep outer session-stack non-scrolling"
    );
    let comp_short = element_rect(&rt, "composer");
    assert!(
        (comp_short[3] - 44.0).abs() <= 4.0,
        "composer should clamp to ~44px, got {}",
        comp_short[3]
    );
    let (scroll_y, scroll_max) = rt.state.tool_diff_preferences.composer_scroll.get();
    assert!(
        scroll_max > 80.0 && scroll_y >= scroll_max - 12.0,
        "inner composer scroller must scroll to keep the last-line caret visible: scroll_y={scroll_y}, scroll_max={scroll_max}"
    );
    // Resuming typing must not trigger a corrective caret jump: the caret is already visible.
    rt.paste("!");
    settle(&mut rt);
    let (scroll_after_type, _) = rt.state.tool_diff_preferences.composer_scroll.get();
    assert!(
        (scroll_after_type - scroll_y).abs() <= 1.0,
        "typing after shrink must not jump inner composer scroll: before={scroll_y}, after={scroll_after_type}"
    );

    // 17. Width-only shrink while scroll_stack is ALREADY true (active permission + error row)
    // must keep the focused composer scrolled into view even when the dock wraps taller.
    let mut s = state();
    seed_passages(&mut s, 20);
    let ui = s.agent.as_mut().unwrap();
    ui.models.push(Model {
        reference: "provider/very-long-model-name-for-wrapping".into(),
        label: "provider · Very Long Model Name That Wraps Narrow Dock".into(),
        included: true,
        limit: None,
    });
    ui.current = Some("provider/very-long-model-name-for-wrapping".into());
    ui.selected = "perm-wrap".into();
    ui.permissions.push(Permission {
        session_id: String::new(),
        tool: None,
        diff: None,
        id: "perm-wrap".into(),
        action: "edit".into(),
        resources: vec!["/synthetic/wrap.rs".into()],
        message: "Approve synthetic wrap".into(),
        supported: true,
        save: vec!["*".into()],
        can_save: true,
        detail: None,
        review_v2: false,
    });
    ui.reasons.insert("perm-wrap".into(), TextEdit::new(""));
    ui.error = true;
    let mut rt = Runtime::new(s, view, (720.0, 260.0), Env::new(false, 1.0));
    settle(&mut rt);
    let stack_720 = element_rect(&rt, "session-stack");
    let comp_720 = element_rect(&rt, "composer");
    // Scroll outer session-stack so the composer sits near the bottom edge, then focus it.
    let dy = (comp_720[1] - (stack_720[1] + stack_720[3] - comp_720[3] - 4.0)).max(0.0);
    rt.update(|_, tx| {
        tx.scroll_to_y("session-stack", dy);
        tx.instant();
    });
    settle(&mut rt);
    let comp_720_visible = element_rect(&rt, "composer");
    assert!(
        comp_720_visible[1] + comp_720_visible[3] <= stack_720[1] + stack_720[3] + 2.0
            && comp_720_visible[1] >= stack_720[1] + stack_720[3] - comp_720_visible[3] - 16.0,
        "composer should sit near the bottom edge before narrowing: comp={comp_720_visible:?}, stack={stack_720:?}"
    );
    let (cx, cy) = rt.find("composer").unwrap();
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    settle(&mut rt);
    assert!(rt.state.draft.focused);
    assert!(rt.scroll_at_bottom("session-stack").is_some());
    let dock_before = element_rect(&rt, "agent-panel");
    // Shrink WIDTH ONLY at the exact same height so the dock chrome wraps onto extra rows.
    resize(&mut rt, (200.0, 260.0));
    assert!(rt.state.draft.focused);
    let dock_after = element_rect(&rt, "agent-panel");
    assert!(
        dock_after[3] > dock_before[3] + 10.0,
        "narrowing must wrap dock chrome taller: before={}, after={}",
        dock_before[3],
        dock_after[3]
    );
    let stack_320 = element_rect(&rt, "session-stack");
    let comp_320 = element_rect(&rt, "composer");
    assert!(
        comp_320[1] < stack_320[1] + stack_320[3] - 20.0
            && comp_320[1] + comp_320[3] > stack_320[1] + 20.0,
        "width-only shrink while scroll_stack is already true must keep focused composer visible: comp={comp_320:?}, stack={stack_320:?}"
    );
}
