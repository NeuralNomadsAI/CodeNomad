use super::*;
use crate::{
    Screen, State,
    backend::Backend,
    catalog::{Project, Session},
    init,
    launcher::Launcher,
    shell::command_palette,
    strings, workspace,
};
use rune::{Env, Key, KeyEvent, Mods, Runtime};
use serde_json::json;
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::thread;
use std::time::{Duration, Instant};

struct MockReply {
    status: &'static str,
    body: String,
}

const TEMPORARY_CAPABILITIES: &str = r#"["temporary-workspaces"]"#;

struct MockServer {
    backend: Backend,
    addr: std::net::SocketAddr,
    stop: Arc<AtomicBool>,
    requests: Arc<Mutex<Vec<(String, String)>>>,
    handle: Option<thread::JoinHandle<()>>,
}

impl Drop for MockServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(self.addr);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl MockServer {
    fn start(replies: Vec<MockReply>) -> Self {
        Self::start_with(replies, TEMPORARY_CAPABILITIES, None)
    }

    fn start_with(
        replies: Vec<MockReply>,
        capabilities_json: &str,
        temporary_list_body: Option<&'static str>,
    ) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = stop.clone();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let seen = requests.clone();
        let meta_body = format!(
            r#"{{"serverId":"srv-temp","apiContract":1,"capabilities":{capabilities_json}}}"#
        );
        let mut queue = VecDeque::from(replies);
        let handle = thread::spawn(move || {
            let mut event_streams = Vec::new();
            let mut ui_state = serde_json::json!({});
            while !stop_flag.load(Ordering::SeqCst) {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                if stop_flag.load(Ordering::SeqCst) {
                    break;
                }
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut buf = Vec::new();
                let mut tmp = [0u8; 4096];
                let header_end;
                loop {
                    match stream.read(&mut tmp) {
                        Ok(0) | Err(_) => {
                            header_end = buf.len();
                            break;
                        }
                        Ok(n) => {
                            buf.extend_from_slice(&tmp[..n]);
                            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                                header_end = pos + 4;
                                break;
                            }
                        }
                    }
                }
                if header_end == 0 {
                    continue;
                }
                let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
                let content_len = head
                    .lines()
                    .find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        name.eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse::<usize>().ok())
                            .flatten()
                    })
                    .unwrap_or(0);
                while buf.len() < header_end + content_len {
                    match stream.read(&mut tmp) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => buf.extend_from_slice(&tmp[..n]),
                    }
                }
                let request_line = head.lines().next().unwrap_or("").to_owned();
                let end = (header_end + content_len).min(buf.len());
                let body = String::from_utf8_lossy(&buf[header_end..end]).into_owned();
                let method = request_line.split_whitespace().next().unwrap_or("");
                let path = request_line.split_whitespace().nth(1).unwrap_or("");
                let path_no_query = path.split('?').next().unwrap_or(path);
                if method == "GET" && path_no_query == "/api/events" {
                    // Closing the stream would race the initial preferences reads and hide the shell.
                    if stream
                        .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n: ready\n\n")
                        .is_ok()
                    {
                        event_streams.push(stream);
                    }
                    continue;
                }
                let is_temporary_list =
                    method == "GET" && path_no_query == "/api/workspaces/temporary";
                let is_session_list =
                    method == "GET" && path_no_query.ends_with("/instance/api/session");
                let is_tracked = is_temporary_list
                    || (method == "POST"
                        && (path_no_query == "/api/workspaces/temporary"
                            || path_no_query == "/api/workspaces/temporary/abandon"
                            || path_no_query == "/api/workspaces"
                            || (path_no_query.starts_with("/api/workspaces/")
                                && (path_no_query.ends_with("/keep")
                                    || path_no_query.ends_with("/discard")))))
                    || (method == "DELETE"
                        && path_no_query.starts_with("/api/workspaces/")
                        && !path_no_query.contains("/creation/"))
                    || is_session_list;
                let reply = if is_tracked {
                    seen.lock()
                        .unwrap()
                        .push((request_line.clone(), body.clone()));
                    let mut reply = if is_temporary_list {
                        // Background reconciliation must never consume a scripted action reply.
                        MockReply {
                            status: if temporary_list_body.is_some() {
                                "200 OK"
                            } else {
                                "503 Service Unavailable"
                            },
                            body: temporary_list_body.unwrap_or_default().into(),
                        }
                    } else {
                        queue.pop_front().unwrap_or(MockReply {
                            status: "204 No Content",
                            body: String::new(),
                        })
                    };
                    if method == "POST"
                        && path_no_query == "/api/workspaces"
                        && reply.status.starts_with("200")
                        && let Ok(req_json) = serde_json::from_str::<serde_json::Value>(&body)
                        && let Some(req_id) = req_json["requestId"].as_str()
                        && let Ok(mut resp_json) =
                            serde_json::from_str::<serde_json::Value>(&reply.body)
                        && let Some(obj) = resp_json.as_object_mut()
                    {
                        obj.insert("requestId".into(), json!(req_id));
                        reply.body = resp_json.to_string();
                    }
                    reply
                } else if method == "GET" && path_no_query.ends_with("/instance/api/session/active")
                {
                    MockReply {
                        status: "200 OK",
                        body: r#"{"data":{},"paginated":true,"nextCursor":null}"#.into(),
                    }
                } else if path_no_query.starts_with("/api/meta") {
                    MockReply {
                        status: "200 OK",
                        body: meta_body.clone(),
                    }
                } else if path.starts_with("/api/storage/config/ui") {
                    MockReply {
                        status: "200 OK",
                        body: r#"{"settings":{"locale":"en","hotkeyOverrides":{"new-temporary-instance":[{"key":"t","alt":true}]}}}"#.into(),
                    }
                } else if path.starts_with("/api/storage/state/ui") {
                    if method == "PATCH" {
                        seen.lock()
                            .unwrap()
                            .push((request_line.clone(), body.clone()));
                        if let Ok(serde_json::Value::Object(patch)) =
                            serde_json::from_str::<serde_json::Value>(&body)
                            && let Some(obj) = ui_state.as_object_mut()
                        {
                            for (k, v) in patch {
                                obj.insert(k, v);
                            }
                        }
                    }
                    MockReply {
                        status: "200 OK",
                        body: ui_state.to_string(),
                    }
                } else if path.contains("/worktrees") {
                    MockReply {
                        status: "200 OK",
                        body: r#"{"repository":"git","worktrees":[]}"#.into(),
                    }
                } else {
                    MockReply {
                        status: "204 No Content",
                        body: String::new(),
                    }
                };
                let response = format!(
                    "HTTP/1.1 {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    reply.status,
                    reply.body.len(),
                    reply.body
                );
                let _ = stream.write_all(response.as_bytes());
            }
        });
        let backend = Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
        let attest_backend = backend.clone();
        let (done_tx, done_rx) = bounded(1);
        platform::spawn(async move {
            let _ = done_tx.try_send(attest_backend.attest_server().await.is_ok());
        });
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Ok(ok) = done_rx.try_recv() {
                assert!(ok, "mock server attestation failed");
                break;
            }
            assert!(Instant::now() < deadline, "timed out attesting mock server");
            thread::sleep(Duration::from_millis(5));
        }
        Self {
            backend,
            addr,
            stop,
            requests,
            handle: Some(handle),
        }
    }

    fn requests(&self) -> Vec<(String, String)> {
        self.requests.lock().unwrap().clone()
    }
}

fn english(s: &State, cx: &mut rune::Cx<State>) -> rune::El {
    strings::with_locale("en", || crate::view(s, cx))
}

fn connected_runtime(backend: Backend) -> Runtime<State> {
    let mut s = init();
    let mut l = Launcher::fixture();
    l.connection = Some(backend);
    l.server_id = Some("srv-temp".into());
    s.screen = Screen::Launcher(Box::new(l));
    let mut ui = workspace::Ui::new();
    ui.fixture_ready();
    s.workspace = Some(ui);
    let mut rt = Runtime::new(s, english, (1400.0, 900.0), Env::new(false, 1.0));
    rt.on_key =
        Some(|s, event, tx| strings::with_locale("en", || crate::shell::keys(s, event, tx)));
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        rt.update(|s, tx| {
            let _ = crate::poll(s, 0.0, tx);
        });
        rt.frame(1.0 / 60.0);
        if rt.find("browse").is_some() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for launcher shell to mount"
        );
        thread::sleep(Duration::from_millis(5));
    }
    settle(&mut rt);
    rt
}

fn settle(rt: &mut Runtime<State>) {
    rt.frame(0.0);
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
}

fn wait_until(rt: &mut Runtime<State>, mut pred: impl FnMut(&State) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !pred(&rt.state) {
        assert!(Instant::now() < deadline, "timed out waiting for state");
        rt.update(|s, tx| {
            let _ = crate::poll(s, 0.0, tx);
        });
        rt.frame(1.0 / 60.0);
        thread::sleep(Duration::from_millis(5));
    }
    settle(rt);
}

