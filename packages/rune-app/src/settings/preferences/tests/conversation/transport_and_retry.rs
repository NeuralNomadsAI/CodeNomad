use super::*;

#[test]
fn settings_failed_prompt_keeps_one_sse_subscription_and_one_config_read() {
    platform::block_on(async {
        let (listener, mut prefs) = fixture().await;
        let backend = prefs.backend.take().unwrap();
        let (mut sse, commands, events) = start(&listener, backend.clone()).await;
        commands
            .send(Command::Prompt(codenomad_client::prompt::Prompt {
                id: Some("fixture-message".into()),
                text: "fixture".into(),
                ..Default::default()
            }))
            .await
            .unwrap();
        let mut prompt = request(&listener).await;
        assert_eq!(
            prompt.first,
            "POST /workspaces/project/instance/api/session/session/prompt HTTP/1.1"
        );
        prompt
            .reply_with_headers(400, json!({}), "x-codenomad-before-dispatch: 1\r\n")
            .await;
        until(&events, |event| {
            matches!(
                event,
                Event::PromptAcknowledged {
                    outcome: crate::transport::PromptOutcome::Rejected,
                    ..
                }
            )
        })
        .await;

        let mut root = crate::init();
        prefs.backend = Some(backend);
        *root.settings.shared.borrow_mut() = prefs;
        root.phase = crate::Phase::Failed;
        root.incoming = Some(events);
        super::super::super::super::poll(&mut root, &mut rune::Tx::default());
        assert!(
            timeout(Duration::from_millis(100), listener.accept())
                .await
                .is_err(),
            "prompt failure must not open a fallback stream"
        );

        sse.socket
            .write_all(
                b"data: {\"type\":\"storage.configChanged\",\"owner\":\"ui\",\"value\":{}}\n\n",
            )
            .await
            .unwrap();
        wait_until(|| {
            let changed = crate::poll_chat(&mut root, 8);
            super::super::super::super::poll(&mut root, &mut rune::Tx::default());
            changed
        })
        .await;
        let read = request(&listener).await;
        assert_eq!(
            read.first,
            "GET /api/storage/config/ui?authoritative=1 HTTP/1.1"
        );
        read.reply(200, json!({"settings":{"locale":"fr"}})).await;
        wait_until(|| {
            super::super::super::super::poll(&mut root, &mut rune::Tx::default());
            root.settings.shared.borrow().locale() == Some("fr")
        })
        .await;
        assert!(
            timeout(Duration::from_millis(100), listener.accept())
                .await
                .is_err()
        );
        commands.send(Command::Close).await.unwrap();
    });
}

#[test]
fn settings_direct_retry_replaces_a_closed_transport() {
    let (out, incoming) = bounded::<Event>(1);
    let mut root = crate::init();
    root.phase = crate::Phase::Failed;
    root.incoming = Some(incoming.clone());
    drop(out);

    let mut runtime = rune::Runtime::new(
        root,
        crate::view,
        (1100.0, 760.0),
        rune::Env::new(false, 1.0),
    );
    runtime.update(crate::retry_connection);
    assert!(runtime.state.phase == crate::Phase::Reconnecting);
    assert!(
        !runtime
            .state
            .incoming
            .as_ref()
            .unwrap()
            .same_channel(&incoming)
    );
}

#[test]
fn settings_sse_401_releases_the_transport_for_explicit_authentication() {
    platform::block_on(async {
        let (listener, mut prefs) = fixture().await;
        let (out, events) = bounded(16);
        let (_commands, input) = bounded(1);
        platform::spawn(async move {
            run_backend(prefs.backend.take().unwrap(), out, input, Arc::new(|| {}))
                .await
                .unwrap();
        });
        let sse = request(&listener).await;
        assert!(sse.first.starts_with("GET /api/events?"));
        sse.reply(401, json!({})).await;
        until(&events, |event| {
            matches!(event, Event::AuthenticationRequired(..))
        })
        .await;
        assert!(
            timeout(Duration::from_secs(30), events.recv())
                .await
                .unwrap()
                .is_err()
        );
        assert!(
            timeout(Duration::from_millis(600), listener.accept())
                .await
                .is_err()
        );
    });
}

