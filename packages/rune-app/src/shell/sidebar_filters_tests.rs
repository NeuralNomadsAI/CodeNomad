use super::sidebar::visible_session_ids;
use crate::{
    State,
    backend::Backend,
    catalog::{Project, Session},
    gallery::shell::fixture,
    git, init,
    shell::session_actions::{self, ArchiveFilter, SessionSort},
    strings, workspace,
};
use codenomad_client::{
    git::{Repository, Worktree, Worktrees},
    http::ChildSession,
};
use rune::{Cx, El, Env, Key, KeyEvent, Mods, Runtime, edit::TextEdit};

fn french(s: &State, cx: &mut Cx<State>) -> El {
    strings::with_locale("fr", || crate::view(s, cx))
}

fn settle(rt: &mut Runtime<State>) {
    for _ in 0..16 {
        rt.frame(1.0 / 60.0);
    }
}

fn click(rt: &mut Runtime<State>, key: &str) {
    let (x, y) = rt
        .find(key)
        .unwrap_or_else(|| panic!("missing clickable element `{key}`"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(rt);
}

fn choose_option(rt: &mut Runtime<State>, label: &str) {
    let opt = rt
        .elements()
        .into_iter()
        .find(|el| el.role == "option" && el.label.as_deref() == Some(label))
        .unwrap_or_else(|| panic!("missing select option `{label}`"));
    let x = opt.rect[0] + opt.rect[2] * 0.5;
    let y = opt.rect[1] + opt.rect[3] * 0.5;
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(rt);
}

fn press(rt: &mut Runtime<State>, key: Key) {
    rt.key(KeyEvent {
        key,
        mods: Mods::default(),
    });
    settle(rt);
}

fn filter_fixture() -> (State, Backend, Project) {
    let mut s = init();
    fixture(&mut s);
    let mut project = s.screen.launcher().unwrap().project.clone().unwrap();
    project.path = "D:/repo".into();
    s.screen.launcher_mut().unwrap().project = Some(project.clone());

    let backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    let mut active_backend = backend.clone();
    active_backend.workspace = project.id.clone();
    active_backend.session = "ses_zulu".into();

    let mut ui = workspace::Ui::new();
    ui.mark_ready();
    s.workspace = Some(ui);
    workspace::opened(&mut s, &project);
    let _ = workspace::bound(&mut s, &active_backend);

    // Seed git owner + worktrees inventory (root + two linked worktrees, one with serviceDirectory).
    git::connected(&mut s, &active_backend);
    git::fixture_inventory(
        &mut s,
        Worktrees {
            repository: Repository::Git,
            default_directory: None,
            non_removable: Default::default(),
            trees: vec![
                Worktree {
                    slug: "root".into(),
                    label: None,
                    directory: "D:/repo".into(),
                    service_directory: None,
                    branch: Some("main".into()),
                    head: None,
                    missing: false,
                },
                Worktree {
                    slug: "alpha-wt".into(),
                    label: Some("Alpha UI".into()),
                    directory: "D:/repo/.wt/alpha".into(),
                    service_directory: Some("/mnt/d/repo/.wt/alpha".into()),
                    branch: Some("feat/alpha".into()),
                    head: None,
                    missing: false,
                },
                Worktree {
                    slug: "zeta-wt".into(),
                    label: None,
                    directory: "D:/repo/.wt/zeta".into(),
                    service_directory: None,
                    branch: Some("feat/zeta".into()),
                    head: None,
                    missing: false,
                },
            ],
        },
    );

    // Record metadata (directory + updated timestamps) for roots and subsessions.
    backend.client.record_session_meta(
        &project.id,
        [
            ("ses_zulu".to_owned(), "D:/repo".to_owned(), 300),
            ("ses_bravo".to_owned(), "D:/repo/.wt/zeta".to_owned(), 200),
            (
                "ses_alpha".to_owned(),
                "/mnt/d/repo/.wt/alpha".to_owned(),
                200,
            ),
            ("ses_arch".to_owned(), "D:/repo/.wt/alpha".to_owned(), 500),
            ("ses_child_a".to_owned(), "D:/repo".to_owned(), 400),
            (
                "ses_child_b".to_owned(),
                "D:/repo/.wt/alpha".to_owned(),
                250,
            ),
        ],
    );
    backend
        .client
        .set_session_archived_flag(&project.id, "ses_arch", true);
    backend.client.record_session_children(
        &project.id,
        [
            ChildSession {
                id: "ses_child_a".into(),
                title: "Revue enfant alpha".into(),
                parent_id: "ses_zulu".into(),
                updated: 400,
            },
            ChildSession {
                id: "ses_child_b".into(),
                title: "Diagnostic enfant favori".into(),
                parent_id: "ses_alpha".into(),
                updated: 250,
            },
        ],
    );

    {
        let l = s.screen.launcher_mut().unwrap();
        l.connection = Some(backend.clone());
        l.sessions = vec![
            Session {
                id: "ses_zulu".into(),
                title: "Zulu task".into(),
            },
            Session {
                id: "ses_bravo".into(),
                title: "Bravo task".into(),
            },
            Session {
                id: "ses_alpha".into(),
                title: "Alpha task".into(),
            },
            Session {
                id: "ses_arch".into(),
                title: "Archived alpha".into(),
            },
        ];
    }

    session_actions::seed_favorites_for_test(&mut s, &["ses_bravo", "ses_child_b"]);
    (s, backend, project)
}

#[test]
fn sh49_sort_modes_match_legacy_activity_name_and_worktree_rules() {
    let (s, _, _) = filter_fixture();
    let mut rt = Runtime::new(s, french, (1280.0, 900.0), Env::new(true, 1.0));
    settle(&mut rt);

    // Open filter bar -> defaults: sort=Activity, worktree=All, archive=Active, main=true, sub=false.
    click(&mut rt, "session-search-toggle");
    assert!(rt.find("session-sort-filter-trigger").is_some());
    assert!(rt.find("session-worktree-filter-trigger").is_some());
    assert!(rt.find("session-archive-filter-trigger").is_some());
    assert!(rt.find("session-filter-main").is_some());
    assert!(rt.find("session-filter-subsessions").is_some());
    assert!(rt.find("session-filter-favorites-only").is_some());
    assert!(rt.find("session-filter-reset").is_some());

    // 1. Activity sort: favorites prioritized first (`ses_bravo`), then updated desc (`ses_zulu` 300 > `ses_alpha` 200).
    assert_eq!(
        visible_session_ids(&rt.state),
        vec!["ses_bravo", "ses_zulu", "ses_alpha"]
    );

    // Equal updated tie-break: without favorite priority on `ses_bravo`, `ses_bravo` ("ses_bravo") > `ses_alpha` ("ses_alpha") desc.
    rt.update(|s, _| session_actions::seed_favorites_for_test(s, &[]));
    settle(&mut rt);
    assert_eq!(
        visible_session_ids(&rt.state),
        vec!["ses_zulu", "ses_bravo", "ses_alpha"]
    );

    // Restore favorites for Name/Worktree tests (Legacy does NOT pin favorites above non-favorites in Name/Worktree sorts).
    rt.update(|s, _| session_actions::seed_favorites_for_test(s, &["ses_bravo", "ses_child_b"]));
    settle(&mut rt);

    // 2. Name sort ("Nom"): Alpha task < Bravo task < Zulu task.
    click(&mut rt, "session-sort-filter-trigger");
    choose_option(&mut rt, "Nom");
    assert_eq!(
        visible_session_ids(&rt.state),
        vec!["ses_alpha", "ses_bravo", "ses_zulu"]
    );

    // Accented titles follow ICU/Intl locale collation ("Étude" sorts before "Zulu", never after).
    rt.update(|s, _| {
        s.screen.launcher_mut().unwrap().sessions.push(Session {
            id: "ses_etude".into(),
            title: "Étude critique".into(),
        });
    });
    settle(&mut rt);
    assert_eq!(
        visible_session_ids(&rt.state),
        vec!["ses_alpha", "ses_bravo", "ses_etude", "ses_zulu"],
        "accented title `Étude critique` must collate before `Zulu task`"
    );
    rt.update(|s, _| {
        s.screen
            .launcher_mut()
            .unwrap()
            .sessions
            .retain(|row| row.id != "ses_etude");
    });
    settle(&mut rt);

    // 3. Worktree sort ("Worktree"): "Alpha UI" < "Espace de travail" (root) < "zeta-wt".
    click(&mut rt, "session-sort-filter-trigger");
    choose_option(&mut rt, "Worktree");
    assert_eq!(
        visible_session_ids(&rt.state),
        vec!["ses_alpha", "ses_zulu", "ses_bravo"]
    );
}

#[test]
fn sh49_worktree_filter_matches_root_service_directory_and_falls_back_when_stale() {
    let (s, _, _) = filter_fixture();
    let mut rt = Runtime::new(s, french, (1280.0, 900.0), Env::new(true, 1.0));
    settle(&mut rt);

    click(&mut rt, "session-search-toggle");

    // Filter to linked worktree "Alpha UI" (matches session recorded with its serviceDirectory).
    click(&mut rt, "session-worktree-filter-trigger");
    choose_option(&mut rt, "Alpha UI");
    assert_eq!(visible_session_ids(&rt.state), vec!["ses_alpha"]);

    // Including archived sessions in "Alpha UI" reveals `ses_arch` too.
    click(&mut rt, "session-archive-filter-trigger");
    choose_option(&mut rt, "Toutes les sessions");
    assert_eq!(
        visible_session_ids(&rt.state),
        vec!["ses_arch", "ses_alpha"]
    );

    // Filter to root worktree ("Espace de travail").
    click(&mut rt, "session-worktree-filter-trigger");
    choose_option(&mut rt, "Espace de travail");
    assert_eq!(visible_session_ids(&rt.state), vec!["ses_zulu"]);

    // If the worktree disappears from inventory, stale filter falls back to all worktrees.
    rt.update(|s, _| {
        git::fixture_inventory(
            s,
            Worktrees {
                repository: Repository::Git,
                default_directory: None,
                non_removable: Default::default(),
                trees: vec![Worktree {
                    slug: "zeta-wt".into(),
                    label: None,
                    directory: "D:/repo/.wt/zeta".into(),
                    service_directory: None,
                    branch: Some("feat/zeta".into()),
                    head: None,
                    missing: false,
                }],
            },
        );
    });
    settle(&mut rt);
    assert_eq!(
        visible_session_ids(&rt.state).len(),
        4,
        "stale worktree filter must fall back cleanly to all worktrees"
    );
}

#[test]
fn sh49_scope_checkboxes_hidden_matches_favorites_only_and_reset() {
    let (s, _, _) = filter_fixture();
    let mut rt = Runtime::new(s, french, (1280.0, 900.0), Env::new(true, 1.0));
    settle(&mut rt);

    click(&mut rt, "session-search-toggle");

    // 1. Default scope: main sessions only (no subsessions).
    assert_eq!(
        visible_session_ids(&rt.state),
        vec!["ses_bravo", "ses_zulu", "ses_alpha"]
    );

    // 2. Searching a subsession while `Sous-sessions` is off hides the match and offers "Afficher 1 résultat masqué".
    rt.update(|s, _| {
        s.screen.launcher_mut().unwrap().search = TextEdit::new("Revue enfant");
    });
    settle(&mut rt);
    assert!(visible_session_ids(&rt.state).is_empty());
    assert!(
        rt.find("session-filter-show-hidden").is_some(),
        "searching hidden subsession must show reveal-hidden button"
    );
    click(&mut rt, "session-filter-show-hidden");
    assert_eq!(visible_session_ids(&rt.state), vec!["ses_child_a"]);
    assert!(session_actions::include_main_sessions(&rt.state));
    assert!(session_actions::include_subsessions(&rt.state));

    // Clear query, uncheck `Sessions principales` -> only subsessions remain (flat leaf rows, no expanders).
    rt.update(|s, _| {
        s.screen.launcher_mut().unwrap().search = TextEdit::new("");
    });
    settle(&mut rt);
    click(&mut rt, "session-filter-main");
    assert_eq!(
        visible_session_ids(&rt.state),
        vec!["ses_child_b", "ses_child_a"],
        "favorite subsession `ses_child_b` ranks ahead of `ses_child_a` in Activity sort"
    );
    assert!(rt.find("session-expand-ses_zulu").is_none());

    // 3. Re-check `Sessions principales`, uncheck `Sous-sessions`, then toggle `Favoris uniquement`:
    //    turning on Favorites only must auto-enable `Sous-sessions` (Legacy `session-list.tsx:1234`)
    //    so both favorited root (`ses_bravo`) and favorited subsession (`ses_child_b`) appear.
    click(&mut rt, "session-filter-main");
    click(&mut rt, "session-filter-subsessions");
    assert!(!session_actions::include_subsessions(&rt.state));
    click(&mut rt, "session-filter-favorites-only");
    assert!(session_actions::favorites_only(&rt.state));
    assert!(session_actions::include_subsessions(&rt.state));
    assert_eq!(
        visible_session_ids(&rt.state),
        vec!["ses_child_b", "ses_bravo"]
    );

    // Narrowing to a worktree with no favorites renders the localized empty favorites notice.
    click(&mut rt, "session-worktree-filter-trigger");
    choose_option(&mut rt, "Espace de travail");
    rt.update(|s, _| crate::launcher::search::receive_fixture(s, vec![]));
    settle(&mut rt);
    assert!(visible_session_ids(&rt.state).is_empty());
    assert!(
        rt.find("sessions-favorites-empty").is_some(),
        "empty favorites filter must display sessionList.favorite.empty notice"
    );

    // 4. Select a matching row after broadening, then click `Réinitialiser`:
    //    every filter, sort, query, scope checkbox, favorites-only and selection resets to default.
    click(&mut rt, "session-worktree-filter-trigger");
    choose_option(&mut rt, "Tous les worktrees");
    click(&mut rt, "session-sort-filter-trigger");
    choose_option(&mut rt, "Nom");
    click(&mut rt, "session-archive-filter-trigger");
    choose_option(&mut rt, "Toutes les sessions");
    rt.update(|s, _| {
        s.screen.launcher_mut().unwrap().search = TextEdit::new("bravo");
    });
    settle(&mut rt);
    click(&mut rt, "session-select-ses_bravo");
    assert!(session_actions::is_selected(&rt.state, "ses_bravo"));

    click(&mut rt, "session-filter-reset");
    assert_eq!(rt.state.screen.launcher().unwrap().search.text, "");
    assert_eq!(session_actions::sort_by(&rt.state), SessionSort::Activity);
    assert_eq!(session_actions::worktree_filter(&rt.state), "");
    assert_eq!(
        session_actions::archive_filter(&rt.state),
        ArchiveFilter::Active
    );
    assert!(session_actions::include_main_sessions(&rt.state));
    assert!(!session_actions::include_subsessions(&rt.state));
    assert!(!session_actions::favorites_only(&rt.state));
    assert!(!session_actions::is_selected(&rt.state, "ses_bravo"));
    assert_eq!(
        visible_session_ids(&rt.state),
        vec!["ses_bravo", "ses_zulu", "ses_alpha"]
    );

    // 5. Closing the filter bar restores normal tree mode with expanders intact.
    click(&mut rt, "session-search-toggle");
    assert!(rt.find("session-sort-filter-trigger").is_none());
    assert!(
        rt.find("session-expand-ses_zulu").is_some(),
        "closed sidebar must preserve tree expander for parents with children"
    );
}

#[test]
fn archive_picker_escape_preserves_other_filters_and_keyboard_changes_the_archive_scope() {
    let (mut s, backend, project) = filter_fixture();
    backend
        .client
        .set_session_archived_flag(&project.id, "ses_child_b", true);
    s.shell.touch_override = true;
    let mut rt = Runtime::new(s, french, (390.0, 800.0), Env::new(true, 1.0));
    settle(&mut rt);
    click(&mut rt, "sessions-panel-toggle");
    click(&mut rt, "session-search-toggle");
    click(&mut rt, "session-worktree-filter-trigger");
    choose_option(&mut rt, "Alpha UI");
    click(&mut rt, "session-filter-favorites-only");
    click(&mut rt, "session-filter-main");
    rt.update(|s, _| {
        s.screen.launcher_mut().unwrap().search = TextEdit::new(" enfant ");
    });
    settle(&mut rt);
    assert!(visible_session_ids(&rt.state).is_empty());

    click(&mut rt, "session-archive-filter-trigger");
    let label = Some("Filtrer les sessions par archivage");
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.role == "listbox" && e.label.as_deref() == label)
    );
    press(&mut rt, Key::Escape);
    assert!(
        rt.elements()
            .iter()
            .any(|e| { e.focused && e.role == "combobox" && e.label.as_deref() == label })
    );
    assert!(rt.state.shell.floating_sessions().is_some());
    assert_eq!(
        session_actions::archive_filter(&rt.state),
        ArchiveFilter::Active
    );
    assert_eq!(rt.state.screen.launcher().unwrap().search.text, " enfant ");

    press(&mut rt, Key::Down);
    assert_eq!(
        session_actions::archive_filter(&rt.state),
        ArchiveFilter::Archived
    );
    assert_eq!(visible_session_ids(&rt.state), ["ses_child_b"]);
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.label.as_deref() == Some("Archivée"))
    );
    click(&mut rt, "session-select-ses_child_b");
    assert!(session_actions::is_selected(&rt.state, "ses_child_b"));
    click(&mut rt, "session-filter-subsessions");
    assert!(visible_session_ids(&rt.state).is_empty());
    assert!(rt.elements().iter().any(|e| {
        e.role == "button" && e.label.as_deref() == Some("Afficher 1 résultat masqué")
    }));
    click(&mut rt, "session-filter-show-hidden");
    assert_eq!(visible_session_ids(&rt.state), ["ses_child_b"]);
    assert!(!session_actions::is_selected(&rt.state, "ses_child_b"));
    click(&mut rt, "session-filter-reset");
    assert_eq!(
        visible_session_ids(&rt.state),
        ["ses_bravo", "ses_zulu", "ses_alpha"]
    );
}

