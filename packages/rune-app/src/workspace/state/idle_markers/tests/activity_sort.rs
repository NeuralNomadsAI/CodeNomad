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
        crate::shell::sidebar::visible_session_ids_for_test(&state),
        ["ses_a", "ses_b"]
    );

    let apply = |state: &mut crate::State, hints: VecDeque<SessionActivityHint>| {
        let mut ui = state.workspace.take().unwrap();
        let changed = super::super::hints::apply_hints(&mut ui, state, 0, 1, hints, 1.0, true);
        state.workspace = Some(ui);
        changed
    };

    assert!(apply(
        &mut state,
        VecDeque::from([
            hint("ws1", "ses_b", SessionActivityKind::Working, Some(2000)),
            hint("ws1", "ses_b", SessionActivityKind::Idle, Some(2500)),
        ]),
    ));
    assert_eq!(conn.cached_session_updated(&project, "ses_b"), 2500);
    assert_eq!(
        conn.cached_session_directory(&project, "ses_b").as_deref(),
        Some("/repo")
    );
    assert_eq!(
        crate::shell::sidebar::visible_session_ids_for_test(&state),
        ["ses_b", "ses_a"]
    );

    assert!(apply(
        &mut state,
        VecDeque::from([
            hint("ws1", "ses_a", SessionActivityKind::Working, Some(3000)),
            hint("ws1", "ses_a", SessionActivityKind::Idle, Some(3500)),
        ]),
    ));
    assert_eq!(
        crate::shell::sidebar::visible_session_ids_for_test(&state),
        ["ses_a", "ses_b"]
    );

    state.screen.launcher_mut().unwrap().authentication_required = true;
    assert!(apply(
        &mut state,
        VecDeque::from([hint("ws1", "ses_b", SessionActivityKind::Idle, Some(9000))]),
    ));
    assert_eq!(conn.cached_session_updated(&project, "ses_b"), 2500);
    assert_eq!(
        crate::shell::sidebar::visible_session_ids_for_test(&state),
        ["ses_a", "ses_b"]
    );
}
