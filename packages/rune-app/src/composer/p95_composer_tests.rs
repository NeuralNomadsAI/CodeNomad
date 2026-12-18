use super::{btw, can_send, send, slash_builtin, speech};
use crate::{Message, Phase, State, strings::t, transport::Command};
use codenomad_client::{
    btw::BTW_INSTRUCTIONS, prompt_catalogue::Named, settings::speech::parse_speech_capabilities,
};
use rune::{Env, Key, KeyEvent, Mods, Runtime, edit::TextEdit};
use rune_theme_codenomad::catalogue;
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::{Arc, Mutex},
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

fn press_key(rt: &mut Runtime<State>, key: Key) {
    let event = KeyEvent {
        key,
        mods: Mods::default(),
    };
    rt.key(event.clone());
    rt.key_up(event);
    rt.frame(0.02);
}

fn wait_until(rt: &mut Runtime<State>, mut pred: impl FnMut(&State) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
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
    seen: Arc<Mutex<Vec<(String, String)>>>,
    _handle: thread::JoinHandle<()>,
}

fn spawn_mock(
    max_requests: usize,
    handler: impl Fn(&str, &str) -> (u16, String) + Send + 'static,
) -> MockServer {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen_c = Arc::clone(&seen);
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
            seen_c
                .lock()
                .unwrap()
                .push((req_line.clone(), body.clone()));
            let (status, resp_body) = handler(&req_line, &body);
            let reason = match status {
                200 => "OK",
                204 => "No Content",
                404 => "Not Found",
                _ => "Internal Server Error",
            };
            let resp = if status == 204 {
                format!("HTTP/1.1 204 {reason}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            } else {
                format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp_body}",
                    resp_body.len()
                )
            };
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.flush();
        }
    });
    MockServer {
        base: format!("http://{addr}/"),
        seen,
        _handle: handle,
    }
}

