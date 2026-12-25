use super::*;
use crate::{
    Screen, State,
    backend::Backend,
    catalog::{Project, Session},
    init,
    launcher::Launcher,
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

mod close_dialog_and_focus;
mod creation_and_abandon;
mod discard_recovery_and_sync;
mod keep_and_recents;
mod unopened_restore_close;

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
        Self::start_with_state(replies, TEMPORARY_CAPABILITIES, None, json!({}))
    }

    fn start_with_ui_state(replies: Vec<MockReply>, initial_ui_state: serde_json::Value) -> Self {
        Self::start_with_state(replies, TEMPORARY_CAPABILITIES, None, initial_ui_state)
    }

    fn start_with(
        replies: Vec<MockReply>,
        capabilities_json: &str,
        temporary_list_body: Option<&'static str>,
    ) -> Self {
        Self::start_with_state(replies, capabilities_json, temporary_list_body, json!({}))
    }

    fn start_with_state(
        replies: Vec<MockReply>,
        capabilities_json: &str,
        temporary_list_body: Option<&'static str>,
        initial_ui_state: serde_json::Value,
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
            let mut ui_state = initial_ui_state;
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
        let deadline = Instant::now() + Duration::from_secs(30);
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
    l.connection = Some(backend.clone());
    l.server_id = Some("srv-temp".into());
    s.screen = Screen::Launcher(Box::new(l));
    let mut ui = workspace::Ui::new();
    ui.fixture_ready();
    s.workspace = Some(ui);
    let mut rt = Runtime::new(s, english, (1400.0, 900.0), Env::new(false, 1.0));
    rt.on_key =
        Some(|s, event, tx| strings::with_locale("en", || crate::shell::keys(s, event, tx)));
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        rt.update(|s, tx| {
            let _ = strings::with_locale("en", || crate::poll(s, 0.0, tx));
        });
        rt.frame(1.0 / 60.0);
        if rt.find("browse").is_some()
            && matches!(
                crate::settings::notification_route(
                    &rt.state,
                    &backend,
                    crate::shell::notifications::Category::Projects,
                ),
                crate::settings::ConfirmedRoute::Ready(..)
                    | crate::settings::ConfirmedRoute::Missing
            )
        {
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
    let deadline = Instant::now() + Duration::from_secs(30);
    while !pred(&rt.state) {
        assert!(Instant::now() < deadline, "timed out waiting for state");
        rt.update(|s, tx| {
            let _ = strings::with_locale("en", || crate::poll(s, 0.0, tx));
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
