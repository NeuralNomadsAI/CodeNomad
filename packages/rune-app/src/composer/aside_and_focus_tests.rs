use super::{btw, send};
use crate::{Message, Phase, State, strings::t, transport::Command};
use codenomad_client::{agent_api, prompt_catalogue::Named};
use rune::{Env, Key, KeyEvent, Mods, Runtime, edit::TextEdit};
use rune_theme_codenomad::catalogue;
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::TcpListener,
    thread,
    time::{Duration, Instant},
};

fn node<'a>(tree: &'a Value, key: &str) -> Option<&'a Value> {
    if tree["key"] == key {
        return Some(tree);
    }
    tree["children"]
        .as_array()?
        .iter()
        .find_map(|child| node(child, key))
}

fn has_state(node: &Value, expected: &str) -> bool {
    node["states"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|st| st == expected)
}

fn rect(rt: &Runtime<State>, key: &str) -> [f32; 4] {
    rt.elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("missing element {key}"))
        .rect
}

fn help(rt: &Runtime<State>, key: &str) -> Option<String> {
    rt.elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some(key))
        .and_then(|el| el.help)
}

fn click(rt: &mut Runtime<State>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    rt.frame(0.02);
}

fn press_key(rt: &mut Runtime<State>, key: Key, mods: Mods) {
    let event = KeyEvent { key, mods };
    rt.key(event.clone());
    rt.key_up(event);
    rt.frame(0.02);
}

fn focused_key(rt: &mut Runtime<State>) -> Option<String> {
    let mut out = None;
    rt.update(|_, tx| out = tx.focused().map(str::to_owned));
    out
}

fn wait_until(rt: &mut Runtime<State>, mut pred: impl FnMut(&State) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        rt.frame(0.02);
        if pred(&rt.state) {
            return;
        }
        thread::sleep(Duration::from_millis(10));
    }
    panic!("timed out waiting for state transition");
}

struct MockServer {
    base: String,
    _handle: thread::JoinHandle<()>,
}

fn spawn_mock(
    max_requests: usize,
    handler: impl Fn(&str, &str) -> (u16, String) + Send + 'static,
) -> MockServer {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = thread::spawn(move || {
        for _ in 0..max_requests {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
            let mut buf = Vec::new();
            let mut tmp = [0u8; 4096];
            let head_end = loop {
                match stream.read(&mut tmp) {
                    Ok(0) | Err(_) => break buf.len(),
                    Ok(n) => {
                        buf.extend_from_slice(&tmp[..n]);
                        if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            break p + 4;
                        }
                    }
                }
            };
            let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
            let req_line = head.lines().next().unwrap_or("").to_owned();
            let len = head
                .lines()
                .find_map(|l| {
                    let (k, v) = l.split_once(':')?;
                    k.eq_ignore_ascii_case("content-length")
                        .then(|| v.trim().parse::<usize>().ok())
                        .flatten()
                })
                .unwrap_or(0);
            while buf.len() < head_end + len {
                match stream.read(&mut tmp) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => buf.extend_from_slice(&tmp[..n]),
                }
            }
            let body =
                String::from_utf8_lossy(&buf[head_end..buf.len().min(head_end + len)]).into_owned();
            let (status, resp_body) = handler(&req_line, &body);
            let reason = if status < 300 { "OK" } else { "Error" };
            let resp = format!(
                "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp_body}",
                resp_body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });
    MockServer {
        base: format!("http://{addr}/"),
        _handle: handle,
    }
}

fn chat_runtime_with_backend(
    base: &str,
    size: (f32, f32),
) -> (Runtime<State>, codenomad_client::Receiver<Command>) {
    let (tx, rx) = codenomad_client::bounded(8);
    let mut s = crate::init();
    s.phase = Phase::Ready;
    s.commands = Some(tx);
    let mut backend = crate::backend::Backend::unauthenticated(base).unwrap();
    backend.workspace = "ws_1".into();
    backend.session = "ses_1".into();
    s.composer.picker.bind(backend);
    let mut rt = Runtime::new(s, crate::view, size, Env::new(true, 1.0));
    rt.on_key =
        Some(|s, event, tx| crate::strings::with_locale("en", || crate::shell::keys(s, event, tx)));
    rt.poll = Some(crate::poll);
    rt.frame(0.0);
    rt.frame(0.02);
    (rt, rx)
}

fn test_agent_ui() -> (
    crate::agent::Ui,
    codenomad_client::Receiver<crate::agent::Job>,
    impl Fn(agent_api::Snapshot, u64),
) {
    let (handle, jobs_rx, confirm) = crate::agent::Handle::test_with_jobs();
    let mut ui = crate::agent::Ui::new(handle);
    ui.known = true;
    ui.online = true;
    ui.fixture_ready();
    (ui, jobs_rx, confirm)
}