fn bound_runtime(
    base: &str,
    size: (f32, f32),
) -> (Runtime<State>, codenomad_client::Receiver<Command>) {
    let (sender, receiver) = codenomad_client::bounded(8);
    let mut s = crate::init();
    s.phase = Phase::Ready;
    s.commands = Some(sender);
    let mut backend = crate::backend::Backend::unauthenticated(base).unwrap();
    backend.workspace = "ws_1".into();
    backend.session = "ses_1".into();
    s.composer.picker.bind(backend);
    s.composer.picker.set_attachments_supported(true);
    let mut rt = Runtime::new(s, crate::view, size, Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    rt.frame(0.0);
    (rt, receiver)
}

#[test]
fn btw_parser_and_end_to_end_generation_markdown_copy_escape_and_fencing() {
    assert_eq!(btw::parse_btw("/btw"), Some(""));
    assert_eq!(btw::parse_btw("  /btw   "), Some(""));
    assert_eq!(btw::parse_btw("/btw why\nnow"), Some("why\nnow"));
    assert_eq!(btw::parse_btw("/btwx hello"), None);
    assert_eq!(btw::parse_btw("hello /btw"), None);

    let mock = spawn_mock(4, |req, body| {
        if req.contains("/api/speech/capabilities") {
            return (404, "{}".into());
        }
        if req.starts_with("POST /workspaces/ws_1/instance/api/session/ses_1/generate ") {
            let v: Value = serde_json::from_str(body).unwrap();
            let prompt = v["prompt"].as_str().unwrap_or("");
            if prompt.contains("empty-case") {
                return (200, json!({"text": "   "}).to_string());
            }
            if prompt.contains("fail-case") {
                return (500, json!({"error": "boom"}).to_string());
            }
            return (
                200,
                json!({"data": {"text": "Answer with **bold** and `code`."}}).to_string(),
            );
        }
        (404, "{}".into())
    });

    let (mut rt, rx) = bound_runtime(&mock.base, (1280.0, 800.0));
    rt.update(|s, tx| {
        s.draft = TextEdit::new("/btw What does this module do?");
        assert!(can_send(s));
        send(s, tx, false);
    });
    rt.frame(0.02);

    // Must not pollute the main transcript or send a regular prompt.
    assert!(rt.state.messages.is_empty());
    assert!(rx.try_recv().is_err());
    assert!(rt.state.draft.text.is_empty());
    assert!(rt.state.composer.aside.open);

    wait_until(&mut rt, |s| !s.composer.aside.pending());
    rt.frame(0.02);

    assert_eq!(
        rt.state.composer.aside.answer,
        "Answer with **bold** and `code`."
    );
    assert!(rt.find("composer-btw-window").is_some());
    assert!(rt.find("composer-btw-answer").is_some());
    assert!(rt.find("composer-btw-copy").is_some());

    // Copy updates button label to Copied.
    click(&mut rt, "composer-btw-copy");
    let tree = rt.accessibility_json();
    let copy_node = node(&tree, "composer-btw-copy").expect("copy button");
    assert_eq!(copy_node["name"], t("promptInput.btw.copied"));

    // Escape closes the aside window and restores focus to composer.
    rt.update(|_, tx| tx.focus("composer-btw-question", true));
    rt.frame(0.0);
    press_key(&mut rt, Key::Escape);
    assert!(!rt.state.composer.aside.open);
    assert!(rt.find("composer-btw-window").is_none());

    // Bare /btw reopens without another model request.
    let before = mock.seen.lock().unwrap().len();
    rt.update(|s, tx| {
        s.draft = TextEdit::new("/btw");
        send(s, tx, false);
    });
    rt.frame(0.02);
    assert!(rt.state.composer.aside.open);
    assert!(!rt.state.composer.aside.pending());
    assert_eq!(mock.seen.lock().unwrap().len(), before);

    // Empty model response reports promptInput.btw.empty.
    rt.update(|s, tx| {
        s.draft = TextEdit::new("/btw empty-case");
        send(s, tx, false);
    });
    wait_until(&mut rt, |s| !s.composer.aside.pending());
    rt.frame(0.02);
    assert_eq!(
        rt.state.composer.aside.error_key(),
        Some("promptInput.btw.empty")
    );
    assert!(rt.find("composer-btw-error").is_some());

    // Server error reports promptInput.btw.failed.
    rt.update(|s, tx| {
        s.draft = TextEdit::new("/btw fail-case");
        send(s, tx, false);
    });
    wait_until(&mut rt, |s| !s.composer.aside.pending());
    rt.frame(0.02);
    assert_eq!(
        rt.state.composer.aside.error_key(),
        Some("promptInput.btw.failed")
    );

    // Session switch closes and resets /btw state.
    rt.update(|s, _| {
        let mut next = crate::backend::Backend::unauthenticated(&mock.base).unwrap();
        next.workspace = "ws_1".into();
        next.session = "ses_2".into();
        s.composer.picker.bind(next);
    });
    rt.frame(0.02);
    assert!(!rt.state.composer.aside.open);
    assert!(rt.state.composer.aside.answer.is_empty());
    assert!(rt.state.composer.aside.error_key().is_none());

    // Verify wire request included the native BTW_INSTRUCTIONS prefix.
    let reqs = mock.seen.lock().unwrap();
    let gen_req = reqs
        .iter()
        .find(|(line, _)| line.contains("/generate "))
        .expect("generate request");
    let payload: Value = serde_json::from_str(&gen_req.1).unwrap();
    assert_eq!(
        payload["prompt"],
        format!("{BTW_INSTRUCTIONS}\n\nWhat does this module do?")
    );
}

#[test]
fn voice_button_fits_four_selectors_on_desktop_and_mobile_and_reflects_real_capabilities() {
    // Keep microphone availability hermetically unavailable across both sections so
    // parallel dictation tests cannot flip `unavailable_reason` mid-assertion.
    let _mic_guard = crate::platform::speech::capture::mock_capture(false, None);
    for size in [(1600.0, 900.0), (1280.0, 800.0), (411.0, 914.0)] {
        let (mut rt, _rx) = bound_runtime("http://127.0.0.1:9/", size);
        rt.update(|s, _| {
            let mut backend =
                crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
            backend.workspace = "ws_1".into();
            backend.session = "ses_1".into();
            let mut agent = crate::agent::Ui::new(crate::agent::start(backend, Arc::new(|| {})));
            agent.known = true;
            agent.online = true;
            agent.fixture_ready();
            agent.current_agent = Some("build".into());
            agent.agents = vec![Named {
                id: "build".into(),
                name: "Build".into(),
                description: "Default coding agent".into(),
                primary: true,
                model: None,
            }];
            agent.current =
                Some(json!({"id": "claude-opus", "providerID": "anthropic", "variant": "high"}));
            agent.models = vec![crate::agent_api::Model {
                reference: json!({"id": "claude-opus", "providerID": "anthropic", "variant": "high"}),
                label: "anthropic · Claude Opus · high".into(),
                included: false,
                limit: None,
            }];
            s.agent = Some(agent);
            s.composer.voice.fixture_capabilities(
                parse_speech_capabilities(&json!({
                    "available": true,
                    "configured": true,
                    "provider": "openai",
                    "supportsStt": true,
                    "supportsTts": true,
                    "sttConfigured": true,
                    "ttsConfigured": true,
                    "supportsStreamingTts": true,
                    "supportsSeparateProviders": true,
                    "separateProviders": false
                }))
                .expect("parsed speech capabilities"),
            );
        });
        rt.frame(0.02);

        // SH20: when dictation mode is inactive, the footer hides the microphone button (matching Solid).
        assert!(
            rt.find("composer-voice").is_none(),
            "SH20 voice button must stay hidden in composer footer when dictation mode is inactive at {size:?}"
        );

        // When dictation mode IS active, all controls still fit on one row without overflow.
        rt.update(|s, _| s.composer.voice.mode = speech::Mode::Dictation);
        rt.frame(0.02);

        let footer = rect(&rt, "composer-footer");
        let agent = rect(&rt, "composer-agent-selector");
        let model = rect(&rt, "composer-model-selector");
        let thinking = rect(&rt, "composer-thinking-selector");
        let voice = rect(&rt, "composer-voice");
        let more = rect(&rt, "composer-more:trigger");
        let stop = rect(&rt, "composer-stop");
        let send_r = rect(&rt, "send");

        assert!(
            agent[0] < model[0]
                && model[0] < thinking[0]
                && thinking[0] + thinking[2] <= voice[0] + 1.5
                && voice[0] + voice[2] <= more[0] + 1.5
                && more[0] + more[2] <= stop[0] + 1.5
                && stop[0] + stop[2] <= send_r[0] + 1.5
                && send_r[0] + send_r[2] <= footer[0] + footer[2] + 1.0,
            "footer controls must fit on one row without overflow at {size:?}: footer={footer:?}, agent={agent:?}, model={model:?}, thinking={thinking:?}, voice={voice:?}, more={more:?}, stop={stop:?}, send={send_r:?}"
        );
        assert!(
            voice[2] >= 26.0 && voice[3] >= 26.0,
            "voice button size at {size:?}: {voice:?}"
        );
    }

    // Real HTTP capabilities read transitions to honest device-unavailable state when no mic exists.
    let mock = spawn_mock(4, |req, _| {
        if req.contains("/api/speech/capabilities") {
            return (
                200,
                json!({
                    "available": true,
                    "configured": true,
                    "provider": "openai",
                    "supportsStt": true,
                    "supportsTts": true,
                    "sttConfigured": true,
                    "ttsConfigured": true,
                    "supportsStreamingTts": true,
                    "supportsSeparateProviders": true,
                    "separateProviders": false
                })
                .to_string(),
            );
        }
        (404, "{}".into())
    });
    let (mut rt, _rx) = bound_runtime(&mock.base, (1280.0, 800.0));
    wait_until(&mut rt, |s| {
        speech::unavailable_reason_key(s) == "voice.command.device"
    });
    rt.update(|s, _| s.composer.voice.mode = speech::Mode::Dictation);
    rt.frame(0.02);

    let tree = rt.accessibility_json();
    let voice_node = node(&tree, "composer-voice").expect("voice node");
    assert_eq!(voice_node["role"], "button");
    assert!(has_state(voice_node, "disabled"));
    let expected_help = catalogue::format(
        crate::strings::locale(),
        "voice.command.unavailable",
        &[
            ("action", t("promptInput.voiceInput.dictate")),
            ("reason", t("voice.command.device")),
        ],
    );
    assert_eq!(
        help(&rt, "composer-voice").as_deref(),
        Some(expected_help.as_str())
    );

    // Shell mode reports composerUnavailable honestly.
    rt.update(|s, _| s.composer.shell_mode = true);
    rt.frame(0.02);
    assert_eq!(
        speech::unavailable_reason_key(&rt.state),
        "voice.command.composerUnavailable"
    );
}

#[test]
fn review_actions_slash_compact_rejects_303() {
    use crate::files::test_http::{Http, wait};
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut s = crate::init();
        s.phase = Phase::Ready;
        s.composer.picker.bind(http.backend.clone());
        s.draft = TextEdit::new("/compact");
        let (wake, settled) = codenomad_client::bounded(1);
        s.wake = Arc::new(move || {
            let _ = wake.try_send(());
        });
        let mut rt = Runtime::new(s, |_, _| rune::el(), (800., 600.), Env::new(false, 1.));
        rt.update(|s, tx| send(s, tx, false));
        assert!(rt.state.composer.builtin_slash.pending());
        let compact = http.accept().await;
        assert!(
            compact
                .header
                .starts_with("POST /workspaces/owned/instance/api/session/session/compact ")
        );
        assert_eq!(compact.body, json!({}));
        compact
            .send(
                "HTTP/1.1 303 See Other\r\nLocation: /redirected\r\nContent-Type: application/json\r\n\
                 Content-Length: 2\r\nConnection: close\r\n\r\n",
                b"{}",
            )
            .await;
        wait(settled.recv()).await.unwrap();
        rt.update_if(slash_builtin::poll);
        assert!(!rt.state.composer.builtin_slash.pending());
        assert!(
            rt.state.composer.builtin_slash.notice.is_some(),
            "/compact accepted HTTP 303 as success"
        );
    });
}

