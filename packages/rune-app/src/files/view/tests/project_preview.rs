use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};

fn settle_shell(rt: &mut Runtime<State>) {
    for _ in 0..20 {
        rt.update(|s, tx| {
            crate::shell::sync(s);
            crate::files::view::poll_actions(s, tx);
        });
        rt.frame(0.025);
    }
}

fn no_session_project_runtime(http: &http::Http) -> Runtime<State> {
    let mut state = crate::init();
    let mut project_backend = http.backend.clone();
    project_backend.session.clear();
    let project = crate::catalog::Project {
        id: project_backend.workspace.clone(),
        path: "/private".into(),
        temporary: false,
    };
    let mut launcher = crate::launcher::Launcher::fixture();
    launcher.project = Some(project.clone());
    launcher.sessions = vec![crate::catalog::Session {
        id: "ses_existing".into(),
        title: "Existing conversation".into(),
    }];
    state.screen = crate::Screen::Launcher(Box::new(launcher));
    let mut workspace = crate::workspace::Ui::new();
    workspace.fixture_ready();
    state.workspace = Some(workspace);
    crate::workspace::opened(&mut state, &project);
    crate::files::bind(&mut state, &project_backend);
    state.git.owner = Some(crate::git::Ui::new(
        project_backend,
        Some(project.path),
        state.reads.clone(),
        state.wake.clone(),
    ));
    let ui = state.files.as_mut().unwrap();
    ui.online(true);
    let entry = |name: &str, kind| Entry {
        path: name.into(),
        name: name.into(),
        kind,
        absolute_path: None,
        directory_identity: None,
        size: None,
        modified_at: None,
    };
    ui.tree.activate(true);
    let read = ui.tree.take_refresh().pop().unwrap();
    ui.tree.complete(
        read,
        Ok(vec![
            entry("src", EntryKind::Directory),
            entry("notes.txt", EntryKind::File),
        ]),
        Ok,
    );
    let mut rt = Runtime::new(state, english, (1400.0, 900.0), Env::new(false, 1.0));
    rt.on_key = Some(crate::shell::keys);
    settle_shell(&mut rt);
    click(&mut rt, "right-panel-tab-files");
    settle_shell(&mut rt);
    rt
}

async fn open_via_eye(rt: &mut Runtime<State>, http: &http::Http, path: &str, text: &str) {
    let eye = format!("workspace-actions:{path}:pinned:preview");
    click(rt, &eye);
    rt.state.files.as_mut().unwrap().poll(20.0);
    let mut saw_preview = false;
    let mut saw_location = false;
    for _ in 0..2 {
        let request = http.accept().await;
        if request.header.contains("/instance/api/location") {
            assert!(!saw_location, "duplicate location read: {}", request.header);
            saw_location = true;
            request
                .reply(
                    200,
                    serde_json::json!({
                        "data": {
                            "directory": "/private",
                            "project": {"id": "project-native"}
                        }
                    }),
                )
                .await;
        } else {
            assert!(
                request
                    .header
                    .starts_with("GET /api/workspaces/owned/files/preview?")
                    && request.header.contains(&format!("path={path}"))
                    && request.header.contains("directory=%2Fprivate"),
                "unexpected request: {}",
                request.header
            );
            assert!(!saw_preview, "duplicate preview read: {}", request.header);
            saw_preview = true;
            request
                .preview(path, &STANDARD.encode(text), Some("v1"))
                .await;
        }
        rt.state.files.as_mut().unwrap().poll(20.0);
    }
    assert!(saw_preview && saw_location);
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        rt.update_if(|state, _| state.files.as_mut().unwrap().poll(20.0));
        let ui = rt.state.files.as_ref().unwrap();
        if !ui.reader.busy() && ui.document.editable() {
            break;
        }
        assert!(Instant::now() < deadline, "project preview deadline");
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    settle_shell(rt);
}

