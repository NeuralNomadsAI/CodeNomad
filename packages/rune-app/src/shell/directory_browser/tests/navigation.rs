use super::super::*;
use super::{
    click, english, fs_reply, send_key, settle, spawn_filesystem_server, state_with_backend,
    wait_until,
};
use crate::catalog::Project;
use rune::{Key, Mods};
use serde_json::json;
use std::{
    cell::RefCell,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

#[test]
fn browse_sort_navigate_parent_home_direct_path_and_select_callback() {
    let base = spawn_filesystem_server(|path| match path {
        None | Some("/home/dev") => fs_reply(
            "/home/dev",
            Some("/home"),
            Some("/home/dev"),
            "absolute",
            json!([
                { "name": "zeta", "path": "/home/dev/zeta", "type": "directory" },
                { "name": "Alpha", "path": "/home/dev/Alpha", "type": "directory" },
                { "name": "readme.md", "path": "/home/dev/readme.md", "type": "file" }
            ]),
        ),
        Some("/home/dev/Alpha") => fs_reply(
            "/home/dev/Alpha",
            Some("/home/dev"),
            Some("/home/dev"),
            "absolute",
            json!([
                { "name": "nested", "path": "/home/dev/Alpha/nested", "type": "directory" }
            ]),
        ),
        Some("/home") => fs_reply(
            "/home",
            Some("/"),
            Some("/home/dev"),
            "absolute",
            json!([
                { "name": "dev", "path": "/home/dev", "type": "directory" }
            ]),
        ),
        Some("/custom/repo") => fs_reply(
            "/custom/repo",
            Some("/custom"),
            Some("/home/dev"),
            "absolute",
            json!([]),
        ),
        _ => (404, json!({ "error": "not found" })),
    });

    let mut rt = state_with_backend(&base, english);
    let chosen: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let chosen_cb = chosen.clone();

    rt.update(|s, tx| {
        assert!(open_with_callback(
            s,
            Some("/nonexistent/seed".into()),
            Some("project-tabs-new".into()),
            Some(Rc::new(move |_, path, _| {
                *chosen_cb.borrow_mut() = Some(path);
            })),
            tx,
        ));
    });

    // Initial seed 404s -> falls back to default server listing (/home/dev) and sorts folders.
    wait_until(&mut rt, |rt| {
        !rt.state.shell.directory_browser.is_loading()
            && current_path_for_test(&rt.state) == "/home/dev"
    });
    assert_eq!(
        rt.state
            .shell
            .directory_browser
            .folders
            .iter()
            .map(|f| f.name.as_str())
            .collect::<Vec<_>>(),
        vec!["Alpha", "zeta"]
    );
    // Home button is disabled while already at home.
    let home_btn = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some(HOME_BUTTON))
        .expect("home button");
    assert!(!home_btn.focusable);

    // Click first sorted folder ("Alpha").
    click(&mut rt, &folder_row_key(0));
    wait_until(&mut rt, |rt| {
        !rt.state.shell.directory_browser.is_loading()
            && current_path_for_test(&rt.state) == "/home/dev/Alpha"
    });

    // Parent button navigates up to /home/dev, then up again to /home.
    click(&mut rt, PARENT_BUTTON);
    wait_until(&mut rt, |rt| {
        !rt.state.shell.directory_browser.is_loading()
            && current_path_for_test(&rt.state) == "/home/dev"
    });
    click(&mut rt, UP_ROW);
    wait_until(&mut rt, |rt| {
        !rt.state.shell.directory_browser.is_loading()
            && current_path_for_test(&rt.state) == "/home"
    });

    // Home button returns to /home/dev.
    click(&mut rt, HOME_BUTTON);
    wait_until(&mut rt, |rt| {
        !rt.state.shell.directory_browser.is_loading()
            && current_path_for_test(&rt.state) == "/home/dev"
    });

    // Direct path entry + Enter navigates to /custom/repo (empty folder state).
    rt.update(|s, _| set_path_input_for_test(s, "/custom/repo"));
    settle(&mut rt);
    send_key(&mut rt, Key::Enter, Mods::default());
    wait_until(&mut rt, |rt| {
        !rt.state.shell.directory_browser.is_loading()
            && current_path_for_test(&rt.state) == "/custom/repo"
    });
    assert!(rt.state.shell.directory_browser.folders.is_empty());

    // Confirming opens /custom/repo through callback and closes dialog.
    click(&mut rt, OPEN_BUTTON);
    assert!(!is_open(&rt.state));
    assert_eq!(chosen.borrow().as_deref(), Some("/custom/repo"));
}