#[test]
fn native_slash_commands_autocomplete_and_execute_compact_undo_redo_with_guards() {
    let mock = spawn_mock(8, |req, body| {
        if req.contains("/api/speech/capabilities") {
            return (404, "{}".into());
        }
        if req.starts_with("POST /workspaces/ws_1/instance/api/session/ses_1/compact ") {
            return (200, "{}".into());
        }
        if req.starts_with("GET /workspaces/ws_1/instance/api/session/ses_1 ") {
            return (
                200,
                json!({"data": {"id": "ses_1", "revert": null}}).to_string(),
            );
        }
        if req.starts_with("POST /workspaces/ws_1/instance/api/session/ses_1/revert/stage ") {
            let v: Value = serde_json::from_str(body).unwrap();
            return (
                200,
                json!({"data": {"messageID": v["messageID"]}}).to_string(),
            );
        }
        if req.starts_with("DELETE /workspaces/ws_1/instance/api/session/ses_1/revert ") {
            return (204, String::new());
        }
        (404, "{}".into())
    });

    let (mut rt, _rx) = bound_runtime(&mock.base, (1280.0, 800.0));

    // Slash picker exposes btw, compact, undo, redo without duplicating server entries.
    let (mut dedup_rt, _) = bound_runtime("http://127.0.0.1:9/", (1280.0, 800.0));
    dedup_rt.update(|s, _| {
        s.composer.picker.add_test_command("compact");
        s.composer.picker.add_test_command("review");
    });
    dedup_rt.update(|s, tx| {
        s.draft = TextEdit::new("/");
        super::view::changed(s, tx);
    });
    dedup_rt.frame(0.02);
    let labels: Vec<String> = dedup_rt
        .state
        .composer
        .picker
        .entries
        .iter()
        .map(|item| item.label().to_owned())
        .collect();
    assert_eq!(labels, vec!["btw", "review", "compact", "undo", "redo"]);

    // While session is Streaming, /compact, /undo, /redo are guarded off.
    rt.update(|s, _| {
        s.composer.picker.reset();
        s.phase = Phase::Streaming;
        s.draft = TextEdit::new("/compact");
    });
    assert!(!can_send(&rt.state));

    // Ready session executes /compact against POST .../compact.
    rt.update(|s, tx| {
        s.phase = Phase::Ready;
        s.draft = TextEdit::new("/compact");
        assert!(can_send(s));
        send(s, tx, false);
    });
    wait_until(&mut rt, |s| !s.composer.builtin_slash.pending());
    rt.frame(0.02);
    assert!(rt.state.composer.builtin_slash.notice.is_none());

    // /undo stages revert on the last user message and restores its text into the draft.
    rt.update(|s, tx| {
        s.messages.push(
            Message {
                completed: true,
                id: "msg_u1".into(),
                role: "user".into(),
                body: "Restore this prompt".into(),
                usage: None,
                parts: vec![],
            }
            .into(),
        );
        s.draft = TextEdit::new("/undo");
        assert!(can_send(s));
        send(s, tx, false);
    });
    wait_until(&mut rt, |s| !s.composer.builtin_slash.pending());
    rt.frame(0.02);
    assert_eq!(rt.state.draft.text, "Restore this prompt");
    assert!(rt.state.composer.builtin_slash.notice.is_none());

    // /redo with no staged revert (mock returns revert: null) reports localized failure notice.
    rt.update(|s, tx| {
        s.draft = TextEdit::new("/redo");
        send(s, tx, false);
    });
    wait_until(&mut rt, |s| !s.composer.builtin_slash.pending());
    rt.frame(0.02);
    assert_eq!(
        rt.state.composer.builtin_slash.notice.as_deref(),
        Some(t("commands.redoLastMessage.failed.message"))
    );
    assert!(rt.find("composer-slash-notice").is_some());

    // /redo succeeds against a session with a staged revert boundary.
    let redo_mock = spawn_mock(4, |req, _| {
        if req.contains("/api/speech/capabilities") {
            return (404, "{}".into());
        }
        if req.starts_with("GET /workspaces/ws_1/instance/api/session/ses_1 ") {
            return (
                200,
                json!({"data": {"id": "ses_1", "revert": {"messageID": "msg_u1"}}}).to_string(),
            );
        }
        if req.starts_with("DELETE /workspaces/ws_1/instance/api/session/ses_1/revert ") {
            return (204, String::new());
        }
        (404, "{}".into())
    });
    let (mut redo_rt, _) = bound_runtime(&redo_mock.base, (1280.0, 800.0));
    redo_rt.update(|s, tx| {
        s.draft = TextEdit::new("/redo");
        assert!(slash_builtin::can_run(s));
        send(s, tx, false);
    });
    wait_until(&mut redo_rt, |s| !s.composer.builtin_slash.pending());
    redo_rt.frame(0.02);
    assert!(redo_rt.state.composer.builtin_slash.notice.is_none());
    assert!(redo_mock.seen.lock().unwrap().iter().any(|(line, _)| {
        line.starts_with("DELETE /workspaces/ws_1/instance/api/session/ses_1/revert ")
    }));
}

