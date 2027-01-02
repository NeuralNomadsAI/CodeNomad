use super::{ready_project_state, test_backend};
use crate::{
    catalog::Session,
    shell::{
        session_actions::{self, SessionSort},
        sidebar::projection::visible_rows_with_options,
    },
    workspace,
};
use codenomad_client::http::ChildSession;
use std::rc::Rc;

fn ids(s: &crate::State) -> Vec<String> {
    visible_rows_with_options(s, s.screen.launcher().unwrap(), &[])
        .0
        .iter()
        .map(|row| row.id.clone())
        .collect()
}

#[test]
fn closed_activity_sort_invalidates_cache_reorders_roots_and_matches_empty_search() {
    let mut s = ready_project_state();
    let project = s.screen.launcher().unwrap().project.clone().unwrap();
    let backend = test_backend(&project.id, "session");
    backend.client.record_session_meta(
        &project.id,
        [
            ("ses_a".to_owned(), "/repo".to_owned(), 1_798_842_324_458),
            ("ses_b".to_owned(), "/repo".to_owned(), 1_798_842_320_000),
        ],
    );
    {
        let l = s.screen.launcher_mut().unwrap();
        l.connection = Some(backend.clone());
        l.show_search = false;
        l.sessions = vec![
            Session {
                id: "ses_a".into(),
                title: "A".into(),
            },
            Session {
                id: "ses_b".into(),
                title: "B".into(),
            },
        ];
    }
    session_actions::seed_favorites_for_test(&mut s, &[]);
    assert_eq!(session_actions::sort_by(&s), SessionSort::Activity);

    let (initial, _) = visible_rows_with_options(&s, s.screen.launcher().unwrap(), &[]);
    assert_eq!(
        initial.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
        ["ses_a", "ses_b"]
    );
    let (hit, _) = visible_rows_with_options(&s, s.screen.launcher().unwrap(), &[]);
    assert!(Rc::ptr_eq(&initial, &hit));

    backend.client.record_session_meta(
        &project.id,
        [("ses_b".to_owned(), "/repo".to_owned(), 1_798_842_326_815)],
    );
    let (reordered, _) = visible_rows_with_options(&s, s.screen.launcher().unwrap(), &[]);
    assert!(!Rc::ptr_eq(&initial, &reordered));
    assert_eq!(
        reordered.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
        ["ses_b", "ses_a"]
    );

    s.screen.launcher_mut().unwrap().show_search = true;
    assert_eq!(ids(&s), ["ses_b", "ses_a"]);
    s.screen.launcher_mut().unwrap().show_search = false;
    assert_eq!(ids(&s), ["ses_b", "ses_a"]);

    backend.client.record_session_meta(
        &project.id,
        [("ses_a".to_owned(), "/repo".to_owned(), 1_798_842_329_000)],
    );
    assert_eq!(ids(&s), ["ses_a", "ses_b"]);
}

#[test]
fn closed_activity_sort_bubbles_unarchived_child_activity_and_keeps_priority_order() {
    let mut s = ready_project_state();
    let project = s.screen.launcher().unwrap().project.clone().unwrap();
    let backend = test_backend(&project.id, "session");
    backend.client.record_session_meta(
        &project.id,
        [
            ("ses_a".to_owned(), "/repo".to_owned(), 500),
            ("ses_b".to_owned(), "/repo".to_owned(), 100),
            ("ses_b_child".to_owned(), "/repo".to_owned(), 200),
            ("ses_b_old".to_owned(), "/repo".to_owned(), 150),
            ("ses_b_arch".to_owned(), "/repo".to_owned(), 900),
        ],
    );
    backend.client.record_session_children(
        &project.id,
        [
            ChildSession {
                id: "ses_b_child".into(),
                title: "Child".into(),
                parent_id: "ses_b".into(),
                updated: 200,
            },
            ChildSession {
                id: "ses_b_old".into(),
                title: "Old child".into(),
                parent_id: "ses_b".into(),
                updated: 150,
            },
            ChildSession {
                id: "ses_b_arch".into(),
                title: "Archived child".into(),
                parent_id: "ses_b".into(),
                updated: 900,
            },
        ],
    );
    backend
        .client
        .set_session_archived_flag(&project.id, "ses_b_arch", true);
    {
        let l = s.screen.launcher_mut().unwrap();
        l.connection = Some(backend.clone());
        l.show_search = false;
        l.sessions = vec![
            Session {
                id: "ses_a".into(),
                title: "A".into(),
            },
            Session {
                id: "ses_b".into(),
                title: "B".into(),
            },
        ];
    }
    session_actions::seed_favorites_for_test(&mut s, &[]);

    assert_eq!(ids(&s), ["ses_a", "ses_b"]);

    backend.client.record_session_meta(
        &project.id,
        [("ses_b_old".to_owned(), "/repo".to_owned(), 700)],
    );
    assert_eq!(ids(&s), ["ses_b", "ses_a"]);

    session_actions::toggle_expanded(&mut s, "ses_b".into());
    assert_eq!(ids(&s), ["ses_b", "ses_b_old", "ses_b_child", "ses_a"]);

    session_actions::seed_favorites_for_test(&mut s, &["ses_a"]);
    assert_eq!(ids(&s)[0], "ses_a");

    workspace::fixture_session_marker(
        &mut s,
        "ses_b",
        None,
        workspace::SessionRowStatus::NeedsInput,
    );
    assert_eq!(ids(&s)[0], "ses_b");
    assert_eq!(ids(&s)[3], "ses_a");
}
