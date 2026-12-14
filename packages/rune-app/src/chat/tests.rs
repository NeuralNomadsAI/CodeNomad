use crate::*;
use rune::edit::Mods;
use rune::{Env, Key, KeyEvent, Runtime};
use serde_json::json;

fn runtime() -> Runtime<State> {
    let mut s = init();
    s.messages = transport::synthetic();
    s.phase = Phase::Ready;
    let mut rt = Runtime::new(s, view, (960.0, 760.0), Env::new(true, 1.0));
    rt.frame(0.0);
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
    rt
}
fn tap(rt: &mut Runtime<State>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
}
#[test]
fn opens_ten_thousand_rows_with_bounded_mounts_and_scrolls() {
    let mut rt = runtime();
    assert_eq!(rt.state.messages.len(), 10_000);
    let mounted = rt.elements();
    let rows = mounted
        .iter()
        .filter(|e| {
            e.key
                .as_deref()
                .is_some_and(|key| key.starts_with("synthetic-"))
        })
        .count();
    assert!(rows < 64, "only visible rows mount: {rows}");
    assert!(mounted.len() < 500, "bounded markup: {}", mounted.len());
    assert_eq!(rt.scroll_at_bottom("history"), Some(true));
    rt.wheel(400.0, 300.0, 1200.0);
    for _ in 0..90 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(rt.scroll_at_bottom("history"), Some(false));
    let (out, incoming) = bounded(64);
    rt.state.incoming = Some(incoming);
    rt.poll = Some(poll);
    out.send_blocking(Event::Message(Message {
        usage: None,
        id: "streaming-reading".into(),
        role: "assistant".into(),
        body: String::new(),
        parts: vec![],
        completed: false,
    }))
    .unwrap();
    out.send_blocking(Event::Text(
        "streaming-reading".into(),
        content::TextEvent::Start { ordinal: Some(0) },
    ))
    .unwrap();
    out.send_blocking(Event::Text(
        "streaming-reading".into(),
        content::TextEvent::Delta {
            ordinal: Some(0),
            text: "\nstreamed while reading".into(),
        },
    ))
    .unwrap();
    rt.frame(1.0 / 60.0);
    assert_eq!(
        rt.scroll_at_bottom("history"),
        Some(false),
        "streaming preserves the reader's scroll position"
    );
    tap(&mut rt, "latest");
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(rt.scroll_at_bottom("history"), Some(true));
}
#[test]
fn long_realistic_paragraph_occupies_multiple_lines_in_the_transcript() {
    let mut state = init();
    state.messages = vec![
        Message {
            usage: None,
            completed: true,
            parts: vec![],
            id: "long-paragraph".into(),
            role: "assistant".into(),
            body: "Un historique réel contient des paragraphes longs à lire intégralement. "
                .repeat(80),
        }
        .into(),
    ];
    state.phase = Phase::Ready;
    let mut rt = Runtime::new(state, view, (960.0, 760.0), Env::new(true, 1.0));
    for _ in 0..12 {
        rt.frame(1.0 / 60.0);
    }
    let body = rt
        .elements()
        .into_iter()
        .find(|e| e.path.ends_with("/body-long-paragraph"))
        .unwrap();
    assert!(
        body.rect[3] > 300.0,
        "paragraph must wrap rather than clip on a single line: {:?}",
        body.rect
    );
}
#[test]
fn multiline_input_submits_once_and_stream_preserves_unicode() {
    let mut rt = runtime();
    let (tx, commands) = bounded(1);
    rt.state.commands = Some(tx);
    tap(&mut rt, "composer");
    rt.paste("Bonjour 🦀\nDeuxième ligne");
    rt.frame(0.0);
    assert_eq!(rt.state.draft.text, "Bonjour 🦀\nDeuxième ligne");
    tap(&mut rt, "send");
    assert!(
        matches!(commands.try_recv(), Ok(Command::Prompt(body)) if body.text == "Bonjour 🦀\nDeuxième ligne")
    );
    tap(&mut rt, "send");
    assert!(commands.try_recv().is_err());
    let (out, incoming) = bounded(64);
    rt.state.incoming = Some(incoming);
    rt.poll = Some(poll);
    out.send_blocking(Event::Message(Message {
        usage: None,
        completed: false,
        parts: vec![],
        id: "live".into(),
        role: "assistant".into(),
        body: "".into(),
    }))
    .unwrap();
    out.send_blocking(Event::Text(
        "live".into(),
        content::TextEvent::Start { ordinal: Some(0) },
    ))
    .unwrap();
    out.send_blocking(Event::Text(
        "live".into(),
        content::TextEvent::Delta {
            ordinal: Some(0),
            text: "été 🦀".into(),
        },
    ))
    .unwrap();
    out.send_blocking(Event::Done).unwrap();
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.messages.last().unwrap().body, "été 🦀");
    assert!(rt.state.phase == Phase::Ready);
}

