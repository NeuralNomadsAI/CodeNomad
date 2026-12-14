use crate::{Phase, State, gallery::shell::fixture, init, strings};
use rune::{Cx, El, Env, Key, KeyEvent, Mods, Runtime};
use serde_json::json;

fn english(s: &State, cx: &mut Cx<State>) -> El {
    strings::with_locale("en", || crate::view(s, cx))
}

fn settle(rt: &mut Runtime<State>) {
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
}

fn project_state(model: serde_json::Value) -> State {
    let mut s = init();
    fixture(&mut s);
    let project = s.screen.launcher().unwrap().project.clone().unwrap();
    s.workspace = Some(crate::workspace::Ui::new());
    crate::workspace::opened(&mut s, &project);
    s.phase = Phase::Ready;
    s.chat_title = "Short conversation".into();
    s.messages.push(
        crate::history::decode_message(&json!({
            "id": "m-1",
            "type": "assistant",
            "time": { "completed": 1 },
            "tokens": { "input": 18, "output": 10 },
            "cost": 0.0,
            "content": [{ "type": "text", "text": "Reply" }]
        }))
        .unwrap()
        .into(),
    );
    let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    let mut agent = crate::agent::Ui::new(crate::agent::start(backend, s.wake.clone()));
    agent.current = Some(model);
    s.agent = Some(agent);
    s
}

#[test]
fn production_model_reference_without_limit_renders_used_tokens_and_placeholder_avail() {
    // Mirrors session.data.model from agent_api.rs ({id, providerID} without limit).
    let model = json!({ "id": "fixture", "providerID": "fixture" });
    let mut rt = Runtime::new(
        project_state(model),
        english,
        (1280.0, 800.0),
        Env::new(true, 1.0),
    );
    settle(&mut rt);

    let elements = rt.elements();
    let meter_values = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("context-meter-values"))
        .expect("context-meter-values mounted");
    let prefix = format!("{}/", meter_values.path);
    let values_text: Vec<&str> = elements
        .iter()
        .filter(|el| el.path.starts_with(&prefix))
        .filter_map(|el| el.text.as_deref())
        .collect();
    assert!(
        values_text.contains(&"28") && values_text.contains(&"--"),
        "model ref without limit must show used tokens and -- avail: {values_text:?}"
    );
    assert!(
        elements
            .iter()
            .all(|el| el.key.as_deref() != Some("context-meter-sector")),
        "missing limit must keep dial ring empty"
    );
}

#[test]
fn right_panel_tabs_support_keyboard_navigation() {
    let model = json!({ "id": "fixture", "providerID": "fixture" });
    let mut rt = Runtime::new(
        project_state(model),
        english,
        (1280.0, 800.0),
        Env::new(true, 1.0),
    );
    settle(&mut rt);

    let elements = rt.elements();
    let tablist = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("right-panel-tabs"))
        .expect("right-panel-tabs mounted");
    assert_eq!(tablist.role, "tablist");
    let tab0 = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("right-panel-tab-status"))
        .expect("Status tab mounted");
    let tab1 = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("right-panel-tab-files"))
        .expect("Files tab mounted");
    assert_eq!(tab0.role, "tab");
    assert_eq!(tab1.role, "tab");

    // Keyboard Space on focused Files tab activates it.
    rt.update(|_, tx| tx.focus("right-panel-tab-files", true));
    settle(&mut rt);
    rt.key(KeyEvent {
        key: Key::Text(" ".into()),
        mods: Mods::default(),
    });
    settle(&mut rt);
    assert!(
        crate::workspace::files_tab(&rt.state),
        "Space key must activate focused right-panel tab"
    );

    // ArrowLeft / ArrowRight / Home / End navigate and activate right-panel tabs.
    rt.key(KeyEvent {
        key: Key::Left,
        mods: Mods::default(),
    });
    settle(&mut rt);
    assert!(!crate::workspace::files_tab(&rt.state));
    assert_eq!(rt.presented_focus_key(), Some("right-panel-tab-status"));

    rt.key(KeyEvent {
        key: Key::Right,
        mods: Mods::default(),
    });
    settle(&mut rt);
    assert!(crate::workspace::files_tab(&rt.state));
    assert_eq!(rt.presented_focus_key(), Some("right-panel-tab-files"));

    rt.key(KeyEvent {
        key: Key::Home,
        mods: Mods::default(),
    });
    settle(&mut rt);
    assert_eq!(rt.presented_focus_key(), Some("right-panel-tab-status"));

    rt.key(KeyEvent {
        key: Key::End,
        mods: Mods::default(),
    });
    settle(&mut rt);
    assert_eq!(rt.presented_focus_key(), Some("right-panel-tab-files"));
}