fn tap(rt: &mut Runtime<State>, key: &str) {
    let (x, y) = rt
        .find(key)
        .unwrap_or_else(|| panic!("missing element {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(rt);
}

fn send_key(rt: &mut Runtime<State>, key: Key, mods: Mods) {
    rt.key(KeyEvent { key, mods });
    settle(rt);
}

fn focused_key(rt: &Runtime<State>) -> Option<String> {
    rt.elements()
        .into_iter()
        .find(|el| el.focused)
        .and_then(|el| el.key)
}

fn open_fixture_tab(
    rt: &mut Runtime<State>,
    id: &str,
    path: &str,
    temporary: bool,
    sessions: Vec<Session>,
) {
    let project = Project {
        id: id.into(),
        path: path.into(),
        temporary,
    };
    rt.update(|s, _| {
        if let Some(l) = s.screen.launcher_mut() {
            l.project = Some(project.clone());
            l.sessions = sessions;
        }
        strings::with_locale("en", || workspace::opened(s, &project));
    });
    settle(rt);
}

#[test]
fn launcher_button_and_shortcut_create_temporary_tabs_with_dedup_and_marker() {
    let server =
        MockServer::start(vec![
        MockReply {
            status: "201 Created",
            body: r#"{"path":"/tmp/cn-temp-1","supportsCancelAndAbandon":true}"#.into(),
        },
        MockReply {
            status: "200 OK",
            body: r#"{"id":"ws-temp-1","location":{"directory":"/tmp/cn-temp-1"},"temporary":true}"#
                .into(),
        },
        MockReply {
            status: "200 OK",
            body: r#"{"data":[],"cursor":{}}"#.into(),
        },
        // Second temporary workspace in the same minute
        MockReply {
            status: "201 Created",
            body: r#"{"path":"/tmp/cn-temp-2","supportsCancelAndAbandon":true}"#.into(),
        },
        MockReply {
            status: "200 OK",
            body: r#"{"id":"ws-temp-2","location":{"directory":"/tmp/cn-temp-2"},"temporary":true}"#
                .into(),
        },
        MockReply {
            status: "200 OK",
            body: r#"{"data":[],"cursor":{}}"#.into(),
        },
    ]);
    let mut rt = connected_runtime(server.backend.clone());
    assert!(
        rt.find("new-temporary-tab").is_some(),
        "launcher home must expose new-temporary-tab button"
    );

    // 1. Click launcher button
    tap(&mut rt, "new-temporary-tab");
    wait_until(&mut rt, |s| {
        workspace::active_temporary_workspace(s).is_some_and(|info| info.project.id == "ws-temp-1")
    });
    let first_name = workspace::active_workspace(&rt.state)
        .unwrap()
        .1
        .project_name
        .clone()
        .expect("temporary tab must receive localized name");
    assert!(
        first_name.contains("Temporary"),
        "expected localized temporary name, got {first_name:?}"
    );
    let items: Vec<serde_json::Value> = serde_json::from_str(&rt.a11y_json()).unwrap();
    let temp_tab = items
        .iter()
        .find(|e| e["o"] == "tab" && e["t"] == first_name)
        .expect("rendered temporary tab");
    assert!(
        temp_tab["d"]
            .as_str()
            .is_some_and(|d| d.contains("Temporary")),
        "temporary tab must expose temporary aria description: {temp_tab}"
    );

    // 2. Trigger via shortcut override (Alt+T) -> creates second temporary tab with (2) suffix
    send_key(
        &mut rt,
        Key::Command('t'),
        Mods {
            alt: true,
            ..Mods::default()
        },
    );
    wait_until(&mut rt, |s| {
        workspace::active_temporary_workspace(s).is_some_and(|info| info.project.id == "ws-temp-2")
    });
    let second_name = workspace::active_workspace(&rt.state)
        .unwrap()
        .1
        .project_name
        .clone()
        .unwrap();
    if second_name.starts_with(&first_name) {
        assert_eq!(second_name, format!("{first_name} (2)"));
    } else {
        // Minute rolled over between tab 1 and tab 2; opening another temporary tab in the
        // same millisecond deterministically exercises the `(2)` dedup suffix.
        assert!(second_name.starts_with("Temporary"));
        rt.update(workspace::new_tab);
        open_fixture_tab(&mut rt, "ws-temp-3", "/tmp/cn-temp-3", true, vec![]);
        let third_name = workspace::active_workspace(&rt.state)
            .unwrap()
            .1
            .project_name
            .clone()
            .unwrap();
        assert_eq!(third_name, format!("{second_name} (2)"));
    }
}

#[test]
fn keeping_an_inactive_temporary_tab_targets_its_own_workspace() {
    let server = MockServer::start(vec![MockReply {
        status: "204 No Content",
        body: String::new(),
    }]);
    let mut rt = connected_runtime(server.backend.clone());
    open_fixture_tab(
        &mut rt,
        "ws-temp-background",
        "/tmp/background",
        true,
        vec![],
    );
    let temporary_key = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
    rt.update(workspace::new_tab);
    let active_key = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
    let (x, y) = rt
        .find(&format!("t-{temporary_key}"))
        .expect("temporary tab");
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    settle(&mut rt);
    assert!(rt.popup_menu().unwrap().find("keep").unwrap().is_enabled());
    rt.resolve_popup(Some("keep")).unwrap();
    wait_until(&mut rt, |s| {
        workspace::temporary_tab_info(s, &temporary_key).is_none()
    });
    assert_eq!(
        rt.state.workspace.as_ref().unwrap().active_key(),
        active_key
    );
    assert!(server.requests.lock().unwrap().iter().any(|(path, _)| {
        path.starts_with("POST /api/workspaces/ws-temp-background/keep HTTP/")
    }));
}

#[test]
fn unavailable_server_degrades_gracefully_and_failed_open_abandons_folder() {
    let server = MockServer::start(vec![
        // 501 on create_temporary_folder -> graceful degradation, active tab untouched
        MockReply {
            status: "501 Not Implemented",
            body: String::new(),
        },
        // Second attempt: folder created, then POST /api/workspaces fails 400 -> abandon called
        MockReply {
            status: "201 Created",
            body: r#"{"path":"/tmp/cn-abandon","supportsCancelAndAbandon":true}"#.into(),
        },
        MockReply {
            status: "400 Bad Request",
            body: "Workspace directory is not authorized".into(),
        },
        MockReply {
            status: "204 No Content",
            body: String::new(),
        },
    ]);
    let mut rt = connected_runtime(server.backend.clone());
    open_fixture_tab(&mut rt, "ws-regular", "/repo/regular", false, vec![]);
    let tabs_before = rt.state.workspace.as_ref().unwrap().tab_count();

    rt.update(|s, tx| {
        assert!(strings::with_locale("en", || create(s, tx)));
    });
    wait_until(&mut rt, |s| !s.temporary.in_flight());
    assert_eq!(
        rt.state.workspace.as_ref().unwrap().tab_count(),
        tabs_before,
        "501 degradation must not open a stray blank tab"
    );
    assert_eq!(
        workspace::active_workspace(&rt.state).unwrap().1.folder,
        "/repo/regular"
    );

    // Second attempt: POST /api/workspaces fails -> abandon_temporary_folder called with path + requestId
    rt.update(|s, tx| {
        assert!(strings::with_locale("en", || create(s, tx)));
    });
    wait_until(&mut rt, |s| {
        !s.temporary.in_flight()
            && s.screen.launcher().is_some_and(|l| !l.pending)
            && server
                .requests()
                .iter()
                .any(|(req, _)| req == "POST /api/workspaces/temporary/abandon HTTP/1.1")
    });
    let abandon = server
        .requests()
        .into_iter()
        .find(|(req, _)| req == "POST /api/workspaces/temporary/abandon HTTP/1.1")
        .expect("abandon request");
    let body: serde_json::Value = serde_json::from_str(&abandon.1).unwrap();
    assert_eq!(body["path"], json!("/tmp/cn-abandon"));
    assert!(body["requestId"].as_str().is_some_and(|id| !id.is_empty()));
}

#[test]
fn untouched_temporary_tab_discards_silently_without_second_delete_and_opens_dialog_on_refusal() {
    let server = MockServer::start(vec![
        // 1. Untouched close -> quiet discard succeeds (NO DELETE after!)
        MockReply {
            status: "204 No Content",
            body: String::new(),
        },
        // 2. Untouched close -> server refuses temporary_not_empty -> restore & open choice dialog
        MockReply {
            status: "409 Conflict",
            body: r#"{"error":"temporary_not_empty"}"#.into(),
        },
    ]);
    let mut rt = connected_runtime(server.backend.clone());
    open_fixture_tab(&mut rt, "ws-base", "/repo/base", false, vec![]);
    rt.update(workspace::new_tab);
    open_fixture_tab(&mut rt, "ws-temp-a", "/tmp/cn-a", true, vec![]);
    let temp_a_key = rt.state.workspace.as_ref().unwrap().active_key().to_owned();

    // Close untouched temp A -> yields immediately to ws-base, then finishes discard without DELETE
    rt.update(|s, tx| strings::with_locale("en", || workspace::close(s, &temp_a_key, tx)));
    assert_eq!(
        workspace::active_workspace(&rt.state).unwrap().1.folder,
        "/repo/base",
        "discard must yield active tab to neighbour before server reply"
    );
    wait_until(&mut rt, |s| !s.temporary.in_flight());
    assert_eq!(rt.state.workspace.as_ref().unwrap().tab_count(), 1);
    let reqs = server.requests();
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0].0, "POST /api/workspaces/ws-temp-a/discard HTTP/1.1");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&reqs[0].1).unwrap(),
        json!({"onlyIfEmpty": true})
    );

    // Second untouched tab -> server refuses temporary_not_empty -> tab restored & dialog opened (no error!)
    rt.update(workspace::new_tab);
    open_fixture_tab(&mut rt, "ws-temp-b", "/tmp/cn-b", true, vec![]);
    let temp_b_key = rt.state.workspace.as_ref().unwrap().active_key().to_owned();

    rt.update(|s, tx| strings::with_locale("en", || workspace::close(s, &temp_b_key, tx)));
    wait_until(&mut rt, |s| !s.temporary.in_flight());
    assert_eq!(
        rt.state.workspace.as_ref().unwrap().active_key(),
        temp_b_key,
        "refused quiet discard must restore tab in place"
    );
    assert!(
        is_open(&rt.state),
        "refused quiet discard must open Keep/Discard/Cancel dialog"
    );
    assert_eq!(
        focused_key(&rt).as_deref(),
        Some(theme::CANCEL),
        "choice dialog must focus Cancel initially"
    );
    // Pressing Enter while Cancel is focused cancels without discarding!
    send_key(&mut rt, Key::Enter, Mods::default());
    assert!(!is_open(&rt.state));
    assert_eq!(rt.state.workspace.as_ref().unwrap().tab_count(), 2);
}

#[test]
fn non_empty_dialog_handles_keep_discard_refusal_and_standalone_palette_keep() {
    let server = MockServer::start(vec![
        // 1. Standalone Keep from command palette
        MockReply {
            status: "204 No Content",
            body: String::new(),
        },
        // 2. Dialog Discard refused with temporary_running -> restored in place with error
        MockReply {
            status: "409 Conflict",
            body: r#"{"error":"temporary_running"}"#.into(),
        },
        // 3. Dialog Keep -> succeeds, then ordinary release DELETE /api/workspaces/:id
        MockReply {
            status: "204 No Content",
            body: String::new(),
        },
        MockReply {
            status: "204 No Content",
            body: String::new(),
        },
    ]);
    let mut rt = connected_runtime(server.backend.clone());
    open_fixture_tab(&mut rt, "ws-base", "/repo/base", false, vec![]);

    // Open temporary tab 1 with a conversation -> keep-temporary-instance appears in command palette
    rt.update(workspace::new_tab);
    open_fixture_tab(
        &mut rt,
        "ws-temp-keep-open",
        "/tmp/cn-keep-open",
        true,
        vec![Session {
            id: "s-1".into(),
            title: "Work".into(),
        }],
    );
    assert!(can_keep_active(&rt.state));
    assert_eq!(
        strings::with_locale("en", || command_palette::item_disabled(
            &rt.state,
            "keep-temporary-instance"
        )),
        Some(false)
    );
    rt.update(|s, tx| {
        assert!(strings::with_locale("en", || keep_active(s, tx)));
    });
    wait_until(&mut rt, |s| !s.temporary.in_flight());
    assert!(
        !workspace::active_workspace(&rt.state).unwrap().1.temporary,
        "standalone keep must clear temporary flag while keeping tab open"
    );
    assert_eq!(rt.state.workspace.as_ref().unwrap().tab_count(), 2);

    // Open temporary tab 2 with a conversation -> close opens dialog
    rt.update(workspace::new_tab);
    open_fixture_tab(
        &mut rt,
        "ws-temp-dialog",
        "/tmp/cn-dialog",
        true,
        vec![Session {
            id: "s-2".into(),
            title: "Active".into(),
        }],
    );
    let dialog_key = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
    rt.update(|s, tx| strings::with_locale("en", || workspace::close(s, &dialog_key, tx)));
    settle(&mut rt);
    assert!(is_open(&rt.state));
    assert_eq!(focused_key(&rt).as_deref(), Some(theme::CANCEL));

    // Click Discard -> yields to neighbour, then temporary_running restores tab in place
    tap(&mut rt, theme::DISCARD);
    assert_ne!(
        rt.state.workspace.as_ref().unwrap().active_key(),
        dialog_key,
        "explicit discard must yield active tab before awaiting server"
    );
    wait_until(&mut rt, |s| !s.temporary.in_flight());
    assert_eq!(
        rt.state.workspace.as_ref().unwrap().active_key(),
        dialog_key,
        "temporary_running refusal must restore tab in place"
    );
    assert!(workspace::active_workspace(&rt.state).unwrap().1.temporary);

    // Close again and choose Keep -> keeps folder on server and closes tab ordinarily
    rt.update(|s, tx| strings::with_locale("en", || workspace::close(s, &dialog_key, tx)));
    settle(&mut rt);
    assert!(is_open(&rt.state));
    tap(&mut rt, theme::KEEP);
    wait_until(&mut rt, |s| {
        !s.temporary.in_flight()
            && server
                .requests()
                .iter()
                .any(|(req, _)| req == "DELETE /api/workspaces/ws-temp-dialog HTTP/1.1")
    });
    assert_eq!(rt.state.workspace.as_ref().unwrap().tab_count(), 2);
}

