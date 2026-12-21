use super::*;
use crate::files::{document::editor::Decision, test_http as http};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use codenomad_client::{
    files::EntryKind,
    git::{Repository, Worktree, Worktrees},
    prompt_catalogue::ProjectMatch,
};
use rune::{Env, Runtime};
use serde_json::json;
use std::time::{Duration, Instant};

fn english(s: &State, cx: &mut rune::Cx<State>) -> rune::El {
    crate::strings::with_locale("en", || crate::view(s, cx))
}

fn worktree(slug: &str, directory: &str, missing: bool) -> Worktree {
    Worktree {
        slug: slug.into(),
        label: None,
        directory: directory.into(),
        service_directory: None,
        branch: Some(if slug == "root" { "main" } else { slug }.into()),
        head: None,
        missing,
    }
}

fn inventory(trees: Vec<Worktree>) -> Worktrees {
    Worktrees {
        repository: Repository::Git,
        default_directory: None,
        non_removable: Default::default(),
        trees,
    }
}

fn no_session_state(http: &http::Http, root: &str) -> State {
    let mut state = crate::init();
    let mut project_backend = http.backend.clone();
    project_backend.session.clear();
    project_backend.session_directory = None;
    let project = crate::catalog::Project {
        id: project_backend.workspace.clone(),
        path: root.into(),
        temporary: false,
    };
    let mut launcher = crate::launcher::Launcher::fixture();
    launcher.project = Some(project.clone());
    launcher.connection = Some(project_backend.clone());
    launcher.server_id = Some(
        project_backend
            .client
            .server_identity()
            .unwrap_or("srv-local")
            .to_owned(),
    );
    state.screen = crate::Screen::Launcher(Box::new(launcher));
    let mut workspace = crate::workspace::Ui::new();
    workspace.fixture_ready();
    state.workspace = Some(workspace);
    crate::workspace::opened(&mut state, &project);
    crate::files::bind(&mut state, &project_backend);
    crate::git::connected(&mut state, &project_backend);
    state.files.as_mut().unwrap().online(true);
    crate::git::show(&mut state, false);
    state
}

fn runtime(state: State) -> Runtime<State> {
    let mut rt = Runtime::new(state, english, (1200.0, 800.0), Env::new(false, 1.0));
    rt.frame(0.02);
    rt
}

async fn accept(http: &http::Http) -> http::Request {
    http::wait(http.accept()).await
}

async fn attest_platform(http: &http::Http, platform: &str) {
    let backend = http.backend.clone();
    let attest = tokio::spawn(async move { backend.attest_server().await });
    let meta = accept(http).await;
    assert!(meta.header.starts_with("GET /api/meta "), "{}", meta.header);
    meta.reply(
        200,
        json!({
            "apiContract": 1,
            "serverId": "installation",
            "capabilities": ["workspace-files"],
            "system": {"platform": platform}
        }),
    )
    .await;
    assert_eq!(http::wait(attest).await.unwrap().unwrap(), "installation");
}

