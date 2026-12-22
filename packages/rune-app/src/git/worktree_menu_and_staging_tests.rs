//! Behavioral tests for Git worktree menu and Changes staging.
use super::{Lane, Mode, Ui, Value};
use crate::{State, backend::Backend, platform::reads::Reads, test_ui::find_node};
use codenomad_client::{
    git::{Change, Repository, Status, Worktree, Worktrees},
    http::Http,
};
use rune::rune_json::Value as Json;
use rune::{Cx, El, Env, Runtime};
use std::sync::Arc;

fn has_state(node: &Json, state: &str) -> bool {
    node["states"]
        .as_array()
        .is_some_and(|states| states.iter().any(|item| item == state))
}

fn count_nodes(node: &Json, key: &str) -> usize {
    let own = usize::from(node.get("key").and_then(Json::as_str) == Some(key));
    let children: usize = node
        .get("children")
        .and_then(Json::as_array)
        .into_iter()
        .flatten()
        .map(|child| count_nodes(child, key))
        .sum();
    own + children
}

fn settle(rt: &mut Runtime<State>) {
    for _ in 0..8 {
        rt.frame(0.02);
    }
}

fn click(rt: &mut Runtime<State>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(rt);
}

fn sample_owner(trees: Vec<Worktree>, rows: Vec<Status>) -> Ui {
    let backend = Backend {
        base: "http://127.0.0.1:9/".into(),
        workspace: "ws_1".into(),
        session: "ses_1".into(),
        client: Http::new().unwrap(),
        client_id: "test".into(),
        session_directory: None,
        fresh_mode: false,
    };
    let mut ui = Ui::new(
        backend,
        Some("D:/CodeNomad".into()),
        Reads::default(),
        Arc::new(|| {}),
    );
    ui.active = true;
    ui.online = true;
    ui.shown = true;
    ui.mode = Mode::Changes;
    ui.accept(Lane::Preferences, Value::Preferences(true));
    ui.accept(
        Lane::Worktrees,
        Value::Worktrees(Worktrees {
            repository: Repository::Git,
            default_directory: None,
            non_removable: Default::default(),
            trees,
        }),
    );
    for lane in [Lane::Worktrees, Lane::Preferences, Lane::Changes] {
        ui.requests.slot_mut(lane).dirty = false;
    }
    ui.accept(Lane::Changes, Value::Changes(rows, None, ui.index_revision));
    ui
}

fn unstaged(path: &str) -> Status {
    Status {
        path: path.into(),
        original_path: None,
        staged: None,
        unstaged: Some(Change {
            kind: "modified".into(),
            additions: 3,
            deletions: 1,
        }),
        whitespace_only: false,
    }
}

