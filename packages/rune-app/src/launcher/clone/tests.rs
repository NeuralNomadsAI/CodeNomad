use super::*;
use crate::shell::directory_browser;
use codenomad_client::workspaces_clone::repository_folder_name;
use std::{
    sync::{Arc, Mutex, mpsc},
    thread,
    time::Instant,
};

/// Budget for one fixture wait. This is a hang guard, not a latency
/// assertion: stages poll until progress is made and normally finish in
/// milliseconds, but on a loaded shared builder a single stage can
/// legitimately take far longer in elapsed time. A tight budget flakes
/// there; a genuinely stuck fixture still panics, just later.
const FIXTURE_DEADLINE: Duration = Duration::from_secs(30);

#[test]
fn clone_destination_suggestions_match_solid_contract() {
    assert_eq!(
        repository_folder_name("https://github.com/NeuralNomadsAI/CodeNomad.git"),
        "CodeNomad"
    );
    assert_eq!(
        repository_folder_name("https://github.com/org/repo.git?ref=main#readme"),
        "repo"
    );
    assert_eq!(
        repository_folder_name("git@github.com:org/my-project.git"),
        "my-project"
    );
    assert_eq!(repository_folder_name("/srv/repos/app/.git"), "app");
    assert_eq!(repository_folder_name("https://host/org/dépôt"), "dépôt");
    assert_eq!(
        repository_folder_name("https://host/org/dépôt.git"),
        "dépôt"
    );
    assert_eq!(
        repository_folder_name("https://host/org/dépôt/.git"),
        "dépôt"
    );
    assert_eq!(repository_folder_name("https://host/org/ôabc"), "ôabc");
    assert_eq!(repository_folder_name(".."), "");
    assert_eq!(repository_folder_name("."), "");

    assert_eq!(parent_directory(r"D:\CodeNomad"), r"D:\");
    assert_eq!(parent_directory(r"D:\work\CodeNomad\"), r"D:\work");
    assert_eq!(parent_directory("a//"), "");
    assert_eq!(parent_directory("a/b//"), "a");
    assert_eq!(
        parent_directory("/Users/alice/work/app/"),
        "/Users/alice/work"
    );
    assert_eq!(parent_directory("/alpha"), "/");
    assert_eq!(parent_directory(r"\\server\share"), r"\\server\share\");
    assert_eq!(parent_directory(r"\\server\share\"), r"\\server\share\");

    assert_eq!(
        suggest_clone_destination(Some(r"D:\work"), "https://github.com/org/demo.git"),
        r"D:\work\demo"
    );
    assert_eq!(
        suggest_clone_destination(Some(r"D:\"), "https://github.com/org/demo.git"),
        r"D:\demo"
    );
    assert_eq!(
        suggest_clone_destination(Some("/Users/alice/work"), "https://github.com/org/demo.git"),
        "/Users/alice/work/demo"
    );
    assert_eq!(
        suggest_clone_destination(None, "https://github.com/org/demo.git"),
        ""
    );
}

#[test]
fn projects_clone_suggests_child_of_posix_parent_ending_in_backslash() {
    assert_eq!(
        suggest_clone_destination(Some(r"/srv/work\"), "https://example.org/demo.git"),
        r"/srv/work\/demo"
    );
}

#[test]
fn projects_clone_recent_posix_project_with_literal_backslash() {
    assert_eq!(parent_directory(r"/srv/work\demo"), "/srv");
}

#[test]
fn projects_clone_local_posix_repository_with_literal_backslash() {
    assert_eq!(repository_folder_name(r"/srv/work\demo.git"), r"work\demo");
}

#[test]
fn projects_clone_local_posix_repository_with_literal_colon() {
    assert_eq!(repository_folder_name("/srv/work:demo.git"), "work:demo");
}

fn launcher_test_state() -> State {
    let mut s = crate::init();
    s.screen = crate::screen::Screen::Launcher(Box::new(launcher::Launcher::fixture()));
    let mut ui = workspace::Ui::new();
    ui.fixture_ready();
    s.workspace = Some(ui);
    s
}

#[test]
fn clone_loads_persisted_last_clone_parent_from_ui_state_with_expected_precedence() {
    let mut s = launcher_test_state();
    crate::settings::fixture_state(
        &mut s,
        serde_json::json!({
            "lastCloneParent": "/srv/persisted-clones",
            "recentFolders": [
                { "path": "/Users/alice/work/alpha", "lastAccessed": 5000 }
            ]
        }),
    );
    assert_eq!(
        suggested_clone_parent(&s).as_deref(),
        Some("/srv/persisted-clones")
    );

    // Typing a repository URL uses persisted lastCloneParent over recentFolders.
    set_repository_url_for_test(&mut s, "https://github.com/org/demo.git");
    assert_eq!(
        s.screen.launcher().unwrap().clone.destination_path.text,
        "/srv/persisted-clones/demo"
    );

    // Explicitly browsing a clone parent takes precedence over persisted lastCloneParent.
    choose_clone_parent(&mut s, "/tmp/chosen".to_owned());
    assert_eq!(suggested_clone_parent(&s).as_deref(), Some("/tmp/chosen"));
    assert_eq!(
        s.screen.launcher().unwrap().clone.destination_path.text,
        "/tmp/chosen/demo"
    );

    // Connection reset clears in-memory clone parent state so another server starts clean.
    s.screen
        .launcher_mut()
        .unwrap()
        .clone
        .reset_for_connection_change();
    assert!(
        s.screen
            .launcher()
            .unwrap()
            .clone
            .last_clone_parent
            .is_none()
    );
}

struct CloneServer {
    addr: std::net::SocketAddr,
    patches: Arc<Mutex<Vec<serde_json::Value>>>,
    paths: mpsc::Receiver<(&'static str, String)>,
    stop: mpsc::Sender<()>,
}

impl Drop for CloneServer {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        let _ = std::net::TcpStream::connect(self.addr);
    }
}

fn clone_server(
    reply_path: Option<&'static str>,
    saved_parent: Option<&'static str>,
) -> CloneServer {
    use std::{
        io::{Read, Write},
        net::TcpListener,
    };

    let ui_state = Arc::new(Mutex::new(serde_json::json!({
        "lastCloneParent": "/srv/initial-parent",
        "recentFolders": []
    })));
    let patches: Arc<Mutex<Vec<serde_json::Value>>> = Arc::new(Mutex::new(Vec::new()));
    let ui_srv = ui_state.clone();
    let patches_srv = patches.clone();

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock server");
    let addr = listener.local_addr().unwrap();
    let (stop, stopped) = mpsc::channel();
    let (record, paths) = mpsc::channel();
    let _server = thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            if stopped.try_recv().is_ok() {
                break;
            }
            let record = record.clone();
            let ui_srv = ui_srv.clone();
            let patches_srv = patches_srv.clone();
            thread::spawn(move || {
                let mut stream = stream;
                let _ = stream.set_read_timeout(Some(FIXTURE_DEADLINE));
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                let mut header_end = None;
                let mut content_len = 0usize;
                loop {
                    let Ok(n) = stream.read(&mut chunk) else {
                        break;
                    };
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    if header_end.is_none()
                        && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
                    {
                        header_end = Some(pos + 4);
                        let headers = String::from_utf8_lossy(&buf[..pos]);
                        for line in headers.lines() {
                            if let Some((k, v)) = line.split_once(':')
                                && k.trim().eq_ignore_ascii_case("content-length")
                            {
                                content_len = v.trim().parse().unwrap_or(0);
                            }
                        }
                    }
                    if let Some(end) = header_end
                        && buf.len() >= end + content_len
                    {
                        break;
                    }
                }
                let Some(end) = header_end else {
                    return;
                };
                let req_line = String::from_utf8_lossy(&buf[..end])
                    .lines()
                    .next()
                    .unwrap_or("")
                    .to_owned();
                let body_bytes = &buf[end..buf.len().min(end + content_len)];
                let (status, payload) = if req_line.starts_with("GET /api/meta") {
                    (
                        "200 OK",
                        r#"{"serverId":"srv-clone-persist","apiContract":1,"capabilities":["workspaces","workspace-clone"]}"#.to_owned(),
                    )
                } else if req_line.starts_with("GET /api/storage/state/ui") {
                    ("200 OK", ui_srv.lock().unwrap().to_string())
                } else if req_line.starts_with("PATCH /api/storage/state/ui") {
                    let patch: serde_json::Value =
                        serde_json::from_slice(body_bytes).unwrap_or(serde_json::Value::Null);
                    patches_srv.lock().unwrap().push(patch.clone());
                    let mut current = ui_srv.lock().unwrap();
                    if let (Some(dst), Some(src)) = (current.as_object_mut(), patch.as_object()) {
                        for (k, v) in src {
                            dst.insert(k.clone(), v.clone());
                        }
                    }
                    if let Some(parent) = saved_parent {
                        current["lastCloneParent"] = serde_json::json!(parent);
                    }
                    ("200 OK", current.to_string())
                } else if req_line.starts_with("GET /api/storage/config/") {
                    ("200 OK", "{}".to_owned())
                } else if req_line.starts_with("POST /api/workspaces/clone") {
                    let parsed: serde_json::Value =
                        serde_json::from_slice(body_bytes).unwrap_or(serde_json::Value::Null);
                    // Legacy servers strip both separator kinds even on POSIX.
                    let path = parsed["destinationPath"]
                        .as_str()
                        .unwrap()
                        .trim()
                        .trim_end_matches(['/', '\\']);
                    let kind = if parsed["cleanup"] == true {
                        "cleanup"
                    } else {
                        "clone"
                    };
                    let _ = record.send((kind, path.to_owned()));
                    (
                        "201 Created",
                        serde_json::json!({ "path": reply_path.unwrap_or(path) }).to_string(),
                    )
                } else if reply_path.is_some() && req_line.starts_with("POST /api/workspaces ") {
                    let body: serde_json::Value = serde_json::from_slice(body_bytes).unwrap();
                    let path = body["path"].as_str().unwrap();
                    let _ = record.send(("open", path.to_owned()));
                    let project = serde_json::json!({
                        "id": "ws_clone",
                        "requestId": body["requestId"],
                        "location": { "directory": path.trim_end_matches('/') }
                    });
                    ("201 Created", project.to_string())
                } else if req_line.starts_with("GET /api/filesystem?")
                    || req_line.starts_with("GET /workspaces/ws_clone/instance/api/session?")
                {
                    let uri = req_line.split_whitespace().nth(1).unwrap();
                    let url = url::Url::parse(&format!("http://{addr}{uri}")).unwrap();
                    let (key, path) = url
                        .query_pairs()
                        .find(|(k, _)| k == "path" || k == "directory")
                        .unwrap();
                    if key == "path" {
                        let _ = record.send(("browse", path.to_string()));
                        let listing = serde_json::json!({
                            "metadata": {
                                "scope": "unrestricted", "pathKind": "absolute",
                                "currentPath": path, "displayPath": path, "parentPath": "/srv"
                            },
                            "entries": [{"type": "directory", "name": "child", "path": format!("{path}/child")}]
                        });
                        ("200 OK", listing.to_string())
                    } else {
                        let _ = record.send(("sessions", path.into_owned()));
                        ("200 OK", r#"{"data":[],"cursor":{}}"#.to_owned())
                    }
                } else {
                    ("200 OK", "[]".to_owned())
                };
                let response = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                    payload.len()
                );
                let _ = stream.write_all(response.as_bytes());
            });
        }
    });

    CloneServer {
        addr,
        patches,
        paths,
        stop,
    }
}

fn attest_backend(addr: std::net::SocketAddr) -> Backend {
    let backend = Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
    let attest = backend.clone();
    let (done_tx, done_rx) = mpsc::channel();
    crate::platform::spawn(async move {
        let _ = done_tx.send(attest.attest_server().await.is_ok());
    });
    assert!(done_rx.recv_timeout(FIXTURE_DEADLINE).unwrap());
    backend
}

const PARENT: &str = "/srv/work ";
const DESTINATION: &str = "/srv/work /demo ";
const REPOSITORY: &str = "https://example.org/demo.git";

#[test]
fn clone_exact_saved_parent_seeds_next_destination() {
    let mut s = launcher_test_state();
    crate::settings::fixture_state(&mut s, serde_json::json!({"lastCloneParent": PARENT}));
    set_repository_url_for_test(&mut s, REPOSITORY);
    assert_eq!(
        s.screen.launcher().unwrap().clone.destination_path.text,
        "/srv/work /demo"
    );
}

#[test]
fn clone_exact_pending_parent_differs_from_saved_neighbor() {
    let mut s = launcher_test_state();
    crate::settings::fixture_state(&mut s, serde_json::json!({"lastCloneParent": "/srv/work"}));
    crate::settings::set_last_clone_parent(&mut s, PARENT);
    assert_eq!(suggested_clone_parent(&s).as_deref(), Some(PARENT));
}

#[test]
fn clone_exact_browse_reopens_selected_parent_before_url_entry() {
    let mut s = launcher_test_state();
    choose_clone_parent(&mut s, PARENT.to_owned());
    assert_eq!(clone_destination_browse_path(&s).as_deref(), Some(PARENT));
}

fn wait_for(mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + FIXTURE_DEADLINE;
    while !ready() {
        assert!(Instant::now() < deadline, "clone fixture timed out");
        thread::sleep(Duration::from_millis(5));
    }
}

fn connected_launcher(server: &CloneServer) -> State {
    let mut s = launcher_test_state();
    let backend = attest_backend(server.addr);
    s.screen.launcher_mut().unwrap().connection = Some(backend.clone());
    s.settings.shared.borrow_mut().bind(Some(backend));
    wait_for(|| {
        s.settings.shared.borrow_mut().poll();
        crate::settings::last_clone_parent(&s).as_deref() == Some("/srv/initial-parent")
            && !crate::settings::blocks_shell_shortcuts(&s)
    });
    s
}

#[test]
fn a_saved_server_tab_clones_on_that_server_and_keeps_this_computers_parent() {
    let home = clone_server(None, None);
    let remote = clone_server(None, None);
    let mut s = connected_launcher(&home);
    let profile = serde_json::from_value(serde_json::json!({
        "id": "srv-remote", "name": "Remote", "baseUrl": "https://remote.invalid"
    }))
    .unwrap();
    let selection = launcher::saved_server::Selection::fixture_connected(
        profile,
        attest_backend(remote.addr),
        "srv-clone-persist".into(),
    );
    launcher::saved_server::activate(s.screen.launcher_mut().unwrap(), Some(selection));
    let mut rt = rune::Runtime::new(s, crate::view, (1280.0, 800.0), rune::Env::new(false, 1.0));
    rt.update(|s, tx| {
        assert!(open(s, tx));
        choose_clone_parent(s, PARENT.to_owned());
        set_repository_url_for_test(s, REPOSITORY);
        submit(s, tx);
    });
    assert_eq!(
        remote.paths.recv_timeout(Duration::from_secs(5)).unwrap().0,
        "clone"
    );
    wait_for(|| {
        rt.update(|s, tx| {
            poll(s, tx);
        });
        rt.state
            .screen
            .launcher()
            .unwrap()
            .clone
            .in_flight
            .is_none()
    });
    assert_eq!(home.paths.try_recv(), Err(mpsc::TryRecvError::Empty));
    assert_eq!(
        crate::settings::last_clone_parent(&rt.state).as_deref(),
        Some("/srv/initial-parent")
    );
}

#[test]
fn clone_exact_browse_requests_parent_of_suggested_destination() {
    let server = clone_server(None, None);
    let s = connected_launcher(&server);
    let mut rt = rune::Runtime::new(s, crate::view, (1280.0, 800.0), rune::Env::new(false, 1.0));
    rt.update(|s, tx| {
        assert!(open(s, tx));
        set_repository_url_for_test(s, REPOSITORY);
        choose_clone_parent(s, PARENT.to_owned());
        assert_eq!(clone_destination_browse_path(s).as_deref(), Some(PARENT));
        browse_destination(s, tx);
        assert!(directory_browser::is_open(s));
    });
    let (kind, path) = server.paths.recv_timeout(FIXTURE_DEADLINE).unwrap();
    assert_eq!((kind, path.trim_end_matches('/')), ("browse", PARENT));
}

#[test]
fn app_review_enter_browses_selected_child_of_space_suffixed_parent() {
    let server = clone_server(None, None);
    let s = connected_launcher(&server);
    let mut rt = rune::Runtime::new(s, crate::view, (1280.0, 800.0), rune::Env::new(false, 1.0));
    rt.update(|s, tx| {
        assert!(open(s, tx));
        choose_clone_parent(s, PARENT.to_owned());
        browse_destination(s, tx);
        assert!(directory_browser::is_open(s));
    });
    let next = || server.paths.recv_timeout(FIXTURE_DEADLINE).unwrap();
    assert_eq!(next(), ("browse", PARENT.to_owned()));
    wait_for(|| {
        let mut loaded = false;
        rt.update(|s, tx| loaded = directory_browser::poll(s, tx));
        loaded
    });
    rt.update(|s, tx| {
        // Step past the parent row to the only child.
        for key in [Key::Down, Key::Down, Key::Enter] {
            let event = KeyEvent {
                key,
                mods: Mods::default(),
            };
            assert!(directory_browser::handle_key(s, &event, tx));
        }
    });
    assert_eq!(next(), ("browse", format!("{PARENT}/child")));
}

fn clone_reply(destination: &str, returned: &'static str) -> Option<String> {
    let server = clone_server(Some(returned), None);
    let backend = attest_backend(server.addr);
    let destination = destination.to_owned();
    let (out, rx) = mpsc::channel();
    crate::platform::spawn(async move {
        let reply = send_clone_request(&backend, REPOSITORY, destination, false).await;
        let _ = out.send(reply.ok());
    });
    rx.recv_timeout(FIXTURE_DEADLINE).unwrap()
}

#[test]
fn clone_exact_success_response_preserves_final_space() {
    assert_eq!(
        clone_reply(DESTINATION, DESTINATION).as_deref(),
        Some(DESTINATION)
    );
}

#[test]
fn clone_exact_reply_accepts_server_normalization_but_rejects_neighbors() {
    let typed = "/srv//work /./temp/../demo /";
    assert_eq!(
        clone_reply(typed, DESTINATION).as_deref(),
        Some(DESTINATION)
    );
    assert_eq!(clone_reply(typed, "/srv/work /demo"), None);
    assert_eq!(clone_reply("/srv/work /demo", DESTINATION), None);
    assert_eq!(clone_reply(r"/srv/work\demo", "/srv/work/demo"), None);
    assert_eq!(
        clone_reply("D:/work//./temp/../demo/", r"D:\work\demo").as_deref(),
        Some(r"D:\work\demo")
    );
}

fn submit_cleanup(server: &CloneServer, typed: &str) -> rune::Runtime<State> {
    let s = connected_launcher(server);
    let mut rt = rune::Runtime::new(s, crate::view, (1280.0, 800.0), rune::Env::new(false, 1.0));
    rt.update(|s, tx| {
        assert!(open(s, tx));
        set_repository_url_for_test(s, REPOSITORY);
        s.screen.launcher_mut().unwrap().clone.destination_path = TextEdit::new(typed);
        on_destination_changed(s);
        toggle_cleanup(s, tx);
        submit(s, tx);
    });
    wait_for(|| {
        rt.update(|s, tx| {
            poll(s, tx);
        });
        let launcher = rt.state.screen.launcher().unwrap();
        launcher.clone.in_flight.is_none()
    });
    rt
}

#[test]
fn app_review_legacy_server_never_receives_cleanup_for_posix_backslash_neighbor() {
    let server = clone_server(None, None);
    for typed in [r"/srv/demo\", r"/srv/demo\/", r"/srv/demo\/child/.."] {
        let rt = submit_cleanup(&server, typed);
        let clone = &rt.state.screen.launcher().unwrap().clone;
        assert!(clone.open && clone.error.is_some());
        assert_eq!(server.paths.try_recv(), Err(mpsc::TryRecvError::Empty));
    }
    assert_eq!(
        clone_reply(r"/srv/demo\/child", r"/srv/demo\/child").as_deref(),
        Some(r"/srv/demo\/child")
    );
    assert_eq!(
        clone_reply(r"D:\demo\", r"D:\demo").as_deref(),
        Some(r"D:\demo")
    );
}

#[test]
fn app_delta_windows_ambiguous_components_never_reach_cleanup() {
    // Even a reply identifying the redirected sibling comes after cleanup.
    let server = clone_server(Some(r"C:\work\repo"), None);
    for typed in [
        r"C:\work\repo.",
        r"C:\work\repo ",
        r"C:\work.\repo",
        "C:/work /repo",
        r"C:\work\repo.\child\..",
    ] {
        let rt = submit_cleanup(&server, typed);
        let clone = &rt.state.screen.launcher().unwrap().clone;
        assert!(clone.open && clone.error.is_some(), "{typed:?}");
    }
    let sent: Vec<_> = server.paths.try_iter().collect();
    assert!(sent.is_empty(), "ambiguous destinations sent: {sent:?}");
}

#[test]
fn app_delta_cleanup_accepts_windows_navigation_and_literal_posix_suffixes() {
    for (typed, expected) in [
        (r"C:\my work\.\temp\..\repo.git", r"C:\my work\repo.git"),
        ("/srv/work /repo.", "/srv/work /repo."),
        ("/srv/work./repo ", "/srv/work./repo "),
    ] {
        let server = clone_server(Some(expected), None);
        let rt = submit_cleanup(&server, typed);
        assert_eq!(server.paths.try_recv(), Ok(("cleanup", typed.to_owned())));
        assert!(!rt.state.screen.launcher().unwrap().clone.open, "{typed:?}");
    }
}

fn check_cleanup_and_open(typed: &str) {
    // The server returns the exact directory without a terminal separator.
    let server = clone_server(Some(DESTINATION), None);
    let _rt = submit_cleanup(&server, typed);
    let next = || server.paths.recv_timeout(FIXTURE_DEADLINE).unwrap();
    let (clone, sent) = next();
    let (open, opened) = next();
    let (sessions, bound) = next();
    assert_eq!((clone, open, sessions), ("cleanup", "open", "sessions"));
    assert_eq!(
        (sent.as_str(), opened.as_str(), bound.as_str()),
        (DESTINATION, DESTINATION, DESTINATION)
    );
}

#[test]
fn clone_exact_cleanup_and_open_never_target_the_neighbor() {
    check_cleanup_and_open(DESTINATION);
}

#[test]
fn clone_exact_terminal_separator_protects_send_but_reply_has_none() {
    check_cleanup_and_open(&format!("{DESTINATION}/"));
}

fn saved_parent(s: &State) -> Option<String> {
    let prefs = s.settings.shared.borrow();
    prefs.saved(codenomad_client::settings::Owner::State)?["lastCloneParent"]
        .as_str()
        .map(str::to_owned)
}

#[test]
fn clone_exact_success_caches_and_patches_parent() {
    let server = clone_server(None, None);
    let s = connected_launcher(&server);
    let mut rt = rune::Runtime::new(s, crate::view, (1280.0, 800.0), rune::Env::new(false, 1.0));
    rt.update(|s, tx| {
        assert!(open(s, tx));
        choose_clone_parent(s, PARENT.to_owned());
        set_repository_url_for_test(s, REPOSITORY);
        submit(s, tx);
    });
    wait_for(|| {
        rt.update(|s, tx| {
            poll(s, tx);
            s.settings.shared.borrow_mut().poll();
        });
        saved_parent(&rt.state).as_deref() != Some("/srv/initial-parent")
    });
    let suggested = suggested_clone_parent(&rt.state);
    let saved = saved_parent(&rt.state);
    let patch = server.patches.lock().unwrap()[0].clone();
    assert_eq!(
        (
            suggested.as_deref(),
            patch["lastCloneParent"].as_str(),
            saved.as_deref()
        ),
        (Some(PARENT), Some(PARENT), Some(PARENT))
    );
    assert_eq!(rt.state.settings.shared.borrow().error(), None);
}

#[test]
fn clone_exact_parent_receipt_rejects_neighbor_with_extra_space() {
    let server = clone_server(None, Some(PARENT));
    let mut s = connected_launcher(&server);
    crate::settings::set_last_clone_parent(&mut s, "/srv/work");
    wait_for(|| {
        s.settings.shared.borrow_mut().poll();
        saved_parent(&s).as_deref() == Some(PARENT)
    });
    assert_eq!(
        server.patches.lock().unwrap()[0]["lastCloneParent"],
        "/srv/work"
    );
    assert_eq!(
        s.settings.shared.borrow().error(),
        Some("settings.preferenceSaveFailed")
    );
}

#[test]
fn successful_clone_patches_last_clone_parent_to_ui_state_and_survives_restart() {
    let server = clone_server(None, None);
    let addr = server.addr;
    let patches = &server.patches;
    let backend = attest_backend(addr);

    // First run: loads initial `lastCloneParent` from `/api/storage/state/ui`.
    let mut s = launcher_test_state();
    s.screen.launcher_mut().unwrap().connection = Some(backend.clone());
    crate::settings::connected(&mut s, &backend);
    let mut rt = rune::Runtime::new(s, crate::view, (1280.0, 800.0), rune::Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    let deadline = Instant::now() + FIXTURE_DEADLINE;
    while Instant::now() < deadline {
        rt.frame(0.02);
        if crate::settings::last_clone_parent(&rt.state).as_deref() == Some("/srv/initial-parent") {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        suggested_clone_parent(&rt.state).as_deref(),
        Some("/srv/initial-parent")
    );

    // Clone into a new parent directory -> patches `/api/storage/state/ui` with `lastCloneParent`.
    rt.update(|s, tx| {
        assert!(open(s, tx));
        if let Some(l) = s.screen.launcher_mut() {
            l.clone.repository_url = TextEdit::new("https://github.com/org/demo.git");
            l.clone.destination_path = TextEdit::new("/srv/new-parent/demo");
            l.clone.destination_edited = true;
        }
        submit(s, tx);
    });
    let deadline = Instant::now() + FIXTURE_DEADLINE;
    while Instant::now() < deadline {
        rt.frame(0.02);
        if patches.lock().unwrap().iter().any(|p| {
            p.get("lastCloneParent").and_then(serde_json::Value::as_str) == Some("/srv/new-parent")
        }) {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert!(
        patches.lock().unwrap().iter().any(|p| {
            p.get("lastCloneParent").and_then(serde_json::Value::as_str) == Some("/srv/new-parent")
        }),
        "successful clone must PATCH /api/storage/state/ui with lastCloneParent: {:?}",
        patches.lock().unwrap()
    );

    // Simulate restart with a fresh State connecting to the same server:
    // the new `lastCloneParent` is loaded back from `/api/storage/state/ui`.
    drop(rt);
    let backend2 = attest_backend(addr);
    let mut restarted = launcher_test_state();
    restarted.screen.launcher_mut().unwrap().connection = Some(backend2.clone());
    crate::settings::connected(&mut restarted, &backend2);
    let mut rt2 = rune::Runtime::new(
        restarted,
        crate::view,
        (1280.0, 800.0),
        rune::Env::new(false, 1.0),
    );
    rt2.poll = Some(crate::poll);
    let deadline = Instant::now() + FIXTURE_DEADLINE;
    while Instant::now() < deadline {
        rt2.frame(0.02);
        if suggested_clone_parent(&rt2.state).as_deref() == Some("/srv/new-parent") {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        suggested_clone_parent(&rt2.state).as_deref(),
        Some("/srv/new-parent")
    );
}
