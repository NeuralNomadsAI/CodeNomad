use super::super::*;
use super::{
    click, english, fs_reply, send_key, settle, spawn_filesystem_server, state_with_backend,
    wait_until,
};
use crate::{catalog::Project, shell};
use rune::{Key, Mods, Runtime};
use serde_json::json;
use std::{sync::Arc, time::Duration};

#[test]
fn directory_browser_is_absent_from_command_palette_and_restores_focus_on_escape() {
    let base = spawn_filesystem_server(|_| {
        fs_reply("/work", Some("/"), Some("/work"), "absolute", json!([]))
    });
    let mut rt = state_with_backend(&base, english);
    rt.update(|s, tx| {
        tx.focus("command-palette-toggle", true);
        shell::command_palette::open(s, tx);
        s.command_palette.query_for_test("Go to a folder");
    });
    settle(&mut rt);
    assert!(
        rt.find("command-palette-item-browse-directories").is_none(),
        "SH31: Rune-only browse-directories entry must not appear in command palette"
    );
    send_key(&mut rt, Key::Escape, Mods::default());

    rt.update(|s, tx| {
        assert!(open_with_return_focus(
            s,
            None,
            Some("command-palette-toggle".into()),
            tx
        ));
    });
    settle(&mut rt);
    assert!(is_open(&rt.state));

    send_key(&mut rt, Key::Escape, Mods::default());
    assert!(!is_open(&rt.state));
    let focused = rt
        .elements()
        .into_iter()
        .find(|el| el.focused)
        .and_then(|el| el.key);
    assert_eq!(focused.as_deref(), Some("command-palette-toggle"));
}

fn path_input_is_focused(rt: &Runtime<State>) -> bool {
    rt.elements().into_iter().any(|el| {
        el.focused && (el.key.as_deref() == Some(PATH_FOCUS) || el.path.ends_with(PATH_FOCUS))
    })
}

#[test]
fn path_input_keeps_focus_after_loads_and_preserves_typing_in_flight() {
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let (entered_tx, entered_rx) = std::sync::mpsc::channel::<()>();
    let release_rx = Arc::new(std::sync::Mutex::new(release_rx));
    let entered_tx = Arc::new(std::sync::Mutex::new(entered_tx));
    let base = spawn_filesystem_server(move |path| match path {
        Some("/work/slow") => {
            let _ = entered_tx.lock().unwrap().send(());
            let _ = release_rx
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(3));
            fs_reply(
                "/work/slow",
                Some("/work"),
                Some("/work"),
                "absolute",
                json!([]),
            )
        }
        Some("/work/sub") => fs_reply(
            "/work/sub",
            Some("/work"),
            Some("/work"),
            "absolute",
            json!([]),
        ),
        _ => fs_reply(
            "/work",
            Some("/"),
            Some("/work"),
            "absolute",
            json!([
                { "name": "sub", "path": "/work/sub", "type": "directory" }
            ]),
        ),
    });

    let mut rt = state_with_backend(&base, english);
    rt.update(|s, tx| {
        assert!(open(s, Some("/work".into()), tx));
    });
    wait_until(&mut rt, |rt| {
        !rt.state.shell.directory_browser.is_loading()
            && current_path_for_test(&rt.state) == "/work"
    });
    assert!(
        path_input_is_focused(&rt),
        "path input must keep focus after initial folder load"
    );

    // Navigate via keyboard (Down selects parent `..`, Down selects `sub`, Enter navigates).
    send_key(&mut rt, Key::Down, Mods::default());
    send_key(&mut rt, Key::Down, Mods::default());
    send_key(&mut rt, Key::Enter, Mods::default());
    wait_until(&mut rt, |rt| {
        !rt.state.shell.directory_browser.is_loading()
            && current_path_for_test(&rt.state) == "/work/sub"
    });
    assert!(
        path_input_is_focused(&rt),
        "path input must keep focus after keyboard folder navigation"
    );

    // Start a slow load and edit the path while it is in flight; response must not clobber typing.
    rt.update(|s, tx| {
        actions::navigate(s, Some("/work/slow".into()), tx);
    });
    entered_rx
        .recv_timeout(Duration::from_secs(3))
        .expect("slow request entered");
    rt.update(|s, _| {
        set_path_input_for_test(s, "/work/user-typed");
    });
    let _ = release_tx.send(());
    wait_until(&mut rt, |rt| {
        !rt.state.shell.directory_browser.is_loading()
            && current_path_for_test(&rt.state) == "/work/slow"
    });
    assert_eq!(
        rt.state.shell.directory_browser.path_input.text,
        "/work/user-typed"
    );
    assert!(path_input_is_focused(&rt));
}