#[test]
fn builtin_slash_guards_send_and_scopes_sync_errors() {
    // 1. Submitting /compact while streaming is a clean no-op (no spurious error notice).
    let (mut rt, _) = bound_runtime("http://127.0.0.1:9/", (1280.0, 800.0));
    rt.update(|s, tx| {
        s.phase = Phase::Streaming;
        s.draft = TextEdit::new("/compact");
        send(s, tx, false);
    });
    assert!(
        rt.state.composer.builtin_slash.notice.is_none(),
        "Enter on /compact while streaming must not show a spurious error notice"
    );

    // 2. Synchronous /undo error (no user messages) clears on draft edit and does not leak across sessions.
    rt.update(|s, tx| {
        s.phase = Phase::Ready;
        s.messages.clear();
        s.draft = TextEdit::new("/undo");
        send(s, tx, false);
    });
    assert!(
        rt.state.composer.builtin_slash.notice.is_some(),
        "synchronous /undo failure must show error notice"
    );
    rt.update(|s, tx| {
        s.draft = TextEdit::new("hello");
        super::view::changed(s, tx);
    });
    assert!(
        rt.state.composer.builtin_slash.notice.is_none(),
        "editing composer draft must clear builtin slash notice"
    );

    // Trigger synchronous /undo error again, then enter shell mode -> notice must clear.
    rt.update(|s, tx| {
        s.draft = TextEdit::new("/undo");
        send(s, tx, false);
    });
    assert!(rt.state.composer.builtin_slash.notice.is_some());
    rt.update(|s, tx| {
        s.draft.clear();
        super::view::enter_shell_mode(s, tx);
    });
    assert!(
        rt.state.composer.builtin_slash.notice.is_none(),
        "entering shell mode must clear builtin slash notice"
    );

    // Same when entering shell mode via typing `!` on an empty draft.
    rt.update(|s, tx| {
        s.composer.exit_shell_mode();
        s.draft = TextEdit::new("/undo");
        send(s, tx, false);
    });
    assert!(rt.state.composer.builtin_slash.notice.is_some());
    rt.update(|s, _| {
        s.draft.clear();
    });
    rt.frame(0.02);
    rt.update(|_, tx| tx.focus("composer", false));
    rt.frame(0.02);
    rt.key(rune::KeyEvent {
        key: rune::Key::Text("!".into()),
        mods: rune::Mods::default(),
    });
    rt.frame(0.02);
    assert!(rt.state.composer.shell_mode);
    assert!(
        rt.state.composer.builtin_slash.notice.is_none(),
        "typing ! to enter shell mode must clear builtin slash notice"
    );

    // Trigger synchronous /undo error again, then switch sessions without editing.
    rt.update(|s, tx| {
        s.composer.exit_shell_mode();
        s.draft = TextEdit::new("/undo");
        send(s, tx, false);
    });
    assert!(rt.state.composer.builtin_slash.notice.is_some());
    rt.update(|s, _| {
        let mut other = s.composer.picker.backend().unwrap().clone();
        other.session = "ses_2".into();
        s.composer.picker.bind(other);
    });
    rt.frame(0.02);
    assert!(
        rt.state.composer.builtin_slash.notice.is_none(),
        "switching conversations must clear a synchronous builtin slash error notice"
    );
}

#[test]
fn builtin_undo_prefill_preserves_recall_attachments_and_busy_device() {
    let run_undo = |setup_while_inflight: fn(&mut crate::State, &mut rune::Tx)| {
        let gate = Arc::new(Mutex::new(false));
        let gate_c = Arc::clone(&gate);
        let mock = spawn_mock(4, move |req, _| {
            if req.contains("/api/speech/capabilities") {
                return (404, "{}".into());
            }
            if req.starts_with("GET /workspaces/ws_1/instance/api/session/ses_1 ") {
                let start = Instant::now();
                while !*gate_c.lock().unwrap() && start.elapsed() < Duration::from_secs(3) {
                    thread::sleep(Duration::from_millis(10));
                }
                return (
                    200,
                    json!({"data": {"id": "ses_1", "revert": null}}).to_string(),
                );
            }
            if req.starts_with("POST /workspaces/ws_1/instance/api/session/ses_1/revert/stage ") {
                return (200, json!({"data": {"messageID": "msg_u1"}}).to_string());
            }
            (404, "{}".into())
        });
        let (mut rt, _) = bound_runtime(&mock.base, (1280.0, 800.0));
        rt.update(|s, tx| {
            s.messages.push(
                Message {
                    completed: true,
                    id: "msg_u1".into(),
                    role: "user".into(),
                    body: "Undone prompt".into(),
                    usage: None,
                    parts: vec![],
                }
                .into(),
            );
            s.draft = TextEdit::new("/undo");
            send(s, tx, false);
        });
        assert!(rt.state.composer.builtin_slash.pending());
        rt.update(setup_while_inflight);
        *gate.lock().unwrap() = true;
        wait_until(&mut rt, |s| !s.composer.builtin_slash.pending());
        rt.frame(0.02);
        rt
    };

    // 1. Active recall stash: /undo must skip prefill and keep the stashed draft + attachments.
    let rt_recall = run_undo(|s, tx| {
        s.draft = TextEdit::new("stashed draft");
        s.composer
            .draft
            .attach(super::draft::Attachment::Path("src/lib.rs".into()));
        assert!(super::recall::fixture_record(
            s,
            String::new(),
            true,
            crate::workspace::memory_budget::Limits::DEFAULT,
        ));
        assert!(super::recall::step(s, true, true, tx));
        assert!(s.draft.text.is_empty());
        assert!(s.composer.recall.is_some());
    });
    assert_eq!(rt_recall.state.draft.text, "");
    let stashed = rt_recall
        .state
        .composer
        .recall
        .as_ref()
        .expect("recall stash must remain intact when /undo settles");
    assert_eq!(stashed.edit().text, "stashed draft");
    assert_eq!(stashed.draft().attachments.len(), 1);

    // 2. Attached files on empty text: /undo must skip prefill.
    let rt_att = run_undo(|s, _| {
        s.composer
            .draft
            .attach(super::draft::Attachment::Path("README.md".into()));
    });
    assert_eq!(rt_att.state.draft.text, "");
    assert_eq!(rt_att.state.composer.draft.attachments.len(), 1);

    // 3. Busy device picker: /undo must skip prefill.
    let rt_busy = run_undo(|s, _| {
        s.composer.device.choosing = true;
    });
    assert_eq!(rt_busy.state.draft.text, "");
}