#[test]
fn server_search_keeps_literal_id_matches_and_excludes_wildcard_overmatches_from_selection() {
    let (mut s, _, _) = filter_fixture();
    let l = s.screen.launcher_mut().unwrap();
    l.show_search = true;
    l.search = TextEdit::new("ses_al");
    let result = |id: &str, title: &str| codenomad_client::catalog::Member {
        session: Session {
            id: id.into(),
            title: title.into(),
        },
        directory: "/mnt/d/repo/.wt/alpha".into(),
        parent: None,
        updated: 500,
        created: 500,
        archived: false,
        interrupted_idle: None,
    };
    crate::launcher::search::receive_fixture(
        &mut s,
        vec![
            result("unrelated", "ses-al is not a literal match"),
            result("off-page", "Off-page SES_AL match"),
        ],
    );
    assert_eq!(visible_session_ids(&s), ["off-page", "ses_alpha"]);
    let mut rt = Runtime::new(s, french, (1280.0, 900.0), Env::new(true, 1.0));
    settle(&mut rt);
    click(&mut rt, "session-select-all");
    assert!(session_actions::is_selected(&rt.state, "off-page"));
    assert!(session_actions::is_selected(&rt.state, "ses_alpha"));
    assert!(!session_actions::is_selected(&rt.state, "unrelated"));
}

