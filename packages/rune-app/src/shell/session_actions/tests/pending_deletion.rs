//! What the lists show between the confirmation and OpenCode's answer.
use super::super::{
    actions::confirm_delete, fixture_favorites, poll, request_bulk_delete, request_delete,
    toggle_archive,
};
use super::{state_with_sessions, under_way, waiting};
use crate::{State, catalog::Session, shell::sidebar::visible_session_ids, strings, workspace};
use rune::{Env, Runtime};
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::{Arc, Condvar, Mutex},
    thread,
    time::{Duration, Instant},
};

/// Holds a request's answer until the test opens it.
#[derive(Clone, Default)]
struct Gate(Arc<(Mutex<bool>, Condvar)>);

impl Gate {
    fn open(&self) {
        *self.0.0.lock().unwrap() = true;
        self.0.1.notify_all();
    }
    fn wait(&self) {
        let open = self.0.0.lock().unwrap();
        let _open = self
            .0
            .1
            .wait_timeout_while(open, Duration::from_secs(20), |open| !*open)
            .unwrap();
    }
}

/// Answers `(method, path)` with a status and a body; status 0 drops the connection unanswered.
fn serve(answer: impl Fn(&str, &str) -> (u16, String) + Send + Sync + 'static) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/", listener.local_addr().unwrap());
    let answer = Arc::new(answer);
    thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let answer = answer.clone();
            thread::spawn(move || {
                let mut buf = [0u8; 8192];
                let n = stream.read(&mut buf).unwrap_or(0);
                let request = String::from_utf8_lossy(&buf[..n]).into_owned();
                let mut line = request.split_whitespace();
                let (method, target) = (line.next().unwrap_or(""), line.next().unwrap_or(""));
                let path = target.split('?').next().unwrap_or("");
                let (status, body) = answer(method, path);
                if status != 0 {
                    let reply = format!(
                        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(reply.as_bytes());
                }
            });
        }
    });
    base
}

fn session_id(path: &str) -> &str {
    path.split_once("/instance/api/session/")
        .map_or("", |(_, id)| id)
}

fn record(id: &str, title: &str) -> (u16, String) {
    let body = serde_json::json!({"data": {
        "id": id, "title": title, "location": {"directory": "/repo"}, "time": {},
        "listWorktreeSlug": "root",
    }});
    (200, body.to_string())
}

fn gone(id: &str) -> (u16, String) {
    let body = serde_json::json!({"_tag": "SessionNotFoundError", "sessionID": id});
    (404, body.to_string())
}

fn runtime(s: State) -> Runtime<State> {
    let mut rt = Runtime::new(
        s,
        |s, cx| strings::with_locale("en", || crate::view(s, cx)),
        (1280.0, 800.0),
        Env::new(true, 1.0),
    );
    rt.update(|s, _| fixture_favorites(s, &[]));
    rt.frame(1.0 / 60.0);
    rt
}

fn rows(ids: &[&str]) -> Vec<Session> {
    ids.iter()
        .map(|id| Session {
            id: (*id).into(),
            title: (*id).into(),
        })
        .collect()
}

/// Takes in what has arrived, then lets the background tasks run.
fn tick(rt: &mut Runtime<State>) {
    rt.update(|s, tx| {
        let _ = crate::launcher::poll(s, tx);
        let _ = poll(s, tx);
    });
    rt.frame(1.0 / 60.0);
    thread::sleep(Duration::from_millis(5));
}

fn run_until(rt: &mut Runtime<State>, done: impl Fn(&State) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(15);
    while !done(&rt.state) {
        assert!(Instant::now() < deadline, "the deletion did not settle");
        tick(rt);
    }
}

fn delete(rt: &mut Runtime<State>, id: &str) {
    rt.update(|s, tx| {
        request_delete(s, id.into(), id.into(), None, tx);
        confirm_delete(s, tx);
    });
    rt.frame(1.0 / 60.0);
}

