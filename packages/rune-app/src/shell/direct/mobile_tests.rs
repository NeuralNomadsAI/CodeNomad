//! Full-screen phone messenger layout, inbox search/navigation, and reply destination safety.
use super::{
    View, open_inbox, open_thread,
    tests::{agent_msg, make_thread},
    *,
};
use codenomad_client::direct::MessageKind;
use rune::{Cx, El, Env, Key, KeyEvent, Mods, Runtime, TextEdit};

fn english(s: &State, cx: &mut Cx<State>) -> El {
    crate::strings::with_locale("en", || crate::view(s, cx))
}

fn settle(rt: &mut Runtime<State>) {
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
}

fn phone_runtime(size: (f32, f32)) -> Runtime<State> {
    let mut state = crate::init();
    crate::gallery::shell::fixture(&mut state);
    state.shell.touch_override = true;
    let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    if let Some(l) = state.screen.launcher_mut() {
        l.connection = Some(backend.clone());
    }
    state.shell.direct.bound = Some(backend);
    state.shell.direct.list_loaded = true;
    let project = state.screen.launcher().unwrap().project.clone().unwrap();
    state.workspace = Some(crate::workspace::Ui::new());
    crate::workspace::opened(&mut state, &project);
    let mut rt = Runtime::new(state, english, size, Env::new(true, 1.0));
    settle(&mut rt);
    rt
}

fn rect_of(rt: &Runtime<State>, key: &str) -> [f32; 4] {
    rt.elements()
        .iter()
        .find(|el| !el.exiting && el.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("missing element `{key}`"))
        .rect
}