#[test]
fn completed_search_uses_the_server_title_instead_of_a_stale_local_title() {
    let (mut s, _, _) = filter_fixture();
    let l = s.screen.launcher_mut().unwrap();
    l.show_search = true;
    l.search = TextEdit::new("Alpha task");
    assert_eq!(visible_session_ids(&s), ["ses_alpha"]);
    let updated = codenomad_client::catalog::Member {
        session: Session {
            id: "ses_alpha".into(),
            title: "Beta task".into(),
        },
        directory: "/mnt/d/repo/.wt/alpha".into(),
        parent: None,
        updated: 500,
        created: 500,
        archived: false,
        interrupted_idle: None,
    };
    crate::launcher::search::receive_fixture(&mut s, vec![updated.clone()]);
    assert!(visible_session_ids(&s).is_empty());

    s.screen.launcher_mut().unwrap().search = TextEdit::new("Beta task");
    crate::launcher::search::receive_fixture(&mut s, vec![updated]);
    assert_eq!(visible_session_ids(&s), ["ses_alpha"]);
}

#[test]
fn filtering_without_text_includes_off_page_archived_subsessions() {
    let (mut s, _, _) = filter_fixture();
    s.screen.launcher_mut().unwrap().show_search = true;
    crate::launcher::search::receive_fixture(
        &mut s,
        vec![codenomad_client::catalog::Member {
            session: Session {
                id: "off-page-child".into(),
                title: "Older conversation".into(),
            },
            directory: "/mnt/d/repo/.wt/alpha".into(),
            parent: Some("off-page-parent".into()),
            updated: 500,
            created: 500,
            archived: true,
            interrupted_idle: None,
        }],
    );
    let mut rt = Runtime::new(s, french, (1280.0, 900.0), Env::new(true, 1.0));
    settle(&mut rt);
    click(&mut rt, "session-archive-filter-trigger");
    choose_option(&mut rt, "Sessions archivées");
    click(&mut rt, "session-filter-subsessions");
    click(&mut rt, "session-filter-main");
    assert_eq!(visible_session_ids(&rt.state), ["off-page-child"]);

    click(&mut rt, "session-select-off-page-child");
    click(&mut rt, "session-worktree-filter-trigger");
    choose_option(&mut rt, "Alpha UI");
    assert_eq!(visible_session_ids(&rt.state), ["off-page-child"]);
    assert!(session_actions::is_selected(&rt.state, "off-page-child"));
}

