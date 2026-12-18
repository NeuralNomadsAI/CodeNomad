use super::{
    Backend, Key, TextEdit, primary_mods, project_runtime, send_key, workspace, workspace_state,
};
#[cfg(not(target_arch = "wasm32"))]
use super::{
    KeyEvent, Mods, Project, Runtime, Session, State, json, session_new_mods, settings, settle,
};
use crate::Phase;

#[test]
#[cfg(not(target_arch = "wasm32"))]
fn session_new_creates_and_binds_session_immediately_and_honors_guards_and_overrides() {
    use crate::files::test_http::Http as Fixture;
    crate::platform::block_on(async {
        let http = Fixture::new().await;
        let mut s = workspace_state(1);
        let project = Project {
            id: "proj-1".into(),
            path: "/repo".into(),
            temporary: false,
        };
        let l = s.screen.launcher_mut().unwrap();
        l.connection = Some(http.backend.clone());
        l.project = Some(project.clone());
        workspace::opened(&mut s, &project);
        let mut rt = project_runtime(s);
        let session_new = session_new_mods();

        // Uncertain prior creation blocks session-new.
        rt.state.phase = Phase::Ready;
        rt.state.screen.launcher_mut().unwrap().creation_uncertain = true;
        send_key(&mut rt, Key::Command('n'), session_new);
        assert!(!rt.state.screen.launcher().unwrap().pending);
        rt.state.screen.launcher_mut().unwrap().creation_uncertain = false;

        async fn expect_create(rt: &mut Runtime<State>, http: &Fixture, id: &str) {
            assert!(rt.state.screen.launcher().unwrap().pending);
            loop {
                let req = http.accept().await;
                if req
                    .header
                    .starts_with("GET /workspaces/proj-1/instance/api/session/")
                {
                    let _ = req
                        .try_reply(
                            200,
                            json!({"data":{"id":"s-1","title":"","location":{"directory":"/repo"}}}),
                        )
                        .await;
                    continue;
                }
                if req
                    .header
                    .starts_with("POST /workspaces/proj-1/instance/api/session ")
                {
                    req.reply(
                        200,
                        json!({"data":{"id":id,"title":"","location":{"directory":"/repo"}}}),
                    )
                    .await;
                    break;
                }
                let _ = req.try_reply(404, json!({})).await;
            }
            let bind_want = format!("GET /workspaces/proj-1/instance/api/session/{id}");
            loop {
                let req = http.accept().await;
                if req.header.starts_with(&bind_want) {
                    req.reply(
                        200,
                        json!({"data":{"id":id,"title":"","location":{"directory":"/repo"}}}),
                    )
                    .await;
                    break;
                }
                let _ = req.try_reply(404, json!({})).await;
            }
            for _ in 0..300 {
                let mut done = false;
                rt.update(|s, tx| done = crate::launcher::poll(s, tx));
                if done {
                    break;
                }
                crate::platform::sleep(std::time::Duration::from_millis(10)).await;
            }
            settle(rt);
            assert_eq!(workspace::active_session(&rt.state), Some(id));
        }

        // In-flight prompt send keeps session-new enabled; it creates and binds immediately.
        let (cmd_tx, cmd_rx) = codenomad_client::bounded(1);
        rt.update(|state, tx| {
            state.phase = Phase::Ready;
            state.commands = Some(cmd_tx);
            state.draft = TextEdit::new("in-flight prompt");
            crate::composer::send(state, tx, false);
        });
        assert!(matches!(
            cmd_rx.try_recv(),
            Ok(crate::transport::Command::Prompt(_))
        ));
        send_key(&mut rt, Key::Command('n'), session_new);
        expect_create(&mut rt, &http, "new-0").await;
        rt.state.composer = Default::default();
        rt.state.commands = None;

        // Streaming still allows session-new (creates and binds immediately).
        rt.state.phase = Phase::Streaming;
        send_key(&mut rt, Key::Command('n'), session_new);
        expect_create(&mut rt, &http, "new-1").await;

        // Custom override replaces default and creates a new session.
        settings::fixture_shortcuts(&rt.state, json!({"session-new": [{"key": "f7"}]}));
        send_key(&mut rt, Key::Command('n'), session_new);
        assert!(!rt.state.screen.launcher().unwrap().pending);
        send_key(&mut rt, Key::Function(7), Mods::default());
        expect_create(&mut rt, &http, "new-2").await;
    });
}

