use super::*;

#[test]
fn settings_direct_authentication_accepts_a_rotated_password_and_keeps_the_draft() {
    assert_direct_recovery(Some(401));
}

#[test]
fn settings_send_during_a_stream_outage_keeps_unconfirmed_lock_and_draft() {
    assert_direct_recovery(None);
}

#[test]
fn settings_rotation_conflict_restores_the_draft_without_replaying() {
    assert_direct_recovery(Some(409));
}

fn assert_direct_recovery(prompt_reply: Option<u16>) {
    platform::block_on(async {
        let (listener, mut prefs) = fixture().await;
        let mut backend = prefs.backend.take().unwrap();
        backend.workspace = "project".into();
        backend.session = "session".into();
        attest(&listener, &backend, "fixture-profile").await;
        let (stream, commands, events) = start(&listener, backend.clone()).await;
        let mut stream = Some(stream);
        let mut root = crate::init();
        prefs.backend = Some(backend);
        *root.settings.shared.borrow_mut() = prefs;
        root.draft = rune::edit::TextEdit::new("refused prompt");
        root.phase = crate::Phase::Ready;
        root.commands = Some(commands);
        root.incoming = Some(events);
        let mut runtime = rune::Runtime::new(
            root,
            crate::view,
            (1100.0, 760.0),
            rune::Env::new(false, 1.0),
        );
        let reconnect = if prompt_reply.is_none() {
            drop(stream.take());
            let meta = request(&listener).await;
            assert_eq!(meta.first, "GET /api/meta HTTP/1.1");
            meta.reply(200, json!({"apiContract":1,"serverId":"fixture-profile"}))
                .await;
            let reconnect = request(&listener).await;
            assert!(reconnect.first.starts_with("GET /api/events?"));
            wait_until(|| {
                runtime.update(|s, _| {
                    crate::poll_chat(s, 8);
                });
                matches!(
                    runtime.state.phase,
                    crate::Phase::StreamDisconnected { running: false }
                )
            })
            .await;
            assert!(crate::composer::can_send(&runtime.state));
            Some(reconnect)
        } else {
            None
        };
        runtime.update(crate::send);
        assert!(runtime.state.draft.text.is_empty());
        runtime.paste("a different draft");
        runtime.frame(0.02);
        assert!(runtime.state.draft.text.is_empty());
        async fn accept_prompt(listener: &TcpListener) -> Request {
            let mut saw_voice = false;
            let mut saw_placement = false;
            loop {
                let req = request(listener).await;
                if req
                    .first
                    .contains("/instructions/entries/codenomad.voice-mode ")
                {
                    saw_voice = true;
                    req.reply(200, json!({})).await;
                    continue;
                }
                if req
                    .first
                    .contains("/instructions/entries/codenomad.session-placement ")
                {
                    saw_placement = true;
                    req.reply(200, json!({})).await;
                    continue;
                }
                assert!(
                    saw_voice && saw_placement,
                    "B1 session instructions must sync before prompt dispatch"
                );
                return req;
            }
        }
        if let Some(reconnect) = reconnect {
            let prompt = accept_prompt(&listener).await;
            assert_eq!(
                prompt.first,
                "POST /workspaces/project/instance/api/session/session/prompt HTTP/1.1"
            );
            assert_eq!(prompt.body["text"], "refused prompt");
            prompt.reply(401, json!({})).await;
            let status = request(&listener).await;
            assert_eq!(status.first, "GET /api/auth/status HTTP/1.1");
            status.reply(200, json!({"authenticated":false})).await;
            reconnect.reply(401, json!({})).await;
        } else {
            let mut prompt = accept_prompt(&listener).await;
            assert_eq!(
                prompt.first,
                "POST /workspaces/project/instance/api/session/session/prompt HTTP/1.1"
            );
            assert_eq!(prompt.body["text"], "refused prompt");
            let status = prompt_reply.unwrap();
            if status == 409 {
                prompt
                    .reply_with_headers(status, json!({}), "x-codenomad-before-dispatch: 1\r\n")
                    .await;
            } else {
                prompt.reply(status, json!({})).await;
            }
            if prompt_reply == Some(401) {
                let status = request(&listener).await;
                assert_eq!(status.first, "GET /api/auth/status HTTP/1.1");
                status.reply(200, json!({"authenticated":false})).await;
            }
        }
        if prompt_reply == Some(409) {
            wait_until(|| {
                runtime.update(|s, _| {
                    crate::poll_chat(s, 8);
                });
                runtime.state.draft.text == "refused prompt" && !runtime.state.composer.pending()
            })
            .await;
            assert_eq!(runtime.state.draft.text, "refused prompt");
            drop(stream.take());
            let meta = request(&listener).await;
            assert_eq!(meta.first, "GET /api/meta HTTP/1.1");
            meta.reply(200, json!({"apiContract":1,"serverId":"fixture-profile"}))
                .await;
            let reconnect = request(&listener).await;
            assert!(reconnect.first.starts_with("GET /api/events?"));
            reconnect.reply(401, json!({})).await;
        }
        wait_until(|| {
            runtime.update(|s, _| {
                crate::poll_chat(s, 8);
            });
            runtime.state.phase == crate::Phase::Failed && runtime.state.commands.is_none()
        })
        .await;
        if let Some(mut stream) = stream {
            let closure = timeout(Duration::from_secs(30), stream.socket.read(&mut [0]))
                .await
                .unwrap();
            assert!(
                matches!(closure, Ok(0))
                    || closure
                        .is_err_and(|error| error.kind() == std::io::ErrorKind::ConnectionReset)
            );
        }
        if prompt_reply == Some(409) {
            let status = request(&listener).await;
            assert_eq!(status.first, "GET /api/auth/status HTTP/1.1");
            status.reply(200, json!({"authenticated":false})).await;
        }

        let update = |runtime: &mut rune::Runtime<crate::State>| {
            runtime.update(|s, _| {
                crate::chat::authentication::poll(s);
            });
            runtime.frame(0.02);
        };
        wait_until(|| {
            update(&mut runtime);
            runtime.find("direct-recovery-password").is_some()
        })
        .await;
        let (x, y) = runtime.find("direct-recovery-username").unwrap();
        runtime.pointer_down(x, y);
        runtime.pointer_up(x, y);
        runtime.frame(0.02);
        runtime.key(rune::KeyEvent {
            key: rune::Key::Home,
            mods: Default::default(),
        });
        runtime.paste(" operator-");
        runtime.frame(0.02);
        for password in ["old-fixture-password", "new-fixture-password"] {
            let (x, y) = runtime.find("direct-recovery-password").unwrap();
            runtime.pointer_down(x, y);
            runtime.pointer_up(x, y);
            runtime.frame(0.02);
            runtime.paste(password);
            runtime.frame(0.02);
            let (x, y) = runtime.find("direct-recovery-sign-in").unwrap();
            runtime.pointer_down(x, y);
            runtime.pointer_up(x, y);
            runtime.frame(0.02);
            let mut login = request(&listener).await;
            assert_eq!(login.first, "POST /api/auth/login HTTP/1.1");
            assert_eq!(login.body["password"], password);
            assert_eq!(login.body["username"], " operator-codenomad");
            if password.starts_with("old") {
                login.reply(401, json!({})).await;
                wait_until(|| {
                    update(&mut runtime);
                    runtime.find("direct-recovery-error").is_some()
                })
                .await;
                assert!(runtime.state.direct_authentication.password.text.is_empty());
            } else {
                login
                    .reply_with_headers(
                        200,
                        json!({"ok":true}),
                        "Set-Cookie: fixture=renewed; Path=/; HttpOnly\r\n",
                    )
                    .await;
            }
        }
        let mut identity = request(&listener).await;
        if prompt_reply.is_none() {
            assert_eq!(identity.first, "GET /api/meta HTTP/1.1");
            identity.reply(503, json!({})).await;
            wait_until(|| {
                update(&mut runtime);
                runtime.find("direct-recovery-error").is_some()
            })
            .await;
            let (x, y) = runtime.find("direct-recovery-check").unwrap();
            runtime.pointer_down(x, y);
            runtime.pointer_up(x, y);
            runtime.frame(0.02);
            let status = request(&listener).await;
            assert_eq!(status.first, "GET /api/auth/status HTTP/1.1");
            assert!(
                status
                    .headers
                    .to_ascii_lowercase()
                    .contains("\r\ncookie: fixture=renewed\r\n")
            );
            status.reply(200, json!({"authenticated":true})).await;
            identity = request(&listener).await;
        }
        assert_eq!(identity.first, "GET /api/meta HTTP/1.1");
        assert!(
            identity
                .headers
                .to_ascii_lowercase()
                .contains("\r\ncookie: fixture=renewed\r\n")
        );
        identity
            .reply(200, json!({"apiContract":1,"serverId":"fixture-profile"}))
            .await;
        let placement = request(&listener).await;
        assert_eq!(
            placement.first,
            "GET /workspaces/project/instance/api/session/session HTTP/1.1"
        );
        assert!(
            placement
                .headers
                .to_ascii_lowercase()
                .contains("\r\ncookie: fixture=renewed\r\n")
        );
        placement
            .reply(
                200,
                json!({"data":{"id":"session","location":{"directory":"/project"}}}),
            )
            .await;
        wait_until(|| {
            update(&mut runtime);
            runtime.state.phase == crate::Phase::Reconnecting
        })
        .await;
        assert_eq!(
            crate::settings::bound_backend(&runtime.state)
                .and_then(|backend| backend.session_directory)
                .as_deref(),
            Some("/project")
        );
        assert!(runtime.find("direct-recovery-dialog").is_none());
        assert_eq!(runtime.state.draft.text, "refused prompt");
        let resumed_meta = request(&listener).await;
        assert_eq!(resumed_meta.first, "GET /api/meta HTTP/1.1");
        resumed_meta
            .reply(200, json!({"apiContract":1,"serverId":"fixture-profile"}))
            .await;
        let mut resumed = request(&listener).await;
        assert!(resumed.first.starts_with("GET /api/events?"));
        assert!(
            resumed
                .headers
                .to_ascii_lowercase()
                .contains("\r\ncookie: fixture=renewed\r\n")
        );
        resumed
            .socket
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n")
            .await
            .unwrap();
        let history = request(&listener).await;
        assert_eq!(
            history.body,
            json!({"sessionID":"session","target":{"kind":"latest"}})
        );
        history.reply(200, window(&["recent"], false)).await;
        let status = request(&listener).await;
        assert_eq!(
            status.first,
            "GET /workspaces/project/instance/api/session/session HTTP/1.1"
        );
        status.reply(200, json!({"data":{}})).await;
        wait_until(|| {
            runtime.update(|s, _| {
                crate::poll_chat(s, 8);
            });
            runtime.state.phase == crate::Phase::Ready
        })
        .await;
        assert_eq!(runtime.state.draft.text, "refused prompt");
        assert_eq!(runtime.state.messages[0].id, "recent");
        if prompt_reply.is_none() || prompt_reply == Some(401) {
            assert!(
                runtime.state.composer.unconfirmed_id().is_some(),
                "unmarked 401 prompt must keep its unconfirmed lock when Sync omits the attempted ID"
            );
        }
    });
}