#[test]
fn stopped_and_temporary_changed_sync_tabs_without_second_delete_and_snapshot_persists_flag() {
    let server = MockServer::start(vec![]);
    let mut rt = connected_runtime(server.backend.clone());
    open_fixture_tab(&mut rt, "ws-base", "/repo/base", false, vec![]);
    rt.update(workspace::new_tab);
    open_fixture_tab(&mut rt, "ws-temp-sync", "/tmp/cn-sync", true, vec![]);
    rt.update(workspace::new_tab);
    open_fixture_tab(&mut rt, "ws-temp-stop", "/tmp/cn-stop", true, vec![]);

    // 1. Snapshot persistence round-trips temporary: true and omits false
    let snapshot = rt.state.workspace.as_ref().unwrap().snapshot();
    let encoded_bytes = workspace::encode(&snapshot).expect("encode snapshot");
    let encoded: serde_json::Value = serde_json::from_slice(&encoded_bytes).unwrap();
    assert!(encoded["session"]["tabs"][0].get("temporary").is_none());
    assert_eq!(encoded["session"]["tabs"][1]["temporary"], json!(true));
    assert_eq!(encoded["session"]["tabs"][2]["temporary"], json!(true));
    let decoded = workspace::decode(&encoded_bytes).expect("decode snapshot");
    match (&decoded.tabs[0], &decoded.tabs[1]) {
        (workspace::Tab::Workspace(base), workspace::Tab::Workspace(temp)) => {
            assert!(!base.temporary);
            assert!(temp.temporary);
        }
        other => panic!("unexpected tabs: {other:?}"),
    }
    // Non-boolean temporary field degrades to false without breaking restoration
    let mut non_bool = encoded;
    non_bool["session"]["tabs"][1]["temporary"] = json!("yes");
    let decoded_non_bool =
        workspace::decode(&serde_json::to_vec(&non_bool).unwrap()).expect("non-bool ignored");
    match &decoded_non_bool.tabs[1] {
        workspace::Tab::Workspace(w) => assert!(!w.temporary),
        other => panic!("unexpected tab: {other:?}"),
    }

    // 2. workspace.temporaryChanged clears kept tab's temporary flag
    rt.update(|s, _| {
        assert!(workspace::reconcile_temporary_folders(
            s,
            &["/tmp/cn-stop".into()]
        ));
    });
    let sync_snapshot = rt.state.workspace.as_ref().unwrap().snapshot();
    match &sync_snapshot.tabs[1] {
        workspace::Tab::Workspace(w) => assert!(!w.temporary),
        other => panic!("unexpected tab: {other:?}"),
    }

    // 3. workspace.stopped (deleted) detaches temporary tab locally WITHOUT calling DELETE,
    //    even when workspace.temporaryChanged arrives in the same poll!
    rt.update(|s, tx| {
        s.temporary
            .queue_stopped("ws-temp-stop".into(), true, false);
        s.temporary.queue_temporary_folders(vec![]);
        assert!(poll(s, tx));
    });
    assert_eq!(rt.state.workspace.as_ref().unwrap().tab_count(), 2);
    assert!(
        server.requests().is_empty(),
        "workspace.stopped on temporary tab must not send DELETE: {:?}",
        server.requests()
    );
}

#[test]
fn missing_capability_hides_launcher_button_and_blocks_shortcut_and_palette() {
    let server = MockServer::start_with(vec![], "[]", None);
    let mut rt = connected_runtime(server.backend.clone());
    assert!(
        rt.find("new-temporary-tab").is_none(),
        "launcher must hide new-temporary-tab when server omits temporary-workspaces capability"
    );
    assert!(!can_create(&rt.state));
    send_key(
        &mut rt,
        Key::Command('t'),
        Mods {
            alt: true,
            ..Mods::default()
        },
    );
    assert!(!rt.state.temporary.in_flight());
    assert!(server.requests().is_empty());
}

#[test]
fn discard_refusal_cancels_neighbour_restore_preserves_exit_snapshot_and_handles_401_and_not_found()
{
    let server = MockServer::start_with(
        vec![
            // Discard ws-sib-1 must leave ws-sib-2's temporary mark.
            MockReply {
                status: "404 Not Found",
                body: r#"{"error":"temporary_not_found"}"#.into(),
            },
            // Discard ws-sib-2 restores the tab and requires sign-in.
            MockReply {
                status: "401 Unauthorized",
                body: r#"{"error":"Authentication required"}"#.into(),
            },
        ],
        TEMPORARY_CAPABILITIES,
        Some(r#"{"folders":[]}"#),
    );
    let mut rt = connected_runtime(server.backend.clone());
    open_fixture_tab(
        &mut rt,
        "ws-sib-1",
        "/tmp/cn-sib",
        true,
        vec![Session {
            id: "s-1".into(),
            title: "One".into(),
        }],
    );
    rt.update(workspace::new_tab);
    open_fixture_tab(
        &mut rt,
        "ws-sib-2",
        "/tmp/cn-sib",
        true,
        vec![Session {
            id: "s-2".into(),
            title: "Two".into(),
        }],
    );
    let sib1_key = "tab-0".to_owned();
    let sib2_key = rt.state.workspace.as_ref().unwrap().active_key().to_owned();

    // 1. Start explicit discard on sib-1; while in flight, snapshot_with_stashed still keeps it!
    rt.update(|s, tx| {
        strings::with_locale("en", || {
            open_dialog(s, &sib1_key, Some(format!("t-{sib1_key}")), tx);
            choose_discard(s, tx);
        });
    });
    assert!(rt.state.temporary.in_flight());
    let in_flight_snap = rt
        .state
        .workspace
        .as_ref()
        .unwrap()
        .snapshot_with_stashed(rt.state.temporary.stashed_for_snapshot());
    assert_eq!(
        in_flight_snap.tabs.len(),
        2,
        "exit snapshot during in-flight discard must retain stashed temporary tab"
    );
    wait_until(&mut rt, |s| !s.temporary.in_flight());
    // temporary_not_found detaches only dead ws-sib-1 (no second DELETE) and keeps sibling ws-sib-2's temporary mark!
    let snap = rt.state.workspace.as_ref().unwrap().snapshot();
    assert_eq!(
        snap.tabs.len(),
        1,
        "temporary_not_found on discard must detach dead occurrence locally"
    );
    match &snap.tabs[0] {
        workspace::Tab::Workspace(w) => {
            assert!(
                w.temporary,
                "temporary_not_found on one tab must not strip temporary flag from sibling"
            );
        }
        other => panic!("unexpected sibling tab: {other:?}"),
    }
    assert!(
        server
            .requests()
            .iter()
            .all(|(req, _)| !req.starts_with("DELETE ")),
        "temporary_not_found detach must not send duplicate DELETE"
    );

    // 2. Discard on ws-sib-2 returns 401 -> restores tab without dialog and flags auth_required
    rt.update(|s, tx| {
        strings::with_locale("en", || {
            open_dialog(s, &sib2_key, Some(format!("t-{sib2_key}")), tx);
            choose_discard(s, tx);
        });
    });
    wait_until(&mut rt, |s| !s.temporary.in_flight());
    assert!(!is_open(&rt.state));
    assert!(
        rt.state
            .screen
            .launcher()
            .is_some_and(|l| l.authentication_required),
        "HTTP 401 on discard must trigger authentication_required"
    );
    assert_eq!(
        rt.state.workspace.as_ref().unwrap().active_key(),
        sib2_key,
        "HTTP 401 must restore the stashed tab in place"
    );

    // 3. After re-auth, trigger_reconnect_reconcile fetches GET /api/workspaces/temporary and clears marks
    rt.update(|s, _| {
        if let Some(l) = s.screen.launcher_mut() {
            l.authentication_required = false;
        }
        trigger_reconnect_reconcile(s);
    });
    wait_until(&mut rt, |s| !workspace::has_temporary_tabs(s));
    assert!(
        server
            .requests()
            .iter()
            .any(|(req, _)| req == "GET /api/workspaces/temporary HTTP/1.1")
    );
}

#[test]
fn retained_stopped_preserves_drafts_and_discard_refusal_cancels_unopened_neighbour_restore() {
    let server = MockServer::start(vec![
        // 1. Discard returns 409 temporary_running while neighbour restore is pending
        MockReply {
            status: "409 Conflict",
            body: r#"{"error":"temporary_running"}"#.into(),
        },
        // 2. Selecting neighbour AFTER refusal must still trigger launcher::restore (no empty cache!)
        MockReply {
            status: "200 OK",
            body:
                r#"{"id":"ws-neigh","location":{"directory":"/repo/neighbour"},"temporary":false}"#
                    .into(),
        },
        MockReply {
            status: "200 OK",
            body: r#"{"data":[],"cursor":{}}"#.into(),
        },
    ]);
    let mut rt = connected_runtime(server.backend.clone());
    // Seed tab-0 as a genuine restored-but-unopened neighbour (Tab::Workspace with no binding/project/cache)
    // and tab-1 as the active open temporary workspace!
    let restored_snap = workspace::Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: Default::default(),
        file_wrap: None,
        tabs: vec![
            workspace::Tab::Workspace(workspace::Workspace {
                backend_id: Some("external".into()),
                server_id: Some("srv-temp".into()),
                folder: "/repo/neighbour".into(),
                project_name: None,
                temporary: false,
                occurrence: 1,
                workspace_id: None,
                active_session_id: None,
                drafts: Default::default(),
                attachment_drafts: Default::default(),
                attachment_parts: Default::default(),
                view: Default::default(),
            }),
            workspace::Tab::Blank,
        ],
        active: Some(1),
    };
    let encoded = workspace::encode(&restored_snap).unwrap();
    let decoded = workspace::decode(&encoded).unwrap();
    assert_eq!(decoded.tabs.len(), 2);
    // Open active temporary tab, then switch to test cancel_pending_restore + untouched neighbour
    open_fixture_tab(
        &mut rt,
        "ws-temp-focus",
        "/tmp/cn-focus",
        true,
        vec![Session {
            id: "s-f".into(),
            title: "Focus".into(),
        }],
    );
    let temp_key = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
    // Simulate a pending restore tagged with the active tab intent; discard refusal must cancel it
    // without touching unrelated non-restore jobs.
    rt.update(|s, tx| {
        strings::with_locale("en", || {
            open_dialog(s, &temp_key, Some(format!("t-{temp_key}")), tx);
            choose_discard(s, tx);
        });
        let yield_key = s.workspace.as_ref().unwrap().active_key().to_owned();
        if let Some(l) = s.screen.launcher_mut() {
            l.pending = true;
            l.pending_restore_intent = Some(yield_key);
        }
    });
    wait_until(&mut rt, |s| !s.temporary.in_flight());
    assert!(
        rt.state.screen.launcher().is_some_and(|l| !l.pending),
        "restore_stashed must cancel a pending neighbour restore matching active intent"
    );
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_key(), temp_key);

    // Retained workspace.stopped (temporaryRetained: true) detaches tab without sending DELETE
    rt.update(|s, tx| {
        assert!(workspace::detach_stopped_temporary(
            s,
            "ws-temp-focus",
            true,
            true,
            tx
        ));
    });
    assert!(
        server
            .requests()
            .iter()
            .all(|(req, _)| !req.starts_with("DELETE "))
    );
}

