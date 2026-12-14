use super::*;
use crate::{State, backend::Backend, gallery::shell::fixture, init, strings, workspace};
use codenomad_client::{
    Message,
    git::{Repository, Worktree, Worktrees},
};
use rune::{Cx, El, Env, Key, KeyEvent, Mods, Runtime};
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

fn english(s: &State, cx: &mut Cx<State>) -> El {
    strings::with_locale("en", || crate::view(s, cx))
}

fn settle(rt: &mut Runtime<State>) {
    for _ in 0..6 {
        rt.frame(1.0 / 60.0);
    }
}

fn primary_mods(shift: bool) -> Mods {
    Mods {
        ctrl: !cfg!(target_os = "macos"),
        cmd: true,
        logo: cfg!(target_os = "macos"),
        shift,
        alt: false,
    }
}

fn send_key(rt: &mut Runtime<State>, key: Key, mods: Mods) {
    let event = KeyEvent { key, mods };
    strings::with_locale("en", || {
        rt.key(event.clone());
    });
    settle(rt);
    rt.key_up(event);
}

fn click(rt: &mut Runtime<State>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing key {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(rt);
}

fn mock_router(
    handler: impl Fn(&str) -> (&'static str, String) + Send + 'static,
    max_requests: usize,
) -> (String, Arc<Mutex<Vec<String>>>, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = format!("http://{}/", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen_bg = seen.clone();
    let handle = thread::spawn(move || {
        for _ in 0..max_requests {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).into_owned();
            let first_line = req.lines().next().unwrap_or("");
            seen_bg.lock().unwrap().push(req.clone());
            let (status, body) = handler(first_line);
            let resp = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });
    (addr, seen, handle)
}

fn active_session_state(base: &str) -> State {
    let mut s = init();
    fixture(&mut s);
    let project = s.screen.launcher().unwrap().project.clone().unwrap();
    let mut backend = Backend::unauthenticated(base).unwrap();
    backend.workspace = project.id.clone();
    backend.session = "ses-1".into();
    if let Some(l) = s.screen.launcher_mut() {
        l.connection = Some(backend.clone());
    }
    let mut ui = workspace::Ui::new();
    ui.mark_ready();
    s.workspace = Some(ui);
    workspace::opened(&mut s, &project);
    let _ = workspace::bound(&mut s, &backend);
    s.composer.picker.bind(backend);
    let agent_backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    let mut agent = crate::agent::Ui::new(crate::agent::start(agent_backend, s.wake.clone()));
    agent.fixture_ready();
    s.agent = Some(agent);
    s.messages = vec![
        Arc::new(Message {
            id: "msg-1".into(),
            role: "user".into(),
            completed: true,
            body: "Please summarize the diff".into(),
            usage: None,
            parts: Vec::new(),
        }),
        Arc::new(Message {
            id: "msg-2".into(),
            role: "assistant".into(),
            completed: true,
            body: "Here is the summary.".into(),
            usage: None,
            parts: Vec::new(),
        }),
    ];
    crate::shell::worktree_dialogs::fixture_worktrees(
        &mut s,
        Worktrees {
            repository: Repository::Git,
            default_directory: None,
            non_removable: Default::default(),
            trees: vec![
                Worktree {
                    slug: "root".into(),
                    label: Some("main".into()),
                    directory: "/repo".into(),
                    service_directory: None,
                    branch: Some("main".into()),
                    head: None,
                    missing: false,
                },
                Worktree {
                    slug: "wt-1".into(),
                    label: Some("wt-1".into()),
                    directory: "/repo/.codenomad/worktrees/wt-1".into(),
                    service_directory: None,
                    branch: Some("wt-1".into()),
                    head: None,
                    missing: false,
                },
            ],
        },
    );
    s
}

#[test]
fn session_commands_use_the_live_revert_boundary_and_current_checkout() {
    let mut s = active_session_state("http://127.0.0.1:9/");
    let backend = s.composer.picker.backend().unwrap().clone();
    crate::git::connected_placed(&mut s, &backend, "root");
    let disabled = |s: &State, id: &str| {
        commands::collect(s)
            .into_iter()
            .find(|item| item.id == id)
            .unwrap()
            .disabled
    };
    s.phase = crate::Phase::Streaming;
    assert!(!disabled(&s, "close-session"));
    // Solid scans the whole session, including history outside the loaded transcript.
    assert!(!disabled(&s, "remove-session-tools-and-reasoning"));
    assert!(disabled(&s, "redo"));
    assert!(disabled(&s, "delete-worktree"));

    assert!(!disabled(&s, "undo"));
    s.history_detached = true;
    assert!(disabled(&s, "undo"));
    s.history_detached = false;
    assert!(!disabled(&s, "undo"));

    s.transcript_display
        .messages
        .confirm_revert(Some("msg-1".into()));
    assert!(!disabled(&s, "redo"));
    s.transcript_display.messages.confirm_revert(None);
    assert!(disabled(&s, "redo"));
    crate::git::connected_placed(&mut s, &backend, "wt-1");
    assert!(!disabled(&s, "delete-worktree"));

    let clear = commands::collect(&s)
        .into_iter()
        .find(|item| item.id == "clear-input")
        .unwrap();
    assert_eq!(clear.shortcut_id, Some("clear-input"));
    assert_eq!(
        clear.shortcut(&s),
        crate::settings::shortcut_label(&s, "clear-input").into()
    );
    crate::settings::fixture_shortcuts(&s, serde_json::json!({"clear-input":[{"key":"F4"}]}));
    assert_eq!(clear.shortcut(&s).as_deref(), Some("F4"));
    crate::settings::fixture_shortcuts(&s, serde_json::json!({"clear-input":[]}));
    assert_eq!(clear.shortcut(&s), None);
}

#[test]
fn palette_registers_all_p0_solid_commands_categories_keywords_and_shortcuts() {
    let s = active_session_state("http://127.0.0.1:9/");
    let items = strings::with_locale("en", || commands::collect(&s));
    let ids: Vec<&str> = items.iter().map(|item| item.id).collect();
    for expected in [
        "user-message-prev",
        "user-message-next",
        "compact",
        "remove-session-tools-and-reasoning",
        "undo",
        "redo",
        "create-worktree",
        "delete-worktree",
        "open-agent-selector",
        "open-model-selector",
        "open-variant-selector",
        "open-help",
        "open-sponsor",
        "open-about",
    ] {
        assert!(
            ids.contains(&expected),
            "missing P0 command {expected} in palette items: {ids:?}"
        );
    }

    // Category ordering matches Solid: Instance < Session < AgentModel < InputFocus < System.
    let ordered = strings::with_locale("en", || commands::filter("", items.clone()));
    let pos = |id: &str| ordered.iter().position(|item| item.id == id).unwrap();
    assert!(pos("compact") < pos("open-agent-selector"));
    assert!(pos("open-variant-selector") < pos("clear-input"));
    assert!(pos("clear-input") < pos("open-about"));

    // Slash keywords filter compact/undo/redo.
    for (needle, expected_id) in [
        ("/compact", "compact"),
        ("/undo", "undo"),
        ("/redo", "redo"),
    ] {
        let filtered = strings::with_locale("en", || commands::filter(needle, items.clone()));
        assert!(
            filtered.iter().any(|item| item.id == expected_id),
            "query {needle} should match {expected_id}"
        );
    }

    // Default shortcut badges are surfaced for selectors.
    for id in [
        "open-agent-selector",
        "open-model-selector",
        "open-variant-selector",
    ] {
        let item = items.iter().find(|i| i.id == id).unwrap();
        let badge = item.shortcut(&s);
        assert!(
            badge.is_some(),
            "selector command {id} should advertise its default shortcut badge"
        );
    }
}

#[test]
fn global_hotkeys_and_palette_open_model_agent_variant_selector_and_worktree_dialogs() {
    let s = active_session_state("http://127.0.0.1:9/");
    let mut rt = Runtime::new(s, english, (1400.0, 900.0), Env::new(true, 1.0));
    rt.on_key =
        Some(|s, event, tx| strings::with_locale("en", || crate::shell::keys(s, event, tx)));
    rt.poll = Some(|s, now, tx| {
        let mut changed = crate::shell::poll(s, tx);
        changed |= strings::with_locale("en", || crate::shell::notifications::poll(s, tx));
        changed |= strings::with_locale("en", || {
            crate::shell::notifications::poll_app_notices(s, now, tx)
        });
        changed
    });
    settle(&mut rt);

    // Ctrl+Shift+M opens the model picker.
    assert!(!rt.state.agent.as_ref().unwrap().picker);
    send_key(&mut rt, Key::Command('m'), primary_mods(true));
    assert!(rt.state.agent.as_ref().unwrap().picker);

    // Close picker and verify Ctrl+Shift+A opens the dedicated agent selector
    // and Ctrl+Shift+T opens the dedicated thinking/variant selector.
    if let Some(agent) = rt.state.agent.as_mut() {
        agent.picker = false;
        agent.fixture_ready();
    }
    settle(&mut rt);
    send_key(&mut rt, Key::Command('a'), primary_mods(true));
    assert!(rt.state.composer.agent_picker.is_some());

    rt.state.composer.agent_picker = None;
    settle(&mut rt);
    send_key(&mut rt, Key::Command('t'), primary_mods(true));
    assert!(rt.state.composer.thinking_picker.is_some());

    // Palette triggers Create Worktree dialog cleanly.
    rt.state.composer.thinking_picker = None;
    settle(&mut rt);
    send_key(&mut rt, Key::Command('p'), primary_mods(true));
    rt.paste("from current branch");
    settle(&mut rt);
    send_key(&mut rt, Key::Enter, Mods::default());
    assert!(crate::shell::worktree_dialogs::is_open(&rt.state));
    send_key(&mut rt, Key::Escape, Mods::default());
    assert!(!crate::shell::worktree_dialogs::is_open(&rt.state));

    // Palette triggers Open About (Preferences) cleanly and closes the palette.
    send_key(&mut rt, Key::Command('p'), primary_mods(true));
    rt.paste("About CodeNomad");
    settle(&mut rt);
    send_key(&mut rt, Key::Enter, Mods::default());
    assert!(!is_open(&rt.state));
}

#[test]
fn palette_undo_waits_for_the_reconnect_refresh() {
    use crate::transport::Event;

    let mut s = active_session_state("http://127.0.0.1:9/");
    let (mut reader, lane) = crate::chat::reader::Reader::fixture_open();
    reader.install(false);
    s.reader = Some(reader);
    s.phase = crate::Phase::Ready;
    let (out, incoming) = codenomad_client::bounded(4);
    s.incoming = Some(incoming);
    let undo_enabled = |s: &State| {
        commands::collect(s)
            .into_iter()
            .find(|item| item.id == "undo")
            .is_some_and(|item| !item.disabled)
    };
    assert!(undo_enabled(&s));

    out.try_send(Event::ConnectionLost).unwrap();
    out.try_send(Event::UpstreamReady).unwrap();
    out.try_send(Event::AgentHint(true)).unwrap();
    assert!(crate::chat::events::poll_chat(&mut s, 8));
    assert!(s.phase == crate::Phase::Ready);
    assert!(!undo_enabled(&s));

    lane.events
        .try_send((
            0,
            0,
            Event::ReaderSync {
                page: crate::history::Page {
                    rows: s.messages.clone(),
                    older: None,
                    newer: None,
                    running: false,
                    user_file_references: false,
                },
                version: 1,
            },
        ))
        .unwrap();
    assert!(crate::chat::events::poll_chat(&mut s, 8));
    assert!(undo_enabled(&s));
}

#[test]
fn palette_executes_compact_undo_redo_and_confirmed_prune_against_backend() {
    execute_session_commands(false);
}

#[test]
fn shortcuts_execute_compact_undo_redo_and_confirmed_prune_against_backend() {
    execute_session_commands(true);
}

fn execute_session_commands(shortcuts: bool) {
    let rev = "a".repeat(64);
    let query_body = format!(
        r#"{{"status":"page","scanned":2,"tools":1,"reasoning":1,"skipped":0,"hits":[],"candidates":[{{"messageID":"msg-2","revision":"{rev}","toolCount":1,"reasoningCount":1}}],"cursor":null}}"#
    );
    let pruned_body = format!(
        r#"{{"results":[{{"messageID":"msg-2","result":{{"status":"pruned","messageID":"msg-2","removedCount":2,"revision":"{rev}"}}}}]}}"#
    );
    let reverted = std::sync::atomic::AtomicBool::new(false);
    use std::sync::atomic::Ordering::Relaxed;
    let (base, seen, _handle) = mock_router(
        move |line| {
            if line.contains("/compact ") {
                ("200 OK", r#"{"ok":true}"#.into())
            } else if line.contains("/revert/stage ") {
                reverted.store(true, Relaxed);
                ("200 OK", r#"{"data":{"messageID":"msg-1"}}"#.into())
            } else if line.starts_with("DELETE ") && line.contains("/revert ") {
                reverted.store(false, Relaxed);
                ("204 No Content", String::new())
            } else if line.starts_with("GET ") && line.contains("/session/ses-1 ") {
                let boundary = reverted
                    .load(Relaxed)
                    .then(|| serde_json::json!({"messageID": "msg-1"}));
                (
                    "200 OK",
                    serde_json::json!({"data":{"id":"ses-1","revert":boundary}}).to_string(),
                )
            } else if line.contains("/session-pruning/preview ") {
                (
                    "200 OK",
                    serde_json::json!({"status":"preview","revision":rev,"count":0,"keepID":null})
                        .to_string(),
                )
            } else if line.contains("/session-history/query ") {
                ("200 OK", query_body.clone())
            } else if line.contains("/session-history/prune ") {
                ("200 OK", pruned_body.clone())
            } else {
                ("200 OK", r#"{}"#.into())
            }
        },
        16,
    );
    let mut s = active_session_state(&base);
    if shortcuts {
        crate::settings::fixture_shortcuts(
            &s,
            serde_json::json!({
                "compact": [{"key":"F7"}],
                "undo": [{"key":"F8"}],
                "redo": [{"key":"F9"}],
                "open-help": [{"key":"F9"}],
                "remove-session-tools-and-reasoning": [{"key":"F10"}]
            }),
        );
    }
    // Keep launcher disconnected so reload_session doesn't fire extra test HTTP requests.
    s.workspace = None;
    let mut rt = Runtime::new(s, english, (1400.0, 900.0), Env::new(true, 1.0));
    rt.on_key =
        Some(|s, event, tx| strings::with_locale("en", || crate::shell::keys(s, event, tx)));
    rt.poll = Some(|s, now, tx| {
        let mut changed = crate::shell::poll(s, tx);
        changed |= strings::with_locale("en", || crate::shell::notifications::poll(s, tx));
        changed |= strings::with_locale("en", || {
            crate::shell::notifications::poll_app_notices(s, now, tx)
        });
        changed
    });
    settle(&mut rt);
    if shortcuts {
        send_key(&mut rt, Key::Function(9), Mods::default());
        assert_eq!(
            rt.take_url_requests(),
            ["https://codenomad.neuralnomadsai.org/en/"]
        );
    }
    let invoke = |rt: &mut Runtime<State>, command, key| {
        if shortcuts {
            send_key(rt, Key::Function(key), Mods::default());
        } else {
            send_key(rt, Key::Command('p'), primary_mods(true));
            rt.paste(command);
            settle(rt);
            send_key(rt, Key::Enter, Mods::default());
        }
    };

    // 1. Compact
    invoke(&mut rt, "/compact", 7);
    let deadline = Instant::now() + Duration::from_secs(3);
    while rt.state.command_palette.actions.busy() {
        assert!(Instant::now() < deadline, "compact timed out");
        rt.frame(1.0 / 60.0);
        thread::sleep(Duration::from_millis(5));
    }

    // 2. Undo restores user prompt into composer draft
    invoke(&mut rt, "/undo", 8);
    let deadline = Instant::now() + Duration::from_secs(3);
    while rt.state.command_palette.actions.busy() {
        assert!(Instant::now() < deadline, "undo timed out");
        rt.frame(1.0 / 60.0);
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(rt.state.draft.text, "Please summarize the diff");

    // 3. Redo clears staged revert
    invoke(&mut rt, "/redo", 9);
    let deadline = Instant::now() + Duration::from_secs(3);
    while rt.state.command_palette.actions.busy() {
        assert!(Instant::now() < deadline, "redo timed out");
        rt.frame(1.0 / 60.0);
        thread::sleep(Duration::from_millis(5));
    }

    // 4. Remove Session Tools and Reasoning opens confirm modal, then prunes on Confirm
    invoke(&mut rt, "Remove Session Tools", 10);
    let deadline = Instant::now() + Duration::from_secs(3);
    while !prune_confirm_open(&rt.state) {
        assert!(
            Instant::now() < deadline,
            "prune confirm modal did not open"
        );
        rt.frame(1.0 / 60.0);
        thread::sleep(Duration::from_millis(5));
    }
    settle(&mut rt);
    assert!(rt.find(theme::PRUNE_DIALOG).is_some());
    click(&mut rt, "prune-reasoning");
    click(&mut rt, "prune-tools");
    click(&mut rt, theme::PRUNE_CONFIRM);
    assert!(prune_confirm_open(&rt.state));
    assert!(
        !seen
            .lock()
            .unwrap()
            .iter()
            .any(|r| r.contains("/session-history/prune "))
    );
    click(&mut rt, "prune-reasoning");
    click(&mut rt, "prune-tools");
    click(&mut rt, theme::PRUNE_CONFIRM);
    let deadline = Instant::now() + Duration::from_secs(3);
    while rt.state.command_palette.actions.busy() || prune_confirm_open(&rt.state) {
        assert!(Instant::now() < deadline, "prune execution timed out");
        rt.frame(1.0 / 60.0);
        thread::sleep(Duration::from_millis(5));
    }

    let reqs = seen.lock().unwrap().clone();
    assert!(reqs.iter().any(|r| r.contains("/compact ")));
    assert!(reqs.iter().any(|r| r.contains("/revert/stage ")));
    assert!(
        reqs.iter()
            .any(|r| r.starts_with("DELETE ") && r.contains("/revert "))
    );
    assert!(reqs.iter().any(|r| r.contains("/session-history/query ")));
    assert!(reqs.iter().any(|r| r.contains("/session-history/prune ")));
}

#[test]
fn prune_scan_error_surfaces_failure_instead_of_empty() {
    let (base, _seen, _handle) = mock_router(
        |line| {
            if line.contains("/session-pruning/preview ") {
                ("404 Not Found", r#"{}"#.into())
            } else if line.contains("/session-history/query ") {
                ("500 Internal Server Error", r#"{"error":"boom"}"#.into())
            } else {
                ("200 OK", r#"{}"#.into())
            }
        },
        8,
    );
    let mut s = active_session_state(&base);
    crate::settings::fixture_appearance(&mut s, "codenomad-light", "codenomad-dark", "auto");
    s.workspace = None;
    let mut rt = Runtime::new(s, english, (1400.0, 900.0), Env::new(true, 1.0));
    rt.on_key =
        Some(|s, event, tx| strings::with_locale("en", || crate::shell::keys(s, event, tx)));
    rt.poll = Some(|s, now, tx| {
        let mut changed = crate::shell::poll(s, tx);
        changed |= strings::with_locale("en", || crate::shell::notifications::poll(s, tx));
        changed |= strings::with_locale("en", || {
            crate::shell::notifications::poll_app_notices(s, now, tx)
        });
        changed
    });
    settle(&mut rt);

    rt.update(|s, tx| {
        strings::with_locale("en", || {
            run_remove_technical_parts(s, Some("command-palette-toggle".into()), tx);
        });
    });
    let deadline = Instant::now() + Duration::from_secs(3);
    while rt.state.command_palette.actions.busy() {
        assert!(Instant::now() < deadline, "prune scan error timed out");
        rt.frame(1.0 / 60.0);
        thread::sleep(Duration::from_millis(5));
    }
    settle(&mut rt);
    assert!(!prune_confirm_open(&rt.state));
    let failed_title = strings::with_locale("en", || {
        strings::t("commands.removeSessionTechnicalParts.failed.title").to_owned()
    });
    let empty_title = strings::with_locale("en", || {
        strings::t("commands.removeSessionTechnicalParts.empty.title").to_owned()
    });
    let elements = rt.elements();
    let texts: Vec<&str> = elements
        .iter()
        .filter_map(|el| el.text.as_deref())
        .collect();
    assert!(
        texts.contains(&failed_title.as_str()),
        "expected failure dialog title {failed_title:?} in rendered elements"
    );
    assert!(
        !texts.contains(&empty_title.as_str()),
        "must not report an empty session on 500 error"
    );
    assert!(elements.iter().any(|el| el.role == "alertdialog"));
    rt.key(rune::Key::Escape.into());
    settle(&mut rt);
    assert!(
        !rt.state
            .transcript_display
            .messages
            .error_dialog_open(&rt.state.input_scope)
    );
}

#[test]
fn palette_enablement_matches_reading_selector_and_sidecars_guards() {
    let (base, _seen, _handle) = mock_router(
        |line| {
            if line.contains("/api/meta") {
                (
                    "200 OK",
                    r#"{"apiContract":1,"serverId":"palette-guard","capabilities":["history-prefetch"]}"#
                        .into(),
                )
            } else {
                ("200 OK", r#"{"data":{}}"#.into())
            }
        },
        4,
    );
    let mut s = active_session_state(&base);
    let conn = s.screen.launcher().unwrap().connection.clone().unwrap();
    let _ = crate::platform::block_on(conn.attest_server());
    if let Some(l) = s.screen.launcher_mut()
        && !l.sessions.iter().any(|row| row.id == "ses-2")
    {
        l.sessions.push(codenomad_client::catalog::Session {
            id: "ses-2".into(),
            title: "Session 2".into(),
        });
    }
    let (mut reader, _lane) = crate::chat::reader::Reader::fixture_open();
    reader.install(false);
    s.reader = Some(reader);
    s.phase = crate::Phase::Ready;

    let item = |s: &State, id: &str| {
        strings::with_locale("en", || commands::collect(s))
            .into_iter()
            .find(|item| item.id == id)
    };

    // 1. user-message-prev/next match chat::reading::can_jump_user:
    // - Disabled while reconnecting even if messages contains a user row.
    s.phase = crate::Phase::Reconnecting;
    assert!(item(&s, "user-message-prev").unwrap().disabled);
    assert!(item(&s, "user-message-next").unwrap().disabled);
    // - Enabled when older history exists outside the loaded window even with no user row loaded.
    s.phase = crate::Phase::Ready;
    s.messages.retain(|m| m.role != "user");
    s.can_older = true;
    s.history_detached = false;
    assert!(!item(&s, "user-message-prev").unwrap().disabled);
    assert!(item(&s, "user-message-next").unwrap().disabled);
    s.can_older = false;
    s.history_detached = true;
    assert!(item(&s, "user-message-prev").unwrap().disabled);
    assert!(!item(&s, "user-message-next").unwrap().disabled);

    // 2. Model/variant/agent selectors match composer::view guards:
    // - Disabled while reconnecting even when !agent.busy.
    s.phase = crate::Phase::Reconnecting;
    assert!(item(&s, "open-model-selector").unwrap().disabled);
    assert!(item(&s, "open-variant-selector").unwrap().disabled);
    assert!(item(&s, "open-agent-selector").unwrap().disabled);
    // - Model selector disabled when !agent.online even when phase is Ready and !agent.busy.
    s.phase = crate::Phase::Ready;
    s.agent.as_mut().unwrap().online = false;
    assert!(item(&s, "open-model-selector").unwrap().disabled);
    s.agent.as_mut().unwrap().online = true;
    assert!(!item(&s, "open-model-selector").unwrap().disabled);
    assert!(!item(&s, "open-variant-selector").unwrap().disabled);
    assert!(!item(&s, "open-agent-selector").unwrap().disabled);

    // 3. next/previous-session stay enabled during cold selection (l.can_select_session()),
    // while new-session remains disabled while l.pending is true.
    let mut tx = rune::Tx::default();
    crate::launcher::choose(&mut s, "ses-2".into(), &mut tx);
    assert!(
        s.screen
            .launcher()
            .is_some_and(|l| l.pending && l.can_select_session())
    );
    assert!(!item(&s, "next-session").unwrap().disabled);
    assert!(!item(&s, "previous-session").unwrap().disabled);
    assert!(item(&s, "new-session").unwrap().disabled);

    // 4. open-sidecars is hidden when neither workspace nor bound backend exists.
    let bare = init();
    assert!(item(&bare, "open-sidecars").is_none());
    assert!(item(&s, "open-sidecars").is_some());

    // 5. Localized French keywords match open-sidecars and open-web-preview.
    let fr_items = strings::with_locale("fr", || commands::filter("aperçu", commands::collect(&s)));
    let fr_ids: Vec<&str> = fr_items.iter().map(|i| i.id).collect();
    assert!(fr_ids.contains(&"open-sidecars"), "got {fr_ids:?}");
    assert!(fr_ids.contains(&"open-web-preview"), "got {fr_ids:?}");
}

#[test]
fn remote_desktop_browse_folder_preserves_palette_return_focus() {
    let mut s = init();
    let backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    let mut launcher = crate::launcher::Launcher::fixture();
    let profile = codenomad_client::settings::servers::RemoteServerProfile {
        id: "srv-remote".into(),
        name: "Remote".into(),
        base_url: "https://remote.example:4443".into(),
        skip_tls_verify: false,
        tls_pin: None,
        ssh: None,
        extra: Default::default(),
    };
    launcher.saved_server = Some(crate::launcher::saved_server::Selection::fixture_connected(
        profile,
        backend.clone(),
        "remote-docs".into(),
    ));
    launcher.connection = Some(backend);
    s.screen = crate::Screen::Launcher(Box::new(launcher));
    let mut ui = workspace::Ui::new();
    ui.mark_ready();
    s.workspace = Some(ui);
    assert!(
        !crate::launcher::local_picker(&s),
        "remote desktop host must use server directory browser"
    );

    let mut rt = Runtime::new(s, english, (1400.0, 900.0), Env::new(true, 1.0));
    rt.on_key =
        Some(|s, event, tx| strings::with_locale("en", || crate::shell::keys(s, event, tx)));
    settle(&mut rt);

    rt.update(|_, tx| {
        tx.focus("open-preferences", true);
    });
    settle(&mut rt);
    rt.update(|s, tx| {
        strings::with_locale("en", || {
            open(s, tx);
            assert!(execute_by_id(s, "browse-folder", tx));
        });
    });
    settle(&mut rt);
    assert!(crate::shell::directory_browser::is_open(&rt.state));

    // Closing the directory browser with Escape returns focus to the prior focused control.
    send_key(&mut rt, Key::Escape, Mods::default());
    assert!(!crate::shell::directory_browser::is_open(&rt.state));
    let focused = rt
        .elements()
        .into_iter()
        .find(|el| el.focused)
        .and_then(|el| el.key);
    assert_eq!(focused.as_deref(), Some("open-preferences"));
}

#[test]
fn action_busy_is_scoped_to_current_input_scope() {
    let (base, _seen, _handle) = mock_router(|_| ("200 OK", r#"{}"#.into()), 4);
    let mut s = active_session_state(&base);
    s.workspace = None;
    let mut rt = Runtime::new(s, english, (1400.0, 900.0), Env::new(true, 1.0));
    settle(&mut rt);

    assert!(actions::can_compact(&rt.state));
    rt.update(|s, tx| actions::run_compact(s, tx));
    assert!(
        !actions::can_compact(&rt.state),
        "active compact flight must block actions in the same scope"
    );

    // Switching conversations renews input_scope; the old scope's flight must not block the new scope.
    rt.update(|s, _| s.renew_scope());
    assert!(
        actions::can_compact(&rt.state),
        "stale flight from a previous scope must not block the active scope"
    );
    assert!(actions::can_prune(&rt.state));
}

#[test]
fn palette_undo_prefill_preserves_stashed_recall_and_syncs_draft_was_empty() {
    let (base, _seen, _handle) = mock_router(
        |line| {
            if line.contains("/revert/stage ") {
                ("200 OK", r#"{"data":{"messageID":"msg-1"}}"#.into())
            } else if line.starts_with("GET ") && line.contains("/session/ses-1 ") {
                ("200 OK", r#"{"data":{"id":"ses-1","revert":null}}"#.into())
            } else {
                ("200 OK", r#"{}"#.into())
            }
        },
        8,
    );
    let mut s = active_session_state(&base);
    s.workspace = None;
    let mut rt = Runtime::new(s, english, (1400.0, 900.0), Env::new(true, 1.0));
    rt.poll = Some(|s, _, tx| crate::shell::poll(s, tx));
    settle(&mut rt);

    // First: empty draft with a stashed recall must NOT be overwritten by async Undo prefill.
    rt.update(|s, tx| {
        s.draft = rune::edit::TextEdit::new("stashed prompt");
        assert!(crate::composer::recall::fixture_record(
            s,
            "older".into(),
            false,
            crate::workspace::memory_budget::Limits::DEFAULT,
        ));
        assert!(crate::composer::recall::step(s, true, true, tx));
        s.draft = rune::edit::TextEdit::new("");
        assert!(s.composer.recall.is_some());
        actions::run_undo(s, tx);
    });
    let deadline = Instant::now() + Duration::from_secs(3);
    while rt.state.command_palette.actions.busy() {
        assert!(Instant::now() < deadline, "undo timed out");
        rt.frame(1.0 / 60.0);
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        rt.state.transcript_display.messages.confirmed_revert(),
        Some("msg-1")
    );
    assert!(
        rt.state.draft.text.is_empty(),
        "palette undo must not overwrite composer when recall stash is active"
    );
    assert!(rt.state.composer.recall.is_some());

    // Second: with no recall stash, palette undo prefills and clears draft_was_empty.
    rt.update(|s, tx| {
        s.transcript_display.messages.confirm_revert(None);
        s.composer.recall = None;
        s.composer.draft_was_empty.set(true);
        actions::run_undo(s, tx);
    });
    let deadline = Instant::now() + Duration::from_secs(3);
    while rt.state.command_palette.actions.busy() {
        assert!(Instant::now() < deadline, "second undo timed out");
        rt.frame(1.0 / 60.0);
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(rt.state.draft.text, "Please summarize the diff");
    assert!(!rt.state.composer.draft_was_empty.get());
}

#[test]
fn palette_redo_clears_undo_prefill_unless_edited() {
    let staged = std::sync::Arc::new(std::sync::Mutex::new(false));
    let staged_c = std::sync::Arc::clone(&staged);
    let (base, _seen, _handle) = mock_router(
        move |line| {
            if line.contains("/revert/stage ") {
                *staged_c.lock().unwrap() = true;
                ("200 OK", r#"{"data":{"messageID":"msg-1"}}"#.into())
            } else if line.starts_with("DELETE ") && line.contains("/revert ") {
                *staged_c.lock().unwrap() = false;
                ("204 No Content", String::new())
            } else if line.starts_with("GET ") && line.contains("/session/ses-1 ") {
                if *staged_c.lock().unwrap() {
                    (
                        "200 OK",
                        r#"{"data":{"id":"ses-1","revert":{"messageID":"msg-1"}}}"#.into(),
                    )
                } else {
                    ("200 OK", r#"{"data":{"id":"ses-1","revert":null}}"#.into())
                }
            } else {
                ("200 OK", r#"{}"#.into())
            }
        },
        16,
    );
    let mut s = active_session_state(&base);
    s.workspace = None;
    let mut rt = Runtime::new(s, english, (1400.0, 900.0), Env::new(true, 1.0));
    rt.poll = Some(|s, _, tx| crate::shell::poll(s, tx));
    settle(&mut rt);

    // 1. Undo prefills draft; Redo clears untouched prefill.
    rt.update(|s, tx| actions::run_undo(s, tx));
    let deadline = Instant::now() + Duration::from_secs(3);
    while rt.state.command_palette.actions.busy() {
        assert!(Instant::now() < deadline, "undo timed out");
        rt.frame(1.0 / 60.0);
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(rt.state.draft.text, "Please summarize the diff");

    rt.update(|s, tx| actions::run_redo(s, tx));
    let deadline = Instant::now() + Duration::from_secs(3);
    while rt.state.command_palette.actions.busy() {
        assert!(Instant::now() < deadline, "redo timed out");
        rt.frame(1.0 / 60.0);
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(rt.state.draft.text, "");
    assert!(rt.state.composer.draft_was_empty.get());

    // 2. Undo prefills draft; user edits it; Redo preserves the user's edited draft.
    rt.update(|s, tx| actions::run_undo(s, tx));
    let deadline = Instant::now() + Duration::from_secs(3);
    while rt.state.command_palette.actions.busy() {
        assert!(Instant::now() < deadline, "second undo timed out");
        rt.frame(1.0 / 60.0);
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(rt.state.draft.text, "Please summarize the diff");

    rt.update(|s, tx| {
        s.draft.replace_text("Custom follow-up");
        crate::composer::view::changed(s, tx);
        actions::run_redo(s, tx);
    });
    let deadline = Instant::now() + Duration::from_secs(3);
    while rt.state.command_palette.actions.busy() {
        assert!(Instant::now() < deadline, "second redo timed out");
        rt.frame(1.0 / 60.0);
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(rt.state.draft.text, "Custom follow-up");
}