#[test]
fn send_click_shares_a_frame_with_connection_loss() {
    for revoke in [false, true] {
        let mut state = init();
        let (sender, commands) = bounded(1);
        let (out, incoming) = bounded(8);
        state.commands = Some(sender);
        state.incoming = Some(incoming);
        state.phase = Phase::Ready;
        state.draft = TextEdit::new("Keep this draft");
        let attachment = composer::draft::Attachment::Skill {
            id: "review".into(),
            name: "Review".into(),
        };
        state.composer.draft.attach(attachment.clone());
        state.composer.picker.set_attachments_supported(true);
        let mut rt = Runtime::new(state, view, (960.0, 760.0), Env::new(true, 1.0));
        rt.poll = Some(poll);
        for _ in 0..12 {
            rt.frame(1.0 / 60.0);
        }
        assert!(composer::can_send(&rt.state));

        let (x, y) = rt.find("send").expect("visible Send button");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        out.try_send(Event::ConnectionLost).unwrap();
        if revoke {
            out.try_send(Event::Failed).unwrap();
        }
        rt.frame(1.0 / 60.0);

        if revoke {
            assert!(matches!(rt.state.phase, Phase::Failed));
            assert!(commands.is_empty());
            let error = strings::t("promptInput.send.errorTitle");
            assert!(
                rt.elements()
                    .iter()
                    .any(|e| e.text.as_deref() == Some(error))
            );
        } else {
            assert!(rt.state.phase.reconnecting());
            let Command::Prompt(prompt) = commands.try_recv().expect("one HTTP prompt") else {
                panic!("expected a prompt");
            };
            assert_eq!(prompt.text, "Keep this draft");
            assert_eq!(prompt.skills.len(), 1);
            out.try_send(Event::PromptAcknowledged {
                attempted: prompt.id.unwrap(),
                outcome: transport::PromptOutcome::Unconfirmed,
            })
            .unwrap();
            rt.frame(1.0 / 60.0);
            assert!(rt.state.composer.unconfirmed_id().is_some());
        }

        out.try_send(Event::Sync(history::Page {
            rows: vec![],
            older: None,
            newer: None,
            running: false,
            user_file_references: true,
        }))
        .unwrap();
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.draft.text, "Keep this draft");
        assert_eq!(rt.state.composer.draft.attachments, [attachment]);
        assert!(commands.is_empty(), "recovery must not replay the click");
        if !revoke {
            assert!(
                rt.state.composer.unconfirmed_id().is_some(),
                "unconfirmed hold must stay active until the message appears in Sync"
            );
        }
    }
}

