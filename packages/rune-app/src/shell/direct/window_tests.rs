use super::{
    tests::{agent_msg, desktop_runtime, make_thread},
    *,
};
use crate::{gallery::shell::fixture, test_ui::find_node};
use codenomad_client::direct::{DeliveryState, DeliveryStatus, MessageKind, Sender};
use rune::{Cx, El, Env, Key, KeyEvent, Mods, Pick, Runtime};
use rune_theme_codenomad::floating_window::{ResizeEdge, WindowResize};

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

fn press_key(rt: &mut Runtime<State>, key: Key, shift: bool) {
    let event = KeyEvent {
        key,
        mods: Mods {
            shift,
            ..Mods::default()
        },
    };
    rt.key(event.clone());
    settle(rt);
    rt.key_up(event);
}

fn key_at(rt: &Runtime<State>, x: f32, y: f32) -> Option<String> {
    rt.element_at_with(x, y, Pick::new().interactive(true))
        .and_then(|h| h.key().map(str::to_owned))
}

fn hit(rt: &Runtime<State>, x: f32, y: f32, expected: &str) {
    assert_eq!(key_at(rt, x, y).as_deref(), Some(expected));
}

fn miss(rt: &Runtime<State>, x: f32, y: f32, unexpected: &str) {
    assert_ne!(key_at(rt, x, y).as_deref(), Some(unexpected));
}

fn moved(rt: &Runtime<State>, key: &str, from: (f32, f32), to: (f32, f32)) {
    hit(rt, to.0, to.1, key);
    miss(rt, from.0, from.1, key);
}

fn assert_role(tree: &rune::rune_json::Value, key: &str, role: &str) {
    assert_eq!(find_node(tree, key).expect(key)["role"], role);
}

fn click_at(rt: &mut Runtime<State>, x: f32, y: f32) {
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(rt);
}

fn double_click_at(rt: &mut Runtime<State>, x: f32, y: f32) {
    rt.pointer_move(x, y);
    for _ in 0..2 {
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
    }
    rt.frame(1.0 / 60.0);
}

fn begin_drag(rt: &mut Runtime<State>, x: f32, y: f32, dx: f32, dy: f32) {
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_move(x + dx, y + dy);
    rt.frame(1.0 / 60.0);
}

fn drag_at(rt: &mut Runtime<State>, x: f32, y: f32, dx: f32, dy: f32) {
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_move(x + dx, y + dy);
    rt.pointer_up(x + dx, y + dy);
    settle(rt);
}

fn thread_anchors(rt: &Runtime<State>) -> (f32, f32, f32, f32) {
    let (bx, by) = rt.find(theme::BACK_KEY).unwrap();
    (
        rt.find(theme::RESIZE_LEFT_KEY).unwrap().0,
        rt.find(theme::RESIZE_RIGHT_KEY).unwrap().0,
        bx,
        by,
    )
}

fn user_msg(tid: &str, mid: &str, text: &str) -> DirectMessage {
    DirectMessage {
        sender: Sender::User,
        client_message_id: Some(format!("cid_{mid}")),
        created_at: 1_700_000_070_000,
        delivery: Some(DeliveryState {
            status: DeliveryStatus::Delivered,
            opencode_message_id: "oc_1".into(),
            delivered_at: Some(1_700_000_071_000),
            error: None,
            attempts: 1,
        }),
        ..agent_msg(tid, mid, MessageKind::Reply, text, vec![], None)
    }
}

fn mount_pair(
    rt: &mut Runtime<State>,
    tid: &str,
    title: &str,
    label: Option<&str>,
    ids: (&str, &str),
    open_view: Option<bool>,
) {
    let msgs = vec![
        agent_msg(tid, ids.0, MessageKind::Update, "Ready", vec![], None),
        user_msg(tid, ids.1, "Go ahead"),
    ];
    let mut thread = make_thread(tid, title, 0, msgs);
    thread.label = label.map(str::to_owned);
    rt.update(|s, tx| {
        s.shell.direct.apply_thread(thread);
        if let Some(in_thread) = open_view {
            open_inbox(s, tx);
            if in_thread {
                open_thread(s, tid.into(), tx);
            }
        }
    });
    settle(rt);
}

