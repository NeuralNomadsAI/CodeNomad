use super::{english, ready_project_state, settle, test_backend};
use crate::{
    catalog::Session,
    scroll_hover::HOVER_SESSION_LIST,
    shell::{
        session_actions::{self, SessionSort},
        sidebar::{projection::visible_rows_with_options, visible_session_ids},
    },
    workspace,
};
use codenomad_client::http::ChildSession;
use rune::{Env, Runtime};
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

fn two_session_runtime() -> (
    Runtime<crate::State>,
    crate::catalog::Project,
    crate::backend::Backend,
) {
    let mut s = ready_project_state();
    let project = s.screen.launcher().unwrap().project.clone().unwrap();
    let backend = test_backend(&project.id, "session");
    backend.client.record_session_meta(
        &project.id,
        [
            ("ses_a".to_owned(), "/repo".to_owned(), 1000),
            ("ses_b".to_owned(), "/repo".to_owned(), 900),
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
    let mut rt = Runtime::new(s, english, (1280.0, 900.0), Env::new(true, 1.0));
    settle(&mut rt);
    (rt, project, backend)
}

fn row_y(rt: &Runtime<crate::State>, id: &str) -> f32 {
    rt.find(&format!("session-row-{id}")).expect(id).1
}

#[test]
fn closed_activity_sort_reorders_immediately_while_pointer_hovers_list() {
    let (mut rt, project, backend) = two_session_runtime();
    assert!(row_y(&rt, "ses_a") < row_y(&rt, "ses_b"));
    assert_eq!(visible_session_ids(&rt.state), ["ses_a", "ses_b"]);

    let list_rect = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("session-list"))
        .expect("session-list")
        .rect;
    let row_a = rt.find("session-row-ses_a").expect("session-row-ses_a");
    rt.pointer_move(row_a.0, row_a.1);
    settle(&mut rt);
    assert_ne!(
        rt.state.tool_diff_preferences.hovered_other_scrollers & HOVER_SESSION_LIST,
        0
    );

    // Start boundary on ses_b lifts it immediately even while hovering a row.
    backend.client.record_session_meta(
        &project.id,
        [("ses_b".to_owned(), "/repo".to_owned(), 2000)],
    );
    rt.update(|s, _| {
        workspace::fixture_session_marker(s, "ses_b", None, workspace::SessionRowStatus::Working);
    });
    settle(&mut rt);
    assert_ne!(
        rt.state.tool_diff_preferences.hovered_other_scrollers & HOVER_SESSION_LIST,
        0
    );
    assert!(row_y(&rt, "ses_b") < row_y(&rt, "ses_a"));
    assert_eq!(visible_session_ids(&rt.state), ["ses_b", "ses_a"]);

    // End boundary on ses_a lifts it immediately while hovering empty list space.
    rt.pointer_move(
        list_rect[0] + list_rect[2] * 0.5,
        list_rect[1] + list_rect[3] - 20.0,
    );
    settle(&mut rt);
    assert_ne!(
        rt.state.tool_diff_preferences.hovered_other_scrollers & HOVER_SESSION_LIST,
        0
    );
    backend.client.record_session_meta(
        &project.id,
        [("ses_a".to_owned(), "/repo".to_owned(), 3000)],
    );
    rt.update(|s, _| {
        workspace::fixture_session_marker(s, "ses_a", None, workspace::SessionRowStatus::Idle);
    });
    settle(&mut rt);
    assert!(row_y(&rt, "ses_a") < row_y(&rt, "ses_b"));
    assert_eq!(visible_session_ids(&rt.state), ["ses_a", "ses_b"]);
}

#[test]
fn closed_activity_sort_preserves_zero_timestamp_order_and_lifts_live_archived_child() {
    let mut s = ready_project_state();
    let project = s.screen.launcher().unwrap().project.clone().unwrap();
    let backend = test_backend(&project.id, "session");
    {
        let l = s.screen.launcher_mut().unwrap();
        l.connection = Some(backend.clone());
        l.show_search = false;
        l.sessions = vec![
            Session {
                id: "ses_first".into(),
                title: "First".into(),
            },
            Session {
                id: "ses_second".into(),
                title: "Second".into(),
            },
        ];
    }
    session_actions::seed_favorites_for_test(&mut s, &[]);
    assert_eq!(ids(&s), ["ses_first", "ses_second"]);

    // Live archived child lifts its parent's branch activity above an older unarchived sibling.
    backend.client.record_session_meta(
        &project.id,
        [
            ("ses_first".to_owned(), "/repo".to_owned(), 1000),
            ("ses_second".to_owned(), "/repo".to_owned(), 500),
        ],
    );
    backend.client.record_session_children(
        &project.id,
        [ChildSession {
            id: "ses_second_arch".into(),
            title: "Archived live child".into(),
            parent_id: "ses_second".into(),
            updated: 3000,
        }],
    );
    backend
        .client
        .set_session_archived_flag(&project.id, "ses_second_arch", true);
    workspace::fixture_session_marker(
        &mut s,
        "ses_second_arch",
        Some("ses_second"),
        workspace::SessionRowStatus::Working,
    );
    assert_eq!(ids(&s), ["ses_second", "ses_first"]);
}