#[test]
fn open_project_without_session_displays_zero_used_and_placeholder_available() {
    let mut s = init();
    fixture(&mut s);
    let project = s.screen.launcher().unwrap().project.clone().unwrap();
    s.workspace = Some(crate::workspace::Ui::new());
    crate::workspace::opened(&mut s, &project);
    s.phase = Phase::Ready;
    s.chat_title.clear();
    s.messages.clear();
    s.agent = None;

    let mut rt = Runtime::new(s, english, (1280.0, 800.0), Env::new(true, 1.0));
    settle(&mut rt);

    let elements = rt.elements();
    let meter = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("context-meter"))
        .expect("context-meter must appear for an open project even before selecting a session");
    assert!(meter.help.is_some());
    let meter_values = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("context-meter-values"))
        .expect("context-meter-values mounted");
    let prefix = format!("{}/", meter_values.path);
    let values_text: Vec<&str> = elements
        .iter()
        .filter(|el| el.path.starts_with(&prefix))
        .filter_map(|el| el.text.as_deref())
        .collect();
    assert!(
        values_text.contains(&"0") && values_text.contains(&"--"),
        "idle project header must show 0 used and -- available: {values_text:?}"
    );
}

#[test]
fn context_meter_resolves_catalog_model_limit_and_never_falls_back_to_cumulative_session_usage() {
    // Production /api/session/{id} returns model without limit and cumulative lifetime session tokens.
    let model = json!({
        "id": "claude-fable-5-2",
        "providerID": "claude-agent",
        "variant": "high"
    });
    let mut s = project_state(model);
    s.messages.clear();
    if let Some(agent) = s.agent.as_mut() {
        agent.usage = Some(crate::content::Usage {
            input: 668_549,
            output: 1_843_682,
            reasoning: 775_748,
            cache_read: 1_390_046_470,
            cache_write: 30_345_125,
            cost: 0.0,
        });
        agent.models = vec![crate::agent_api::Model {
            reference: json!({
                "id": "claude-fable-5-2",
                "providerID": "claude-agent",
                "variant": "high"
            }),
            label: "claude-agent · Fable 5.2 · high".into(),
            included: true,
            limit: Some(crate::agent_api::ModelLimit {
                input: None,
                context: Some(1_000_000),
                output: Some(0),
            }),
        }];
    }

    let mut rt = Runtime::new(s, english, (1280.0, 800.0), Env::new(true, 1.0));
    settle(&mut rt);

    let elements = rt.elements();
    let meter_values = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("context-meter-values"))
        .expect("context-meter-values mounted");
    let prefix = format!("{}/", meter_values.path);
    let values_text: Vec<&str> = elements
        .iter()
        .filter(|el| el.path.starts_with(&prefix))
        .filter_map(|el| el.text.as_deref())
        .collect();
    assert!(
        values_text.contains(&"0") && values_text.contains(&"1.0M"),
        "before history loads, context meter must show 0 used (not cumulative 1.4B) and 1.0M catalog limit: {values_text:?}"
    );

    // Once history loads, context meter reflects the last non-zero assistant step (ignoring trailing 0-token step).
    rt.update(|state, _| {
        state.messages.push(
            crate::history::decode_message(&json!({
                "id": "m-prev",
                "type": "assistant",
                "time": { "completed": 1 },
                "tokens": { "input": 100_000, "output": 14_000, "cache": { "read": 350_000, "write": 0 } },
                "cost": 0.0,
                "content": [{ "type": "text", "text": "Previous reply" }]
            }))
            .unwrap()
            .into(),
        );
        state.messages.push(
            crate::history::decode_message(&json!({
                "id": "m-live",
                "type": "assistant",
                "tokens": { "input": 0, "output": 0 },
                "cost": 0.0,
                "content": []
            }))
            .unwrap()
            .into(),
        );
    });
    settle(&mut rt);

    let elements = rt.elements();
    let meter_values = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("context-meter-values"))
        .expect("context-meter-values mounted");
    let prefix = format!("{}/", meter_values.path);
    let values_text: Vec<&str> = elements
        .iter()
        .filter(|el| el.path.starts_with(&prefix))
        .filter_map(|el| el.text.as_deref())
        .collect();
    assert!(
        values_text.contains(&"464K") && values_text.contains(&"1.0M"),
        "loaded history must display 464K used and 1.0M available: {values_text:?}"
    );
}