#[test]
fn worktree_menu_sorts_root_first_formats_relative_paths_and_exposes_actions() {
    assert_eq!(
        super::view::relative_worktree_path("D:\\CodeNomad", "D:\\CodeNomad"),
        "."
    );
    assert_eq!(
        super::view::relative_worktree_path(
            "D:\\CodeNomad",
            "D:\\CodeNomad\\.codenomad\\worktrees\\feat-alpha"
        ),
        ".codenomad/worktrees/feat-alpha"
    );
    assert_eq!(
        super::view::relative_worktree_path("D:\\CodeNomad", "D:\\CodeNomad-worktrees\\feat-beta"),
        "../CodeNomad-worktrees/feat-beta"
    );

    let mut s = crate::init();
    let trees = vec![
        Worktree {
            slug: "wt-z".into(),
            label: Some("zeta".into()),
            directory: "D:\\CodeNomad\\.codenomad\\worktrees\\zeta".into(),
            service_directory: None,
            branch: Some("zeta".into()),
            head: Some("1111111".into()),
            missing: false,
        },
        Worktree {
            slug: "root".into(),
            label: None,
            directory: "D:\\CodeNomad".into(),
            service_directory: None,
            branch: Some("rust".into()),
            head: Some("0000000".into()),
            missing: false,
        },
        Worktree {
            slug: "wt-a".into(),
            label: Some("alpha".into()),
            directory: "D:\\CodeNomad-worktrees\\alpha".into(),
            service_directory: None,
            branch: Some("alpha".into()),
            head: Some("2222222".into()),
            missing: false,
        },
    ];
    let mut owner = sample_owner(trees, vec![]);
    let backend = owner.backend.clone();
    owner.placement_picker = Some(vec![]);
    s.git.owner = Some(owner);
    let project = crate::catalog::Project {
        id: "ws_1".into(),
        path: "D:/CodeNomad".into(),
        temporary: false,
    };
    let mut ws = crate::workspace::Ui::new();
    ws.mark_ready();
    s.workspace = Some(ws);
    let mut launcher = crate::launcher::Launcher::fixture();
    launcher.pending = false;
    launcher.authentication_required = false;
    launcher.project = Some(project.clone());
    launcher.connection = Some(backend.clone());
    s.screen = crate::Screen::Chat {
        launcher: Some(Box::new(launcher)),
    };
    s.phase = crate::Phase::Ready;
    crate::workspace::opened(&mut s, &project);
    let _ = crate::workspace::bound(&mut s, &backend);

    let mut rt = Runtime::new(s, render_worktree_menu, (960.0, 640.0), Env::new(true, 1.0));
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    settle(&mut rt);
    assert!(
        rt.portal_warnings().is_empty(),
        "worktree menu portal must resolve without warnings: {:?}",
        rt.portal_warnings()
    );
    assert_eq!(
        count_nodes(
            &rt.accessibility_json(),
            rune_theme_codenomad::composer::WORKTREE_MENU,
        ),
        1,
        "worktree menu must expose exactly one accessible listbox"
    );

    let elements = rt.elements();
    let row_order: Vec<&str> = elements
        .iter()
        .filter_map(|el| el.key.as_deref())
        .filter(|key| key.starts_with("session-worktree-row-"))
        .collect();

    // Order: root -> alpha -> zeta.
    assert_eq!(
        row_order,
        vec![
            "session-worktree-row-root",
            "session-worktree-row-wt-a",
            "session-worktree-row-wt-z",
        ],
        "worktrees must sort root first then alphabetical by label"
    );

    // Relative paths displayed.
    assert!(elements.iter().any(|el| el.text.as_deref() == Some(".")));
    assert!(
        elements
            .iter()
            .any(|el| el.text.as_deref() == Some("../CodeNomad-worktrees/alpha"))
    );
    assert!(
        elements
            .iter()
            .any(|el| el.text.as_deref() == Some(".codenomad/worktrees/zeta"))
    );

    // Delete and Copy actions are exposed, and Copy copies the full directory path.
    assert!(
        elements
            .iter()
            .any(|el| el.key.as_deref() == Some("session-worktree-delete-wt-a")),
        "delete button for alpha"
    );
    assert!(
        elements
            .iter()
            .any(|el| el.key.as_deref() == Some("session-worktree-copy-wt-a")),
        "copy button for alpha"
    );
    click(&mut rt, "session-worktree-copy-wt-a");
    assert_eq!(
        clipboard.text().as_deref().map(String::as_str),
        Some("D:\\CodeNomad-worktrees\\alpha"),
        "copy action must copy the full absolute path"
    );
}

#[test]
fn opening_files_worktree_picker_revalidates_its_inventory() {
    crate::platform::block_on(async {
        let http = crate::files::test_http::Http::new().await;
        let mut owner = sample_owner(
            vec![Worktree {
                slug: "root".into(),
                label: None,
                directory: "D:/CodeNomad".into(),
                service_directory: None,
                branch: Some("before".into()),
                head: None,
                missing: false,
            }],
            vec![],
        );
        owner.mode = Mode::Workspace;
        owner.backend = http.backend.clone();
        let (wake, ready) = codenomad_client::bounded(1);
        owner.requests = super::Requests::new(
            http.backend.clone(),
            Reads::default(),
            Arc::new(move || {
                let _ = wake.try_send(());
            }),
        );
        owner.requests.slot_mut(Lane::Worktrees).dirty = false;
        let mut state = crate::init();
        state.git.owner = Some(owner);
        let mut rt = Runtime::new(
            state,
            super::discard_amend_tests::render_panel,
            (420.0, 640.0),
            Env::new(true, 1.0),
        );
        settle(&mut rt);
        click(&mut rt, "git-worktree-trigger");
        let req = http.accept().await;
        assert!(
            req.header.contains("/worktrees?fresh=true "),
            "{}",
            req.header
        );
        assert!(rt.state.git.owner.as_ref().unwrap().picker);
        req.reply(
            200,
            serde_json::json!({
                "isGitRepo": true,
                "worktrees": [{"slug":"root","directory":"D:/CodeNomad","branch":"renamed"}]
            }),
        )
        .await;
        crate::files::test_http::wait(ready.recv()).await.unwrap();
        rt.update(|s, _| {
            assert!(s.git.owner.as_mut().unwrap().poll_results());
        });
        settle(&mut rt);
        let tree = rt.accessibility_json().to_string();
        assert!(tree.contains("CodeNomad · renamed"));
        assert!(!tree.contains("CodeNomad · before"));
    });
}

