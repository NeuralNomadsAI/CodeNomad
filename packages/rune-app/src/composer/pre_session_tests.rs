use crate::{
    Screen, State,
    backend::Backend,
    catalog::Project,
    launcher::Launcher,
    test_ui::find_node,
    workspace::{self, Ui},
};
use rune::{Env, Key, KeyEvent, Mods, Runtime, edit::TextEdit};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

struct PreSessionServer {
    base: String,
    stop: Arc<AtomicBool>,
    created_bodies: Arc<Mutex<Vec<Value>>>,
    prompts: Arc<Mutex<Vec<Value>>>,
    model_reads: Arc<AtomicUsize>,
    include_variants: Arc<AtomicBool>,
}

impl Drop for PreSessionServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn spawn_pre_session_server(fail_create: bool, initial_variants: bool) -> PreSessionServer {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    listener.set_nonblocking(true).expect("nonblocking");
    let addr = listener.local_addr().expect("local addr");
    let stop = Arc::new(AtomicBool::new(false));
    let created_bodies = Arc::new(Mutex::new(Vec::new()));
    let prompts = Arc::new(Mutex::new(Vec::new()));
    let model_reads = Arc::new(AtomicUsize::new(0));
    let include_variants = Arc::new(AtomicBool::new(initial_variants));
    let last_created: Arc<Mutex<Option<Value>>> = Arc::new(Mutex::new(None));

    let stop_bg = stop.clone();
    let created_bg = created_bodies.clone();
    let prompts_bg = prompts.clone();
    let reads_bg = model_reads.clone();
    let variants_bg = include_variants.clone();
    let last_bg = last_created.clone();
    std::thread::spawn(move || {
        while !stop_bg.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let stop_req = stop_bg.clone();
                    let created_req = created_bg.clone();
                    let prompts_req = prompts_bg.clone();
                    let reads_req = reads_bg.clone();
                    let variants_req = variants_bg.clone();
                    let last_req = last_bg.clone();
                    std::thread::spawn(move || {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                        let Some((method, path, body)) = read_http_request(&mut stream) else {
                            return;
                        };
                        handle_request(
                            &mut stream,
                            &method,
                            &path,
                            &body,
                            fail_create,
                            &stop_req,
                            &created_req,
                            &prompts_req,
                            &reads_req,
                            &variants_req,
                            &last_req,
                        );
                    });
                }
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(_) => break,
            }
        }
    });

    PreSessionServer {
        base: format!("http://{addr}"),
        stop,
        created_bodies,
        prompts,
        model_reads,
        include_variants,
    }
}

fn read_http_request(stream: &mut std::net::TcpStream) -> Option<(String, String, Vec<u8>)> {
    let mut buf = Vec::new();
    let mut chunk = [0_u8; 4096];
    let header_end;
    loop {
        let n = stream.read(&mut chunk).ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            header_end = pos + 4;
            break;
        }
    }
    let header_text = String::from_utf8_lossy(&buf[..header_end]);
    let mut lines = header_text.lines();
    let first = lines.next()?;
    let mut parts = first.split_whitespace();
    let method = parts.next()?.to_owned();
    let path = parts.next()?.to_owned();
    let content_length = lines
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().ok())
                .flatten()
        })
        .unwrap_or(0);
    while buf.len() < header_end + content_length {
        let n = stream.read(&mut chunk).ok()?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    let body = buf[header_end..buf.len().min(header_end + content_length)].to_vec();
    Some((method, path, body))
}

fn write_json(stream: &mut std::net::TcpStream, status: &str, value: &Value) {
    let body = serde_json::to_vec(value).expect("serialize json");
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.write_all(&body);
}

