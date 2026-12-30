use super::{english, ready_agent, ready_project_state, settle, test_backend};
use crate::{
    agent_api::Permission,
    catalog::Session,
    shell::{
        session_actions::{self, ArchiveFilter, SessionSort},
        sidebar::projection::visible_rows_with_options,
    },
    strings, workspace,
};
use codenomad_client::http::ChildSession;
use rune::{Env, Runtime, Tx, edit::TextEdit};
use std::rc::Rc;

#[test]
fn projection_cache_invalidates_on_search_and_filter_changes() {
    let mut s = ready_project_state();
    let project = s.screen.launcher().unwrap().project.clone().unwrap();
    let backend = test_backend(&project.id, "ses_alpha");
    backend.client.record_session_meta(
        &project.id,
        [
            ("ses_alpha".to_owned(), "/repo".to_owned(), 100),
            ("ses_beta".to_owned(), "/repo".to_owned(), 200),
            ("ses_untitled".to_owned(), "/repo".to_owned(), 50),
            ("ses_child".to_owned(), "/repo".to_owned(), 150),
        ],
    );
    backend.client.record_session_children(
        &project.id,
        [ChildSession {
            id: "ses_child".into(),
            title: "Child Work".into(),
            parent_id: "ses_alpha".into(),
            updated: 150,
        }],
    );
    backend
        .client
        .set_session_archived_flag(&project.id, "ses_beta", true);
    {
        let l = s.screen.launcher_mut().unwrap();
        l.connection = Some(backend.clone());
        l.show_search = true;
        l.sessions = vec![
            Session {
                id: "ses_alpha".into(),
                title: "Alpha".into(),
            },
            Session {
                id: "ses_beta".into(),
                title: "Beta".into(),
            },
            Session {
                id: "ses_untitled".into(),
                title: "   ".into(),
            },
        ];
    }

    let rows = |s: &crate::State| visible_rows_with_options(s, s.screen.launcher().unwrap(), &[]);

    strings::with_locale("fr", || {
        // 1. Search text invalidation + `title_pass_only_complete` transition (true -> false
        //    with identical empty `remote_rows` and `remote_complete == true`).
        s.screen.launcher_mut().unwrap().search = TextEdit::new("Sans titre");
        let (before_tp, _) = rows(&s);
        assert_eq!(
            before_tp.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            ["ses_untitled"]
        );
        let (hit, _) = rows(&s);
        assert!(Rc::ptr_eq(&before_tp, &hit));

        crate::launcher::search::receive_fixture_with_title_pass(&mut s, vec![], true);
        let (during_tp, _) = rows(&s);
        assert!(!Rc::ptr_eq(&before_tp, &during_tp));
        assert_eq!(
            during_tp.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            ["ses_untitled"]
        );

        // Finishing the full scan keeps `remote_rows` empty and `remote_complete == true`,
        // flipping only `title_pass_only_complete` from true to false.
        crate::launcher::search::advance_fixture_page(&mut s, vec![], None);
        let (after_full, _) = rows(&s);
        assert!(
            !Rc::ptr_eq(&during_tp, &after_full),
            "title_pass_only_complete transition must invalidate projection cache"
        );
        assert!(after_full.is_empty());

        // 2. Remote rows change invalidates cache.
        crate::launcher::search::receive_fixture(
            &mut s,
            vec![codenomad_client::catalog::Member {
                session: Session {
                    id: "ses_remote".into(),
                    title: "Sans titre".into(),
                },
                directory: "/repo".into(),
                parent: None,
                updated: 300,
                created: 300,
                archived: false,
                interrupted_idle: None,
            }],
        );
        let (with_remote, _) = rows(&s);
        assert!(!Rc::ptr_eq(&after_full, &with_remote));
        assert_eq!(
            with_remote
                .iter()
                .map(|r| r.id.as_str())
                .collect::<Vec<_>>(),
            ["ses_remote"]
        );

        // 3. Search text change invalidates cache.
        s.screen.launcher_mut().unwrap().search = TextEdit::new("");
        let (cleared, _) = rows(&s);
        assert!(!Rc::ptr_eq(&with_remote, &cleared));
        assert_eq!(
            cleared.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            ["ses_alpha", "ses_untitled"]
        );

        // 4. Archive filter invalidation.
        let mut tx = Tx::default();
        session_actions::set_archive_filter(&mut s, ArchiveFilter::All, &mut tx);
        let (all_arch, _) = rows(&s);
        assert!(!Rc::ptr_eq(&cleared, &all_arch));
        assert_eq!(
            all_arch.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            ["ses_beta", "ses_alpha", "ses_untitled"]
        );

        // 5. Sort order invalidation.
        session_actions::set_sort_by(&mut s, SessionSort::Name, &mut tx);
        let (by_name, _) = rows(&s);
        assert!(!Rc::ptr_eq(&all_arch, &by_name));
        assert_eq!(
            by_name.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            ["ses_alpha", "ses_beta", "ses_untitled"]
        );

        // 6. Include subsessions / include main / favorites_only invalidations.
        session_actions::set_sort_by(&mut s, SessionSort::Activity, &mut tx);
        session_actions::toggle_include_subsessions(&mut s, &mut tx);
        let (with_sub, _) = rows(&s);
        assert!(!Rc::ptr_eq(&by_name, &with_sub));
        assert!(with_sub.iter().any(|r| r.id == "ses_child"));

        session_actions::toggle_include_main_sessions(&mut s, &mut tx);
        let (sub_only, _) = rows(&s);
        assert!(!Rc::ptr_eq(&with_sub, &sub_only));
        assert_eq!(
            sub_only.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            ["ses_child"]
        );
        session_actions::toggle_include_main_sessions(&mut s, &mut tx);

        session_actions::seed_favorites_for_test(&mut s, &["ses_alpha"]);
        session_actions::toggle_favorites_only(&mut s, &mut tx);
        let (favs_only, _) = rows(&s);
        assert!(!Rc::ptr_eq(&sub_only, &favs_only));
        assert_eq!(
            favs_only.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            ["ses_alpha"]
        );
        session_actions::toggle_favorites_only(&mut s, &mut tx);

        // 7. `meta_version` invalidation (`record_session_meta` changes activity ordering).
        let (before_meta, _) = rows(&s);
        backend.client.record_session_meta(
            &project.id,
            [("ses_untitled".to_owned(), "/repo".to_owned(), 999)],
        );
        let (after_meta, _) = rows(&s);
        assert!(!Rc::ptr_eq(&before_meta, &after_meta));
        assert_eq!(
            after_meta[1].id, "ses_untitled",
            "updated timestamp from record_session_meta must re-order rows"
        );

        // 8. Locale change invalidation (`Sans titre` matches in French, not in English).
        s.screen
            .launcher_mut()
            .unwrap()
            .search_results
            .invalidate_catalogue();
        s.screen.launcher_mut().unwrap().search = TextEdit::new("Sans titre");
        let (fr_match, _) = rows(&s);
        assert_eq!(
            fr_match.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            ["ses_untitled"]
        );
        strings::with_locale("en", || {
            let (en_match, _) = rows(&s);
            assert!(!Rc::ptr_eq(&fr_match, &en_match));
            assert!(en_match.is_empty());
        });
    });
}

