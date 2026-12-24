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
    let project = s.screen.launcher().unwrap().project.clone().unwrap();
    s.session_actions.deleting.insert(id.into());
    s.session_actions
        .delete_writes
        .push(super::deletion::Write {
            id: id.into(),
            project,
            title: id.into(),
            bulk,
            backend: backend.clone(),
            outcome,
        });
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
