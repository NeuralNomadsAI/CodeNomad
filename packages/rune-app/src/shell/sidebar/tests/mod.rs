mod actions;
mod paging_and_shell;
mod projection_cache;
mod row_interaction;
mod status_badges;
mod surfaces;
mod tree_and_archive;

use crate::{
    State, backend::Backend, catalog::Session, gallery::shell::fixture, init, strings, workspace,
};
use rune::{Cx, El, Runtime};
use serde_json::Value;

fn english(s: &State, cx: &mut Cx<State>) -> El {
    strings::with_locale("en", || crate::view(s, cx))
}

fn english_shell(s: &State, cx: &mut Cx<State>) -> El {
    strings::with_locale("en", || crate::shell::view(s, cx, |_, _| rune::col()))
}

fn hebrew(s: &State, cx: &mut Cx<State>) -> El {
    strings::with_locale("he", || crate::view(s, cx))
}

fn settle(rt: &mut Runtime<State>) {
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
}

fn click(rt: &mut Runtime<State>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing key {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(rt);
}

fn find_node<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    if value.get("key").and_then(Value::as_str) == Some(key) {
        return Some(value);
    }
    if let Some(children) = value.get("children").and_then(Value::as_array) {
        for child in children {
            if let Some(found) = find_node(child, key) {
                return Some(found);
            }
        }
    }
    None
}

fn test_backend(project_id: &str, session_id: &str) -> Backend {
    Backend {
        workspace: project_id.into(),
        session: session_id.into(),
        ..Backend::unauthenticated("http://127.0.0.1:9/").unwrap()
    }
}

fn ready_agent(state: &State, project_id: &str, session_id: &str) -> crate::agent::Ui {
    let mut ui = crate::agent::Ui::new(crate::agent::start(
        test_backend(project_id, session_id),
        state.wake.clone(),
    ));
    ui.fixture_ready();
    ui
}

fn ready_project_state() -> State {
    let mut state = init();
    fixture(&mut state);
    let project = state.screen.launcher().unwrap().project.clone().unwrap();
    let backend = test_backend(&project.id, "session");
    let mut ui = workspace::Ui::new();
    ui.mark_ready();
    state.workspace = Some(ui);
    workspace::opened(&mut state, &project);
    let _ = workspace::bound(&mut state, &backend);
    let launcher = state.screen.launcher_mut().unwrap();
    launcher.sessions = vec![
        Session {
            id: "session".into(),
            title: "Active conversation with a very long title for truncation tooltip".into(),
        },
        Session {
            id: "second".into(),
            title: String::new(),
        },
    ];
    state
}