#[test]
fn completed_title_pass_excludes_stale_local_titles_while_preserving_id_and_untitled_matches() {
    strings::with_locale("fr", || {
        let (mut s, backend, project) = filter_fixture();
        backend.client.record_session_meta(
            &project.id,
            [("ses_untitled".to_owned(), "D:/repo".to_owned(), 100)],
        );
        {
            let l = s.screen.launcher_mut().unwrap();
            l.show_search = true;
            l.sessions.push(Session {
                id: "ses_untitled".into(),
                title: "   ".into(),
            });
            l.search = TextEdit::new("Alpha task");
        }
        session_actions::toggle_include_subsessions(&mut s, &mut rune::Tx::default());

        // Before the server responds, local fallback shows the cached title.
        assert_eq!(visible_session_ids(&s), ["ses_alpha"]);

        // An ASCII `title_pass` returns `next: None` while keeping `title_pass: true` so the user
        // can still advance to an ID scan (`can_advance == true`). A renamed session absent from
        // the server reply must stop matching its stale local title immediately.
        crate::launcher::search::receive_fixture_with_title_pass(&mut s, vec![], true);
        assert!(crate::launcher::search::Search::can_advance(
            &s,
            s.screen.launcher().unwrap(),
        ));
        assert!(
            visible_session_ids(&s).is_empty(),
            "stale local root title must be excluded once server title_pass completes"
        );

        // Stale local child subsession titles are also excluded once `title_pass` completes.
        s.screen.launcher_mut().unwrap().search = TextEdit::new("Revue enfant alpha");
        assert_eq!(visible_session_ids(&s), ["ses_child_a"]);
        crate::launcher::search::receive_fixture_with_title_pass(&mut s, vec![], true);
        assert!(
            visible_session_ids(&s).is_empty(),
            "stale local child title must be excluded once server title_pass completes"
        );

        // Literal session-ID matching stays active after `title_pass` completes.
        s.screen.launcher_mut().unwrap().search = TextEdit::new("ses_al");
        crate::launcher::search::receive_fixture_with_title_pass(&mut s, vec![], true);
        assert_eq!(visible_session_ids(&s), ["ses_alpha"]);

        // Untitled sessions have empty server titles, so localized fallback (`Sans titre`)
        // remains searchable locally during `title_pass`; once a full scan completes without the
        // session (either after advancing or a direct non-ASCII/full scan), a stale local untitled
        // row absent from `remote_ids` is excluded just like on `dev`.
        s.screen.launcher_mut().unwrap().search = TextEdit::new("Sans titre");
        crate::launcher::search::receive_fixture_with_title_pass(&mut s, vec![], true);
        assert_eq!(visible_session_ids(&s), ["ses_untitled"]);
        crate::launcher::search::advance_fixture_page(
            &mut s,
            vec![],
            Some(codenomad_client::catalog::FilterCursor::fixture_next()),
        );
        assert_eq!(
            visible_session_ids(&s),
            ["ses_untitled"],
            "intermediate full-scan pages keep untitled fallback until full scan finishes"
        );
        crate::launcher::search::advance_fixture_page(&mut s, vec![], None);
        assert!(
            visible_session_ids(&s).is_empty(),
            "stale local untitled row must be excluded once full scan completes"
        );
        // Direct completed full scan (e.g. non-ASCII query skipping title_pass) also excludes stale untitled rows.
        crate::launcher::search::receive_fixture(&mut s, vec![]);
        assert!(visible_session_ids(&s).is_empty());
    });
}