fn assert_message_author(rt: &Runtime<State>, msg_id: &str, expected: &str) {
    let msg_key = format!("direct-msg-{msg_id}");
    let author_key = format!("direct-msg-author-{msg_id}");
    let elements = rt.elements();
    let msg_prefix = elements
        .iter()
        .find(|el| !el.exiting && el.key.as_deref() == Some(msg_key.as_str()))
        .map(|el| format!("{}/", el.path))
        .unwrap_or_else(|| panic!("missing `{msg_key}` in element tree"));
    let author = elements
        .iter()
        .find(|el| {
            !el.exiting
                && el.key.as_deref() == Some(author_key.as_str())
                && el.path.starts_with(&msg_prefix)
        })
        .unwrap_or_else(|| panic!("missing `{author_key}` inside `{msg_key}`"));
    assert!(
        author.text.as_deref().unwrap_or("").is_empty(),
        "`{author_key}` should render an icon without visible author text"
    );
    let tree = rt.accessibility_json();
    let node =
        find_node(&tree, &author_key).unwrap_or_else(|| panic!("missing a11y `{author_key}`"));
    assert_eq!(node["role"], "image", "`{author_key}` role");
    assert_eq!(node["name"], expected, "`{author_key}` accessible label");
}

#[test]
fn desktop_window_drags_resizes_guards_scope_and_keeps_keyboard_and_a11y() {
    let mut rt = desktop_runtime((1100.0, 800.0));
    mount_pair(
        &mut rt,
        "dth_drag",
        "Deploy",
        Some("Orion"),
        ("dmsg_a", "dmsg_u"),
        None,
    );
    rt.click(theme::ANCHOR);
    settle(&mut rt);

    let tree = rt.accessibility_json();
    assert_role(&tree, theme::PANEL_KEY, "dialog");
    assert_role(&tree, theme::CLOSE_KEY, "button");
    assert_role(&tree, "direct-thread-row-dth_drag", "button");
    assert_eq!(rt.presented_focus_key(), Some(theme::CLOSE_KEY));

    let (hx0, hy0) = rt.find(theme::DRAG_HANDLE_KEY).unwrap();
    let (lx0, _) = rt.find(theme::RESIZE_LEFT_KEY).unwrap();
    let (rx0, _) = rt.find(theme::RESIZE_RIGHT_KEY).unwrap();
    hit(&rt, hx0, hy0, theme::DRAG_HANDLE_KEY);
    hit(&rt, lx0, hy0, theme::RESIZE_LEFT_KEY);
    hit(&rt, rx0, hy0, theme::RESIZE_RIGHT_KEY);

    // Scope guard ignores drag and resize bound to a stale input scope before rebuild.
    rt.state.renew_scope();
    drag_at(&mut rt, hx0, hy0, -140.0, 80.0);
    moved(
        &rt,
        theme::DRAG_HANDLE_KEY,
        (hx0 - 140.0, hy0 + 80.0),
        (hx0, hy0),
    );
    rt.state.renew_scope();
    drag_at(&mut rt, lx0, hy0, -140.0, 0.0);
    moved(&rt, theme::RESIZE_LEFT_KEY, (lx0 - 140.0, hy0), (lx0, hy0));
    rt.update(|_, tx| tx.instant());
    settle(&mut rt);

    // Widen from the left edge while pinning the right edge and preserving focus.
    drag_at(&mut rt, lx0, hy0, -100.0, 0.0);
    let lx1 = lx0 - 100.0;
    moved(&rt, theme::RESIZE_LEFT_KEY, (lx0, hy0), (lx1, hy0));
    hit(&rt, rx0, hy0, theme::RESIZE_RIGHT_KEY);
    assert_eq!(rt.presented_focus_key(), Some(theme::CLOSE_KEY));

    // Drag left and down; handles and rows move together without stealing focus.
    let (hx1, hy1) = rt.find(theme::DRAG_HANDLE_KEY).unwrap();
    let (row_x, row_y) = rt.find("direct-thread-row-dth_drag").unwrap();
    drag_at(&mut rt, hx1, hy1, -200.0, 140.0);
    let (hy2, lx2, rx2) = (hy1 + 140.0, lx1 - 200.0, rx0 - 200.0);
    moved(&rt, theme::DRAG_HANDLE_KEY, (hx1, hy1), (hx1 - 200.0, hy2));
    hit(&rt, lx2, hy2, theme::RESIZE_LEFT_KEY);
    hit(&rt, rx2, hy2, theme::RESIZE_RIGHT_KEY);
    assert_eq!(rt.presented_focus_key(), Some(theme::CLOSE_KEY));

    // Widen from the right edge while pinning the left edge (still below split breakpoint).
    drag_at(&mut rt, rx2, hy2, 60.0, 0.0);
    let rx3 = rx2 + 60.0;
    moved(&rt, theme::RESIZE_RIGHT_KEY, (rx2, hy2), (rx3, hy2));
    hit(&rt, lx2, hy2, theme::RESIZE_LEFT_KEY);

    // Clicking the moved thread row opens the thread and preserves placement across view switch.
    let row2 = (row_x - 200.0, row_y + 140.0);
    moved(&rt, "direct-thread-row-dth_drag", (row_x, row_y), row2);
    click_at(&mut rt, row2.0, row2.1);
    assert_eq!(rt.state.shell.direct.view, View::Thread("dth_drag".into()));
    hit(&rt, lx2, hy2, theme::RESIZE_LEFT_KEY);
    hit(&rt, rx3, hy2, theme::RESIZE_RIGHT_KEY);

    // Keyboard focus order and accessibility stay intact in Thread view (handles skipped).
    assert_role(&rt.accessibility_json(), theme::BACK_KEY, "button");
    assert_eq!(rt.presented_focus_key(), Some(theme::BACK_KEY));
    press_key(&mut rt, Key::Tab, false);
    assert_eq!(rt.presented_focus_key(), Some(theme::OPEN_CONVERSATION_KEY));
    press_key(&mut rt, Key::Tab, false);
    assert_eq!(rt.presented_focus_key(), Some(theme::CLOSE_KEY));
    press_key(&mut rt, Key::Tab, true);
    assert_eq!(rt.presented_focus_key(), Some(theme::OPEN_CONVERSATION_KEY));
    press_key(&mut rt, Key::Tab, true);
    assert_eq!(rt.presented_focus_key(), Some(theme::BACK_KEY));

    // Dragging past the viewport edge clamps so Back stays clickable inside the viewport.
    let (hx_t, hy_t) = rt.find(theme::DRAG_HANDLE_KEY).unwrap();
    drag_at(&mut rt, hx_t, hy_t, -2000.0, -2000.0);
    miss(&rt, hx_t, hy_t, theme::DRAG_HANDLE_KEY);
    rt.click(theme::BACK_KEY);
    settle(&mut rt);
    assert_eq!(rt.state.shell.direct.view, View::Inbox);
    assert_eq!(rt.presented_focus_key(), Some("direct-thread-row-dth_drag"));

    // Enter reopens the thread; Escape steps back to Inbox, then closes to the trigger.
    press_key(&mut rt, Key::Enter, false);
    assert_eq!(rt.state.shell.direct.view, View::Thread("dth_drag".into()));
    assert_eq!(rt.presented_focus_key(), Some(theme::BACK_KEY));
    press_key(&mut rt, Key::Escape, false);
    assert!(is_open(&rt.state));
    assert_eq!(rt.state.shell.direct.view, View::Inbox);
    press_key(&mut rt, Key::Escape, false);
    assert!(!is_open(&rt.state));
    assert_eq!(rt.presented_focus_key(), Some(theme::ANCHOR));
}