#[test]
fn project_file_preview_opens_without_session_and_returns_to_no_session_view() {
    crate::platform::block_on(async {
        let http = http::Http::new().await;
        let mut rt = no_session_project_runtime(&http);
        let eye = "workspace-actions:notes.txt:pinned:preview";

        assert!(rt.state.screen.is_launcher());
        assert_eq!(crate::workspace::active_session(&rt.state), None);
        assert!(rt.state.no_session_composer_active());
        assert!(rt.find("no-session-empty-viewport").is_some());
        assert!(rt.find("composer").is_some());

        let tree_before = rt.accessibility_json();
        assert!(accessible(&tree_before, "git-no-session").is_none());
        assert!(
            !tree_before
                .to_string()
                .contains("Select a session to preview files."),
            "Workspace must not claim a session is required for file previews"
        );
        let eye_disabled = rt
            .accessibility_tree()
            .nodes
            .into_iter()
            .find(|(_, node)| node.author_id() == Some(eye))
            .expect("project preview eye")
            .1
            .is_disabled();
        assert!(
            !eye_disabled,
            "preview eye must be enabled without a session"
        );

        // Opening via the eye renders the real reader without creating or selecting a session.
        let body = "hello from project\n";
        open_via_eye(&mut rt, &http, "notes.txt", body).await;

        assert!(crate::files::has_preview(&rt.state));
        assert!(rt.state.screen.is_launcher());
        assert_eq!(crate::workspace::active_session(&rt.state), None);
        assert!(!rt.state.no_session_composer_active());
        assert!(rt.find("no-session-empty-viewport").is_none());
        assert!(rt.find("composer").is_none());
        assert!(rt.find("file-attach-composer").is_none());
        assert_eq!(rt.state.files.as_ref().unwrap().document.edit().text, body);
        assert!(
            rt.elements()
                .iter()
                .any(|node| editable_source(&node.path, &node.role) && node.visible[3] > 0.0)
        );
        let tree = rt.accessibility_json();
        let close_node = accessible(&tree, "file-close").expect("file-close");
        assert_eq!(close_node["name"].as_str(), Some("Close preview"));

        // Close button returns cleanly to the no-session project view and composer.
        click(&mut rt, "file-close");
        settle_shell(&mut rt);
        assert!(!crate::files::has_preview(&rt.state));
        assert!(rt.state.screen.is_launcher());
        assert_eq!(crate::workspace::active_session(&rt.state), None);
        assert!(rt.state.no_session_composer_active());
        assert!(rt.find("no-session-empty-viewport").is_some());
        assert!(rt.find("composer").is_some());

        // Escape also closes the project-level preview without creating a session.
        open_via_eye(&mut rt, &http, "notes.txt", body).await;
        assert!(crate::files::has_preview(&rt.state));
        let escape = KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        };
        rt.key(escape.clone());
        rt.key_up(escape);
        settle_shell(&mut rt);
        assert!(!crate::files::has_preview(&rt.state));
        assert!(rt.state.screen.is_launcher());
        assert!(rt.state.no_session_composer_active());
        assert!(rt.find("no-session-empty-viewport").is_some());

        // Toggling the active eye closes the preview too.
        open_via_eye(&mut rt, &http, "notes.txt", body).await;
        assert!(crate::files::has_preview(&rt.state));
        click(&mut rt, eye);
        settle_shell(&mut rt);
        assert!(!crate::files::has_preview(&rt.state));
        assert!(rt.state.screen.is_launcher());
        assert!(rt.find("no-session-empty-viewport").is_some());

        http.quiet().await;
    });
}

#[test]
fn starting_conversation_closes_project_file_preview() {
    crate::platform::block_on(async {
        let http = http::Http::new().await;
        let mut rt = no_session_project_runtime(&http);

        open_via_eye(&mut rt, &http, "notes.txt", "preview text\n").await;
        assert!(crate::files::has_preview(&rt.state));
        assert!(rt.find("file-close").is_some());

        // Pending session selection immediately replaces the project file reader.
        rt.update(|s, _| {
            crate::launcher::fixture_pending_selection(s, "ses_existing", "Existing conversation");
        });
        settle_shell(&mut rt);
        assert!(rt.find("file-close").is_none());

        // Binding a conversation closes the project file preview and opens the chat view.
        rt.update(|s, tx| {
            s.notifications.supersede_navigation();
            crate::launcher::bind_for_test(
                s,
                http.backend.clone(),
                "Existing conversation".into(),
                None,
                "root",
                tx,
            );
        });
        settle_shell(&mut rt);
        assert!(!crate::files::has_preview(&rt.state));
        assert!(!rt.state.screen.is_launcher());
        assert_eq!(crate::workspace::active_session(&rt.state), Some("session"));
        assert!(rt.find("file-close").is_none());
        assert_eq!(
            rt.state.files.as_ref().unwrap().tree.directory(),
            "/private"
        );
    });
}
