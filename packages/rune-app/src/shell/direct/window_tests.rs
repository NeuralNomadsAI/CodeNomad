use super::{
    tests::{agent_msg, desktop_runtime, make_thread},
    *,
};
use crate::gallery::shell::fixture;
use codenomad_client::direct::{DeliveryState, DeliveryStatus, MessageKind, Sender};
use rune::{Cx, El, Env, Key, KeyEvent, Mods, Runtime};

fn french(s: &State, cx: &mut Cx<State>) -> El {
    crate::strings::with_locale("fr", || crate::view(s, cx))
}

fn hebrew(s: &State, cx: &mut Cx<State>) -> El {
    crate::strings::with_locale("he", || crate::view(s, cx))
}

fn runtime_with(view: fn(&State, &mut Cx<State>) -> El, size: (f32, f32)) -> Runtime<State> {
    let mut state = crate::init();
    fixture(&mut state);
    let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    if let Some(l) = state.screen.launcher_mut() {
        l.connection = Some(backend.clone());
    }
    state.shell.direct.bound = Some(backend);
    state.shell.direct.list_loaded = true;
    let project = state.screen.launcher().unwrap().project.clone().unwrap();
    state.workspace = Some(crate::workspace::Ui::new());
    crate::workspace::opened(&mut state, &project);
    let mut rt = Runtime::new(state, view, size, Env::new(false, 1.0));
    settle(&mut rt);
    rt
}

fn settle(rt: &mut Runtime<State>) {
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
}

fn bounds_of(rt: &Runtime<State>, key: &str) -> [f32; 4] {
    rt.elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("missing `{key}` in element tree"))
        .visible
}

fn press_key(rt: &mut Runtime<State>, key: Key) {
    let event = KeyEvent {
        key,
        mods: Mods::default(),
    };
    rt.key(event.clone());
    settle(rt);
    rt.key_up(event);
}

fn drag_key(rt: &mut Runtime<State>, key: &str, dx: f32, dy: f32) {
    let (x, y) = rt
        .find(key)
        .unwrap_or_else(|| panic!("missing `{key}` drag target"));
    rt.pointer_down(x, y);
    settle(rt);
    rt.pointer_move(x + dx, y + dy);
    settle(rt);
    rt.pointer_up(x + dx, y + dy);
    settle(rt);
}

fn drag_handle(rt: &mut Runtime<State>, dx: f32, dy: f32) {
    drag_key(rt, theme::DRAG_HANDLE_KEY, dx, dy);
}

fn user_msg(tid: &str, mid: &str, text: &str) -> DirectMessage {
    DirectMessage {
        id: mid.into(),
        thread_id: tid.into(),
        sender: Sender::User,
        kind: MessageKind::Reply,
        text: text.into(),
        choices: vec![],
        in_reply_to: None,
        choice_id: None,
        source_ref: None,
        client_message_id: Some(format!("cid_{mid}")),
        device_id: None,
        created_at: 1_700_000_070_000,
        delivery: Some(DeliveryState {
            status: DeliveryStatus::Delivered,
            opencode_message_id: "oc_1".into(),
            delivered_at: Some(1_700_000_071_000),
            error: None,
            attempts: 1,
        }),
    }
}

