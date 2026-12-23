use super::*;

#[test]
fn worktree_label_map_matches_host_service_root_and_preserves_precedence() {
    crate::strings::with_locale("en", || {
        let options = vec![
            WorktreeOption {
                value: r"D:\Repo\wt-a".into(),
                host_directory: r"D:\Repo\wt-a".into(),
                service_directory: Some("/mnt/wt-a".into()),
                label: "Feature A".into(),
            },
            WorktreeOption {
                value: r"D:\Repo\wt-b".into(),
                host_directory: r"d:/repo/wt-a/".into(),
                service_directory: Some(r"\\Server\Share\wt-b".into()),
                label: "Duplicate A".into(),
            },
        ];
        let map = build_worktree_label_map(&options, Some(r"D:\Repo"));

        // Matches host directory case/slash-insensitively on Windows paths, keeping first option.
        assert_eq!(worktree_label_for_dir(&map, r"d:/repo/WT-A/"), "Feature A");
        // Matches service directory on POSIX paths.
        assert_eq!(worktree_label_for_dir(&map, "/mnt/wt-a/"), "Feature A");
        // Windows UNC and POSIX double-slash remain distinct.
        assert_eq!(
            worktree_label_for_dir(&map, r"\\server\SHARE\wt-b\"),
            "Duplicate A"
        );
        assert_eq!(
            worktree_label_for_dir(&map, "//server/share/wt-b"),
            "//server/share/wt-b"
        );
        // Falls back to Workspace label for project root, and raw dir for unknown paths.
        assert_eq!(worktree_label_for_dir(&map, r"d:/repo/"), "Workspace");
        // A subfolder takes the label of the nearest checkout containing it.
        assert_eq!(worktree_label_for_dir(&map, r"D:\Repo\pkg"), "Workspace");
        assert_eq!(
            worktree_label_for_dir(&map, r"D:\Repo\wt-a\pkg"),
            "Feature A"
        );
        assert_eq!(worktree_label_for_dir(&map, "/other/dir"), "/other/dir");
        assert_eq!(worktree_label_for_dir(&map, ""), "");
    });
}

#[test]
fn projection_cache_reuses_rows_and_invalidates_on_mutations() {
    use crate::backend::Backend;
    use codenomad_client::{
        catalog::{Project, Session},
        http::ChildSession,
    };
    use std::time::Instant;

    let mut s = crate::init();
    crate::gallery::shell::fixture(&mut s);
    let backend = Backend::unauthenticated("http://127.0.0.1:1").unwrap();
    let project = Project {
        id: "ws-cache".into(),
        path: "/repo".into(),
        temporary: false,
    };
    let mut sessions = Vec::with_capacity(400);
    let mut children = Vec::with_capacity(400);
    for i in 0..400 {
        let root = format!("ses_root_{i:04}");
        sessions.push(Session {
            id: root.clone(),
            title: format!("Root {i:04}"),
        });
        children.push(ChildSession {
            id: format!("ses_child_{i:04}"),
            title: format!("Child {i:04}"),
            parent_id: root,
            updated: 1_000 + i as u64,
        });
    }
    backend
        .client
        .record_session_children(&project.id, children);
    let l = s.screen.launcher_mut().unwrap();
    l.connection = Some(backend.clone());
    l.project = Some(project.clone());
    l.sessions = sessions;

    let uncached_start = Instant::now();
    for _ in 0..200 {
        s.session_actions.projection_cache.borrow_mut().take();
        let _ = visible_rows_with_options(&s, s.screen.launcher().unwrap(), &[]);
    }
    let uncached_ms = uncached_start.elapsed().as_secs_f64() * 1000.0;

    let (first, _) = visible_rows_with_options(&s, s.screen.launcher().unwrap(), &[]);
    let cached_start = Instant::now();
    for _ in 0..200 {
        let _ = visible_rows_with_options(&s, s.screen.launcher().unwrap(), &[]);
    }
    let cached_ms = cached_start.elapsed().as_secs_f64() * 1000.0;
    eprintln!(
        "sidebar_projection_800_sessions_200_frames: uncached={uncached_ms:.2}ms cached={cached_ms:.2}ms"
    );

    let (second, _) = visible_rows_with_options(&s, s.screen.launcher().unwrap(), &[]);
    assert!(
        Rc::ptr_eq(&first, &second),
        "unchanged inputs should hit projection cache"
    );
    assert_eq!(first.len(), 400);

    // Expanding a parent invalidates the cache immediately.
    session_actions::toggle_expanded(&mut s, "ses_root_0000".into());
    let (after_expand, _) = visible_rows_with_options(&s, s.screen.launcher().unwrap(), &[]);
    assert!(!Rc::ptr_eq(&first, &after_expand));
    assert_eq!(after_expand.len(), 401);

    // Favorites mutation invalidates the cache immediately.
    session_actions::seed_favorites_for_test(&mut s, &["ses_root_0399"]);
    let (after_fav, _) = visible_rows_with_options(&s, s.screen.launcher().unwrap(), &[]);
    assert!(!Rc::ptr_eq(&after_expand, &after_fav));
    assert_eq!(after_fav[0].id, "ses_root_0399");

    // Archiving invalidates the cache immediately.
    backend
        .client
        .set_session_archived_flag(&project.id, "ses_root_0399", true);
    let (after_arch, _) = visible_rows_with_options(&s, s.screen.launcher().unwrap(), &[]);
    assert!(!Rc::ptr_eq(&after_fav, &after_arch));
    assert_ne!(after_arch[0].id, "ses_root_0399");

    // Unmutated repeat calls in filter mode also reuse cached projection.
    s.screen.launcher_mut().unwrap().show_search = true;
    let (search_first, _) = visible_rows_with_options(&s, s.screen.launcher().unwrap(), &[]);
    let (search_second, _) = visible_rows_with_options(&s, s.screen.launcher().unwrap(), &[]);
    assert!(Rc::ptr_eq(&search_first, &search_second));
}

#[test]
fn has_multiple_visible_sessions_matches_full_projection_and_exits_early() {
    use codenomad_client::catalog::Session;
    use std::time::Instant;

    let mut s = crate::init();
    crate::gallery::shell::fixture(&mut s);

    // 0 and 1 sessions -> false, duplicate single ID -> false.
    s.screen.launcher_mut().unwrap().sessions = Vec::new();
    assert!(!has_multiple_visible_sessions(&s));
    assert_eq!(
        has_multiple_visible_sessions(&s),
        visible_session_ids(&s).len() > 1
    );

    s.screen.launcher_mut().unwrap().sessions = vec![
        Session {
            id: "ses-only".into(),
            title: "Only".into(),
        },
        Session {
            id: "ses-only".into(),
            title: "Only duplicate".into(),
        },
    ];
    assert!(!has_multiple_visible_sessions(&s));
    assert_eq!(
        has_multiple_visible_sessions(&s),
        visible_session_ids(&s).len() > 1
    );

    // 2 distinct unarchived sessions -> true via early exit.
    s.screen.launcher_mut().unwrap().sessions = (0..1_000)
        .map(|i| Session {
            id: format!("ses-{i:04}"),
            title: format!("Session {i}"),
        })
        .collect();
    assert!(has_multiple_visible_sessions(&s));
    assert_eq!(
        has_multiple_visible_sessions(&s),
        visible_session_ids(&s).len() > 1
    );

    // Search narrowing 1,000 sessions down to 1 -> false, matching full projection.
    {
        let l = s.screen.launcher_mut().unwrap();
        l.show_search = true;
        l.search = rune::edit::TextEdit::new("ses-0042");
    }
    crate::strings::with_locale("en", || {
        assert!(!has_multiple_visible_sessions(&s));
        assert_eq!(
            has_multiple_visible_sessions(&s),
            visible_session_ids(&s).len() > 1
        );
    });

    // Measure 200 palette frames/keystrokes on 1,000 unsearched sessions: early exit vs full projection.
    s.screen.launcher_mut().unwrap().show_search = false;
    let full_start = Instant::now();
    for _ in 0..200 {
        assert!(visible_session_ids(&s).len() > 1);
    }
    let full_us = full_start.elapsed().as_micros();
    let fast_start = Instant::now();
    for _ in 0..200 {
        assert!(has_multiple_visible_sessions(&s));
    }
    let fast_us = fast_start.elapsed().as_micros();
    eprintln!("1000-session palette check x200: full={full_us} us, fast={fast_us} us");
    assert!(
        fast_us < full_us,
        "expected early exit ({fast_us} us) to be faster than full projection ({full_us} us)"
    );
}

#[test]
fn tree_ranks_pending_request_branches_and_favorites_at_every_depth() {
    use crate::backend::Backend;
    use codenomad_client::catalog::Project;
    use workspace::SessionRowStatus;

    let mut s = crate::init();
    crate::gallery::shell::fixture(&mut s);
    let backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    let project = Project {
        id: "ws-rank".into(),
        path: "/repo".into(),
        temporary: false,
    };
    backend.client.record_session_children(
        &project.id,
        [
            ChildSession {
                id: "sub_plain".into(),
                title: "Plain child".into(),
                parent_id: "root_urgent".into(),
                updated: 30,
            },
            ChildSession {
                id: "sub_fav".into(),
                title: "Favorite child".into(),
                parent_id: "root_urgent".into(),
                updated: 20,
            },
            ChildSession {
                id: "sub_perm".into(),
                title: "Needs permission".into(),
                parent_id: "root_urgent".into(),
                updated: 10,
            },
        ],
    );
    let mut ui = workspace::Ui::new();
    ui.fixture_ready();
    s.workspace = Some(ui);
    if let Some(l) = s.screen.launcher_mut() {
        l.connection = Some(backend);
        l.project = Some(project.clone());
        l.sessions = vec![
            codenomad_client::catalog::Session {
                id: "root_plain".into(),
                title: "Plain".into(),
            },
            codenomad_client::catalog::Session {
                id: "root_fav".into(),
                title: "Favorite".into(),
            },
            codenomad_client::catalog::Session {
                id: "root_urgent".into(),
                title: "Has urgent child".into(),
            },
        ];
    }
    workspace::opened(&mut s, &project);
    session_actions::seed_favorites_for_test(&mut s, &["root_fav", "sub_fav"]);
    session_actions::toggle_expanded(&mut s, "root_urgent".into());
    workspace::fixture_session_marker(
        &mut s,
        "sub_perm",
        Some("root_urgent"),
        SessionRowStatus::NeedsPermission,
    );

    let ids = crate::strings::with_locale("en", || visible_session_ids(&s));
    assert_eq!(
        ids,
        vec![
            "root_urgent",
            "sub_perm",
            "sub_fav",
            "sub_plain",
            "root_fav",
            "root_plain",
        ],
        "pending request branches must rank first at every depth, followed by favorites among siblings"
    );
    assert!(
        session_actions::is_expanded(&s, "root_urgent"),
        "ranking must preserve expansion state"
    );
}

#[test]
fn name_and_worktree_sort_use_localized_untitled_label() {
    use crate::backend::Backend;
    use codenomad_client::catalog::Project;

    let mut rt = rune::Runtime::new(
        crate::init(),
        |_, _| rune::el(),
        (800.0, 600.0),
        rune::Env::new(true, 1.0),
    );
    let backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    let project = Project {
        id: "ws-sort".into(),
        path: "/repo".into(),
        temporary: false,
    };
    rt.update(|s, tx| {
        crate::gallery::shell::fixture(s);
        let mut ui = workspace::Ui::new();
        ui.fixture_ready();
        s.workspace = Some(ui);
        if let Some(l) = s.screen.launcher_mut() {
            l.connection = Some(backend.clone());
            l.project = Some(project.clone());
            l.show_search = true;
            l.sessions = vec![
                codenomad_client::catalog::Session {
                    id: "s-z".into(),
                    title: "Zeta".into(),
                },
                codenomad_client::catalog::Session {
                    id: "s-empty".into(),
                    title: String::new(),
                },
                codenomad_client::catalog::Session {
                    id: "s-a".into(),
                    title: "Alpha".into(),
                },
            ];
        }
        workspace::opened(s, &project);
        session_actions::set_sort_by(s, SessionSort::Name, tx);
    });

    let ids = crate::strings::with_locale("en", || visible_session_ids(&rt.state));
    assert_eq!(
        ids,
        vec!["s-a", "s-empty", "s-z"],
        "untitled sessions must sort under localized 'Untitled' rather than raw empty string"
    );

    rt.update(|s, tx| {
        session_actions::set_sort_by(s, SessionSort::Worktree, tx);
    });
    let wt_ids = crate::strings::with_locale("en", || visible_session_ids(&rt.state));
    assert_eq!(
        wt_ids,
        vec!["s-a", "s-empty", "s-z"],
        "worktree sort tie-breaker must also sort untitled sessions under localized 'Untitled'"
    );
}

#[test]
fn cold_switch_attributes_agent_pending_input_to_active_chat_not_pending_selection() {
    use crate::{
        agent::{Handle, Ui as AgentUi},
        agent_api::{Form, FormOwner, Permission},
        backend::Backend,
    };
    use codenomad_client::catalog::{Project, Session};

    let mut s = crate::init();
    crate::gallery::shell::fixture(&mut s);
    let mut backend_a = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    let project = Project {
        id: "ws-cold-switch".into(),
        path: "/repo".into(),
        temporary: false,
    };
    backend_a.workspace = project.id.clone();
    backend_a.session = "ses_a".into();
    let mut ui = workspace::Ui::new();
    ui.fixture_ready();
    s.workspace = Some(ui);
    if let Some(l) = s.screen.launcher_mut() {
        l.connection = Some(backend_a.clone());
        l.project = Some(project.clone());
        l.sessions = vec![
            Session {
                id: "ses_fav".into(),
                title: "Favorite".into(),
            },
            Session {
                id: "ses_a".into(),
                title: "Active A".into(),
            },
            Session {
                id: "ses_b".into(),
                title: "Target B".into(),
            },
        ];
    }
    workspace::opened(&mut s, &project);
    let _ = workspace::bound(&mut s, &backend_a);
    s.show_chat();
    session_actions::seed_favorites_for_test(&mut s, &["ses_fav"]);

    let mut agent = AgentUi::new(Handle::test_for_session("ses_a"));
    agent.permissions.push(Permission {
        tool: None,
        diff: None,
        id: "perm-a".into(),
        session_id: "ses_a".into(),
        action: "bash".into(),
        resources: vec![],
        message: String::new(),
        supported: true,
        save: vec!["*".into()],
        can_save: true,
        detail: None,
        review_v2: false,
    });
    agent.own_permissions_rev = 1;
    s.agent = Some(agent);

    launcher::fixture_pending_selection(&mut s, "ses_b", "Target B");
    assert_eq!(workspace::active_session(&s), Some("ses_a"));
    assert_eq!(launcher::pending_selection(&s), Some(("ses_b", "Target B")));
    assert_eq!(selected_session(&s), Some("ses_b"));

    let tree_perm = crate::strings::with_locale("en", || visible_session_ids(&s));
    assert_eq!(
        tree_perm,
        vec!["ses_a", "ses_fav", "ses_b"],
        "cold switch must keep own permission ranking on active session A, not pending target B"
    );

    s.screen.launcher_mut().unwrap().show_search = true;
    let search_perm = crate::strings::with_locale("en", || visible_session_ids(&s));
    assert_eq!(
        search_perm,
        vec!["ses_a", "ses_fav", "ses_b"],
        "Activity search must not grant priority_rank 2 to pending target B"
    );

    {
        let agent = s.agent.as_mut().unwrap();
        agent.permissions.clear();
        agent.own_permissions_rev = 2;
        agent.forms.push(Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: FormOwner::Session,
            id: "form-a".into(),
            title: "Question".into(),
            fields: vec![],
        });
        agent.own_forms_rev = 1;
    }
    let search_form = crate::strings::with_locale("en", || visible_session_ids(&s));
    assert_eq!(
        search_form,
        vec!["ses_a", "ses_fav", "ses_b"],
        "Activity search must keep own form ranking on active session A"
    );
    s.screen.launcher_mut().unwrap().show_search = false;
    let tree_form = crate::strings::with_locale("en", || visible_session_ids(&s));
    assert_eq!(
        tree_form,
        vec!["ses_a", "ses_fav", "ses_b"],
        "tree mode must keep own form ranking on active session A"
    );

    // Switching to the launcher drops active_chat_id while selected_id remains ses_b.
    // With an empty handle session_id (where session_pending_input_ids cannot identify ses_a
    // and ranking depends solely on active_chat_id), the projection cache must invalidate and
    // stop attributing s.agent to ses_a.
    let mut fallback_agent = AgentUi::new(Handle::test_for_session(""));
    fallback_agent.forms.push(Form {
        tool: None,
        kind: None,
        infer_websearch: false,
        owner: FormOwner::Session,
        id: "form-fallback".into(),
        title: "Question".into(),
        fields: vec![],
    });
    fallback_agent.own_forms_rev = 1;
    s.agent = Some(fallback_agent);
    let (chat_rows, _) = crate::strings::with_locale("en", || {
        visible_rows_with_options(&s, s.screen.launcher().unwrap(), &[])
    });
    let chat_ids: Vec<&str> = chat_rows.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(chat_ids, vec!["ses_a", "ses_fav", "ses_b"]);

    s.show_launcher();
    assert_eq!(selected_session(&s), Some("ses_b"));
    let (launcher_rows, _) = crate::strings::with_locale("en", || {
        visible_rows_with_options(&s, s.screen.launcher().unwrap(), &[])
    });
    assert!(
        !Rc::ptr_eq(&chat_rows, &launcher_rows),
        "projection cache must invalidate when active_chat_id changes independently of selected_id"
    );
    let launcher_ids: Vec<&str> = launcher_rows.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(
        launcher_ids,
        vec!["ses_fav", "ses_a", "ses_b"],
        "launcher screen must not attribute s.agent pending input to ses_a or pending target B"
    );
}