#[test]
fn disabled_aside_shortcut_keeps_the_previous_answer() {
    let (mut rt, _rx) = chat_runtime_with_backend("http://127.0.0.1:9/", (960.0, 640.0));
    rt.update(|s, tx| {
        crate::settings::fixture_shortcuts(s, json!({"aside-send": []}));
        assert!(btw::launch(s, "", tx));
        s.composer.aside.answer = "First answer".into();
        s.composer.aside.question.replace_text("Second question");
    });
    rt.frame(0.02);
    rt.frame(0.02);
    assert!(rt.state.composer.aside.question.focused);
    assert_eq!(rt.state.composer.aside.answer, "First answer");
    press_key(
        &mut rt,
        Key::Enter,
        Mods {
            ctrl: !cfg!(target_os = "macos"),
            cmd: cfg!(target_os = "macos"),
            logo: cfg!(target_os = "macos"),
            ..Mods::default()
        },
    );
    assert_eq!(rt.state.composer.aside.answer, "First answer");
}

fn user_prompt(id: &str, body: &str) -> crate::history::Row {
    Message {
        completed: true,
        id: id.into(),
        role: "user".into(),
        body: body.into(),
        usage: None,
        parts: vec![],
    }
    .into()
}

#[test]
fn pending_undo_blocks_a_new_prompt_until_settlement() {
    let mock = spawn_mock(2, |request, _| {
        if request.starts_with("GET /workspaces/ws_1/instance/api/session/ses_1 ") {
            return (409, "{}".into());
        }
        (404, "{}".into())
    });
    let (mut rt, _rx) = chat_runtime_with_backend(&mock.base, (960.0, 640.0));
    rt.update(|s, tx| {
        s.messages.push(user_prompt("msg_u1", "Previous prompt"));
        s.draft = TextEdit::new("/undo");
        send(s, tx, false);
        assert!(s.composer.builtin_slash.pending());
        s.draft.replace_text("Next prompt");
        assert!(!super::can_send(s));
    });
    wait_until(&mut rt, |s| !s.composer.builtin_slash.pending());
    assert!(super::can_send(&rt.state));
    assert_eq!(rt.state.draft.text, "Next prompt");
}

#[test]
fn undo_waits_for_invalidated_history_to_reload() {
    let (mut rt, _rx) = chat_runtime_with_backend("http://127.0.0.1:9/", (960.0, 640.0));
    let (mut reader, _lane) = crate::chat::reader::Reader::open();
    reader.install(false);
    rt.update(|s, _| {
        s.reader = Some(reader);
        s.messages.push(user_prompt("msg_u1", "Previous prompt"));
        s.draft = TextEdit::new("/undo");
        assert!(super::can_send(s));
        crate::chat::reader::invalidate(s);
        assert!(!super::can_send(s));
        s.reader.as_mut().unwrap().install(false);
        assert!(super::can_send(s));
    });
}

#[test]
fn undo_uses_session_order_when_the_window_already_excludes_the_boundary() {
    let (staged, target) = std::sync::mpsc::channel();
    let mock = spawn_mock(3, move |request, body| {
        if request.starts_with("GET /workspaces/ws_1/instance/api/session/ses_1 ") {
            let record = json!({"id":"ses_1","revert":{"messageID":"msg_b"}});
            return (200, json!({"data":record}).to_string());
        }
        if request.starts_with("POST /workspaces/ws_1/instance/api/session/ses_1/revert/stage ") {
            let stage: Value = serde_json::from_str(body).unwrap();
            staged.send(stage["messageID"].clone()).unwrap();
            return (200, json!({"data":stage}).to_string());
        }
        (404, "{}".into())
    });
    let (mut rt, _rx) = chat_runtime_with_backend(&mock.base, (960.0, 640.0));
    rt.update(|s, tx| {
        s.messages.push(user_prompt("msg_a", "First"));
        s.messages.push(user_prompt("msg_z", "Last visible"));
        s.transcript_display
            .messages
            .confirm_revert(Some("msg_b".into()));
        s.draft = TextEdit::new("/undo");
        send(s, tx, false);
        assert!(s.composer.builtin_slash.pending());
    });
    wait_until(&mut rt, |s| !s.composer.builtin_slash.pending());
    assert_eq!(target.try_recv().expect("stage POST"), "msg_z");
    assert!(rt.state.composer.builtin_slash.notice.is_none());
    assert_eq!(rt.state.draft.text, "Last visible");
}

#[test]
fn compact_redirect_is_not_a_success_receipt() {
    let (redirect, seen) = std::sync::mpsc::channel();
    let mock = spawn_mock(2, move |request, body| {
        if request.starts_with("POST /workspaces/ws_1/instance/api/session/ses_1/compact ") {
            redirect.send(body.to_owned()).unwrap();
            return (302, String::new());
        }
        (404, "{}".into())
    });
    let (mut rt, _rx) = chat_runtime_with_backend(&mock.base, (960.0, 640.0));
    rt.update(|s, tx| {
        s.draft = TextEdit::new("/compact");
        send(s, tx, false);
        assert!(s.composer.builtin_slash.pending());
    });
    wait_until(&mut rt, |s| !s.composer.builtin_slash.pending());
    assert_eq!(seen.try_recv().expect("compact POST"), "{}");
    assert!(rt.state.composer.builtin_slash.notice.is_some());
}

