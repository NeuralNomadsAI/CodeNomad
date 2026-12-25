use super::super::*;
use super::{
    click, decode_query_path, english, french, fs_reply, send_key, settle, spawn_filesystem_server,
    state_with_backend, wait_until,
};
use crate::strings;
use rune::{Key, Mods};
use serde_json::json;
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::Arc,
    thread,
};

#[test]
fn drives_root_disables_open_and_connection_change_closes_dialog() {
    let base = spawn_filesystem_server(|_| {
        fs_reply(
            "drives",
            None,
            Some("C:\\Users\\Dev"),
            "drives",
            json!([
                { "name": "C:\\", "path": "C:\\", "type": "directory" },
                { "name": "D:\\", "path": "D:\\", "type": "directory" }
            ]),
        )
    });

    let mut rt = state_with_backend(&base, french);
    rt.on_key =
        Some(|s, event, tx| strings::with_locale("fr", || crate::shell::keys(s, event, tx)));
    rt.update(|s, tx| {
        if let Some(l) = s.screen.launcher_mut() {
            l.project = None;
            l.folder = TextEdit::new("");
        }
        assert!(open(s, None, tx));
    });
    wait_until(&mut rt, |rt| {
        !rt.state.shell.directory_browser.is_loading()
            && rt.state.shell.directory_browser.folders.len() == 2
    });
    assert_eq!(current_path_for_test(&rt.state), "");
    let open_btn = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some(OPEN_BUTTON))
        .expect("open button");
    assert!(!open_btn.focusable);

    // Connection generation bump (reconnect / auth reset) dismisses dialog safely.
    rt.update(|s, _| {
        if let Some(l) = s.screen.launcher_mut() {
            l.connection_generation += 1;
        }
    });
    settle(&mut rt);
    assert!(!is_open(&rt.state));
}

#[test]
fn windows_drive_parent_navigation_and_normalize_folder_key() {
    let base = spawn_filesystem_server(|path| match path {
        Some("C:\\") => fs_reply(
            "C:\\",
            Some("drives"),
            Some("C:\\Users\\Dev"),
            "absolute",
            json!([{ "name": "Users", "path": "C:\\Users", "type": "directory" }]),
        ),
        _ => fs_reply(
            "drives",
            None,
            Some("C:\\Users\\Dev"),
            "drives",
            json!([
                { "name": "C:\\", "path": "C:\\", "type": "directory" },
                { "name": "D:\\", "path": "D:\\", "type": "directory" }
            ]),
        ),
    });

    let mut rt = state_with_backend(&base, english);
    rt.update(|s, tx| {
        assert!(open(s, Some("C:\\".into()), tx));
    });
    wait_until(&mut rt, |rt| {
        !rt.state.shell.directory_browser.is_loading() && current_path_for_test(&rt.state) == "C:\\"
    });
    click(&mut rt, PARENT_BUTTON);
    wait_until(&mut rt, |rt| {
        !rt.state.shell.directory_browser.is_loading()
            && rt.state.shell.directory_browser.folders.len() == 2
    });
    assert_eq!(current_path_for_test(&rt.state), "");
    let open_btn = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some(OPEN_BUTTON))
        .expect("open button");
    assert!(!open_btn.focusable);

    assert_eq!(normalize_folder_key("C:"), "c:\\");
    assert_eq!(normalize_folder_key("C:/"), "c:\\");
    assert_eq!(normalize_folder_key("C:\\"), "c:\\");
    assert_eq!(
        normalize_folder_key("C:/Users/Dev/"),
        normalize_folder_key("c:\\users\\dev")
    );
    assert_eq!(
        normalize_folder_key("\\\\Server\\Share\\Repo\\"),
        "\\\\server\\share\\repo"
    );
    assert_eq!(normalize_folder_key("/"), "/");
    assert_eq!(normalize_folder_key("///"), "/");
    assert_eq!(normalize_folder_key("/tmp/foo\\bar/"), "/tmp/foo\\bar");
    assert_ne!(
        normalize_folder_key("/tmp/Foo\\Bar"),
        normalize_folder_key("/tmp/foo\\bar")
    );
}