#[test]
fn worktrees_changed_uses_cached_inventory_while_explicit_refresh_stays_fresh() {
    crate::platform::block_on(async {
        let http = crate::files::test_http::Http::new().await;
        let mut owner = sample_owner(
            vec![Worktree {
                slug: "root".into(),
                label: None,
                directory: "D:/CodeNomad".into(),
                service_directory: None,
                branch: Some("before".into()),
                head: None,
                missing: false,
            }],
            vec![],
        );
        owner.mode = Mode::Workspace;
        owner.backend = http.backend.clone();
        let (wake, ready) = codenomad_client::bounded(4);
        owner.requests = super::Requests::new(
            http.backend.clone(),
            Reads::default(),
            Arc::new(move || {
                let _ = wake.try_send(());
            }),
        );
        owner.requests.slot_mut(Lane::Worktrees).dirty = false;
        owner.worktrees_fresh = false;

        // 1. Passive WorktreesChanged must request cached /worktrees (no ?fresh=true).
        owner.event(
            &codenomad_client::transport::WorkspaceEvent::WorktreesChanged {
                workspace_id: http.backend.workspace.clone(),
            },
        );
        owner.demand();
        let req = http.accept().await;
        assert!(
            req.header.contains("/worktrees?fresh=false ") && !req.header.contains("fresh=true"),
            "WorktreesChanged should use cached inventory read: {}",
            req.header
        );
        req.reply(
            200,
            serde_json::json!({
                "isGitRepo": true,
                "worktrees": [{"slug":"root","directory":"D:/CodeNomad","branch":"after"}]
            }),
        )
        .await;
        crate::files::test_http::wait(ready.recv()).await.unwrap();
        assert!(owner.poll_results());
        assert_eq!(owner.tree().unwrap().branch.as_deref(), Some("after"));

        // 2. Explicit refresh() still sends ?fresh=true, and canceling it mid-flight via
        // fence_older_worktree_read must preserve ?fresh=true on the replacement read.
        let mut state = crate::init();
        state.git.owner = Some(owner);
        state.git.owner.as_mut().unwrap().refresh();
        let first_fresh = http.accept().await;
        assert!(
            first_fresh.header.contains("/worktrees?fresh=true "),
            "explicit refresh must request fresh=true: {}",
            first_fresh.header
        );
        crate::git::fence_older_worktree_read(&mut state, &http.backend);
        state.git.owner.as_mut().unwrap().demand();
        let replacement = http.accept().await;
        assert!(
            replacement.header.contains("/worktrees?fresh=true "),
            "fencing an in-flight fresh read must preserve fresh=true: {}",
            replacement.header
        );
        drop(first_fresh);
        replacement
            .reply(
                200,
                serde_json::json!({
                    "isGitRepo": true,
                    "worktrees": [{"slug":"root","directory":"D:/CodeNomad","branch":"refreshed"}]
                }),
            )
            .await;
        crate::files::test_http::wait(ready.recv()).await.unwrap();
        let owner = state.git.owner.as_mut().unwrap();
        assert!(owner.poll_results());
        assert_eq!(owner.tree().unwrap().branch.as_deref(), Some("refreshed"));
    });
}