#[test]
fn resizing_between_desktop_and_mobile_reanchors_filters_and_drops_overflow_modal() {
    let model = json!({
        "id": "model-a",
        "providerID": "provider-a",
        "limit": { "context": 100000 }
    });
    let s = project_state(model);
    let mut rt = Runtime::new(s, english, (411.0, 914.0), Env::new(true, 1.0));
    settle(&mut rt);

    // Open overflow menu on mobile, then resize to desktop: no invisible modal should stay mounted.
    let (mx, my) = rt.find("session-header-actions-menu").unwrap();
    rt.pointer_down(mx, my);
    rt.pointer_up(mx, my);
    settle(&mut rt);
    assert!(rt.find("session-header-actions-popover").is_some());

    rt.set_viewport((1280.0, 800.0), 1.0);
    settle(&mut rt);
    assert!(
        rt.find("session-header-actions-popover").is_none(),
        "overflow menu modal must unmount when resizing from mobile to desktop"
    );
    assert!(
        rt.find("transcript-filters-trigger").is_some(),
        "desktop Message content trigger must be interactive immediately after resize"
    );

    // Open Message content on desktop, resize to mobile -> re-anchored visibly under overflow trigger.
    let (fx, fy) = rt.find("transcript-filters-trigger").unwrap();
    rt.pointer_down(fx, fy);
    rt.pointer_up(fx, fy);
    settle(&mut rt);
    assert!(rt.find("transcript-filters").is_some());

    rt.set_viewport((411.0, 914.0), 1.0);
    settle(&mut rt);
    let mobile_popup = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("transcript-filters"))
        .expect("Message content popover must remain mounted after desktop->mobile resize");
    assert!(
        mobile_popup.rect[2] > 100.0
            && mobile_popup.rect[3] > 100.0
            && mobile_popup.rect[0] >= 0.0
            && mobile_popup.rect[0] + mobile_popup.rect[2] <= 411.5,
        "re-anchored mobile popover ({:?}) must stay visible inside 411px viewport",
        mobile_popup.rect
    );

    // Resize back to desktop -> re-anchored visibly inside conversation bounds.
    rt.set_viewport((1280.0, 800.0), 1.0);
    settle(&mut rt);
    let elements = rt.elements();
    let header = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("session-header"))
        .unwrap();
    let desktop_popup = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("transcript-filters"))
        .expect("Message content popover must remain mounted after mobile->desktop resize");
    assert!(
        desktop_popup.rect[2] > 100.0
            && desktop_popup.rect[3] > 100.0
            && desktop_popup.rect[0] >= header.rect[0] - 0.5
            && desktop_popup.rect[0] + desktop_popup.rect[2]
                <= header.rect[0] + header.rect[2] + 0.5,
        "re-anchored desktop popover ({:?}) must stay inside conversation header ({:?})",
        desktop_popup.rect,
        header.rect
    );
}

