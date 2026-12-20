use super::super::*;

fn row(id: &str) -> Session {
    Session {
        id: id.into(),
        title: id.into(),
    }
}

#[test]
fn refreshing_the_opened_folder_keeps_previously_listed_linked_sessions() {
    let mut launcher = Launcher::fixture();
    launcher.sessions = vec![row("root"), row("linked")];
    launcher.creation_uncertain = true;
    launcher.apply_directory_refresh(
        Sessions {
            rows: vec![row("root")],
            next: None,
        },
        None,
    );
    assert_eq!(
        launcher
            .sessions
            .iter()
            .map(|row| row.id.as_str())
            .collect::<Vec<_>>(),
        ["root", "linked"]
    );
    assert!(!launcher.creation_uncertain);
}

#[test]
fn an_admitted_page_is_not_truncated_at_the_browse_budget() {
    let mut launcher = Launcher::fixture();
    launcher.sessions = (0..1_999)
        .map(|index| row(&format!("old-{index}")))
        .collect();
    let rows = (0..101).map(|i| row(&format!("more-{i}"))).collect();
    launcher.apply_listing(Sessions { rows, next: None }, true, None);
    assert_eq!(launcher.sessions.len(), 2_100);
    launcher.next = Some("continue".into());
    assert!(launcher.can_page());
    launcher.consume_cursor("continue");
    assert!(!launcher.can_page());
    launcher.next = None;
    assert_eq!(launcher.sessions.last().unwrap().id, "more-100");
    assert!(launcher.next.is_none());
}

#[test]
fn partial_refresh_keeps_history_and_omission_probes_only_previously_listed_visits() {
    let mut launcher = Launcher::fixture();
    launcher.apply_listing(
        Sessions {
            rows: vec![row("a"), row("b")],
            next: None,
        },
        false,
        None,
    );
    launcher.visits.record("a", None, true);
    launcher.visits.record("b", None, true);
    launcher.apply_listing(
        Sessions {
            rows: vec![row("b")],
            next: Some("continuation".into()),
        },
        false,
        Some("b"),
    );
    assert_eq!(
        launcher
            .visits
            .steps(true, Some("b"))
            .next()
            .map(|(_, id)| id),
        Some("a")
    );
    launcher.visits.record("a", None, false);
    assert!(!launcher.listed_sessions.contains("a"));
    assert_eq!(launcher.visits.listed_ids().next(), Some("a"));
    launcher.visits.record("child", None, false);
    assert_eq!(launcher.listed_visits_not_seen(), ["a"]);
}

#[test]
fn terminal_omission_is_not_enough_to_retire_a_visit() {
    let mut state = crate::init();
    crate::gallery::shell::fixture(&mut state);
    let mut rt = rune::Runtime::new(
        state,
        crate::view,
        (1000.0, 800.0),
        rune::Env::new(false, 1.0),
    );
    rt.update(|s, tx| {
        let l = s.screen.launcher_mut().unwrap();
        l.visits.record("a", None, true);
        l.apply_listing(
            Sessions {
                rows: vec![row("b")],
                next: None,
            },
            true,
            None,
        );
        assert!(can_visit(s, true));
        let (out, input) = bounded(1);
        s.screen
            .launcher_mut()
            .unwrap()
            .visits
            .start_checks(&["a".into()], input);
        assert!(
            out.try_send((
                "a".into(),
                codenomad_client::runtime::Instant::now(),
                codenomad_client::catalog::SessionAbsence::NotFound,
            ))
            .is_ok()
        );
        assert!(poll(s, tx));
        assert!(!can_visit(s, true));
    });
}

