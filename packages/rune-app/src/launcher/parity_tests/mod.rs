//! Home launcher parity tests for recent folders, badges, Clone, and Disconnected modals.
mod clone_dialog;
mod disconnected_modal;
mod recents;
mod selection;

use crate::{State, backend::Backend, catalog::Project, launcher, shell, workspace};
use rune::{Env, Key, KeyEvent, Mods, Runtime};

fn settle(rt: &mut Runtime<State>) {
    for _ in 0..8 {
        rt.update(|s, tx| {
            let _ = shell::poll(s, tx);
            let _ = launcher::poll(s, tx);
        });
        rt.frame(1.0 / 60.0);
    }
}

fn click(rt: &mut Runtime<State>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing key: {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(rt);
}

fn send_key(rt: &mut Runtime<State>, key: Key, mods: Mods) {
    let event = KeyEvent { key, mods };
    rt.key(event.clone());
    settle(rt);
    rt.key_up(event);
}

fn base_home_state() -> State {
    let mut s = crate::init();
    s.screen = crate::screen::Screen::Launcher(Box::new(launcher::Launcher::fixture()));
    let mut ui = workspace::Ui::new();
    ui.fixture_ready();
    s.workspace = Some(ui);
    let backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    let alpha = Project {
        id: "p-alpha".into(),
        path: "/Users/alice/work/alpha".into(),
        temporary: false,
    };
    if let Some(l) = s.screen.launcher_mut() {
        l.connection = Some(backend);
        l.server_id = Some("srv-parity".into());
        l.projects = vec![alpha.clone()];
        l.project = Some(alpha.clone());
    }
    workspace::opened(&mut s, &alpha);
    let mut rt = Runtime::new(s, crate::view, (1280.0, 800.0), Env::new(false, 1.0));
    rt.update(workspace::new_tab);
    rt.state
}