#[test]
fn palette_toggle_focus_stashed_reconcile_device_attachment_404_and_auth_abandon() {
    let server = MockServer::start(vec![
        // 1. Discard 404 temporary_not_found on tab with device attachment -> restores tab!
        MockReply {
            status: "404 Not Found",
            body: r#"{"error":"temporary_not_found"}"#.into(),
        },
        // 2. Quiet discard 409 after reconcile_temporary_folders cleared stashed mark -> restores with temporary=false & no dialog!
        MockReply {
            status: "409 Conflict",
            body: r#"{"error":"temporary_not_empty"}"#.into(),
        },
        // 3. Create temporary folder succeeds AFTER cancel_for_auth -> queued until auth recovers, then abandoned!
        MockReply {
            status: "200 OK",
            body: r#"{"path":"/tmp/cn-auth-orphan","supportsCancelAndAbandon":true}"#.into(),
        },
        // 4. Abandon on renewed connection
        MockReply {
            status: "204 No Content",
            body: String::new(),
        },
    ]);
    let mut rt = connected_runtime(server.backend.clone());
    open_fixture_tab(&mut rt, "ws-base", "/repo/base", false, vec![]);

    // 1. Focus return preserves command-palette-toggle when cancelling dialog opened via palette
    rt.update(workspace::new_tab);
    open_fixture_tab(
        &mut rt,
        "ws-temp-att",
        "/tmp/cn-att",
        true,
        vec![Session {
            id: "s-att".into(),
            title: "Attach".into(),
        }],
    );
    let att_key = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
    rt.update(|s, tx| {
        set_pending_return_focus(s, Some("command-palette-toggle".into()));
        strings::with_locale("en", || open_dialog(s, &att_key, None, tx));
    });
    assert!(is_open(&rt.state));
    assert_eq!(
        rt.state
            .temporary
            .dialog
            .as_ref()
            .and_then(|d| d.return_focus.as_deref()),
        Some("command-palette-toggle"),
        "command-palette-toggle must be preserved as return focus target"
    );
    rt.update(|s, tx| cancel(s, tx));
    assert!(!is_open(&rt.state));

    // 2. Attach a device file in composer draft; discard returning 404 must restore the tab instead of dropping it
    rt.update(|s, tx| {
        let bound_backend = s
            .screen
            .launcher()
            .and_then(|l| l.connection.clone())
            .map(|mut b| {
                b.workspace = "ws-temp-att".into();
                b.session = "s-att".into();
                b
            })
            .unwrap();
        let _ = workspace::bound(s, &bound_backend);
        assert!(
            s.composer
                .draft
                .attach(crate::composer::draft::Attachment::Device {
                    name: "local.bin".into(),
                    mime: "application/octet-stream".into(),
                    bytes: std::sync::Arc::from(&b"hello-device"[..]),
                    token: None,
                })
        );
        workspace::capture(s);
        strings::with_locale("en", || {
            open_dialog(s, &att_key, Some(format!("t-{att_key}")), tx);
            choose_discard(s, tx);
        });
    });
    wait_until(&mut rt, |s| !s.temporary.in_flight());
    assert_eq!(
        rt.state.workspace.as_ref().unwrap().active_key(),
        att_key,
        "404 temporary_not_found must restore a tab carrying in-memory device attachments"
    );
    assert_eq!(
        rt.state.composer.draft.inline_usage().0,
        1,
        "device attachment bytes must survive a 404 temporary_not_found discard"
    );

    // 3. Quiet discard + reconcile_temporary_folders during flight -> restored with temporary=false & no dialog
    rt.update(workspace::new_tab);
    open_fixture_tab(&mut rt, "ws-temp-rec", "/tmp/cn-rec", true, vec![]);
    let rec_key = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
    rt.update(|s, tx| {
        strings::with_locale("en", || workspace::close(s, &rec_key, tx));
        assert!(s.temporary.stashed_for_snapshot().is_some());
        assert!(workspace::reconcile_temporary_folders(
            s,
            &["/tmp/cn-att".into()]
        ));
    });
    wait_until(&mut rt, |s| !s.temporary.in_flight());
    assert!(!is_open(&rt.state));
    assert!(
        !workspace::active_workspace(&rt.state).unwrap().1.temporary,
        "stashed tab reconciled during discard must restore as ordinary non-temporary workspace"
    );

    // 4. cancel_for_auth while create is in flight -> drains into pending_abandons and abandons on renewed auth
    rt.update(|s, tx| {
        assert!(create(s, tx));
        if let Some(l) = s.screen.launcher_mut() {
            l.authentication_required = true;
        }
        s.temporary.cancel_for_auth();
    });
    wait_until(&mut rt, |s| !s.temporary.pending_abandons.is_empty());
    assert!(
        server
            .requests()
            .iter()
            .all(|(req, _)| req != "POST /api/workspaces/temporary/abandon HTTP/1.1"),
        "abandon must wait for renewed authentication instead of firing with expired cookie"
    );
    rt.update(|s, tx| {
        if let Some(l) = s.screen.launcher_mut() {
            l.authentication_required = false;
        }
        assert!(poll(s, tx));
    });
    wait_until(&mut rt, |_| {
        server
            .requests()
            .iter()
            .any(|(req, _)| req == "POST /api/workspaces/temporary/abandon HTTP/1.1")
    });
}

#[test]
fn keep_then_close_aborts_detach_when_in_memory_draft_arrives_in_flight() {
    let server = MockServer::start(vec![
        MockReply {
            status: "200 OK",
            body: r#"{"ok":true}"#.into(),
        },
        MockReply {
            status: "200 OK",
            body: r#"{"ok":true}"#.into(),
        },
        MockReply {
            status: "404 Not Found",
            body: r#"{"error":"temporary_not_found"}"#.into(),
        },
    ]);
    let mut rt = connected_runtime(server.backend.clone());
    open_fixture_tab(&mut rt, "ws-base", "/repo/base", false, vec![]);

    // 1. Oversized (> 32,768 UTF-16) draft typed while POST /keep is in flight
    rt.update(workspace::new_tab);
    open_fixture_tab(
        &mut rt,
        "ws-temp-keep",
        "/tmp/cn-keep-draft",
        true,
        vec![Session {
            id: "s-keep".into(),
            title: "Keep".into(),
        }],
    );
    let temp_key = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
    let oversized = "x".repeat(32_769);
    rt.update(|s, tx| {
        let bound_backend = s
            .screen
            .launcher()
            .and_then(|l| l.connection.clone())
            .map(|mut b| {
                b.workspace = "ws-temp-keep".into();
                b.session = "s-keep".into();
                b
            })
            .unwrap();
        let _ = workspace::bound(s, &bound_backend);
        s.draft.text = "short draft".into();
        workspace::capture(s);
        strings::with_locale("en", || {
            open_dialog(s, &temp_key, Some(format!("t-{temp_key}")), tx);
            choose_keep(s, tx);
        });
        assert!(s.temporary.keeping.is_some());
        s.draft.text = oversized.clone();
    });
    wait_until(&mut rt, |s| !s.temporary.in_flight());
    assert_eq!(
        rt.state.workspace.as_ref().unwrap().active_key(),
        temp_key,
        "tab must stay open when an oversized draft makes close_blocked true during keep"
    );
    assert!(
        !workspace::active_workspace(&rt.state).unwrap().1.temporary,
        "temporary marker must still be cleared after keep succeeds"
    );
    assert_eq!(
        rt.state.draft.text, oversized,
        "in-flight oversized draft text must be preserved verbatim"
    );

    // 2. Local device attachment added while POST /keep is in flight
    rt.update(workspace::new_tab);
    open_fixture_tab(
        &mut rt,
        "ws-temp-keep-att",
        "/tmp/cn-keep-att",
        true,
        vec![Session {
            id: "s-keep-att".into(),
            title: "Keep Att".into(),
        }],
    );
    let att_key = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
    rt.update(|s, tx| {
        let bound_backend = s
            .screen
            .launcher()
            .and_then(|l| l.connection.clone())
            .map(|mut b| {
                b.workspace = "ws-temp-keep-att".into();
                b.session = "s-keep-att".into();
                b
            })
            .unwrap();
        let _ = workspace::bound(s, &bound_backend);
        s.draft.text = "short draft".into();
        workspace::capture(s);
        strings::with_locale("en", || {
            open_dialog(s, &att_key, Some(format!("t-{att_key}")), tx);
            choose_keep(s, tx);
        });
        assert!(s.temporary.keeping.is_some());
        assert!(
            s.composer
                .draft
                .attach(crate::composer::draft::Attachment::Device {
                    name: "local.bin".into(),
                    mime: "application/octet-stream".into(),
                    bytes: std::sync::Arc::from(&b"keep-device-bytes"[..]),
                    token: None,
                })
        );
    });
    wait_until(&mut rt, |s| !s.temporary.in_flight());
    assert_eq!(
        rt.state.workspace.as_ref().unwrap().active_key(),
        att_key,
        "tab must stay open when a local device attachment arrives during keep"
    );
    assert!(
        !workspace::active_workspace(&rt.state).unwrap().1.temporary,
        "temporary marker must still be cleared after keep succeeds"
    );
    assert!(
        rt.state
            .composer
            .draft
            .attachments
            .iter()
            .any(|att| matches!(
                att,
                crate::composer::draft::Attachment::Device { name, bytes, .. }
                    if name == "local.bin" && bytes.as_ref() == b"keep-device-bytes"
            )),
        "in-flight local device attachment bytes must be preserved verbatim"
    );

    // 3. 404 temporary_not_found during Keep while device picker is busy must not detach or cancel it
    rt.update(workspace::new_tab);
    open_fixture_tab(
        &mut rt,
        "ws-temp-dead-busy",
        "/tmp/cn-dead-busy",
        true,
        vec![Session {
            id: "s-dead".into(),
            title: "Dead".into(),
        }],
    );
    let dead_key = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
    rt.update(|s, tx| {
        let bound_backend = s
            .screen
            .launcher()
            .and_then(|l| l.connection.clone())
            .map(|mut b| {
                b.workspace = "ws-temp-dead-busy".into();
                b.session = "s-dead".into();
                b
            })
            .unwrap();
        let _ = workspace::bound(s, &bound_backend);
        s.screen.show_chat();
        s.phase = crate::Phase::Ready;
        s.composer.picker.set_attachments_supported(true);
        strings::with_locale("en", || {
            open_dialog(s, &dead_key, Some(format!("t-{dead_key}")), tx);
            choose_keep(s, tx);
        });
        assert!(s.temporary.keeping.is_some());
        assert!(crate::composer::device::available(s));
        s.composer.device.choosing = true;
    });
    wait_until(&mut rt, |s| !s.temporary.in_flight());
    assert_eq!(
        rt.state.workspace.as_ref().unwrap().active_key(),
        dead_key,
        "404 temporary_not_found must not detach while device attachment picker is busy"
    );
    assert!(
        rt.state.composer.device.choosing,
        "active device picker must remain untouched"
    );

    // 4. Retained workspace.stopped after agent.workspace_stopped sets scope_missing must still
    //    preserve unsent agent form / rejection drafts instead of detaching the tab.
    rt.update(|s, tx| {
        s.composer.device.choosing = false;
        let bound_backend = s
            .screen
            .launcher()
            .and_then(|l| l.connection.clone())
            .map(|mut b| {
                b.workspace = "ws-temp-dead-busy".into();
                b.session = "s-dead".into();
                b
            })
            .unwrap();
        let mut agent = crate::agent::Ui::new(crate::agent::start(bound_backend, s.wake.clone()));
        agent
            .reasons
            .insert("perm-1".into(), rune::edit::TextEdit::new("unsent reason"));
        assert!(agent.workspace_stopped("ws-temp-dead-busy"));
        assert!(agent.is_scope_missing());
        assert!(!agent.navigation_blocked());
        s.agent = Some(agent);
        assert!(
            !workspace::detach_stopped_temporary(s, "ws-temp-dead-busy", true, true, tx),
            "retained workspace.stopped must not detach a tab with unsent form/rejection drafts"
        );
    });
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_key(), dead_key);
    assert_eq!(
        rt.state
            .agent
            .as_ref()
            .and_then(|a| a.reasons.get("perm-1"))
            .map(|e| e.text.as_str()),
        Some("unsent reason")
    );
}

