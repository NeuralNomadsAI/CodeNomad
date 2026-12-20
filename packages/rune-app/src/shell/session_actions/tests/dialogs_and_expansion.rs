use super::super::{
    Host, fixture_favorites, is_composing, is_open, open_rename, poll, request_delete,
};
use super::{chat_runtime_with_sidebar, state_with_sessions};
use crate::{catalog::Session, strings};
use rune::{Env, Key, KeyEvent, Mods, Runtime};
use std::{collections::HashSet, rc::Rc};

#[test]
fn rename_respects_escape_and_ime_and_delete_ignores_escape_and_scope_change_dismisses() {
    let s = state_with_sessions("http://127.0.0.1:9/");
    let mut rt = Runtime::new(
        s,
        |s, cx| strings::with_locale("en", || crate::view(s, cx)),
        (1280.0, 800.0),
        Env::new(true, 1.0),
    );
    rt.on_key = Some(|s, ev, tx| strings::with_locale("en", || crate::shell::keys(s, ev, tx)));
    rt.update(|s, _| fixture_favorites(s, &["first"]));
    rt.frame(1.0 / 60.0);

    // Open rename dialog, simulate active IME composition -> Escape & Enter must not close/submit.
    rt.update(|s, tx| {
        open_rename(
            s,
            "first".into(),
            "First".into(),
            Some("session-rename-first".into()),
            tx,
        );
    });
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    rt.ime(rune::edit::Ime::Preedit("kan".into(), None, Vec::new()));
    rt.frame(1.0 / 60.0);
    assert!(is_composing(&rt.state));
    let esc = KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    };
    rt.key(esc.clone());
    rt.frame(1.0 / 60.0);
    rt.key_up(esc.clone());
    assert!(
        is_open(&rt.state),
        "Escape during IME preedit must not dismiss rename modal"
    );

    // End IME composition -> Escape closes rename dialog cleanly.
    rt.ime(rune::edit::Ime::Preedit(String::new(), None, Vec::new()));
    rt.frame(1.0 / 60.0);
    assert!(!is_composing(&rt.state));
    rt.key(esc.clone());
    rt.frame(1.0 / 60.0);
    rt.key_up(esc.clone());
    assert!(!is_open(&rt.state));

    // Non-dismissible delete dialog ignores Escape, then scope change dismisses it.
    rt.update(|s, tx| {
        request_delete(
            s,
            "first".into(),
            "First".into(),
            Some("session-delete-first".into()),
            tx,
        );
    });
    rt.frame(1.0 / 60.0);
    assert!(is_open(&rt.state));
    rt.key(esc.clone());
    rt.frame(1.0 / 60.0);
    rt.key_up(esc);
    assert!(
        is_open(&rt.state),
        "non-dismissible delete confirmation must ignore Escape"
    );

    // Changing input scope dismisses the modal on poll without dispatching delete.
    rt.update(|s, tx| {
        s.input_scope = Rc::new(());
        let _ = poll(s, tx);
    });
    assert!(!is_open(&rt.state));
}

#[test]
fn debug_shell_parent_delete_warns_for_favorite_child() {
    let mut rt = chat_runtime_with_sidebar("http://127.0.0.1:9/");
    rt.update(|s, tx| {
        let l = s.screen.launcher().unwrap();
        l.connection
            .as_ref()
            .unwrap()
            .client
            .record_session_children(
                &l.project.as_ref().unwrap().id,
                [codenomad_client::http::ChildSession {
                    id: "child".into(),
                    title: "Child".into(),
                    parent_id: "first".into(),
                    updated: 1,
                }],
            );
        fixture_favorites(s, &["child"]);
        request_delete(s, "first".into(), "First".into(), None, tx);
    });
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    assert!(rt.find("session-delete-dialog").is_some());
    let warning = strings::with_locale("en", || strings::t("sessionList.favorite.deleteWarning"));
    assert!(rt.accessibility_json().to_string().contains(warning));
}