#[test]
fn stream_disconnected_keeps_device_attachments_and_holds_prompt_without_auth_receipt() {
    let mut rt = runtime();
    let (commands_out, commands) = bounded(2);
    let (out, incoming) = bounded(16);
    rt.state.commands = Some(commands_out);
    rt.state.incoming = Some(incoming);
    rt.state.composer.picker.set_attachments_supported(true);
    rt.poll = Some(poll);

    // Drop SSE while idle: attachments stay available and ObservedRunning updates the phase.
    out.try_send(Event::ConnectionLost).unwrap();
    rt.frame(1.0 / 60.0);
    assert!(matches!(
        rt.state.phase,
        Phase::StreamDisconnected { running: false }
    ));
    assert!(crate::composer::device::available(&rt.state));

    // A failed SSE reconnect emits Event::Reconnecting without proof of HTTP authority loss.
    out.try_send(Event::Reconnecting).unwrap();
    rt.frame(1.0 / 60.0);
    assert!(matches!(
        rt.state.phase,
        Phase::StreamDisconnected { running: false }
    ));
    assert!(crate::composer::device::available(&rt.state));
    rt.state.draft = rune::edit::TextEdit::new("Still admissible");
    assert!(crate::composer::can_send(&rt.state));
    rt.state.draft.clear();

    out.try_send(Event::ObservedRunning {
        running: true,
        version: 1,
    })
    .unwrap();
    rt.frame(1.0 / 60.0);
    assert!(matches!(
        rt.state.phase,
        Phase::StreamDisconnected { running: true }
    ));

    // ObservedRunning(false) clears running in StreamDisconnected without a reader barrier.
    out.try_send(Event::ObservedRunning {
        running: false,
        version: 2,
    })
    .unwrap();
    rt.frame(1.0 / 60.0);
    assert!(matches!(
        rt.state.phase,
        Phase::StreamDisconnected { running: false }
    ));

    // Queue a prompt during StreamDisconnected, then expire authentication before any receipt arrives.
    rt.state.draft = rune::edit::TextEdit::new("No receipt");
    rt.update(|s, tx| crate::composer::send(s, tx, false));
    assert!(rt.state.composer.pending());
    let Command::Prompt(prompt) = commands.try_recv().unwrap() else {
        panic!("expected prompt");
    };

    let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    out.try_send(Event::authentication_required(backend))
        .unwrap();
    rt.frame(1.0 / 60.0);
    assert!(!rt.state.composer.pending());
    assert_eq!(
        rt.state.composer.unconfirmed_id(),
        prompt.id.as_deref(),
        "stream authentication expiry does not settle the prompt"
    );
    assert!(!rt.state.composer.send_error);
    assert_eq!(rt.state.draft.text, "No receipt");
}

#[test]
fn deferred_alternate_send_surfaces_refusal_after_authority_loss() {
    let mut rt = runtime();
    let (commands_out, commands) = bounded(1);
    let (out, incoming) = bounded(4);
    rt.state.commands = Some(commands_out);
    rt.state.incoming = Some(incoming);
    rt.state.phase = Phase::Streaming;
    rt.state.draft = rune::edit::TextEdit::new("Queued draft");
    rt.poll = Some(poll);
    rt.frame(1.0 / 60.0);

    // Open the overflow menu while streaming, click the enabled alternate-send item,
    // and revoke authority before its deferred action executes on the next frame.
    tap(&mut rt, "composer-more:trigger");
    rt.frame(1.0 / 60.0);
    let (x, y) = rt
        .find("composer-more:item:queue")
        .expect("alternate-send menu item");
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    out.try_send(Event::Failed).unwrap();
    rt.frame(1.0 / 60.0);
    rt.frame(1.0 / 60.0);

    assert!(commands.is_empty());
    assert_eq!(rt.state.draft.text, "Queued draft");
    let error = strings::t("promptInput.send.errorTitle");
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.text.as_deref() == Some(error))
    );
}