async fn open_and_settle_preview(
    rt: &mut Runtime<State>,
    http: &http::Http,
    target: &WorkspacePathTarget,
    expected_dir_query: &str,
    path: &str,
    text: &str,
) {
    let mut opened = false;
    rt.update(|s, tx| {
        opened = open_workspace_path(s, target, path, tx);
    });
    assert!(opened, "expected {path} to open");
    rt.state.files.as_mut().unwrap().poll(20.0);
    let mut saw_preview = false;
    let mut saw_location = false;
    for _ in 0..2 {
        let request = accept(http).await;
        if request.header.contains("/instance/api/location") {
            assert!(!saw_location, "duplicate location read: {}", request.header);
            saw_location = true;
            request
                .reply(
                    200,
                    json!({
                        "data": {
                            "directory": target.directory,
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
                    && request.header.contains(expected_dir_query),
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
        rt.update_if(|s, _| s.files.as_mut().unwrap().poll(20.0));
        let ui = rt.state.files.as_ref().unwrap();
        if !ui.reader.busy() && ui.document.editable() {
            break;
        }
        assert!(Instant::now() < deadline, "preview settle deadline");
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    rt.frame(0.02);
}

#[test]
fn path_search_query_blocks_listing_fallback_and_dot_forms() {
    for rejected in [
        "",
        "   ",
        "\t\u{FEFF}",
        ".",
        " . ",
        "./",
        "./ ",
        "./.",
        "././",
        "/",
        "src/",
        "./src/",
        "src/ ",
        "a\nb",
        "a\0b",
    ] {
        assert_eq!(path_search_query(rejected), None, "{rejected:?}");
    }
    let oversized = "a".repeat(MAX_PATH_SEARCH_QUERY_BYTES + 1);
    assert_eq!(path_search_query(&oversized), None);
    assert_eq!(path_search_query("  sstrf  "), Some("sstrf"));
    assert_eq!(path_search_query("./src/ui.rs"), Some("src/ui.rs"));
    assert_eq!(path_search_query(".gitignore"), Some(".gitignore"));
}

#[test]
fn prompt_files_filters_directories_git_paths_and_posix_backslashes() {
    crate::platform::block_on(async {
        let http = http::Http::new().await;
        attest_platform(&http, "linux").await;
        let state = no_session_state(&http, "/private");
        let target = workspace_path_target(&state).expect("root target with hidden panel");
        let query = path_search_query("  sstrf  ").expect("valid query");

        let backend = target.backend.clone();
        let directory = target.directory.clone();
        let query_owned = query.to_owned();
        let search =
            tokio::spawn(async move { backend.prompt_files(&directory, &query_owned).await });

        let req = accept(&http).await;
        assert!(
            req.header
                .starts_with("GET /api/workspaces/owned/files/search?")
                && req.header.contains("directory=%2Fprivate")
                && req.header.contains("q=sstrf")
                && req.header.contains("limit=100"),
            "expected files/search, got: {}",
            req.header
        );
        req.reply(
            200,
            json!([
                {"path": "crates/codenomad-client/src/session_transfer.rs", "type": "file"},
                {"path": "crates/codenomad-client/src", "type": "directory"},
                {"path": ".git", "type": "file"},
                {"path": ".git/config", "type": "file"},
                {"path": "nested/.git/HEAD", "type": "file"},
                {"path": "pkg\\literal.rs", "type": "file"},
                {"path": ".GIT", "type": "file"},
                {"path": ".gitignore", "type": "file"}
            ]),
        )
        .await;

        let raw_matches = http::wait(search).await.unwrap().unwrap();
        assert_eq!(
            target.filter_matches(raw_matches),
            vec![
                "crates/codenomad-client/src/session_transfer.rs",
                ".GIT",
                ".gitignore",
            ]
        );
        assert!(!target.is_admissible_path("pkg\\literal.rs"));

        let mac_http = http::Http::new().await;
        attest_platform(&mac_http, "macos").await;
        let mac_state = no_session_state(&mac_http, "/private");
        let mac_target = workspace_path_target(&mac_state).expect("macos target");
        assert!(!mac_target.is_admissible_path(".GIT"));
        assert!(!mac_target.is_admissible_path("sub/.Git/HEAD"));
        assert!(mac_target.is_admissible_path(".gitignore"));
        assert_eq!(
            mac_target.filter_matches(vec![
                ProjectMatch {
                    path: "../escape.rs".into(),
                    kind: EntryKind::File,
                },
                ProjectMatch {
                    path: "src/ok.rs".into(),
                    kind: EntryKind::File,
                },
            ]),
            vec!["src/ok.rs"]
        );
        http.quiet().await;
    });
}

#[test]
fn target_tracks_selected_worktree_without_root_fallback_and_enforces_auth() {
    crate::platform::block_on(async {
        let http = http::Http::new().await;
        let mut state = no_session_state(&http, "/repo");
        assert!(!state.files.as_ref().unwrap().panel);
        assert_eq!(crate::workspace::active_session(&state), None);

        // Pending non-root checkout before inventory arrives must not fall back to root.
        let mut backend = http.backend.clone();
        backend.session.clear();
        backend.session_directory = None;
        state.git.owner = None;
        crate::git::connected_placed(&mut state, &backend, "wt-a");
        assert!(workspace_path_target(&state).is_none());

        // Stale files.tree before sync_files aligns it with owner.tree() stays None.
        crate::git::fixture_inventory(
            &mut state,
            inventory(vec![
                worktree("root", "/repo", false),
                worktree("wt-a", "/repo/.codenomad/worktrees/wt-a", false),
            ]),
        );
        assert!(workspace_path_target(&state).is_none());

        crate::git::show(&mut state, false);
        let wt_target = workspace_path_target(&state).expect("selected linked worktree target");
        assert_eq!(wt_target.directory, "/repo/.codenomad/worktrees/wt-a");

        // Detaching a session bound on a worktree clears backend.session_directory so
        // session_checkout does not stay Pending and block no-session file search.
        let mut wt_session = backend.clone();
        wt_session.session = "ses_wt".into();
        wt_session.session_directory = Some("/repo/.codenomad/worktrees/wt-a".into());
        state.files.as_mut().unwrap().switch_session(&wt_session);
        state.git.owner = None;
        crate::git::connected_placed(&mut state, &wt_session, "wt-a");
        crate::git::fixture_inventory(
            &mut state,
            inventory(vec![
                worktree("root", "/repo", false),
                worktree("wt-a", "/repo/.codenomad/worktrees/wt-a", false),
            ]),
        );
        crate::git::show(&mut state, false);
        crate::files::detach_session(&mut state);
        state.files.as_mut().unwrap().online(true);
        assert_eq!(
            state
                .files
                .as_ref()
                .unwrap()
                .fixture_backend()
                .session_directory,
            None
        );
        let detached_target =
            workspace_path_target(&state).expect("worktree target after session detach");
        assert_eq!(detached_target.directory, "/repo/.codenomad/worktrees/wt-a");

        // Missing worktree (nestedFolderMissing), auth loss, offline/inactive/stopped, and pending placement return None.
        crate::git::fixture_inventory(
            &mut state,
            inventory(vec![
                worktree("root", "/repo", false),
                worktree("wt-a", "/repo/.codenomad/worktrees/wt-a", true),
            ]),
        );
        assert!(workspace_path_target(&state).is_none());

        crate::git::fixture_inventory(
            &mut state,
            inventory(vec![
                worktree("root", "/repo", false),
                worktree("wt-a", "/repo/.codenomad/worktrees/wt-a", false),
            ]),
        );
        assert!(workspace_path_target(&state).is_some());

        state.screen.launcher_mut().unwrap().password_required = true;
        assert!(workspace_path_target(&state).is_none());
        state.screen.launcher_mut().unwrap().password_required = false;

        state.files.as_mut().unwrap().online(false);
        assert!(workspace_path_target(&state).is_none());
        state.files.as_mut().unwrap().online(true);

        state.files.as_mut().unwrap().stopped = true;
        assert!(workspace_path_target(&state).is_none());
        state.files.as_mut().unwrap().stopped = false;

        crate::launcher::fixture_pending_selection(&mut state, "ses_next", "Next");
        assert!(workspace_path_target(&state).is_none());
        state.notifications.supersede_navigation();

        crate::git::hold_placement(
            &mut state,
            crate::git::PlacementHold {
                members: std::collections::HashSet::from([String::new()]),
                answered: false,
            },
        );
        assert!(workspace_path_target(&state).is_none());

        // Remote saved-server tab works when authorized and stops when multi_backend is disabled.
        let remote_http = http::Http::new().await;
        let authority = "c".repeat(43);
        let home = remote_http.backend.clone();
        let profile = codenomad_client::settings::servers::RemoteServerProfile {
            id: "srv-remote".into(),
            name: "Remote Box".into(),
            base_url: home.base.clone(),
            skip_tls_verify: false,
            tls_pin: None,
            ssh: None,
            extra: Default::default(),
        };
        let home_clone = home.clone();
        let profile_clone = profile.clone();
        let admit = tokio::spawn(async move {
            home_clone.attest_server().await.unwrap();
            codenomad_client::settings::servers::admit_profile(&home_clone, &profile_clone)
                .await
                .unwrap()
        });
        let home_meta = accept(&remote_http).await;
        assert!(home_meta.header.starts_with("GET /api/meta "));
        home_meta
            .reply(
                200,
                json!({
                    "serverId": "srv-home",
                    "apiContract": 1,
                    "serverVersion": "2.0.0-dev",
                    "localRequest": true,
                    "serversUsable": true,
                    "serversManageable": true,
                    "capabilities": []
                }),
            )
            .await;
        let remote_meta = accept(&remote_http).await;
        assert!(
            remote_meta
                .header
                .starts_with("GET /api/backends/srv-remote/api/meta")
        );
        let remote_body = r#"{"serverId":"installation","apiContract":1,"serverVersion":"2.0.0-dev","capabilities":[]}"#;
        remote_meta
            .send(
                &format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nX-CodeNomad-Backend-Authority: {authority}\r\nConnection: close\r\n\r\n",
                    remote_body.len()
                ),
                remote_body.as_bytes(),
            )
            .await;
        let mut remote_backend = http::wait(admit).await.unwrap();
        remote_backend.workspace = "owned".into();
        remote_backend.session.clear();
        remote_backend.session_directory = None;

        let mut remote_state = crate::init();
        let remote_project = crate::catalog::Project {
            id: remote_backend.workspace.clone(),
            path: "/srv/repo".into(),
            temporary: false,
        };
        let mut remote_launcher = crate::launcher::Launcher::fixture();
        remote_launcher.connection = Some(home.clone());
        remote_launcher.server_id = Some("srv-home".into());
        remote_launcher.version_meta = Some(crate::launcher::VersionMeta::fixture_local_servers());
        crate::launcher::saved_server::activate(
            &mut remote_launcher,
            Some(crate::launcher::saved_server::Selection::fixture_connected(
                profile.clone(),
                remote_backend.clone(),
                "installation".into(),
            )),
        );
        remote_launcher.project = Some(remote_project.clone());
        remote_state.screen = crate::Screen::Launcher(Box::new(remote_launcher));
        let mut ws = crate::workspace::Ui::new();
        ws.fixture_ready();
        remote_state.workspace = Some(ws);
        crate::settings::fixture_state(&mut remote_state, json!({ "remoteServers": [profile] }));
        crate::workspace::opened(&mut remote_state, &remote_project);
        crate::files::bind(&mut remote_state, &remote_backend);
        crate::git::connected(&mut remote_state, &remote_backend);
        remote_state.files.as_mut().unwrap().online(true);
        crate::git::show(&mut remote_state, false);
        assert!(workspace_path_target(&remote_state).is_some());
        crate::settings::fixture_config_doc(
            &mut remote_state,
            json!({ "settings": { "multiBackend": false } }),
        );
        assert!(workspace_path_target(&remote_state).is_none());
    });
}

#[test]
fn activation_revalidates_identity_preserves_edits_confirmations_and_detached_reader() {
    crate::platform::block_on(async {
        let http = http::Http::new().await;
        let mut state = no_session_state(&http, "/repo");
        let mut backend = http.backend.clone();
        backend.session.clear();
        backend.session_directory = None;
        state.git.owner = None;
        crate::git::connected_placed(&mut state, &backend, "wt-a");
        crate::git::fixture_inventory(
            &mut state,
            inventory(vec![
                worktree("root", "/repo", false),
                worktree("wt-a", "/repo/.codenomad/worktrees/wt-a", false),
            ]),
        );
        crate::git::show(&mut state, false);

        let mut rt = runtime(state);
        let captured = workspace_path_target(&rt.state).expect("wt-a target");

        open_and_settle_preview(
            &mut rt,
            &http,
            &captured,
            "directory=%2Frepo%2F.codenomad%2Fworktrees%2Fwt-a",
            "first.rs",
            "original",
        )
        .await;
        assert!(crate::files::has_preview(&rt.state));
        assert!(rt.state.screen.is_launcher());
        assert_eq!(crate::workspace::active_session(&rt.state), None);

        // Dirty edit + re-activating already-open target neither closes nor reloads.
        let scope_before = rt.state.files.as_ref().unwrap().document.scope();
        rt.update(|s, _| {
            let ui = s.files.as_mut().unwrap();
            let scope = ui.document.scope();
            ui.document.input(scope).set_selection(0, 8);
            ui.document.input(scope).insert("unsaved edit");
            ui.document.changed(scope);
        });
        rt.update(|s, tx| assert!(open_workspace_path(s, &captured, "first.rs", tx)));
        assert_eq!(
            rt.state.files.as_ref().unwrap().document.scope(),
            scope_before
        );
        assert_eq!(
            rt.state.files.as_ref().unwrap().document.edit().text,
            "unsaved edit"
        );
        http.quiet().await;

        // Reader IME composition, in-flight detach, and Editor::pending() (Intent::Checking)
        // all block replacing the active reader.
        rt.update(|s, tx| {
            let ui = s.files.as_mut().unwrap();
            let scope = ui.document.scope();
            ui.document.input(scope).ime(&rune::edit::Ime::Preedit(
                "かな".into(),
                None,
                Vec::new(),
            ));
            assert!(!open_workspace_path(s, &captured, "second.rs", tx));
            let ui = s.files.as_mut().unwrap();
            assert!(ui.document.edit().is_composing());
            ui.document.input(scope).ime(&rune::edit::Ime::Preedit(
                String::new(),
                None,
                Vec::new(),
            ));
        });
        #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
        rt.update(|s, tx| {
            s.document_window.pending = Some((std::rc::Rc::new(()), 1));
            assert!(!open_workspace_path(s, &captured, "first.rs", tx));
            assert!(!open_workspace_path(s, &captured, "second.rs", tx));
            s.document_window.pending = None;
        });
        rt.update(|s, tx| {
            let ui = s.files.as_mut().unwrap();
            let scope = ui.document.scope();
            ui.document.save(scope, &mut ui.reader);
            assert!(ui.document.pending());
            assert!(!open_workspace_path(s, &captured, "second.rs", tx));
            assert!(s.files.as_ref().unwrap().document.pending());
        });
        rt.state.files.as_mut().unwrap().poll(20.0);
        let check_req = accept(&http).await;
        check_req.reply(500, json!({"error": "check failed"})).await;
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            rt.update_if(|s, _| s.files.as_mut().unwrap().poll(20.0));
            if !rt.state.files.as_ref().unwrap().document.pending() {
                break;
            }
            assert!(Instant::now() < deadline, "check settle deadline");
            tokio::time::sleep(Duration::from_millis(2)).await;
        }

        // Open Discard confirmation blocks switching to another file (docked and detached).
        rt.update(|s, _| {
            let ui = s.files.as_mut().unwrap();
            ui.refresh_document(ui.document.scope());
        });
        let confirmation = rt
            .state
            .files
            .as_ref()
            .unwrap()
            .document
            .confirmation()
            .expect("discard confirmation");
        assert_eq!(confirmation.decision, Decision::Discard);
        rt.update(|s, tx| assert!(!open_workspace_path(s, &captured, "second.rs", tx)));
        assert_eq!(
            rt.state.files.as_ref().unwrap().document.confirmation(),
            Some(confirmation)
        );

        #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
        {
            let handle = rune::WindowHandle::new("document-reader");
            handle.bind_callback(Arc::new(|_| {}), 0);
            handle.set_ready(true);
            rt.update(|s, _| {
                s.preview.window = Some(handle.clone());
                s.document_window.handle = Some(handle);
                s.files.as_mut().unwrap().detached = true;
            });
            rt.update(|s, tx| assert!(!open_workspace_path(s, &captured, "second.rs", tx)));
            assert!(rt.state.files.as_ref().unwrap().detached);
            assert_eq!(
                rt.state.files.as_ref().unwrap().document.confirmation(),
                Some(confirmation)
            );
        }

        // Cancel confirmation, open second.rs: detached stays detached and first.rs draft survives in Store.
        rt.update(|s, _| {
            s.files
                .as_mut()
                .unwrap()
                .confirm_document(confirmation.id, false);
        });
        open_and_settle_preview(
            &mut rt,
            &http,
            &captured,
            "directory=%2Frepo%2F.codenomad%2Fworktrees%2Fwt-a",
            "second.rs",
            "second body",
        )
        .await;
        #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
        assert!(rt.state.files.as_ref().unwrap().detached);
        assert!(
            rt.state
                .documents
                .has_tab_edits(rt.state.workspace.as_ref().unwrap().active_key())
        );

        // Stale checkout slug, fresh occurrence, or different HTTP connection all reject captured target.
        rt.update(|s, tx| {
            let mut b = http.backend.clone();
            b.session.clear();
            b.session_directory = None;
            s.git.owner = None;
            crate::git::connected_placed(s, &b, "wt-a-replaced");
            crate::git::fixture_inventory(
                s,
                inventory(vec![
                    worktree("root", "/repo", false),
                    worktree("wt-a-replaced", "/repo/.codenomad/worktrees/wt-a", false),
                ]),
            );
            crate::git::show(s, false);
            assert!(!open_workspace_path(s, &captured, "other.rs", tx));
        });
        let slug_target = workspace_path_target(&rt.state).expect("replaced slug target");
        let mut different_conn = Backend::connect(&http.backend.base, "").await.unwrap();
        different_conn.workspace = http.backend.workspace.clone();
        different_conn.session.clear();
        different_conn.session_directory = None;
        rt.update(|s, tx| {
            s.screen.launcher_mut().unwrap().connection = Some(different_conn.clone());
            s.files.as_mut().unwrap().switch_session(&different_conn);
            s.git.owner = None;
            crate::git::connected_placed(s, &different_conn, "wt-a-replaced");
            crate::git::fixture_inventory(
                s,
                inventory(vec![
                    worktree("root", "/repo", false),
                    worktree("wt-a-replaced", "/repo/.codenomad/worktrees/wt-a", false),
                ]),
            );
            crate::git::show(s, false);
            assert!(!open_workspace_path(s, &slug_target, "other.rs", tx));
        });
        http.quiet().await;
    });
}