fn spawn_filesystem_and_create_server(
    handler: impl Fn(&str, Option<&str>, &str) -> (u16, &'static str, String) + Send + Sync + 'static,
) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().expect("local addr");
    let handler = Arc::new(handler);
    thread::spawn(move || {
        while let Ok((mut stream, _)) = listener.accept() {
            let handler = handler.clone();
            thread::spawn(move || {
                let mut raw = Vec::new();
                let mut buf = [0u8; 4096];
                let header_end = loop {
                    let Ok(n) = stream.read(&mut buf) else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    raw.extend_from_slice(&buf[..n]);
                    if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                        break pos + 4;
                    }
                };
                let head = String::from_utf8_lossy(&raw[..header_end]).into_owned();
                let content_len = head
                    .lines()
                    .find_map(|line| {
                        let (k, v) = line.split_once(':')?;
                        k.eq_ignore_ascii_case("content-length")
                            .then(|| v.trim().parse::<usize>().ok())
                            .flatten()
                    })
                    .unwrap_or(0);
                while raw.len() < header_end + content_len {
                    let Ok(n) = stream.read(&mut buf) else {
                        return;
                    };
                    if n == 0 {
                        break;
                    }
                    raw.extend_from_slice(&buf[..n]);
                }
                let first_line = head.lines().next().unwrap_or("");
                let mut parts = first_line.split_whitespace();
                let method = parts.next().unwrap_or("GET");
                let target = parts.next().unwrap_or("/");
                let path = decode_query_path(target);
                let req_body = String::from_utf8_lossy(
                    &raw[header_end..header_end + content_len.min(raw.len() - header_end)],
                )
                .into_owned();
                let (status, content_type, body) = handler(method, path.as_deref(), &req_body);
                let reason = match status {
                    200 => "OK",
                    201 => "Created",
                    409 => "Conflict",
                    _ => "Error",
                };
                let response = format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
            });
        }
    });
    format!("http://{addr}/")
}