#[test]
fn a_subfolder_match_stays_once_the_title_search_ends() {
    use crate::{files::test_http::Http, platform};
    use serde_json::json;

    platform::block_on(async {
        let http = Http::new().await;
        let mut s = crate::init();
        crate::gallery::shell::fixture(&mut s);
        let l = s.screen.launcher_mut().unwrap();
        l.connection = Some(http.backend.clone());
        l.project = Some(codenomad_client::catalog::Project {
            id: "owned".into(),
            path: "/repo".into(),
            temporary: false,
        });
        l.sessions = vec![codenomad_client::catalog::Session {
            id: "ses_sub".into(),
            title: "Alpha".into(),
        }];
        l.show_search = true;
        l.search = rune::TextEdit::new("Alpha");
        let (woken, waits) = codenomad_client::bounded::<()>(1);
        l.wake = std::sync::Arc::new(move || {
            let _ = woken.try_send(());
        });
        assert!(launcher::search::poll_fixture(&mut s));
        http.accept()
            .await
            .reply(200, json!({"data": [], "cursor": {}}))
            .await;
        waits.recv().await.unwrap();
        // The first folder is published, and the search asks to go on.
        assert!(launcher::search::poll_fixture(&mut s));
        waits.recv().await.unwrap();
        assert!(launcher::search::poll_fixture(&mut s));
        for reply in [
            json!({"isGitRepo": true, "worktrees": [{"slug": "root", "directory": "/repo"}]}),
            json!({"directory": "/repo", "project": {"id": "prj"}}),
            json!({"data": [{"id": "ses_sub", "title": "Alpha",
                "location": {"directory": "/repo/pkg"}, "time": {"updated": 1}}], "cursor": {}}),
        ] {
            http.accept().await.reply(200, reply).await;
        }
        waits.recv().await.unwrap();
        assert!(launcher::search::poll_fixture(&mut s));
        let l = s.screen.launcher().unwrap();
        assert!(launcher::search::Search::exhaustive(&s, l));
        assert!(visible_session_ids(&s).contains(&"ses_sub".to_owned()));
    });
}
