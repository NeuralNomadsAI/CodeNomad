use crate::{
    State, backend::Backend, catalog::Session, gallery::shell::fixture, init, strings, workspace,
};
use rune::{Env, Runtime};

mod bulk_delete;
mod deletion;
mod dialogs_and_expansion;
mod favorites_retries;
mod favorites_sync;
mod pending_deletion;
mod quota_wait;

fn state_with_sessions(base: &str) -> State {
    let mut s = init();
    fixture(&mut s);
    let project = s.screen.launcher().unwrap().project.clone().unwrap();
    let backend = Backend::unauthenticated(base).unwrap();
    let mut ui = workspace::Ui::new();
    ui.mark_ready();
    s.workspace = Some(ui);
    workspace::opened(&mut s, &project);
    let _ = workspace::bound(&mut s, &backend);
    if let Some(l) = s.screen.launcher_mut() {
        l.connection = Some(backend);
        l.sessions = vec![
            Session {
                id: "first".into(),
                title: "First".into(),
            },
            Session {
                id: "second".into(),
                title: "Second".into(),
            },
        ];
    }
    s
}

/// A deletion already under way, as the confirmation records it.
fn under_way(
    s: &mut State,
    id: &str,
    bulk: bool,
    backend: &Backend,
    outcome: codenomad_client::Receiver<super::DeleteOutcome>,
) {
    let launcher = s.screen.launcher().unwrap();
    let project = launcher.project.clone().unwrap();
    let owner = super::deletion::scope_of(launcher).unwrap();
    s.session_actions.deletions.push(super::deletion::Deletion {
        id: id.into(),
        hidden: vec![id.into()],
        owner,
        project,
        backend: backend.clone(),
        title: id.into(),
        batch: bulk.then(|| super::deletion::Batch {
            number: 1,
            family: id.into(),
        }),
        confirmed: None,
        stage: super::deletion::Stage::Sent(outcome),
    });
}

/// A deletion of the same bulk still waiting behind `family`'s.
fn waiting(s: &mut State, id: &str, family: &str, backend: &Backend) {
    let (_, outcome) = codenomad_client::bounded(1);
    under_way(s, id, true, backend, outcome);
    let deletion = s.session_actions.deletions.last_mut().unwrap();
    deletion.stage = super::deletion::Stage::Waiting;
    deletion.batch.as_mut().unwrap().family = family.into();
}

fn chat_runtime_with_sidebar(base: &str) -> Runtime<State> {
    let mut s = state_with_sessions(base);
    s.screen.show_chat();
    let mut rt = Runtime::new(
        s,
        |s, cx| strings::with_locale("en", || crate::view(s, cx)),
        (1280.0, 800.0),
        Env::new(true, 1.0),
    );
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        rt.state.shell.visible(0),
        "sidebar must be visible in fixture"
    );
    rt
}