#[test]
fn builtin_redo_clears_undo_prefill_unless_user_edited() {
    let staged = Arc::new(Mutex::new(false));
    let staged_c = Arc::clone(&staged);
    let mock = spawn_mock(12, move |req, _| {
        if req.contains("/api/speech/capabilities") {
            return (404, "{}".into());
        }
        if req.starts_with("GET /workspaces/ws_1/instance/api/session/ses_1 ") {
            let revert = if *staged_c.lock().unwrap() {
                json!({"messageID": "msg_u1"})
            } else {
                json!(null)
            };
            return (
                200,
                json!({"data": {"id": "ses_1", "revert": revert}}).to_string(),
            );
        }
        if req.starts_with("POST /workspaces/ws_1/instance/api/session/ses_1/revert/stage ") {
            *staged_c.lock().unwrap() = true;
            return (200, json!({"data": {"messageID": "msg_u1"}}).to_string());
        }
        if req.starts_with("DELETE /workspaces/ws_1/instance/api/session/ses_1/revert ") {
            *staged_c.lock().unwrap() = false;
            return (204, String::new());
        }
        (404, "{}".into())
    });

    let (mut rt, _) = bound_runtime(&mock.base, (1280.0, 800.0));
    rt.update(|s, tx| {
        s.messages.push(
            Message {
                completed: true,
                id: "msg_u1".into(),
                role: "user".into(),
                body: "Undone prompt".into(),
                usage: None,
                parts: vec![],
            }
            .into(),
        );
        s.draft = TextEdit::new("/undo");
        send(s, tx, false);
    });
    wait_until(&mut rt, |s| !s.composer.builtin_slash.pending());
    rt.frame(0.02);
    assert_eq!(rt.state.draft.text, "Undone prompt");
    assert!(!rt.state.composer.draft_was_empty.get());

    // Direct /redo clears the untouched undo prefill.
    rt.update(|s, tx| {
        assert!(super::slash_builtin::execute(
            s,
            super::slash_builtin::BuiltinKind::Redo,
            tx
        ));
    });
    wait_until(&mut rt, |s| !s.composer.builtin_slash.pending());
    rt.frame(0.02);
    assert_eq!(rt.state.draft.text, "");
    assert!(rt.state.composer.draft_was_empty.get());

    // After a second /undo, user edits to the prefilled draft must be preserved by /redo.
    rt.update(|s, tx| {
        s.draft = TextEdit::new("/undo");
        send(s, tx, false);
    });
    wait_until(&mut rt, |s| !s.composer.builtin_slash.pending());
    rt.frame(0.02);
    assert_eq!(rt.state.draft.text, "Undone prompt");

    rt.update(|s, tx| {
        s.draft.replace_text("Undone prompt with edits");
        super::view::changed(s, tx);
        assert!(super::slash_builtin::execute(
            s,
            super::slash_builtin::BuiltinKind::Redo,
            tx
        ));
    });
    wait_until(&mut rt, |s| !s.composer.builtin_slash.pending());
    rt.frame(0.02);
    assert_eq!(rt.state.draft.text, "Undone prompt with edits");
}

#[test]
fn btw_stays_open_across_transient_disconnects() {
    let gate = Arc::new(Mutex::new(false));
    let gate_c = Arc::clone(&gate);
    let mock = spawn_mock(6, move |req, _| {
        if req.contains("/api/speech/capabilities") {
            return (404, "{}".into());
        }
        if req.contains("/generate ") {
            let start = Instant::now();
            while !*gate_c.lock().unwrap() && start.elapsed() < Duration::from_secs(3) {
                thread::sleep(Duration::from_millis(10));
            }
            return (200, json!({"text": "Kept answer"}).to_string());
        }
        (404, "{}".into())
    });

    let (mut rt, _) = bound_runtime(&mock.base, (1280.0, 800.0));
    *gate.lock().unwrap() = true;
    rt.update(|s, tx| {
        s.draft = TextEdit::new("/btw explain this");
        send(s, tx, false);
    });
    wait_until(&mut rt, |s| !s.composer.aside.pending());
    rt.frame(0.02);
    assert!(rt.state.composer.aside.open);
    assert_eq!(rt.state.composer.aside.question.text, "explain this");
    assert_eq!(rt.state.composer.aside.answer, "Kept answer");

    // Transient SSE disconnect / reconnect must keep /btw open with question and answer intact.
    rt.update(|s, _| {
        s.stream_offline = true;
        s.phase = Phase::StreamDisconnected { running: false };
    });
    rt.frame(0.02);
    assert!(rt.state.composer.aside.open);
    assert_eq!(rt.state.composer.aside.question.text, "explain this");
    assert_eq!(rt.state.composer.aside.answer, "Kept answer");

    rt.update(|s, _| {
        s.phase = Phase::Reconnecting;
    });
    rt.frame(0.02);
    assert!(rt.state.composer.aside.open);
    assert_eq!(rt.state.composer.aside.answer, "Kept answer");

    // A pending /btw request during a transient disconnect is canceled while keeping the window open.
    *gate.lock().unwrap() = false;
    rt.update(|s, tx| {
        s.stream_offline = false;
        s.phase = Phase::Ready;
        s.composer.aside.question = TextEdit::new("second question");
        super::btw::ask(s, tx);
    });
    assert!(rt.state.composer.aside.pending());
    rt.update(|s, _| {
        s.stream_offline = true;
        s.phase = Phase::StreamDisconnected { running: false };
    });
    rt.frame(0.02);
    assert!(rt.state.composer.aside.open);
    assert!(!rt.state.composer.aside.pending());
    assert_eq!(rt.state.composer.aside.question.text, "second question");
    *gate.lock().unwrap() = true;

    // Terminal phase failure still closes and resets /btw.
    rt.update(|s, _| {
        s.phase = Phase::Failed;
    });
    rt.frame(0.02);
    assert!(!rt.state.composer.aside.open);
}