#[test]
fn projection_cache_invalidates_on_pending_forget_confirmed_absent_selection_rename_and_tab_switch()
{
    let mut s = ready_project_state();
    let project = s.screen.launcher().unwrap().project.clone().unwrap();
    let backend = test_backend(&project.id, "ses_main");
    backend.client.record_session_children(
        &project.id,
        [ChildSession {
            id: "ses_child".into(),
            title: "Child Before".into(),
            parent_id: "ses_main".into(),
            updated: 10,
        }],
    );
    backend
        .client
        .set_session_archived_flag(&project.id, "ses_arch", true);
    backend
        .client
        .set_session_archived_flag(&project.id, "ses_arch_b", true);
    let _ = workspace::bound(&mut s, &backend);
    {
        let l = s.screen.launcher_mut().unwrap();
        l.connection = Some(backend.clone());
        l.sessions = vec![
            Session {
                id: "ses_main".into(),
                title: "Main".into(),
            },
            Session {
                id: "ses_arch".into(),
                title: "Archived A".into(),
            },
            Session {
                id: "ses_arch_b".into(),
                title: "Archived B".into(),
            },
        ];
    }

    let rows = |s: &crate::State| visible_rows_with_options(s, s.screen.launcher().unwrap(), &[]);

    // 1. Child rename invalidates cache (`children_version`).
    session_actions::toggle_expanded(&mut s, "ses_main".into());
    let (before_rename, _) = rows(&s);
    assert_eq!(before_rename[1].title, "Child Before");
    backend
        .client
        .rename_session_node(&project.id, "ses_child", "Child After");
    let (after_rename, _) = rows(&s);
    assert!(!Rc::ptr_eq(&before_rename, &after_rename));
    assert_eq!(after_rename[1].title, "Child After");

    // 2. `selected_id` invalidation: selecting an archived session surfaces it immediately.
    let mut arch_backend = backend.clone();
    arch_backend.session = "ses_arch".into();
    let _ = workspace::bound(&mut s, &arch_backend);
    let (after_select, _) = rows(&s);
    assert!(!Rc::ptr_eq(&after_rename, &after_select));
    assert!(after_select.iter().any(|r| r.id == "ses_arch"));

    // Restore selection to `ses_main`.
    let _ = workspace::bound(&mut s, &backend);
    let (back_to_main, _) = rows(&s);
    assert!(!back_to_main.iter().any(|r| r.id == "ses_arch"));

    // 3. `forget_pending_request` invalidates cache when removing a pending permission.
    let mut agent = ready_agent(&s, &project.id, "ses_main");
    agent.permissions.push(Permission {
        tool: None,
        diff: None,
        id: "perm-arch".into(),
        session_id: "ses_arch".into(),
        action: "bash".into(),
        resources: vec![],
        message: String::new(),
        supported: true,
        save: vec!["*".into()],
        can_save: true,
        detail: None,
        review_v2: false,
    });
    s.agent = Some(agent);
    let (with_perm, _) = rows(&s);
    assert!(
        with_perm.iter().any(|r| r.id == "ses_arch"),
        "pending permission keeps archived session live"
    );
    s.agent
        .as_mut()
        .unwrap()
        .resolve_external_request(false, "perm-arch");
    let (after_forget, _) = rows(&s);
    assert!(
        !Rc::ptr_eq(&with_perm, &after_forget),
        "forget_pending_request must invalidate ProjectionKey.agent_rev"
    );
    assert!(!after_forget.iter().any(|r| r.id == "ses_arch"));
    s.agent = None;

    // 4. `ConfirmedAbsent` invalidates cache by bumping `status_version`.
    workspace::fixture_session_marker(
        &mut s,
        "ses_arch",
        None,
        workspace::SessionRowStatus::Working,
    );
    let (with_working, _) = rows(&s);
    assert!(with_working.iter().any(|r| r.id == "ses_arch"));
    workspace::fixture_confirm_session_absent(&mut s, "ses_arch");
    let (after_absent, _) = rows(&s);
    assert!(
        !Rc::ptr_eq(&with_working, &after_absent),
        "ConfirmedAbsent must bump status_version and invalidate projection cache"
    );
    assert!(!after_absent.iter().any(|r| r.id == "ses_arch"));

    // 5. Switching between two workspace tabs open on the SAME project on the SAME connection
    //    must never collide in `ProjectionCache`, even when both tabs have identical
    //    `status_version`, `scope`, `catalogue_hash`, and `selected_id`.
    let mut tx = Tx::default();
    let sessions_copy = s.screen.launcher().unwrap().sessions.clone();
    // Tab 0: mark `ses_arch` working.
    workspace::fixture_session_marker(
        &mut s,
        "ses_arch",
        None,
        workspace::SessionRowStatus::Working,
    );
    let tab0_status_v = workspace::session_status_version(&s);

    // Create Tab 1 on the exact same project/connection/sessions and bump its status_version to
    // match Tab 0 while marking a DIFFERENT archived session (`ses_arch_b`) working.
    workspace::new_tab(&mut s, &mut tx);
    workspace::opened(&mut s, &project);
    let _ = workspace::bound(&mut s, &backend);
    {
        let l = s.screen.launcher_mut().unwrap();
        l.connection = Some(backend.clone());
        l.project = Some(project.clone());
        l.sessions = sessions_copy;
    }
    let mut pad = 0usize;
    while workspace::session_status_version(&s) + 1 < tab0_status_v {
        workspace::fixture_session_marker(
            &mut s,
            &format!("ses_pad_{pad}"),
            None,
            workspace::SessionRowStatus::Working,
        );
        pad += 1;
    }
    workspace::fixture_session_marker(
        &mut s,
        "ses_arch_b",
        None,
        workspace::SessionRowStatus::Working,
    );
    assert_eq!(
        workspace::session_status_version(&s),
        tab0_status_v,
        "both tabs share the exact same status_version to exercise tab-key disambiguation"
    );

    let (tab1_rows, _) = rows(&s);
    assert!(tab1_rows.iter().any(|r| r.id == "ses_arch_b"));
    assert!(!tab1_rows.iter().any(|r| r.id == "ses_arch"));

    workspace::select_index(&mut s, 0, &mut tx);
    let (tab0_rows, _) = rows(&s);
    assert!(
        !Rc::ptr_eq(&tab1_rows, &tab0_rows),
        "switching between two tabs on the same project must invalidate ProjectionCache"
    );
    assert!(tab0_rows.iter().any(|r| r.id == "ses_arch"));
    assert!(!tab0_rows.iter().any(|r| r.id == "ses_arch_b"));
}