#[test]
fn abandon_drain_retries_after_401_until_reauthenticated() {
    let server = MockServer::start(vec![
        // 1. First drain after auth renewal hits 401 -> re-queues & enters auth-required
        MockReply {
            status: "401 Unauthorized",
            body: r#"{"error":"unauthorized"}"#.into(),
        },
        // 2. Second drain after re-authentication succeeds
        MockReply {
            status: "204 No Content",
            body: String::new(),
        },
        // 3. Stale backend abandon hits 401 after launcher switched to a fresh connection on same server
        MockReply {
            status: "401 Unauthorized",
            body: r#"{"error":"unauthorized"}"#.into(),
        },
        // 4. Retry on the fresh connection succeeds without disrupting auth state
        MockReply {
            status: "204 No Content",
            body: String::new(),
        },
    ]);
    let mut rt = connected_runtime(server.backend.clone());

    // Queue an abandon while authentication is required.
    rt.update(|s, _| {
        if let Some(l) = s.screen.launcher_mut() {
            l.authentication_required = true;
        }
        queue_abandon(
            s,
            server.backend.clone(),
            "/tmp/cn-401-retry".into(),
            Some("req-401".into()),
        );
    });
    assert_eq!(rt.state.temporary.pending_abandons.len(), 1);

    // Renew auth: drain fires the abandon, which returns 401 and must re-queue instead of dropping.
    rt.update(|s, tx| {
        if let Some(l) = s.screen.launcher_mut() {
            l.authentication_required = false;
        }
        assert!(poll(s, tx));
    });
    wait_until(&mut rt, |s| {
        s.screen
            .launcher()
            .is_some_and(|l| l.authentication_required)
            && !s.temporary.pending_abandons.is_empty()
            && s.temporary.in_flight_abandons.is_empty()
    });
    let abandon_count = |srv: &MockServer| {
        srv.requests()
            .iter()
            .filter(|(req, _)| req == "POST /api/workspaces/temporary/abandon HTTP/1.1")
            .count()
    };
    assert_eq!(abandon_count(&server), 1);

    // Additional polls while still unauthenticated must not spin in a 401 loop.
    rt.update(|s, tx| {
        let _ = poll(s, tx);
    });
    assert_eq!(abandon_count(&server), 1);
    assert_eq!(rt.state.temporary.pending_abandons.len(), 1);

    // Re-authenticate again: the re-queued abandon retries and settles with 204.
    rt.update(|s, tx| {
        if let Some(l) = s.screen.launcher_mut() {
            l.authentication_required = false;
        }
        assert!(poll(s, tx));
    });
    wait_until(&mut rt, |s| {
        s.temporary.pending_abandons.is_empty() && s.temporary.in_flight_abandons.is_empty()
    });
    assert_eq!(abandon_count(&server), 2);
    assert!(
        rt.state
            .screen
            .launcher()
            .is_some_and(|l| !l.authentication_required)
    );

    // Direct abandon on an older Http client getting 401 after launcher already moved to a fresh
    // attested connection on the same server retries immediately without forcing auth.
    let fresh_backend = Backend::unauthenticated(&format!("http://{}/", server.addr)).unwrap();
    let attest_fresh = fresh_backend.clone();
    let (attest_tx, attest_rx) = bounded(1);
    platform::spawn(async move {
        let _ = attest_tx.try_send(attest_fresh.attest_server().await.is_ok());
    });
    let attest_deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(ok) = attest_rx.try_recv() {
            assert!(ok, "fresh backend attestation failed");
            break;
        }
        assert!(
            Instant::now() < attest_deadline,
            "timed out attesting fresh backend"
        );
        thread::sleep(Duration::from_millis(5));
    }
    rt.update(|s, _| {
        queue_abandon(
            s,
            server.backend.clone(),
            "/tmp/cn-401-fresh".into(),
            Some("req-fresh".into()),
        );
        if let Some(l) = s.screen.launcher_mut() {
            l.connection = Some(fresh_backend.clone());
        }
    });
    wait_until(&mut rt, |s| {
        abandon_count(&server) == 4
            && s.temporary.pending_abandons.is_empty()
            && s.temporary.in_flight_abandons.is_empty()
    });
    assert!(
        rt.state
            .screen
            .launcher()
            .is_some_and(|l| !l.authentication_required),
        "401 from superseded client must not force re-auth on the fresh connection"
    );
}

#[test]
fn discard_404_protecting_in_memory_draft_clears_dead_binding() {
    let server = MockServer::start(vec![MockReply {
        status: "404 Not Found",
        body: r#"{"error":"temporary_not_found"}"#.into(),
    }]);
    let mut rt = connected_runtime(server.backend.clone());
    open_fixture_tab(&mut rt, "ws-base", "/repo/base", false, vec![]);

    rt.update(workspace::new_tab);
    open_fixture_tab(
        &mut rt,
        "ws-temp-dead",
        "/tmp/cn-dead",
        true,
        vec![Session {
            id: "s-dead".into(),
            title: "Dead".into(),
        }],
    );
    let dead_key = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
    rt.update(|s, tx| {
        let bound_backend = s
            .screen
            .launcher()
            .and_then(|l| l.connection.clone())
            .map(|mut b| {
                b.workspace = "ws-temp-dead".into();
                b.session = "s-dead".into();
                b
            })
            .unwrap();
        let _ = workspace::bound(s, &bound_backend);
        assert!(
            s.composer
                .draft
                .attach(crate::composer::draft::Attachment::Device {
                    name: "keep.bin".into(),
                    mime: "application/octet-stream".into(),
                    bytes: std::sync::Arc::from(&b"preserve-bytes"[..]),
                    token: None,
                })
        );
        workspace::capture(s);
        strings::with_locale("en", || {
            let _ = open_dialog(s, &dead_key, Some(format!("t-{dead_key}")), tx);
            choose_discard(s, tx);
        });
        assert!(s.temporary.in_flight());
    });
    wait_until(&mut rt, |s| !s.temporary.in_flight());

    assert_eq!(
        rt.state.workspace.as_ref().unwrap().active_key(),
        dead_key,
        "tab with in-memory device attachment must be restored after 404 temporary_not_found"
    );
    assert_eq!(
        rt.state.composer.draft.inline_usage().0,
        1,
        "device attachment bytes must survive 404 restoration"
    );
    assert!(
        rt.state
            .screen
            .launcher()
            .and_then(|l| l.project.as_ref())
            .is_none(),
        "launcher must not retain dead project.id after 404 restoration"
    );
    assert!(
        workspace::active_workspace(&rt.state)
            .and_then(|(_, w)| w.workspace_id.as_deref())
            .is_none(),
        "saved workspace must clear dead workspace_id after 404 restoration"
    );
    assert!(
        workspace::temporary_tab_info(&rt.state, &dead_key).is_none(),
        "detached dead binding must no longer expose live temporary workspace actions"
    );
    assert!(rt.state.commands.is_none());
    assert!(rt.state.incoming.is_none());
    assert!(rt.state.stream_offline);
    assert!(rt.state.phase == crate::Phase::Failed);

    // Once the user clears the local attachment, closing detaches locally with no further server calls.
    let before_requests = server.requests().len();
    rt.update(|s, tx| {
        s.composer.draft.attachments.clear();
        strings::with_locale("en", || workspace::close(s, &dead_key, tx));
    });
    assert_eq!(
        rt.state.workspace.as_ref().unwrap().active_key(),
        "tab-0",
        "closing a dead-binding tab after clearing local drafts must detach locally"
    );
    assert_eq!(
        server.requests().len(),
        before_requests,
        "closing a dead-binding tab must not issue another /discard or DELETE request"
    );
}

#[test]
fn projects_deleted_stop_wins_over_failed_discard_reply() {
    let server = MockServer::start(vec![MockReply {
        status: "500 Internal Server Error",
        body: "{}".into(),
    }]);
    let mut rt = connected_runtime(server.backend.clone());
    open_fixture_tab(&mut rt, "ws-base", "/repo/base", false, vec![]);
    rt.update(workspace::new_tab);
    open_fixture_tab(&mut rt, "ws-gone", "/tmp/gone", true, vec![]);
    let key = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
    rt.update(|s, tx| {
        workspace::close(s, &key, tx);
        assert!(s.temporary.discarding.is_some());
        workspace::detach_stopped_temporary(s, "ws-gone", true, false, tx);
    });
    wait_until(&mut rt, |s| !s.temporary.in_flight());
    assert!(!workspace::has_tab_key(&rt.state, &key));
    assert!(!close_dialog_open(&rt.state));
    assert!(
        !server
            .requests()
            .iter()
            .any(|(req, _)| req.starts_with("DELETE "))
    );
}

