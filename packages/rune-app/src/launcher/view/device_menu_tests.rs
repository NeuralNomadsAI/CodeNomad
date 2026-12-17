use super::*;
use crate::shell::tab_rename;
use rune_theme_codenomad::action_menu;

#[test]
fn device_menu_rename_keeps_remote_recents_untouched_with_or_without_an_open_tab() {
    let (mut s, _server) = browsing_studio();
    let l = s.screen.launcher().unwrap();
    let history = l.saved_server.as_ref().unwrap().recent_folders.clone();
    *history.lock().unwrap() = launcher::remote_recents::snapshot(serde_json::json!({
        "recentFolders":[{"path":"/open","projectName":"Remote"},{"path":"/closed","projectName":"Remote"}]
    }));
    for path in ["/open", "/closed"] {
        launcher::menus::remember_recent(&mut s, path, 123);
    }
    let project = crate::catalog::Project {
        id: "studio-project".into(),
        path: "/open".into(),
        temporary: false,
    };
    s.screen.launcher_mut().unwrap().project = Some(project.clone());
    workspace::opened(&mut s, &project);
    let mut rt = rune::Runtime::new(s, crate::view, (1120.0, 760.0), rune::Env::default());
    rt.update(workspace::new_tab);
    rt.frame(0.0);
    rt.frame(0.02);
    for (path, name) in [("/closed", "Closed device"), ("/open", "Open device")] {
        let entry = recent::collect_recent_entries(&rt.state)
            .into_iter()
            .find(|e| e.path == path)
            .unwrap();
        assert_eq!(entry.open_tab_key.is_some(), path == "/open");
        for action in ["trigger", "item:rename"] {
            let (x, y) = rt.find(&format!("{}:{action}", entry.menu_key())).unwrap();
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(0.02);
        }
        rt.update(|s, tx| {
            action_menu::poll(s, launcher::recent_menu_state, tx);
        });
        rt.frame(0.02);
        assert!(tab_rename::is_open(&rt.state));
        rt.key(rune::KeyEvent {
            key: rune::Key::Text(name.into()),
            mods: Default::default(),
        });
        rt.frame(0.02);
        rt.update(tab_rename::commit);
        rt.frame(0.02);
        assert!(
            recent::collect_recent_entries(&rt.state)
                .iter()
                .any(|e| e.path == path && e.display_name == name)
        );
        if let Some(tab) = entry.open_tab_key {
            assert!(
                rt.state
                    .workspace
                    .as_ref()
                    .unwrap()
                    .inactive_recent_target(&tab)
                    .is_some()
            );
            assert_eq!(
                workspace::tab_rename_seed(&rt.state, &tab).as_deref(),
                Some(name)
            );
        }
        assert!(rt.state.screen.launcher().unwrap().recent_writes.is_empty());
    }
    assert!(
        history
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .folders
            .iter()
            .all(|row| row["projectName"] == "Remote")
    );
}