#[test]
fn btw_pending_keeps_draft_on_second_question_and_voice_menu_enables_setup_only() {
    let gate = Arc::new(Mutex::new(false));
    let gate_c = Arc::clone(&gate);
    let mock = spawn_mock(8, move |req, _| {
        if req.contains("/api/speech/capabilities") {
            return (
                200,
                json!({
                    "available": true,
                    "configured": false,
                    "provider": "openai",
                    "supportsStt": true,
                    "supportsTts": true,
                    "sttConfigured": false,
                    "ttsConfigured": false,
                    "supportsStreamingTts": false,
                    "supportsSeparateProviders": true,
                    "separateProviders": false
                })
                .to_string(),
            );
        }
        if req.contains("/generate ") {
            let start = Instant::now();
            while !*gate_c.lock().unwrap() && start.elapsed() < Duration::from_secs(3) {
                thread::sleep(Duration::from_millis(15));
            }
            return (200, json!({"text": "Late answer"}).to_string());
        }
        (404, "{}".into())
    });

    let (mut rt, _) = bound_runtime(&mock.base, (1280.0, 800.0));
    wait_until(&mut rt, |s| {
        speech::unavailable_reason_key(s) == "voice.command.setupDictation"
    });
    rt.frame(0.02);

    // Overflow menu exposes voice item enabled for setup when STT is not configured.
    click(&mut rt, "composer-more:trigger");
    let menu_tree = rt.accessibility_json();
    let voice_item = node(&menu_tree, "composer-more:item:voice").expect("voice menu item");
    assert!(!has_state(voice_item, "disabled"));
    press_key(&mut rt, Key::Escape);

    // Start first /btw request; while pending, a second /btw question keeps its draft.
    rt.update(|s, tx| {
        s.draft = TextEdit::new("/btw first question");
        send(s, tx, false);
    });
    rt.frame(0.02);
    assert!(rt.state.composer.aside.pending());
    assert!(rt.find("composer-btw-loading").is_some());
    assert!(rt.find("composer-btw-cancel").is_some());

    rt.update(|s, tx| {
        s.draft = TextEdit::new("/btw second question");
        assert!(!can_send(s));
        send(s, tx, false);
    });
    assert_eq!(rt.state.draft.text, "/btw second question");

    // Cancel clears pending without touching main session phase, and fences the late response.
    click(&mut rt, "composer-btw-cancel");
    assert!(!rt.state.composer.aside.pending());
    assert!(rt.state.phase == Phase::Ready);
    *gate.lock().unwrap() = true;
    thread::sleep(Duration::from_millis(50));
    rt.frame(0.02);
    assert!(rt.state.composer.aside.answer.is_empty());
}

#[test]
fn composer_dictation_records_transcribes_and_inserts_into_draft_and_assistant_tts_toggles() {
    use crate::platform::speech::{
        capture::{RecordedAudio, mock_capture},
        playback::mock_playback,
    };

    let wav = crate::platform::speech::wav::encode_mono_s16le_wav(&[0u8; 64]).unwrap();
    let _mic_guard = mock_capture(
        true,
        Some(Ok(RecordedAudio {
            bytes: wav.clone(),
            mime_type: "audio/wav".into(),
            filename: "prompt-input.wav".into(),
            canonical_wav: true,
        })),
    );
    let _playback_guard = mock_playback(true);

    let tts_hits = Arc::new(Mutex::new(0usize));
    let tts_hits_c = Arc::clone(&tts_hits);
    let mock = spawn_mock(8, move |req, _| {
        if req.contains("/api/speech/capabilities") {
            return (
                200,
                json!({
                    "available": true,
                    "configured": true,
                    "provider": "openai-compatible",
                    "supportsStt": true,
                    "supportsTts": true,
                    "sttConfigured": true,
                    "ttsConfigured": true,
                    "supportsStreamingTts": true,
                    "separateProviders": false
                })
                .to_string(),
            );
        }
        if req.contains("/api/speech/transcribe") {
            return (
                200,
                json!({ "text": "hello from voice", "durationMs": 250 }).to_string(),
            );
        }
        if req.contains("/api/speech/synthesize/stream") {
            *tts_hits_c.lock().unwrap() += 1;
            return (200, "RIFFfakewavpayload".into());
        }
        (404, "{}".into())
    });

    let (mut rt, _rx) = bound_runtime(&mock.base, (1280.0, 800.0));
    rt.update(|s, _| {
        s.draft = TextEdit::new("Existing");
        s.draft.set_selection(8, 8);
        s.messages.push(crate::history::Row::from(crate::Message {
            id: "msg_a1".into(),
            role: "assistant".into(),
            completed: true,
            body: "Read this answer aloud.".into(),
            usage: None,
            parts: Vec::new(),
        }));
    });
    wait_until(&mut rt, |s| speech::unavailable_reason(s).is_none());
    rt.frame(0.02);

    assert!(
        rt.find("composer-voice").is_none(),
        "voice button must stay hidden in composer footer at rest even when dictation is ready"
    );
    assert!(
        rt.find("composer-conversation").is_none(),
        "conversation button must stay hidden in composer footer at rest"
    );
    rt.update(|s, _| {
        crate::settings::fixture_settings(s, json!({ "showPromptVoiceInput": false }));
    });
    rt.frame(0.02);
    assert_eq!(
        speech::unavailable_reason_key(&rt.state),
        "voice.command.off"
    );
    assert!(
        rt.find("composer-voice").is_none(),
        "voice button must stay hidden at rest when showPromptVoiceInput is false"
    );
    rt.update(|s, _| {
        crate::settings::fixture_settings(s, json!({ "showPromptVoiceInput": true }));
    });
    rt.frame(0.02);

    click(&mut rt, "composer-more:trigger");
    let menu_tree = rt.accessibility_json();
    let voice_item = node(&menu_tree, "composer-more:item:voice").expect("voice menu item");
    assert!(!has_state(voice_item, "disabled"));
    click(&mut rt, "composer-more:item:voice");
    assert!(!rt.state.composer.voice.is_recording());
    click(&mut rt, "composer-more:trigger");
    let menu = rt.accessibility_json();
    assert!(!has_state(
        node(&menu, "composer-more:item:conversation").unwrap(),
        "disabled"
    ));
    assert!(node(&menu, "composer-more:item:voice-cancel").is_none());
    press_key(&mut rt, Key::Escape);
    let (vx, vy) = rt.find("composer-voice").expect("voice button");
    rt.pointer_down(vx, vy);
    rt.frame(0.02);
    assert!(rt.state.composer.voice.is_recording());
    // While recording (`!idle`), the Stop mic control remains mounted even if showPromptVoiceInput turns off.
    rt.update(|s, _| {
        crate::settings::fixture_settings(s, json!({ "showPromptVoiceInput": false }));
    });
    rt.frame(0.02);
    assert!(
        rt.find("composer-voice").is_some(),
        "voice button must remain mounted while recording even when showPromptVoiceInput is false"
    );
    rt.pointer_up(vx, vy);
    rt.frame(0.02);
    wait_until(&mut rt, |s| s.draft.text == "Existing hello from voice");
    assert!(!rt.state.composer.voice.is_recording());
    assert!(!rt.state.composer.voice.is_transcribing());
    rt.frame(0.02);
    assert!(
        rt.find("composer-voice").is_some(),
        "dictation stays selected after transcription"
    );

    // 2. Completed assistant message exposes Speak button, fetches synthesize/stream, and toggles stop.
    rt.frame(0.02);
    assert!(rt.find("speak-message-msg_a1").is_some());
    click(&mut rt, "speak-message-msg_a1");
    wait_until(&mut rt, |s| {
        s.transcript_display.messages.speech.state_for("msg_a1")
            == crate::chat::speech::MessagePlaybackState::Playing
    });
    assert_eq!(*tts_hits.lock().unwrap(), 1);
    click(&mut rt, "speak-message-msg_a1");
    assert_eq!(
        rt.state
            .transcript_display
            .messages
            .speech
            .state_for("msg_a1"),
        crate::chat::speech::MessagePlaybackState::Idle
    );
}