#[test]
fn mobile_overflow_menu_keyboard_opens_and_focuses_first_and_last_items() {
    let model = json!({
        "id": "model-a",
        "providerID": "provider-a",
        "limit": { "context": 100000 }
    });
    let s = project_state(model);
    let mut rt = Runtime::new(s, english, (411.0, 914.0), Env::new(true, 1.0));
    settle(&mut rt);

    rt.update(|_, tx| tx.focus("session-header-actions-menu", true));
    settle(&mut rt);
    rt.key(KeyEvent {
        key: Key::Down,
        mods: Mods::default(),
    });
    settle(&mut rt);
    assert!(rt.find("session-header-actions-popover").is_some());
    assert!(
        rt.elements()
            .iter()
            .any(|el| el.key.as_deref() == Some("header-menu-command-palette") && el.focused),
        "Down arrow on overflow trigger must focus first menuitem"
    );

    // Arrow navigation inside the open menu moves across items and wraps around.
    rt.key(KeyEvent {
        key: Key::Down,
        mods: Mods::default(),
    });
    settle(&mut rt);
    assert!(
        rt.elements()
            .iter()
            .any(|el| el.key.as_deref() == Some("header-menu-transcript-filters") && el.focused),
        "Down arrow inside open overflow menu must advance focus to next menuitem"
    );
    rt.key(KeyEvent {
        key: Key::Down,
        mods: Mods::default(),
    });
    settle(&mut rt);
    assert!(
        rt.elements()
            .iter()
            .any(|el| el.key.as_deref() == Some("header-menu-rename-tab") && el.focused),
        "Down arrow inside open overflow menu must advance focus to last menuitem"
    );
    rt.key(KeyEvent {
        key: Key::Down,
        mods: Mods::default(),
    });
    settle(&mut rt);
    assert!(
        rt.elements()
            .iter()
            .any(|el| el.key.as_deref() == Some("header-menu-command-palette") && el.focused),
        "Down arrow from last menuitem must wrap focus to first menuitem"
    );

    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    settle(&mut rt);
    assert!(rt.find("session-header-actions-popover").is_none());

    rt.update(|_, tx| tx.focus("session-header-actions-menu", true));
    settle(&mut rt);
    rt.key(KeyEvent {
        key: Key::Up,
        mods: Mods::default(),
    });
    settle(&mut rt);
    assert!(rt.find("session-header-actions-popover").is_some());
    assert!(
        rt.elements()
            .iter()
            .any(|el| el.key.as_deref() == Some("header-menu-rename-tab") && el.focused),
        "Up arrow on overflow trigger must focus last available menuitem"
    );

    // Activating Command palette from the mobile overflow menu must return focus to the overflow trigger on Escape.
    rt.key(KeyEvent {
        key: Key::Down,
        mods: Mods::default(),
    });
    settle(&mut rt);
    assert!(
        rt.elements()
            .iter()
            .any(|el| el.key.as_deref() == Some("header-menu-command-palette") && el.focused),
        "Down arrow from last menuitem wraps to Command palette"
    );
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    settle(&mut rt);
    assert!(
        rt.find("command-palette-query").is_some(),
        "Enter on Command palette item must open Command palette"
    );
    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    settle(&mut rt);
    assert!(
        rt.find("command-palette-query").is_none(),
        "Escape must close Command palette"
    );
    assert!(
        rt.elements()
            .iter()
            .any(|el| el.key.as_deref() == Some("session-header-actions-menu") && el.focused),
        "closing Command palette opened from mobile overflow menu must return focus to session-header-actions-menu"
    );
}