#[test]
fn switching_projects_keeps_each_projects_expanded_rows() {
    let mut host = Host::default();
    let a = ("http://a".to_owned(), "project-a".to_owned());
    let b = ("http://a".to_owned(), "project-b".to_owned());
    host.reset_scope(Some((a.0.clone(), a.1.clone(), 1)));
    host.expanded.insert("ses_parent".into());
    // A's active session already opened its path; the user may have folded it since.
    host.active_path = Some(super::super::ActivePath {
        session: "ses_child".into(),
        provisional_root: None,
    });
    host.reset_scope(Some((b.0.clone(), b.1.clone(), 1)));
    assert!(
        host.expanded.is_empty(),
        "another project starts with its own rows"
    );
    assert!(host.active_path.is_none());
    host.expanded.insert("ses_other".into());
    // A reconnection bumps the generation; the project's rows stay.
    host.reset_scope(Some((a.0.clone(), a.1.clone(), 2)));
    assert_eq!(host.expanded, HashSet::from(["ses_parent".to_owned()]));
    assert_eq!(host.active_path.as_ref().unwrap().session, "ses_child");
    host.reset_scope(Some((b.0, b.1, 2)));
    assert_eq!(host.expanded, HashSet::from(["ses_other".to_owned()]));
}

#[test]
fn expand_ancestors_retries_when_ancestor_arrives_on_more_page_or_linked_reload() {
    let mut s = state_with_sessions("http://127.0.0.1:9");
    let (backend, project) = {
        let l = s.screen.launcher().unwrap();
        (l.connection.clone().unwrap(), l.project.clone().unwrap())
    };
    let scope = |generation| Some(super::super::scope_key(&backend, &project, generation));
    s.session_actions.reset_scope(scope(1));
    backend.client.record_session_children(
        &project.id,
        [codenomad_client::http::ChildSession {
            id: "deep-child".into(),
            title: "Deep Child".into(),
            parent_id: "root-page2".into(),
            updated: 20,
        }],
    );
    let mut child_backend = backend.clone();
    child_backend.workspace = project.id.clone();
    child_backend.session = "deep-child".into();
    crate::launcher::bind_for_test(
        &mut s,
        child_backend.clone(),
        "Deep Child".into(),
        None,
        "root",
        &mut rune::Tx::default(),
    );
    assert!(
        s.screen
            .launcher()
            .unwrap()
            .sessions
            .iter()
            .any(|r| r.id == "deep-child")
    );

    // 1. First attempt fails because `root-page2` is not yet in `l.sessions` or `l.linked.rows`.
    let epoch_before = s.screen.launcher().unwrap().listing_epoch;
    assert!(!super::super::filters::expand_ancestors_for_active(&mut s));
    assert!(!super::super::is_expanded(&s, "root-page2"));
    assert!(s.session_actions.last_expand_attempt.is_some());
    s.session_actions.reset_scope(scope(2));
    assert!(!super::super::filters::expand_ancestors_for_active(&mut s));
    assert!(s.session_actions.last_expand_attempt.is_some());

    // 2. A `more == true` page adds `root-page2` without bumping `listing_epoch`.
    s.screen.launcher_mut().unwrap().apply_background_page(
        "cursor-page2",
        crate::catalog::Sessions {
            rows: vec![Session {
                id: "root-page2".into(),
                title: "Root on Page 2".into(),
            }],
            next: None,
        },
        Some("deep-child"),
    );
    assert_eq!(
        s.screen.launcher().unwrap().listing_epoch,
        epoch_before,
        "more == true page preserves listing_epoch"
    );
    assert!(
        super::super::filters::expand_ancestors_for_active(&mut s),
        "expand_ancestors_for_active must retry and succeed after a more == true page"
    );
    assert!(super::super::is_expanded(&s, "root-page2"));
    super::super::toggle_expanded(&mut s, "root-page2".into());
    s.session_actions.reset_scope(scope(3));
    s.screen.launcher_mut().unwrap().bump_sessions_revision();
    assert!(!super::super::filters::expand_ancestors_for_active(&mut s));
    assert!(!super::super::is_expanded(&s, "root-page2"));

    // 3. Equal-length linked reload with a new root also invalidates `last_expand_attempt`.
    backend.client.record_session_children(
        &project.id,
        [codenomad_client::http::ChildSession {
            id: "linked-child".into(),
            title: "Linked Child".into(),
            parent_id: "linked-root-b".into(),
            updated: 30,
        }],
    );
    child_backend.session = "linked-child".into();
    let _ = crate::workspace::bound(&mut s, &child_backend);
    {
        let l = s.screen.launcher_mut().unwrap();
        l.linked.rows = vec![Session {
            id: "linked-root-a".into(),
            title: "Linked A".into(),
        }];
        l.finish_listing();
    }
    assert!(!super::super::filters::expand_ancestors_for_active(&mut s));
    assert!(!super::super::is_expanded(&s, "linked-root-b"));
    assert!(s.session_actions.last_expand_attempt.is_some());
    {
        let l = s.screen.launcher_mut().unwrap();
        l.linked.rows = vec![Session {
            id: "linked-root-b".into(),
            title: "Linked B".into(),
        }];
        l.finish_listing();
    }
    assert!(
        super::super::filters::expand_ancestors_for_active(&mut s),
        "equal-length linked reload must invalidate last_expand_attempt"
    );
    assert!(super::super::is_expanded(&s, "linked-root-b"));
    let mut linked = backend.clone();
    linked.workspace = project.id.clone();
    linked.session = "linked-root-b".into();
    let _ = crate::workspace::bound(&mut s, &linked);
    assert!(!super::super::filters::expand_ancestors_for_active(&mut s));
    assert!(s.session_actions.last_expand_attempt.is_none());
}