#[test]
fn close_session_preserves_project_files_git_and_draft_and_honors_guards() {
    let mut s = workspace_state(1);
    let backend = Backend {
        workspace: "header-windows".into(),
        session: "session".into(),
        ..Backend::unauthenticated("http://127.0.0.1:9/").unwrap()
    };
    if let Some(l) = s.screen.launcher_mut() {
        l.connection = Some(Backend::unauthenticated("http://127.0.0.1:9/").unwrap());
    }
    workspace::bound(&mut s, &backend);
    let mut files = crate::files::Ui::new(
        backend.clone(),
        "/repo".into(),
        s.reads.clone(),
        s.wake.clone(),
    )
    .with_documents(s.documents.clone(), "tab-0".into());
    files.online(true);
    files.tree.select("src".into());
    let _ = files.tree.toggle("src");
    assert!(files.tree.expanded("src"));
    files.open("draft.txt".into());
    files.reader.scene(Ok(codenomad_client::files::Preview {
        workspace_id: backend.workspace.clone(),
        path: "draft.txt".into(),
        bytes: b"original".to_vec(),
        version: Some("v1".into()),
    }));
    files.document.poll(&mut files.reader);
    let scope = files.document.scope();
    files.document.input(scope).replace_text("unsaved edit");
    files.document.changed(scope);
    s.files = Some(files);
    crate::git::connected(&mut s, &backend);
    crate::git::fixture_commit_draft(&mut s, Some("wip commit"));
    s.draft = TextEdit::new("unsent draft");
    let mut rt = project_runtime(s);
    assert!(!rt.state.screen.is_launcher());
    assert_eq!(workspace::active_session(&rt.state), Some("session"));

    // Dirty file editor blocks close-session even after the reader closes while retained in store.
    send_key(&mut rt, Key::Command('w'), primary_mods(true));
    assert!(!rt.state.screen.is_launcher());
    assert_eq!(workspace::active_session(&rt.state), Some("session"));

    if let Some(files) = &mut rt.state.files {
        files.close_reader();
    }
    assert!(rt.state.documents.has_tab_edits("tab-0"));
    send_key(&mut rt, Key::Command('w'), primary_mods(true));
    assert!(!rt.state.screen.is_launcher());
    assert_eq!(workspace::active_session(&rt.state), Some("session"));

    if let Some(files) = &mut rt.state.files {
        files.open("draft.txt".into());
        files.reader.scene(Ok(codenomad_client::files::Preview {
            workspace_id: backend.workspace.clone(),
            path: "draft.txt".into(),
            bytes: b"original".to_vec(),
            version: Some("v1".into()),
        }));
        files.document.poll(&mut files.reader);
        let scope = files.document.scope();
        files.document.input(scope).replace_text("original");
        files.document.changed(scope);
    }

    // Unconfirmed slash command and prompt do NOT trap closing/switching, and both locks survive reopen.
    let (cmd_tx, cmd_rx) = codenomad_client::bounded(2);
    rt.state.commands = Some(cmd_tx);
    rt.state.phase = Phase::Ready;
    rt.state.composer.picker.add_test_command("compact");
    rt.state.draft = TextEdit::new("/compact ");
    rt.update(|s, tx| crate::composer::send(s, tx, false));
    let crate::transport::Command::Slash {
        attempt: slash_id, ..
    } = cmd_rx.try_recv().unwrap()
    else {
        panic!("expected slash command");
    };
    crate::composer::acknowledge(
        &mut rt.state,
        &slash_id,
        crate::transport::PromptOutcome::Unconfirmed,
    );
    assert!(rt.state.command_receipts.has_for_state(&rt.state));

    rt.state.draft = TextEdit::new("unsent draft");
    rt.update(|s, tx| crate::composer::send(s, tx, false));
    let crate::transport::Command::Prompt(sent) = cmd_rx.try_recv().unwrap() else {
        panic!("expected prompt");
    };
    let unconfirmed_id = sent.id.unwrap();
    crate::composer::acknowledge(
        &mut rt.state,
        &unconfirmed_id,
        crate::transport::PromptOutcome::Unconfirmed,
    );
    assert_eq!(
        rt.state.composer.unconfirmed_id(),
        Some(unconfirmed_id.as_str())
    );
    rt.state.phase = Phase::Ready;
    assert!(rt.state.command_receipts.has_for_state(&rt.state));
    assert!(crate::launcher::can_change_session(&rt.state));

    // Closing a streaming session only unselects it; the draft and admitted writes stay owned.
    rt.state.phase = Phase::Streaming;
    send_key(&mut rt, Key::Command('w'), primary_mods(true));
    assert!(rt.state.screen.is_launcher());
    assert!(rt.state.screen.launcher().unwrap().project.is_some());
    assert_eq!(workspace::active_session(&rt.state), None);
    assert!(
        rt.state
            .files
            .as_ref()
            .is_some_and(|ui| ui.tree.expanded("src"))
    );
    assert_eq!(
        crate::git::fixture_commit_draft(&mut rt.state, None).as_deref(),
        Some("wip commit")
    );
    let snap = rt.state.workspace.as_ref().unwrap().snapshot();
    let workspace::Tab::Workspace(saved) = &snap.tabs[0] else {
        panic!("expected workspace tab");
    };
    assert_eq!(
        saved.drafts.get("session").map(String::as_str),
        Some("unsent draft")
    );
    let restored = workspace::bound(&mut rt.state, &backend);
    assert_eq!(restored, "unsent draft");
    assert_eq!(
        rt.state.composer.unconfirmed_id(),
        Some(unconfirmed_id.as_str())
    );
    assert!(rt.state.command_receipts.has_for_state(&rt.state));
    rt.state.draft = rune::edit::TextEdit::new("/compact ");
    assert!(crate::composer::command_held(&rt.state));
}