#[test]
fn parked_reader_failure_with_online_stream_leaves_connecting_phase() {
    use crate::transport::Event;
    let model = json!({ "id": "m", "providerID": "p" });
    let mut s = project_state(model);
    s.incoming = None;
    let mut agent = crate::agent::Ui::new(crate::agent::Handle::test_for_session("ses_1"));
    agent.online = true;
    agent.known = true;
    agent.running = false;
    s.agent = Some(agent);
    let (reader, lane) = crate::chat::reader::Reader::fixture_open();
    s.reader = Some(reader);
    s.phase = Phase::Loading;
    s.stream_offline = true;
    s.conversation_stream_connected = true;
    lane.events.try_send((0, 0, Event::Failed)).unwrap();
    assert!(crate::chat::events::poll_chat(&mut s, 16));
    assert!(s.history_error);
    assert!(!s.stream_offline);
    assert!(
        s.phase == Phase::Ready,
        "parked reader failure while SSE stream and agent are online must not stay stuck on Connecting"
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn tr27_returning_to_visited_session_keeps_cached_messages_gauge_and_connected_indicator() {
    fn french(s: &State, cx: &mut Cx<State>) -> El {
        strings::with_locale("fr", || crate::view(s, cx))
    }

    let model = json!({
        "id": "claude-opus",
        "providerID": "anthropic",
        "limit": { "context": 1_000_000 }
    });
    let mut s = project_state(model);
    let (attested, _server_hold) = crate::platform::block_on(async {
        let http = crate::files::test_http::Http::new().await;
        let backend = http.backend.clone();
        let (hold, live) = codenomad_client::bounded::<()>(1);
        crate::platform::spawn(async move {
            while let Some(mut req) =
                codenomad_client::runtime::until_closed(&hold, http.accept()).await
            {
                let hold = hold.clone();
                crate::platform::spawn(async move {
                    let path = req
                        .header
                        .lines()
                        .next()
                        .and_then(|line| line.split_whitespace().nth(1))
                        .and_then(|raw| raw.split('?').next())
                        .unwrap_or("");
                    if path == "/api/meta" {
                        let _ = req
                            .try_reply(
                                200,
                                json!({"apiContract":1,"serverId":"header-cache","capabilities":["history-prefetch"]}),
                            )
                            .await;
                    } else if path == "/api/events" {
                        req.send_open(
                            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n",
                            b"data: {\"type\":\"instance.eventStatus\",\"instanceId\":\"owned\",\"status\":\"connected\"}\n\n",
                        )
                        .await;
                        codenomad_client::runtime::until_closed(
                            &hold,
                            std::future::pending::<()>(),
                        )
                        .await;
                    } else {
                        codenomad_client::runtime::until_closed(
                            &hold,
                            std::future::pending::<()>(),
                        )
                        .await;
                    }
                });
            }
        });
        backend.attest_server().await.unwrap();
        (backend, live)
    });
    let backend_a = crate::backend::Backend {
        workspace: "header-windows".into(),
        session: "ses_android".into(),
        session_directory: Some("/repo".into()),
        ..attested
    };
    let backend_b = crate::backend::Backend {
        session: "ses_other".into(),
        ..backend_a.clone()
    };
    crate::workspace::bound(&mut s, &backend_a);
    s.transcript_display
        .bind(&backend_a.base, &backend_a.workspace, &backend_a.session);
    s.messages.clear();
    s.messages.push(
        crate::history::decode_message(&json!({
            "id": "m-android-1",
            "type": "assistant",
            "time": { "completed": 1 },
            "tokens": { "input": 779_000, "output": 0 },
            "cost": 0.0,
            "content": [{ "type": "text", "text": "Rune android history" }]
        }))
        .unwrap()
        .into(),
    );
    let stamp = "a".repeat(64);
    let fence = backend_a.history_fence();
    let scope = crate::chat::session_cache::Scope::new(&backend_a, "/repo", &stamp).unwrap();
    let (mut reader, _lane) = crate::chat::reader::Reader::fixture_open();
    reader.install(false);
    reader.snapshot_scope = Some(Box::new((scope, fence.clone())));
    s.reader = Some(reader);

    let mut rt = Runtime::new(s, french, (1280.0, 800.0), Env::new(true, 1.0));
    settle(&mut rt);

    // Switch A -> B: captures A's display snapshot and keeps header connected while B loads.
    rt.update(|state, tx| {
        crate::launcher::bind_restored_for_test(
            state,
            backend_b.clone(),
            "Other session".into(),
            "root",
            None,
            tx,
        );
    });
    settle(&mut rt);
    assert!(rt.state.phase == Phase::Loading);
    assert!(rt.state.messages.is_empty());

    // Simulate B settling as Ready with its own message, then return B -> A.
    rt.update(|state, _| {
        state.phase = Phase::Ready;
        state.loading_from_connected_workspace = false;
        state.messages.push(
            crate::history::decode_message(&json!({
                "id": "m-other-1",
                "type": "assistant",
                "time": { "completed": 2 },
                "tokens": { "input": 10_000, "output": 0 },
                "cost": 0.0,
                "content": [{ "type": "text", "text": "Other content" }]
            }))
            .unwrap()
            .into(),
        );
    });
    rt.update(|state, tx| {
        crate::launcher::bind_restored_for_test(
            state,
            backend_a.clone(),
            "Rune android".into(),
            "root",
            Some((fence, stamp)),
            tx,
        );
    });
    settle(&mut rt);

    // While Phase::Loading awaits authoritative ReaderSync:
    // 1. Thread is immediately populated from the bounded display snapshot (no empty flash).
    assert!(rt.state.phase == Phase::Loading);
    assert_eq!(rt.state.messages.len(), 1);
    assert_eq!(rt.state.messages[0].id, "m-android-1");

    // 2. Context meter immediately shows 779K / 1.0M instead of 0 / 1.0M.
    let elements = rt.elements();
    let meter_values = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("context-meter-values"))
        .expect("context-meter-values mounted");
    let prefix = format!("{}/", meter_values.path);
    let values_text: Vec<&str> = elements
        .iter()
        .filter(|el| el.path.starts_with(&prefix))
        .filter_map(|el| el.text.as_deref())
        .collect();
    assert!(
        values_text.contains(&"779K") && values_text.contains(&"1.0M"),
        "TR27 return must preserve cached 779K / 1.0M gauge while loading: {values_text:?}"
    );

    // 3. Header connection status stays "Connecté" (never flashes "Connexion...").
    let conn = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("connection-status"))
        .expect("connection-status mounted");
    assert_eq!(
        conn.label.as_deref(),
        Some("Connecté"),
        "TR27 live-workspace session return must stay Connecté instead of flashing Connexion..."
    );
    assert_eq!(conn.help.as_deref(), Some("Connecté"));
    let tree = rt.accessibility_json().to_string();
    assert!(
        !tree.contains("Connexion..."),
        "TR27 live-workspace session return must not flash Connexion...: {tree}"
    );
}
