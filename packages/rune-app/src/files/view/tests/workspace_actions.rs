use super::*;

fn git_file_rows(http: &http::Http, directory: &str, name: &str) -> Runtime<State> {
    let mut ui = http.ui(Store::default(), "linked-worktree");
    ui.browse(directory.into());
    ui.panel = true;
    ui.tree.activate(true);
    let read = ui.tree.take_refresh().pop().unwrap();
    let entries = [
        (name, EntryKind::File),
        (".gitignore", EntryKind::File),
        ("docs", EntryKind::Directory),
    ]
    .map(|(name, kind)| Entry {
        path: name.into(),
        name: name.into(),
        kind,
        absolute_path: None,
        directory_identity: None,
        size: None,
        modified_at: None,
    });
    assert!(ui.tree.complete(read, Ok(entries.to_vec()), Ok));
    shell_runtime(ui)
}

fn preview_enabled(rt: &Runtime<State>, name: &str) -> bool {
    let key = format!("workspace-actions:{name}:pinned:preview");
    rt.accessibility_tree()
        .nodes
        .into_iter()
        .any(|(_, node)| node.author_id() == Some(key.as_str()) && !node.is_disabled())
}

#[test]
fn only_a_file_of_another_computer_offers_a_copy_and_reads_it_when_chosen() {
    crate::platform::block_on(async {
        let http = http::Http::new().await;
        // No reader renders a binary file: the row is its way out.
        let mut rt = git_file_rows(&http, "/private", "data.bin");
        let copy = "workspace-actions:data.bin:inline:open-copy";
        let shown = |rt: &Runtime<State>, key: &str| {
            accessible(&rt.accessibility_json(), key).map(ToString::to_string)
        };
        let set = |rt: &mut Runtime<State>, local: bool, online: bool| {
            rt.update(|s, _| {
                let ui = s.files.as_mut().unwrap();
                ui.local = local;
                ui.online(online);
            });
            rt.frame(0.02);
        };

        // A loopback URL alone may be an SSH forward. The fixture has no local host.
        set(&mut rt, true, true);
        assert!(shown(&rt, copy).is_some(), "forwarded project");
        assert!(shown(&rt, "workspace-actions:data.bin:inline:open-default").is_none());
        set(&mut rt, false, false);
        assert!(shown(&rt, copy).is_none(), "offline");
        set(&mut rt, false, true);
        assert!(shown(&rt, "workspace-actions:docs:inline:copy-path").is_some());
        assert!(shown(&rt, "workspace-actions:docs:inline:open-copy").is_none());
        assert!(shown(&rt, copy).unwrap().contains("Open a copy"));
        http.quiet().await;

        let (x, y) = rt.find(copy).unwrap();
        rt.pointer_move(x, y);
        rt.frame(0.02);
        click(&mut rt, copy);
        let request = http.request("GET", "data.bin").await;
        assert!(request.header.contains("/files/media?"));
        // Leaving the checkout expires the action and its transfer.
        rt.state.files.as_mut().unwrap().browse("/elsewhere".into());
        request.disconnected().await;
    });
}

#[test]
fn linked_worktree_git_file_has_no_enabled_preview() {
    crate::platform::block_on(async {
        let http = http::Http::new().await;
        let rt = git_file_rows(&http, "/private", ".git");
        assert!(preview_enabled(&rt, ".gitignore"));
        assert!(!preview_enabled(&rt, ".git"));
    });
}

#[test]
fn app_review_git_file_preview_uses_server_directory_case() {
    crate::platform::block_on(async {
        let http = http::Http::new().await;
        for (directory, allowed) in [(r"D:\repo", false), ("/private", true)] {
            let mut rt = git_file_rows(&http, directory, ".GIT");
            assert!(preview_enabled(&rt, ".gitignore"), "{directory}");
            assert_eq!(preview_enabled(&rt, ".GIT"), allowed, "{directory}");
            let ui = rt.state.files.as_mut().unwrap();
            assert_eq!(ui.toggle_preview(directory, ".git"), None);
            let result = ui.toggle_preview(directory, ".GIT");
            assert_eq!(result, allowed.then_some(true));
            let opened = ui.reader.target().map(|target| target.path.as_str());
            assert_eq!(opened, allowed.then_some(".GIT"));
        }
    });
}