#[test]
fn keyboard_navigation_escape_restore_focus_and_error_retry_work() {
    let attempts = Arc::new(AtomicUsize::new(0));
    let attempts_srv = attempts.clone();
    let base = spawn_filesystem_server(move |path| match path {
        None => {
            if attempts_srv.fetch_add(1, Ordering::SeqCst) == 0 {
                (500, json!({ "error": "boom" }))
            } else {
                fs_reply(
                    "/srv",
                    Some("/"),
                    Some("/srv"),
                    "absolute",
                    json!([
                        { "name": "app", "path": "/srv/app", "type": "directory" },
                        { "name": "docs", "path": "/srv/docs", "type": "directory" }
                    ]),
                )
            }
        }
        Some("/srv/app") => fs_reply(
            "/srv/app",
            Some("/srv"),
            Some("/srv"),
            "absolute",
            json!([]),
        ),
        _ => (404, json!({ "error": "missing" })),
    });

    let mut rt = state_with_backend(&base, english);
    rt.update(|s, tx| {
        if let Some(l) = s.screen.launcher_mut() {
            l.project = None;
            l.folder = TextEdit::new("");
        }
        tx.focus("project-tabs-new", true);
    });
    settle(&mut rt);
    rt.update(|s, tx| {
        assert!(open(s, None, tx));
    });
    wait_until(&mut rt, |rt| {
        !rt.state.shell.directory_browser.is_loading()
            && rt.state.shell.directory_browser.error.is_some()
    });
    assert!(rt.find(RETRY_BUTTON).is_some());

    // Retry loads /srv cleanly.
    click(&mut rt, RETRY_BUTTON);
    wait_until(&mut rt, |rt| {
        !rt.state.shell.directory_browser.is_loading() && current_path_for_test(&rt.state) == "/srv"
    });

    // ArrowDown twice selects "app" (0 = Parent "..", 1 = "app"), Enter navigates into /srv/app.
    send_key(&mut rt, Key::Down, Mods::default());
    assert_eq!(
        rt.state.shell.directory_browser.selected,
        Some(RowSelection::Parent)
    );
    send_key(&mut rt, Key::Down, Mods::default());
    assert_eq!(
        rt.state.shell.directory_browser.selected,
        Some(RowSelection::Folder(0))
    );
    send_key(&mut rt, Key::Enter, Mods::default());
    wait_until(&mut rt, |rt| {
        !rt.state.shell.directory_browser.is_loading()
            && current_path_for_test(&rt.state) == "/srv/app"
    });

    // Escape closes dialog and restores focus to trigger.
    send_key(&mut rt, Key::Escape, Mods::default());
    assert!(!is_open(&rt.state));
    let focused = rt
        .elements()
        .into_iter()
        .find(|el| el.focused)
        .and_then(|el| el.key);
    assert_eq!(focused.as_deref(), Some("project-tabs-new"));
}

#[test]
fn projects_retry_reloads_failed_clicked_child() {
    let attempts = Arc::new(AtomicUsize::new(0));
    let count = attempts.clone();
    let base = spawn_filesystem_server(move |path| match path {
        Some("/work/sub") if count.fetch_add(1, Ordering::SeqCst) == 0 => (500, json!({})),
        Some("/work/sub") => fs_reply("/work/sub", Some("/work"), None, "absolute", json!([])),
        _ => fs_reply(
            "/work",
            Some("/"),
            None,
            "absolute",
            json!([{"name":"sub","path":"/work/sub","type":"directory"}]),
        ),
    });
    let mut rt = state_with_backend(&base, english);
    rt.update(|s, tx| {
        assert!(open(s, Some("/work".into()), tx));
    });
    wait_until(&mut rt, |rt| !rt.state.shell.directory_browser.is_loading());
    click(&mut rt, &folder_row_key(0));
    wait_until(&mut rt, |rt| {
        rt.state.shell.directory_browser.error.is_some()
    });
    click(&mut rt, RETRY_BUTTON);
    wait_until(&mut rt, |rt| !rt.state.shell.directory_browser.is_loading());
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
    assert_eq!(current_path_for_test(&rt.state), "/work/sub");
}

#[test]
fn confirming_already_open_folder_opens_second_tab() {
    let base = spawn_filesystem_server(|_| {
        fs_reply(
            "/work/beta",
            Some("/work"),
            Some("/work"),
            "absolute",
            json!([]),
        )
    });
    let mut rt = state_with_backend(&base, english);
    // Open a second tab for /work/beta, then switch back to tab 0 (/work/alpha).
    rt.update(|s, tx| {
        workspace::new_tab(s, tx);
        let beta = Project {
            id: "project-1".into(),
            path: "/work/beta".into(),
            temporary: false,
        };
        if let Some(l) = s.screen.launcher_mut() {
            l.project = Some(beta.clone());
        }
        workspace::opened(s, &beta);
        workspace::select_index(s, 0, tx);
    });
    settle(&mut rt);
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 0);

    rt.update(|s, tx| {
        assert!(open(s, Some("/work/beta".into()), tx));
    });
    wait_until(&mut rt, |rt| {
        !rt.state.shell.directory_browser.is_loading()
            && current_path_for_test(&rt.state) == "/work/beta"
    });
    click(&mut rt, OPEN_BUTTON);
    assert!(!is_open(&rt.state));
    // Confirming an already-open folder creates a new independent tab instead of switching to tab 1.
    assert_eq!(rt.state.workspace.as_ref().unwrap().tab_count(), 3);
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 2);
    assert_eq!(
        rt.state.screen.launcher().map(|l| l.folder.text.as_str()),
        Some("/work/beta")
    );
    assert!(
        rt.state.screen.launcher().is_some_and(|l| l.pending),
        "opening an already-open folder must start an independent open request"
    );
}