#[allow(clippy::too_many_arguments)]
fn handle_request(
    stream: &mut std::net::TcpStream,
    method: &str,
    path: &str,
    body: &[u8],
    fail_create: bool,
    stop: &AtomicBool,
    created_bodies: &Mutex<Vec<Value>>,
    prompts: &Mutex<Vec<Value>>,
    model_reads: &AtomicUsize,
    include_variants: &AtomicBool,
    last_created: &Mutex<Option<Value>>,
) {
    let path_only = path.split('?').next().unwrap_or(path);
    if method == "GET" && path_only == "/workspaces/ws-1/instance/api/model" {
        model_reads.fetch_add(1, Ordering::SeqCst);
        let variants = if include_variants.load(Ordering::SeqCst) {
            json!([{ "id": "low" }, { "id": "high" }])
        } else {
            json!([])
        };
        write_json(
            stream,
            "200 OK",
            &json!({
                "location": { "directory": "/repo" },
                "data": [
                    {
                        "id": "claude-sonnet",
                        "providerID": "anthropic",
                        "name": "Claude Sonnet",
                        "enabled": true,
                        "variants": []
                    },
                    {
                        "id": "gpt-6.2",
                        "providerID": "openai",
                        "name": "GPT-6.2",
                        "enabled": true,
                        "variants": variants
                    }
                ]
            }),
        );
        return;
    }
    if method == "GET" && path_only == "/workspaces/ws-1/instance/api/provider" {
        write_json(
            stream,
            "200 OK",
            &json!({
                "data": [
                    { "id": "anthropic", "name": "Anthropic" },
                    { "id": "openai", "name": "OpenAI" }
                ]
            }),
        );
        return;
    }
    if method == "GET" && path_only == "/workspaces/ws-1/instance/api/agent" {
        write_json(
            stream,
            "200 OK",
            &json!({
                "location": { "directory": "/repo" },
                "data": [
                    {
                        "id": "build",
                        "name": "Build",
                        "description": "Primary build agent",
                        "mode": "primary",
                        "hidden": false
                    },
                    {
                        "id": "plan",
                        "name": "Plan",
                        "description": "Planning agent",
                        "mode": "primary",
                        "hidden": false,
                        "model": { "providerID": "anthropic", "id": "claude-sonnet" }
                    },
                    {
                        "id": "explore",
                        "name": "Explore",
                        "description": "Subagent",
                        "mode": "subagent",
                        "hidden": false
                    }
                ]
            }),
        );
        return;
    }
    if method == "GET" && path_only == "/workspaces/ws-1/instance/api/model/default" {
        write_json(
            stream,
            "200 OK",
            &json!({
                "data": { "providerID": "anthropic", "id": "claude-sonnet" }
            }),
        );
        return;
    }
    if method == "POST" && path_only == "/workspaces/ws-1/instance/api/session" {
        let parsed = serde_json::from_slice::<Value>(body).unwrap_or(Value::Null);
        created_bodies.lock().unwrap().push(parsed.clone());
        if fail_create {
            write_json(
                stream,
                "400 Bad Request",
                &json!({"error": "model rejected"}),
            );
            return;
        }
        *last_created.lock().unwrap() = Some(parsed.clone());
        write_json(
            stream,
            "200 OK",
            &json!({
                "data": {
                    "id": "ses-pre-1",
                    "title": "",
                    "location": {"directory": "/repo"},
                    "agent": parsed.get("agent").cloned().unwrap_or_else(|| json!("build")),
                    "model": parsed.get("model").cloned().unwrap_or_else(|| json!({"providerID": "anthropic", "id": "claude-sonnet"}))
                }
            }),
        );
        return;
    }
    if method == "GET" && path_only == "/workspaces/ws-1/instance/api/session/ses-pre-1" {
        let saved = last_created.lock().unwrap().clone().unwrap_or(Value::Null);
        write_json(
            stream,
            "200 OK",
            &json!({
                "data": {
                    "id": "ses-pre-1",
                    "title": "",
                    "location": {"directory": "/repo"},
                    "listWorktreeSlug": "root",
                    "agent": saved.get("agent").cloned().unwrap_or_else(|| json!("build")),
                    "model": saved.get("model").cloned().unwrap_or_else(|| json!({"providerID": "anthropic", "id": "claude-sonnet"})),
                    "time": {"created": 1, "busy": 0, "idle": 1}
                }
            }),
        );
        return;
    }
    if method == "POST" && path_only == "/api/workspaces/ws-1/session-history/window" {
        write_json(
            stream,
            "200 OK",
            &json!({
                "status": "window",
                "messages": [],
                "older": null,
                "newer": null,
                "latest": true,
                "userFiles": "reference-v1"
            }),
        );
        return;
    }
    if method == "POST" && path_only == "/workspaces/ws-1/instance/api/session/ses-pre-1/prompt" {
        if let Ok(parsed) = serde_json::from_slice::<Value>(body) {
            prompts.lock().unwrap().push(parsed);
        }
        write_json(stream, "200 OK", &json!({"data": {"id": "msg-1"}}));
        return;
    }
    if path_only.starts_with("/api/events") {
        let headers = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n";
        if stream.write_all(headers.as_bytes()).is_err() {
            return;
        }
        let connected = format!(
            "data: {}\n\n",
            json!({"type":"instance.eventStatus","instanceId":"ws-1","status":"connected"})
        );
        if stream.write_all(connected.as_bytes()).is_err() || stream.flush().is_err() {
            return;
        }
        while !stop.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(10));
        }
        return;
    }
    if path_only == "/api/auth/status" {
        write_json(stream, "200 OK", &json!({"authenticated": true}));
        return;
    }
    if method == "GET" && path_only == "/api/workspaces" {
        write_json(
            stream,
            "200 OK",
            &json!([{"id": "ws-1", "path": "/repo", "status": "ready"}]),
        );
        return;
    }
    if method == "GET" && matches!(path_only, "/api/config/app" | "/api/storage/config/ui") {
        write_json(stream, "200 OK", &json!({"settings": {}}));
        return;
    }
    if method == "GET" && path_only == "/api/storage/state/ui" {
        write_json(stream, "200 OK", &json!({}));
        return;
    }
    write_json(stream, "200 OK", &json!({"data": []}));
}