async fn attest_platform(http: &http::Http, platform: &str) {
    let backend = http.backend.clone();
    let attest = tokio::spawn(async move { backend.attest_server().await });
    let meta = http.accept().await;
    assert!(meta.header.starts_with("GET /api/meta "));
    meta.reply(
        200,
        serde_json::json!({
            "apiContract": 1,
            "serverId": "installation",
            "capabilities": ["workspace-files"],
            "system": {"platform": platform}
        }),
    )
    .await;
    assert_eq!(http::wait(attest).await.unwrap().unwrap(), "installation");
}

#[test]
fn app_delta_git_preview_distinguishes_attested_macos_and_linux() {
    crate::platform::block_on(async {
        for (platform, allowed) in [("linux", true), ("macos", false)] {
            let http = http::Http::new().await;
            attest_platform(&http, platform).await;
            let mut rt = git_file_rows(&http, "/private", ".GIT");
            assert!(preview_enabled(&rt, ".gitignore"), "{platform}");
            assert_eq!(preview_enabled(&rt, ".GIT"), allowed, "{platform}");
            let ui = rt.state.files.as_mut().unwrap();
            let opened = ui.toggle_preview("/private", ".GIT");
            assert_eq!(opened, allowed.then_some(true), "{platform}");
        }
    });
}

#[test]
fn app_delta_git_preview_rechecks_platform_on_the_existing_tree() {
    crate::platform::block_on(async {
        let http = http::Http::new().await;
        let mut ui = http.ui(Store::default(), "linked-worktree");
        attest_platform(&http, "macos").await;
        assert_eq!(ui.toggle_preview("/private", ".GIT"), None);
        attest_platform(&http, "linux").await;
        assert_eq!(ui.toggle_preview("/private", ".GIT"), Some(true));
        assert_eq!(ui.toggle_preview("/private", ".git"), None);
    });
}