#[test]
fn btw_floats_as_non_modal_overlay_with_links_code_blocks_description_and_error_states() {
    let mock = spawn_mock(5, |_, body| {
        if body.contains("rate-limit-case") {
            return (
                429,
                json!({ "error": { "message": "Rate limit exceeded" } }).to_string(),
            );
        }
        if body.contains("opaque-error-case") {
            return (500, String::new());
        }
        if body.contains("slow-case") {
            thread::sleep(Duration::from_millis(600));
            return (200, json!({ "text": "Late answer" }).to_string());
        }
        (
            200,
            json!({
                "text": "See [Docs](https://example.com/docs).\n\n```rust\nfn hi() {}\n```\n\n```diff\n-old\n+new\n```"
            })
            .to_string(),
        )
    });

    let (mut rt, _rx) = chat_runtime_with_backend(&mock.base, (1280.0, 800.0));
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);

    let composer_before = rect(&rt, "session-composer");

    rt.update(|s, tx| {
        s.draft = TextEdit::new("/btw explain this");
        send(s, tx, false);
    });
    wait_until(&mut rt, |s| !s.composer.aside.pending());
    rt.frame(0.02);

    // Overlay geometry: does not shift composer, positioned ~15vh from top and right-aligned.
    let composer_after = rect(&rt, "session-composer");
    assert!(
        (composer_after[1] - composer_before[1]).abs() < 1.0,
        "floating btw overlay must not push the composer (before={composer_before:?}, after={composer_after:?})"
    );
    let win = rect(&rt, "composer-btw-window");
    assert!(
        (win[1] - 120.0).abs() <= 2.0,
        "btw window top should be ~15vh (120px on 800px), got {:?}",
        win
    );
    let right_gap = 1280.0 - (win[0] + win[2]);
    assert!(
        (8.0..=20.0).contains(&right_gap),
        "btw window should align to inline-end margin (got right_gap={right_gap}, rect={win:?})"
    );
    assert!(
        (440.0..=576.5).contains(&win[2]),
        "width should match ~36rem: {win:?}"
    );
    assert!(win[3] <= 600.5, "max-height <= 75dvh (600px): {win:?}");

    // Accessible dialog metadata (no visible inline description prose), clickable link, and fenced code block actions.
    let elements = rt.elements();
    assert!(
        elements
            .iter()
            .all(|el| el.key.as_deref() != Some("composer-btw-description")),
        "btw dialog must not render inline explanatory description prose"
    );
    let tree = rt.accessibility_json();
    let dialog = node(&tree, "composer-btw-window").expect("btw dialog node");
    assert_eq!(
        dialog["description"],
        t("promptInput.btw.commandDescription")
    );
    assert!(
        elements.iter().any(|el| el.role == "link"),
        "clickable link must be rendered inside btw answer"
    );
    assert!(
        rt.find("composer-btw-code-0-copy").is_some()
            && rt.find("composer-btw-code-0-wrap").is_some(),
        "fenced code block must include copy and wrap buttons"
    );
    click(&mut rt, "composer-btw-code-0-copy");
    assert_eq!(
        clipboard.text().as_deref().map(String::as_str),
        Some("fn hi() {}")
    );
    click(&mut rt, "composer-btw-code-0-wrap");
    assert!(
        rt.find("composer-btw-diff-0-copy").is_some(),
        "fenced diff block must render copy button"
    );
    let expected_diff_label = t("toolCall.diff.label").to_ascii_uppercase();
    assert!(
        rt.elements()
            .iter()
            .any(|el| el.text.as_deref() == Some(expected_diff_label.as_str())),
        "fenced diff block must use localized toolCall.diff.label ({expected_diff_label})"
    );
    click(&mut rt, "composer-btw-diff-0-copy");
    assert_eq!(
        clipboard.text().as_deref().map(String::as_str),
        Some("-old\n+new")
    );

    // Narrow viewport clamps floating /btw overlay width strictly inside viewport bounds.
    rt.set_viewport((360.0, 640.0), 1.0);
    rt.frame(0.02);
    rt.frame(0.02);
    let narrow_win = rect(&rt, "composer-btw-window");
    assert!(
        narrow_win[0] >= 0.0 && narrow_win[0] + narrow_win[2] <= 360.5 && narrow_win[2] < 360.0,
        "narrow viewport must clamp btw overlay inside 360px: {narrow_win:?}"
    );
    rt.set_viewport((1280.0, 800.0), 1.0);
    rt.frame(0.02);
    rt.frame(0.02);

    // Escape yields while a higher-layer overlay or IME composition is active, even when focus is inside /btw.
    rt.update(|s, tx| {
        s.shell.header_menu_open = true;
        tx.focus("composer-btw-answer", true);
    });
    rt.frame(0.02);
    press_key(&mut rt, Key::Escape, Mods::default());
    assert!(
        rt.state.composer.aside.open,
        "Escape must not dismiss /btw underneath a higher overlay"
    );
    rt.update(|s, tx| {
        s.shell.header_menu_open = false;
        tx.focus("composer-btw-question", true);
    });
    rt.frame(0.02);
    rt.ime(rune::edit::Ime::Preedit("にほ".into(), None, Vec::new()));
    rt.frame(0.02);
    assert!(
        rt.state.composer.aside.question.is_composing(),
        "question input must enter IME composition"
    );
    press_key(&mut rt, Key::Escape, Mods::default());
    assert!(
        rt.state.composer.aside.open,
        "Escape must not dismiss /btw while IME composition is active in question input"
    );
    rt.ime(rune::edit::Ime::Preedit(String::new(), None, Vec::new()));
    rt.frame(0.02);

    // RTL locale aligns the floating /btw overlay to the inline-end (left) edge.
    rt.update(|s, _| {
        crate::settings::fixture_settings(s, json!({ "locale": "he" }));
    });
    rt.frame(0.02);
    let rtl_win = rect(&rt, "composer-btw-window");
    assert!(
        (8.0..=20.0).contains(&rtl_win[0]),
        "btw window should align to left inline-end margin in RTL (got {rtl_win:?})"
    );
    rt.update(|s, _| {
        crate::settings::fixture_settings(s, json!({ "locale": "en" }));
    });
    rt.frame(0.02);

    // Offline guard: btw::ask while offline keeps the existing answer and starts no request.
    rt.update(|s, tx| {
        s.stream_offline = true;
        btw::ask(s, tx);
    });
    rt.frame(0.02);
    assert!(!rt.state.composer.aside.pending());
    assert!(!rt.state.composer.aside.answer.is_empty());
    rt.update(|s, _| s.stream_offline = false);
    rt.frame(0.02);

    // Non-modal: clicking the composer keeps the floating /btw window open.
    click(&mut rt, "composer");
    assert!(rt.state.composer.aside.open);
    assert!(rt.find("composer-btw-window").is_some());

    // Closing /btw while focus is outside the window keeps external focus instead of stealing it.
    rt.update(|_, tx| tx.focus("history", false));
    rt.frame(0.02);
    assert_eq!(focused_key(&mut rt).as_deref(), Some("history"));
    press_key(&mut rt, Key::Escape, Mods::default());
    assert!(!rt.state.composer.aside.open);
    assert_eq!(focused_key(&mut rt).as_deref(), Some("history"));

    // Answer region is focusable, and Escape inside /btw closes it and returns focus to composer.
    rt.update(|s, _| {
        s.composer.aside.open = true;
    });
    rt.frame(0.02);
    rt.update(|_, tx| tx.focus("composer-btw-answer", true));
    rt.frame(0.02);
    assert_eq!(focused_key(&mut rt).as_deref(), Some("composer-btw-answer"));
    press_key(&mut rt, Key::Escape, Mods::default());
    assert!(!rt.state.composer.aside.open);
    assert_eq!(focused_key(&mut rt).as_deref(), Some("input"));

    // Server error detail is surfaced directly; opaque HTTP errors fall back to promptInput.btw.failed.
    rt.update(|s, tx| {
        s.draft = TextEdit::new("/btw rate-limit-case");
        send(s, tx, false);
    });
    wait_until(&mut rt, |s| !s.composer.aside.pending());
    rt.frame(0.02);
    assert_eq!(
        rt.state.composer.aside.error_text().as_deref(),
        Some("Rate limit exceeded")
    );
    assert!(
        rt.elements().iter().any(|el| {
            el.key.as_deref() == Some("composer-btw-error")
                && el.text.as_deref() == Some("Rate limit exceeded")
        }),
        "detailed error must display in composer-btw-error"
    );

    rt.update(|s, tx| {
        s.draft = TextEdit::new("/btw opaque-error-case");
        send(s, tx, false);
    });
    wait_until(&mut rt, |s| !s.composer.aside.pending());
    rt.frame(0.02);
    assert_eq!(
        rt.state.composer.aside.error_text().as_deref(),
        Some(t("promptInput.btw.failed"))
    );

    // Cancelling an in-flight question returns focus to the question input; going offline also cancels cleanly.
    rt.update(|s, tx| {
        s.draft = TextEdit::new("/btw slow-case");
        send(s, tx, false);
    });
    rt.frame(0.02);
    assert!(rt.state.composer.aside.pending());
    click(&mut rt, "composer-btw-cancel");
    assert!(!rt.state.composer.aside.pending());
    assert!(rt.state.composer.aside.open);
    assert_eq!(rt.state.composer.aside.question.text, "slow-case");
    assert_eq!(focused_key(&mut rt).as_deref(), Some("input"));

    rt.update(|s, tx| {
        btw::ask(s, tx);
    });
    rt.frame(0.02);
    assert!(rt.state.composer.aside.pending());
    rt.update(|s, _| s.stream_offline = true);
    rt.frame(0.02);
    assert!(!rt.state.composer.aside.pending());
}