fn runtime_for(base: &str) -> Runtime<State> {
    let mut s = crate::init();
    let mut launcher = Launcher::fixture();
    launcher.connection = Some(Backend::unauthenticated(base).expect("mock backend"));
    let project = Project {
        id: "ws-1".into(),
        path: "/repo".into(),
        temporary: false,
    };
    launcher.project = Some(project.clone());
    s.screen = Screen::Launcher(Box::new(launcher));
    let mut ui = Ui::new();
    ui.fixture_ready();
    s.workspace = Some(ui);
    workspace::opened(&mut s, &project);
    let mut rt = Runtime::new(s, crate::view, (1280.0, 800.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    rt.frame(0.0);
    rt
}

fn wait_for_catalog(rt: &mut Runtime<State>, now: &mut f64) {
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        *now += 0.02;
        rt.frame(*now);
        let pre = &rt.state.composer.pre_session;
        if !pre.models.is_empty()
            && !pre.agents.is_empty()
            && pre.current.is_some()
            && rt.find("composer-agent-selector").is_some()
            && rt.find("composer-model-selector").is_some()
        {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("pre-session catalog did not load in time");
}

fn has_state(node: &rune::rune_json::Value, state: &str) -> bool {
    node["states"]
        .as_array()
        .is_some_and(|states| states.iter().any(|entry| entry.as_str() == Some(state)))
}

fn click(rt: &mut Runtime<State>, key: &str, now: &mut f64) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    *now += 0.02;
    rt.frame(*now);
}

#[test]
fn empty_project_allows_selecting_agent_model_and_thinking_before_creating_session() {
    let server = spawn_pre_session_server(false, true);
    let mut rt = runtime_for(&server.base);
    let mut now = 0.0;
    wait_for_catalog(&mut rt, &mut now);

    assert!(rt.state.agent.is_none());
    assert!(rt.state.no_session_composer_active());
    assert!(server.created_bodies.lock().unwrap().is_empty());

    let tree = rt.accessibility_json();
    let agent_trigger = find_node(&tree, "composer-agent-selector").expect("agent selector");
    let model_trigger = find_node(&tree, "composer-model-selector").expect("model selector");
    let thinking_trigger =
        find_node(&tree, "composer-thinking-selector").expect("thinking selector");
    assert!(!has_state(agent_trigger, "disabled"));
    assert!(!has_state(model_trigger, "disabled"));
    assert!(!has_state(thinking_trigger, "disabled"));
    assert!(
        agent_trigger["name"]
            .as_str()
            .is_some_and(|s| s.contains("Build"))
    );
    assert!(
        model_trigger["name"]
            .as_str()
            .is_some_and(|s| s.contains("Claude Sonnet"))
    );

    // Selecting Agent = Plan switches to Plan without creating a session.
    click(&mut rt, "composer-agent-selector", &mut now);
    assert!(rt.find("agent-option-plan").is_some());
    assert!(
        rt.find("agent-option-explore").is_none(),
        "subagent must stay hidden in root pre-session selector"
    );
    click(&mut rt, "agent-option-plan", &mut now);
    assert_eq!(
        rt.state.composer.pre_session.current_agent.as_deref(),
        Some("plan")
    );
    assert!(server.created_bodies.lock().unwrap().is_empty());

    // Opening Model selector and typing filters through Editor::Model, then picking GPT-6.2.
    click(&mut rt, "composer-model-selector", &mut now);
    assert!(rt.state.composer.pre_session.picker);
    let type_q = KeyEvent {
        key: Key::Text("gpt".into()),
        mods: Mods::default(),
    };
    rt.key(type_q.clone());
    rt.key_up(type_q);
    now += 0.02;
    rt.frame(now);
    assert_eq!(rt.state.composer.pre_session.search.text, "gpt");
    let gpt_row = format!("model-{}", json!({"id": "gpt-6.2", "providerID": "openai"}));
    click(&mut rt, &gpt_row, &mut now);
    assert!(!rt.state.composer.pre_session.picker);
    assert_eq!(
        rt.state.composer.pre_session.current,
        Some(json!({"providerID": "openai", "id": "gpt-6.2"}))
    );
    assert!(server.created_bodies.lock().unwrap().is_empty());

    // Opening Thinking selector shows variants for GPT-6.2 and selects "high".
    click(&mut rt, "composer-thinking-selector", &mut now);
    let open_tree = rt.accessibility_json();
    let high_opt = find_node(&open_tree, "thinking-option-2").expect("high variant row");
    assert_eq!(high_opt["name"].as_str(), Some("high"));
    click(&mut rt, "thinking-option-2", &mut now);
    assert_eq!(
        rt.state.composer.pre_session.current,
        Some(json!({"providerID": "openai", "id": "gpt-6.2", "variant": "high"}))
    );
    assert!(server.created_bodies.lock().unwrap().is_empty());

    // Submitting first prompt creates one session carrying the exact agent, model, and variant.
    rt.update(|s, tx| {
        s.draft = TextEdit::new("Review this architecture");
        workspace::draft_changed(s, tx);
        crate::composer::send(s, tx, false);
    });
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        now += 0.02;
        rt.frame(now);
        if !server.prompts.lock().unwrap().is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }

    let created = server.created_bodies.lock().unwrap();
    assert_eq!(created.len(), 1);
    assert_eq!(created[0]["agent"], json!("plan"));
    assert_eq!(
        created[0]["model"],
        json!({"providerID": "openai", "id": "gpt-6.2", "variant": "high"})
    );
    let sent = server.prompts.lock().unwrap();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["text"], json!("Review this architecture"));
}