#[test]
fn voice_modes_are_mutually_exclusive_and_control_footer_button_visibility() {
    use crate::platform::speech::{capture::mock_capture, live_audio, playback::mock_playback};
    use codenomad_client::{
        bounded,
        live_voice::{LiveVoiceEngine, LiveVoiceEvent, LiveVoiceSocket},
        settings::speech::VoiceConversationEngine,
    };

    let _capture_guard = mock_capture(true, None);
    let _playback_guard = mock_playback(true);
    let (_live_audio_guard, _mock_audio) = live_audio::test_mock::install_mock();

    let (mut rt, _rx) = bound_runtime("http://127.0.0.1:9", (1280.0, 800.0));
    rt.update(|s, _| {
        let backend = s.composer.picker.backend().cloned().expect("backend");
        s.composer.voice.fixture_capabilities_for_backend(
            &backend,
            parse_speech_capabilities(&json!({
                "available": true,
                "configured": true,
                "provider": "openai",
                "supportsStt": true,
                "supportsTts": true,
                "sttConfigured": true,
                "ttsConfigured": true,
                "supportsStreamingTts": true,
                "supportsSeparateProviders": true,
                "separateProviders": false
            }))
            .expect("speech capabilities"),
        );
        s.composer
            .live_voice
            .fixture_engine(VoiceConversationEngine::Classic);
    });
    rt.frame(0.02);

    // Off: neither footer button is shown.
    assert!(rt.find("composer-voice").is_none());
    assert!(rt.find("composer-conversation").is_none());

    // Selecting Conversation mode shows only the conversation button without starting it.
    click(&mut rt, "composer-more:trigger");
    click(&mut rt, "composer-more:item:conversation");
    assert!(rt.find("composer-conversation").is_some());
    assert!(rt.find("composer-voice").is_none());
    assert!(!crate::chat::speech::is_conversation_mode(&rt.state));

    // Clicking the conversation footer button starts and stops classic conversation while keeping the button.
    click(&mut rt, "composer-conversation");
    assert!(crate::chat::speech::is_conversation_mode(&rt.state));
    click(&mut rt, "composer-conversation");
    assert!(!crate::chat::speech::is_conversation_mode(&rt.state));
    assert!(rt.find("composer-conversation").is_some());

    // Re-open conversation, then switch to Dictation mode: conversation stops and button swaps to mic.
    click(&mut rt, "composer-conversation");
    assert!(crate::chat::speech::is_conversation_mode(&rt.state));
    click(&mut rt, "composer-more:trigger");
    let menu = rt.accessibility_json();
    assert!(!has_state(
        node(&menu, "composer-more:item:voice").expect("voice item"),
        "disabled"
    ));
    click(&mut rt, "composer-more:item:voice");
    assert!(!crate::chat::speech::is_conversation_mode(&rt.state));
    assert!(rt.find("composer-voice").is_some());
    assert!(rt.find("composer-conversation").is_none());

    // In Dictation mode (even while recording), Conversation stays clickable and toggles directly to Conversation,
    // stopping dictation cleanly; unchecking Conversation returns to Off.
    let (vx, vy) = rt.find("composer-voice").expect("voice button");
    rt.pointer_down(vx, vy);
    rt.frame(0.02);
    assert!(rt.state.composer.voice.is_recording());
    click(&mut rt, "composer-more:trigger");
    let menu = rt.accessibility_json();
    assert!(!has_state(
        node(&menu, "composer-more:item:conversation").expect("conversation item"),
        "disabled"
    ));
    click(&mut rt, "composer-more:item:conversation");
    assert!(!rt.state.composer.voice.is_recording());
    assert!(rt.find("composer-conversation").is_some());
    assert!(rt.find("composer-voice").is_none());
    click(&mut rt, "composer-more:trigger");
    click(&mut rt, "composer-more:item:conversation");
    assert!(rt.find("composer-voice").is_none());
    assert!(rt.find("composer-conversation").is_none());

    // Live Voice conversation open -> draggable inside window, and switching to Dictation dismisses it.
    let (_ev_tx, ev_rx) = bounded::<LiveVoiceEvent>(8);
    rt.update(|s, _| {
        s.composer.voice.mode = speech::Mode::Conversation;
        s.composer
            .live_voice
            .fixture_engine(VoiceConversationEngine::OpenAiRealtime);
        let (out_tx, _out_rx) = bounded::<String>(8);
        let sock = LiveVoiceSocket::from_test_channels(ev_rx, out_tx);
        let handle = live_audio::start_live_audio(24_000, 24_000, true, Arc::new(|| {}))
            .expect("mock live audio");
        super::live_voice::start_live_with_test_socket(
            s,
            LiveVoiceEngine::OpenAiRealtime,
            sock,
            handle,
        );
    });
    rt.frame(0.02);
    assert!(rt.state.composer.live_voice.is_running());

    let before = rect(&rt, "live-voice-conversation");
    let handle = rect(&rt, "live-voice-drag");
    let sx = handle[0] + handle[2] * 0.5;
    let sy = handle[1] + handle[3] * 0.5;
    rt.pointer_down(sx, sy);
    rt.pointer_move(sx - 180.0, sy + 120.0);
    rt.pointer_up(sx - 180.0, sy + 120.0);
    rt.frame(0.02);
    let moved = rect(&rt, "live-voice-conversation");
    assert!(
        (moved[0] - (before[0] - 180.0)).abs() < 4.0
            && (moved[1] - (before[1] + 120.0)).abs() < 4.0,
        "live voice window must follow drag: before={before:?}, moved={moved:?}"
    );
    // Dragging past window edges clamps strictly inside the window.
    let handle = rect(&rt, "live-voice-drag");
    let sx = handle[0] + handle[2] * 0.5;
    let sy = handle[1] + handle[3] * 0.5;
    rt.pointer_down(sx, sy);
    rt.pointer_move(sx - 2000.0, sy - 2000.0);
    rt.pointer_up(sx - 2000.0, sy - 2000.0);
    rt.frame(0.02);
    let clamped = rect(&rt, "live-voice-conversation");
    assert!(
        clamped[0] >= 12.0 && clamped[1] >= 12.0,
        "live voice window must clamp inside window bounds: {clamped:?}"
    );

    click(&mut rt, "composer-more:trigger");
    click(&mut rt, "composer-more:item:voice");
    assert!(!rt.state.composer.live_voice.is_running());
    assert!(!rt.state.composer.live_voice.is_open());
    assert!(rt.find("composer-voice").is_some());
    assert!(rt.find("composer-conversation").is_none());
}