#[test]
fn consecutive_sends_keep_distinct_responses_and_reenable_send() {
    let mut rt = runtime();
    let (commands_out, commands) = bounded(1);
    let (out, incoming) = bounded(64);
    rt.state.commands = Some(commands_out);
    rt.state.incoming = Some(incoming);
    rt.poll = Some(poll);
    for turn in 1..=2 {
        let prompt = format!("Question {turn}");
        tap(&mut rt, "composer");
        rt.paste(prompt.clone());
        rt.frame(0.0);
        tap(&mut rt, "send");
        let Ok(Command::Prompt(body)) = commands.try_recv() else {
            panic!("missing prompt")
        };
        assert_eq!(body.text, prompt);
        out.send_blocking(Event::PromptAcknowledged {
            attempted: body.id.unwrap(),
            outcome: crate::transport::PromptOutcome::Confirmed(format!("confirmed-{turn}")),
        })
        .unwrap();
        assert!(rt.state.phase == Phase::Streaming);
        for (kind, fields) in [
            (
                "session.step.started",
                json!({"assistantMessageID":format!("reply-{turn}")}),
            ),
            (
                "session.text.started",
                json!({"assistantMessageID":format!("reply-{turn}"),"ordinal":0}),
            ),
            (
                "session.text.delta",
                json!({"assistantMessageID":format!("reply-{turn}"),"ordinal":0,"delta":format!("Réponse {turn} 🦀")}),
            ),
            (
                "session.text.ended",
                json!({"assistantMessageID":format!("reply-{turn}"),"ordinal":0,"text":format!("Réponse {turn} 🦀")}),
            ),
            ("session.execution.succeeded", json!({})),
        ] {
            let mut data = fields;
            data["sessionID"] = "s".into();
            let envelope =
                json!({"type":"instance.event","instanceId":"w","event":{"type":kind,"data":data}});
            out.send_blocking(transport::decode_event(&envelope, "w", "s").unwrap())
                .unwrap();
        }
        rt.frame(1.0 / 60.0);
        assert!(rt.state.phase == Phase::Ready);
        assert_eq!(
            rt.state.messages.last().unwrap().body,
            format!("Réponse {turn} 🦀")
        );
    }
    let replies: Vec<_> = rt
        .state
        .messages
        .iter()
        .filter(|m| m.id.starts_with("reply-"))
        .collect();
    assert_eq!(replies.len(), 2);
    assert_eq!(replies[0].body, "Réponse 1 🦀");
    assert_eq!(replies[1].body, "Réponse 2 🦀");
}
#[test]
fn selects_code_and_routes_copy_to_memory_clipboard() {
    let mut rt = runtime();
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    let body = rt
        .elements()
        .into_iter()
        .find(|e| e.path.contains("/body-synthetic-9999/") && e.text.as_deref() == Some(CODE))
        .expect("last code visible");
    let [x, y, _, h] = body.rect;
    rt.pointer_down(x + 1.0, y + 3.0);
    rt.pointer_move(x + 500.0, y + h - 2.0);
    rt.pointer_up(x + 500.0, y + h - 2.0);
    rt.frame(0.0);
    assert_eq!(rt.selected_text().as_deref(), Some(CODE));
    rt.key(KeyEvent {
        key: Key::Command('c'),
        mods: Mods {
            cmd: true,
            ctrl: !cfg!(target_os = "macos"),
            logo: cfg!(target_os = "macos"),
            ..Mods::default()
        },
    });
    rt.frame(0.0);
    assert_eq!(clipboard.text().as_deref().map(|s| s.as_str()), Some(CODE));
}
#[test]
fn v2_events_are_scoped_to_workspace_and_session() {
    let mut v = json!({"type":"instance.event","instanceId":"w","event":{"type":"session.text.delta", "data":{"sessionID":"s","assistantMessageID":"m","ordinal":0,"delta":"🦀"}}});
    assert!(
        matches!(transport::decode_event(&v,"w","s"), Some(Event::Text(id, content::TextEvent::Delta {ordinal:Some(0),text})) if id=="m" && text=="🦀")
    );
    assert!(transport::decode_event(&v, "other", "s").is_none());
    assert!(transport::decode_event(&v, "w", "other").is_none());
    v["event"]["type"] = "session.execution.succeeded".into();
    assert!(matches!(
        transport::decode_event(&v, "w", "s"),
        Some(Event::Done)
    ));
}