#[test]
fn title_pass_authority_handles_incomplete_failed_filter_changes_more_and_id_only_queries() {
    strings::with_locale("fr", || {
        let (mut s, backend, project) = filter_fixture();
        backend.client.record_session_meta(
            &project.id,
            [
                ("sesidonly99".to_owned(), "D:/repo".to_owned(), 700),
                ("ses_stale_id_title".to_owned(), "D:/repo".to_owned(), 650),
            ],
        );
        {
            let l = s.screen.launcher_mut().unwrap();
            l.show_search = true;
            l.sessions.push(Session {
                id: "sesidonly99".into(),
                title: "Completely unrelated".into(),
            });
            l.sessions.push(Session {
                id: "ses_stale_id_title".into(),
                title: "sesidonly99".into(),
            });
            l.search = TextEdit::new("Alpha task");
        }

        // 1. Incomplete title_pass (`next: Some(_)`) must NOT exclude local matches yet.
        crate::launcher::search::receive_fixture_page(
            &mut s,
            vec![],
            Some(codenomad_client::catalog::FilterCursor::fixture_next()),
            true,
        );
        assert_eq!(visible_session_ids(&s), ["ses_alpha"]);

        // 2. Failed title_pass must NOT exclude local matches.
        crate::launcher::search::receive_fixture_error(&mut s, true);
        assert_eq!(visible_session_ids(&s), ["ses_alpha"]);

        // 3. Completed title_pass excludes stale local title AND keeps excluding it across
        //    clicking More (`advance`) and intermediate full-scan pages (`next: Some(_)`).
        crate::launcher::search::receive_fixture_with_title_pass(&mut s, vec![], true);
        assert!(visible_session_ids(&s).is_empty());
        {
            let l = s.screen.launcher_mut().unwrap();
            l.search_results.advance();
        }
        assert!(crate::launcher::search::poll_fixture(&mut s));
        assert!(
            !s.screen.launcher().unwrap().search_results.is_title_pass(),
            "clicking More after completed title_pass must transition into the ID-scan pass"
        );
        assert!(
            visible_session_ids(&s).is_empty(),
            "stale local title must stay excluded while the More ID-scan page is in flight"
        );
        crate::launcher::search::finish_pending_fixture_page(
            &mut s,
            vec![],
            Some(codenomad_client::catalog::FilterCursor::fixture_next()),
        );
        assert!(
            visible_session_ids(&s).is_empty(),
            "stale local title must stay excluded across intermediate full-scan pages"
        );

        // 4. Changing query, worktree filter, or archive filter immediately drops authority.
        s.screen.launcher_mut().unwrap().search = TextEdit::new("Bravo task");
        assert_eq!(visible_session_ids(&s), ["ses_bravo"]);

        s.screen.launcher_mut().unwrap().search = TextEdit::new("Alpha task");
        crate::launcher::search::receive_fixture_with_title_pass(&mut s, vec![], true);
        assert!(visible_session_ids(&s).is_empty());
        session_actions::set_worktree_filter(
            &mut s,
            "/mnt/d/repo/.wt/alpha".into(),
            &mut rune::Tx::default(),
        );
        assert_eq!(visible_session_ids(&s), ["ses_alpha"]);

        s.screen.launcher_mut().unwrap().search = TextEdit::new("Archived");
        session_actions::set_archive_filter(&mut s, ArchiveFilter::All, &mut rune::Tx::default());
        assert_eq!(visible_session_ids(&s), ["ses_arch"]);
        crate::launcher::search::receive_fixture_with_title_pass(&mut s, vec![], true);
        assert!(visible_session_ids(&s).is_empty());
        session_actions::set_archive_filter(
            &mut s,
            ArchiveFilter::Archived,
            &mut rune::Tx::default(),
        );
        assert_eq!(visible_session_ids(&s), ["ses_arch"]);

        // Reset filters for ID-only query test.
        session_actions::set_worktree_filter(&mut s, String::new(), &mut rune::Tx::default());
        session_actions::set_archive_filter(
            &mut s,
            ArchiveFilter::Active,
            &mut rune::Tx::default(),
        );

        // 5. An ID-only ASCII query without `%` or `_` enters `title_pass`; after server returns
        //    empty `title_pass`, literal ID match survives while stale title match is excluded.
        s.screen.launcher_mut().unwrap().search = TextEdit::new("sesidonly99");
        assert!(crate::launcher::search::poll_fixture(&mut s));
        assert!(
            s.screen.launcher().unwrap().search_results.is_title_pass(),
            "ASCII ID-only query without % or _ enters title_pass"
        );
        crate::launcher::search::finish_pending_fixture_page(&mut s, vec![], None);
        assert_eq!(visible_session_ids(&s), ["sesidonly99"]);
    });
}