#[test]
fn linked_creation_uncertain_survives_root_refresh_until_authoritative_inventory() {
    let mut launcher = Launcher::fixture();
    launcher.creation_uncertain = true;
    launcher.creation_uncertain_linked = Some("/wt-a".into());
    launcher.apply_directory_refresh(
        Sessions {
            rows: vec![row("root")],
            next: None,
        },
        None,
    );
    assert!(launcher.creation_uncertain);
    assert!(launcher.creation_uncertain_linked.is_some());
    launcher.apply_listing(
        Sessions {
            rows: vec![row("root")],
            next: None,
        },
        false,
        None,
    );
    assert!(launcher.creation_uncertain);
    assert!(launcher.creation_uncertain_linked.is_some());
    // An authoritative root-only fallback (includes_linked = false) must not unlock a linked creation.
    launcher.error = Some("rune.create_error");
    launcher.apply_passive_listing(
        Sessions {
            rows: vec![row("root")],
            next: None,
        },
        None,
        true,
        false,
        false,
    );
    assert!(launcher.creation_uncertain);
    assert!(launcher.creation_uncertain_linked.is_some());
    assert_eq!(launcher.error, Some("rune.create_error"));
    // A direct linked target page (authoritative = false, includes_linked = true) merges
    // additively (retaining existing root sessions), never leaks its cursor into Launcher.next,
    // and unlocks creation_uncertain_linked.
    launcher.next = Some("root-p2".into());
    launcher.apply_passive_listing(
        Sessions {
            rows: vec![row("linked-new")],
            next: Some("linked-cursor".into()),
        },
        None,
        false,
        true,
        true,
    );
    assert!(!launcher.creation_uncertain);
    assert!(launcher.creation_uncertain_linked.is_none());
    assert_eq!(launcher.error, None);
    assert_eq!(launcher.next.as_deref(), Some("root-p2"));
    assert!(launcher.sessions.iter().any(|r| r.id == "root"));
    assert!(launcher.sessions.iter().any(|r| r.id == "linked-new"));
    // A root passive refresh with reset_cursor = true renews Launcher.next (e.g. after close_session),
    // and a complete authoritative listing with includes_linked retires stale linked display rows.
    launcher.linked.rows = vec![row("deleted-linked")];
    launcher.apply_passive_listing(
        Sessions {
            rows: vec![row("root")],
            next: Some("root-fresh".into()),
        },
        None,
        false,
        false,
        true,
    );
    assert_eq!(launcher.next.as_deref(), Some("root-fresh"));
    assert_eq!(launcher.linked.rows.len(), 1);
    launcher.apply_passive_listing(
        Sessions {
            rows: vec![row("root")],
            next: None,
        },
        None,
        true,
        true,
        false,
    );
    assert_eq!(launcher.next, None);
    assert!(launcher.linked.rows.is_empty());
}

#[test]
fn root_creation_uncertain_survives_passive_listings_until_explicit_refresh() {
    let mut launcher = Launcher::fixture();
    launcher.sessions = vec![row("root"), row("deleted")];
    launcher.creation_uncertain = true;
    launcher.creation_uncertain_linked = None;
    launcher.error = Some("rune.create_error");
    launcher.apply_passive_listing(
        Sessions {
            rows: vec![row("root")],
            next: None,
        },
        None,
        true,
        false,
        false,
    );
    assert!(launcher.creation_uncertain);
    assert_eq!(launcher.error, Some("rune.create_error"));
    assert_eq!(
        launcher
            .sessions
            .iter()
            .map(|r| r.id.as_str())
            .collect::<Vec<_>>(),
        vec!["root"]
    );
    launcher.apply_passive_listing(
        Sessions {
            rows: vec![row("root"), row("other")],
            next: None,
        },
        None,
        true,
        true,
        false,
    );
    assert!(launcher.creation_uncertain);
    assert_eq!(launcher.error, Some("rune.create_error"));
    assert_eq!(
        launcher
            .sessions
            .iter()
            .map(|r| r.id.as_str())
            .collect::<Vec<_>>(),
        vec!["root", "other"]
    );
    launcher.apply_directory_refresh(
        Sessions {
            rows: vec![row("root")],
            next: None,
        },
        None,
    );
    assert!(!launcher.creation_uncertain);
}

#[test]
fn a_protected_selection_yields_to_its_family_when_parentage_arrives() {
    let mut launcher = Launcher::fixture();
    let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    let project = crate::catalog::Project {
        id: "ws-1".into(),
        path: "/project".into(),
        temporary: false,
    };
    launcher.connection = Some(backend.clone());
    launcher.project = Some(project.clone());
    let page = || Sessions {
        rows: vec![row("parent")],
        next: None,
    };
    launcher.sessions = vec![row("child")];
    launcher.apply_listing(page(), false, Some("child"));
    assert!(launcher.sessions.iter().any(|r| r.id == "child"));
    backend.replace_session_children(
        &project,
        [codenomad_client::http::ChildSession {
            id: "child".into(),
            title: "Child".into(),
            parent_id: "parent".into(),
            updated: 1,
        }],
    );
    let protected = launcher.protected_session_ids_for(Some("child"), Default::default());
    launcher.sessions = vec![row("child")];
    launcher.apply_listing_preserving(
        Sessions {
            rows: vec![],
            next: Some("next".into()),
        },
        false,
        None,
        &protected,
    );
    assert_eq!(launcher.sessions[0].id, "child");
    launcher.apply_background_page("next", page(), Some("child"));
    assert_eq!(launcher.sessions.len(), 1);
    assert_eq!(launcher.sessions[0].id, "parent");
    launcher.sessions = vec![row("child")];
    launcher.apply_directory_refresh(page(), None);
    assert_eq!(launcher.sessions.len(), 1);
    assert_eq!(launcher.sessions[0].id, "parent");
    for passive in [true, false] {
        launcher.sessions = vec![row("child"), row("parent")];
        if passive {
            launcher.apply_passive_listing_preserving(
                page(),
                Some("child"),
                &protected,
                true,
                true,
                false,
            );
        } else {
            launcher.apply_listing_preserving(page(), false, Some("child"), &protected);
        }
        assert_eq!(
            launcher
                .sessions
                .iter()
                .map(|r| r.id.as_str())
                .collect::<Vec<_>>(),
            ["parent"]
        );
    }
}