#[test]
fn tab_switch_and_failed_creation_preserve_pre_session_model_selection() {
    let server = spawn_pre_session_server(true, true);
    let mut rt = runtime_for(&server.base);
    let mut now = 0.0;
    wait_for_catalog(&mut rt, &mut now);

    click(&mut rt, "composer-model-selector", &mut now);
    let gpt_row = format!("model-{}", json!({"id": "gpt-6.2", "providerID": "openai"}));
    click(&mut rt, &gpt_row, &mut now);
    click(&mut rt, "composer-thinking-selector", &mut now);
    click(&mut rt, "thinking-option-2", &mut now);
    let expected = Some(json!({"providerID": "openai", "id": "gpt-6.2", "variant": "high"}));
    assert_eq!(rt.state.composer.pre_session.current, expected);

    // Switching to a blank tab and back keeps the pre-session choice intact.
    rt.update(workspace::new_tab);
    now += 0.02;
    rt.frame(now);
    rt.update(|s, tx| workspace::select_index(s, 0, tx));
    now += 0.02;
    rt.frame(now);
    assert_eq!(rt.state.composer.pre_session.current, expected);

    // Strict creation failure must neither strip the chosen model nor lose the draft/selection.
    rt.update(|s, tx| {
        s.draft = TextEdit::new("Keep my model and draft");
        workspace::draft_changed(s, tx);
        crate::composer::send(s, tx, false);
    });
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        now += 0.05;
        rt.frame(now);
        if rt.state.composer.send_error {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(rt.state.composer.send_error);
    assert_eq!(server.created_bodies.lock().unwrap().len(), 1);
    assert_eq!(rt.state.draft.text, "Keep my model and draft");
    assert_eq!(rt.state.composer.pre_session.current, expected);
}

#[test]
fn provider_update_refreshes_pre_session_models_and_restores_thinking_variants() {
    let server = spawn_pre_session_server(false, false);
    let mut rt = runtime_for(&server.base);
    let mut now = 0.0;
    wait_for_catalog(&mut rt, &mut now);

    // Pick GPT-6.2 while variants are still absent.
    click(&mut rt, "composer-model-selector", &mut now);
    let gpt_row = format!("model-{}", json!({"id": "gpt-6.2", "providerID": "openai"}));
    click(&mut rt, &gpt_row, &mut now);
    assert_eq!(
        rt.state.composer.pre_session.current,
        Some(json!({"providerID": "openai", "id": "gpt-6.2"}))
    );

    // ProvidersChanged arrives once variants become available; pre-session refreshes after 0.3s.
    let reads_before = server.model_reads.load(Ordering::SeqCst);
    server.include_variants.store(true, Ordering::SeqCst);
    rt.update(|s, _| s.composer.agents_refresh.models_changed());
    now += 0.35;
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        now += 0.02;
        rt.frame(now);
        if server.model_reads.load(Ordering::SeqCst) > reads_before
            && rt
                .state
                .composer
                .pre_session
                .models
                .iter()
                .any(|m| m.reference.get("variant") == Some(&json!("high")))
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }

    assert_eq!(
        rt.state.composer.pre_session.current,
        Some(json!({"providerID": "openai", "id": "gpt-6.2"}))
    );
    click(&mut rt, "composer-thinking-selector", &mut now);
    let tree = rt.accessibility_json();
    assert_eq!(
        find_node(&tree, "thinking-option-2").and_then(|n| n["name"].as_str()),
        Some("high")
    );
}
