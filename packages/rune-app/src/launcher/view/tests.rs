use super::*;
use rune::{Env, Runtime};

mod browse_sources;
mod focus_and_fields;
mod home_recents;
mod recent_tabs;
mod saved_server_auth;
mod saved_server_browse;
mod stacked_browse;

fn launcher_state() -> State {
    let mut s = crate::init();
    s.screen = crate::Screen::Launcher(Box::new(launcher::Launcher::fixture()));
    s
}

fn holding_backend() -> crate::backend::Backend {
    static LISTENER: std::sync::OnceLock<std::net::TcpListener> = std::sync::OnceLock::new();
    let listener = LISTENER.get_or_init(|| std::net::TcpListener::bind("127.0.0.1:0").unwrap());
    let addr = listener.local_addr().unwrap();
    crate::backend::Backend::unauthenticated(&format!("http://{addr}/")).unwrap()
}

pub(super) fn connected_home_state() -> State {
    let mut s = launcher_state();
    let mut ui = workspace::Ui::new();
    ui.fixture_ready();
    s.workspace = Some(ui);
    let backend = holding_backend();
    let open_project = crate::catalog::Project {
        id: "p-alpha".into(),
        path: "/Users/alice/work/alpha".into(),
        temporary: false,
    };
    let closed_project = crate::catalog::Project {
        id: "p-beta".into(),
        path: "/Users/alice/work/beta".into(),
        temporary: false,
    };
    if let Some(l) = s.screen.launcher_mut() {
        l.connection = Some(backend);
        l.server_id = Some("srv-1".into());
        l.projects = vec![open_project.clone(), closed_project];
        l.project = Some(open_project.clone());
    }
    workspace::opened(&mut s, &open_project);
    settings::fixture_state(
        &mut s,
        serde_json::json!({
            "recentFolders": [
                { "path": "/Users/alice/work/alpha", "lastAccessed": 5000 },
                { "path": "/Users/alice/work/beta", "lastAccessed": 4000 }
            ]
        }),
    );
    let mut rt = Runtime::new(s, crate::view, (1040.0, 720.0), Env::new(false, 1.0));
    rt.update(workspace::new_tab);
    rt.state
}