#[test]
fn first_gesture_cancel_non_finite_delta_and_double_click_reset() {
    // 1. First drag gesture: cancel restores the original point so clicking it opens the thread.
    let mut rt = desktop_runtime((1100.0, 800.0));
    mount_pair(
        &mut rt,
        "dth_c",
        "Cancel",
        Some("Orion"),
        ("a", "u"),
        Some(false),
    );
    let (hx, hy) = rt.find(theme::DRAG_HANDLE_KEY).unwrap();
    let (row_x, row_y) = rt.find("direct-thread-row-dth_c").unwrap();
    begin_drag(&mut rt, hx, hy, -240.0, 160.0);
    hit(&rt, hx - 240.0, hy + 160.0, theme::DRAG_HANDLE_KEY);
    miss(&rt, row_x, row_y, "direct-thread-row-dth_c");
    rt.cancel_pointer();
    rt.frame(1.0 / 60.0);
    hit(&rt, hx, hy, theme::DRAG_HANDLE_KEY);
    hit(&rt, row_x, row_y, "direct-thread-row-dth_c");
    click_at(&mut rt, row_x, row_y);
    assert_eq!(rt.state.shell.direct.view, View::Thread("dth_c".into()));

    // 2. First resize gesture: non-finite delta is ignored and cancel restores Back on one frame.
    let mut rt = desktop_runtime((1100.0, 800.0));
    mount_pair(
        &mut rt,
        "dth_r",
        "Resize",
        Some("Orion"),
        ("a", "u"),
        Some(true),
    );
    let (lx, rx, bx, by) = thread_anchors(&rt);
    begin_drag(&mut rt, lx, by, -160.0, 0.0);
    moved(&rt, theme::RESIZE_LEFT_KEY, (lx, by), (lx - 160.0, by));
    moved(&rt, theme::BACK_KEY, (bx, by), (bx - 160.0, by));
    hit(&rt, rx, by, theme::RESIZE_RIGHT_KEY);

    rt.update(|s, tx| {
        for delta in [f32::NAN, f32::INFINITY] {
            theme::resize_width(
                &mut s.shell.direct.floating,
                WindowResize::Move(ResizeEdge::Left, delta),
                tx,
            );
        }
    });
    rt.frame(1.0 / 60.0);
    hit(&rt, lx - 160.0, by, theme::RESIZE_LEFT_KEY);
    hit(&rt, bx - 160.0, by, theme::BACK_KEY);

    rt.cancel_pointer();
    rt.frame(1.0 / 60.0);
    hit(&rt, lx, by, theme::RESIZE_LEFT_KEY);
    hit(&rt, rx, by, theme::RESIZE_RIGHT_KEY);
    hit(&rt, bx, by, theme::BACK_KEY);
    click_at(&mut rt, bx, by);
    assert_eq!(rt.state.shell.direct.view, View::Inbox);

    // 3. First committed resize gesture: narrowing clamps and double-click resets on one frame.
    let mut rt = desktop_runtime((1100.0, 800.0));
    mount_pair(
        &mut rt,
        "dth_rs",
        "Reset",
        Some("Orion"),
        ("a", "u"),
        Some(true),
    );
    let (lx, rx, bx, by) = thread_anchors(&rt);
    drag_at(&mut rt, lx, by, 300.0, 0.0);
    miss(&rt, lx, by, theme::RESIZE_LEFT_KEY);
    miss(&rt, lx + 300.0, by, theme::RESIZE_LEFT_KEY);
    miss(&rt, bx, by, theme::BACK_KEY);
    hit(&rt, rx, by, theme::RESIZE_RIGHT_KEY);
    let (nlx, nly) = rt.find(theme::RESIZE_LEFT_KEY).unwrap();
    hit(&rt, nlx, nly, theme::RESIZE_LEFT_KEY);

    double_click_at(&mut rt, nlx, nly);
    moved(&rt, theme::RESIZE_LEFT_KEY, (nlx, nly), (lx, by));
    hit(&rt, rx, by, theme::RESIZE_RIGHT_KEY);
    hit(&rt, bx, by, theme::BACK_KEY);
    click_at(&mut rt, bx, by);
    assert_eq!(rt.state.shell.direct.view, View::Inbox);
}

