use super::*;
use crate::gallery::shell::fixture;
use codenomad_client::direct::{
    Choice, DeliveryState, DeliveryStatus, MessageKind, Sender, ThreadTarget,
};
use rune::{Cx, El, Env, Key, KeyEvent, Mods, Runtime};

fn english(s: &State, cx: &mut Cx<State>) -> El {
    crate::strings::with_locale("en", || crate::view(s, cx))
}

fn settle(rt: &mut Runtime<State>) {
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
}

fn click(rt: &mut Runtime<State>, key: &str) {
    let (x, y) = rt
        .find(key)
        .unwrap_or_else(|| panic!("missing `{key}` in element tree"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(rt);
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

fn focused_key(rt: &Runtime<State>) -> Option<String> {
    rt.elements()
        .into_iter()
        .find(|e| e.focused)
        .and_then(|e| e.key)
}

fn make_thread(id: &str, title: &str, unread: u32, messages: Vec<DirectMessage>) -> DirectThread {
    let needs_reply = messages
        .iter()
        .rposition(|m| {
            m.sender == Sender::Agent
                && matches!(m.kind, MessageKind::Question | MessageKind::Decision)
        })
        .is_some_and(|idx| {
            !messages[idx + 1..].iter().any(|m| {
                m.sender == Sender::User
                    && m.delivery
                        .as_ref()
                        .is_some_and(|d| d.status == DeliveryStatus::Delivered)
            })
        });
    DirectThread {
        id: id.into(),
        target: ThreadTarget {
            session_id: format!("ses_{id}"),
            directory: "D:/CodeNomad".into(),
            mission_id: Some("msn_test".into()),
        },
        title: title.into(),
        label: Some("Orion".into()),
        unread_count: unread,
        needs_reply,
        last_read_message_id: None,
        created_at: 1_700_000_000_000,
        updated_at: 1_700_000_060_000,
        messages,
    }
}

fn agent_msg(
    tid: &str,
    mid: &str,
    kind: MessageKind,
    text: &str,
    choices: Vec<Choice>,
    source_ref: Option<SourceRef>,
) -> DirectMessage {
    DirectMessage {
        id: mid.into(),
        thread_id: tid.into(),
        sender: Sender::Agent,
        kind,
        text: text.into(),
        choices,
        in_reply_to: None,
        choice_id: None,
        source_ref,
        client_message_id: None,
        device_id: None,
        created_at: 1_700_000_060_000,
        delivery: None,
    }
}

fn desktop_runtime(size: (f32, f32)) -> Runtime<State> {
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
    let mut rt = Runtime::new(state, english, size, Env::new(false, 1.0));
    settle(&mut rt);
    rt
}

#[test]
fn tab_strip_places_direct_between_notifications_and_remote_and_handles_inbox_thread_escape_and_focus()
 {
    let mut rt = desktop_runtime((1100.0, 800.0));

    let bell_x = rt.find("notification-history-toggle").unwrap().0;
    let direct_x = rt.find(theme::ANCHOR).unwrap().0;
    let remote_x = rt.find("open-remote-control").unwrap().0;
    assert!(
        bell_x < direct_x && direct_x < remote_x,
        "Direct entry must sit between Notifications and Remote (bell={bell_x}, direct={direct_x}, remote={remote_x})"
    );

    let thread = make_thread(
        "dth_alpha",
        "Release check",
        2,
        vec![
            agent_msg(
                "dth_alpha",
                "dmsg_1",
                MessageKind::Update,
                "Build green",
                vec![],
                None,
            ),
            agent_msg(
                "dth_alpha",
                "dmsg_2",
                MessageKind::Decision,
                "Ship now?",
                vec![Choice {
                    id: "yes".into(),
                    label: "Ship".into(),
                }],
                Some(SourceRef {
                    kind: "mission-run".into(),
                    id: "run_42".into(),
                    version: Some("v1".into()),
                }),
            ),
        ],
    );
    rt.update(|s, _| s.shell.direct.apply_thread(thread));
    settle(&mut rt);

    assert!(
        rt.find(theme::BADGE_KEY).is_some(),
        "Direct unread badge must appear on trigger"
    );

    click(&mut rt, theme::ANCHOR);
    assert!(is_open(&rt.state));
    assert_eq!(rt.state.shell.direct.view, View::Inbox);
    assert!(rt.find("direct-thread-row-dth_alpha").is_some());

    // Inbox view must never mark a thread read.
    rt.update(|s, tx| {
        poll(s, tx);
    });
    assert!(
        rt.state.shell.direct.test_read_requests.is_empty(),
        "Inbox view must never mark a thread read"
    );

    // Open thread view -> renders dmsg_1 and dmsg_2 -> mark_read targets strictly dmsg_2.
    click(&mut rt, "direct-thread-row-dth_alpha");
    assert_eq!(rt.state.shell.direct.view, View::Thread("dth_alpha".into()));
    assert!(rt.find("direct-msg-dmsg_2").is_some());
    assert!(rt.find("direct-choice-dmsg_2-yes").is_some());

    rt.update(|s, tx| {
        poll(s, tx);
    });
    assert_eq!(
        rt.state.shell.direct.test_read_requests,
        vec![("dth_alpha".into(), Some("dmsg_2".into()))],
        "mark_read must target strictly the last displayed message ID"
    );

    // Type a draft, press Escape -> returns to Inbox while preserving the draft.
    rt.update(|s, _| {
        s.shell
            .direct
            .drafts
            .insert("dth_alpha".into(), TextEdit::new("Hold until staging"));
    });
    settle(&mut rt);
    press_key(&mut rt, Key::Escape);
    assert!(is_open(&rt.state));
    assert_eq!(rt.state.shell.direct.view, View::Inbox);
    assert_eq!(
        rt.state
            .shell
            .direct
            .drafts
            .get("dth_alpha")
            .map(|d| d.text.as_str()),
        Some("Hold until staging"),
        "switching back to Inbox must preserve per-thread draft"
    );

    // Second Escape from Inbox closes Direct and restores focus to trigger.
    press_key(&mut rt, Key::Escape);
    assert!(!is_open(&rt.state));
    assert_eq!(
        focused_key(&rt).as_deref(),
        Some(theme::ANCHOR),
        "closing Direct on desktop must restore focus to its trigger"
    );
    assert_eq!(
        rt.state
            .shell
            .direct
            .drafts
            .get("dth_alpha")
            .map(|d| d.text.as_str()),
        Some("Hold until staging"),
        "closing Direct must preserve per-thread draft"
    );
}

#[test]
fn choice_reply_preserves_source_ref_and_failed_retry_reuses_client_message_id() {
    let mut rt = desktop_runtime((1100.0, 800.0));
    let src = SourceRef {
        kind: "mission-run".into(),
        id: "run_99".into(),
        version: Some("v2".into()),
    };
    let thread = make_thread(
        "dth_beta",
        "Mission gate",
        1,
        vec![
            agent_msg(
                "dth_beta",
                "dmsg_ask",
                MessageKind::Decision,
                "Approve rollout?",
                vec![Choice {
                    id: "approve".into(),
                    label: "Approve".into(),
                }],
                Some(src.clone()),
            ),
            DirectMessage {
                id: "dmsg_fail".into(),
                thread_id: "dth_beta".into(),
                sender: Sender::User,
                kind: MessageKind::Reply,
                text: "Previous attempt".into(),
                choices: vec![],
                in_reply_to: Some("dmsg_ask".into()),
                choice_id: None,
                source_ref: Some(src.clone()),
                client_message_id: Some("cid-stable-123".into()),
                device_id: None,
                created_at: 1_700_000_070_000,
                delivery: Some(DeliveryState {
                    status: DeliveryStatus::Failed,
                    opencode_message_id: "msg_1".into(),
                    delivered_at: None,
                    error: Some("offline".into()),
                    attempts: 1,
                }),
            },
        ],
    );
    rt.update(|s, tx| {
        s.shell.direct.apply_thread(thread);
        open_inbox(s, tx);
        open_thread(s, "dth_beta".into(), tx);
    });
    settle(&mut rt);

    click(&mut rt, "direct-choice-dmsg_ask-approve");
    assert_eq!(rt.state.shell.direct.test_reply_requests.len(), 1);
    let (tid, req) = &rt.state.shell.direct.test_reply_requests[0];
    assert_eq!(tid, "dth_beta");
    assert_eq!(req.in_reply_to.as_deref(), Some("dmsg_ask"));
    assert_eq!(req.choice_id.as_deref(), Some("approve"));
    assert_eq!(req.source_ref.as_ref(), Some(&src));

    rt.update(|s, _| {
        s.shell.direct.send_in_flight.clear();
    });
    settle(&mut rt);
    click(&mut rt, "direct-retry-dmsg_fail");
    assert_eq!(rt.state.shell.direct.test_reply_requests.len(), 2);
    let (_, retry_req) = &rt.state.shell.direct.test_reply_requests[1];
    assert_eq!(retry_req.client_message_id, "cid-stable-123");
    assert_eq!(retry_req.source_ref.as_ref(), Some(&src));
}

#[test]
fn keyboard_row_activation_read_wake_choice_retry_idempotency_concurrent_sends_and_stale_read_fence()
 {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    let mut rt = desktop_runtime((1100.0, 800.0));
    let wakes = Arc::new(AtomicUsize::new(0));
    let wakes_hook = wakes.clone();
    rt.update(|s, _| {
        s.wake = Arc::new(move || {
            wakes_hook.fetch_add(1, Ordering::SeqCst);
        });
    });

    let thread_a = make_thread(
        "dth_kbd_a",
        "Keyboard A",
        1,
        vec![agent_msg(
            "dth_kbd_a",
            "dmsg_a1",
            MessageKind::Decision,
            "Deploy A?",
            vec![Choice {
                id: "ok".into(),
                label: "OK".into(),
            }],
            None,
        )],
    );
    let thread_b = make_thread(
        "dth_kbd_b",
        "Keyboard B",
        1,
        vec![agent_msg(
            "dth_kbd_b",
            "dmsg_b1",
            MessageKind::Update,
            "Status B",
            vec![],
            None,
        )],
    );
    rt.update(|s, tx| {
        s.shell.direct.apply_thread(thread_a);
        s.shell.direct.apply_thread(thread_b);
        open_inbox(s, tx);
        tx.focus("direct-thread-row-dth_kbd_a", true);
    });
    settle(&mut rt);

    // 1. Pressing Enter on a focused Inbox row opens the thread and wakes the loop once for mark_read.
    wakes.store(0, Ordering::SeqCst);
    press_key(&mut rt, Key::Enter);
    assert_eq!(rt.state.shell.direct.view, View::Thread("dth_kbd_a".into()));
    assert_eq!(
        wakes.load(Ordering::SeqCst),
        1,
        "rendering an unread tail in Thread view must wake poll() once for mark_read"
    );

    // 2. Choice retry after transport failure reuses the exact same clientMessageId.
    click(&mut rt, "direct-choice-dmsg_a1-ok");
    let first_choice_cid = rt.state.shell.direct.test_reply_requests[0]
        .1
        .client_message_id
        .clone();
    // Simulate transport failure settling.
    let (fail_tx, fail_rx) = bounded(1);
    rt.update(|s, tx| {
        if let Some(flight) = s.shell.direct.send_in_flight.get_mut("dth_kbd_a") {
            flight.rx = fail_rx;
        }
        let _ = fail_tx.try_send(Err(Error::Unavailable));
        poll(s, tx);
    });
    settle(&mut rt);
    click(&mut rt, "direct-choice-dmsg_a1-ok");
    assert_eq!(
        rt.state.shell.direct.test_reply_requests[1]
            .1
            .client_message_id,
        first_choice_cid,
        "retrying a quick-reply choice after transport error must reuse clientMessageId"
    );

    // 3. Concurrent sends across threads stay isolated, and mid-flight draft edits are preserved.
    rt.update(|s, tx| {
        s.shell.direct.send_in_flight.clear();
        s.shell
            .direct
            .drafts
            .insert("dth_kbd_a".into(), TextEdit::new("Reply A"));
        s.shell
            .direct
            .drafts
            .insert("dth_kbd_b".into(), TextEdit::new("Reply B"));
        submit_draft_reply(s, tx);
        s.shell.direct.view = View::Thread("dth_kbd_b".into());
        submit_draft_reply(s, tx);
        // Edit Thread A's draft while its send is still in flight.
        s.shell.direct.drafts.insert(
            "dth_kbd_a".into(),
            TextEdit::new("Follow-up A typed mid-flight"),
        );
    });
    assert!(
        rt.state.shell.direct.is_sending("dth_kbd_a")
            && rt.state.shell.direct.is_sending("dth_kbd_b"),
        "concurrent sends in different threads must not overwrite each other"
    );
    let (ok_tx, ok_rx) = bounded(1);
    let settled_a = make_thread("dth_kbd_a", "Keyboard A", 0, vec![]);
    let settled_msg = agent_msg(
        "dth_kbd_a",
        "dmsg_done",
        MessageKind::Reply,
        "Reply A",
        vec![],
        None,
    );
    let _ = ok_tx.try_send(Ok(ReplyResponse {
        thread: settled_a,
        message: settled_msg,
        deduplicated: false,
    }));
    rt.update(|s, tx| {
        s.shell
            .direct
            .send_in_flight
            .get_mut("dth_kbd_a")
            .unwrap()
            .rx = ok_rx;
        poll(s, tx);
    });
    assert_eq!(
        rt.state
            .shell
            .direct
            .drafts
            .get("dth_kbd_a")
            .map(|d| d.text.as_str()),
        Some("Follow-up A typed mid-flight"),
        "settling a reply must not wipe follow-up text edited mid-flight"
    );

    // 4. Stale mark_read response must not clobber a newer cached thread snapshot.
    let stale_thread = make_thread(
        "dth_kbd_b",
        "Keyboard B",
        0,
        vec![agent_msg(
            "dth_kbd_b",
            "dmsg_b1",
            MessageKind::Update,
            "Status B",
            vec![],
            None,
        )],
    );
    let newer_thread = make_thread(
        "dth_kbd_b",
        "Keyboard B",
        1,
        vec![
            agent_msg(
                "dth_kbd_b",
                "dmsg_b1",
                MessageKind::Update,
                "Status B",
                vec![],
                None,
            ),
            agent_msg(
                "dth_kbd_b",
                "dmsg_b2",
                MessageKind::Update,
                "Newer B2",
                vec![],
                None,
            ),
        ],
    );
    let (read_tx, read_rx) = bounded(1);
    let _ = read_tx.try_send(Ok(stale_thread));
    rt.update(|s, tx| {
        let rev_before = s
            .shell
            .direct
            .thread_revisions
            .get("dth_kbd_b")
            .copied()
            .unwrap_or(0);
        s.shell.direct.read_in_flight = Some(InFlightRead {
            generation: s.shell.direct.generation,
            thread_id: "dth_kbd_b".into(),
            revision: rev_before,
            rx: read_rx,
        });
        // Newer detail arrives first, advancing revision and message count.
        s.shell.direct.apply_thread(newer_thread);
        poll(s, tx);
    });
    assert_eq!(
        rt.state.shell.direct.details["dth_kbd_b"].messages.len(),
        2,
        "stale mark_read response must never erase newer messages"
    );
    assert_eq!(
        rt.state.shell.direct.details["dth_kbd_b"].unread_count, 1,
        "stale mark_read response must never zero newer unread_count"
    );
}

#[test]
fn collapsed_overflow_menu_shows_direct_counter_and_restores_focus_to_overflow_trigger() {
    let mut rt = desktop_runtime((600.0, 800.0));
    let thread = make_thread(
        "dth_narrow",
        "Mobile check",
        3,
        vec![agent_msg(
            "dth_narrow",
            "dmsg_1",
            MessageKind::Update,
            "Ping",
            vec![],
            None,
        )],
    );
    rt.update(|s, _| s.shell.direct.apply_thread(thread));
    settle(&mut rt);

    assert!(rt.find(crate::shell::TAB_STRIP_MENU_TRIGGER).is_some());
    assert!(rt.find(theme::ANCHOR).is_none());
    assert!(
        rt.find("notification-bell-badge").is_some(),
        "collapsed trigger must show unread badge"
    );
    assert!(rt.a11y_json().contains("More actions · 3 unread"));

    click(&mut rt, crate::shell::TAB_STRIP_MENU_TRIGGER);
    assert!(rt.find("tab-strip-menu-direct").is_some());
    assert!(rt.a11y_json().contains("Direct · 3 unread"));

    click(&mut rt, "tab-strip-menu-direct");
    assert!(is_open(&rt.state));
    click(&mut rt, theme::CLOSE_KEY);
    assert!(!is_open(&rt.state));
    assert_eq!(
        focused_key(&rt).as_deref(),
        Some(crate::shell::TAB_STRIP_MENU_TRIGGER),
        "closing Direct while collapsed must return focus to overflow trigger"
    );
}

#[test]
fn collapsed_overflow_menu_uses_direct_as_last_item_without_remote_and_keeps_separate_counters() {
    use std::{
        io::{Read, Write},
        net::TcpListener,
        thread,
    };

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut buf = [0u8; 1024];
            let _ = stream.read(&mut buf);
            let body = r#"{"serverId":"srv-direct-last","apiContract":1,"capabilities":[]}"#;
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(reply.as_bytes());
        }
    });
    let backend = crate::backend::Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
    assert!(crate::platform::block_on(backend.attest_server()).is_ok());
    let _ = handle.join();

    let mut state = crate::init();
    fixture(&mut state);
    state.screen.launcher_mut().unwrap().connection = Some(backend.clone());
    state.shell.direct.bound = Some(backend.clone());
    state.shell.direct.list_loaded = true;
    let project = state.screen.launcher().unwrap().project.clone().unwrap();
    state.workspace = Some(crate::workspace::Ui::new());
    crate::workspace::opened(&mut state, &project);
    let mut rt = Runtime::new(state, english, (600.0, 800.0), Env::new(false, 1.0));
    settle(&mut rt);

    let notif_backend = backend.clone();
    rt.update(|s, tx| {
        crate::settings::notification_fixture(s);
        s.settings
            .shared
            .borrow_mut()
            .bind(Some(notif_backend.clone()));
        crate::settings::notification_test_config(
            s,
            serde_json::json!({"settings":{"notificationRouting":{
                "settings":{"screen":false,"history":true,"system":false}
            }}}),
        );
        s.notifications.record();
        crate::shell::notifications::emit_outcome(
            s,
            crate::shell::notifications::Category::Settings,
            None,
            "One bell notice",
            true,
        );
        crate::shell::notifications::poll(s, tx);
        s.shell.direct.apply_thread(make_thread(
            "dth_last",
            "Two direct msgs",
            2,
            vec![agent_msg(
                "dth_last",
                "dmsg_1",
                MessageKind::Update,
                "Hello",
                vec![],
                None,
            )],
        ));
        tx.focus(crate::shell::TAB_STRIP_MENU_TRIGGER, true);
    });
    settle(&mut rt);

    // Collapsed trigger sums both (1 + 2 = 3), while menu rows keep distinct counters (1 vs 2).
    assert!(rt.a11y_json().contains("More actions · 3 unread"));

    // Without remote-control capability, ArrowUp from overflow trigger focuses Direct as the last item.
    press_key(&mut rt, Key::Up);
    assert!(rt.state.shell.tab_strip_menu_open);
    assert_eq!(
        focused_key(&rt).as_deref(),
        Some("tab-strip-menu-direct"),
        "without Remote Control, Direct must become last_item_key"
    );
    assert!(rt.find("tab-strip-menu-remote").is_none());
    let a11y = rt.a11y_json();
    assert!(a11y.contains("Notification History · 1 unread"));
    assert!(a11y.contains("Direct · 2 unread"));
}