#[test]
fn session_created_during_exhaustive_search_stays_visible() {
    strings::with_locale("fr", || {
        let (mut s, backend, project) = filter_fixture();
        {
            let l = s.screen.launcher_mut().unwrap();
            l.show_search = true;
            l.search = TextEdit::new("Fresh topic");
        }
        // Exhaustive ASCII title_pass completes with no matches yet.
        crate::launcher::search::receive_fixture_with_title_pass(&mut s, vec![], true);
        assert!(visible_session_ids(&s).is_empty());

        // 1. Bound Reply::Created invalidates search results so the new matching session appears.
        backend.client.record_session_meta(
            &project.id,
            [("ses_created_bound".to_owned(), "D:/repo".to_owned(), 900)],
        );
        crate::launcher::search::deliver_created_fixture(
            &mut s,
            "ses_created_bound",
            "Fresh topic bound",
            false,
        );
        assert_eq!(visible_session_ids(&s), ["ses_created_bound"]);

        // 2. Superseded Reply::Created during a completed title_pass also stays visible.
        crate::launcher::search::receive_fixture_with_title_pass(&mut s, vec![], true);
        backend.client.record_session_meta(
            &project.id,
            [(
                "ses_created_superseded".to_owned(),
                "D:/repo".to_owned(),
                910,
            )],
        );
        crate::launcher::search::deliver_created_fixture(
            &mut s,
            "ses_created_superseded",
            "Fresh topic superseded",
            true,
        );
        assert!(
            visible_session_ids(&s).contains(&"ses_created_superseded".to_owned()),
            "superseded Reply::Created must stay visible during exhaustive search"
        );

        // 3. Reply::CreatedUnbound during a completed title_pass also stays visible.
        crate::launcher::search::receive_fixture_with_title_pass(&mut s, vec![], true);
        backend.client.record_session_meta(
            &project.id,
            [("ses_created_unbound".to_owned(), "D:/repo".to_owned(), 920)],
        );
        crate::launcher::search::deliver_created_unbound_fixture(
            &mut s,
            "ses_created_unbound",
            "Fresh topic unbound",
        );
        assert!(
            visible_session_ids(&s).contains(&"ses_created_unbound".to_owned()),
            "Reply::CreatedUnbound must stay visible during exhaustive search"
        );
    });
}

