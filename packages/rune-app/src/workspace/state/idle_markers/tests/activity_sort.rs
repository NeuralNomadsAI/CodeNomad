use crate::{
    catalog::{Project, Session},
    shell::session_actions::{self, SessionSort},
    workspace::Ui,
};
use codenomad_client::stream::{CatalogueWatch, SessionActivityHint, SessionActivityKind};
use std::collections::VecDeque;

fn hint(
    ws: &str,
    session: &str,
    kind: SessionActivityKind,
    updated: Option<u64>,
) -> SessionActivityHint {
    SessionActivityHint {
        workspace: ws.into(),
        session: session.into(),
        kind,
        observed: 1,
        directory: None,
        updated,
    }
}

#[test]
fn live_execution_hints_advance_session_meta_and_reorder_closed_sidebar() {
    let mut state = crate::init();
    crate::gallery::shell::fixture(&mut state);
    let conn = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    let project = Project {
        id: "ws1".into(),
        path: "/repo".into(),
        temporary: false,
    };
    conn.client.record_session_meta(
        &project.id,
        [
            ("ses_a".to_owned(), "/repo".to_owned(), 1000),
            ("ses_b".to_owned(), "/repo".to_owned(), 900),
        ],
    );
    let (watch, _task) = CatalogueWatch::new(conn.clone(), state.wake.clone());
    if let Some(l) = state.screen.launcher_mut() {
        l.connection = Some(conn.clone());
        l.catalogue_watch = Some(watch);
        l.project = Some(project.clone());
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
    session_actions::seed_favorites_for_test(&mut state, &[]);
    assert_eq!(session_actions::sort_by(&state), SessionSort::Activity);

    let mut ui = Ui::new();
    ui.mark_ready();
    ui.entries[0].project = Some(project.clone());
    ui.entries[0].binding = Some(conn.clone());
    state.workspace = Some(ui);

    assert_eq!(
        crate::shell::visible_session_ids_for_test(&state),
        ["ses_a", "ses_b"]
    );

    let apply = |state: &mut crate::State, hints: VecDeque<SessionActivityHint>| {
        let mut ui = state.workspace.take().unwrap();
        let changed = super::super::hints::apply_hints(&mut ui, state, 0, 1, hints, 1.0, true);
        state.workspace = Some(ui);
        changed
    };

    // Start boundary on ses_b advances updated and lifts ses_b above ses_a.
    assert!(apply(
        &mut state,
        VecDeque::from([hint(
            "ws1",
            "ses_b",
            SessionActivityKind::Working,
            Some(2000)
        )]),
    ));
    assert_eq!(conn.cached_session_updated(&project, "ses_b"), 2000);
    assert_eq!(
        conn.cached_session_directory(&project, "ses_b").as_deref(),
        Some("/repo")
    );
    assert_eq!(
        crate::shell::visible_session_ids_for_test(&state),
        ["ses_b", "ses_a"]
    );

    // Start boundary on ses_a lifts ses_a back above ses_b.
    assert!(apply(
        &mut state,
        VecDeque::from([hint(
            "ws1",
            "ses_a",
            SessionActivityKind::Working,
            Some(3000)
        )]),
    ));
    assert_eq!(
        crate::shell::visible_session_ids_for_test(&state),
        ["ses_a", "ses_b"]
    );

    // 20 consecutive step events on already-working ses_b leave version and order unchanged.
    let version_before_steps = conn.client.session_meta_version();
    let steps: VecDeque<_> = (0..20)
        .map(|_| hint("ws1", "ses_b", SessionActivityKind::Working, None))
        .collect();
    assert!(apply(&mut state, steps));
    assert_eq!(conn.client.session_meta_version(), version_before_steps);
    assert_eq!(
        crate::shell::visible_session_ids_for_test(&state),
        ["ses_a", "ses_b"]
    );

    // End boundary on ses_b bumps version and lifts ses_b above ses_a.
    assert!(apply(
        &mut state,
        VecDeque::from([hint("ws1", "ses_b", SessionActivityKind::Idle, Some(4000))]),
    ));
    assert!(conn.client.session_meta_version() > version_before_steps);
    assert_eq!(
        crate::shell::visible_session_ids_for_test(&state),
        ["ses_b", "ses_a"]
    );

    // Older/unchanged timestamp does not bump session_meta_version or mutate meta.
    let version_before_stale = conn.client.session_meta_version();
    assert!(apply(
        &mut state,
        VecDeque::from([hint("ws1", "ses_b", SessionActivityKind::Idle, Some(3500))]),
    ));
    assert_eq!(conn.client.session_meta_version(), version_before_stale);
    assert_eq!(conn.cached_session_updated(&project, "ses_b"), 4000);
    assert!(!conn.client.record_session_meta(
        &project.id,
        [("ses_b".to_owned(), "/repo".to_owned(), 4000)]
    ));

    // End boundary on ses_a lifts ses_a above ses_b; auth fence blocks further updates.
    assert!(apply(
        &mut state,
        VecDeque::from([hint("ws1", "ses_a", SessionActivityKind::Idle, Some(5000))]),
    ));
    assert_eq!(
        crate::shell::visible_session_ids_for_test(&state),
        ["ses_a", "ses_b"]
    );
    state.screen.launcher_mut().unwrap().authentication_required = true;
    assert!(apply(
        &mut state,
        VecDeque::from([hint("ws1", "ses_b", SessionActivityKind::Idle, Some(9000))]),
    ));
    assert_eq!(conn.cached_session_updated(&project, "ses_b"), 4000);
    assert_eq!(
        crate::shell::visible_session_ids_for_test(&state),
        ["ses_a", "ses_b"]
    );
}