#[test]
fn agent_selector_shows_subagent_badge_and_allows_selection_on_child_session() {
    let (mut rt, _rx) = chat_runtime_with_backend("http://127.0.0.1:9/", (1280.0, 800.0));
    let (mut agent, jobs_rx, confirm) = test_agent_ui();
    agent.agents = vec![
        Named {
            id: "build".into(),
            name: "Build".into(),
            description: "Default builder".into(),
            primary: true,
            model: None,
        },
        Named {
            id: "explore".into(),
            name: "Explore".into(),
            description: "Fast explorer".into(),
            primary: false,
            model: None,
        },
    ];
    agent.current_agent = Some("build".into());
    agent.directory = Some("/repo".into());

    // Root session hides subagent "Explore".
    rt.update(|s, _| s.agent = Some(agent));
    rt.frame(0.02);
    click(&mut rt, "composer-agent-selector");
    assert!(rt.find("agent-option-build").is_some());
    assert!(rt.find("agent-option-explore").is_none());
    press_key(&mut rt, Key::Escape, Mods::default());

    // Child session snapshot marks is_child, exposes subagent with badge, and commits selection.
    confirm(
        agent_api::Snapshot {
            models: None,
            current: None,
            agent: Some("build".into()),
            is_child: true,
            directory: Some("/repo".into()),
            session_known: true,
            usage: None,
            running: false,
            root_directory: None,
            permissions: None,
            forms: None,
        },
        0,
    );
    rt.frame(0.02);
    assert!(
        rt.state.agent.as_ref().is_some_and(|a| a.is_child),
        "child session snapshot must set agent.is_child"
    );

    click(&mut rt, "composer-agent-selector");
    assert!(rt.find("agent-option-explore").is_some());
    assert!(
        rt.elements()
            .iter()
            .any(|el| el.text.as_deref() == Some(t("agentSelector.badge.subagent"))),
        "subagent row must display localized subagent badge"
    );
    let tree = rt.accessibility_json();
    let explore_node = node(&tree, "agent-option-explore").expect("subagent a11y option node");
    assert!(
        explore_node["name"]
            .as_str()
            .is_some_and(|name| name.contains(t("agentSelector.badge.subagent"))),
        "subagent option accessible name must include badge, got {:?}",
        explore_node["name"]
    );

    click(&mut rt, "agent-option-explore");
    let mut chosen = None;
    while let Ok(job) = jobs_rx.try_recv() {
        match job {
            crate::agent::Job::Act(agent_api::Action::Agent(id), _)
            | crate::agent::Job::Act(agent_api::Action::AgentModel(id, _), _) => {
                chosen = Some(id);
            }
            _ => {}
        }
    }
    assert_eq!(
        chosen.as_deref(),
        Some("explore"),
        "child session must dispatch the selected subagent action"
    );
}