#[test]
fn worktree_filter_selects_canonical_directory_when_free_label_collides_with_disambiguation() {
    let (mut s, _, _) = filter_fixture();
    let mut inventory = git::worktrees_inventory(&s).unwrap().clone();
    for tree in &mut inventory.trees {
        if tree.slug == "alpha-wt" {
            tree.label = Some("Espace de travail (zeta-wt)".into());
        } else if tree.slug == "zeta-wt" {
            tree.label = Some("Espace de travail".into());
        }
    }
    git::fixture_inventory(&mut s, inventory);

    let mut rt = Runtime::new(s, french, (1280.0, 900.0), Env::new(true, 1.0));
    settle(&mut rt);
    click(&mut rt, "session-search-toggle");
    click(&mut rt, "session-worktree-filter-trigger");
    press(&mut rt, Key::Escape);

    press(&mut rt, Key::Down);
    assert_eq!(session_actions::worktree_filter(&rt.state), "D:/repo");
    assert_eq!(visible_session_ids(&rt.state), vec!["ses_zulu"]);

    press(&mut rt, Key::Down);
    assert_eq!(
        session_actions::worktree_filter(&rt.state),
        "/mnt/d/repo/.wt/alpha"
    );
    assert_eq!(visible_session_ids(&rt.state), vec!["ses_alpha"]);

    press(&mut rt, Key::Down);
    assert_eq!(
        session_actions::worktree_filter(&rt.state),
        "D:/repo/.wt/zeta"
    );
    assert_eq!(visible_session_ids(&rt.state), vec!["ses_bravo"]);
}