#[test]
fn projects_active_quiet_refusal_preserves_neighbour_modal() {
    let server = MockServer::start(vec![MockReply {
        status: "409 Conflict",
        body: r#"{"error":"temporary_not_empty"}"#.into(),
    }]);
    let mut rt = connected_runtime(server.backend.clone());
    open_fixture_tab(&mut rt, "ws-base", "/repo/base", false, vec![]);
    rt.update(workspace::new_tab);
    open_fixture_tab(&mut rt, "ws-temp", "/tmp/quiet", true, vec![]);
    let key = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
    rt.update(|s, tx| {
        workspace::close(s, &key, tx);
        assert!(s.temporary.discarding.is_some());
        command_palette::open(s, tx);
        assert!(command_palette::is_open(s));
    });
    wait_until(&mut rt, |s| !s.temporary.in_flight());
    assert!(command_palette::is_open(&rt.state));
    assert!(!close_dialog_open(&rt.state));
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_key(), "tab-0");
    assert!(workspace::has_tab_key(&rt.state, &key));
}

#[test]
fn quiet_discard_busy_neighbour_and_inactive_explicit_refusal_focus() {
    let server = MockServer::start(vec![
        // 1. Quiet discard refusal while active neighbour is busy
        MockReply {
            status: "409 Conflict",
            body: r#"{"error":"temporary_not_empty"}"#.into(),
        },
        // 2a. Explicit discard refusal on an inactive tab while active neighbour is idle (no focus taken)
        MockReply {
            status: "500 Internal Server Error",
            body: r#"{"message":"disk busy"}"#.into(),
        },
        // 2b. Explicit discard refusal on an inactive tab while active neighbour is idle (user focused neighbour)
        MockReply {
            status: "500 Internal Server Error",
            body: r#"{"message":"disk busy"}"#.into(),
        },
        // 3. Explicit discard refusal on an inactive tab while active neighbour is busy
        MockReply {
            status: "500 Internal Server Error",
            body: r#"{"message":"disk busy"}"#.into(),
        },
        // 4. Quiet discard refusal while another modal (command palette) is open on an idle neighbour
        MockReply {
            status: "409 Conflict",
            body: r#"{"error":"temporary_not_empty"}"#.into(),
        },
    ]);
    let mut rt = connected_runtime(server.backend.clone());
    open_fixture_tab(&mut rt, "ws-base", "/repo/base", false, vec![]);
    let base_key = rt.state.workspace.as_ref().unwrap().active_key().to_owned();

    rt.update(workspace::new_tab);
    open_fixture_tab(&mut rt, "ws-temp-q", "/tmp/cn-quiet-busy", true, vec![]);
    let temp_key = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
    let focused_key = |rt: &Runtime<State>| {
        rt.elements()
            .into_iter()
            .find(|el| el.focused)
            .and_then(|el| el.key)
    };

    // 1. Quiet discard fails while active neighbour (ws-base) becomes busy:
    //    must restore tab to the strip, emit error notification, and NOT open the modal.
    assert!(rt.find("notification-bubbles").is_none());
    rt.update(|s, tx| {
        strings::with_locale("en", || workspace::close(s, &temp_key, tx));
        assert!(s.temporary.discarding.is_some());
        if let Some(l) = s.screen.launcher_mut() {
            l.pending = true;
            l.pending_restore_intent = None;
        }
        tx.focus(format!("t-{base_key}"), true);
    });
    wait_until(&mut rt, |s| !s.temporary.in_flight());
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(
        rt.state.workspace.as_ref().unwrap().active_key(),
        base_key,
        "busy neighbour must remain active on quiet discard refusal"
    );
    assert!(
        !is_open(&rt.state),
        "quiet discard refusal must not open the close modal over a busy neighbour"
    );
    assert_ne!(
        focused_key(&rt).as_deref(),
        Some(theme::CANCEL),
        "quiet discard refusal must not steal focus to modal Cancel over a busy neighbour"
    );
    let expected_title =
        strings::with_locale("en", || strings::t("temporaryInstance.discard.failedTitle"));
    assert!(
        rt.find("notification-bubbles").is_some()
            && rt.elements().into_iter().any(|el| {
                el.text.as_deref() == Some(expected_title)
                    || el
                        .label
                        .as_deref()
                        .is_some_and(|l| l.contains(expected_title))
            }),
        "quiet discard refusal over a busy neighbour must present a failure notification"
    );
    assert!(
        workspace::temporary_tab_info(&rt.state, &temp_key).is_some(),
        "stashed temporary tab must be restored into the tab strip"
    );

    // 2a. Explicit discard refusal on an INACTIVE temporary tab while active neighbour is idle
    //     and focus is empty after modal dismissal (the originating inactive tab was stashed):
    //     focus returns to the originating tab control.
    rt.update(|s, tx| {
        if let Some(l) = s.screen.launcher_mut() {
            l.pending = false;
        }
        tx.focus(format!("t-{temp_key}"), true);
    });
    settle(&mut rt);
    rt.update(|s, tx| {
        strings::with_locale("en", || {
            assert!(open_dialog(s, &temp_key, Some(format!("t-{temp_key}")), tx));
        });
    });
    settle(&mut rt);
    assert_eq!(focused_key(&rt).as_deref(), Some(theme::CANCEL));
    rt.update(|s, tx| {
        strings::with_locale("en", || choose_discard(s, tx));
    });
    wait_until(&mut rt, |s| !s.temporary.in_flight());
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_key(), base_key);
    assert_eq!(
        focused_key(&rt).as_deref(),
        Some(format!("t-{temp_key}").as_str()),
        "explicit refusal on an inactive tab must return focus when active neighbour is idle and nothing took focus"
    );

    // 2b. Explicit discard refusal on an INACTIVE temporary tab while active neighbour is idle,
    //     but the user actively moved focus onto the neighbour in flight: never steal focus.
    rt.update(|s, tx| {
        strings::with_locale("en", || {
            assert!(open_dialog(s, &temp_key, Some(format!("t-{temp_key}")), tx));
        });
    });
    settle(&mut rt);
    rt.update(|s, tx| {
        strings::with_locale("en", || choose_discard(s, tx));
        tx.focus(format!("t-{base_key}"), true);
    });
    wait_until(&mut rt, |s| !s.temporary.in_flight());
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_key(), base_key);
    assert_eq!(
        focused_key(&rt).as_deref(),
        Some(format!("t-{base_key}").as_str()),
        "async refusal must never steal focus taken by the user in the meantime"
    );

    // 3. Explicit discard refusal on an INACTIVE temporary tab while active neighbour is busy:
    //    focus must stay on the busy neighbour instead of being stolen back to the inactive tab.
    rt.update(|s, tx| {
        tx.focus(format!("t-{base_key}"), true);
        strings::with_locale("en", || {
            let _ = open_dialog(s, &temp_key, Some(format!("t-{temp_key}")), tx);
            choose_discard(s, tx);
        });
        if let Some(l) = s.screen.launcher_mut() {
            l.pending = true;
            l.pending_restore_intent = None;
        }
        tx.focus(format!("t-{base_key}"), true);
    });
    wait_until(&mut rt, |s| !s.temporary.in_flight());
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_key(), base_key);
    assert_eq!(
        focused_key(&rt).as_deref(),
        Some(format!("t-{base_key}").as_str()),
        "explicit refusal on an inactive tab must not steal focus from a busy neighbour"
    );

    // 4. Quiet discard refusal while another modal (command palette) is open on an IDLE neighbour:
    //    must restore the tab, keep the other modal open, NOT open the temporary close modal,
    //    and emit a failure notification.
    rt.update(|s, tx| {
        if let Some(l) = s.screen.launcher_mut() {
            l.pending = false;
        }
        strings::with_locale("en", || {
            workspace::close(s, &temp_key, tx);
            assert!(s.temporary.discarding.is_some());
            command_palette::open(s, tx);
            assert!(command_palette::is_open(s));
        });
    });
    wait_until(&mut rt, |s| !s.temporary.in_flight());
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        command_palette::is_open(&rt.state),
        "other open modal must remain undisturbed on quiet discard refusal"
    );
    assert!(
        !is_open(&rt.state),
        "quiet discard refusal must not stack the temporary close modal over another open modal"
    );
    assert!(
        workspace::temporary_tab_info(&rt.state, &temp_key).is_some(),
        "stashed temporary tab must still be restored into the strip"
    );
    assert!(
        rt.find("notification-bubbles").is_some(),
        "quiet discard refusal suppressed by another open modal must present a failure notification"
    );
}

#[test]
fn pending_abandons_preserves_other_targets_and_rejects_unattested_connection() {
    let server = MockServer::start(vec![MockReply {
        status: "204 No Content",
        body: String::new(),
    }]);
    let other_server = MockServer::start(vec![]);
    let mut rt = connected_runtime(server.backend.clone());

    // Queue an abandon for `server` while authentication is required.
    rt.update(|s, _| {
        if let Some(l) = s.screen.launcher_mut() {
            l.authentication_required = true;
        }
        queue_abandon(
            s,
            server.backend.clone(),
            "/tmp/cn-other-target".into(),
            Some("req-preserve".into()),
        );
    });
    assert_eq!(rt.state.temporary.pending_abandons.len(), 1);

    // 1. Switch launcher connection to an unattested client on the SAME URL (missing server_identity):
    //    same_abandon_target must refuse, keep the queued entry, send 0 requests, and report changed=false.
    let unattested_same_url =
        Backend::unauthenticated(&format!("http://{}/", server.addr)).unwrap();
    assert!(unattested_same_url.client.server_identity().is_none());
    rt.update(|s, tx| {
        if let Some(l) = s.screen.launcher_mut() {
            l.authentication_required = false;
            l.connection = Some(unattested_same_url.clone());
        }
        assert!(
            !poll(s, tx),
            "poll must return false when no pending abandon matches the unattested connection"
        );
    });
    assert_eq!(
        rt.state.temporary.pending_abandons.len(),
        1,
        "unattested connection must preserve pending_abandons instead of dropping them"
    );
    assert!(rt.state.temporary.in_flight_abandons.is_empty());

    // 2. Switch launcher connection to a DIFFERENT server (attested, different base URL):
    //    must also preserve the entry and report changed=false without sending to the other server.
    rt.update(|s, tx| {
        if let Some(l) = s.screen.launcher_mut() {
            l.connection = Some(other_server.backend.clone());
        }
        assert!(
            !poll(s, tx),
            "poll must return false when pending_abandons only holds entries for another server"
        );
    });
    assert_eq!(
        rt.state.temporary.pending_abandons.len(),
        1,
        "connecting to another server must not discard pending_abandons for the first server"
    );
    assert!(
        other_server
            .requests()
            .iter()
            .all(|(req, _)| req != "POST /api/workspaces/temporary/abandon HTTP/1.1"),
        "other server must never receive an abandon belonging to the first server"
    );

    // 3. Reconnect to the attested matching server: poll returns true and drains cleanly with 204.
    rt.update(|s, tx| {
        if let Some(l) = s.screen.launcher_mut() {
            l.connection = Some(server.backend.clone());
        }
        assert!(
            poll(s, tx),
            "poll must return true once a matching attested connection dispatches the preserved abandon"
        );
    });
    wait_until(&mut rt, |s| {
        s.temporary.pending_abandons.is_empty() && s.temporary.in_flight_abandons.is_empty()
    });
    assert_eq!(
        server
            .requests()
            .iter()
            .filter(|(req, _)| req == "POST /api/workspaces/temporary/abandon HTTP/1.1")
            .count(),
        1,
        "preserved abandon must finally be delivered once the matching server reconnects"
    );
}