#[test]
fn stage_buttons_stay_enabled_during_background_refreshes_and_after_row_click() {
    let mut s = crate::init();
    let owner = sample_owner(
        vec![Worktree {
            slug: "root".into(),
            label: None,
            directory: "D:/CodeNomad".into(),
            service_directory: None,
            branch: Some("rust".into()),
            head: Some("abcdef123456".into()),
            missing: false,
        }],
        vec![unstaged("src/a.rs"), unstaged("src/b.rs")],
    );
    s.git.owner = Some(owner);

    fn render_panel(s: &State, cx: &mut Cx<State>) -> El {
        crate::settings::render(s, cx, |_| super::panel(s, 360.0, rune::el(), Vec::new()))
    }

    let mut rt = Runtime::new(s, render_panel, (360.0, 640.0), Env::new(true, 1.0));
    settle(&mut rt);

    // Click file row src/b.rs AND simulate concurrent background refreshes + stale index_revision.
    click(&mut rt, "git-row-unstaged:file:src/b.rs");
    rt.update(|s, _| {
        let ui = s.git.owner.as_mut().unwrap();
        ui.requests.slot_mut(Lane::Worktrees).dirty = true;
        ui.requests.slot_mut(Lane::Preferences).dirty = true;
        ui.requests.slot_mut(Lane::Changes).dirty = true;
        ui.index_revision = ui.index_revision.wrapping_add(1);
    });
    settle(&mut rt);

    let tree = rt.accessibility_json();
    let stage_bar = find_node(&tree, "git-bulk-unstaged").expect("Stage file bar");
    assert!(
        !has_state(stage_bar, "disabled"),
        "Stage file bar must remain enabled after row click and during background refreshes"
    );
    let inline_plus =
        find_node(&tree, "git-row-unstaged:stage:src/b.rs").expect("inline stage button");
    assert!(
        !has_state(inline_plus, "disabled"),
        "inline + stage button must remain enabled during background refreshes"
    );
    assert!(
        !rt.state.git.owner.as_ref().unwrap().can_commit(),
        "commit safety must still wait for fresh index state"
    );
}

#[test]
fn worktree_selector_shows_open_in_file_manager_for_local_projects_and_emits_copy_toast() {
    let trees = vec![
        Worktree {
            slug: "root".into(),
            label: None,
            directory: "D:\\CodeNomad".into(),
            service_directory: None,
            branch: Some("rust".into()),
            head: Some("1111111".into()),
            missing: false,
        },
        Worktree {
            slug: "wt-a".into(),
            label: Some("alpha".into()),
            directory: "D:\\CodeNomad-worktrees\\alpha".into(),
            service_directory: None,
            branch: Some("alpha".into()),
            head: Some("2222222".into()),
            missing: false,
        },
    ];
    let mut s = crate::init();
    let mut owner = sample_owner(trees, vec![]);
    let backend = owner.backend.clone();
    owner.placement_picker = Some(vec![]);
    s.git.owner = Some(owner);
    let project = crate::catalog::Project {
        id: "ws_1".into(),
        path: "D:/CodeNomad".into(),
        temporary: false,
    };
    let mut ws = crate::workspace::Ui::new();
    ws.mark_ready();
    s.workspace = Some(ws);
    let mut launcher = crate::launcher::Launcher::fixture();
    launcher.set_fixture_host(crate::platform::LocalHost::fixture(|| {
        crate::platform::ManagedRenewal::Denied
    }));
    launcher.pending = false;
    launcher.authentication_required = false;
    launcher.project = Some(project.clone());
    launcher.connection = Some(backend.clone());
    s.screen = crate::Screen::Chat {
        launcher: Some(Box::new(launcher)),
    };
    s.phase = crate::Phase::Ready;
    crate::workspace::opened(&mut s, &project);
    let _ = crate::workspace::bound(&mut s, &backend);

    let mut rt = Runtime::new(s, render_worktree_menu, (960.0, 640.0), Env::new(true, 1.0));
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    rt.poll = Some(|s, _, _| crate::shell::workspace_open::poll(s));
    settle(&mut rt);
    assert!(
        rt.portal_warnings().is_empty(),
        "worktree menu portal must resolve without warnings: {:?}",
        rt.portal_warnings()
    );

    // Local loopback desktop project renders the inline Open in file manager action.
    let a11y = rt.accessibility_json();
    let open_node = find_node(&a11y, "session-worktree-open-wt-a")
        .expect("local desktop project must render open-in-file-manager button");
    assert_eq!(
        open_node["name"],
        crate::strings::t("instanceShell.worktree.openInFileManager.action")
    );

    // Clicking Copy path copies the absolute path and emits a Copy category toast.
    click(&mut rt, "session-worktree-copy-wt-a");
    assert_eq!(
        clipboard.text().as_deref().map(String::as_str),
        Some("D:\\CodeNomad-worktrees\\alpha")
    );
    assert!(
        rt.state
            .notifications
            .queued_messages()
            .iter()
            .any(|(cat, body)| {
                *cat == crate::shell::notifications::Category::Copy
                    && body == crate::strings::t("instanceShell.filesShell.toast.copyPathSuccess")
            }),
        "copying a worktree path must emit the copy-path success toast"
    );

    // Remote backend hides the Open in file manager button.
    rt.update(|s, _| {
        let mut remote = Backend::unauthenticated("https://remote.example/").unwrap();
        remote.workspace = "ws_1".into();
        remote.session = "ses_1".into();
        let mut remote_launcher = crate::launcher::Launcher::fixture();
        remote_launcher.pending = false;
        remote_launcher.authentication_required = false;
        remote_launcher.project = Some(project.clone());
        remote_launcher.connection = Some(remote);
        s.screen = crate::Screen::Chat {
            launcher: Some(Box::new(remote_launcher)),
        };
        if let Some(ui) = s.git.owner.as_mut() {
            ui.placement_picker = Some(vec![]);
        }
    });
    settle(&mut rt);
    assert!(
        rt.find("session-worktree-open-wt-a").is_none(),
        "remote project must not show local file manager action"
    );
}