#[test]
fn a_search_reads_on_by_itself_and_stops_at_its_limit() {
    use crate::launcher::search::{self, Search};
    use codenomad_client::catalog::FilterCursor;

    strings::with_locale("fr", || {
        let (mut s, _, _) = filter_fixture();
        {
            let l = s.screen.launcher_mut().unwrap();
            l.show_search = true;
            l.search = TextEdit::new("Alpha");
        }
        let next = || Some(FilterCursor::fixture_next());
        search::receive_fixture_page(&mut s, vec![], next(), true);
        for _ in 1..search::AUTO_READS {
            assert!(Search::pending(&s, s.screen.launcher().unwrap()));
            assert!(search::poll_fixture(&mut s));
            search::finish_pending_fixture_page(&mut s, vec![], next());
        }
        let l = s.screen.launcher().unwrap();
        assert!(!Search::pending(&s, l));
        assert!(Search::can_advance(&s, l));
        assert!(!Search::exhaustive(&s, l));
        assert!(!search::poll_fixture(&mut s));
    });
}

#[test]
fn a_running_search_keeps_its_rows_until_complete_and_a_new_filter_restarts_it() {
    use crate::launcher::search;
    use codenomad_client::catalog::{FilterCursor, Member};

    strings::with_locale("fr", || {
        let (mut s, _, _) = filter_fixture();
        {
            let l = s.screen.launcher_mut().unwrap();
            l.show_search = true;
            l.search = TextEdit::new("Alpha");
        }
        let member = |id: &str| Member {
            session: Session {
                id: id.into(),
                title: "Alpha".into(),
            },
            directory: "D:/repo".into(),
            parent: None,
            updated: 1,
            created: 1,
            archived: false,
            interrupted_idle: None,
        };
        let next = || Some(FilterCursor::fixture_next());
        let ids = |s: &State| {
            let rows = &s.screen.launcher().unwrap().search_results.rows;
            rows.iter().map(|row| row.id.clone()).collect::<Vec<_>>()
        };
        search::receive_fixture_page(&mut s, vec![member("ses_old")], next(), true);
        // Another filter in the middle: the search starts again, the rows stay meanwhile.
        session_actions::set_archive_filter(&mut s, ArchiveFilter::All, &mut rune::Tx::default());
        assert!(search::poll_fixture(&mut s));
        search::finish_pending_fixture_page(&mut s, vec![member("ses_new")], next());
        assert_eq!(ids(&s), ["ses_old", "ses_new"]);
        assert!(search::poll_fixture(&mut s));
        search::finish_pending_fixture_page(&mut s, vec![], None);
        assert_eq!(ids(&s), ["ses_new"]);
        // The full scan asked after a title search prunes what was deleted in between.
        s.screen.launcher_mut().unwrap().search_results.advance();
        assert!(search::poll_fixture(&mut s));
        search::finish_pending_fixture_page(&mut s, vec![], None);
        assert!(ids(&s).is_empty());
        // A new filter whose search fails keeps nothing of the previous one.
        search::receive_fixture_page(&mut s, vec![member("ses_old")], None, true);
        session_actions::set_archive_filter(
            &mut s,
            ArchiveFilter::Archived,
            &mut rune::Tx::default(),
        );
        assert!(search::poll_fixture(&mut s));
        search::fail_pending_fixture_page(&mut s);
        assert!(ids(&s).is_empty());
        search::receive_fixture_page(&mut s, vec![member("ses_old")], next(), true);
        // Another text drops them at once.
        s.screen.launcher_mut().unwrap().search = TextEdit::new("Bravo");
        assert!(search::poll_fixture(&mut s));
        assert!(ids(&s).is_empty());
    });
}