#[test]
fn a_row_is_hidden_until_the_answer_and_a_refusal_puts_it_back_in_place() {
    let gate = Gate::default();
    let held = gate.clone();
    let base = serve(move |method, path| match method {
        "DELETE" => {
            held.wait();
            (409, "{}".into())
        }
        _ if session_id(path) == "second" => record("second", "second"),
        _ => (200, r#"{"data":[]}"#.into()),
    });
    let mut s = state_with_sessions(&base);
    s.screen.launcher_mut().unwrap().sessions = rows(&["first", "second", "third"]);
    let mut rt = runtime(s);

    delete(&mut rt, "second");
    assert_eq!(visible_session_ids(&rt.state), ["first", "third"]);

    gate.open();
    run_until(&mut rt, |s| s.session_actions.deletions.is_empty());
    assert_eq!(visible_session_ids(&rt.state), ["first", "second", "third"]);
    assert_eq!(rt.state.notifications.queued_messages().len(), 1);
}

#[test]
fn the_shown_conversation_is_left_once_and_neither_the_event_nor_the_answer_moves_again() {
    let (answer, load) = (Gate::default(), Gate::default());
    let (answered, loaded) = (answer.clone(), load.clone());
    let base = serve(move |method, path| match method {
        "DELETE" => {
            answered.wait();
            (204, String::new())
        }
        _ if session_id(path) == "second" => {
            loaded.wait();
            record("second", "second")
        }
        _ => (200, r#"{"data":[]}"#.into()),
    });
    let mut s = state_with_sessions(&base);
    let project = s.screen.launcher().unwrap().project.clone().unwrap();
    let mut backend = s.screen.launcher().unwrap().connection.clone().unwrap();
    backend.workspace = project.id;
    backend.session = "first".into();
    let _ = workspace::bound(&mut s, &backend);
    s.screen.show_chat();
    s.phase = crate::Phase::Ready;
    let mut rt = runtime(s);

    delete(&mut rt, "first");
    let ticket = rt.state.notifications.navigation_ticket();
    assert_eq!(visible_session_ids(&rt.state), ["second"]);

    // OpenCode announces the deletion before it answers.
    rt.update(|s, tx| {
        let (events, incoming) = codenomad_client::bounded(1);
        s.incoming = Some(incoming);
        events
            .try_send(crate::transport::Event::SessionDeleted)
            .unwrap();
        crate::chat::events::poll_chat(s, 8);
        let _ = poll(s, tx);
    });
    // The answer arrives while the neighbour is still loading.
    answer.open();
    run_until(&mut rt, |s| s.session_actions.deletions.is_empty());
    load.open();
    run_until(&mut rt, |s| workspace::active_session(s) == Some("second"));
    assert_eq!(rt.state.notifications.navigation_ticket(), ticket);
    assert_eq!(visible_session_ids(&rt.state), ["second"]);
}

#[test]
fn a_bulk_deletion_hides_every_row_and_a_slow_or_refused_one_holds_no_other() {
    let gate = Gate::default();
    let held = gate.clone();
    let base = serve(move |method, path| {
        let id = session_id(path);
        match (method, id) {
            ("DELETE", "ses_1") => {
                held.wait();
                (204, String::new())
            }
            ("DELETE", "ses_2") => (409, "{}".into()),
            ("DELETE", _) => (204, String::new()),
            ("GET", "ses_1" | "ses_2" | "ses_3") => record(id, id),
            _ => (200, r#"{"data":[]}"#.into()),
        }
    });
    let mut s = state_with_sessions(&base);
    let project = s.screen.launcher().unwrap().project.clone().unwrap();
    let l = s.screen.launcher_mut().unwrap();
    l.sessions = rows(&["ses_1", "ses_2", "ses_3"]);
    l.show_search = true;
    l.search.text = "ses".into();
    let mut rt = runtime(s);
    rt.update(|s, _| {
        let members = rows(&["ses_1", "ses_2", "ses_3"])
            .into_iter()
            .zip([30, 20, 10])
            .map(|(session, updated)| codenomad_client::catalog::Member {
                session,
                directory: "/repo".into(),
                parent: None,
                updated,
                created: updated,
                archived: false,
                interrupted_idle: None,
            })
            .collect();
        crate::launcher::search::receive_fixture(s, members);
    });
    assert_eq!(project.path, "/repo");

    rt.update(|s, tx| {
        let ids = vec!["ses_1".into(), "ses_2".into(), "ses_3".into()];
        request_bulk_delete(s, ids, None, tx);
        confirm_delete(s, tx);
    });
    assert!(visible_session_ids(&rt.state).is_empty());

    run_until(&mut rt, |s| s.session_actions.deletions.len() == 1);
    assert_eq!(visible_session_ids(&rt.state), ["ses_2"]);

    gate.open();
    run_until(&mut rt, |s| s.session_actions.deletions.is_empty());
    assert_eq!(visible_session_ids(&rt.state), ["ses_2"]);
    assert_eq!(rt.state.notifications.queued_messages().len(), 1);
}

#[test]
fn a_lost_answer_is_settled_by_reading_the_conversation() {
    let reads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let base = serve(move |method, path| match (method, session_id(path)) {
        ("DELETE", _) => (0, String::new()),
        // A busy server tells nothing about the conversation.
        ("GET", "second") if reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 => {
            (429, "{}".into())
        }
        ("GET", "second") => gone("second"),
        _ => (200, r#"{"data":[]}"#.into()),
    });
    let mut rt = runtime(state_with_sessions(&base));

    delete(&mut rt, "second");
    run_until(&mut rt, |s| s.session_actions.deletions.is_empty());
    assert_eq!(visible_session_ids(&rt.state), ["first"]);
    assert!(rt.state.notifications.queued_messages().is_empty());
}

#[test]
fn a_deletion_confirmed_while_the_server_is_checked_again_is_still_sent() {
    let checks = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let deleted = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let sent = deleted.clone();
    let base = serve(move |method, path| match (method, session_id(path)) {
        ("DELETE", "second") => {
            sent.store(true, std::sync::atomic::Ordering::SeqCst);
            (204, String::new())
        }
        ("GET", _) if path == "/api/meta" => {
            match checks.fetch_add(1, std::sync::atomic::Ordering::SeqCst) {
                0 => (200, r#"{"serverId":"server","apiContract":1}"#.into()),
                _ => (400, "{}".into()),
            }
        }
        _ => (200, r#"{"data":[]}"#.into()),
    });
    let s = state_with_sessions(&base);
    let backend = s.screen.launcher().unwrap().connection.clone().unwrap();
    crate::platform::block_on(backend.attest_server()).unwrap();
    assert!(crate::platform::block_on(backend.attest_server()).is_err());
    assert!(backend.client.attestation_revoked());
    let mut rt = runtime(s);

    delete(&mut rt, "second");
    run_until(&mut rt, |s| s.session_actions.deletions.is_empty());
    assert!(deleted.load(std::sync::atomic::Ordering::SeqCst));
    assert_eq!(visible_session_ids(&rt.state), ["first"]);
    assert!(rt.state.notifications.queued_messages().is_empty());
}

#[test]
fn a_refusal_needs_no_second_read_unlike_the_relays_own_403() {
    let base = serve(move |method, path| match (method, session_id(path)) {
        // The saved-server relay, after forwarding the request.
        ("DELETE", "first") => (403, r#"{"error":"auth"}"#.into()),
        ("DELETE", _) => (403, "{}".into()),
        ("GET", "first") => gone("first"),
        ("GET", "second") => (403, "{}".into()),
        _ => (200, r#"{"data":[]}"#.into()),
    });
    let mut rt = runtime(state_with_sessions(&base));

    delete(&mut rt, "second");
    delete(&mut rt, "first");
    run_until(&mut rt, |s| s.session_actions.deletions.is_empty());
    assert_eq!(visible_session_ids(&rt.state), ["second"]);
    assert_eq!(rt.state.notifications.queued_messages().len(), 1);
}

/// The shown conversation is `session`, in chat.
fn show(s: &mut State, session: &str) {
    let project = s.screen.launcher().unwrap().project.clone().unwrap();
    let mut backend = s.screen.launcher().unwrap().connection.clone().unwrap();
    backend.workspace = project.id;
    backend.session = session.into();
    let _ = workspace::bound(s, &backend);
    s.screen.show_chat();
    s.phase = crate::Phase::Ready;
}

#[test]
fn deleting_the_conversation_being_opened_goes_to_its_neighbour() {
    let load = Gate::default();
    let loaded = load.clone();
    let base = serve(move |method, path| match (method, session_id(path)) {
        ("DELETE", _) => (204, String::new()),
        (_, "second") => {
            loaded.wait();
            record("second", "second")
        }
        (_, "third") => record("third", "third"),
        _ => (200, r#"{"data":[]}"#.into()),
    });
    let mut s = state_with_sessions(&base);
    s.screen.launcher_mut().unwrap().sessions = rows(&["first", "second", "third"]);
    show(&mut s, "first");
    let mut rt = runtime(s);
    rt.update(|s, tx| crate::launcher::choose(s, "second".into(), tx));

    delete(&mut rt, "second");
    run_until(&mut rt, |s| workspace::active_session(s) == Some("third"));
    load.open();
    // The dropped selection's answer arrives now.
    for _ in 0..20 {
        tick(&mut rt);
    }
    assert_eq!(workspace::active_session(&rt.state), Some("third"));
}

#[test]
fn a_parent_waits_until_it_is_known_what_became_of_its_child() {
    let sent = Arc::new(Mutex::new(Vec::new()));
    let requests = sent.clone();
    let base = serve(move |method, path| {
        let id = session_id(path);
        requests.lock().unwrap().push(format!("{method} {id}"));
        match (method, id) {
            ("DELETE", _) => (204, String::new()),
            ("GET", "child") => gone("child"),
            _ => (200, r#"{"data":[]}"#.into()),
        }
    });
    let mut s = state_with_sessions(&base);
    let backend = s.screen.launcher().unwrap().connection.clone().unwrap();
    let (answer, outcome) = codenomad_client::bounded(1);
    under_way(&mut s, "child", true, &backend, outcome);
    waiting(&mut s, "parent", "child", &backend);
    waiting(&mut s, "child", "child", &backend);
    // The family's order: the child first, its parent behind.
    s.session_actions.deletions.pop();
    let _ = answer.try_send(super::super::DeleteOutcome::Unknown);
    let mut rt = runtime(s);
    rt.update(|s, tx| {
        let _ = poll(s, tx);
    });
    assert_eq!(rt.state.session_actions.deletions.len(), 2);
    assert!(rt.state.being_deleted("parent"));

    run_until(&mut rt, |s| s.session_actions.deletions.is_empty());
    let sent = sent.lock().unwrap();
    let writes: Vec<&str> = sent
        .iter()
        .map(String::as_str)
        .filter(|r| r.ends_with("child") || r.ends_with("parent"))
        .collect();
    assert_eq!(writes, ["GET child", "DELETE parent"]);
    assert!(rt.state.notifications.queued_messages().is_empty());
}

/// Opens another project in a new tab, listing `kept`.
fn switch_project(s: &mut State, tx: &mut rune::Tx) {
    let project = s.screen.launcher().unwrap().project.clone().unwrap();
    workspace::new_tab(s, tx);
    let other = crate::catalog::Project {
        id: "other".into(),
        path: "/other".into(),
        ..project
    };
    let l = s.screen.launcher_mut().unwrap();
    l.project = Some(other.clone());
    l.sessions = rows(&["kept"]);
    workspace::opened(s, &other);
}

/// The launcher's project in a tab, with `unsent` typed in `second` and `shown` on screen.
fn with_draft(base: &str, shown: &str) -> (State, crate::catalog::Project) {
    let mut s = state_with_sessions(base);
    let project = s.screen.launcher().unwrap().project.clone().unwrap();
    let mut ui = workspace::Ui::new();
    ui.fixture_ready();
    s.workspace = Some(ui);
    workspace::opened(&mut s, &project);
    show(&mut s, "second");
    s.draft = rune::edit::TextEdit::new("unsent");
    workspace::draft_changed(&mut s, &mut rune::Tx::default());
    if shown != "second" {
        show(&mut s, shown);
        s.draft = rune::edit::TextEdit::new("");
        workspace::draft_changed(&mut s, &mut rune::Tx::default());
    }
    (s, project)
}

#[test]
fn a_deletion_ending_in_another_project_moves_nothing_there_and_keeps_the_draft() {
    let gate = Gate::default();
    let held = gate.clone();
    let base = serve(move |method, _| match method {
        "DELETE" => {
            held.wait();
            (204, String::new())
        }
        _ => (200, r#"{"data":[]}"#.into()),
    });
    let (s, project) = with_draft(&base, "first");
    let mut rt = runtime(s);

    delete(&mut rt, "second");
    rt.update(|s, tx| {
        switch_project(s, tx);
        let _ = poll(s, tx);
        fixture_favorites(s, &["kept"]);
    });
    let ticket = rt.state.notifications.navigation_ticket();
    let listed = visible_session_ids(&rt.state);
    assert_eq!(listed, ["kept"]);

    gate.open();
    run_until(&mut rt, |s| s.session_actions.deletions.is_empty());
    assert_eq!(visible_session_ids(&rt.state), listed);
    assert_eq!(rt.state.notifications.navigation_ticket(), ticket);
    assert!(rt.state.session_actions.favorites.contains("kept"));
    let drafts = workspace::fixture_drafts(&rt.state, &project.path);
    assert_eq!(
        drafts,
        [(
            workspace::NO_SESSION_DRAFT_ID.to_owned(),
            "unsent".to_owned()
        )]
    );
}

#[test]
fn a_background_tab_whose_open_conversation_is_deleted_keeps_its_draft() {
    let (mut s, project) = with_draft("http://127.0.0.1:9/", "second");
    let backend = s.screen.launcher().unwrap().connection.clone().unwrap();
    let (answer, outcome) = codenomad_client::bounded(1);
    under_way(&mut s, "second", false, &backend, outcome);
    let mut rt = runtime(s);
    rt.update(switch_project);
    let _ = answer.try_send(super::super::DeleteOutcome::Deleted);
    rt.update(|s, tx| {
        let _ = poll(s, tx);
    });
    let drafts = workspace::fixture_drafts(&rt.state, &project.path);
    assert!(
        drafts.iter().any(|(_, text)| text == "unsent"),
        "{drafts:?}"
    );
}

#[test]
fn what_waits_for_a_closed_project_is_not_sent() {
    let mut s = state_with_sessions("http://127.0.0.1:9/");
    let mut ui = workspace::Ui::new();
    ui.fixture_ready();
    s.workspace = Some(ui);
    let backend = s.screen.launcher().unwrap().connection.clone().unwrap();
    let (answer, outcome) = codenomad_client::bounded(1);
    under_way(&mut s, "child", true, &backend, outcome);
    waiting(&mut s, "parent", "child", &backend);
    for deletion in &mut s.session_actions.deletions {
        deletion.owner = workspace::ProjectScope::of((None, None), "/closed".into());
    }
    let _ = answer.try_send(super::super::DeleteOutcome::Deleted);
    let mut rt = runtime(s);
    rt.update(|s, tx| {
        let _ = poll(s, tx);
    });
    // A sent deletion stays listed until its answer.
    assert!(rt.state.session_actions.deletions.is_empty());
}

#[test]
fn a_selected_parent_is_not_sent_once_its_selected_child_is_refused() {
    let sent = Arc::new(Mutex::new(Vec::new()));
    let requests = sent.clone();
    let base = serve(move |method, path| {
        let id = session_id(path);
        if method == "DELETE" {
            requests.lock().unwrap().push(id.to_owned());
            return (409, "{}".into());
        }
        match id {
            "ses_parent" | "ses_child" => record(id, id),
            _ => (200, r#"{"data":[]}"#.into()),
        }
    });
    let mut s = state_with_sessions(&base);
    let l = s.screen.launcher_mut().unwrap();
    l.sessions = rows(&["ses_parent"]);
    l.show_search = true;
    l.search.text = "ses".into();
    let mut rt = runtime(s);
    rt.update(|s, tx| {
        let members = [("ses_parent", None), ("ses_child", Some("ses_parent"))]
            .map(|(id, parent)| codenomad_client::catalog::Member {
                session: rows(&[id]).remove(0),
                directory: "/repo".into(),
                parent: parent.map(str::to_owned),
                updated: 10,
                created: 10,
                archived: false,
                interrupted_idle: None,
            })
            .into();
        crate::launcher::search::receive_fixture(s, members);
        // The child is selectable only once its row shows.
        // Search lists a child, so it can be selected, once subsessions are included.
        crate::shell::session_actions::toggle_include_subsessions(s, tx);
        let ids = vec!["ses_parent".into(), "ses_child".into()];
        request_bulk_delete(s, ids, None, tx);
        confirm_delete(s, tx);
    });
    assert_eq!(rt.state.session_actions.deletions.len(), 2);

    run_until(&mut rt, |s| s.session_actions.deletions.is_empty());
    assert_eq!(*sent.lock().unwrap(), ["ses_child"]);
    assert_eq!(rt.state.notifications.queued_messages().len(), 1);
}

#[test]
fn archiving_the_focused_row_moves_the_focus_to_the_next_one() {
    let base = serve(|method, _| match method {
        "PATCH" => (204, String::new()),
        _ => (200, r#"{"data":[]}"#.into()),
    });
    let mut s = state_with_sessions(&base);
    s.screen.launcher_mut().unwrap().sessions = rows(&["first", "second", "third"]);
    let mut rt = runtime(s);
    rt.update(|_, tx| tx.focus("session-second", true));
    rt.frame(1.0 / 60.0);
    rt.update(|s, tx| toggle_archive(s, "second".into(), tx));
    run_until(&mut rt, |s| s.session_actions.archive_writes.is_empty());
    assert_eq!(visible_session_ids(&rt.state), ["first", "third"]);
    rt.update(|_, tx| assert_eq!(tx.focused(), Some("session-third")));
}