#[test]
fn git_init_sessions_preserves_protected_session_and_clears_on_deactivate() {
    let mut s = crate::init();
    let mut backend = Backend::unauthenticated("http://127.0.0.1:1/").unwrap();
    backend.workspace = "ws_1".into();
    backend.session = "ses_active".into();
    let project = crate::catalog::Project {
        id: "ws_1".into(),
        path: "D:/repo".into(),
        temporary: false,
    };
    let mut ws = crate::workspace::Ui::new();
    ws.mark_ready();
    s.workspace = Some(ws);
    let mut launcher = crate::launcher::Launcher::fixture();
    launcher.pending = false;
    launcher.authentication_required = false;
    launcher.project = Some(project.clone());
    launcher.connection = Some(backend.clone());
    launcher.sessions = vec![crate::catalog::Session {
        id: "ses_active".into(),
        title: "Active".into(),
    }];
    s.screen = crate::Screen::Chat {
        launcher: Some(Box::new(launcher)),
    };
    s.phase = crate::Phase::Ready;
    crate::workspace::opened(&mut s, &project);
    let _ = crate::workspace::bound(&mut s, &backend);
    super::connected(&mut s, &backend);

    // Deactivating before poll must discard stale init_sessions.
    {
        let owner = s.git.owner.as_mut().unwrap();
        owner.accept(
            super::Lane::InitSessions,
            super::Value::InitSessions(codenomad_client::catalog::Sessions {
                rows: vec![],
                next: None,
            }),
        );
        owner.activate(false);
        assert!(owner.init_sessions.is_none());
        owner.activate(true);
        owner.accept(
            super::Lane::InitSessions,
            super::Value::InitSessions(codenomad_client::catalog::Sessions {
                rows: vec![crate::catalog::Session {
                    id: "ses_new".into(),
                    title: "New".into(),
                }],
                next: None,
            }),
        );
    }

    let mut tx = rune::Tx::default();
    super::poll(&mut s, 0.0, &mut tx);
    let ids: Vec<&str> = s
        .screen
        .launcher()
        .unwrap()
        .sessions
        .iter()
        .map(|row| row.id.as_str())
        .collect();
    assert!(
        ids.contains(&"ses_active") && ids.contains(&"ses_new"),
        "git_init_sessions must preserve the active/protected session alongside returned rows: {ids:?}"
    );
}

fn press_key(rt: &mut Runtime<State>, key: rune::Key) {
    let ev = rune::KeyEvent {
        key,
        mods: rune::Mods::default(),
    };
    rt.key(ev.clone());
    rt.key_up(ev);
    settle(rt);
}