#[test]
fn retry_remains_available_when_the_terminal_reader_closes_after_the_gesture() {
    let mut root = crate::init();
    root.phase = crate::Phase::Failed;
    let (commands, input) = bounded(1);
    let (events, incoming) = bounded::<Event>(1);
    root.commands = Some(commands);
    root.incoming = Some(incoming);
    let mut runtime = rune::Runtime::new(
        root,
        crate::view,
        (1100.0, 760.0),
        rune::Env::new(false, 1.0),
    );
    runtime.update(crate::retry_connection);
    assert!(runtime.state.phase == crate::Phase::Reconnecting);
    assert!(matches!(input.try_recv(), Ok(Command::Retry)));
    drop(input);
    drop(events);
    runtime.update(|s, _| {
        assert!(crate::poll_chat(s, 8));
    });
    assert!(runtime.state.phase == crate::Phase::Failed);
}

#[test]
fn settings_terminal_transport_close_restores_an_unsettled_prompt_before_retry() {
    let mut root = crate::init();
    root.draft = rune::edit::TextEdit::new("keep queued text");
    root.phase = crate::Phase::Ready;
    let (commands, input) = bounded(1);
    let (events, incoming) = bounded(1);
    root.commands = Some(commands);
    root.incoming = Some(incoming);
    let mut runtime = rune::Runtime::new(
        root,
        crate::view,
        (1100.0, 760.0),
        rune::Env::new(false, 1.0),
    );
    runtime.update(crate::send);
    assert!(runtime.state.draft.text.is_empty());
    events.try_send(Event::Failed(false)).unwrap();
    runtime.update(crate::retry_connection);
    assert_eq!(
        runtime.state.composer.pending_text(),
        Some("keep queued text")
    );
    drop(input);
    drop(events);
    runtime.update(|s, _| {
        assert!(crate::poll_chat(s, 8));
    });
    assert_eq!(runtime.state.draft.text, "keep queued text");
    assert!(!runtime.state.composer.pending());
    assert!(runtime.state.composer.unconfirmed_id().is_some());
}

#[test]
fn an_unmarked_native_command_401_with_a_live_backend_session_has_one_unconfirmed_receipt_and_no_relogin()
 {
    platform::block_on(async {
        let (listener, mut prefs) = fixture().await;
        let (_sse, commands, events) = start(&listener, prefs.backend.take().unwrap()).await;
        commands
            .send(Command::Slash {
                attempt: "fixture-attempt".into(),
                name: "review".into(),
                text: "fixture".into(),
                instructions: None,
            })
            .await
            .unwrap();
        let command = request(&listener).await;
        assert!(command.first.ends_with("/session/command HTTP/1.1"));
        command.reply(401, json!({})).await;
        let status = request(&listener).await;
        assert_eq!(status.first, "GET /api/auth/status HTTP/1.1");
        status.reply(200, json!({"authenticated":true})).await;
        assert!(
            matches!(until(&events, |_| true).await, Event::PromptAcknowledged {
            attempted, outcome: crate::transport::PromptOutcome::Unconfirmed,
        } if attempted == "fixture-attempt")
        );
        assert!(
            timeout(Duration::from_millis(100), events.recv())
                .await
                .is_err()
        );
        commands.send(Command::Close).await.unwrap();
    });
}

#[test]
fn retry_waits_for_the_opening_stream_to_report_authentication() {
    platform::block_on(async {
        let (listener, mut prefs) = fixture().await;
        let (stream, commands, events) = start(&listener, prefs.backend.take().unwrap()).await;
        drop(stream);
        let opening = request(&listener).await;
        assert!(opening.first.starts_with("GET /api/events?"));
        commands.send(Command::Retry).await.unwrap();
        assert!(
            timeout(Duration::from_millis(100), listener.accept())
                .await
                .is_err()
        );
        opening.reply(401, json!({})).await;
        until(&events, |event| {
            matches!(event, Event::AuthenticationRequired(_))
        })
        .await;
    });
}