#[test]
fn stale_responses_are_fenced_and_auth_or_failed_open_handled() {
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let (entered_tx, entered_rx) = std::sync::mpsc::channel::<()>();
    let release_rx = Arc::new(std::sync::Mutex::new(release_rx));
    let entered_tx = Arc::new(std::sync::Mutex::new(entered_tx));
    let base = spawn_filesystem_server(move |path| match path {
        Some(p @ ("/work/slow" | "/work/fast")) => {
            if p == "/work/slow" {
                let _ = entered_tx.lock().unwrap().send(());
                let _ = release_rx
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(3));
            }
            fs_reply(p, Some("/work"), Some("/work"), "absolute", json!([]))
        }
        _ => fs_reply("/work", Some("/"), Some("/work"), "absolute", json!([])),
    });

    let mut rt = state_with_backend(&base, english);
    let (slow_wake, slow_done) = crate::files::test_http::wake_channel();
    rt.state.wake = slow_wake;
    rt.update(|s, tx| {
        assert!(open_with_return_focus(
            s,
            Some("/work/slow".into()),
            Some("project-tabs-new".into()),
            tx
        ));
    });
    entered_rx
        .recv_timeout(Duration::from_secs(3))
        .expect("slow request started");

    // Supersede `/work/slow` with `/work/fast`.
    rt.state.wake = Arc::new(|| {});
    rt.update(|s, tx| actions::navigate(s, Some("/work/fast".into()), tx));
    wait_until(&mut rt, |rt| {
        !rt.state.shell.directory_browser.is_loading()
            && current_path_for_test(&rt.state) == "/work/fast"
    });
    // Release the older `/work/slow` response and confirm it cannot overwrite `/work/fast`.
    let _ = release_tx.send(());
    slow_done
        .recv_timeout(Duration::from_secs(3))
        .expect("stale slow response");
    settle(&mut rt);
    assert_eq!(current_path_for_test(&rt.state), "/work/fast");

    // authentication_required dismisses the dialog cleanly on poll.
    rt.update(|s, _| {
        if let Some(l) = s.screen.launcher_mut() {
            l.authentication_required = true;
        }
    });
    settle(&mut rt);
    assert!(!is_open(&rt.state));

    // When opening a folder fails (e.g. MAX_TABS reached), confirming restores focus.
    rt.update(|s, tx| {
        if let Some(l) = s.screen.launcher_mut() {
            l.authentication_required = false;
        }
        while s
            .workspace
            .as_ref()
            .is_some_and(|ui| ui.tab_count() < workspace::MAX_TABS_LIMIT)
        {
            let i = s.workspace.as_ref().unwrap().tab_count();
            workspace::new_tab(s, tx);
            let filler = Project {
                id: format!("filler-{i}"),
                path: format!("/work/filler-{i}"),
                temporary: false,
            };
            workspace::opened(s, &filler);
        }
        workspace::select_index(s, 0, tx);
        assert!(open_with_return_focus(
            s,
            Some("/work/fast".into()),
            Some("project-tabs-new".into()),
            tx
        ));
    });
    wait_until(&mut rt, |rt| {
        !rt.state.shell.directory_browser.is_loading()
            && current_path_for_test(&rt.state) == "/work/fast"
    });
    click(&mut rt, OPEN_BUTTON);
    assert!(!is_open(&rt.state));
    assert_eq!(
        rt.state.screen.launcher().and_then(|l| l.error),
        Some("rune.open_error")
    );
    let focused = rt
        .elements()
        .into_iter()
        .find(|el| el.focused)
        .and_then(|el| el.key);
    assert_eq!(focused.as_deref(), Some("project-tabs-new"));
}