#[test]
fn round2_read_error_latch_backend_reset_unfocused_escape_stale_read_unbound_and_failed_choice() {
    let mut rt = desktop_runtime((1280.0, 800.0));

    // 1. Opening Direct without a bound backend does not stay stuck on "Loading..."
    rt.update(|s, tx| {
        if let Some(l) = s.screen.launcher_mut() {
            l.connection = None;
        }
        s.settings.shared.borrow_mut().bind(None);
        s.shell.direct.bound = None;
        s.shell.direct.list_loaded = false;
        s.shell.direct.list_dirty = false;
        assert!(active_backend(s).is_none());
        open_inbox(s, tx);
        assert!(
            !s.shell.direct.is_loading_list(),
            "opening Direct without an active backend must not spin on Loading"
        );
    });
    settle(&mut rt);
    assert!(
        !rt.a11y_json().contains("Loading"),
        "rendered Direct panel without an active backend must show empty state, not Loading"
    );
    rt.update(|s, tx| view::close(s, tx));
    settle(&mut rt);

    // Bind backend A and seed two threads.
    let backend_a = crate::backend::Backend::unauthenticated("http://127.0.0.1:4101/").unwrap();
    let backend_b = crate::backend::Backend::unauthenticated("http://127.0.0.1:4102/").unwrap();
    let t_a = make_thread(
        "dth_a",
        "Thread A",
        1,
        vec![agent_msg(
            "dth_a",
            "dmsg_a1",
            MessageKind::Decision,
            "Deploy now?",
            vec![Choice {
                id: "approve".into(),
                label: "Approve".into(),
            }],
            None,
        )],
    );
    let t_b = make_thread(
        "dth_b",
        "Thread B",
        1,
        vec![agent_msg(
            "dth_b",
            "dmsg_b1",
            MessageKind::Update,
            "Build finished",
            vec![],
            None,
        )],
    );

    rt.update(|s, tx| {
        if let Some(l) = s.screen.launcher_mut() {
            l.connection = Some(backend_a.clone());
        }
        poll(s, tx);
        s.shell.direct.list_in_flight = None;
        s.shell.direct.apply_thread(t_a.clone());
        s.shell.direct.apply_thread(t_b.clone());
        open_inbox(s, tx);
        open_thread(s, "dth_a".into(), tx);
        s.shell.direct.thread_dirty = None;
    });
    settle(&mut rt);

    // 2. Escape in Thread view steps back to Inbox even when clicking non-focusable content
    // leaves no child control focused (modal trap holds focus on `direct-panel`).
    click(&mut rt, "direct-msg-dmsg_a1");
    assert_eq!(focused_key(&rt).as_deref(), Some(theme::PANEL_KEY));
    press_key(&mut rt, Key::Escape);
    assert!(rt.state.shell.direct.opened);
    assert_eq!(
        rt.state.shell.direct.view,
        View::Inbox,
        "Escape without focus inside Thread view must return to Inbox, not close the panel"
    );

    // Re-enter Thread A and verify mark_read error latches last_read_sent (no tight retry loop).
    rt.update(|s, tx| {
        open_thread(s, "dth_a".into(), tx);
        s.shell.direct.thread_dirty = None;
    });
    settle(&mut rt);
    rt.update(|s, tx| {
        let generation = s.shell.direct.generation;
        let rev = *s.shell.direct.thread_revisions.get("dth_a").unwrap_or(&0);
        let (out, rx) = codenomad_client::bounded(1);
        out.try_send(Err(Error::Unavailable)).unwrap();
        s.shell
            .direct
            .last_read_sent
            .insert("dth_a".into(), "dmsg_a1".into());
        s.shell.direct.read_in_flight = Some(InFlightRead {
            generation,
            thread_id: "dth_a".into(),
            revision: rev,
            rx,
        });
        s.shell.direct.test_read_requests.clear();
        poll(s, tx);
        assert!(
            s.shell.direct.test_read_requests.is_empty() && s.shell.direct.read_in_flight.is_none(),
            "mark_read error must keep last_read_sent latched and not immediately re-dispatch"
        );
        // Explicit reload clears latch so recovery can retry once.
        request_reload(s, tx);
        assert!(s.shell.direct.last_read_sent.is_empty());
        s.shell.direct.list_dirty = false;
        s.shell.direct.thread_dirty = None;
    });

    // 3. Stale mark_read for Thread A after switching to uncached Thread B must NOT clobber thread_dirty.
    rt.update(|s, tx| {
        let generation = s.shell.direct.generation;
        let old_rev = *s.shell.direct.thread_revisions.get("dth_a").unwrap_or(&0);
        s.shell.direct.bump_thread_revision("dth_a");
        let (out, rx) = codenomad_client::bounded(1);
        out.try_send(Ok(t_a.clone())).unwrap();
        s.shell.direct.read_in_flight = Some(InFlightRead {
            generation,
            thread_id: "dth_a".into(),
            revision: old_rev,
            rx,
        });
        s.shell.direct.details.remove("dth_b");
        open_thread(s, "dth_b".into(), tx);
        // Drain read_in_flight while avoiding network spawn for thread_b by inspecting thread_in_flight.
        poll(s, tx);
        let fetched_tid = s
            .shell
            .direct
            .thread_in_flight
            .as_ref()
            .map(|(_, tid, _)| tid.as_str());
        assert_eq!(
            fetched_tid,
            Some("dth_b"),
            "stale mark_read for dth_a must not overwrite thread_dirty for newly opened dth_b"
        );
        s.shell.direct.thread_in_flight = None;
        s.shell.direct.list_in_flight = None;
        s.shell.direct.list_dirty = false;
    });

    // 4. Failed quick-reply choice on HTTP 200 (DeliveryStatus::Failed) preserves pending_choice_client_id.
    rt.update(|s, tx| {
        open_thread(s, "dth_a".into(), tx);
        s.shell.direct.thread_dirty = None;
        s.shell.direct.test_reply_requests.clear();
        submit_choice_reply(
            s,
            "dth_a".into(),
            "dmsg_a1".into(),
            "approve".into(),
            "Approve".into(),
            None,
            tx,
        );
        let cid1 = s.shell.direct.test_reply_requests[0]
            .1
            .client_message_id
            .clone();
        let failed_msg = DirectMessage {
            id: "dmsg_u1".into(),
            thread_id: "dth_a".into(),
            sender: Sender::User,
            kind: MessageKind::Reply,
            text: "Approve".into(),
            created_at: 2_000,
            choices: vec![],
            in_reply_to: Some("dmsg_a1".into()),
            choice_id: Some("approve".into()),
            source_ref: None,
            client_message_id: Some(cid1.clone()),
            device_id: None,
            delivery: Some(DeliveryState {
                status: DeliveryStatus::Failed,
                attempts: 1,
                opencode_message_id: String::new(),
                delivered_at: None,
                error: Some("drop".into()),
            }),
        };
        let mut t_failed = t_a.clone();
        t_failed.messages.push(failed_msg.clone());
        let generation = s.shell.direct.generation;
        let (out, rx) = codenomad_client::bounded(1);
        out.try_send(Ok(ReplyResponse {
            thread: t_failed,
            message: failed_msg,
            deduplicated: false,
        }))
        .unwrap();
        s.shell.direct.send_in_flight.get_mut("dth_a").unwrap().rx = rx;
        s.shell
            .direct
            .send_in_flight
            .get_mut("dth_a")
            .unwrap()
            .generation = generation;
        poll(s, tx);

        // Clicking the same choice button again must reuse cid1.
        submit_choice_reply(
            s,
            "dth_a".into(),
            "dmsg_a1".into(),
            "approve".into(),
            "Approve".into(),
            None,
            tx,
        );
        let cid2 = s.shell.direct.test_reply_requests[1]
            .1
            .client_message_id
            .clone();
        assert_eq!(
            cid1, cid2,
            "re-clicking a choice whose prior HTTP 200 returned DeliveryStatus::Failed must reuse clientMessageId"
        );
        s.shell.direct.send_in_flight.clear();
    });

    // 5. Switching to a different backend clears drafts, resets view to Inbox, and never probes Server B with Server A's thread ID.
    rt.update(|s, tx| {
        s.shell
            .direct
            .drafts
            .insert("dth_a".into(), TextEdit::new("secret server A draft"));
        if let Some(l) = s.screen.launcher_mut() {
            l.connection = Some(backend_b.clone());
        }
        poll(s, tx);
        assert_eq!(s.shell.direct.view, View::Inbox);
        assert!(s.shell.direct.drafts.is_empty());
        assert!(s.shell.direct.thread_dirty.is_none());
        assert!(s.shell.direct.thread_in_flight.is_none());
    });
}