#[test]
fn agent_selector_recovers_sessions_stuck_with_display_name() {
    let (mut rt, _rx) = chat_runtime_with_backend("http://127.0.0.1:9/", (1280.0, 800.0));
    let (mut agent, jobs_rx, _confirm) = test_agent_ui();
    agent.agents = vec![
        Named {
            id: "build".into(),
            name: "Build".into(),
            description: "Default builder".into(),
            primary: true,
            model: None,
        },
        Named {
            id: "explore".into(),
            name: "Explore".into(),
            description: "Fast explorer".into(),
            primary: false,
            model: None,
        },
    ];
    // Session previously saved with display name "Build" must still dispatch "build" when chosen.
    agent.current_agent = Some("Build".into());
    agent.directory = Some("/repo".into());
    rt.update(|s, _| s.agent = Some(agent));
    rt.frame(0.02);

    click(&mut rt, "composer-agent-selector");
    click(&mut rt, "agent-option-build");
    let mut chosen = None;
    while let Ok(job) = jobs_rx.try_recv() {
        if let crate::agent::Job::Act(agent_api::Action::Agent(id), _)
        | crate::agent::Job::Act(agent_api::Action::AgentModel(id, _), _) = job
        {
            chosen = Some(id);
        }
    }
    assert_eq!(
        chosen.as_deref(),
        Some("build"),
        "re-selecting Build on a session saved as 'Build' must post the native 'build' id"
    );

    // Non-child session stuck with a subagent display name "Explore" keeps it selectable and repairable.
    let (mut explore_agent, explore_jobs_rx, _explore_confirm) = test_agent_ui();
    explore_agent.agents = vec![
        Named {
            id: "build".into(),
            name: "Build".into(),
            description: "Default builder".into(),
            primary: true,
            model: None,
        },
        Named {
            id: "explore".into(),
            name: "Explore".into(),
            description: "Fast explorer".into(),
            primary: false,
            model: None,
        },
    ];
    explore_agent.current_agent = Some("Explore".into());
    explore_agent.directory = Some("/repo".into());
    rt.update(|s, _| s.agent = Some(explore_agent));
    rt.frame(0.02);
    click(&mut rt, "composer-agent-selector");
    assert!(rt.find("agent-option-explore").is_some());
    click(&mut rt, "agent-option-explore");
    let mut recovered = None;
    while let Ok(job) = explore_jobs_rx.try_recv() {
        if let crate::agent::Job::Act(agent_api::Action::Agent(id), _)
        | crate::agent::Job::Act(agent_api::Action::AgentModel(id, _), _) = job
        {
            recovered = Some(id);
        }
    }
    assert_eq!(recovered.as_deref(), Some("explore"));
}