#[test]
fn command_palette_and_btw_floating_windows_are_draggable_within_window() {
    let (mut rt, _rx) = bound_runtime("http://127.0.0.1:9", (1280.0, 800.0));
    rt.frame(0.02);

    // 1. Command Palette drags from its toolbar without closing, clamps inside the window, and still closes cleanly.
    rt.update(|s, tx| crate::shell::command_palette::open(s, tx));
    rt.frame(0.02);
    assert!(crate::shell::command_palette::is_open(&rt.state));
    let before = rect(&rt, "command-palette");
    let bar = rect(&rt, "command-palette-drag");
    // Grab the left search icon area of the toolbar (outside the text input).
    let sx = bar[0] + 20.0;
    let sy = bar[1] + bar[3] * 0.5;
    rt.pointer_down(sx, sy);
    rt.pointer_move(sx + 140.0, sy + 90.0);
    rt.pointer_up(sx + 140.0, sy + 90.0);
    rt.frame(0.02);
    assert!(
        crate::shell::command_palette::is_open(&rt.state),
        "dragging command palette must not dismiss it"
    );
    let moved = rect(&rt, "command-palette");
    assert!(
        (moved[0] - (before[0] + 140.0)).abs() < 4.0 && (moved[1] - (before[1] + 90.0)).abs() < 4.0,
        "command palette must follow drag: before={before:?}, moved={moved:?}"
    );
    click(&mut rt, "command-palette-close");
    assert!(!crate::shell::command_palette::is_open(&rt.state));

    // 1b. Command Palette hosted inside a non-zero-origin container does not double-count origin on drag.
    let mut offset_state = crate::init();
    offset_state.phase = crate::Phase::Ready;
    let mut offset_rt = Runtime::new(
        offset_state,
        |s, cx| {
            use rune_theme_codenomad::layout::{self, Layout};
            layout::render(cx, |_cx| {
                let mut host = rune::el()
                    .key("offset-palette-host")
                    .remaining()
                    .full_height()
                    .on_layout_tx(|s: &mut crate::State, bounds, tx| {
                        crate::shell::command_palette::measure(s, bounds, tx);
                    });
                if let Some(overlay) = crate::shell::command_palette::overlay(s) {
                    host = host.child(overlay);
                }
                rune::col()
                    .full_height()
                    .child(layout::button("top", false, |_: &mut crate::State| {}))
                    .child(
                        rune::row()
                            .remaining()
                            .child(layout::button("left", false, |_: &mut crate::State| {}))
                            .child(host),
                    )
            })
        },
        (1280.0, 800.0),
        Env::new(false, 1.0),
    );
    offset_rt.frame(0.02);
    let offset_host = rect(&offset_rt, "offset-palette-host");
    assert!(
        offset_host[0] > 0.0 && offset_host[1] > 0.0,
        "offset palette host must have non-zero origin: {offset_host:?}"
    );
    offset_rt.update(|s, tx| crate::shell::command_palette::open(s, tx));
    offset_rt.frame(0.02);
    let offset_before = rect(&offset_rt, "command-palette");
    let offset_bar = rect(&offset_rt, "command-palette-drag");
    let osx = offset_bar[0] + 20.0;
    let osy = offset_bar[1] + offset_bar[3] * 0.5;
    offset_rt.pointer_down(osx, osy);
    offset_rt.pointer_move(osx + 140.0, osy + 90.0);
    offset_rt.pointer_up(osx + 140.0, osy + 90.0);
    offset_rt.frame(0.02);
    let offset_moved = rect(&offset_rt, "command-palette");
    assert!(
        (offset_moved[0] - (offset_before[0] + 140.0)).abs() < 4.0
            && (offset_moved[1] - (offset_before[1] + 90.0)).abs() < 4.0,
        "command palette drag must not double-count nonzero host origin: before={offset_before:?}, moved={offset_moved:?}"
    );

    // 2. /btw floating window drags from its header and clamps inside the window.
    rt.update(|s, tx| {
        s.draft = TextEdit::new("/btw");
        send(s, tx, false);
    });
    rt.frame(0.02);
    let before = rect(&rt, "composer-btw-window");
    let handle = rect(&rt, "composer-btw-drag");
    let sx = handle[0] + handle[2] * 0.5;
    let sy = handle[1] + handle[3] * 0.5;
    rt.pointer_down(sx, sy);
    rt.pointer_move(sx - 200.0, sy + 110.0);
    rt.pointer_up(sx - 200.0, sy + 110.0);
    rt.frame(0.02);
    let moved = rect(&rt, "composer-btw-window");
    assert!(
        (moved[0] - (before[0] - 200.0)).abs() < 4.0
            && (moved[1] - (before[1] + 110.0)).abs() < 4.0,
        "/btw window must follow drag: before={before:?}, moved={moved:?}"
    );
    click(&mut rt, "composer-btw-close");
    assert!(rt.find("composer-btw-window").is_none());
}