#[test]
fn floating_scroll_buttons_hide_for_short_conversation_and_appear_when_scrolled() {
    for viewport in [(1280.0, 800.0), (411.0, 914.0)] {
        let mut s = init();
        s.phase = Phase::Ready;
        let mut backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
        backend.session = "ses-short".into();
        backend.record_message_created("u1", 1_795_876_320_000);
        s.transcript_display.messages.bind(backend);
        s.messages = vec![
            Message {
                usage: None,
                completed: true,
                id: "u1".into(),
                role: "user".into(),
                body: "Bonjour".into(),
                parts: vec![],
            }
            .into(),
            Message {
                usage: None,
                completed: true,
                id: "a1".into(),
                role: "assistant".into(),
                body: "Bonjour. Ceci est une conversation synthétique.".into(),
                parts: vec![],
            }
            .into(),
        ];
        let mut rt = Runtime::new(
            s,
            |s, cx| crate::strings::with_locale("fr", || view(s, cx)),
            viewport,
            Env::new(true, 1.0),
        );
        rt.poll = Some(poll);
        for _ in 0..8 {
            rt.frame(1.0 / 60.0);
        }
        assert!(
            rt.find("oldest").is_none() && rt.find("latest").is_none(),
            "short conversation must hide floating scroll buttons at {viewport:?}"
        );
        let expected_stamp =
            crate::chat::transcript::format_message_timestamp(1_795_876_320_000.0, "fr").unwrap();
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.text.as_deref() == Some(expected_stamp.as_str())),
            "message header must render formatted timestamp next to speaker"
        );
    }

    let mut rt = runtime();
    rt.poll = Some(poll);
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    // Long conversation starts at bottom: oldest is visible, latest is hidden.
    assert!(rt.find("oldest").is_some());
    assert!(rt.find("latest").is_none());

    // Scrolling into the middle shows both floating scroll buttons.
    rt.wheel(400.0, 300.0, 1200.0);
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(rt.scroll_at_bottom("history"), Some(false));
    assert!(rt.find("oldest").is_some());
    assert!(rt.find("latest").is_some());

    // Returning to latest hides the down button again while keeping the up button.
    tap(&mut rt, "latest");
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(rt.scroll_at_bottom("history"), Some(true));
    assert!(rt.find("oldest").is_some());
    assert!(rt.find("latest").is_none());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn newly_sent_and_queued_user_messages_record_and_render_timestamps() {
    use codenomad_client::inbox::{InboxDelta, QueuedPrompt};
    use codenomad_client::prompt::{Delivery, Prompt};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let ack_created: u64 = 1_795_876_320_000;
    let queued_created: u64 = 1_795_879_920_000;

    let (base, handle) = crate::platform::block_on(async {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            for body in [
                format!(
                    r#"{{"data":{{"id":"msg-ack-time","sessionID":"ses-live","time":{{"created":{ack_created}}}}}}}"#
                ),
                r#"{"data":{"id":"msg-ack-fallback","sessionID":"ses-live"}}"#.to_owned(),
            ] {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf).await;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                sock.write_all(resp.as_bytes()).await.unwrap();
            }
        });
        (format!("http://{addr}/"), server)
    });

    let mut backend = crate::backend::Backend::unauthenticated(&base).unwrap();
    backend.workspace = "ws-live".into();
    backend.session = "ses-live".into();

    crate::platform::block_on(async {
        let ack1 = backend
            .prompt(&Prompt {
                id: Some("msg-ack-time".into()),
                text: "First".into(),
                ..Prompt::default()
            })
            .await
            .unwrap();
        assert_eq!(ack1.id, "msg-ack-time");
        assert_eq!(backend.message_created("msg-ack-time"), Some(ack_created));

        let ack2 = backend
            .prompt(&Prompt {
                id: Some("msg-ack-fallback".into()),
                text: "Second".into(),
                ..Prompt::default()
            })
            .await
            .unwrap();
        assert_eq!(ack2.id, "msg-ack-fallback");
        assert!(
            backend
                .message_created("msg-ack-fallback")
                .is_some_and(|ms| ms > 0),
            "prompt ack without server timestamp must still record a local creation time"
        );
        handle.await.unwrap();
    });

    // Queued prompt arriving via Event::InboxDelta::Upsert records its created timestamp
    // so converting it via QueuedPrompt::into_message renders its header timestamp immediately.
    let mut s = init();
    s.phase = Phase::Ready;
    s.transcript_display.messages.bind(backend.clone());
    let (tx_ev, rx_ev) = bounded(4);
    s.incoming = Some(rx_ev);
    let queued = QueuedPrompt {
        id: "msg-queued-1".into(),
        delivery: Delivery::Queue,
        text: "Queued prompt".into(),
        parts: vec![],
        created: Some(queued_created),
        editable: true,
    };
    tx_ev
        .try_send(Event::InboxDelta(InboxDelta::Upsert(queued.clone())))
        .unwrap();

    let mut rt = Runtime::new(
        s,
        |s, cx| crate::strings::with_locale("fr", || view(s, cx)),
        (960.0, 760.0),
        Env::new(true, 1.0),
    );
    rt.poll = Some(poll);
    rt.frame(1.0 / 60.0);
    assert_eq!(
        backend.message_created("msg-queued-1"),
        Some(queued_created)
    );

    rt.update(|s, _| {
        s.messages.push(
            Message {
                usage: None,
                completed: true,
                id: "msg-ack-time".into(),
                role: "user".into(),
                body: "First".into(),
                parts: vec![],
            }
            .into(),
        );
        s.messages.push(queued.into_message().into());
        s.revision += 1;
    });
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    let expected_ack =
        crate::chat::transcript::format_message_timestamp(ack_created as f64, "fr").unwrap();
    let expected_queued =
        crate::chat::transcript::format_message_timestamp(queued_created as f64, "fr").unwrap();
    let texts: Vec<_> = rt.elements().into_iter().filter_map(|e| e.text).collect();
    assert!(
        texts.iter().any(|text| text == &expected_ack),
        "newly sent user message must render its header timestamp ({expected_ack})"
    );
    assert!(
        texts.iter().any(|text| text == &expected_queued),
        "delivered queued user message must render its header timestamp ({expected_queued})"
    );
}

