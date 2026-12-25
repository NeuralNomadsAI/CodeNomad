use super::*;
use crate::files::test_http::{Http, wait_woken, wake_channel};
use rune::file_dialog::FileHandle;
use serde_json::json;

#[test]
fn an_already_present_conversation_is_offered_and_opened_not_imported_again() {
    let http = Http::attested("palette-import", &["session-import", "history-prefetch"]);
    let mut s = active_session_state("http://127.0.0.1:9/");
    s.screen.launcher_mut().unwrap().connection = Some(http.backend.clone());
    let project = s.screen.launcher().unwrap().project.clone().unwrap().id;
    // The present conversation is one the project lists: opening it shows its row at once.
    s.screen
        .launcher_mut()
        .unwrap()
        .sessions
        .push(crate::catalog::Session {
            id: "ses-2".into(),
            title: "Imported earlier".into(),
        });
    let (wake, woken) = wake_channel();
    s.wake = wake;
    let mut rt = Runtime::new(s, english, (1280.0, 800.0), Env::new(false, 1.0));
    rt.on_key =
        Some(|s, event, tx| strings::with_locale("en", || crate::shell::keys(s, event, tx)));
    rt.poll = Some(|s, _, tx| poll(s, tx));
    settle(&mut rt);

    send_key(&mut rt, Key::Command('p'), primary_mods(true));
    rt.paste("Import a conversation");
    settle(&mut rt);
    send_key(&mut rt, Key::Enter, Mods::default());
    assert!(rt.file_dialog().is_some());
    let file = FileHandle::from_bytes("chosen.json", br#"{"info":{"id":"ses-2"}}"#.to_vec());
    rt.resolve_file_dialog_handle(Some(file)).unwrap();
    // The answer is queued: a frame runs the callback that sends the file.
    settle(&mut rt);

    crate::platform::block_on(async {
        let request = http.accept().await;
        assert!(
            request.header.starts_with(&format!(
                "POST /api/workspaces/{project}/sessions/import HTTP/"
            )),
            "{}",
            request.header
        );
        assert_eq!(request.body, json!({"info":{"id":"ses-2"}}));
        request
            .reply(
                409,
                json!({"code": "exists", "sessionID": "ses-2", "openable": true}),
            )
            .await;
    });
    wait_woken(&woken, Duration::from_secs(3), "import answer", || {
        rt.frame(1.0 / 60.0);
        rt.find("session-import-present").is_some()
    });

    // The keyboard lands on Open once the answer is shown.
    settle(&mut rt);
    send_key(&mut rt, Key::Enter, Mods::default());
    assert!(!is_open(&rt.state));
    assert_eq!(
        crate::launcher::pending_selection(&rt.state).map(|(id, _)| id),
        Some("ses-2")
    );
}

#[test]
fn a_server_without_import_does_not_list_it() {
    let s = active_session_state("http://127.0.0.1:9/");
    let ids: Vec<&str> = commands::collect(&s).into_iter().map(|c| c.id).collect();
    assert!(ids.contains(&"export-session"));
    assert!(!ids.contains(&"import-session"));
}

#[test]
fn a_project_with_no_open_conversation_lists_the_import() {
    let http = Http::attested("palette-import-home", &["session-import"]);
    let mut s = active_session_state("http://127.0.0.1:9/");
    s.screen.launcher_mut().unwrap().connection = Some(http.backend.clone());
    s.screen.show_launcher();
    let ids: Vec<&str> = commands::collect(&s).into_iter().map(|c| c.id).collect();
    assert!(ids.contains(&"import-session"));
}

#[test]
fn open_keeps_the_dialog_while_another_load_runs() {
    let http = Http::attested(
        "palette-import-busy",
        &["session-import", "history-prefetch"],
    );
    let mut s = active_session_state("http://127.0.0.1:9/");
    let l = s.screen.launcher_mut().unwrap();
    l.connection = Some(http.backend.clone());
    l.sessions.push(crate::catalog::Session {
        id: "ses-2".into(),
        title: "Imported earlier".into(),
    });
    // As in a connected app, preferences are read: otherwise a load blanks the window.
    crate::settings::fixture_config(&mut s, "http://127.0.0.1:9/", json!({}));
    crate::settings::fixture_state(&mut s, json!({}));
    let (wake, woken) = wake_channel();
    s.wake = wake;
    let mut rt = Runtime::new(s, english, (1280.0, 800.0), Env::new(false, 1.0));
    rt.on_key =
        Some(|s, event, tx| strings::with_locale("en", || crate::shell::keys(s, event, tx)));
    rt.poll = Some(|s, _, tx| poll(s, tx));
    settle(&mut rt);

    send_key(&mut rt, Key::Command('p'), primary_mods(true));
    rt.paste("Import a conversation");
    settle(&mut rt);
    send_key(&mut rt, Key::Enter, Mods::default());
    let file = FileHandle::from_bytes("chosen.json", br#"{"info":{"id":"ses-2"}}"#.to_vec());
    rt.resolve_file_dialog_handle(Some(file)).unwrap();
    settle(&mut rt);
    crate::platform::block_on(async {
        let answer = json!({"code": "exists", "sessionID": "ses-2", "openable": true});
        http.accept().await.reply(409, answer).await;
    });
    wait_woken(&woken, Duration::from_secs(3), "import answer", || {
        rt.frame(1.0 / 60.0);
        rt.find("session-import-present").is_some()
    });
    settle(&mut rt);

    rt.state.screen.launcher_mut().unwrap().pending = true;
    send_key(&mut rt, Key::Enter, Mods::default());
    assert!(is_open(&rt.state));
    assert!(rt.find("session-import-confirm").is_some());

    rt.state.screen.launcher_mut().unwrap().pending = false;
    send_key(&mut rt, Key::Enter, Mods::default());
    assert!(!is_open(&rt.state));
    assert_eq!(
        crate::launcher::pending_selection(&rt.state).map(|(id, _)| id),
        Some("ses-2")
    );
}