#[test]
fn selected_branch_follows_a_provisional_parent_across_projects() {
    let mut s = state_with_sessions("http://127.0.0.1:9");
    let l = s.screen.launcher_mut().unwrap();
    let project = l.project.clone().unwrap();
    let mut backend = l.connection.clone().unwrap();
    backend.workspace = project.id.clone();
    backend.session = "child".into();
    backend.client.record_session_children(
        &project.id,
        [("child", "parent"), ("parent", "root")].map(|(id, parent)| {
            codenomad_client::http::ChildSession {
                id: id.into(),
                title: id.into(),
                parent_id: parent.into(),
                updated: 1,
            }
        }),
    );
    l.sessions = vec![Session {
        id: "parent".into(),
        title: "Parent".into(),
    }];
    let scope = super::super::scope_key(&backend, &project, 1);
    s.session_actions.reset_scope(Some(scope.clone()));
    crate::launcher::bind_for_test(
        &mut s,
        backend,
        "Child".into(),
        None,
        "root",
        &mut rune::Tx::default(),
    );
    let expand = super::super::filters::expand_ancestors_for_active;
    assert!(expand(&mut s));
    assert!(super::super::is_expanded(&s, "parent"));
    super::super::toggle_expanded(&mut s, "parent".into());
    s.screen.launcher_mut().unwrap().bump_sessions_revision();
    assert!(!expand(&mut s));
    s.session_actions.reset_scope(None);
    s.session_actions.reset_scope(Some(scope));
    let l = s.screen.launcher_mut().unwrap();
    l.linked.rows = vec![Session {
        id: "root".into(),
        title: "Root".into(),
    }];
    l.finish_listing();
    assert!(l.sessions.is_empty());
    assert!(expand(&mut s));
    assert!(super::super::is_expanded(&s, "root"));
    assert!(!super::super::is_expanded(&s, "parent"));
}

#[test]
fn opening_a_parent_then_learning_its_own_parent_reconciles_without_a_page() {
    let mut s = state_with_sessions("http://127.0.0.1:9");
    let l = s.screen.launcher_mut().unwrap();
    let mut backend = l.connection.clone().unwrap();
    backend.workspace = l.project.as_ref().unwrap().id.clone();
    l.sessions.truncate(1);
    l.listed_sessions.insert("first".into());
    let child = |id: &str, parent: &str| codenomad_client::http::ChildSession {
        id: id.into(),
        title: id.into(),
        parent_id: parent.into(),
        updated: 1,
    };
    backend
        .client
        .record_session_children(&backend.workspace, [child("step", "worker")]);
    let mut tx = rune::Tx::default();
    for id in ["step", "worker"] {
        backend.session = id.into();
        crate::launcher::bind_for_test(&mut s, backend.clone(), id.into(), None, "root", &mut tx);
    }
    let l = s.screen.launcher().unwrap();
    assert_eq!(l.sessions.len(), 2);
    assert!(l.sessions.iter().any(|r| r.id == "worker"));
    poll(&mut s, &mut tx);
    backend
        .client
        .record_session_children(&backend.workspace, [child("worker", "first")]);
    poll(&mut s, &mut tx);
    let l = s.screen.launcher().unwrap();
    assert_eq!(l.sessions.len(), 1);
    assert_eq!(l.sessions[0].id, "first");
    assert!(super::super::is_expanded(&s, "first"));
}