#[test]
fn model_selector_shows_friendly_names_filters_provider_slash_id_and_disables_favorites_while_searching()
 {
    crate::strings::with_locale("en", || {
        let (mut rt, _rx) = chat_runtime_with_backend("http://127.0.0.1:9/", (1280.0, 800.0));
        let (mut agent, _jobs_rx, _confirm) = test_agent_ui();
        agent
            .provider_names
            .insert("anthropic".into(), "Anthropic".into());
        agent
            .provider_names
            .insert("openai".into(), "OpenAI".into());
        agent.models = vec![
            agent_api::Model {
                reference: json!({ "providerID": "anthropic", "id": "claude-sonnet" }),
                label: "Anthropic · Claude Sonnet".into(),
                included: false,
                limit: None,
            },
            agent_api::Model {
                reference: json!({ "providerID": "openai", "id": "gpt-5" }),
                label: "OpenAI · GPT-5".into(),
                included: false,
                limit: None,
            },
        ];
        agent.current = Some(json!({ "providerID": "anthropic", "id": "claude-sonnet" }));

        rt.update(|s, _| {
            s.agent = Some(agent);
            crate::settings::toggle_favorite_model(s, "anthropic", "claude-sonnet");
        });
        rt.frame(0.02);

        // Friendly provider name and provider/id in aria-label and tooltip.
        let expected_aria = catalogue::format(
            "en",
            "modelSelector.trigger.ariaLabel",
            &[
                ("model", "Claude Sonnet"),
                ("provider", "Anthropic"),
                ("id", "anthropic/claude-sonnet"),
            ],
        );
        let tree = rt.accessibility_json();
        let trigger = node(&tree, "composer-model-selector").expect("model trigger");
        assert_eq!(trigger["name"], expected_aria);
        let tip = help(&rt, "composer-model-selector").expect("model tooltip");
        assert!(
            tip.contains("Anthropic") && tip.contains("anthropic/claude-sonnet"),
            "tooltip should include friendly provider name and full id: {tip}"
        );

        // Open picker, confirm provider_id/model_id search matches, and favorites toggle is disabled during search.
        click(&mut rt, "composer-model-selector");
        let before_search = rt.accessibility_json();
        let fav_before = node(&before_search, "model-favorites-toggle").expect("favorites toggle");
        assert!(
            !has_state(fav_before, "disabled"),
            "favorites toggle should be enabled when search is empty"
        );

        rt.update(|s, _| {
            if let Some(a) = s.agent.as_mut() {
                a.search.replace_text("openai/gpt-5");
            }
        });
        rt.frame(0.02);

        let during_search = rt.accessibility_json();
        let fav_during = node(&during_search, "model-favorites-toggle").expect("favorites toggle");
        assert!(
            has_state(fav_during, "disabled"),
            "favorites toggle must be disabled while searching"
        );
        assert!(
            rt.find(&format!(
                "model-{}",
                json!({ "providerID": "openai", "id": "gpt-5" })
            ))
            .is_some(),
            "searching by provider_id/model_id must match the model"
        );
        assert!(
            rt.find(&format!(
                "model-{}",
                json!({ "providerID": "anthropic", "id": "claude-sonnet" })
            ))
            .is_none(),
            "non-matching model should be filtered out"
        );

        // Unavailable current model shows modelSelector.unavailableModel and friendly provider name.
        rt.update(|s, _| {
            if let Some(a) = s.agent.as_mut() {
                a.picker = false;
                a.current = Some(json!({ "providerID": "openai", "id": "retired-1" }));
            }
        });
        rt.frame(0.02);
        let unavailable_name = catalogue::format(
            "en",
            "modelSelector.unavailableModel",
            &[("model", "retired-1")],
        );
        let unavailable_aria = catalogue::format(
            "en",
            "modelSelector.trigger.ariaLabel",
            &[
                ("model", unavailable_name.as_str()),
                ("provider", "OpenAI"),
                ("id", "openai/retired-1"),
            ],
        );
        assert_eq!(
            node(&rt.accessibility_json(), "composer-model-selector").unwrap()["name"],
            unavailable_aria
        );
    });
}