#[test]
fn growth_rows_stack_never_has_following_siblings_in_empty_or_filled_session() {
    for filled in [false, true] {
        let mut s = init();
        s.phase = Phase::Ready;
        if filled {
            s.messages = vec![
                Message {
                    usage: None,
                    completed: true,
                    parts: vec![],
                    id: "m1".into(),
                    role: "user".into(),
                    body: "Bonjour".into(),
                }
                .into(),
            ];
        }
        let mut rt = Runtime::new(s, view, (960.0, 760.0), Env::new(true, 1.0));
        for _ in 0..4 {
            rt.frame(1.0 / 60.0);
        }
        let elements = rt.elements();
        let rows = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("rows") && el.path.contains("/history/rows"))
            .expect("history rows growth stack must mount");
        let history_prefix = rows
            .path
            .strip_suffix("/rows")
            .expect("rows must be a direct child of history");
        let direct_children: Vec<&str> = elements
            .iter()
            .filter_map(|el| {
                let rest = el.path.strip_prefix(history_prefix)?.strip_prefix('/')?;
                (!rest.contains('/')).then_some(rest)
            })
            .collect();
        assert_eq!(
            direct_children.last().copied(),
            Some("rows"),
            "P0-3: growth stack `rows` must have no sibling elements after it (filled={filled}): {direct_children:?}"
        );
        if filled {
            assert!(
                !direct_children.contains(&"branded-empty-state"),
                "filled session must not mount branded-empty-state"
            );
        } else {
            assert!(
                direct_children.contains(&"branded-empty-state"),
                "empty session must mount branded-empty-state before rows: {direct_children:?}"
            );
        }
    }
}

#[test]
fn disconnect_events_mark_agent_pending_lanes_offline_until_fresh_reads() {
    for event in [Event::Reconnecting, Event::ConnectionLost, Event::Failed] {
        let mut rt = runtime();
        let (out, incoming) = bounded(16);
        let mut agent = crate::agent::Ui::new(crate::agent::Handle::test_for_session("session"));
        agent.test_mark_ready();
        assert!(agent.online);
        assert!(agent.pending_known);
        assert!(!agent.permissions_locked());
        assert!(!agent.forms_locked());
        rt.state.agent = Some(agent);
        rt.state.incoming = Some(incoming);
        rt.poll = Some(poll);

        let is_reconnecting = matches!(event, Event::Reconnecting | Event::ConnectionLost);
        out.try_send(event).unwrap();
        rt.frame(1.0 / 60.0);

        let agent = rt.state.agent.as_ref().unwrap();
        assert!(!agent.online, "disconnect must mark agent offline");
        assert!(
            !agent.pending_known,
            "disconnect must clear pending_known so stale permissions/forms cannot survive reconnect"
        );
        assert!(agent.permissions_locked());
        assert!(agent.forms_locked());
        assert!(
            agent.known,
            "session lane known stays intact so StreamDisconnected preserves prompt admission"
        );

        if is_reconnecting {
            // Even if reconnect restores `online` before fresh permissions/forms reads land,
            // both lanes remain locked because `mark_offline` cleared their `known` flags.
            out.try_send(Event::AgentHint(true)).unwrap();
            rt.frame(1.0 / 60.0);
            let agent = rt.state.agent.as_ref().unwrap();
            assert!(agent.online);
            assert!(!agent.pending_known);
            assert!(agent.permissions_locked());
            assert!(agent.forms_locked());
        }
    }

    // Closing the incoming event stream also marks pending lanes offline.
    let mut rt = runtime();
    let (out, incoming) = bounded(16);
    let mut agent = crate::agent::Ui::new(crate::agent::Handle::test_for_session("session"));
    agent.test_mark_ready();
    rt.state.agent = Some(agent);
    rt.state.incoming = Some(incoming);
    rt.poll = Some(poll);
    drop(out);
    rt.frame(1.0 / 60.0);
    let agent = rt.state.agent.as_ref().unwrap();
    assert!(!agent.online);
    assert!(!agent.pending_known);
    assert!(agent.permissions_locked());
    assert!(agent.forms_locked());
}