fn render_files_browse(s: &State, cx: &mut Cx<State>) -> El {
    use rune_theme_codenomad::layout::Layout;
    crate::settings::render(s, cx, |_| {
        let mut overlays = Vec::new();
        let trigger = s
            .git
            .owner
            .as_ref()
            .map(|ui| super::view::browse(ui, 320.0, &mut overlays))
            .unwrap_or_else(rune::el);
        let mut root = rune::col().full_width().full_height().child(trigger);
        for layer in overlays {
            root = root.child(layer);
        }
        root
    })
}

fn render_worktree_menu(s: &State, cx: &mut Cx<State>) -> El {
    use rune_theme_codenomad::layout::Layout;
    crate::settings::render(s, cx, |_| {
        let bar = rune_theme_codenomad::composer::WorktreeBarContext {
            prefix: "Worktree".into(),
            show_prefix: true,
            compact_icon_only: false,
        };
        rune_theme_codenomad::layout::with_overlays(
            rune::col()
                .full_width()
                .full_height()
                .child(super::session_worktree(s, &bar).unwrap_or_else(rune::el)),
            vec![rune_theme_codenomad::shell::composer_overlay_host()],
        )
    })
}

#[test]
fn closed_worktree_picker_steps_with_arrows_and_matches_duplicate_open_labels() {
    let trees = vec![
        Worktree {
            slug: "root".into(),
            label: None,
            directory: "D:/repo".into(),
            service_directory: None,
            branch: Some("main".into()),
            head: Some("1111111".into()),
            missing: false,
        },
        Worktree {
            slug: "wt-a".into(),
            label: None,
            directory: "D:/worktrees/a/dup".into(),
            service_directory: None,
            branch: None,
            head: Some("2222222".into()),
            missing: false,
        },
        Worktree {
            slug: "wt-b".into(),
            label: None,
            directory: "D:/worktrees/b/dup".into(),
            service_directory: None,
            branch: None,
            head: Some("3333333".into()),
            missing: false,
        },
    ];
    let mut s = crate::init();
    let owner = sample_owner(trees, vec![]);
    s.git.owner = Some(owner);
    let mut rt = Runtime::new(s, render_files_browse, (640.0, 480.0), Env::new(true, 1.0));
    settle(&mut rt);

    // Closed trigger starts on `root` and steps through all choices via ArrowDown / ArrowUp.
    assert_eq!(rt.state.git.owner.as_ref().unwrap().slug, "root");
    assert!(!rt.state.git.owner.as_ref().unwrap().picker);
    rt.update(|_, tx| tx.focus("git-worktree-trigger", true));
    settle(&mut rt);
    press_key(&mut rt, rune::Key::Down);
    assert_eq!(
        rt.state.git.owner.as_ref().unwrap().slug,
        "wt-a",
        "ArrowDown on focused closed trigger must step to next worktree"
    );
    press_key(&mut rt, rune::Key::Down);
    assert_eq!(
        rt.state.git.owner.as_ref().unwrap().slug,
        "wt-b",
        "ArrowDown again must step to the duplicate-basename worktree"
    );
    // Closed trigger must display the exact disambiguated label (`dup · Detached · wt-b`).
    let expected_dup = format!("dup · {} · wt-b", crate::strings::t("gitPanel.detached"));
    let closed_a11y = rt.accessibility_json();
    let closed_trigger = find_node(&closed_a11y, "git-worktree-trigger").expect("closed trigger");
    let closed_text = closed_trigger.to_string();
    assert!(
        closed_text.contains(&expected_dup),
        "closed trigger must carry duplicate disambiguation `{expected_dup}`, got {closed_text}"
    );
    // Opening the picker must render the exact same disambiguated label in the open list.
    click(&mut rt, "git-worktree-trigger");
    let open_a11y = rt.accessibility_json();
    let open_json = open_a11y.to_string();
    assert!(
        open_json.contains(&expected_dup),
        "open dropdown must contain `{expected_dup}` matching closed trigger"
    );
    // Close again and verify ArrowUp steps back to `wt-a`.
    click(&mut rt, "git-worktree-trigger");
    rt.update(|_, tx| tx.focus("git-worktree-trigger", true));
    settle(&mut rt);
    press_key(&mut rt, rune::Key::Up);
    assert_eq!(
        rt.state.git.owner.as_ref().unwrap().slug,
        "wt-a",
        "ArrowUp on focused closed trigger must step back to previous worktree"
    );
}