#[test]
fn desktop_send_focuses_conversation_stream_and_type_to_focus_resumes_composer() {
    let (mut rt, rx) = chat_runtime_with_backend("http://127.0.0.1:9/", (1280.0, 800.0));
    rt.update(|s, _| {
        for i in 0..40 {
            s.messages.push(
                Message {
                    completed: true,
                    id: format!("m-{i}"),
                    role: if i % 2 == 0 { "user" } else { "assistant" }.into(),
                    body: format!(
                        "Paragraph {i} with enough content to overflow the conversation viewport.\nSecond line of paragraph {i}.\nThird line of paragraph {i}."
                    ),
                    usage: None,
                    parts: vec![],
                }
                .into(),
            );
        }
    });
    for _ in 0..16 {
        rt.frame(0.02);
    }

    // Focus composer, type a prompt, and send on desktop.
    rt.update(|s, tx| {
        tx.focus("composer", false);
        s.draft = TextEdit::new("Hello transcript");
    });
    rt.frame(0.02);
    press_key(&mut rt, Key::Enter, Mods::default());
    assert!(rx.try_recv().is_ok());

    // Post-send focus lands on the conversation stream ("history"), not the composer.
    assert_eq!(focused_key(&mut rt).as_deref(), Some("history"));
    assert!(!rt.state.draft.focused);

    // Reading keys (Up, Down, PageUp, PageDown, Space) actually scroll "history" and never type into draft.
    let from_bottom = |rt: &mut Runtime<State>| {
        let (_, offset, max) = rt.state.transcript_display.reading_mut().scroll_snapshot();
        max - offset
    };
    let (_, at_bottom_offset, at_bottom_max) =
        rt.state.transcript_display.reading_mut().scroll_snapshot();
    assert!(
        at_bottom_max > 100.0 && at_bottom_offset > 0.0,
        "transcript must overflow and start scrolled near bottom: offset={at_bottom_offset} max={at_bottom_max}"
    );
    let at_bottom_gap = at_bottom_max - at_bottom_offset;
    press_key(&mut rt, Key::PageUp, Mods::default());
    for _ in 0..16 {
        rt.frame(0.02);
    }
    let after_page_up = from_bottom(&mut rt);
    assert!(
        after_page_up > at_bottom_gap + 10.0,
        "PageUp must scroll history up (before={at_bottom_gap}, after={after_page_up})"
    );
    press_key(&mut rt, Key::Up, Mods::default());
    rt.frame(0.02);
    let after_up = from_bottom(&mut rt);
    assert!(
        after_up > after_page_up,
        "Up must scroll history up (before={after_page_up}, after={after_up})"
    );
    press_key(&mut rt, Key::Down, Mods::default());
    rt.frame(0.02);
    let after_down = from_bottom(&mut rt);
    assert!(
        after_down < after_up,
        "Down must scroll history down (before={after_up}, after={after_down})"
    );
    press_key(&mut rt, Key::Text(" ".into()), Mods::default());
    rt.frame(0.02);
    let after_space = from_bottom(&mut rt);
    assert!(
        after_space < after_down,
        "Space must page history down (before={after_down}, after={after_space})"
    );
    press_key(&mut rt, Key::PageDown, Mods::default());
    rt.frame(0.02);
    assert_eq!(focused_key(&mut rt).as_deref(), Some("history"));
    assert!(rt.state.draft.text.is_empty());

    // Open transient menu/popover blocks type-to-focus even when focus is on "history".
    rt.update(|s, _| {
        s.shell.header_menu_open = true;
    });
    rt.frame(0.02);
    press_key(&mut rt, Key::Text("q".into()), Mods::default());
    assert!(rt.state.draft.text.is_empty());
    rt.update(|s, _| {
        s.shell.header_menu_open = false;
    });
    rt.frame(0.02);

    // Modified keys (Ctrl+C) keep their keys and do not resume composer.
    press_key(
        &mut rt,
        Key::Text("c".into()),
        Mods {
            ctrl: true,
            ..Mods::default()
        },
    );
    assert_eq!(focused_key(&mut rt).as_deref(), Some("history"));
    assert!(rt.state.draft.text.is_empty());

    // Typing a printable character on "history" resumes the composer with that character.
    press_key(&mut rt, Key::Text("h".into()), Mods::default());
    assert_eq!(rt.state.draft.text, "h");
    assert!(rt.state.draft.focused);
    assert_eq!(focused_key(&mut rt).as_deref(), Some("input"));

    // Pressing "!" from "history" when the draft is empty enters shell mode without inserting "!".
    rt.update(|s, tx| {
        s.draft.clear();
        s.draft.focused = false;
        tx.focus("history", false);
    });
    rt.frame(0.02);
    press_key(&mut rt, Key::Text("!".into()), Mods::default());
    assert!(rt.state.composer.shell_mode);
    assert!(rt.state.draft.text.is_empty());
    assert_eq!(focused_key(&mut rt).as_deref(), Some("input"));

    // Focused interactive controls (buttons/selectors) keep their keys.
    rt.update(|s, tx| {
        s.composer.shell_mode = false;
        s.draft.clear();
        s.draft.focused = false;
        tx.focus("composer-more:trigger", true);
    });
    rt.frame(0.02);
    press_key(&mut rt, Key::Text("x".into()), Mods::default());
    assert!(rt.state.draft.text.is_empty());
    assert_eq!(
        focused_key(&mut rt).as_deref(),
        Some("composer-more:trigger")
    );

    // Plain-key shortcut keeps its key rather than becoming draft text.
    rt.update(|s, tx| {
        crate::settings::fixture_settings(
            s,
            json!({
                "hotkeyOverrides": {
                    "open-command-palette": [{ "key": "k" }]
                }
            }),
        );
        tx.focus("history", false);
    });
    rt.frame(0.02);
    press_key(&mut rt, Key::Text("k".into()), Mods::default());
    assert!(rt.state.draft.text.is_empty());
    assert!(crate::shell::command_palette::is_open(&rt.state));
    press_key(&mut rt, Key::Escape, Mods::default());
    assert!(!crate::shell::command_palette::is_open(&rt.state));

    // Touch-only devices neither run type-to-focus nor move focus to "history" on send.
    let (mut touch_rt, touch_rx) =
        chat_runtime_with_backend("http://127.0.0.1:9/", (1280.0, 800.0));
    touch_rt.update(|s, tx| {
        s.shell.touch_override = true;
        tx.focus("history", false);
    });
    touch_rt.frame(0.02);
    press_key(&mut touch_rt, Key::Text("z".into()), Mods::default());
    assert!(touch_rt.state.draft.text.is_empty());

    touch_rt.update(|s, tx| {
        tx.focus("composer", false);
        s.draft = TextEdit::new("Touch prompt");
        send(s, tx, false);
    });
    touch_rt.frame(0.02);
    assert!(touch_rx.try_recv().is_ok());
    assert_ne!(
        focused_key(&mut touch_rt).as_deref(),
        Some("history"),
        "touch-only send must not move focus to conversation stream"
    );
}