#[test]
fn push_route_target_opens_direct_thread_and_ignores_expired_or_stale_tokens() {
    let mut rt = desktop_runtime((1100.0, 800.0));
    let thread = make_thread(
        "dth_push_1",
        "Push target",
        1,
        vec![agent_msg(
            "dth_push_1",
            "dmsg_p1",
            MessageKind::Update,
            "Deploy ready",
            vec![],
            None,
        )],
    );

    // 1. Resolved DirectMessage route opens Direct straight into the target thread.
    rt.update(|s, tx| {
        s.shell.direct.apply_thread(thread);
        let generation = s.shell.direct.generation;
        let (out, rx) = codenomad_client::bounded(1);
        out.try_send(Ok(Some(PushRouteTarget {
            kind: PushAlertKind::DirectMessage,
            thread_id: Some("dth_push_1".into()),
            workspace_id: None,
            session_id: None,
        })))
        .unwrap();
        s.shell.direct.push_route_in_flight = Some((generation, rx));
        poll(s, tx);
        assert!(s.shell.direct.opened);
        assert_eq!(s.shell.direct.view, View::Thread("dth_push_1".into()));
    });

    // 2. Expired (Ok(None)) route token drops cleanly without re-queuing or closing current UI.
    rt.update(|s, tx| {
        view::close(s, tx);
        let generation = s.shell.direct.generation;
        let (out, rx) = codenomad_client::bounded(1);
        out.try_send(Ok(None)).unwrap();
        s.shell.direct.push_route_in_flight = Some((generation, rx));
        poll(s, tx);
        assert!(!s.shell.direct.opened);
        assert!(s.shell.direct.pending_push_route.is_none());
        assert!(s.shell.direct.push_route_in_flight.is_none());
    });

    // 3. Opening from push closes the web settings overlay so the Direct thread is visible,
    //    and pairing loss clears queued/in-flight push routes.
    rt.update(|s, tx| {
        crate::settings::set_web_shown_for_test(s, true);
        s.shell.direct.pending_push_route = Some("rtok_0123456789abcdef_pending".into());
        crate::chat::events::connection::on_pairing_lost(s);
        assert!(s.shell.direct.pending_push_route.is_none());
        assert!(s.shell.direct.push_route_in_flight.is_none());

        open_from_push(
            s,
            PushRouteTarget {
                kind: PushAlertKind::DirectMessage,
                thread_id: Some("dth_push_1".into()),
                workspace_id: None,
                session_id: None,
            },
            tx,
        );
        assert!(!crate::settings::web_shown_for_test(s));
        assert!(s.shell.direct.opened);
        assert_eq!(s.shell.direct.view, View::Thread("dth_push_1".into()));
    });
}