#[test]
fn missing_non_root_slug_is_not_labelled_with_root_folder() {
    let trees = vec![Worktree {
        slug: "root".into(),
        label: None,
        directory: "D:/UniqueRootName".into(),
        service_directory: None,
        branch: Some("main".into()),
        head: Some("1111111".into()),
        missing: false,
    }];
    let mut s = crate::init();
    let mut owner = sample_owner(trees, vec![]);
    owner.root = Some("D:/UniqueRootName".into());
    owner.slug = "wt-deleted".into();
    owner.session_slug = "wt-deleted".into();
    s.git.owner = Some(owner);
    let mut rt = Runtime::new(s, render_files_browse, (640.0, 480.0), Env::new(true, 1.0));
    settle(&mut rt);

    let trigger = find_node(&rt.accessibility_json(), "git-worktree-trigger")
        .expect("git-worktree-trigger")
        .to_string();
    assert!(
        !trigger.contains("UniqueRootName"),
        "missing non-root slug must not be labelled with the root folder name: {trigger}"
    );
}

#[test]
fn session_worktree_menu_refreshes_choices_when_inventory_arrives_while_open() {
    let initial = vec![Worktree {
        slug: "root".into(),
        label: None,
        directory: "D:/repo".into(),
        service_directory: None,
        branch: Some("main".into()),
        head: Some("1111111".into()),
        missing: false,
    }];
    let mut s = crate::init();
    let mut owner = sample_owner(initial, vec![]);
    let backend = owner.backend.clone();
    owner.placement_picker = Some(vec![("repo · main".into(), "root".into())]);
    s.git.owner = Some(owner);
    let project = crate::catalog::Project {
        id: "ws_1".into(),
        path: "D:/repo".into(),
        temporary: false,
    };
    let mut ws = crate::workspace::Ui::new();
    ws.mark_ready();
    s.workspace = Some(ws);
    let mut launcher = crate::launcher::Launcher::fixture();
    launcher.pending = false;
    launcher.authentication_required = false;
    launcher.project = Some(project.clone());
    launcher.connection = Some(backend.clone());
    s.screen = crate::Screen::Chat {
        launcher: Some(Box::new(launcher)),
    };
    s.phase = crate::Phase::Ready;
    crate::workspace::opened(&mut s, &project);
    let _ = crate::workspace::bound(&mut s, &backend);
    let mut agent = crate::agent::Ui::new(crate::agent::start(backend.clone(), s.wake.clone()));
    agent.fixture_ready();
    s.agent = Some(agent);

    let mut rt = Runtime::new(s, render_worktree_menu, (640.0, 480.0), Env::new(true, 1.0));
    settle(&mut rt);
    assert!(
        rt.portal_warnings().is_empty(),
        "worktree menu portal must resolve without warnings: {:?}",
        rt.portal_warnings()
    );
    assert!(
        rt.find(rune_theme_codenomad::composer::WORKTREE_MENU)
            .is_some(),
        "rich worktree menu must be open"
    );
    assert!(
        rt.find("session-worktree-row-wt-fresh").is_none(),
        "wt-fresh row must not exist before refreshed inventory arrives"
    );
    assert!(
        !rt.accessibility_json().to_string().contains("fresh-wt"),
        "fresh-wt should not exist before refreshed inventory arrives"
    );

    // Accept updated inventory while the session menu remains open.
    rt.update(|s, _| {
        let ui = s.git.owner.as_mut().unwrap();
        ui.accept(
            Lane::Worktrees,
            Value::Worktrees(Worktrees {
                repository: Repository::Git,
                trees: vec![
                    Worktree {
                        slug: "root".into(),
                        label: None,
                        directory: "D:/repo".into(),
                        service_directory: None,
                        branch: Some("main".into()),
                        head: Some("1111111".into()),
                        missing: false,
                    },
                    Worktree {
                        slug: "wt-fresh".into(),
                        label: None,
                        directory: "D:/repo-fresh".into(),
                        service_directory: None,
                        branch: Some("fresh-wt".into()),
                        head: Some("4444444".into()),
                        missing: false,
                    },
                ],
                default_directory: None,
                non_removable: Default::default(),
            }),
        );
    });
    settle(&mut rt);
    let open_a11y = rt.accessibility_json();
    let open_json = open_a11y.to_string();
    assert!(
        rt.find("session-worktree-row-wt-fresh").is_some(),
        "open worktree menu must render row for newly arrived slug `wt-fresh`: {open_json}"
    );
    let fresh_option = find_node(&open_a11y, "session-worktree-option-wt-fresh")
        .expect("open worktree menu must expose option for newly arrived slug `wt-fresh`");
    assert_eq!(
        fresh_option["name"], "fresh-wt",
        "open worktree menu must display newly arrived branch name immediately: {open_json}"
    );
    assert!(
        !has_state(fresh_option, "disabled"),
        "newly arrived worktree option must be selectable: {fresh_option}"
    );

    assert!(!rt.state.screen.launcher().unwrap().pending);
    click(&mut rt, "session-worktree-option-wt-fresh");
    assert!(
        rt.state
            .git
            .owner
            .as_ref()
            .unwrap()
            .placement_picker
            .is_none(),
        "selecting the newly arrived worktree must close the menu"
    );
    assert!(
        rt.state.screen.launcher().unwrap().pending,
        "selecting the newly arrived worktree must start session placement"
    );
}