fn text_inside(rt: &Runtime<State>, key: &str) -> String {
    let bounds = bounds_of(rt, key);
    rt.elements()
        .into_iter()
        .filter_map(|e| {
            let txt = e.text?;
            (!txt.is_empty()
                && e.visible[0] >= bounds[0] - 1.0
                && e.visible[1] >= bounds[1] - 1.0
                && e.visible[0] + e.visible[2] <= bounds[0] + bounds[2] + 1.0
                && e.visible[1] + e.visible[3] <= bounds[1] + bounds[3] + 1.0)
                .then_some(txt)
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
fn desktop_window_drags_clamps_preserves_position_and_keeps_keyboard_controls() {
    let mut rt = desktop_runtime((1100.0, 800.0));
    let thread = make_thread(
        "dth_drag",
        "Deploy",
        1,
        vec![
            agent_msg(
                "dth_drag",
                "dmsg_a",
                MessageKind::Update,
                "Ready",
                vec![],
                None,
            ),
            user_msg("dth_drag", "dmsg_u", "Go ahead"),
        ],
    );
    rt.update(|s, tx| {
        s.shell.direct.apply_thread(thread);
        open_inbox(s, tx);
    });
    settle(&mut rt);

    let initial = bounds_of(&rt, theme::PANEL_KEY);
    // Widen from the left edge while keeping the right edge pinned.
    drag_key(&mut rt, theme::RESIZE_LEFT_KEY, -160.0, 0.0);
    let widened_left = bounds_of(&rt, theme::PANEL_KEY);
    assert!(
        (widened_left[2] - (initial[2] + 160.0)).abs() < 4.0
            && ((widened_left[0] + widened_left[2]) - (initial[0] + initial[2])).abs() < 4.0,
        "dragging left edge must widen Direct while pinning right edge (initial={initial:?}, widened={widened_left:?})"
    );

    // Drag left and down on desktop.
    drag_handle(&mut rt, -200.0, 140.0);
    let moved = bounds_of(&rt, theme::PANEL_KEY);
    assert!(
        (moved[0] - (widened_left[0] - 200.0)).abs() < 4.0
            && (moved[1] - (widened_left[1] + 140.0)).abs() < 4.0
            && (moved[2] - widened_left[2]).abs() < 4.0,
        "dragging Direct header must move panel while preserving widened width (before={widened_left:?}, moved={moved:?})"
    );

    // Widen further from the right edge while keeping the left edge pinned.
    drag_key(&mut rt, theme::RESIZE_RIGHT_KEY, 120.0, 0.0);
    let widened_right = bounds_of(&rt, theme::PANEL_KEY);
    assert!(
        (widened_right[2] - (moved[2] + 120.0)).abs() < 4.0
            && (widened_right[0] - moved[0]).abs() < 4.0,
        "dragging right edge must widen Direct while pinning left edge (before={moved:?}, widened={widened_right:?})"
    );

    // Position persists across Inbox -> Thread view switch and Back button still works without dragging.
    let (row_x, row_y) = rt.find("direct-thread-row-dth_drag").unwrap();
    rt.pointer_down(row_x, row_y);
    rt.pointer_up(row_x, row_y);
    settle(&mut rt);
    assert_eq!(rt.state.shell.direct.view, View::Thread("dth_drag".into()));
    let in_thread = bounds_of(&rt, theme::PANEL_KEY);
    assert!(
        (in_thread[0] - widened_right[0]).abs() < 4.0
            && (in_thread[2] - widened_right[2]).abs() < 4.0,
        "dragged position and widened width must persist when opening a thread"
    );

    // Dragging past top-left viewport edge clamps cleanly inside the viewport.
    drag_handle(&mut rt, -2000.0, -2000.0);
    let clamped = bounds_of(&rt, theme::PANEL_KEY);
    assert!(
        clamped[0] >= 4.0 && clamped[1] >= 4.0,
        "clamped Direct panel must stay inside viewport: {clamped:?}"
    );

    // Back button click and Escape close still work after dragging.
    let (bx, by) = rt.find(theme::BACK_KEY).unwrap();
    rt.pointer_down(bx, by);
    rt.pointer_up(bx, by);
    settle(&mut rt);
    assert_eq!(rt.state.shell.direct.view, View::Inbox);
    press_key(&mut rt, Key::Escape);
    assert!(!is_open(&rt.state));
}

#[test]
fn authors_and_layout_are_clear_in_french_ltr_hebrew_rtl_and_mobile() {
    // 1. French desktop (LTR): user says "Vous", agent says "Orion", user card indented right of agent card.
    let mut fr = runtime_with(french, (1100.0, 800.0));
    let mut thread_fr = make_thread(
        "dth_fr",
        "Point rapide",
        0,
        vec![
            agent_msg(
                "dth_fr",
                "dmsg_agent",
                MessageKind::Update,
                "Tout est prêt.",
                vec![],
                None,
            ),
            user_msg("dth_fr", "dmsg_user", "Parfait, on lance."),
        ],
    );
    thread_fr.label = Some("Orion".into());
    fr.update(|s, tx| {
        s.shell.direct.apply_thread(thread_fr);
        open_inbox(s, tx);
        open_thread(s, "dth_fr".into(), tx);
    });
    settle(&mut fr);

    assert!(
        text_inside(&fr, "direct-msg-author-dmsg_agent").contains("Orion"),
        "agent message header must show agent name"
    );
    assert!(
        text_inside(&fr, "direct-msg-author-dmsg_user").contains("Vous"),
        "user message header must show localized FR 'Vous'"
    );
    let agent_box = bounds_of(&fr, "direct-msg-dmsg_agent");
    let user_box = bounds_of(&fr, "direct-msg-dmsg_user");
    assert!(
        user_box[0] > agent_box[0] + 4.0,
        "LTR non-color structural offset must indent user card from start edge (agent={agent_box:?}, user={user_box:?})"
    );

    // 2. Hebrew desktop (RTL): default panel opens on left side, drags cleanly, user shows "אתה",
    //    fallback agent without label/title shows "סוכן", user card indented left from right edge.
    let mut he = runtime_with(hebrew, (1100.0, 800.0));
    let mut thread_he = make_thread(
        "dth_he",
        "",
        0,
        vec![
            agent_msg(
                "dth_he",
                "dmsg_a_he",
                MessageKind::Update,
                "מוכן",
                vec![],
                None,
            ),
            user_msg("dth_he", "dmsg_u_he", "מעולה"),
        ],
    );
    thread_he.label = None;
    he.update(|s, tx| {
        s.shell.direct.apply_thread(thread_he);
        open_inbox(s, tx);
        open_thread(s, "dth_he".into(), tx);
    });
    settle(&mut he);

    let he_panel = bounds_of(&he, theme::PANEL_KEY);
    assert!(
        he_panel[0] < 100.0,
        "RTL desktop Direct panel must default to the left edge: {he_panel:?}"
    );
    assert!(
        text_inside(&he, "direct-msg-author-dmsg_u_he").contains("אתה"),
        "user message header must show localized HE 'אתה'"
    );
    assert!(
        text_inside(&he, "direct-msg-author-dmsg_a_he").contains("סוכן"),
        "unnamed agent message header must fall back to localized HE 'סוכן'"
    );
    let he_agent = bounds_of(&he, "direct-msg-dmsg_a_he");
    let he_user = bounds_of(&he, "direct-msg-dmsg_u_he");
    let agent_right = he_agent[0] + he_agent[2];
    let user_right = he_user[0] + he_user[2];
    assert!(
        user_right < agent_right - 4.0,
        "RTL non-color structural offset must indent user card from right start edge (agent={he_agent:?}, user={he_user:?})"
    );
    drag_handle(&mut he, 180.0, 90.0);
    let he_moved = bounds_of(&he, theme::PANEL_KEY);
    assert!(
        (he_moved[0] - (he_panel[0] + 180.0)).abs() < 4.0,
        "RTL desktop Direct panel must drag smoothly (before={he_panel:?}, after={he_moved:?})"
    );

    // 3. Mobile viewport (<= 720px): bottom sheet without drag handle, clear authors preserved.
    let mut mobile = runtime_with(french, (390.0, 844.0));
    let mut thread_m = make_thread(
        "dth_mob",
        "Mobile",
        0,
        vec![
            agent_msg(
                "dth_mob",
                "dmsg_am",
                MessageKind::Update,
                "OK",
                vec![],
                None,
            ),
            user_msg("dth_mob", "dmsg_um", "Merci"),
        ],
    );
    thread_m.label = Some("Orion".into());
    mobile.update(|s, tx| {
        s.shell.direct.apply_thread(thread_m);
        open_inbox(s, tx);
        open_thread(s, "dth_mob".into(), tx);
    });
    settle(&mut mobile);

    assert!(
        mobile.find(theme::DRAG_HANDLE_KEY).is_none()
            && mobile.find(theme::RESIZE_LEFT_KEY).is_none()
            && mobile.find(theme::RESIZE_RIGHT_KEY).is_none(),
        "mobile bottom sheet must not mount desktop drag or resize handles"
    );
    let mob_panel = bounds_of(&mobile, theme::PANEL_KEY);
    assert!(
        (mob_panel[2] - 390.0).abs() < 2.0,
        "mobile Direct panel must remain a full-width bottom sheet: {mob_panel:?}"
    );
    assert!(text_inside(&mobile, "direct-msg-author-dmsg_am").contains("Orion"));
    assert!(text_inside(&mobile, "direct-msg-author-dmsg_um").contains("Vous"));
}

#[test]
fn resize_edge_cases_immediate_frame_clamping_reset_and_scrollbar_clearance() {
    use rune_theme_codenomad::floating_window::{ResizeEdge, WindowResize};

    let mut rt = desktop_runtime((1100.0, 800.0));
    rt.update(|s, tx| open_inbox(s, tx));
    settle(&mut rt);

    let initial = bounds_of(&rt, theme::PANEL_KEY);
    let initial_right = initial[0] + initial[2];

    // 1. Resize handles must stay strictly disjoint from the inner 4..8 px hover scrollbar thumb band.
    let left_handle = bounds_of(&rt, theme::RESIZE_LEFT_KEY);
    let right_handle = bounds_of(&rt, theme::RESIZE_RIGHT_KEY);
    assert!(
        left_handle[2] <= 4.01 && right_handle[2] <= 4.01,
        "resize handles must be <= 4 px wide (left={left_handle:?}, right={right_handle:?})"
    );
    let inner_left = initial[0] + 1.0;
    let inner_right = initial[0] + initial[2] - 1.0;
    assert!(
        left_handle[0] + left_handle[2] <= inner_left + 4.01,
        "left resize handle must not intrude into RTL scrollbar thumb band [inner_left+4..+8]: {left_handle:?} vs {initial:?}"
    );
    assert!(
        right_handle[0] >= inner_right - 4.01,
        "right resize handle must not intrude into LTR scrollbar thumb band [inner_right-8..-4]: {right_handle:?} vs {initial:?}"
    );

    // 2. Widen from left edge, then narrow back and verify immediate SINGLE frame has zero right-edge jump.
    drag_key(&mut rt, theme::RESIZE_LEFT_KEY, -300.0, 0.0);
    let widened = bounds_of(&rt, theme::PANEL_KEY);
    assert!((widened[2] - 700.0).abs() < 4.0);
    rt.update(|s, tx| {
        theme::resize_width(
            &mut s.shell.direct.floating,
            WindowResize::Start(ResizeEdge::Left),
            tx,
        );
    });
    rt.update(|s, tx| {
        theme::resize_width(
            &mut s.shell.direct.floating,
            WindowResize::Move(ResizeEdge::Left, 300.0),
            tx,
        );
    });
    // Single frame check (before settle!) must already keep right edge pinned with zero jitter.
    rt.frame(1.0 / 60.0);
    let single_frame_narrow = bounds_of(&rt, theme::PANEL_KEY);
    assert!(
        (single_frame_narrow[2] - 400.0).abs() < 2.0
            && ((single_frame_narrow[0] + single_frame_narrow[2]) - initial_right).abs() < 2.0,
        "left-edge narrowing must keep right edge pinned on the immediate frame (expected right={initial_right}, got {single_frame_narrow:?})"
    );

    // 3. Non-finite delta is ignored; cancelling resize restores exact prior (position, width) on single frame.
    rt.update(|s, tx| {
        theme::resize_width(
            &mut s.shell.direct.floating,
            WindowResize::Move(ResizeEdge::Left, f32::NAN),
            tx,
        );
    });
    rt.update(|s, tx| {
        theme::resize_width(
            &mut s.shell.direct.floating,
            WindowResize::End(ResizeEdge::Left, None),
            tx,
        );
    });
    rt.frame(1.0 / 60.0);
    let cancelled = bounds_of(&rt, theme::PANEL_KEY);
    assert!(
        (cancelled[0] - widened[0]).abs() < 2.0 && (cancelled[2] - widened[2]).abs() < 2.0,
        "cancelled resize must restore prior position and width on the immediate frame (widened={widened:?}, cancelled={cancelled:?})"
    );

    // 4. Narrow to min width (320 px) from left edge, then Reset restores default width (400 px)
    //    AND default right-edge anchor without 1-frame viewport overflow.
    settle(&mut rt);
    drag_key(&mut rt, theme::RESIZE_LEFT_KEY, 900.0, 0.0);
    let narrowed_min = bounds_of(&rt, theme::PANEL_KEY);
    assert!(
        (narrowed_min[2] - theme::DESKTOP_MIN_WIDTH).abs() < 2.0,
        "narrowing must clamp to DESKTOP_MIN_WIDTH: {narrowed_min:?}"
    );
    rt.update(|s, tx| {
        theme::resize_width(&mut s.shell.direct.floating, WindowResize::Reset, tx);
    });
    rt.frame(1.0 / 60.0);
    let after_reset = bounds_of(&rt, theme::PANEL_KEY);
    assert!(
        (after_reset[2] - theme::DESKTOP_WIDTH).abs() < 2.0
            && after_reset[0] + after_reset[2] <= 1100.0 - 4.0
            && ((after_reset[0] + after_reset[2]) - initial_right).abs() < 2.0,
        "width reset after left-edge-only resize must restore default width and right-edge anchor with zero overflow (initial={initial:?}, reset={after_reset:?})"
    );

    // 5. RTL Hebrew right-edge widening keeps left edge pinned and stays clear of RTL scrollbar.
    let mut he = runtime_with(hebrew, (1100.0, 800.0));
    he.update(|s, tx| open_inbox(s, tx));
    settle(&mut he);
    let he_init = bounds_of(&he, theme::PANEL_KEY);
    drag_key(&mut he, theme::RESIZE_RIGHT_KEY, 180.0, 0.0);
    let he_wide = bounds_of(&he, theme::PANEL_KEY);
    assert!(
        (he_wide[0] - he_init[0]).abs() < 2.0 && (he_wide[2] - (he_init[2] + 180.0)).abs() < 4.0,
        "RTL right-edge resize must widen while pinning left edge (init={he_init:?}, wide={he_wide:?})"
    );
}