#[test]
fn rows_mark_read_short_circuits_when_tree_has_no_clearable_badges() {
    let mut state = ready_project_state();
    let project = state.screen.launcher().unwrap().project.clone().unwrap();
    let backend = test_backend(&project.id, "session");
    backend.replace_session_children(
        &project,
        [ChildSession {
            id: "child-clean".into(),
            title: "Clean Child".into(),
            parent_id: "session".into(),
            updated: 1,
        }],
    );
    state.screen.launcher_mut().unwrap().connection = Some(backend);

    // 1. No clearable badges anywhere (`any_clearable == false`): right-click on parent expander
    //    must NOT open an actionable `mark-read` popup (or keeps it disabled).
    let mut rt = Runtime::new(state, english, (1280.0, 800.0), Env::new(true, 1.0));
    settle(&mut rt);
    let (x, y) = rt.find("session-expand-session").unwrap();
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    settle(&mut rt);
    assert!(
        rt.popup_menu().is_none() || rt.resolve_popup(Some("mark-read")).is_err(),
        "mark-read must be disabled when no clearable badges exist"
    );
    let _ = rt.resolve_popup(None);
    settle(&mut rt);

    // 2. Unrelated sibling root (`second`) has an Idle badge (`any_clearable == true`), while
    //    `session` and its descendants have none: `session` expander must still short-circuit.
    rt.update(|s, _| {
        workspace::fixture_session_marker(s, "second", None, workspace::SessionRowStatus::Idle);
    });
    settle(&mut rt);
    assert!(workspace::active_has_clearable_badges(&rt.state));
    let (x, y) = rt.find("session-expand-session").unwrap();
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    settle(&mut rt);
    assert!(
        rt.popup_menu().is_none() || rt.resolve_popup(Some("mark-read")).is_err(),
        "mark-read must stay disabled when only an unrelated sibling has a clearable badge"
    );
    let _ = rt.resolve_popup(None);
    settle(&mut rt);

    // 3. Marking `child-clean` Idle enables `mark-read` on `session` and clears it on invoke.
    rt.update(|s, _| {
        workspace::fixture_session_marker(
            s,
            "child-clean",
            Some("session"),
            workspace::SessionRowStatus::Idle,
        );
    });
    settle(&mut rt);
    assert_eq!(
        workspace::session_badge_state(&rt.state, "child-clean"),
        Some(workspace::SessionRowStatus::Idle)
    );
    let (x, y) = rt.find("session-expand-session").unwrap();
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    settle(&mut rt);
    assert!(rt.popup_menu().is_some());
    rt.resolve_popup(Some("mark-read")).unwrap();
    settle(&mut rt);
    assert_eq!(
        workspace::session_badge_state(&rt.state, "child-clean"),
        None
    );
    assert_eq!(
        workspace::session_badge_state(&rt.state, "second"),
        Some(workspace::SessionRowStatus::Idle),
        "unrelated sibling badge must remain untouched"
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn selecting_a_working_child_keeps_its_subtree_under_the_parent() {
    let mut s = ready_project_state();
    let l = s.screen.launcher_mut().unwrap();
    let project = l.project.as_ref().unwrap();
    let backend = test_backend(&project.id, "worker");
    backend.replace_session_children(
        project,
        [("worker", "session"), ("step", "worker")].map(|(id, parent)| ChildSession {
            id: id.into(),
            title: id.into(),
            parent_id: parent.into(),
            updated: 1,
        }),
    );
    l.connection = Some(backend.clone());
    l.sessions.truncate(1);
    l.bump_sessions_revision();
    for (id, parent) in [
        ("session", None),
        ("worker", Some("session")),
        ("step", Some("worker")),
    ] {
        workspace::fixture_session_marker(&mut s, id, parent, workspace::SessionRowStatus::Working);
    }
    session_actions::toggle_expanded(&mut s, "session".into());
    session_actions::toggle_expanded(&mut s, "worker".into());
    crate::launcher::bind_for_test(
        &mut s,
        backend.clone(),
        "Selected worker".into(),
        None,
        "root",
        &mut Tx::default(),
    );
    let l = s.screen.launcher().unwrap();
    assert_eq!(l.sessions.len(), 1);
    let (rows, _) = visible_rows_with_options(&s, l, &[]);
    assert_eq!(
        rows.iter()
            .map(|r| (r.id.as_str(), r.depth))
            .collect::<Vec<_>>(),
        [("session", 0), ("worker", 1), ("step", 2)]
    );
    assert_eq!(rows[1].title, "Selected worker");
    let revision = l.sessions_revision;
    crate::launcher::bind_for_test(
        &mut s,
        backend,
        "Renamed worker".into(),
        None,
        "root",
        &mut Tx::default(),
    );
    let l = s.screen.launcher().unwrap();
    assert_eq!(l.sessions_revision, revision);
    let (renamed, _) = visible_rows_with_options(&s, l, &[]);
    assert_eq!(renamed[1].title, "Renamed worker");
    session_actions::toggle_expanded(&mut s, "session".into());
    let (collapsed, _) = visible_rows_with_options(&s, s.screen.launcher().unwrap(), &[]);
    assert_eq!(collapsed.len(), 1);
    assert_eq!(collapsed[0].id, "session");
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn bind_title_update_bumps_sessions_revision_and_invalidates_projection_cache() {
    let mut s = ready_project_state();
    let project = s.screen.launcher().unwrap().project.clone().unwrap();
    let backend_root = test_backend(&project.id, "ses_root");
    let backend_linked = test_backend(&project.id, "ses_linked");
    {
        let l = s.screen.launcher_mut().unwrap();
        l.connection = Some(backend_root.clone());
        l.sessions = vec![Session {
            id: "ses_root".into(),
            title: "Root Old".into(),
        }];
        l.linked.rows = vec![Session {
            id: "ses_linked".into(),
            title: "Linked Old".into(),
        }];
        l.bump_sessions_revision();
    }

    let rows = |s: &crate::State| visible_rows_with_options(s, s.screen.launcher().unwrap(), &[]);
    let mut tx = Tx::default();

    // 1. Bind `ses_root` once so `selected_id` and `active_chat_id` stay unchanged on re-bind.
    crate::launcher::bind_for_test(
        &mut s,
        backend_root.clone(),
        "Root Old".into(),
        None,
        "root",
        &mut tx,
    );
    let (before_root, _) = rows(&s);
    assert_eq!(
        before_root
            .iter()
            .find(|r| r.id == "ses_root")
            .unwrap()
            .title,
        "Root Old"
    );
    let rev_before_root = s.screen.launcher().unwrap().sessions_revision;

    crate::launcher::bind_for_test(
        &mut s,
        backend_root,
        "Root New".into(),
        None,
        "root",
        &mut tx,
    );
    assert!(
        s.screen.launcher().unwrap().sessions_revision > rev_before_root,
        "bind updating a session title in l.sessions must bump sessions_revision"
    );
    let (after_root, _) = rows(&s);
    assert!(
        !Rc::ptr_eq(&before_root, &after_root),
        "bind title change in l.sessions must invalidate ProjectionCache"
    );
    assert_eq!(
        after_root
            .iter()
            .find(|r| r.id == "ses_root")
            .unwrap()
            .title,
        "Root New"
    );

    // 2. Same check for a linked worktree session in `l.linked.rows`.
    crate::launcher::bind_for_test(
        &mut s,
        backend_linked.clone(),
        "Linked Old".into(),
        None,
        "wt",
        &mut tx,
    );
    let (before_linked, _) = rows(&s);
    assert_eq!(
        before_linked
            .iter()
            .find(|r| r.id == "ses_linked")
            .unwrap()
            .title,
        "Linked Old"
    );
    let rev_before_linked = s.screen.launcher().unwrap().sessions_revision;

    crate::launcher::bind_for_test(
        &mut s,
        backend_linked.clone(),
        "Linked New".into(),
        None,
        "wt",
        &mut tx,
    );
    let rev_after_linked = s.screen.launcher().unwrap().sessions_revision;
    assert!(
        rev_after_linked > rev_before_linked,
        "bind updating a session title in l.linked.rows must bump sessions_revision"
    );
    let (after_linked, _) = rows(&s);
    assert!(
        !Rc::ptr_eq(&before_linked, &after_linked),
        "bind title change in l.linked.rows must invalidate ProjectionCache"
    );
    assert_eq!(
        after_linked
            .iter()
            .find(|r| r.id == "ses_linked")
            .unwrap()
            .title,
        "Linked New"
    );

    // Re-binding with an unchanged title must not spuriously bump `sessions_revision`.
    crate::launcher::bind_for_test(
        &mut s,
        backend_linked,
        "Linked New".into(),
        None,
        "wt",
        &mut tx,
    );
    assert_eq!(
        s.screen.launcher().unwrap().sessions_revision,
        rev_after_linked
    );
}

#[test]
fn title_search_ignores_latin_accents_only() {
    let mut s = ready_project_state();
    let project = s.screen.launcher().unwrap().project.clone().unwrap();
    let l = s.screen.launcher_mut().unwrap();
    l.connection = Some(test_backend(&project.id, "ses_accent"));
    l.show_search = true;
    l.sessions = [
        ("ses_accent", "Réunion — élève"),
        ("ses_dash", "Reunion — eleve"),
        // U+0958, a letter of its own although Unicode takes it apart into U+0915 and a dot.
        ("ses_letter", "\u{958}"),
    ]
    .map(|(id, title)| Session {
        id: id.into(),
        title: title.into(),
    })
    .into();
    let ids = |s: &crate::State| {
        visible_rows_with_options(s, s.screen.launcher().unwrap(), &[])
            .0
            .iter()
            .map(|row| row.id.clone())
            .collect::<Vec<_>>()
    };

    strings::with_locale("en", || {
        s.screen.launcher_mut().unwrap().search = TextEdit::new("\u{915}");
        assert!(ids(&s).is_empty());
        s.screen.launcher_mut().unwrap().search = TextEdit::new("reunion");
        assert_eq!(ids(&s), ["ses_accent", "ses_dash"]);
        // OpenCode returned nothing: only the title it could not fold is still listed.
        crate::launcher::search::receive_fixture_with_title_pass(&mut s, vec![], true);
        assert_eq!(ids(&s), ["ses_accent"]);
    });
}

#[test]
fn projection_cache_invalidates_on_sort_and_created_meta_when_search_closed() {
    let mut s = ready_project_state();
    let project = s.screen.launcher().unwrap().project.clone().unwrap();
    let backend = test_backend(&project.id, "ses_a");
    backend.client.record_session_meta_with_times(
        &project.id,
        [
            ("ses_a".to_owned(), "/repo".to_owned(), 200, 10),
            ("ses_b".to_owned(), "/repo".to_owned(), 100, 20),
        ],
    );
    {
        let l = s.screen.launcher_mut().unwrap();
        l.connection = Some(backend.clone());
        l.show_search = false;
        l.sessions = vec![
            Session {
                id: "ses_a".into(),
                title: "Alpha".into(),
            },
            Session {
                id: "ses_b".into(),
                title: "Beta".into(),
            },
        ];
    }
    let rows = |s: &crate::State| visible_rows_with_options(s, s.screen.launcher().unwrap(), &[]);
    let (activity, _) = rows(&s);
    assert_eq!(
        activity.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
        ["ses_a", "ses_b"]
    );
    let (activity_hit, _) = rows(&s);
    assert!(Rc::ptr_eq(&activity, &activity_hit));

    let mut tx = Tx::default();
    session_actions::set_sort_by(&mut s, SessionSort::Created, &mut tx);
    let (created, _) = rows(&s);
    assert!(!Rc::ptr_eq(&activity, &created));
    assert_eq!(
        created.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
        ["ses_b", "ses_a"]
    );

    backend.client.record_session_meta_with_times(
        &project.id,
        [("ses_a".to_owned(), "/repo".to_owned(), 200, 30)],
    );
    let (updated_created, _) = rows(&s);
    assert!(!Rc::ptr_eq(&created, &updated_created));
    assert_eq!(
        updated_created
            .iter()
            .map(|r| r.id.as_str())
            .collect::<Vec<_>>(),
        ["ses_a", "ses_b"]
    );
}
