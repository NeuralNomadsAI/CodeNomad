use super::super::*;
use crate::Phase;

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn reauthentication_settles_pending_prompt_and_rebinds_active_session() {
    crate::platform::block_on(async {
        let mut s = crate::init();
        crate::gallery::shell::fixture(&mut s);
        let mut ui = crate::workspace::Ui::new();
        ui.fixture_ready();
        s.workspace = Some(ui);
        let backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
        let project = Project {
            id: "proj-1".into(),
            path: "/repo".into(),
            temporary: false,
        };
        if let Some(l) = s.screen.launcher_mut() {
            l.connection = Some(backend.clone());
            l.project = Some(project.clone());
        }
        crate::workspace::opened(&mut s, &project);
        let bound = Backend {
            workspace: project.id.clone(),
            session: "ses-1".into(),
            ..backend.clone()
        };
        crate::workspace::bound(&mut s, &bound);
        let (_cmd_tx, _cmd_rx) = bounded::<crate::transport::Command>(1);
        s.commands = Some(_cmd_tx);
        let (ev_tx, ev_rx) = bounded::<crate::transport::Event>(4);
        s.incoming = Some(ev_rx);
        s.draft = TextEdit::new("unsent prompt");
        let (send_tx, send_rx) = bounded(1);
        s.commands = Some(send_tx);
        s.phase = Phase::Ready;
        let mut rt =
            rune::Runtime::new(s, crate::view, (1000.0, 800.0), rune::Env::new(false, 1.0));
        rt.update(|s, tx| {
            crate::composer::send(s, tx, false);
        });
        assert!(rt.state.composer.pending());
        assert!(rt.state.draft.text.is_empty());
        let attempted = match send_rx.try_recv().expect("sent prompt command") {
            crate::transport::Command::Prompt(prompt) => prompt.id.expect("prompt id"),
            other => panic!("unexpected command: {other:?}"),
        };

        rt.state.phase = Phase::Reconnecting;
        let (out, input) = bounded(1);
        {
            let l = rt.state.screen.launcher_mut().unwrap();
            l.authentication_required = true;
            l.result = Some(input);
            l.pending = true;
        }
        rt.state.show_launcher();
        let hold_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let hold_url = format!("http://{}/", hold_listener.local_addr().unwrap());
        let renewed = Backend::unauthenticated(&hold_url).unwrap();
        assert!(
            out.try_send(Ok(Reply::Connected(
                renewed.clone(),
                vec![project.clone()],
                "srv-1".into(),
                None,
            )))
            .is_ok()
        );
        rt.update(|s, tx| {
            assert!(poll(s, tx));
        });
        // Re-authentication keeps the old receiver alive until the in-flight prompt settles,
        // and preserves rebind_after_send across a tab switch round-trip.
        assert!(rt.state.composer.pending());
        assert!(!rt.state.screen.is_launcher());
        assert!(!rt.state.screen.launcher().unwrap().pending);
        rt.update(|s, tx| {
            crate::workspace::new_tab(s, tx);
            let _ = poll(s, tx);
            crate::workspace::select_index(s, 0, tx);
        });
        assert!(rt.state.composer.pending());
        assert!(!rt.state.screen.is_launcher());

        // When the old transport reports an explicit 401 rejection, the draft restores without locking sends
        // and the launcher automatically rebinds the session on the renewed connection.
        assert!(
            ev_tx
                .try_send(crate::transport::Event::PromptAcknowledged {
                    attempted,
                    outcome: crate::transport::PromptOutcome::Rejected,
                })
                .is_ok()
        );
        assert!(
            ev_tx
                .try_send(crate::transport::Event::AuthenticationRequired(
                    codenomad_client::transport::Authentication {
                        backend: bound,
                        confirmed: true,
                    },
                ))
                .is_ok()
        );
        rt.update(|s, tx| {
            assert!(crate::chat::events::poll_chat(s, 32));
            assert!(poll(s, tx));
        });
        assert!(!rt.state.composer.pending());
        assert_eq!(rt.state.draft.text, "unsent prompt");
        assert!(!rt.state.screen.is_launcher());
        assert!(!rt.state.screen.launcher().unwrap().authentication_required);
        assert!(rt.state.screen.launcher().unwrap().pending);
        // Settle the rebind reply on the renewed connection and verify the new commands channel allows sending.
        let rebound = Backend {
            workspace: project.id.clone(),
            session: "ses-1".into(),
            ..renewed
        };
        rt.state
            .screen
            .launcher_mut()
            .unwrap()
            .send_selected_for_test(rebound, "Chat");
        rt.update(|s, tx| {
            assert!(poll(s, tx));
        });
        assert!(!rt.state.screen.launcher().unwrap().pending);
        assert!(rt.state.commands.is_some());
        rt.state.phase = Phase::Ready;
        assert!(crate::composer::can_send(&rt.state));
        assert_eq!(rt.state.draft.text, "unsent prompt");
        drop(hold_listener);
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn retry_after_a_server_restart_reopens_the_folder_instead_of_the_old_workspace() {
    retry_after_restart(false, false);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_restarted_saved_server_reopens_the_folder_without_retry() {
    retry_after_restart(true, false);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_saved_server_folder_announced_closed_waits_for_retry() {
    retry_after_restart(true, true);
}

#[cfg(not(target_arch = "wasm32"))]
fn retry_after_restart(saved_server: bool, closed: bool) {
    crate::platform::block_on(async {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut s = crate::init();
        crate::gallery::shell::fixture(&mut s);
        let mut ui = crate::workspace::Ui::new();
        ui.fixture_ready();
        s.workspace = Some(ui);
        let address = format!("http://{}/", server.local_addr().unwrap());
        let backend = Backend::unauthenticated(&address).unwrap();
        let project = Project {
            id: "before-restart".into(),
            path: "/repo".into(),
            temporary: false,
        };
        let l = s.screen.launcher_mut().unwrap();
        l.connection = Some(backend.clone());
        l.server_id = Some("srv-1".into());
        if saved_server {
            let profile = serde_json::from_value(serde_json::json!({
                "id": "studio", "name": "Studio", "baseUrl": "https://studio.invalid"
            }))
            .unwrap();
            l.saved_server = Some(super::super::saved_server::Selection::fixture_connected(
                profile,
                backend.clone(),
                "srv-1".into(),
            ));
        }
        l.project = Some(project.clone());
        crate::workspace::opened(&mut s, &project);
        let bound = Backend {
            workspace: project.id.clone(),
            session: "ses-1".into(),
            ..backend.clone()
        };
        crate::workspace::bound(&mut s, &bound);
        let offline = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
        s.agent = Some(crate::agent::Ui::new(crate::agent::start(
            offline,
            s.wake.clone(),
        )));
        s.draft = TextEdit::new("unsent prompt");
        s.phase = Phase::Failed;
        let (out, input) = bounded(1);
        let l = s.screen.launcher_mut().unwrap();
        if closed {
            l.closed_projects.insert("before-restart".into());
        }
        l.authentication_required = true;
        l.result = Some(input);
        l.pending = true;
        let reply = Reply::Connected(backend, Vec::new(), "srv-1".into(), None);
        assert!(out.try_send(Ok(reply)).is_ok());

        assert!(poll(&mut s, &mut Tx::default()));
        // A saved server's restart needs no Retry; a project it announced closed does.
        let reopening = saved_server && !closed;
        assert_eq!(s.screen.launcher().unwrap().pending, reopening);
        if !reopening {
            crate::chat::connection::retry_connection(&mut s, &mut Tx::default());
        }
        assert!(s.screen.launcher().unwrap().pending);

        let folder_opened = async {
            let mut identity_checked = false;
            loop {
                let (socket, _) = server.accept().await.unwrap();
                let mut socket = BufReader::new(socket);
                let mut request = String::new();
                socket.read_line(&mut request).await.unwrap();
                assert!(!request.contains("before-restart"), "{request}");
                if request.starts_with("POST /api/workspaces ") {
                    assert!(identity_checked);
                    return;
                }
                if request.starts_with("GET /api/meta ") {
                    identity_checked = true;
                    let mut header = String::new();
                    while socket.read_line(&mut header).await.unwrap() > 2 {
                        header.clear();
                    }
                    let body = r#"{"apiContract":1,"serverId":"srv-1"}"#;
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    socket
                        .get_mut()
                        .write_all(response.as_bytes())
                        .await
                        .unwrap();
                }
            }
        };
        tokio::time::timeout(std::time::Duration::from_secs(30), folder_opened)
            .await
            .expect("the saved folder must be opened again");
        let (_, saved) = crate::workspace::active_workspace(&s).unwrap();
        assert_eq!(
            saved.drafts.get("ses-1").map(String::as_str),
            Some("unsent prompt")
        );
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn deferred_rebind_does_not_drain_fast_failure_in_same_poll_tick() {
    crate::platform::block_on(async {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let fast_fail_url = format!("http://{}/", listener.local_addr().unwrap());
        let acceptor = std::thread::spawn(move || {
            if let Ok((stream, _)) = listener.accept() {
                drop(stream);
            }
        });

        let mut s = crate::init();
        crate::gallery::shell::fixture(&mut s);
        let mut ui = crate::workspace::Ui::new();
        ui.fixture_ready();
        s.workspace = Some(ui);
        let backend = Backend::unauthenticated(&fast_fail_url).unwrap();
        let project = Project {
            id: "proj-fast".into(),
            path: "/repo".into(),
            temporary: false,
        };
        if let Some(l) = s.screen.launcher_mut() {
            l.connection = Some(backend.clone());
            l.project = Some(project.clone());
            l.rebind_after_send = Some("ses-fast".into());
        }
        crate::workspace::opened(&mut s, &project);
        let bound = Backend {
            workspace: project.id.clone(),
            session: "ses-fast".into(),
            ..backend
        };
        crate::workspace::bound(&mut s, &bound);
        let (_cmd_tx, _cmd_rx) = bounded::<crate::transport::Command>(1);
        s.commands = Some(_cmd_tx);
        let (_ev_tx, ev_rx) = bounded::<crate::transport::Event>(1);
        s.incoming = Some(ev_rx);
        s.phase = Phase::Ready;

        let mut rt =
            rune::Runtime::new(s, crate::view, (1000.0, 800.0), rune::Env::new(false, 1.0));
        // The triggering poll starts deferred_rebind and must not drain the just-launched job
        // in the same tick even when the peer drops the connection immediately.
        rt.update(|s, tx| {
            assert!(poll(s, tx));
        });
        assert!(rt.state.screen.launcher().unwrap().pending);
        assert!(
            rt.state
                .screen
                .launcher()
                .unwrap()
                .rebind_after_send
                .is_none()
        );

        let deadline = Instant::now() + std::time::Duration::from_secs(30);
        while rt.state.screen.launcher().unwrap().pending && Instant::now() < deadline {
            crate::platform::sleep(std::time::Duration::from_millis(10)).await;
            rt.update(|s, tx| {
                let _ = poll(s, tx);
            });
        }
        assert!(
            !rt.state.screen.launcher().unwrap().pending,
            "subsequent poll must settle the fast-failing rebind job"
        );
        let _ = acceptor.join();
    });
}

#[test]
fn failed_session_selection_reply_cannot_hide_authentication_required() {
    let mut s = crate::init();
    crate::gallery::shell::fixture(&mut s);
    let mut ui = crate::workspace::Ui::new();
    ui.fixture_ready();
    s.workspace = Some(ui);
    let backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    let project = Project {
        id: "proj-1".into(),
        path: "/repo".into(),
        temporary: false,
    };
    crate::workspace::opened(&mut s, &project);
    let bound = Backend {
        workspace: project.id.clone(),
        session: "ses-1".into(),
        ..backend.clone()
    };
    crate::workspace::bound(&mut s, &bound);
    s.phase = Phase::Failed;
    s.show_launcher();
    let (out, input) = bounded(1);
    let ticket = s.notifications.navigation_ticket();
    let occurrence = {
        let l = s.screen.launcher_mut().unwrap();
        l.authentication_required = true;
        l.result = Some(input);
        l.fixture_selection_occurrence(ticket)
    };
    assert!(
        out.try_send(Ok(Reply::Selected(
            occurrence,
            vec![],
            Some((
                bound.clone(),
                "Retry".into(),
                None,
                Instant::now(),
                "root".into()
            )),
            None,
        )))
        .is_ok()
    );
    let mut rt = rune::Runtime::new(s, crate::view, (1000.0, 800.0), rune::Env::new(false, 1.0));
    rt.update(|s, tx| {
        assert!(poll(s, tx));
    });
    assert!(rt.state.screen.is_launcher());
    assert!(rt.state.screen.launcher().unwrap().authentication_required);

    // Late Reply::Placed while authentication_required must also stay on the login screen.
    let (placed_out, placed_in) = bounded(1);
    {
        let l = rt.state.screen.launcher_mut().unwrap();
        l.result = Some(placed_in);
        l.pending = true;
    }
    assert!(
        placed_out
            .try_send(Ok(Reply::Placed(
                bound,
                "Moved".into(),
                "wt-1".into(),
                true,
                true,
            )))
            .is_ok()
    );
    rt.update(|s, tx| {
        assert!(poll(s, tx));
    });
    assert!(rt.state.screen.is_launcher());
    assert!(rt.state.screen.launcher().unwrap().authentication_required);

    // Reply::Created whose navigation ticket was superseded (e.g. a newer Files preview opened)
    // inserts the created session into the list without stealing focus from the current screen.
    let old_ticket = rt.state.notifications.navigation_ticket();
    rt.state.notifications.supersede_navigation();
    let (created_out, created_in) = bounded(1);
    {
        let l = rt.state.screen.launcher_mut().unwrap();
        l.authentication_required = false;
        l.result = Some(created_in);
        l.pending = true;
    }
    let created_backend = Backend {
        workspace: "proj-1".into(),
        session: "ses-new".into(),
        ..backend
    };
    assert!(
        created_out
            .try_send(Ok(Reply::Created(
                created_backend,
                "New".into(),
                "root".into(),
                String::new(),
                None,
                Some(old_ticket),
                None,
            )))
            .is_ok()
    );
    rt.update(|s, tx| {
        assert!(poll(s, tx));
    });
    assert!(rt.state.screen.is_launcher());
    assert!(
        rt.state
            .screen
            .launcher()
            .unwrap()
            .sessions
            .iter()
            .any(|row| row.id == "ses-new")
    );
}

#[test]
fn reauthentication_hydrates_unbound_restored_attachment_draft() {
    let mut s = crate::init();
    crate::gallery::shell::fixture(&mut s);
    let mut ui = crate::workspace::Ui::new();
    ui.fixture_ready();
    let backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    let project = Project {
        id: "proj-att".into(),
        path: "/repo-att".into(),
        temporary: false,
    };
    let mut draft = crate::composer::draft::Draft::default();
    draft
        .attachments
        .push(crate::composer::draft::Attachment::Path(
            "src/main.rs".into(),
        ));
    let saved_parts =
        crate::composer::draft_storage::SavedParts::capture(&draft, false, &TextEdit::new("fix"))
            .unwrap();
    let snapshot = crate::workspace::Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: vec![crate::workspace::Tab::Workspace(
            crate::workspace::Workspace {
                backend_id: Some("external".into()),
                server_id: Some("srv-att".into()),
                folder: project.path.clone(),
                project_name: None,
                temporary: false,
                occurrence: 0,
                workspace_id: Some(project.id.clone()),
                active_session_id: Some("ses-att".into()),
                drafts: [("ses-att".into(), "fix".into())].into_iter().collect(),
                attachment_drafts: ["ses-att".into()].into_iter().collect(),
                attachment_parts: [("ses-att".into(), saved_parts)].into_iter().collect(),
                view: Default::default(),
            },
        )],
        active: Some(0),
    };
    ui.fixture_hydrate(snapshot);
    s.workspace = Some(ui);
    let opening = s
        .screen
        .launcher()
        .unwrap()
        .openings
        .begin(backend.clone(), "tab-0")
        .unwrap()
        .fixture_opening(project.clone());
    let bound_backend = Backend {
        workspace: project.id.clone(),
        session: "ses-att".into(),
        ..backend.clone()
    };

    // Auth expires before Reply::Opened is processed: Restored::Bound is skipped, leaving
    // Screen::Launcher active with s.files == None and saved attachment parts unhydrated.
    s.show_launcher();
    let (open_out, open_in) = bounded(1);
    {
        let l = s.screen.launcher_mut().unwrap();
        l.connection = Some(backend.clone());
        l.server_id = Some("srv-att".into());
        l.authentication_required = true;
        l.result = Some(open_in);
        l.pending = true;
    }
    assert!(
        open_out
            .try_send(Ok(Reply::Opened(
                opening,
                Sessions {
                    rows: vec![],
                    next: None
                },
                Restored::Bound(Box::new((
                    bound_backend.clone(),
                    "Title".into(),
                    "root".into(),
                    None,
                ))),
            )))
            .is_ok()
    );
    let mut rt = rune::Runtime::new(s, crate::view, (1000.0, 800.0), rune::Env::new(false, 1.0));
    rt.update(|s, tx| {
        assert!(poll(s, tx));
    });
    assert!(rt.state.screen.is_launcher());
    assert!(rt.state.files.is_none());

    // Reauthentication keeps Screen::Launcher until Reply::Selected binds the session so
    // workspace::bound hydrates the recoverable attachment parts and initializes Files.
    let (conn_out, conn_in) = bounded(1);
    {
        let l = rt.state.screen.launcher_mut().unwrap();
        l.result = Some(conn_in);
        l.pending = true;
    }
    assert!(
        conn_out
            .try_send(Ok(Reply::Connected(
                backend,
                vec![project],
                "srv-att".into(),
                None,
            )))
            .is_ok()
    );
    rt.update(|s, tx| {
        assert!(poll(s, tx));
    });
    assert!(rt.state.screen.is_launcher());
    assert!(rt.state.screen.launcher().unwrap().pending);

    rt.state
        .screen
        .launcher_mut()
        .unwrap()
        .send_selected_for_test(bound_backend, "Title");
    rt.update(|s, tx| {
        assert!(poll(s, tx));
    });
    assert!(!rt.state.screen.is_launcher());
    assert_eq!(rt.state.draft.text, "fix");
    assert!(!rt.state.composer.attachments_missing);
    assert_eq!(rt.state.composer.draft.attachments.len(), 1);
    assert!(rt.state.files.is_some());
}