#[test]
fn authors_hebrew_rtl_gestures_and_mobile_sheet_actions() {
    // 1. French desktop (LTR): each message displays the expected author in its own subtree.
    let mut fr = runtime_with(french, (1100.0, 800.0));
    mount_pair(
        &mut fr,
        "dth_fr",
        "Point rapide",
        Some("Orion"),
        ("agent", "user"),
        Some(true),
    );
    assert_message_author(&fr, "agent", "Orion");
    assert_message_author(&fr, "user", "Vous");

    // 2. Hebrew desktop (RTL): localized authors, drag, both-edge resize, and usable Back action.
    let mut he = runtime_with(hebrew, (1100.0, 800.0));
    mount_pair(&mut he, "dth_he", "", None, ("a_he", "u_he"), Some(true));
    assert_message_author(&he, "u_he", "אתה");
    assert_message_author(&he, "a_he", "סוכן");

    let (hx, hy) = he.find(theme::DRAG_HANDLE_KEY).unwrap();
    let (lx, rx, bx, by) = thread_anchors(&he);
    drag_at(&mut he, hx, hy, 220.0, 90.0);
    let (hy2, lx2, rx2) = (hy + 90.0, lx + 220.0, rx + 220.0);
    moved(&he, theme::DRAG_HANDLE_KEY, (hx, hy), (hx + 220.0, hy2));
    moved(&he, theme::BACK_KEY, (bx, by), (bx + 220.0, by + 90.0));

    drag_at(&mut he, lx2, hy2, -100.0, 0.0);
    let lx3 = lx2 - 100.0;
    moved(&he, theme::RESIZE_LEFT_KEY, (lx2, hy2), (lx3, hy2));
    hit(&he, rx2, hy2, theme::RESIZE_RIGHT_KEY);

    drag_at(&mut he, rx2, hy2, 60.0, 0.0);
    moved(&he, theme::RESIZE_RIGHT_KEY, (rx2, hy2), (rx2 + 60.0, hy2));
    hit(&he, lx3, hy2, theme::RESIZE_LEFT_KEY);
    he.click(theme::BACK_KEY);
    assert_eq!(he.state.shell.direct.view, View::Inbox);

    // 3. Mobile viewport (<= 720px): no desktop handles, clear authors, and sheet actions work.
    let mut mobile = runtime_with(french, (390.0, 844.0));
    mount_pair(
        &mut mobile,
        "dth_mob",
        "Mobile",
        Some("Orion"),
        ("am", "um"),
        Some(false),
    );
    let no_handles = |rt: &Runtime<State>| {
        assert!(
            rt.find(theme::DRAG_HANDLE_KEY).is_none()
                && rt.find(theme::RESIZE_LEFT_KEY).is_none()
                && rt.find(theme::RESIZE_RIGHT_KEY).is_none()
        );
    };
    no_handles(&mobile);
    mobile.click("direct-thread-row-dth_mob");
    settle(&mut mobile);
    assert_eq!(
        mobile.state.shell.direct.view,
        View::Thread("dth_mob".into())
    );
    no_handles(&mobile);
    assert_message_author(&mobile, "am", "Orion");
    assert_message_author(&mobile, "um", "Vous");

    mobile.click(theme::BACK_KEY);
    assert_eq!(mobile.state.shell.direct.view, View::Inbox);
    mobile.click(theme::CLOSE_KEY);
    assert!(!is_open(&mobile.state));
}

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
#[test]
fn native_desktop_window_inbox_top_scrolling_delivery_badges_and_agent_header() {
    use rune::WindowHandle;
    use std::sync::Arc;

    let ready_window = |key: &'static str| {
        let handle = WindowHandle::new(key);
        handle.bind_callback(Arc::new(|_| {}), 0);
        handle.set_ready(true);
        handle
    };

    let mut main = runtime_with(french, (1100.0, 800.0));
    let mut failed_msg = user_msg("dth_orion", "u_fail", "Retry me");
    failed_msg.delivery.as_mut().unwrap().status = DeliveryStatus::Failed;
    let mut pending_msg = user_msg("dth_orion", "u_pend", "Sending");
    pending_msg.delivery.as_mut().unwrap().status = DeliveryStatus::Pending;

    let mut orion_messages = Vec::new();
    for idx in 0..16 {
        orion_messages.push(agent_msg(
            "dth_orion",
            &format!("a_orion_{idx}"),
            MessageKind::Update,
            &format!(
                "Message de suivi {idx} avec suffisamment de contenu pour déborder de la fenêtre."
            ),
            vec![],
            None,
        ));
    }
    orion_messages.push(user_msg("dth_orion", "u_ok", "OK"));
    orion_messages.push(pending_msg);
    orion_messages.push(failed_msg);

    let mut orion = make_thread("dth_orion", "Point rapide", 1, orion_messages);
    orion.label = Some("Orion".into());

    let mut marc = make_thread(
        "dth_marc",
        "Marc",
        2,
        vec![agent_msg(
            "dth_marc",
            "a_marc",
            MessageKind::Update,
            "Campagne prête",
            vec![],
            None,
        )],
    );
    marc.label = Some("Marc".into());
    marc.updated_at = 1_700_000_090_000;

    main.update(|s, _| {
        s.preview.window = Some(ready_window("main"));
        s.shell.direct.native.handle = Some(ready_window(theme::WINDOW_KEY));
        s.shell.direct.apply_thread(orion);
        s.shell.direct.apply_thread(marc);
    });
    settle(&mut main);

    // Clicking the trigger opens Direct in the native OS window without blocking main shortcuts.
    main.click(theme::ANCHOR);
    settle(&mut main);
    assert!(is_open(&main.state));
    assert!(!blocks_shell_shortcuts(&main.state));
    assert!(main.find(theme::PANEL_KEY).is_none());

    // Mount the shared native window at desktop default size -> single-column Inbox at top.
    let state = std::mem::replace(&mut main.state, crate::init());
    let mut win = Runtime::new(
        state,
        |s, cx| crate::strings::with_locale("fr", || window::content(s, cx)),
        theme::NATIVE_DEFAULT_SIZE,
        Env::new(false, 1.0),
    );
    settle(&mut win);
    assert!(win.find("direct-inbox-body").is_some());
    assert!(win.find(theme::CLOSE_KEY).is_none());

    // Thread rows must sit near the top right below the filter bar (never pushed to the bottom).
    let (_, marc_y) = win.find("direct-thread-row-dth_marc").unwrap();
    let (_, orion_y) = win.find("direct-thread-row-dth_orion").unwrap();
    assert!(
        marc_y < orion_y && marc_y < 160.0 && orion_y < 240.0,
        "inbox rows must sit at the top of the scroll viewport (marc_y={marc_y}, orion_y={orion_y})"
    );

    // Open Marc: deduplicated agent name in header, Back button returns to Inbox.
    win.click("direct-thread-row-dth_marc");
    settle(&mut win);
    assert_eq!(win.state.shell.direct.view, View::Thread("dth_marc".into()));
    assert!(win.find(theme::BACK_KEY).is_some());
    assert!(win.find("direct-thread-header").is_some());
    assert!(win.find("direct-thread-body-dth_marc").is_some());
    let marc_headers: Vec<String> = win
        .elements()
        .iter()
        .filter(|el| !el.exiting && el.key.as_deref() == Some(theme::AGENT_HEADER_KEY))
        .filter_map(|el| el.text.clone())
        .collect();
    assert_eq!(marc_headers, vec!["Marc"]);

    win.click(theme::BACK_KEY);
    settle(&mut win);
    assert_eq!(win.state.shell.direct.view, View::Inbox);

    // Open Orion: agent label shown alongside title, Failed-only delivery badge, and scrollable body.
    win.click("direct-thread-row-dth_orion");
    settle(&mut win);
    assert_eq!(
        win.state.shell.direct.view,
        View::Thread("dth_orion".into())
    );
    assert!(win.find("direct-thread-body-dth_orion").is_some());
    let orion_headers: Vec<String> = win
        .elements()
        .iter()
        .filter(|el| !el.exiting && el.key.as_deref() == Some(theme::AGENT_HEADER_KEY))
        .filter_map(|el| el.text.clone())
        .collect();
    assert_eq!(orion_headers, vec!["Orion"]);

    // Delivered and Pending user messages show no delivery badge; Failed shows badge + retry.
    assert!(win.find("direct-delivery-u_ok").is_none());
    assert!(win.find("direct-delivery-u_pend").is_none());
    assert!(win.find("direct-delivery-u_fail").is_some());
    assert!(win.find("direct-retry-u_fail").is_some());

    // Overflowing thread opens stuck to the bottom (above the reply footer) and scrolls on wheel.
    let (_, footer_y) = win.find("direct-reply-footer").unwrap();
    let (_, fail_y_before) = win.find("direct-msg-u_fail").unwrap();
    assert!(
        fail_y_before < footer_y,
        "latest message must be visible above reply footer on stick_bottom (fail_y={fail_y_before}, footer_y={footer_y})"
    );
    win.wheel(220.0, 260.0, 480.0);
    settle(&mut win);
    let (_, fail_y_after) = win.find("direct-msg-u_fail").unwrap();
    assert!(
        fail_y_after > fail_y_before + 40.0,
        "mouse wheel up must scroll thread messages down (before={fail_y_before}, after={fail_y_after})"
    );

    // Escape steps back to Inbox without closing the OS window.
    press_key(&mut win, Key::Escape, false);
    assert!(is_open(&win.state));
    assert_eq!(win.state.shell.direct.view, View::Inbox);
    assert!(win.find("direct-inbox-body").is_some());

    // OS close under `.keep_running()` hides the live handle (`!is_closed()`) and preserves it
    // so reopening reuses the warm host instead of colliding on `WINDOW_KEY`.
    let original_mount = win.state.shell.direct.native.mount;
    win.update(|s, tx| {
        assert_eq!(
            window::close_request(s, tx),
            rune_theme_codenomad::shell::CloseResponse::Close
        );
        window::closed(s, tx);
    });
    assert!(!is_open(&win.state));
    assert!(
        win.state.shell.direct.native.handle.is_some(),
        "live keep_running handle must stay attached after OS hide/close"
    );
    win.update(|s, tx| open_inbox(s, tx));
    assert!(is_open(&win.state));
    assert_eq!(
        win.state.shell.direct.native.mount, original_mount,
        "reopen must reuse the warm handle instead of spawning a duplicate window"
    );

    // A non-fatal recreate failure (`!is_closed() && failure().is_some()`) closes Direct in
    // `window::sync` while preserving the handle so a subsequent reopen retries on the same host.
    let live_handle = win.state.shell.direct.native.handle.clone().unwrap();
    live_handle.set_failure(Some("recreate failed".into()));
    let mut synced = false;
    win.update(|s, tx| {
        synced = window::sync(s, tx);
    });
    assert!(synced);
    assert!(!is_open(&win.state));
    assert!(win.state.shell.direct.native.handle.is_some());
    win.update(|s, tx| open_inbox(s, tx));
    assert!(is_open(&win.state));
    assert_eq!(win.state.shell.direct.native.mount, original_mount);
    let mut retry_synced = true;
    win.update(|s, tx| {
        retry_synced = window::sync(s, tx);
    });
    assert!(
        !retry_synced,
        "stale failure must be cleared on retry before WakeEvent::Open runs"
    );
    assert!(is_open(&win.state));

    // A fresh failure after retry is still caught by `window::sync`.
    live_handle.set_failure(Some("second recreate failed".into()));
    let mut second_synced = false;
    win.update(|s, tx| {
        second_synced = window::sync(s, tx);
    });
    assert!(second_synced);
    assert!(!is_open(&win.state));
    assert!(win.state.shell.direct.native.handle.is_some());
    win.update(|s, tx| open_inbox(s, tx));
    assert!(is_open(&win.state));

    // Permanently closed handle clears `native.handle` in `window::sync`.
    live_handle.mark_closed(None);
    let mut closed_synced = false;
    win.update(|s, tx| {
        closed_synced = window::sync(s, tx);
    });
    assert!(closed_synced);
    assert!(!is_open(&win.state));
    assert!(win.state.shell.direct.native.handle.is_none());
}