#[test]
fn right_panel_exposes_only_the_actions_for_its_host_and_row_kind() {
    crate::platform::block_on(async {
        let http = http::Http::new().await;
        let mut state = crate::init();
        crate::gallery::shell::fixture(&mut state);
        let project = crate::catalog::Project {
            id: http.backend.workspace.clone(),
            path: "/private".into(),
            temporary: false,
        };
        let launcher = state.screen.launcher_mut().unwrap();
        launcher.set_fixture_host(crate::platform::LocalHost::fixture(|| {
            crate::platform::ManagedRenewal::Denied
        }));
        launcher.project = Some(project.clone());
        state.workspace = Some(crate::workspace::Ui::new());
        crate::workspace::opened(&mut state, &project);
        crate::files::bind(&mut state, &http.backend);
        state.git.owner = Some(crate::git::Ui::new(
            http.backend.clone(),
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
        let long_name = format!("{}.txt", "long-name-".repeat(12));
        let mut rows = vec![
            entry("docs", EntryKind::Directory),
            entry("manual.txt", EntryKind::File),
            entry("test.ps1", EntryKind::File),
            entry("unknown.fixture", EntryKind::File),
        ];
        rows.extend((0..32).map(|i| entry(&format!("before{i:02}.txt"), EntryKind::File)));
        rows.push(entry(&long_name, EntryKind::File));
        rows.extend((0..24).map(|i| entry(&format!("after{i:02}.txt"), EntryKind::File)));
        ui.tree.complete(read, Ok(rows), Ok);
        let mut rt = Runtime::new(state, english, (1400.0, 900.0), Env::new(false, 1.0));
        let clipboard = rune::clipboard::memory();
        rt.use_clipboard(&clipboard);
        let settle_shell = |rt: &mut Runtime<State>| {
            for _ in 0..20 {
                rt.update(|s, tx| {
                    crate::shell::sync(s);
                    crate::files::view::poll_actions(s, tx);
                });
                rt.frame(0.025);
            }
        };
        settle_shell(&mut rt);
        click(&mut rt, "right-panel-tab-files");
        settle_shell(&mut rt);
        assert!(
            rt.elements()
                .iter()
                .any(|node| node.key.as_deref() == Some("files-panel")
                    && node.path.contains("/right-panel/"))
        );
        assert!(rt.find("files-toggle").is_none());
        assert!(rt.find("file-new").is_none());
        let shown =
            |rt: &Runtime<State>, key: &str| accessible(&rt.accessibility_json(), key).is_some();
        let eye = "workspace-actions:test.ps1:pinned:preview";
        let disabled = |rt: &Runtime<State>| {
            rt.accessibility_tree()
                .nodes
                .into_iter()
                .find(|(_, node)| node.author_id() == Some(eye))
                .expect("preview eye")
                .1
                .is_disabled()
        };
        assert!(
            !disabled(&rt),
            "project-level preview eye is enabled without a session"
        );
        rt.update(|s, _| {
            crate::workspace::bound(s, &http.backend);
        });
        settle_shell(&mut rt);
        assert!(
            !disabled(&rt),
            "an active conversation keeps the eye enabled"
        );
        rt.update(|s, _| s.files.as_mut().unwrap().online(false));
        settle_shell(&mut rt);
        assert!(disabled(&rt), "offline files panel disables the eye");
        assert!(shown(&rt, "workspace-actions:docs:inline:copy-path"));
        assert!(!shown(&rt, "workspace-actions:docs:inline:open-folder"));
        assert!(!shown(
            &rt,
            "workspace-actions:test.ps1:inline:show-in-folder"
        ));
        let button = "workspace-actions:test.ps1:inline:copy-path";
        let (x, y) = rt.find(button).unwrap();
        rt.pointer_move(x, y);
        rt.frame(0.02);
        click(&mut rt, button);
        assert_eq!(
            clipboard.text().as_deref().map(String::as_str),
            Some("test.ps1")
        );
        http.quiet().await;
        let long = format!("workspace-actions:{long_name}");
        let long_row = format!("file-row-{long_name}");
        let scroll_y =
            |rt: &Runtime<State>| rt.state.files.as_ref().unwrap().tree_scroll.scroll_y();
        assert_eq!(scroll_y(&rt), 0.0);
        rt.update(|_, tx| tx.scroll_to_instant("workspace-tree-scroll", 0.0, 680.0));
        settle_shell(&mut rt);
        let scrolled = scroll_y(&rt);
        assert_eq!(scrolled, 680.0);
        let viewport = |rt: &Runtime<State>| {
            rt.elements()
                .into_iter()
                .find(|node| node.key.as_deref() == Some("workspace-tree-scroll"))
                .unwrap()
                .path
        };
        let viewport_path = viewport(&rt);
        assert!(shown(&rt, &format!("{long}:pinned:preview")));
        assert!(!shown(&rt, &format!("{long}:inline:copy-path")));
        let trigger = format!("{long}:trigger");
        rt.update(|_, tx| tx.focus(&long_row, true));
        settle_shell(&mut rt);
        rt.click(&trigger);
        settle_shell(&mut rt);
        assert_eq!(viewport(&rt), viewport_path);
        assert_eq!(scroll_y(&rt), scrolled);
        rt.click(&format!("{long}:item:copy-path"));
        settle_shell(&mut rt);
        assert_eq!(viewport(&rt), viewport_path);
        assert_eq!(scroll_y(&rt), scrolled);
        assert_eq!(
            clipboard.text().as_deref().map(String::as_str),
            Some(long_name.as_str())
        );
        click(&mut rt, "git-mode/git-mode-segment1");
        settle_shell(&mut rt);
        assert!(rt.find("workspace-tree-scroll").is_none());
        click(&mut rt, "git-mode/git-mode-segment0");
        settle_shell(&mut rt);
        assert_eq!(
            scroll_y(&rt),
            scrolled,
            "returning to Workspace restores the scroll bookmark"
        );
        clipboard.set_text("");
        rt.update(|_, tx| tx.focus(&long_row, true));
        settle_shell(&mut rt);
        rt.click(&trigger);
        settle_shell(&mut rt);
        rt.click(&format!("{long}:item:copy-path"));
        settle_shell(&mut rt);
        assert_eq!(
            clipboard.text().as_deref().map(String::as_str),
            Some(long_name.as_str())
        );
        if crate::platform::workspace_open::AVAILABLE {
            rt.update(|s, tx| {
                let ui = s.files.as_mut().unwrap();
                ui.local = true;
                ui.online(true);
                tx.scroll_to_instant("workspace-tree-scroll", 0.0, 0.0);
            });
            settle_shell(&mut rt);
            let native_actions = [
                "docs:inline:open-folder",
                "docs:inline:open-terminal",
                "manual.txt:inline:open-default",
                "test.ps1:inline:open-default",
                "unknown.fixture:inline:open-default",
                "test.ps1:inline:show-in-folder",
            ];
            assert!(!shown(&rt, "workspace-actions:manual.txt:inline:open-copy"));
            for key in native_actions {
                assert!(shown(&rt, &format!("workspace-actions:{key}")), "{key}");
            }
            let tree = rt.accessibility_json();
            for (name, label) in [
                ("manual.txt", "openDefault"),
                ("test.ps1", "editDefault"),
                ("unknown.fixture", "chooseApplication"),
            ] {
                let node = accessible(
                    &tree,
                    &format!("workspace-actions:{name}:inline:open-default"),
                )
                .unwrap();
                let label = if cfg!(windows) { label } else { "openDefault" };
                let label = crate::strings::with_locale("en", || {
                    crate::strings::t(&format!("instanceShell.filesShell.actions.{label}"))
                });
                assert!(node.to_string().contains(label), "{node}");
            }
            assert!(!shown(&rt, "workspace-actions:docs:inline:show-in-folder"));
            assert!(!shown(
                &rt,
                "workspace-actions:test.ps1:inline:open-terminal"
            ));
            for key in native_actions {
                let key = format!("workspace-actions:{key}");
                let (x, y) = rt.find(&key).unwrap();
                rt.pointer_move(x, y);
                rt.frame(0.02);
                click(&mut rt, &key);
                let request = http.accept().await;
                assert!(
                    request
                        .header
                        .starts_with("GET /api/workspaces/owned HTTP/1.1"),
                    "{}",
                    request.header
                );
                // No external application is launched when checkout authority is absent.
                request
                    .reply(
                        404,
                        serde_json::json!({"error":"Fixture checkout unavailable"}),
                    )
                    .await;
            }
        }
        http.quiet().await;
    });
}

#[test]
fn local_desktop_bind_enables_french_folder_and_file_actions_while_remote_hides_them() {
    let mut remote_state = crate::init();
    crate::gallery::shell::fixture(&mut remote_state);
    let remote_backend = crate::backend::Backend {
        base: "https://remote.example/".into(),
        workspace: "ws".into(),
        session: "ses".into(),
        client: codenomad_client::http::Http::new().unwrap(),
        client_id: "test".into(),
        session_directory: None,
        fresh_mode: false,
    };
    let remote_project = crate::catalog::Project {
        id: remote_backend.workspace.clone(),
        path: "/remote/repo".into(),
        temporary: false,
    };
    remote_state.screen.launcher_mut().unwrap().project = Some(remote_project);
    crate::files::bind(&mut remote_state, &remote_backend);
    assert!(
        !remote_state.files.as_ref().unwrap().local,
        "remote non-loopback backend must not enable local desktop actions"
    );

    #[cfg(not(any(target_arch = "wasm32", mobile, target_os = "ios")))]
    {
        let mut local_state = crate::init();
        crate::gallery::shell::fixture(&mut local_state);
        let local_backend = crate::backend::Backend {
            base: "http://127.0.0.1:9898/".into(),
            workspace: "ws".into(),
            session: "ses".into(),
            client: codenomad_client::http::Http::new().unwrap(),
            client_id: "test".into(),
            session_directory: None,
            fresh_mode: false,
        };
        let project = crate::catalog::Project {
            id: local_backend.workspace.clone(),
            path: "D:/CodeNomad".into(),
            temporary: false,
        };
        let launcher = local_state.screen.launcher_mut().unwrap();
        launcher.set_fixture_host(crate::platform::LocalHost::fixture(|| {
            crate::platform::ManagedRenewal::Denied
        }));
        launcher.project = Some(project.clone());
        local_state.workspace = Some(crate::workspace::Ui::new());
        crate::workspace::opened(&mut local_state, &project);
        crate::workspace::bound(&mut local_state, &local_backend);
        crate::files::bind(&mut local_state, &local_backend);
        assert!(
            local_state.files.as_ref().unwrap().local,
            "the managed desktop backend must enable local desktop actions"
        );
        local_state.git.owner = Some(crate::git::Ui::new(
            local_backend,
            Some(project.path),
            local_state.reads.clone(),
            local_state.wake.clone(),
        ));
        let ui = local_state.files.as_mut().unwrap();
        ui.online(true);
        ui.tree.activate(true);
        let read = ui.tree.take_refresh().pop().unwrap();
        let entry = |name: &str, kind| Entry {
            path: name.into(),
            name: name.into(),
            kind,
            absolute_path: None,
            directory_identity: None,
            size: None,
            modified_at: None,
        };
        ui.tree.complete(
            read,
            Ok(vec![
                entry(".codenomad", EntryKind::Directory),
                entry(".git", EntryKind::Directory),
                entry(".github", EntryKind::Directory),
                entry("README.md", EntryKind::File),
            ]),
            Ok,
        );

        fn french(s: &State, cx: &mut rune::Cx<State>) -> El {
            crate::strings::with_locale("fr", || {
                crate::settings::render(s, cx, |cx| crate::shell::view(s, cx, |_, _| rune::el()))
            })
        }

        let mut rt = Runtime::new(local_state, french, (1400.0, 900.0), Env::new(true, 1.0));
        for _ in 0..10 {
            rt.update(|s, tx| {
                crate::shell::sync(s);
                crate::files::view::poll_actions(s, tx);
            });
            rt.frame(0.025);
        }
        click(&mut rt, "right-panel-tab-files");
        for _ in 0..10 {
            rt.update(|s, tx| {
                crate::shell::sync(s);
                crate::files::view::poll_actions(s, tx);
            });
            rt.frame(0.025);
        }

        // FG13: root `.git` mounts a collapsed folder chevron like `.github`, while
        // clicking or pressing Enter/ArrowRight selects it without dispatching `list(".git")`.
        let elements = rt.elements();
        assert!(
            elements.iter().any(|el| {
                el.key.as_deref() == Some("chevron") && el.path.contains("/file-row-.git/")
            }),
            "missing .git chevron"
        );
        assert!(
            elements.iter().any(|el| {
                el.key.as_deref() == Some("chevron") && el.path.contains("/file-row-.github/")
            }),
            "missing .github chevron"
        );
        let git_expanded = rt
            .accessibility_tree()
            .nodes
            .into_iter()
            .find(|(_, node)| node.author_id() == Some("file-row-.git"))
            .expect("missing file-row-.git")
            .1
            .is_expanded();
        assert_eq!(
            git_expanded,
            Some(false),
            "FG13: .git folder row must expose collapsed aria-expanded=false like Solid"
        );

        click(&mut rt, "file-row-.git");
        rt.update(|s, tx| {
            let ui = s.files.as_mut().unwrap();
            assert_eq!(ui.tree.selected(), Some(".git"));
            assert!(!ui.tree.expanded(".git"));
            assert!(!ui.tree.busy(".git"));
            assert!(ui.tree.errors().is_empty());
            ui.navigate_event(
                ".git",
                &rune::KeyEvent {
                    key: rune::Key::Enter,
                    mods: rune::Mods::default(),
                },
                false,
                tx,
            );
            ui.navigate_event(
                ".git",
                &rune::KeyEvent {
                    key: rune::Key::Right,
                    mods: rune::Mods::default(),
                },
                false,
                tx,
            );
            assert!(!ui.tree.expanded(".git"));
            assert!(!ui.tree.busy(".git"));
            assert!(ui.tree.errors().is_empty());
        });

        let tree = rt.accessibility_json();
        assert!(
            accessible(&tree, "workspace-actions:.git:pinned:preview").is_none(),
            "root .git directory must never expose file preview action"
        );
        #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
        for (key, expected_fr) in [
            (
                "workspace-actions:.git:inline:open-folder",
                "Ouvrir dans le gestionnaire de fichiers",
            ),
            (
                "workspace-actions:.git:inline:open-terminal",
                "Ouvrir un terminal ici",
            ),
            (
                "workspace-actions:.git:inline:copy-path",
                "Copier le chemin",
            ),
            (
                "workspace-actions:README.md:pinned:preview",
                "Aperçu du fichier",
            ),
            (
                "workspace-actions:README.md:inline:open-default",
                "Ouvrir avec l'application par défaut",
            ),
            (
                "workspace-actions:README.md:inline:show-in-folder",
                "Afficher dans le dossier",
            ),
            (
                "workspace-actions:README.md:inline:copy-path",
                "Copier le chemin",
            ),
        ] {
            let node = accessible(&tree, key).unwrap_or_else(|| panic!("missing {key}"));
            assert!(
                node.to_string().contains(expected_fr),
                "{key} expected '{expected_fr}' in {node}"
            );
        }
    }
}