#[test]
fn new_folder_validates_cancels_reports_errors_and_navigates_on_create() {
    let created_requests = Arc::new(std::sync::Mutex::new(Vec::<serde_json::Value>::new()));
    let created_srv = created_requests.clone();
    let (conflict_entered_tx, conflict_entered_rx) = std::sync::mpsc::channel::<()>();
    let (conflict_release_tx, conflict_release_rx) = std::sync::mpsc::channel::<()>();
    let conflict_entered = Arc::new(std::sync::Mutex::new(Some(conflict_entered_tx)));
    let conflict_release = Arc::new(std::sync::Mutex::new(conflict_release_rx));
    let base = spawn_filesystem_and_create_server(move |method, path, body| {
        if method == "POST" {
            let payload: serde_json::Value =
                serde_json::from_str(body).unwrap_or(serde_json::Value::Null);
            created_srv.lock().unwrap().push(payload.clone());
            if payload["name"].as_str() == Some("existing") {
                if let Some(tx) = conflict_entered.lock().unwrap().take() {
                    let _ = tx.send(());
                }
                let _ = conflict_release
                    .lock()
                    .unwrap()
                    .recv_timeout(std::time::Duration::from_secs(30));
                return (
                    409,
                    "text/plain; charset=utf-8",
                    "Folder already exists".into(),
                );
            }
            return (
                201,
                "application/json",
                json!({
                    "path": "/work/fresh-project",
                    "absolutePath": "/work/fresh-project"
                })
                .to_string(),
            );
        }
        let (status, json_body) = match path {
            Some("/work/fresh-project") => fs_reply(
                "/work/fresh-project",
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
                json!([{ "name": "existing", "path": "/work/existing", "type": "directory" }]),
            ),
        };
        (status, "application/json", json_body.to_string())
    });

    let mut rt = state_with_backend(&base, english);
    rt.update(|s, tx| {
        assert!(open(s, Some("/work".into()), tx));
    });
    wait_until(&mut rt, |rt| {
        !rt.state.shell.directory_browser.is_loading()
            && current_path_for_test(&rt.state) == "/work"
    });

    // Click New Folder -> opens inline prompt and focuses the folder-name input.
    click(&mut rt, NEW_FOLDER_BUTTON);
    assert!(rt.find(NEW_FOLDER_PANEL).is_some());
    assert!(rt.elements().into_iter().any(|el| {
        el.focused
            && (el.key.as_deref() == Some(NEW_FOLDER_FOCUS) || el.path.ends_with(NEW_FOLDER_FOCUS))
    }));

    // Invalid folder name displays an inline validation alert without posting.
    rt.update(|s, _| set_create_name_for_test(s, "bad/name"));
    settle(&mut rt);
    click(&mut rt, NEW_FOLDER_CONFIRM);
    assert!(rt.find(NEW_FOLDER_PANEL).is_some());
    assert!(
        rt.elements()
            .into_iter()
            .any(|el| el.focused && el.key.as_deref() == Some(NEW_FOLDER_CONFIRM)),
        "focus must remain on confirm button when validation error appears above footer"
    );
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("Please enter a single folder name.")
    );
    assert!(created_requests.lock().unwrap().is_empty());

    // Escape closes only the create-folder prompt, keeping the directory browser open.
    send_key(&mut rt, Key::Escape, Mods::default());
    assert!(is_open(&rt.state));
    assert!(rt.find(NEW_FOLDER_PANEL).is_none());
    assert!(
        rt.elements()
            .into_iter()
            .any(|el| el.focused && el.key.as_deref() == Some(NEW_FOLDER_BUTTON)),
        "focus must return to New Folder button when create prompt closes"
    );

    // Reopen, submit conflicting name -> stays focused in read-only input while creating and ignores Escape mid-flight.
    click(&mut rt, NEW_FOLDER_BUTTON);
    rt.update(|s, _| set_create_name_for_test(s, "existing"));
    settle(&mut rt);
    click(&mut rt, NEW_FOLDER_CONFIRM);
    conflict_entered_rx
        .recv_timeout(std::time::Duration::from_secs(3))
        .expect("conflicting folder POST reached server");
    settle(&mut rt);
    assert!(rt.state.shell.directory_browser.is_creating());
    assert!(
        rt.elements().into_iter().any(|el| {
            el.focused
                && (el.key.as_deref() == Some(NEW_FOLDER_FOCUS)
                    || el.path.ends_with(NEW_FOLDER_FOCUS))
        }),
        "focus must stay on new-folder input while creation is in flight"
    );
    send_key(&mut rt, Key::Text("x".into()), Mods::default());
    send_key(&mut rt, Key::Backspace, Mods::default());
    send_key(&mut rt, Key::Enter, Mods::default());
    assert_eq!(
        rt.state.shell.directory_browser.create_name.text,
        "existing"
    );
    assert_eq!(created_requests.lock().unwrap().len(), 1);
    send_key(&mut rt, Key::Escape, Mods::default());
    assert!(is_open(&rt.state));
    assert!(rt.find(NEW_FOLDER_PANEL).is_some());

    conflict_release_tx.send(()).unwrap();
    wait_until(&mut rt, |rt| {
        !rt.state.shell.directory_browser.is_creating()
            && rt.state.shell.directory_browser.create_error.is_some()
    });
    assert!(rt.find(NEW_FOLDER_PANEL).is_some());
    assert_eq!(
        rt.state.shell.directory_browser.create_error.as_deref(),
        Some("Folder already exists")
    );
    assert!(
        rt.elements().into_iter().any(|el| {
            el.focused
                && (el.key.as_deref() == Some(NEW_FOLDER_FOCUS)
                    || el.path.ends_with(NEW_FOLDER_FOCUS))
        }),
        "focus must stay on new-folder input after server error"
    );

    // Escape from the header close button after an async server error also closes only the create-folder prompt.
    rt.update(|_, tx| tx.focus("close", true));
    settle(&mut rt);
    assert!(
        rt.elements()
            .into_iter()
            .any(|el| el.focused && el.key.as_deref() == Some("close")),
        "header close button must be focused before testing Dialog::on_key"
    );
    send_key(&mut rt, Key::Escape, Mods::default());
    assert!(is_open(&rt.state));
    assert!(rt.find(NEW_FOLDER_PANEL).is_none());
    assert!(
        rt.elements()
            .into_iter()
            .any(|el| el.focused && el.key.as_deref() == Some(NEW_FOLDER_BUTTON)),
        "focus must return to New Folder button after Dialog::on_key Escape"
    );

    // Reopen and submit valid folder name -> POSTs { parentPath, name }, closes prompt, navigates into it.
    click(&mut rt, NEW_FOLDER_BUTTON);
    rt.update(|s, _| set_create_name_for_test(s, "fresh-project"));
    settle(&mut rt);
    click(&mut rt, NEW_FOLDER_CONFIRM);
    wait_until(&mut rt, |rt| {
        !rt.state.shell.directory_browser.is_creating()
            && !rt.state.shell.directory_browser.is_loading()
            && current_path_for_test(&rt.state) == "/work/fresh-project"
    });
    assert!(rt.find(NEW_FOLDER_PANEL).is_none());
    assert_eq!(
        rt.state.shell.directory_browser.path_input.text,
        "/work/fresh-project"
    );
    let sent = created_requests.lock().unwrap();
    assert_eq!(
        sent.last().unwrap(),
        &json!({ "parentPath": "/work", "name": "fresh-project" })
    );
}

#[test]
fn drives_root_disables_new_folder_button() {
    let base = spawn_filesystem_server(|_| {
        fs_reply(
            "drives",
            None,
            Some("C:\\Users\\Dev"),
            "drives",
            json!([{ "name": "C:\\", "path": "C:\\", "type": "directory" }]),
        )
    });

    let mut rt = state_with_backend(&base, english);
    rt.update(|s, tx| {
        if let Some(l) = s.screen.launcher_mut() {
            l.project = None;
            l.folder = TextEdit::new("");
        }
        assert!(open(s, None, tx));
    });
    wait_until(&mut rt, |rt| {
        !rt.state.shell.directory_browser.is_loading()
            && rt.state.shell.directory_browser.folders.len() == 1
    });
    let new_btn = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some(NEW_FOLDER_BUTTON))
        .expect("new folder button");
    assert!(!new_btn.focusable);
}