#[test]
fn closing_unopened_restored_temporary_tab_restores_and_runs_temporary_close() {
    let server = MockServer::start(vec![
        // 1. Activating the unopened restored temporary tab restores its workspace + sessions
        MockReply {
            status: "200 OK",
            body: r#"{"id":"ws-restored-temp","location":{"directory":"/tmp/cn-restored"},"temporary":true}"#.into(),
        },
        MockReply {
            status: "200 OK",
            body: r#"{"data":[],"cursor":{}}"#.into(),
        },
        // 2. Once bound and untouched, queued temporary close runs quiet onlyIfEmpty discard
        MockReply {
            status: "200 OK",
            body: r#"{"ok":true}"#.into(),
        },
    ]);
    let mut rt = connected_runtime(server.backend.clone());
    // Seed tab-0 as active ordinary workspace and tab-1 as an unopened restored temporary tab.
    rt.update(|s, _| {
        let mut ui = workspace::Ui::new();
        ui.fixture_hydrate(workspace::Snapshot {
            revision: 1,
            saved_at: 1,
            panel_widths: Default::default(),
            file_wrap: None,
            tabs: vec![
                workspace::Tab::Workspace(workspace::Workspace {
                    backend_id: Some("external".into()),
                    server_id: Some("srv-temp".into()),
                    folder: "/repo/base".into(),
                    project_name: None,
                    temporary: false,
                    occurrence: 1,
                    workspace_id: None,
                    active_session_id: None,
                    drafts: Default::default(),
                    attachment_drafts: Default::default(),
                    attachment_parts: Default::default(),
                    view: Default::default(),
                }),
                workspace::Tab::Workspace(workspace::Workspace {
                    backend_id: Some("external".into()),
                    server_id: Some("srv-temp".into()),
                    folder: "/tmp/cn-restored".into(),
                    project_name: None,
                    temporary: true,
                    occurrence: 1,
                    workspace_id: None,
                    active_session_id: None,
                    drafts: Default::default(),
                    attachment_drafts: Default::default(),
                    attachment_parts: Default::default(),
                    view: Default::default(),
                }),
            ],
            active: Some(0),
        });
        ui.fixture_ready();
        s.workspace = Some(ui);
        if let Some(l) = s.screen.launcher_mut() {
            l.project = Some(Project {
                id: "ws-base".into(),
                path: "/repo/base".into(),
                temporary: false,
            });
        }
        workspace::opened(
            s,
            &Project {
                id: "ws-base".into(),
                path: "/repo/base".into(),
                temporary: false,
            },
        );
    });
    assert_eq!(rt.state.workspace.as_ref().unwrap().tab_count(), 2);
    assert!(workspace::temporary_tab_info(&rt.state, "tab-1").is_none());

    // Closing the unopened restored temporary tab must restore it and dispatch /discard rather
    // than silently detaching it as an ordinary tab and orphaning the temporary folder.
    rt.update(|s, tx| {
        strings::with_locale("en", || workspace::close(s, "tab-1", tx));
    });
    assert_eq!(
        rt.state.workspace.as_ref().unwrap().tab_count(),
        2,
        "unopened restored temporary tab must not detach before binding"
    );
    wait_until(&mut rt, |s| {
        s.workspace.as_ref().is_some_and(|ui| ui.tab_count() == 1) && !s.temporary.in_flight()
    });
    assert!(
        server.requests().iter().any(|(req, body)| {
            req == "POST /api/workspaces/ws-restored-temp/discard HTTP/1.1"
                && body.contains("\"onlyIfEmpty\":true")
        }),
        "closing an unopened restored temporary tab must run temporary discard after restore"
    );
}

#[test]
fn keeping_temporary_workspace_records_folder_and_custom_name_in_recent_folders() {
    let server = MockServer::start(vec![
        // 1. POST /api/workspaces/ws-temp-keep-rec/keep
        MockReply {
            status: "200 OK",
            body: r#"{"ok":true}"#.into(),
        },
    ]);
    let mut rt = connected_runtime(server.backend.clone());
    open_fixture_tab(
        &mut rt,
        "ws-temp-keep-rec",
        "/tmp/cn-kept-recent",
        true,
        vec![Session {
            id: "s-1".into(),
            title: "Work".into(),
        }],
    );
    let temp_key = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
    rt.update(|s, tx| {
        crate::settings::fixture_state(
            s,
            serde_json::json!({
                "locale": "en",
                "recentFolders": []
            }),
        );
        workspace::rename_tab(s, &temp_key, "Kept Scratch");
        strings::with_locale("en", || {
            assert!(keep_tab(s, &temp_key, tx));
        });
    });
    wait_until(&mut rt, |s| {
        !s.temporary.in_flight()
            && server
                .requests()
                .iter()
                .any(|(req, _)| req == "PATCH /api/storage/state/ui HTTP/1.1")
    });
    let patch_body = server
        .requests()
        .into_iter()
        .find_map(|(req, body)| (req == "PATCH /api/storage/state/ui HTTP/1.1").then_some(body))
        .expect("expected recentFolders PATCH after Keep");
    assert!(
        patch_body.contains("/tmp/cn-kept-recent") && patch_body.contains("Kept Scratch"),
        "Keep must persist the kept folder and its custom name to ui.recentFolders, got: {patch_body}"
    );
}

fn seed_active_base_and_unopened_temp_tab(
    rt: &mut Runtime<State>,
    temp_folder: &str,
    temp_server_id: Option<&str>,
    temp_backend_id: Option<&str>,
) {
    rt.update(|s, _| {
        let mut ui = workspace::Ui::new();
        ui.fixture_hydrate(workspace::Snapshot {
            revision: 1,
            saved_at: 1,
            panel_widths: Default::default(),
            file_wrap: None,
            tabs: vec![
                workspace::Tab::Workspace(workspace::Workspace {
                    backend_id: Some("external".into()),
                    server_id: Some("srv-temp".into()),
                    folder: "/repo/base".into(),
                    project_name: None,
                    temporary: false,
                    occurrence: 1,
                    workspace_id: None,
                    active_session_id: None,
                    drafts: Default::default(),
                    attachment_drafts: Default::default(),
                    attachment_parts: Default::default(),
                    view: Default::default(),
                }),
                workspace::Tab::Workspace(workspace::Workspace {
                    backend_id: temp_backend_id.map(str::to_owned),
                    server_id: temp_server_id.map(str::to_owned),
                    folder: temp_folder.into(),
                    project_name: Some("Restored Scratch".into()),
                    temporary: true,
                    occurrence: 1,
                    workspace_id: None,
                    active_session_id: None,
                    drafts: Default::default(),
                    attachment_drafts: Default::default(),
                    attachment_parts: Default::default(),
                    view: Default::default(),
                }),
            ],
            active: Some(0),
        });
        ui.fixture_ready();
        s.workspace = Some(ui);
        let base = Project {
            id: "ws-base".into(),
            path: "/repo/base".into(),
            temporary: false,
        };
        if let Some(l) = s.screen.launcher_mut() {
            l.project = Some(base.clone());
        }
        workspace::opened(s, &base);
    });
}

#[test]
fn closing_non_empty_unopened_restored_temp_tab_opens_dialog_and_keep_with_close_persists_recent() {
    let server = MockServer::start(vec![
        // 1. Restore returns a temporary workspace with an existing session (non-empty).
        MockReply {
            status: "200 OK",
            body: r#"{"id":"ws-restored-nonempty","location":{"directory":"/tmp/cn-nonempty"},"temporary":true}"#.into(),
        },
        MockReply {
            status: "200 OK",
            body: r#"{"data":[{"id":"s-1","title":"Work","location":{"directory":"/tmp/cn-nonempty"},"time":{"created":1,"updated":1}}],"cursor":{}}"#.into(),
        },
        // 2. User chooses Keep in the dialog (close_after = true).
        MockReply {
            status: "200 OK",
            body: r#"{"ok":true}"#.into(),
        },
    ]);
    let mut rt = connected_runtime(server.backend.clone());
    seed_active_base_and_unopened_temp_tab(
        &mut rt,
        "/tmp/cn-nonempty",
        Some("srv-temp"),
        Some("external"),
    );
    rt.update(|s, _| {
        crate::settings::fixture_state(
            s,
            serde_json::json!({ "locale": "en", "recentFolders": [] }),
        );
    });
    rt.update(|s, tx| {
        strings::with_locale("en", || workspace::close(s, "tab-1", tx));
    });
    wait_until(&mut rt, close_dialog_open);
    assert!(
        rt.state.temporary.pending_close_tab.is_none(),
        "pending_close_tab must clear once the Keep/Discard dialog opens"
    );

    rt.update(|s, tx| {
        strings::with_locale("en", || choose_keep(s, tx));
    });
    wait_until(&mut rt, |s| {
        s.workspace.as_ref().is_some_and(|ui| ui.tab_count() == 1)
            && !s.temporary.in_flight()
            && server
                .requests()
                .iter()
                .any(|(req, _)| req == "PATCH /api/storage/state/ui HTTP/1.1")
    });
    let patch_body = server
        .requests()
        .into_iter()
        .find_map(|(req, body)| (req == "PATCH /api/storage/state/ui HTTP/1.1").then_some(body))
        .expect("expected recentFolders PATCH after dialog Keep");
    assert!(
        patch_body.contains("/tmp/cn-nonempty") && patch_body.contains("Restored Scratch"),
        "Keep with close_after must persist kept folder and name: {patch_body}"
    );
}

#[test]
fn closing_unopened_restored_temp_tab_that_restores_non_temporary_closes_as_ordinary() {
    let server = MockServer::start(vec![
        // Server reports workspace is no longer temporary (already kept elsewhere).
        MockReply {
            status: "200 OK",
            body: r#"{"id":"ws-already-kept","location":{"directory":"/tmp/cn-kept-elsewhere"},"temporary":false}"#.into(),
        },
        MockReply {
            status: "200 OK",
            body: r#"{"data":[],"cursor":{}}"#.into(),
        },
    ]);
    let mut rt = connected_runtime(server.backend.clone());
    seed_active_base_and_unopened_temp_tab(
        &mut rt,
        "/tmp/cn-kept-elsewhere",
        Some("srv-temp"),
        Some("external"),
    );
    rt.update(|s, tx| {
        strings::with_locale("en", || workspace::close(s, "tab-1", tx));
    });
    wait_until(&mut rt, |s| {
        s.workspace.as_ref().is_some_and(|ui| ui.tab_count() == 1)
            && s.temporary.pending_close_tab.is_none()
    });
    assert!(
        server
            .requests()
            .iter()
            .all(|(req, _)| !req.contains("/discard")),
        "workspace restored as temporary=false must close as ordinary without /discard"
    );
}