#[test]
fn btw_wrap_after_a_deep_heading_only_toggles_the_second_code_block() {
    let (mut rt, _rx) = chat_runtime_with_backend("http://127.0.0.1:9/", (1280.0, 1200.0));
    rt.update(|s, tx| {
        assert!(btw::launch(s, "", tx));
        s.composer.aside.answer = format!(
            "```text\nshort\n```\n\n##### Suite\n\n```text\n{}\n```",
            "long line ".repeat(20)
        );
    });
    rt.frame(0.02);
    rt.frame(0.02);
    let wraps = |rt: &Runtime<State>| {
        let mut buttons: Vec<_> = rt
            .elements()
            .into_iter()
            .filter(|el| {
                !el.exiting
                    && el.key.as_deref().is_some_and(|key| {
                        key.starts_with("composer-btw-code-") && key.ends_with("-wrap")
                    })
            })
            .collect();
        buttons.sort_by(|a, b| a.rect[1].total_cmp(&b.rect[1]));
        assert_eq!(buttons.len(), 2);
        buttons
    };
    let before = rect(&rt, "composer-btw-answer")[3];
    let [x, y, w, h] = wraps(&rt)[1].rect;
    rt.pointer_down(x + w / 2.0, y + h / 2.0);
    rt.pointer_up(x + w / 2.0, y + h / 2.0);
    rt.frame(0.02);
    rt.frame(0.02);
    let buttons = wraps(&rt);
    assert_eq!(
        [buttons[0].label.as_deref(), buttons[1].label.as_deref()],
        [
            Some(t("markdown.codeBlock.wrap.disable")),
            Some(t("markdown.codeBlock.wrap.enable")),
        ]
    );
    assert!(rect(&rt, "composer-btw-answer")[3] < before);
}

#[test]
fn consumed_input_pasted_compact_uses_custom_command_after_builtin() {
    let (posted, compact) = std::sync::mpsc::channel();
    let mock = spawn_mock(4, move |request, body| {
        let location = json!({"directory":"/repo"});
        if request.starts_with("GET /workspaces/ws_1/instance/api/session/ses_1 ") {
            let session = json!({"id":"ses_1","location":location});
            return (200, json!({"data":session}).to_string());
        }
        if request.starts_with("GET /workspaces/ws_1/instance/api/command?") {
            let catalogue = json!({"location":location,"data":[{"name":"compact"}]});
            return (200, catalogue.to_string());
        }
        if request.starts_with("POST /workspaces/ws_1/instance/api/session/ses_1/compact ") {
            posted.send(body.to_owned()).unwrap();
            return (200, "{}".into());
        }
        (404, "{}".into())
    });
    let (mut rt, rx) = chat_runtime_with_backend(&mock.base, (960.0, 640.0));
    click(&mut rt, "composer");
    rt.paste("/compact");
    wait_until(&mut rt, |s| s.composer.picker.commands_settled());
    assert_eq!(
        rt.state.composer.picker.selected_command("/compact "),
        Some(("compact", ""))
    );
    press_key(&mut rt, Key::Enter, Mods::default());
    assert_eq!(rt.state.draft.text, "/compact ");
    press_key(&mut rt, Key::Enter, Mods::default());
    wait_until(&mut rt, |s| !s.composer.builtin_slash.pending());
    assert_eq!(compact.try_recv().expect("built-in compact POST"), "{}");
    assert!(rt.state.composer.builtin_slash.notice.is_none());
    assert!(rx.is_empty());
    assert!(rt.state.composer.recall.is_none());
    assert!(rt.state.draft.text.is_empty());

    click(&mut rt, "composer");
    rt.paste("/compact ");
    rt.frame(0.02);
    assert_eq!(rt.state.draft.text, "/compact ");
    assert!(!rt.state.composer.picker.open());
    assert!(super::can_send(&rt.state));
    press_key(&mut rt, Key::Enter, Mods::default());
    wait_until(&mut rt, |s| {
        !rx.is_empty()
            || s.composer.builtin_slash.pending()
            || s.composer.builtin_slash.notice.is_some()
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Command::Slash { name, text, .. }) if name == "compact" && text.is_empty()
    ));
}