#[test]
#[cfg(not(target_arch = "wasm32"))]
fn session_prev_and_next_select_visible_sessions_and_respect_overrides() {
    use crate::files::test_http::Http as Fixture;
    crate::platform::block_on(async {
        let http = Fixture::new().await;
        let mut s = workspace_state(1);
        let project = Project {
            id: "proj-1".into(),
            path: "/repo".into(),
            temporary: false,
        };
        let l = s.screen.launcher_mut().unwrap();
        l.connection = Some(http.backend.clone());
        l.project = Some(project.clone());
        l.sessions = vec![
            Session {
                id: "s-1".into(),
                title: "Alpha".into(),
            },
            Session {
                id: "s-2".into(),
                title: "Beta".into(),
            },
            Session {
                id: "s-3".into(),
                title: "Gamma".into(),
            },
        ];
        workspace::opened(&mut s, &project);
        let bound = Backend {
            workspace: "proj-1".into(),
            session: "s-1".into(),
            ..http.backend.clone()
        };
        workspace::bound(&mut s, &bound);
        let mut rt = project_runtime(s);

        async fn expect_bind(rt: &mut Runtime<State>, http: &Fixture, expected: &str) {
            assert!(
                rt.state.screen.launcher().unwrap().pending,
                "expected pending session bind for {expected}"
            );
            let title = match expected {
                "s-1" => "Alpha",
                "s-2" => "Beta",
                _ => "Gamma",
            };
            let want = format!("GET /workspaces/proj-1/instance/api/session/{expected}");
            loop {
                let req = http.accept().await;
                if req.header.starts_with(&want) {
                    req.reply(
                        200,
                        json!({"data":{"id":expected,"title":title,"location":{"directory":"/repo"}}}),
                    )
                    .await;
                    break;
                }
                assert!(
                    !req.header
                        .starts_with("GET /workspaces/proj-1/instance/api/session/"),
                    "unexpected session request: {}",
                    req.header
                );
                let _ = req.try_reply(404, json!({})).await;
            }
            for _ in 0..300 {
                rt.update(|s, tx| {
                    crate::launcher::poll(s, tx);
                });
                if !rt.state.screen.launcher().unwrap().pending {
                    break;
                }
                crate::platform::sleep(std::time::Duration::from_millis(10)).await;
            }
            settle(rt);
            assert_eq!(workspace::active_session(&rt.state), Some(expected));
        }

        // session-next (Ctrl+Shift+] via logical '}') moves s-1 -> s-2.
        send_key(&mut rt, Key::Command('}'), primary_mods(true));
        expect_bind(&mut rt, &http, "s-2").await;

        // session-prev (Ctrl+Shift+[ via logical '{') moves s-2 -> s-1.
        send_key(&mut rt, Key::Command('{'), primary_mods(true));
        expect_bind(&mut rt, &http, "s-1").await;

        // session-prev wraps s-1 -> s-3.
        send_key(&mut rt, Key::Command('{'), primary_mods(true));
        expect_bind(&mut rt, &http, "s-3").await;

        // session-tab-2 jumps directly to the 2nd visible session (s-2); out-of-range session-tab-9 is a silent no-op.
        send_key(&mut rt, Key::Command('2'), primary_mods(true));
        expect_bind(&mut rt, &http, "s-2").await;
        send_key(&mut rt, Key::Command('9'), primary_mods(true));
        assert!(!rt.state.screen.launcher().unwrap().pending);
        assert_eq!(workspace::active_session(&rt.state), Some("s-2"));

        // Key repeat on session-tab-1 does not trigger navigation.
        rt.repeat_key(KeyEvent {
            key: Key::Command('1'),
            mods: primary_mods(true),
        });
        settle(&mut rt);
        assert!(!rt.state.screen.launcher().unwrap().pending);
        assert_eq!(workspace::active_session(&rt.state), Some("s-2"));

        // Filtered search restricts session-next and session-tab-1 to matching visible sessions only.
        {
            let l = rt.state.screen.launcher_mut().unwrap();
            l.show_search = true;
            l.search = TextEdit::new("Alpha");
        }
        send_key(&mut rt, Key::Command('2'), primary_mods(true));
        assert!(!rt.state.screen.launcher().unwrap().pending);
        send_key(&mut rt, Key::Command('1'), primary_mods(true));
        expect_bind(&mut rt, &http, "s-1").await;

        // Custom override and explicit empty disable work on session-tab-3.
        {
            let l = rt.state.screen.launcher_mut().unwrap();
            l.show_search = false;
            l.search = TextEdit::new("");
        }
        settings::fixture_shortcuts(
            &rt.state,
            json!({"session-tab-3": [{"key": "f8"}], "session-tab-2": []}),
        );
        send_key(&mut rt, Key::Command('2'), primary_mods(true));
        assert!(!rt.state.screen.launcher().unwrap().pending);
        send_key(&mut rt, Key::Function(8), Mods::default());
        expect_bind(&mut rt, &http, "s-3").await;

        // Streaming allows session-tab-1 (session switching stays enabled during streaming).
        rt.state.phase = Phase::Streaming;
        send_key(&mut rt, Key::Command('1'), primary_mods(true));
        expect_bind(&mut rt, &http, "s-1").await;
        // Return to s-3 via F8 override before testing search-filtered session-next.
        rt.state.phase = Phase::Ready;
        send_key(&mut rt, Key::Function(8), Mods::default());
        expect_bind(&mut rt, &http, "s-3").await;
        settings::fixture_shortcuts(&rt.state, json!({}));

        // Re-verify session-next under search filter.
        {
            let l = rt.state.screen.launcher_mut().unwrap();
            l.show_search = true;
            l.search = TextEdit::new("Alpha");
        }
        send_key(&mut rt, Key::Command('}'), primary_mods(true));
        expect_bind(&mut rt, &http, "s-1").await;

        // Override on session-next moves s-1 -> s-2.
        {
            let l = rt.state.screen.launcher_mut().unwrap();
            l.show_search = false;
            l.search = TextEdit::new("");
        }
        settings::fixture_shortcuts(&rt.state, json!({"session-next": [{"key": "f8"}]}));
        send_key(&mut rt, Key::Function(8), Mods::default());
        expect_bind(&mut rt, &http, "s-2").await;
    });
}
