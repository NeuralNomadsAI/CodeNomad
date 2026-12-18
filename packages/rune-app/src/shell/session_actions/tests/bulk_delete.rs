use super::super::{fixture_favorites, poll};
use crate::{backend::Backend, catalog::Session, workspace};

#[test]
fn bulk_delete_abort_clears_remaining_without_inflating_error_count() {
    let mut rt = rune::Runtime::new(
        crate::init(),
        |_, _| rune::el(),
        (800.0, 600.0),
        rune::Env::new(true, 1.0),
    );
    let backend = Backend::unauthenticated("http://127.0.0.1:9999").unwrap();
    rt.update(|s, tx| {
        crate::gallery::shell::fixture(s);
        if let Some(l) = s.screen.launcher_mut() {
            l.connection = Some(backend.clone());
        }
        fixture_favorites(s, &[]);

        // A non-auth failure aborting subsequent items must report only the single failed item.
        let (tx4, rx4) = codenomad_client::bounded(1);
        let (tx5, rx5) = codenomad_client::bounded(1);
        s.session_actions.deleting.insert("ses_4".into());
        s.session_actions.deleting.insert("ses_5".into());
        s.session_actions
            .delete_writes
            .push(("ses_4".into(), None, true, backend.clone(), rx4));
        s.session_actions
            .delete_writes
            .push(("ses_5".into(), None, true, backend.clone(), rx5));
        let _ = tx4.try_send(super::super::DeleteOutcome::Failed);
        let _ = tx5.try_send(super::super::DeleteOutcome::Aborted);
        let _ = poll(s, tx);
        assert!(s.session_actions.deleting.is_empty());
        let msgs = s.notifications.queued_messages();
        assert_eq!(msgs.len(), 1);
        assert!(
            msgs[0].1.contains('1') && !msgs[0].1.contains('2'),
            "aborted sibling must not inflate bulk delete failure count: {:?}",
            msgs[0].1
        );

        // An Unauthorized abort must clear remaining siblings without adding a bulk-delete error.
        let (tx1, rx1) = codenomad_client::bounded(1);
        let (tx2, rx2) = codenomad_client::bounded(1);
        let (tx3, rx3) = codenomad_client::bounded(1);
        s.session_actions.deleting.insert("ses_1".into());
        s.session_actions.deleting.insert("ses_2".into());
        s.session_actions.deleting.insert("ses_3".into());
        s.session_actions
            .delete_writes
            .push(("ses_1".into(), None, true, backend.clone(), rx1));
        s.session_actions
            .delete_writes
            .push(("ses_2".into(), None, true, backend.clone(), rx2));
        s.session_actions
            .delete_writes
            .push(("ses_3".into(), None, true, backend.clone(), rx3));
        let _ = tx1.try_send(super::super::DeleteOutcome::Unauthorized);
        let _ = tx2.try_send(super::super::DeleteOutcome::Aborted);
        let _ = tx3.try_send(super::super::DeleteOutcome::Aborted);
        let _ = poll(s, tx);
        assert!(
            s.session_actions.deleting.is_empty(),
            "aborted bulk delete siblings must clear deleting markers"
        );
        assert_eq!(
            s.notifications.queued_messages().len(),
            1,
            "unauthorized bulk delete abort must not emit a spurious bulk-delete error notification"
        );
        assert!(
            s.screen.launcher().unwrap().authentication_required,
            "unauthorized delete outcome must actually trigger authentication handling"
        );
    });
}

#[test]
fn partial_and_same_tick_bulk_delete_flush_refresh_and_skip_siblings() {
    let mut rt = rune::Runtime::new(
        crate::init(),
        |_, _| rune::el(),
        (800.0, 600.0),
        rune::Env::new(true, 1.0),
    );
    let backend = Backend::unauthenticated("http://127.0.0.1:9999").unwrap();
    rt.update(|s, tx| {
        crate::gallery::shell::fixture(s);
        let project = s.screen.launcher().unwrap().project.clone().unwrap();
        let mut ui = workspace::Ui::new();
        ui.fixture_ready();
        s.workspace = Some(ui);
        if let Some(l) = s.screen.launcher_mut() {
            l.connection = Some(backend.clone());
            l.sessions = vec![
                Session {
                    id: "ses_1".into(),
                    title: "One".into(),
                },
                Session {
                    id: "ses_2".into(),
                    title: "Two".into(),
                },
                Session {
                    id: "ses_3".into(),
                    title: "Three".into(),
                },
            ];
            l.show_search = true;
            l.search.text = "ses".into();
        }
        workspace::opened(s, &project);
        fixture_favorites(s, &[]);
        crate::launcher::search::receive_fixture(
            s,
            vec![
                codenomad_client::catalog::Member {
                    session: Session {
                        id: "ses_1".into(),
                        title: "One".into(),
                    },
                    directory: project.path.clone(),
                    parent: None,
                    updated: 30,
                    archived: false,
                    interrupted_idle: None,
                },
                codenomad_client::catalog::Member {
                    session: Session {
                        id: "ses_2".into(),
                        title: "Two".into(),
                    },
                    directory: project.path.clone(),
                    parent: None,
                    updated: 20,
                    archived: false,
                    interrupted_idle: None,
                },
                codenomad_client::catalog::Member {
                    session: Session {
                        id: "ses_3".into(),
                        title: "Three".into(),
                    },
                    directory: project.path.clone(),
                    parent: None,
                    updated: 10,
                    archived: false,
                    interrupted_idle: None,
                },
            ],
        );
        assert!(crate::launcher::search::Search::confirmed(
            s,
            s.screen.launcher().unwrap()
        ));

        // Partial batch: ses_1 deletes on tick 1 while ses_2 is still in flight, then ses_2 fails.
        let (tx1, rx1) = codenomad_client::bounded(1);
        let (tx2, rx2) = codenomad_client::bounded(1);
        s.session_actions.deleting.insert("ses_1".into());
        s.session_actions.deleting.insert("ses_2".into());
        s.session_actions
            .delete_writes
            .push(("ses_1".into(), None, true, backend.clone(), rx1));
        s.session_actions
            .delete_writes
            .push(("ses_2".into(), None, true, backend.clone(), rx2));
        let _ = tx1.try_send(super::super::DeleteOutcome::Deleted);
        let _ = poll(s, tx);
        assert!(
            s.session_actions.delete_refresh_pending,
            "partial batch completion must record a pending deferred refresh"
        );
        assert!(
            crate::launcher::search::Search::confirmed(s, s.screen.launcher().unwrap()),
            "search results must stay confirmed until the batch finishes"
        );
        let _ = tx2.try_send(super::super::DeleteOutcome::Failed);
        let _ = poll(s, tx);
        assert!(
            !s.session_actions.delete_refresh_pending,
            "deferred refresh must flush when remaining batch items fail"
        );
        assert!(
            !crate::launcher::search::Search::confirmed(s, s.screen.launcher().unwrap()),
            "flushing deferred refresh must invalidate search results"
        );
    });
}