#[test]
fn favorite_and_parent_sessions_survive_passive_and_page1_refreshes() {
    let mut launcher = Launcher::fixture();
    launcher.sessions = vec![
        row("m12-favorite-parent"),
        row("rune-android"),
        row("ordinary-evicted"),
    ];
    let protected = std::collections::HashSet::from([
        "m12-favorite-parent".to_owned(),
        "rune-android".to_owned(),
    ]);

    // 1. Authoritative complete passive refresh omitting M#12 must still retain favorite/parent M#12
    //    while retiring ordinary unprotected rows.
    launcher.apply_passive_listing_preserving(
        Sessions {
            rows: vec![row("rune-android"), row("fresh-session")],
            next: None,
        },
        Some("rune-android"),
        &protected,
        true,
        true,
        false,
    );
    let ids: Vec<_> = launcher.sessions.iter().map(|r| r.id.as_str()).collect();
    assert!(
        ids.contains(&"m12-favorite-parent"),
        "favorite/parent session must survive authoritative refresh: {ids:?}"
    );
    assert!(
        ids.contains(&"rune-android"),
        "active session must survive authoritative refresh: {ids:?}"
    );
    assert!(
        !ids.contains(&"ordinary-evicted"),
        "non-protected absent row still retires on authoritative refresh: {ids:?}"
    );

    // 2. Paginated page-1 refresh (`more = false`) omitting M#12 must also retain M#12.
    launcher.apply_listing_preserving(
        Sessions {
            rows: vec![row("rune-android")],
            next: Some("page-2".into()),
        },
        false,
        Some("rune-android"),
        &protected,
    );
    let ids: Vec<_> = launcher.sessions.iter().map(|r| r.id.as_str()).collect();
    assert!(
        ids.contains(&"m12-favorite-parent"),
        "favorite/parent session must survive paginated page-1 refresh: {ids:?}"
    );
}

#[test]
fn preserved_favorite_keeps_activity_order_when_timestamps_known() {
    let mut launcher = Launcher::fixture();
    let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    let project = crate::catalog::Project {
        id: "ws-1".into(),
        path: "/project".into(),
        temporary: false,
    };
    backend.client.record_session_meta(
        &project.id,
        [
            ("newest".into(), "/project".into(), 500),
            ("favorite-lifted".into(), "/project".into(), 100),
            ("favorite-archived-child".into(), "/project".into(), 150),
            ("older".into(), "/project".into(), 200),
        ],
    );
    backend.client.record_session_children(
        &project.id,
        [
            codenomad_client::http::ChildSession {
                id: "child-active".into(),
                title: "Active child".into(),
                parent_id: "favorite-lifted".into(),
                updated: 400,
            },
            codenomad_client::http::ChildSession {
                id: "child-archived".into(),
                title: "Archived child".into(),
                parent_id: "favorite-archived-child".into(),
                updated: 900,
            },
        ],
    );
    backend
        .client
        .set_session_archived_flag(&project.id, "child-archived", true);
    launcher.connection = Some(backend);
    launcher.project = Some(project);
    launcher.sessions = vec![row("favorite-lifted"), row("favorite-archived-child")];
    let protected = std::collections::HashSet::from([
        "favorite-lifted".to_owned(),
        "favorite-archived-child".to_owned(),
    ]);

    launcher.apply_passive_listing_preserving(
        Sessions {
            rows: vec![row("newest"), row("older")],
            next: None,
        },
        None,
        &protected,
        true,
        true,
        false,
    );
    let ids: Vec<_> = launcher.sessions.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "newest",
            "favorite-lifted",
            "older",
            "favorite-archived-child"
        ],
        "preserved favorites must slot by unarchived family activity rather than own updated or tail"
    );
}