#[test]
fn shell_worktree_menu_portals_cleanly_across_docked_panels_and_restores_focus() {
    let mut s = crate::init();
    crate::gallery::shell::fixture(&mut s);
    let project = s.screen.launcher().unwrap().project.clone().unwrap();
    let mut backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.workspace = project.id.clone();
    backend.session = "session".into();
    if let Some(launcher) = s.screen.launcher_mut() {
        launcher.pending = false;
        launcher.authentication_required = false;
        launcher.connection = Some(backend.clone());
    }
    let mut ws = crate::workspace::Ui::new();
    ws.mark_ready();
    s.workspace = Some(ws);
    crate::workspace::opened(&mut s, &project);
    let _ = crate::workspace::bound(&mut s, &backend);
    crate::workspace::set_right_panel_tab(&mut s, crate::workspace::RightPanelTab::Files);
    super::connected(&mut s, &backend);
    super::fixture_worktrees(&mut s);

    fn render_shell(s: &State, cx: &mut Cx<State>) -> El {
        crate::strings::with_locale("en", || crate::view(s, cx))
    }

    let mut rt = Runtime::new(s, render_shell, (1000.0, 520.0), Env::new(true, 1.0));
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    rt.on_key =
        Some(|s, event, tx| crate::strings::with_locale("en", || crate::shell::keys(s, event, tx)));
    settle(&mut rt);
    assert!(
        rt.state.shell.visible(0) && rt.state.shell.visible(1),
        "both docked panels must be visible at 1000 px"
    );

    click(&mut rt, rune_theme_codenomad::composer::WORKTREE_TRIGGER);
    assert!(
        rt.find(rune_theme_codenomad::composer::WORKTREE_MENU)
            .is_some(),
        "composer worktree menu must open from the shell"
    );
    assert!(
        rt.portal_warnings().is_empty(),
        "shell worktree menu must resolve its overlay target without warnings: {:?}",
        rt.portal_warnings()
    );
    assert_eq!(
        count_nodes(
            &rt.accessibility_json(),
            rune_theme_codenomad::composer::WORKTREE_MENU,
        ),
        1,
        "shell worktree menu must expose exactly one accessible listbox"
    );

    click(&mut rt, "session-worktree-copy-review");
    assert_eq!(
        clipboard.text().as_deref().map(String::as_str),
        Some("D:/repo-review")
    );
    assert!(
        rt.find(rune_theme_codenomad::composer::WORKTREE_MENU)
            .is_none(),
        "copying a worktree path must close the menu"
    );

    click(&mut rt, rune_theme_codenomad::composer::WORKTREE_TRIGGER);
    assert!(
        rt.find(rune_theme_codenomad::composer::WORKTREE_MENU)
            .is_some()
    );
    press_key(&mut rt, rune::Key::Escape);
    assert!(
        rt.find(rune_theme_codenomad::composer::WORKTREE_MENU)
            .is_none(),
        "Escape must close the portaled worktree menu"
    );
    assert!(
        rt.elements().iter().any(|el| {
            el.focused
                && el.key.as_deref() == Some(rune_theme_codenomad::composer::WORKTREE_TRIGGER)
        }),
        "closing the worktree menu with Escape must restore focus to the trigger"
    );
}