fn assert_full_screen(rt: &Runtime<State>, expected: (f32, f32)) {
    let [x, y, w, h] = rect_of(rt, theme::PANEL_KEY);
    assert!(
        x.abs() <= 1.0
            && y.abs() <= 1.0
            && (w - expected.0).abs() <= 1.0
            && (h - expected.1).abs() <= 1.0,
        "expected full screen {expected:?}, got [{x}, {y}, {w}, {h}]"
    );
    assert!(rt.find(theme::DRAG_HANDLE_KEY).is_none());
    assert!(rt.find(theme::RESIZE_LEFT_KEY).is_none());
    assert!(rt.find(theme::RESIZE_RIGHT_KEY).is_none());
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

#[test]
fn phone_portrait_and_landscape_fill_screen_and_reflow_for_keyboard() {
    let thread = make_thread(
        "dth_phone",
        "Deploy",
        0,
        vec![agent_msg(
            "dth_phone",
            "dmsg_1",
            MessageKind::Update,
            "Ready to ship",
            vec![],
            None,
        )],
    );

    // Portrait phone fills the full viewport, keeps outside taps from closing, and resizes for keyboard.
    let mut rt = phone_runtime((390.0, 844.0));
    rt.update(|s, tx| {
        s.shell.direct.apply_thread(thread.clone());
        open_inbox(s, tx);
    });
    settle(&mut rt);
    assert_full_screen(&rt, (390.0, 844.0));

    // Pressing the bottom-most empty area inside the screen does not dismiss it.
    rt.pointer_down(10.0, 830.0);
    rt.pointer_up(10.0, 830.0);
    settle(&mut rt);
    assert!(is_open(&rt.state));

    rt.update(|s, tx| open_thread(s, "dth_phone".into(), tx));
    settle(&mut rt);
    assert_full_screen(&rt, (390.0, 844.0));

    // Simulate soft keyboard shrinking the viewport height.
    rt.set_viewport((390.0, 360.0), 1.0);
    settle(&mut rt);
    assert_full_screen(&rt, (390.0, 360.0));
    let footer = rect_of(&rt, "direct-reply-footer");
    let msg = rect_of(&rt, "direct-msg-dmsg_1");
    assert!(
        footer[1] + footer[3] <= 361.0,
        "reply footer must stay inside keyboard-shrunk viewport: {footer:?}"
    );
    assert!(
        msg[1] < footer[1],
        "latest message must stay above reply footer: msg={msg:?}, footer={footer:?}"
    );

    rt.click(theme::CLOSE_KEY);
    settle(&mut rt);
    assert!(!is_open(&rt.state));
    assert!(rt.state.workspace.is_some());

    // Touch landscape (short height <= 500 px) also opens full-screen without drag/resize handles.
    let mut landscape = phone_runtime((844.0, 390.0));
    landscape.update(|s, tx| {
        s.shell.direct.apply_thread(thread);
        open_inbox(s, tx);
    });
    settle(&mut landscape);
    assert_full_screen(&landscape, (844.0, 390.0));
}

#[test]
fn inbox_search_waiting_count_back_unread_badge_and_open_conversation() {
    let mut rt = phone_runtime((390.0, 844.0));
    let mut alpha = make_thread(
        "dth_alpha",
        "Release check",
        0,
        vec![agent_msg(
            "dth_alpha",
            "dmsg_a1",
            MessageKind::Decision,
            "Deploy API now?",
            vec![],
            None,
        )],
    );
    alpha.label = Some("Orion".into());
    alpha.target.directory = "D:/Projects/api-gateway".into();
    alpha.target.session_id = "ses_alpha".into();

    let mut beta = make_thread(
        "dth_beta",
        "Copy review",
        2,
        vec![agent_msg(
            "dth_beta",
            "dmsg_b1",
            MessageKind::Update,
            "Draft ready",
            vec![],
            None,
        )],
    );
    beta.label = Some("Marc".into());
    beta.target.directory = "/srv/site-docs".into();
    beta.target.session_id = "ses_beta".into();

    rt.update(|s, tx| {
        s.shell.direct.apply_thread(alpha);
        s.shell.direct.apply_thread(beta);
        open_inbox(s, tx);
    });
    settle(&mut rt);

    // Waiting count appears in Needs reply filter when > 0.
    assert!(rt.a11y_json().contains("Needs reply (1)"));

    // Filter by agent label, title, folder basename, and preview.
    for query in ["orion", "release", "api-gateway", "deploy api"] {
        rt.update(|s, _| s.shell.direct.query = TextEdit::new(query));
        settle(&mut rt);
        assert!(rt.find("direct-thread-row-dth_alpha").is_some());
        assert!(rt.find("direct-thread-row-dth_beta").is_none());
    }

    // Unmatched search shows empty-search message; Escape clears query before closing.
    rt.update(|s, _| s.shell.direct.query = TextEdit::new("no-such-thread"));
    settle(&mut rt);
    assert!(rt.find("direct-inbox-empty").is_some());
    assert!(rt.a11y_json().contains("No matching threads"));

    press_key(&mut rt, Key::Escape);
    assert!(is_open(&rt.state));
    assert!(rt.state.shell.direct.query.text.is_empty());

    press_key(&mut rt, Key::Escape);
    assert!(!is_open(&rt.state));

    // Reopen into alpha while beta has 2 unread messages: Back badge shows other unread count.
    rt.update(|s, tx| {
        open_inbox(s, tx);
        open_thread(s, "dth_alpha".into(), tx);
    });
    settle(&mut rt);
    assert!(rt.find("direct-back-unread-badge").is_some());

    // Zero unread in other threads hides the badge.
    rt.update(|s, _| {
        if let Some(t) = s
            .shell
            .direct
            .threads
            .iter_mut()
            .find(|t| t.id == "dth_beta")
        {
            t.unread_count = 0;
        }
    });
    settle(&mut rt);
    assert!(rt.find("direct-back-unread-badge").is_none());

    // Open-conversation button closes Direct and queues navigation to the thread's session.
    rt.click(theme::OPEN_CONVERSATION_KEY);
    settle(&mut rt);
    assert!(!is_open(&rt.state));
    let goal = rt
        .state
        .shell
        .direct
        .push_conversation
        .as_ref()
        .expect("open conversation must queue push_conversation");
    assert_eq!(goal.directory, "D:/Projects/api-gateway");
    assert_eq!(goal.session, "ses_alpha");

    // Plain Needs reply label when zero threads await reply.
    rt.update(|s, tx| {
        for t in &mut s.shell.direct.threads {
            t.needs_reply = false;
        }
        open_inbox(s, tx);
        s.shell.direct.view = View::Inbox;
    });
    settle(&mut rt);
    let a11y = rt.a11y_json();
    assert!(a11y.contains("Needs reply") && !a11y.contains("Needs reply ("));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn destination_and_file_safety_across_server_switches() {
    use super::tests::desktop_runtime;
    use crate::{
        composer::live_voice::{self, Owner},
        files::test_http::Http,
        platform::speech::live_audio,
    };
    use codenomad_client::{
        bounded,
        direct::{Choice, FormStatus},
        live_voice::{
            LiveVoiceClientMessage, LiveVoiceEngine, LiveVoiceEvent, LiveVoiceServerMessage,
            LiveVoiceSocket,
        },
    };
    use std::sync::Arc;

    let srv_a = Http::attested("srv-a", &[]);
    let srv_a_next = crate::platform::block_on(async {
        let next = crate::backend::Backend::connect(&srv_a.backend.base, "")
            .await
            .unwrap();
        let attest_handle = next.clone();
        let attest = tokio::spawn(async move { attest_handle.attest_server().await.unwrap() });
        srv_a
            .accept()
            .await
            .reply(
                200,
                serde_json::json!({
                    "apiContract": 1,
                    "serverId": "srv-a",
                    "capabilities": [],
                }),
            )
            .await;
        assert_eq!(
            crate::files::test_http::wait(attest).await.unwrap(),
            "srv-a"
        );
        next
    });
    assert!(!srv_a.backend.client.same_connection(&srv_a_next.client));
    assert!(srv_a.backend.same_server(&srv_a_next));
    let srv_a_untrusted = Http::attested("srv-a", &[]);
    crate::platform::block_on(srv_a_untrusted.mismatch());
    let srv_b = Http::attested("srv-b", &[]);

    let mut rt = desktop_runtime((1100.0, 900.0));
    let mut thread = super::forms_tests::question(FormStatus::Pending, None);
    thread.id = "dth_a".into();
    thread.messages[0].thread_id = "dth_a".into();
    thread.messages[0].choices = vec![Choice {
        id: "yes".into(),
        label: "Yes".into(),
    }];
    if let Some(form) = thread.messages[0].form.as_mut() {
        form.session_id = "ses_dth_a".into();
    }

    rt.update(|s, tx| {
        if let Some(l) = s.screen.launcher_mut() {
            l.connection = Some(srv_a.backend.clone());
        }
        s.shell.direct.bound = Some(srv_a.backend.clone());
        s.shell.direct.apply_thread(thread.clone());
        open_inbox(s, tx);
        open_thread(s, "dth_a".into(), tx);
        s.shell
            .direct
            .drafts
            .insert("dth_a".into(), TextEdit::new("Reply for A"));
    });
    settle(&mut rt);

    // Attach a file to dth_a on server A.
    let (wake, ready) = std::sync::mpsc::channel();
    rt.update(|s, _| {
        s.wake = Arc::new(move || {
            let _ = wake.send(());
        });
        let offer = crate::platform::device_picker::document_offer(
            rune::file_dialog::FileHandle::from_bytes("note.txt", b"hi"),
        );
        files::add(s, "dth_a", [offer]);
    });
    while rt.state.shell.direct.files.is_reading("dth_a") {
        ready
            .recv_timeout(std::time::Duration::from_secs(3))
            .unwrap();
        rt.update(|s, _| {
            files::poll(s);
        });
    }
    assert_eq!(rt.state.shell.direct.kept_files_count("dth_a"), 1);

    // Fill the required question fields before switching launcher.connection away from bound.
    let option = crate::agent_forms::string_option_key("direct:form_1:q1", "pg");
    let target = crate::agent_forms::multi_option_key("direct:form_1:q2", "web");
    rt.click(&option);
    rt.click(&target);
    settle(&mut rt);

    // Diverge launcher.connection before poll() runs: replies, choices, and forms must refuse.
    rt.update(|s, tx| {
        if let Some(l) = s.screen.launcher_mut() {
            l.connection = Some(srv_b.backend.clone());
        }
        s.shell.direct.test_reply_requests.clear();
        submit_draft_reply(s, tx);
        assert!(s.shell.direct.test_reply_requests.is_empty());
        assert_eq!(
            s.shell.direct.send_error,
            Some(("dth_a".into(), "direct.error.send"))
        );
        submit_choice_reply(
            s,
            "dth_a".into(),
            "dmsg_form".into(),
            "yes".into(),
            "Yes".into(),
            None,
            tx,
        );
        assert!(s.shell.direct.test_reply_requests.is_empty());
    });
    rt.click("direct-form-submit-form_1");
    settle(&mut rt);
    assert!(rt.state.shell.direct.forms.test_requests.is_empty());
    assert!(!rt.state.shell.direct.forms.is_sending("form_1"));
    assert!(rt.state.shell.direct.forms.is_failed("form_1"));

    // Resetting to server B or untrusted server A hides both draft text and attached files;
    // returning to verified server A restores both.
    rt.update(|s, _| {
        s.shell
            .direct
            .reset_for_backend(Some(srv_b.backend.clone()));
        assert_eq!(s.shell.direct.kept_reply("dth_a"), None);
        assert_eq!(s.shell.direct.kept_files_count("dth_a"), 0);
        s.shell
            .direct
            .reset_for_backend(Some(srv_a_untrusted.backend.clone()));
        assert_eq!(s.shell.direct.kept_reply("dth_a"), None);
        assert_eq!(s.shell.direct.kept_files_count("dth_a"), 0);
        s.shell
            .direct
            .reset_for_backend(Some(srv_a.backend.clone()));
        assert_eq!(s.shell.direct.kept_reply("dth_a"), Some("Reply for A"));
        assert_eq!(s.shell.direct.kept_files_count("dth_a"), 1);
    });

    // Verified same-server renewal preserves thread view, drafts, attached files, and call memory.
    let (_guard, _) = live_audio::test_mock::install_mock();
    let audio = live_audio::start_live_audio(16_000, 24_000, false, Arc::new(|| {})).unwrap();
    let (events, rx) = bounded(16);
    let (tx_sock, _sent) = bounded(16);
    rt.update(|s, tx| {
        if let Some(l) = s.screen.launcher_mut() {
            l.connection = Some(srv_a.backend.clone());
        }
        s.shell.direct.apply_thread(thread);
        s.shell.direct.view = View::Thread("dth_a".into());
        live_voice::connect_test_socket(
            s,
            Owner::Direct,
            LiveVoiceEngine::GeminiLive,
            LiveVoiceSocket::from_test_channels(rx, tx_sock),
            audio,
            LiveVoiceClientMessage::StartDirect {
                conversation: None,
                memory: None,
            },
        );
        s.direct_call
            .bind_memory_for_test(Owner::Direct, &srv_a.backend);
        let _ = events.try_send(LiveVoiceEvent::Connected);
        poll(s, tx);
        let _ = events.try_send(LiveVoiceEvent::Message(LiveVoiceServerMessage::Ready {
            input_rate: 16_000,
            output_rate: 24_000,
        }));
        poll(s, tx);
        let _ = events.try_send(LiveVoiceEvent::Message(
            LiveVoiceServerMessage::Transcript {
                role: codenomad_client::live_voice::LiveVoiceTranscriptRole::User,
                text: "Check remote".into(),
                finalized: true,
                item_id: None,
                replace: false,
            },
        ));
        poll(s, tx);
        call::hang_up(s);

        // Switch connection to a fresh verified handle for the same server identity.
        if let Some(l) = s.screen.launcher_mut() {
            l.connection = Some(srv_a_next.clone());
        }
        poll(s, tx);
        assert_eq!(s.shell.direct.view, View::Thread("dth_a".into()));
        assert_eq!(s.shell.direct.kept_reply("dth_a"), Some("Reply for A"));
        assert_eq!(s.shell.direct.kept_files_count("dth_a"), 1);
        assert!(s.shell.direct.unread.contains("dth_a"));
        assert_eq!(
            s.direct_call
                .recall_memory(Owner::Direct, &srv_a_next)
                .as_deref(),
            Some("User: Check remote")
        );
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn touch_voice_and_secondary_actions_keep_prompts_unfocused() {
    use crate::platform::speech::{
        DictationRoute, capture, live_audio, mock_dictation_route, playback,
    };
    use std::sync::Arc;

    let _mic = capture::mock_capture(true, None);
    let _route = mock_dictation_route(DictationRoute::Api);
    let _playback = playback::mock_playback(true);
    let (_guard, _) = live_audio::test_mock::install_mock();
    let mut rt = phone_runtime((390.0, 844.0));
    rt.set_touch_controls(true);
    let thread = make_thread(
        "dth_touch",
        "Voice check",
        0,
        vec![agent_msg(
            "dth_touch",
            "dmsg_t1",
            MessageKind::Update,
            "Ready",
            vec![],
            None,
        )],
    );
    rt.update(|s, tx| {
        s.shell.direct.apply_thread(thread);
        open_inbox(s, tx);
        s.shell.direct.query = TextEdit::new("voice");
    });
    settle(&mut rt);

    rt.click("direct-inbox-search-clear");
    settle(&mut rt);
    assert!(rt.state.shell.direct.query.text.is_empty());
    assert!(!rt.state.shell.direct.query.focused);

    rt.update(|s, tx| open_thread(s, "dth_touch".into(), tx));
    settle(&mut rt);

    let (wake, ready) = std::sync::mpsc::channel();
    rt.update(|s, _| {
        s.wake = Arc::new(move || {
            let _ = wake.send(());
        });
        let offer = crate::platform::device_picker::document_offer(
            rune::file_dialog::FileHandle::from_bytes("note.txt", b"hi"),
        );
        files::add(s, "dth_touch", [offer]);
    });
    while rt.state.shell.direct.files.is_reading("dth_touch") {
        ready
            .recv_timeout(std::time::Duration::from_secs(3))
            .unwrap();
        rt.update(|s, _| {
            files::poll(s);
        });
    }
    settle(&mut rt);

    rt.click("direct-remove-0");
    settle(&mut rt);
    assert_eq!(rt.state.shell.direct.kept_files_count("dth_touch"), 0);
    assert!(
        !rt.state
            .shell
            .direct
            .active_draft()
            .is_some_and(|d| d.focused)
    );

    rt.click(theme::REPLY_INPUT_KEY);
    settle(&mut rt);
    assert!(
        rt.state
            .shell
            .direct
            .active_draft()
            .is_some_and(|d| d.focused)
    );

    rt.click("direct-talk");
    settle(&mut rt);
    assert!(rt.state.shell.direct.talk.is_some());
    assert!(
        !rt.state
            .shell
            .direct
            .active_draft()
            .is_some_and(|d| d.focused)
    );
}