#[test]
fn closing_unrestorable_unopened_temp_tab_detaches_without_switching_tabs() {
    // Disconnected, auth-required, and mismatched-server unopened temporary tabs must detach
    // immediately without switching away from the active tab or queuing pending_close_tab.
    for case in ["disconnected", "auth_required", "mismatched_server"] {
        let server = MockServer::start(vec![]);
        let mut rt = connected_runtime(server.backend.clone());
        let server_id = if case == "mismatched_server" {
            Some("srv-other")
        } else {
            Some("srv-temp")
        };
        seed_active_base_and_unopened_temp_tab(
            &mut rt,
            "/tmp/cn-unrestorable",
            server_id,
            Some("external"),
        );
        rt.update(|s, _| {
            if let Some(l) = s.screen.launcher_mut() {
                if case == "disconnected" {
                    l.connection = None;
                } else if case == "auth_required" {
                    l.authentication_required = true;
                }
            }
        });
        rt.update(|s, tx| {
            strings::with_locale("en", || workspace::close(s, "tab-1", tx));
        });
        assert_eq!(
            rt.state.workspace.as_ref().unwrap().tab_count(),
            1,
            "{case}: unrestorable unopened temporary tab must detach immediately"
        );
        assert_eq!(
            rt.state.workspace.as_ref().unwrap().active_key(),
            "tab-0",
            "{case}: active tab must not switch away"
        );
        assert!(
            rt.state.temporary.pending_close_tab.is_none(),
            "{case}: must not queue pending_close_tab"
        );
    }
}

#[test]
fn failed_restore_for_unopened_temporary_tab_clears_pending_close() {
    let server = MockServer::start(vec![MockReply {
        status: "500 Internal Server Error",
        body: r#"{"error":"boom"}"#.into(),
    }]);
    let mut rt = connected_runtime(server.backend.clone());
    seed_active_base_and_unopened_temp_tab(
        &mut rt,
        "/tmp/cn-fail-restore",
        Some("srv-temp"),
        Some("external"),
    );
    rt.update(|s, tx| {
        strings::with_locale("en", || workspace::close(s, "tab-1", tx));
    });
    assert_eq!(
        rt.state.temporary.pending_close_tab.as_deref(),
        Some("tab-1")
    );
    wait_until(&mut rt, |s| {
        s.screen.launcher().is_some_and(|l| l.error.is_some())
            && s.temporary.pending_close_tab.is_none()
    });
}

#[test]
fn finish_discarded_cleans_up_session_snapshots_and_recall() {
    let server = MockServer::start(vec![
        MockReply {
            status: "200 OK",
            body: r#"{"ok":true}"#.into(),
        },
        MockReply {
            status: "200 OK",
            body: r#"{"ok":true}"#.into(),
        },
    ]);
    let mut rt = connected_runtime(server.backend.clone());
    open_fixture_tab(&mut rt, "ws-temp-cleanup", "/tmp/cn-cleanup", true, vec![]);
    let first_key = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
    rt.update(|s, tx| {
        workspace::new_tab(s, tx);
    });
    open_fixture_tab(&mut rt, "ws-temp-cleanup", "/tmp/cn-cleanup", true, vec![]);
    let second_key = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
    assert_ne!(first_key, second_key);
    let row: crate::history::Row = crate::history::decode_message(&json!({
        "id": "m-1",
        "type": "assistant",
        "time": { "completed": 1 },
        "content": [{ "type": "text", "text": "hello cached snapshot" }]
    }))
    .unwrap()
    .into();
    rt.update(|s, _| {
        let mut draft = crate::composer::draft::Draft::default();
        draft.attach(crate::composer::draft::Attachment::Pasted {
            id: 1,
            text: std::sync::Arc::from("pasted recall payload"),
        });
        s.prompt_history
            .fixture_push_with_draft(&first_key, "ses-1", String::new(), draft);
        s.session_snapshots
            .fixture_save_warm("ws-temp-cleanup", "ses-1", &[row]);
    });
    assert!(rt.state.session_snapshots.retained_bytes() > 0);
    assert!(rt.state.prompt_history.retained_bytes() > 0);

    // Discarding the first tab forgets its recall entry while keeping snapshots for its sibling.
    rt.update(|s, tx| {
        strings::with_locale("en", || workspace::close(s, &first_key, tx));
    });
    wait_until(&mut rt, |s| !s.temporary.in_flight());
    assert_eq!(
        rt.state.prompt_history.retained_bytes(),
        0,
        "finish_discarded must forget composer recall entries for the discarded tab"
    );
    assert!(
        rt.state.session_snapshots.retained_bytes() > 0,
        "finish_discarded must keep session snapshots while a sibling tab still references the workspace"
    );

    // Discarding the last tab for that workspace removes its cached session snapshots.
    rt.update(|s, tx| {
        strings::with_locale("en", || workspace::close(s, &second_key, tx));
    });
    wait_until(&mut rt, |s| !s.temporary.in_flight());
    assert_eq!(
        rt.state.session_snapshots.retained_bytes(),
        0,
        "finish_discarded must remove cached session snapshots once the last tab for the workspace closes"
    );
}

#[test]
fn keeping_primary_host_temp_tab_while_saved_server_active_patches_primary_and_not_temporary_skips_patch()
 {
    let server = MockServer::start(vec![
        // 1. First Keep succeeds while saved-server tab is active -> patches primary host recentFolders.
        MockReply {
            status: "200 OK",
            body: r#"{"ok":true}"#.into(),
        },
        // 2. Second Keep in a row while saved-server tab is active -> chains on optimistic snapshot.
        MockReply {
            status: "200 OK",
            body: r#"{"ok":true}"#.into(),
        },
        // 3. Keep returns 409 temporary_not_temporary -> clears mark without overwriting recentFolders.
        MockReply {
            status: "409 Conflict",
            body: r#"{"error":"temporary_not_temporary"}"#.into(),
        },
    ]);
    let mut rt = connected_runtime(server.backend.clone());
    open_fixture_tab(
        &mut rt,
        "ws-temp-primary-bg",
        "/tmp/cn-primary-bg",
        true,
        vec![Session {
            id: "s-1".into(),
            title: "Work".into(),
        }],
    );
    let temp_key = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
    rt.update(|s, tx| {
        workspace::new_tab(s, tx);
    });
    open_fixture_tab(
        &mut rt,
        "ws-temp-primary-bg-2",
        "/tmp/cn-primary-bg-2",
        true,
        vec![Session {
            id: "s-2".into(),
            title: "Work 2".into(),
        }],
    );
    let temp_key_2 = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
    rt.update(|s, tx| {
        crate::settings::fixture_state(
            s,
            serde_json::json!({
                "locale": "en",
                "recentFolders": [],
                "remoteServers": [{
                    "id": "srv-remote",
                    "name": "Remote",
                    "baseUrl": "http://127.0.0.1:9999"
                }]
            }),
        );
        workspace::rename_tab(s, &temp_key, "BG Kept");
        workspace::rename_tab(s, &temp_key_2, "BG Kept 2");
        // Switch launcher to a saved server while keeping both primary-host temp tabs open.
        workspace::new_tab(s, tx);
        if let Some(l) = s.screen.launcher_mut() {
            let profile = codenomad_client::settings::servers::RemoteServerProfile {
                id: "srv-remote".into(),
                name: "Remote".into(),
                base_url: "http://127.0.0.1:9999".into(),
                skip_tls_verify: false,
                tls_pin: None,
                ssh: None,
                extra: Default::default(),
            };
            let remote = Backend::unauthenticated("http://127.0.0.1:9999").unwrap();
            crate::launcher::saved_server::activate(
                l,
                Some(crate::launcher::saved_server::Selection::fixture_connected(
                    profile,
                    remote,
                    "remote-id".into(),
                )),
            );
        }
        strings::with_locale("en", || {
            assert!(keep_tab(s, &temp_key, tx));
        });
    });
    wait_until(&mut rt, |s| {
        !s.temporary.in_flight()
            && server
                .requests()
                .iter()
                .filter(|(req, _)| req == "PATCH /api/storage/state/ui HTTP/1.1")
                .count()
                == 1
    });
    assert!(
        rt.state
            .screen
            .launcher()
            .is_some_and(|l| l.saved_server.is_some()),
        "saved server selection must remain active during primary-host Keep"
    );
    assert!(
        crate::settings::recent_folders(&rt.state)
            .iter()
            .any(|(path, _, name)| path == "/tmp/cn-primary-bg"
                && name.as_deref() == Some("BG Kept")),
        "remember_kept_recent must update local settings snapshot so chained Keeps do not overwrite earlier recents"
    );

    // Second Keep while saved-server is still active must preserve the first kept folder.
    rt.update(|s, tx| {
        strings::with_locale("en", || {
            assert!(keep_tab(s, &temp_key_2, tx));
        });
    });
    wait_until(&mut rt, |s| {
        !s.temporary.in_flight()
            && server
                .requests()
                .iter()
                .filter(|(req, _)| req == "PATCH /api/storage/state/ui HTTP/1.1")
                .count()
                == 2
    });
    let second_patch = server
        .requests()
        .into_iter()
        .filter(|(req, _)| req == "PATCH /api/storage/state/ui HTTP/1.1")
        .nth(1)
        .map(|(_, body)| body)
        .expect("expected second recentFolders PATCH");
    assert!(
        second_patch.contains("/tmp/cn-primary-bg")
            && second_patch.contains("BG Kept")
            && second_patch.contains("/tmp/cn-primary-bg-2")
            && second_patch.contains("BG Kept 2"),
        "chained Keep while saved-server active must retain earlier kept recent: {second_patch}"
    );

    // Switch back to the primary host before opening key2 so keep_tab actually reaches the
    // primary-host server and exercises the 409 temporary_not_temporary response path.
    rt.update(|s, _| {
        if let Some(l) = s.screen.launcher_mut() {
            crate::launcher::saved_server::activate(l, None);
        }
    });
    open_fixture_tab(
        &mut rt,
        "ws-temp-already-not-temp",
        "/tmp/cn-not-temp",
        true,
        vec![],
    );
    let key2 = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
    assert!(workspace::temporary_tab_info(&rt.state, &key2).is_some());
    rt.update(|s, tx| {
        strings::with_locale("en", || {
            assert!(keep_tab(s, &key2, tx));
        });
    });
    wait_until(&mut rt, |s| !s.temporary.in_flight());
    assert!(
        server
            .requests()
            .iter()
            .any(|(req, _)| req == "POST /api/workspaces/ws-temp-already-not-temp/keep HTTP/1.1"),
        "second Keep must actually hit the primary-host mock server"
    );
    assert!(
        workspace::temporary_tab_info(&rt.state, &key2).is_none(),
        "409 temporary_not_temporary Keep response must still clear the tab's temporary mark"
    );
    let patches_after_third = server
        .requests()
        .iter()
        .filter(|(req, _)| req == "PATCH /api/storage/state/ui HTTP/1.1")
        .count();
    assert_eq!(
        patches_after_third, 2,
        "temporary_not_temporary Keep response must not overwrite or re-add recentFolders"
    );
}
