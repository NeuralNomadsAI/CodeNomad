use super::{Backend, Project, Session, bounded};
use crate::{Phase, State, files::test_http::Http};
use rune::{Env, Runtime};
use serde_json::json;
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[derive(Clone, Default)]
struct Gates {
    placement: Arc<Mutex<Option<codenomad_client::Receiver<()>>>>,
    window: Arc<Mutex<Option<codenomad_client::Receiver<()>>>>,
    events: Arc<Mutex<Vec<(&'static str, Instant)>>>,
}

impl Gates {
    fn record(&self, tag: &'static str) {
        self.events.lock().unwrap().push((tag, Instant::now()));
    }

    fn count_after(&self, tag: &str, since: Instant) -> usize {
        self.events
            .lock()
            .unwrap()
            .iter()
            .filter(|(k, at)| *k == tag && *at >= since)
            .count()
    }
}

fn session_record(id: &str) -> serde_json::Value {
    json!({
        "id": id,
        "projectID": "prj-ux",
        "location": { "directory": "/private" },
        "title": id,
        "model": { "providerID": "fixture", "id": "fixture" },
        "time": { "created": 1 }
    })
}

fn numbered_messages(prefix: &str, count: usize) -> Vec<serde_json::Value> {
    (0..count)
        .map(|i| {
            let id = format!("{prefix}-{i:02}");
            if i % 2 == 0 {
                json!({
                    "id": id,
                    "type": "user",
                    "time": { "created": 1_700_000_000_000u64 + (i as u64) * 1000 },
                    "text": format!("{prefix} user turn {i:02} with enough text to occupy multiple lines in the transcript viewport.")
                })
            } else {
                json!({
                    "id": id,
                    "type": "assistant",
                    "agent": "build",
                    "model": { "providerID": "fixture", "id": "fixture" },
                    "time": {
                        "created": 1_700_000_000_000u64 + (i as u64) * 1000,
                        "completed": 1_700_000_000_500u64 + (i as u64) * 1000
                    },
                    "content": [
                        {
                            "type": "text",
                            "text": format!("{prefix} assistant reply {i:02} describing details cleanly across the visible reading area.")
                        }
                    ]
                })
            }
        })
        .collect()
}

async fn ux_fixture(
    gates: Gates,
) -> (
    Backend,
    codenomad_client::Receiver<()>,
    codenomad_client::Sender<serde_json::Value>,
) {
    let http = Http::new().await;
    let backend = http.backend.clone();
    let (hold, live) = bounded(1);
    let (events, incoming) = bounded::<serde_json::Value>(8);
    let warm_rows = Arc::new(numbered_messages("warm", 24));
    let cold_rows = Arc::new(numbered_messages("cold", 36));
    crate::platform::spawn(async move {
        while let Some(mut request) =
            codenomad_client::runtime::until_closed(&hold, http.accept()).await
        {
            let hold = hold.clone();
            let gates = gates.clone();
            let incoming = incoming.clone();
            let warm_rows = warm_rows.clone();
            let cold_rows = cold_rows.clone();
            crate::platform::spawn(async move {
                let line = request.header.lines().next().unwrap();
                let target = line.split_whitespace().nth(1).unwrap();
                let (path, query) = target.split_once('?').unwrap_or((target, ""));
                let header = request.header.to_ascii_lowercase();
                if path == "/api/events" {
                    request
                        .send_open(
                            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n",
                            b"data: {\"type\":\"instance.eventStatus\",\"instanceId\":\"owned\",\"status\":\"connected\"}\n\n",
                        )
                        .await;
                    while let Some(Ok(frame)) =
                        codenomad_client::runtime::until_closed(&hold, incoming.recv()).await
                    {
                        request
                            .send_open("", format!("data: {frame}\n\n").as_bytes())
                            .await;
                    }
                    return;
                }
                if path.ends_with("/session-history/window")
                    || path.ends_with("/session-history/outline")
                {
                    let outline = path.ends_with("/outline");
                    let id = request.body["sessionID"].as_str().unwrap();
                    if id == "ses-obs-child" {
                        gates.record("child-read");
                    }
                    if !outline {
                        gates.record("window");
                        let gate = gates.window.lock().unwrap().clone();
                        if let Some(gate) = gate
                            && codenomad_client::runtime::until_closed(&hold, gate.recv())
                                .await
                                .is_none()
                        {
                            return;
                        }
                    }
                    let rows = match id {
                        "ses-warm" => (*warm_rows).clone(),
                        "ses-cold" => (*cold_rows).clone(),
                        "ses-usage-a" => vec![
                            json!({
                                "id": "ua-00",
                                "type": "user",
                                "time": { "created": 1_700_000_000_000u64 },
                                "text": "Departing prompt"
                            }),
                            json!({
                                "id": "ua-01",
                                "type": "assistant",
                                "agent": "build",
                                "model": { "providerID": "fixture", "id": "fixture" },
                                "time": { "created": 1_700_000_001_000u64, "completed": 1_700_000_001_500u64 },
                                "cost": 42.50,
                                "tokens": { "input": 99999, "output": 88888, "reasoning": 0, "cache": { "read": 0, "write": 0 } },
                                "content": [
                                    { "type": "text", "text": "Departing assistant reply with expensive usage" }
                                ]
                            }),
                        ],
                        "ses-usage-b" => vec![
                            json!({
                                "id": "ub-00",
                                "type": "user",
                                "time": { "created": 1_700_000_002_000u64 },
                                "text": "Incoming warm prompt",
                                "content": [
                                    { "type": "text", "text": "Incoming warm prompt" },
                                    {
                                        "type": "file",
                                        "id": "file-ub-00",
                                        "filename": "notes.txt",
                                        "mime": "text/plain",
                                        "url": "data:text/plain;base64,aGVsbG8="
                                    }
                                ]
                            }),
                            json!({
                                "id": "ub-01",
                                "type": "assistant",
                                "agent": "build",
                                "model": { "providerID": "fixture", "id": "fixture" },
                                "time": { "created": 1_700_000_003_000u64, "completed": 1_700_000_003_500u64 },
                                "cost": 0.01,
                                "tokens": { "input": 123, "output": 45, "reasoning": 0, "cache": { "read": 0, "write": 0 } },
                                "content": [
                                    { "type": "text", "text": "Incoming warm assistant reply" }
                                ]
                            }),
                        ],
                        "ses-obs-a" => vec![
                            json!({
                                "id": "oa-00",
                                "type": "user",
                                "time": { "created": 1_700_000_000_000u64 },
                                "text": "Departing session with image tool output"
                            }),
                            json!({
                                "id": "oa-01",
                                "type": "assistant",
                                "agent": "build",
                                "model": { "providerID": "fixture", "id": "fixture" },
                                "time": { "created": 1_700_000_001_000u64, "completed": 1_700_000_001_500u64 },
                                "content": [
                                    {
                                        "type": "tool",
                                        "id": "depart-img",
                                        "name": "mcp",
                                        "state": {
                                            "status": "completed",
                                            "content": [
                                                {
                                                    "type": "file",
                                                    "name": "shot.png",
                                                    "mime": "image/png",
                                                    "uri": "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="
                                                }
                                            ]
                                        }
                                    },
                                    { "type": "text", "text": "Departing session output ready" }
                                ]
                            }),
                        ],
                        "ses-obs-b" => vec![
                            json!({
                                "id": "ob-00",
                                "type": "user",
                                "time": { "created": 1_700_000_002_000u64 },
                                "text": "Incoming warm prompt with attachment",
                                "content": [
                                    { "type": "text", "text": "Incoming warm prompt with attachment" },
                                    {
                                        "type": "file",
                                        "id": "img-ob-00",
                                        "filename": "attach.png",
                                        "mime": "image/png",
                                        "url": "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="
                                    }
                                ]
                            }),
                            json!({
                                "id": "ob-01",
                                "type": "assistant",
                                "agent": "build",
                                "model": { "providerID": "fixture", "id": "fixture" },
                                "time": { "created": 1_700_000_003_000u64, "completed": 1_700_000_003_500u64 },
                                "content": [
                                    {
                                        "type": "tool",
                                        "id": "task-ob",
                                        "name": "task",
                                        "state": {
                                            "status": "running",
                                            "input": { "prompt": "Inspect warm child" },
                                            "metadata": { "sessionId": "ses-obs-child", "status": "running" },
                                            "time": { "start": 1_700_000_003_100u64 }
                                        }
                                    },
                                    {
                                        "type": "tool",
                                        "id": "r0",
                                        "name": "read",
                                        "state": { "status": "completed", "input": { "filePath": "a.rs" } }
                                    },
                                    {
                                        "type": "tool",
                                        "id": "r1",
                                        "name": "read",
                                        "state": { "status": "completed", "input": { "filePath": "b.rs" } }
                                    },
                                    {
                                        "type": "text",
                                        "text": "Preview prose referencing local image:\n\n![shot](shot.png)"
                                    }
                                ]
                            }),
                        ],
                        _ => vec![json!({
                            "id": "a-00",
                            "type": "user",
                            "time": { "created": 1_700_000_000_000u64 },
                            "text": "Anchor session message"
                        })],
                    };
                    let value = if outline {
                        json!({"status": "outline", "rows": []})
                    } else {
                        json!({
                            "status": "window",
                            "messages": rows,
                            "older": null,
                            "newer": null,
                            "latest": true
                        })
                    };
                    let row = session_record(id);
                    let scope = json!([
                        row["id"],
                        row["projectID"],
                        row["location"]["directory"],
                        row["revert"]
                    ]);
                    let stamp = if header.contains("x-codenomad-history-placement: 1") {
                        let digest = codenomad_client::speech::sha256_bytes_hex(
                            scope.to_string().as_bytes(),
                        );
                        format!("X-CodeNomad-History-Placement: {digest}\r\n")
                    } else {
                        String::new()
                    };
                    let body = value.to_string();
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
                        {stamp}Content-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    request.send(&head, body.as_bytes()).await;
                    return;
                }
                if let Some(rest) = path.rsplit_once("/api/session/").map(|(_, r)| r)
                    && let Some(id) = rest.strip_suffix("/message")
                    && !id.contains('/')
                {
                    gates.record("fast-tail");
                    let limit = query
                        .split('&')
                        .find_map(|pair| pair.strip_prefix("limit="))
                        .and_then(|v| v.parse::<usize>().ok())
                        .unwrap_or(12);
                    let source = match id {
                        "ses-cold" => Some(&*cold_rows),
                        "ses-warm" => Some(&*warm_rows),
                        _ => None,
                    };
                    let value = if let Some(rows) = source {
                        let tail: Vec<_> = rows.iter().rev().take(limit).cloned().collect();
                        let has_older = rows.len() > tail.len();
                        json!({
                            "data": tail,
                            "cursor": if has_older { json!({"next": "cur-older"}) } else { json!({}) }
                        })
                    } else {
                        json!({"data": [], "cursor": {}})
                    };
                    let body = value.to_string();
                    request
                        .send(
                            &format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                body.len()
                            ),
                            body.as_bytes(),
                        )
                        .await;
                    return;
                }
                let value = if path == "/api/meta" {
                    json!({
                        "apiContract": 1,
                        "serverId": "ux-switch-fixture",
                        "capabilities": ["history-prefetch", "conversation-permissions", "missions"]
                    })
                } else if path == "/api/panel-scripts" {
                    json!([])
                } else if path.ends_with("/instance/api/session") {
                    let rows = [
                        "ses-a",
                        "ses-warm",
                        "ses-cold",
                        "ses-usage-a",
                        "ses-usage-b",
                        "ses-obs-a",
                        "ses-obs-b",
                    ]
                    .map(session_record);
                    json!({
                        "data": rows,
                        "cursor": {}
                    })
                } else if let Some(id) = path.rsplit_once("/api/session/").map(|(_, id)| id)
                    && !id.contains('/')
                    && id.starts_with("ses-")
                {
                    if id == "ses-obs-child" {
                        gates.record("child-read");
                    }
                    if header.contains("x-codenomad-session-placement: 1") {
                        gates.record("placement");
                        let gate = gates.placement.lock().unwrap().clone();
                        if let Some(gate) = gate
                            && codenomad_client::runtime::until_closed(&hold, gate.recv())
                                .await
                                .is_none()
                        {
                            return;
                        }
                    }
                    json!({"data": session_record(id)})
                } else if path.ends_with("/api/status") {
                    json!({"data": {}})
                } else {
                    json!({"data": []})
                };
                let body = value.to_string();
                request
                    .send(
                        &format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        ),
                        body.as_bytes(),
                    )
                    .await;
            });
        }
    });
    (backend, live, events)
}

fn ux_state(backend: &Backend) -> (State, Backend) {
    let project = Project {
        id: "owned".into(),
        path: "/private".into(),
        temporary: false,
    };
    let mut state = crate::init();
    crate::gallery::shell::fixture(&mut state);
    crate::settings::fixture_transcript(&mut state, json!({}));
    let mut ui = crate::workspace::Ui::new();
    ui.fixture_ready();
    state.workspace = Some(ui);
    crate::workspace::opened(&mut state, &project);
    let launcher = state.screen.launcher_mut().unwrap();
    launcher.connection = Some(backend.clone());
    launcher.project = Some(project.clone());
    launcher.sessions = [
        "ses-a",
        "ses-warm",
        "ses-cold",
        "ses-usage-a",
        "ses-usage-b",
        "ses-obs-a",
        "ses-obs-b",
    ]
    .into_iter()
    .map(|id| Session {
        id: id.into(),
        title: id.into(),
    })
    .collect();
    super::connection::watch_catalogue(launcher);
    let initial = Backend {
        workspace: project.id.clone(),
        session: "ses-a".into(),
        session_directory: Some(project.path.clone()),
        ..backend.clone()
    };
    crate::workspace::bound_with_adopt(&mut state, &initial, false);
    state
        .transcript_display
        .bind(&initial.base, &initial.workspace, &initial.session);
    crate::files::bind(&mut state, &initial);
    state.phase = Phase::Ready;
    state.show_chat();
    (state, initial)
}

#[test]
fn selection_cancelled_mission_does_not_discard_next_creation() {
    crate::platform::block_on(async {
        let gates = Gates::default();
        let (_hold, gate) = bounded(1);
        *gates.placement.lock().unwrap() = Some(gate);
        let (backend, _server, _frames) = ux_fixture(gates).await;
        backend.attest_server().await.unwrap();
        let (mut s, _) = ux_state(&backend);
        let mut tx = rune::Tx::default();
        super::choose_mission_conversation(&mut s, "ses-warm".into(), Some((1, 1)), None, &mut tx);
        assert_eq!(
            super::pending_selection(&s).map(|(id, _)| id),
            Some("ses-warm")
        );
        super::choose(&mut s, "ses-a".into(), &mut tx);
        assert!(!super::selection_pending(&s));

        // The Mission panel is gone when the unrelated creation completes.
        super::search::deliver_created_fixture(&mut s, "ses-new", "New", false);
        assert_eq!(crate::workspace::active_session(&s), Some("ses-new"));
    });
}

#[test]
fn warm_session_switch_paints_frame_zero_synchronously_preserves_scroll_and_reconciles_silently() {
    crate::platform::block_on(async {
        let gates = Gates::default();
        let (backend, _server, _frames) = ux_fixture(gates.clone()).await;
        backend.attest_server().await.unwrap();
        let (mut state, initial) = ux_state(&backend);
        crate::git::connected_placed(&mut state, &initial, "root");
        crate::transport::start_bound_at(&mut state, initial, None, false, None, None);
        let mut rt = Runtime::new(state, crate::view, (1400.0, 900.0), Env::new(false, 1.0));
        let start = Instant::now();
        let pump = |rt: &mut Runtime<State>| {
            rt.update_if(|s, tx| crate::poll(s, start.elapsed().as_secs_f64(), tx));
            rt.frame(1.0 / 60.0);
        };

        // Visit ses-warm first and settle its 24 hydrated messages.
        rt.update(|s, tx| super::choose(s, "ses-warm".into(), tx));
        let deadline = Instant::now() + Duration::from_secs(20);
        while crate::workspace::active_session(&rt.state) != Some("ses-warm")
            || rt.state.messages.len() != 24
            || rt
                .state
                .reader
                .as_ref()
                .is_none_or(|reader| reader.provisional() || !reader.has_visible_window())
            || rt.find("history").is_none()
        {
            pump(&mut rt);
            assert!(Instant::now() < deadline, "could not settle ses-warm");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        for _ in 0..3 {
            rt.frame(1.0 / 60.0);
        }

        // Scroll up inside ses-warm so a mid-history message is anchored (not bottom).
        for _ in 0..8 {
            rt.wheel(700.0, 420.0, 180.0);
            rt.frame(1.0 / 60.0);
        }
        assert_eq!(
            rt.scroll_at_bottom("history"),
            Some(false),
            "ses-warm must be scrolled away from bottom before switching away"
        );
        let bounds = rt.state.tool_diff_preferences.history_bounds.get();
        let saved_bookmark = rt
            .state
            .reader
            .as_ref()
            .unwrap()
            .bookmark_at(rt.state.transcript_display.reading(), bounds);
        assert!(
            matches!(
                saved_bookmark,
                crate::chat::reading::Bookmark::Message { .. }
            ),
            "expected a mid-history message bookmark, got {saved_bookmark:?}"
        );

        // Switch away to ses-a so ses-warm is cached in memory with its bookmark.
        rt.update(|s, tx| super::choose(s, "ses-a".into(), tx));
        let deadline = Instant::now() + Duration::from_secs(20);
        while crate::workspace::active_session(&rt.state) != Some("ses-a")
            || rt
                .state
                .reader
                .as_ref()
                .is_none_or(|reader| reader.provisional() || !reader.has_visible_window())
        {
            pump(&mut rt);
            assert!(Instant::now() < deadline, "could not settle ses-a");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        // Hold BOTH placement and history window behind gates so Frame 0 runs before any HTTP reply.
        let (release_placement, placement_gate) = bounded(1);
        let (release_window, window_gate) = bounded(1);
        *gates.placement.lock().unwrap() = Some(placement_gate);
        *gates.window.lock().unwrap() = Some(window_gate);

        let switched = Instant::now();
        rt.update(|s, tx| super::choose(s, "ses-warm".into(), tx));
        assert_eq!(
            super::pending_selection(&rt.state).map(|(id, _)| id),
            Some("ses-warm"),
            "placement is gated so pending_selection must be active on Frame 0"
        );
        assert!(
            super::pending_warm_preview(&rt.state).is_some(),
            "warm snapshot must be available synchronously on Frame 0"
        );

        // Frame 0: paint immediately while placement is still blocked!
        rt.frame(1.0 / 60.0);
        assert!(
            rt.find("history-loading-skeleton").is_none(),
            "warm session switch must never flash a loading skeleton or blank screen"
        );
        assert!(
            rt.find("pending-composer-shell").is_some(),
            "composer chrome must remain painted during warm Frame 0"
        );
        let frame0_a11y = rt.accessibility_json().to_string();
        assert!(
            frame0_a11y.contains("warm user turn") || frame0_a11y.contains("warm assistant reply"),
            "warm session hydrated messages must paint synchronously on Frame 0"
        );
        assert_eq!(
            gates.count_after("fast-tail", switched),
            0,
            "warm session switch must not issue a redundant fast-tail request"
        );

        // Release placement while keeping /session-history/window gated.
        drop(release_placement);
        let deadline = Instant::now() + Duration::from_secs(20);
        while crate::workspace::active_session(&rt.state) != Some("ses-warm") {
            pump(&mut rt);
            assert!(Instant::now() < deadline, "placement did not bind ses-warm");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(rt.state.messages.len(), 24);
        assert!(
            rt.state.transcript_display.messages.backend().is_some(),
            "backend metadata handle must be seeded immediately on bind_at"
        );
        assert_eq!(
            rt.state.reader.as_ref().unwrap().bookmark(),
            &saved_bookmark,
            "warm restore must preserve the saved mid-history bookmark on bind_at"
        );
        let warm_ptrs: Vec<usize> = rt
            .state
            .messages
            .iter()
            .map(|row| Arc::as_ptr(row) as usize)
            .collect();

        // Release authoritative window and verify silent reconciliation with Arc reuse.
        drop(release_window);
        let deadline = Instant::now() + Duration::from_secs(20);
        while rt
            .state
            .reader
            .as_ref()
            .is_none_or(|reader| reader.provisional() || !reader.has_visible_window())
        {
            pump(&mut rt);
            assert!(Instant::now() < deadline, "ses-warm did not reconcile");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let settled_ptrs: Vec<usize> = rt
            .state
            .messages
            .iter()
            .map(|row| Arc::as_ptr(row) as usize)
            .collect();
        assert_eq!(
            settled_ptrs, warm_ptrs,
            "unchanged warm reconciliation must reuse existing Arc<Message> rows without reflow"
        );
        assert_eq!(
            rt.scroll_at_bottom("history"),
            Some(false),
            "warm reconciliation must keep the restored mid-history scroll position"
        );
    });
}

#[test]
fn cold_session_switch_shows_non_black_skeleton_streams_fast_tail_and_backfills_without_scroll_jump()
 {
    crate::platform::block_on(async {
        let gates = Gates::default();
        let (backend, _server, _frames) = ux_fixture(gates.clone()).await;
        backend.attest_server().await.unwrap();
        let (mut state, initial) = ux_state(&backend);
        crate::git::connected_placed(&mut state, &initial, "root");
        crate::transport::start_bound_at(&mut state, initial, None, false, None, None);
        let mut rt = Runtime::new(state, crate::view, (1400.0, 900.0), Env::new(false, 1.0));
        let start = Instant::now();
        let pump = |rt: &mut Runtime<State>| {
            rt.update_if(|s, tx| crate::poll(s, start.elapsed().as_secs_f64(), tx));
            rt.frame(1.0 / 60.0);
        };

        // Settle ses-a first so SSE hub is active and initial preferences bootstrap has finished.
        rt.update(|s, tx| super::choose(s, "ses-a".into(), tx));
        let deadline = Instant::now() + Duration::from_secs(20);
        while crate::workspace::active_session(&rt.state) != Some("ses-a")
            || rt
                .state
                .reader
                .as_ref()
                .is_none_or(|reader| reader.provisional() || !reader.has_visible_window())
            || rt.find("history").is_none()
        {
            pump(&mut rt);
            assert!(Instant::now() < deadline, "could not settle ses-a");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        // Gate placement AND /session-history/window while /api/session/ses-cold/message responds fast.
        let (release_placement, placement_gate) = bounded(1);
        let (release_window, window_gate) = bounded(1);
        *gates.placement.lock().unwrap() = Some(placement_gate);
        *gates.window.lock().unwrap() = Some(window_gate);

        let switched = Instant::now();
        rt.update(|s, tx| super::choose(s, "ses-cold".into(), tx));
        assert_eq!(
            super::pending_selection(&rt.state).map(|(id, _)| id),
            Some("ses-cold")
        );
        assert!(super::pending_warm_preview(&rt.state).is_none());

        // Frame 0 (cold): non-black loading skeleton + composer shell paint immediately.
        rt.frame(1.0 / 60.0);
        let frame0_els = rt.elements();
        let frame0_keys: Vec<_> = frame0_els.iter().filter_map(|e| e.key.as_deref()).collect();
        assert!(
            rt.find("history-loading-skeleton").is_some(),
            "cold switch Frame 0 must paint the non-black loading skeleton (pending={:?}, warm={}, keys={frame0_keys:?})",
            super::pending_selection(&rt.state),
            super::pending_warm_preview(&rt.state).is_some(),
        );
        assert!(
            rt.find("pending-composer-shell").is_some(),
            "cold switch Frame 0 must paint the bottom composer chrome"
        );

        // Stage 1: release placement while /session-history/window remains gated.
        drop(release_placement);
        let deadline = Instant::now() + Duration::from_secs(20);
        while crate::workspace::active_session(&rt.state) != Some("ses-cold")
            || rt.state.messages.len() != codenomad_client::backend::FAST_TAIL_LIMIT
        {
            pump(&mut rt);
            assert!(
                Instant::now() < deadline,
                "Stage-1 fast tail did not land while /session-history/window was gated"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(
            rt.state.can_older,
            "fast tail must signal older messages exist"
        );
        let reader = rt.state.reader.as_ref().unwrap();
        assert!(reader.provisional());
        assert!(reader.blocks_send());
        assert_eq!(rt.state.messages.first().unwrap().id, "cold-24");
        assert_eq!(rt.state.messages.last().unwrap().id, "cold-35");
        rt.frame(1.0 / 60.0);
        assert!(
            rt.find("history-loading-skeleton").is_none(),
            "loading skeleton must disappear as soon as Stage-1 fast tail renders"
        );
        assert!(
            rt.accessibility_json()
                .to_string()
                .contains("cold assistant reply 35"),
            "Stage-1 fast tail must paint the bottom messages immediately"
        );
        assert_eq!(
            rt.scroll_at_bottom("history"),
            Some(true),
            "Stage-1 fast tail must start pinned to the bottom of the conversation"
        );

        let tail_ptrs: Vec<usize> = rt
            .state
            .messages
            .iter()
            .map(|row| Arc::as_ptr(row) as usize)
            .collect();

        // Stage 2: release /session-history/window (all 36 messages) and verify backfill above
        // without scroll jump and with Arc reuse on the 12 Stage-1 tail rows.
        drop(release_window);
        let deadline = Instant::now() + Duration::from_secs(20);
        while rt.state.messages.len() != 36
            || rt
                .state
                .reader
                .as_ref()
                .is_none_or(|reader| reader.provisional() || !reader.has_visible_window())
        {
            pump(&mut rt);
            assert!(
                Instant::now() < deadline,
                "Stage-2 window backfill did not settle"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        for _ in 0..3 {
            rt.frame(1.0 / 60.0);
        }
        assert_eq!(rt.state.messages.first().unwrap().id, "cold-00");
        assert_eq!(rt.state.messages.last().unwrap().id, "cold-35");
        let settled_tail_ptrs: Vec<usize> = rt.state.messages[24..]
            .iter()
            .map(|row| Arc::as_ptr(row) as usize)
            .collect();
        assert_eq!(
            settled_tail_ptrs, tail_ptrs,
            "Stage-2 backfill must reuse unchanged Stage-1 tail Arc<Message> rows"
        );
        assert_eq!(
            rt.scroll_at_bottom("history"),
            Some(true),
            "Stage-2 backfill of older rows above must keep the viewport pinned at bottom without jumping"
        );
        assert_eq!(
            gates.count_after("window", switched),
            1,
            "cold progressive load must still issue only one authoritative /session-history/window read"
        );
    });
}

#[test]
fn cold_stage2_backfill_preserves_manual_scroll_anchor_when_user_scrolls_up_during_fast_tail() {
    crate::platform::block_on(async {
        let gates = Gates::default();
        let (backend, _server, _frames) = ux_fixture(gates.clone()).await;
        backend.attest_server().await.unwrap();
        let (mut state, initial) = ux_state(&backend);
        crate::git::connected_placed(&mut state, &initial, "root");
        crate::transport::start_bound_at(&mut state, initial, None, false, None, None);
        let mut rt = Runtime::new(state, crate::view, (1400.0, 900.0), Env::new(false, 1.0));
        let start = Instant::now();
        let pump = |rt: &mut Runtime<State>| {
            rt.update_if(|s, tx| crate::poll(s, start.elapsed().as_secs_f64(), tx));
            rt.frame(1.0 / 60.0);
        };

        rt.update(|s, tx| super::choose(s, "ses-a".into(), tx));
        let deadline = Instant::now() + Duration::from_secs(20);
        while crate::workspace::active_session(&rt.state) != Some("ses-a")
            || rt
                .state
                .reader
                .as_ref()
                .is_none_or(|reader| reader.provisional() || !reader.has_visible_window())
            || rt.find("history").is_none()
        {
            pump(&mut rt);
            assert!(Instant::now() < deadline, "could not settle ses-a");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        let (release_window, window_gate) = bounded(1);
        *gates.window.lock().unwrap() = Some(window_gate);
        rt.update(|s, tx| super::choose(s, "ses-cold".into(), tx));
        let deadline = Instant::now() + Duration::from_secs(20);
        while crate::workspace::active_session(&rt.state) != Some("ses-cold")
            || rt.state.messages.len() != codenomad_client::backend::FAST_TAIL_LIMIT
        {
            pump(&mut rt);
            assert!(Instant::now() < deadline, "Stage-1 fast tail did not land");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        for _ in 0..3 {
            rt.frame(1.0 / 60.0);
        }

        // Scroll up inside Stage-1 fast tail before Stage-2 arrives.
        for _ in 0..6 {
            rt.wheel(700.0, 420.0, 160.0);
            rt.frame(1.0 / 60.0);
        }
        assert_eq!(
            rt.scroll_at_bottom("history"),
            Some(false),
            "user scrolled up during Stage-1 fast tail"
        );
        let bounds = rt.state.tool_diff_preferences.history_bounds.get();
        let before_backfill = rt
            .state
            .transcript_display
            .reading()
            .live_bookmark(bounds, false);
        let crate::chat::reading::Bookmark::Message {
            id: anchor_id,
            offset: anchor_offset,
        } = before_backfill
        else {
            panic!(
                "expected mid-tail message anchor before Stage-2 backfill, got {before_backfill:?}"
            );
        };

        // Release Stage-2 full window (24 older messages prepended above the 12 tail messages).
        drop(release_window);
        let deadline = Instant::now() + Duration::from_secs(20);
        while rt.state.messages.len() != 36
            || rt
                .state
                .reader
                .as_ref()
                .is_none_or(|reader| reader.provisional() || !reader.has_visible_window())
        {
            pump(&mut rt);
            assert!(Instant::now() < deadline, "Stage-2 backfill did not settle");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        for _ in 0..4 {
            rt.frame(1.0 / 60.0);
        }
        assert_eq!(
            rt.scroll_at_bottom("history"),
            Some(false),
            "Stage-2 backfill must not yank a scrolled-up user back to the bottom"
        );
        let after_backfill = rt
            .state
            .transcript_display
            .reading()
            .live_bookmark(bounds, false);
        match after_backfill {
            crate::chat::reading::Bookmark::Message { id, offset } => {
                assert_eq!(
                    id, anchor_id,
                    "Stage-2 backfill must preserve the anchored row ID"
                );
                assert!(
                    (offset - anchor_offset).abs() < 4.0,
                    "Stage-2 backfill must preserve anchored row offset ({anchor_offset} vs {offset})"
                );
            }
            other => panic!("expected preserved mid-tail anchor after backfill, got {other:?}"),
        }
    });
}

#[test]
fn warm_preview_frame_zero_isolates_usage_reading_and_inert_controls() {
    crate::platform::block_on(async {
        let gates = Gates::default();
        let (backend, _server, _frames) = ux_fixture(gates.clone()).await;
        backend.attest_server().await.unwrap();
        let (mut state, initial) = ux_state(&backend);
        crate::settings::fixture_transcript(
            &mut state,
            json!({"showUsageMetrics": true, "usageMetricsExpansion": "expanded"}),
        );
        crate::git::connected_placed(&mut state, &initial, "root");
        crate::transport::start_bound_at(&mut state, initial, None, false, None, None);
        let mut rt = Runtime::new(state, crate::view, (1400.0, 900.0), Env::new(false, 1.0));
        let start = Instant::now();
        let pump = |rt: &mut Runtime<State>| {
            rt.update_if(|s, tx| crate::poll(s, start.elapsed().as_secs_f64(), tx));
            rt.frame(1.0 / 60.0);
        };

        // Visit ses-usage-b (warm target) then ses-usage-a (departing session with distinct usage).
        for id in ["ses-usage-b", "ses-usage-a"] {
            rt.update(|s, tx| super::choose(s, id.into(), tx));
            let deadline = Instant::now() + Duration::from_secs(20);
            while crate::workspace::active_session(&rt.state) != Some(id)
                || rt
                    .state
                    .reader
                    .as_ref()
                    .is_none_or(|reader| reader.provisional() || !reader.has_visible_window())
                || rt.find("history").is_none()
            {
                pump(&mut rt);
                assert!(Instant::now() < deadline, "could not settle {id}");
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            rt.frame(1.0 / 60.0);
        }
        let departing_passage = rt
            .state
            .transcript_display
            .reading()
            .passage_message()
            .map(str::to_owned);

        // Re-apply expanded usage preference in case fixture /api/config refreshed defaults.
        crate::settings::fixture_transcript(
            &mut rt.state,
            json!({"showUsageMetrics": true, "usageMetricsExpansion": "expanded"}),
        );
        assert_eq!(
            crate::settings::message_usage_visibility(&rt.state),
            "expanded"
        );
        // Gate placement and switch to warm ses-usage-b; inspect Frame 0.
        let (_release_placement, placement_gate) = bounded(1);
        *gates.placement.lock().unwrap() = Some(placement_gate);
        rt.update(|s, tx| super::choose(s, "ses-usage-b".into(), tx));
        assert!(super::pending_warm_preview(&rt.state).is_some());
        rt.frame(1.0 / 60.0);

        // 1. Incoming usage key renders for ub-01, NEVER departing ua-01's key or numbers,
        //    and `.inert()` prevents hit-testing interactive controls during preview.
        let elements = rt.elements();
        let keys: Vec<Option<&str>> = elements.iter().map(|el| el.key.as_deref()).collect();
        assert!(
            keys.contains(&Some("toggle-message-usage-ub-01")),
            "Frame-0 warm preview must render incoming session usage (ub-01)"
        );
        assert!(
            !keys.contains(&Some("toggle-message-usage-ua-01")),
            "Frame-0 warm preview must never leak departing session usage key (ua-01)"
        );
        let toggle_el = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("toggle-message-usage-ub-01"))
            .expect("usage toggle element exists in layout tree");
        let [x, y, w, h] = toggle_el.rect;
        let before_expanded = rt
            .state
            .transcript_display
            .expanded("message-usage-ub-01", true);
        rt.pointer_down(x + w * 0.5, y + h * 0.5);
        rt.pointer_up(x + w * 0.5, y + h * 0.5);
        rt.frame(1.0 / 60.0);
        assert_eq!(
            rt.state
                .transcript_display
                .expanded("message-usage-ub-01", true),
            before_expanded,
            "Frame-0 warm preview history must be inert so clicks never mutate departing Display state"
        );
        let a11y = rt.accessibility_json().to_string();
        assert!(
            !a11y.contains("42.50") && !a11y.contains("99,999") && !a11y.contains("99999"),
            "Frame-0 warm preview must not leak departing session token/cost figures"
        );
        // 2. Preview renders static file chip (no live download button targeting departing backend).
        assert!(
            !keys.contains(&Some("download-file-ub-00")),
            "Frame-0 warm preview must render static file chip without live download button"
        );
        // 3. Departing session's Reading.passage is untouched (never overwritten with ub-* IDs).
        let after_passage = rt
            .state
            .transcript_display
            .reading()
            .passage_message()
            .map(str::to_owned);
        assert_eq!(
            after_passage, departing_passage,
            "Frame-0 warm preview must never mutate departing session Reading.passage"
        );
    });
}

#[test]
fn warm_preview_cleared_on_auth_revocation_forget_and_delete() {
    crate::platform::block_on(async {
        let gates = Gates::default();
        let (backend, _server, _frames) = ux_fixture(gates.clone()).await;
        backend.attest_server().await.unwrap();
        let (mut state, initial) = ux_state(&backend);
        crate::git::connected_placed(&mut state, &initial, "root");
        crate::transport::start_bound_at(&mut state, initial, None, false, None, None);
        let mut rt = Runtime::new(state, crate::view, (1400.0, 900.0), Env::new(false, 1.0));
        let start = Instant::now();
        let pump = |rt: &mut Runtime<State>| {
            rt.update_if(|s, tx| crate::poll(s, start.elapsed().as_secs_f64(), tx));
            rt.frame(1.0 / 60.0);
        };

        for id in ["ses-warm", "ses-a"] {
            rt.update(|s, tx| super::choose(s, id.into(), tx));
            let deadline = Instant::now() + Duration::from_secs(20);
            while crate::workspace::active_session(&rt.state) != Some(id)
                || rt
                    .state
                    .reader
                    .as_ref()
                    .is_none_or(|reader| reader.provisional() || !reader.has_visible_window())
            {
                pump(&mut rt);
                assert!(Instant::now() < deadline, "could not settle {id}");
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }

        // Gate placement and trigger pending warm preview.
        let (_release_placement, placement_gate) = bounded(1);
        *gates.placement.lock().unwrap() = Some(placement_gate);
        rt.update(|s, tx| super::choose(s, "ses-warm".into(), tx));
        assert!(super::pending_warm_preview(&rt.state).is_some());

        // 1. Deleting / retiring the pending session clears ColdSelection.warm immediately.
        super::clear_pending_warm_preview(&mut rt.state, Some("ses-other"));
        assert!(super::pending_warm_preview(&rt.state).is_some());
        super::clear_pending_warm_preview(&mut rt.state, Some("ses-warm"));
        assert!(super::pending_warm_preview(&rt.state).is_none());

        // 2. Re-trigger warm preview, then forget_saved clears both cache and pending warm preview.
        rt.update(|s, tx| super::choose(s, "ses-warm".into(), tx));
        assert!(super::pending_warm_preview(&rt.state).is_some());
        crate::chat::session_cache::forget_saved(&mut rt.state, false);
        assert!(super::pending_warm_preview(&rt.state).is_none());
        assert_eq!(rt.state.session_snapshots.retained_bytes(), 0);

        // 3. Re-warm ses-warm, trigger pending preview, then revoke auth via settings::authentication_required.
        *gates.placement.lock().unwrap() = None;
        for id in ["ses-warm", "ses-a"] {
            rt.update(|s, tx| super::choose(s, id.into(), tx));
            let deadline = Instant::now() + Duration::from_secs(20);
            while crate::workspace::active_session(&rt.state) != Some(id)
                || rt
                    .state
                    .reader
                    .as_ref()
                    .is_none_or(|reader| reader.provisional() || !reader.has_visible_window())
            {
                pump(&mut rt);
                assert!(Instant::now() < deadline, "could not re-settle {id}");
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
        let (_hold_placement, gate2) = bounded(1);
        *gates.placement.lock().unwrap() = Some(gate2);
        rt.update(|s, tx| super::choose(s, "ses-warm".into(), tx));
        assert!(super::pending_warm_preview(&rt.state).is_some());
        let expired = rt
            .state
            .screen
            .launcher()
            .and_then(|l| l.connection.clone())
            .unwrap();
        assert!(crate::settings::authentication_required(
            &mut rt.state,
            &expired
        ));
        assert_eq!(rt.state.session_snapshots.retained_bytes(), 0);
        assert!(super::pending_warm_preview(&rt.state).is_none());
    });
}

#[test]
fn choose_child_ticket_and_mission_conversation_restore_warm_bookmark_on_frame_zero() {
    crate::platform::block_on(async {
        let gates = Gates::default();
        let (backend, _server, _frames) = ux_fixture(gates.clone()).await;
        backend.attest_server().await.unwrap();
        let (mut state, initial) = ux_state(&backend);
        crate::git::connected_placed(&mut state, &initial, "root");
        crate::transport::start_bound_at(&mut state, initial, None, false, None, None);
        let mut rt = Runtime::new(state, crate::view, (1400.0, 900.0), Env::new(false, 1.0));
        let start = Instant::now();
        let pump = |rt: &mut Runtime<State>| {
            rt.update_if(|s, tx| crate::poll(s, start.elapsed().as_secs_f64(), tx));
            rt.frame(1.0 / 60.0);
        };

        // Settle ses-warm and scroll up to mid-history.
        rt.update(|s, tx| super::choose(s, "ses-warm".into(), tx));
        let deadline = Instant::now() + Duration::from_secs(20);
        while crate::workspace::active_session(&rt.state) != Some("ses-warm")
            || rt.state.messages.len() != 24
            || rt
                .state
                .reader
                .as_ref()
                .is_none_or(|reader| reader.provisional() || !reader.has_visible_window())
            || rt.find("history").is_none()
        {
            pump(&mut rt);
            assert!(Instant::now() < deadline, "could not settle ses-warm");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        for _ in 0..8 {
            rt.wheel(700.0, 420.0, 180.0);
            rt.frame(1.0 / 60.0);
        }
        assert_eq!(rt.scroll_at_bottom("history"), Some(false));

        // Switch away to ses-a so ses-warm is cached with its mid-history bookmark.
        rt.update(|s, tx| super::choose(s, "ses-a".into(), tx));
        let deadline = Instant::now() + Duration::from_secs(20);
        while crate::workspace::active_session(&rt.state) != Some("ses-a")
            || rt
                .state
                .reader
                .as_ref()
                .is_none_or(|reader| reader.provisional() || !reader.has_visible_window())
        {
            pump(&mut rt);
            assert!(Instant::now() < deadline, "could not settle ses-a");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        // Gate placement and test both choose_child_ticket and choose_mission_conversation.
        let (_release_placement, placement_gate) = bounded(1);
        *gates.placement.lock().unwrap() = Some(placement_gate);

        rt.update(|s, tx| super::choose_child_ticket(s, "ses-warm".into(), None, tx));
        assert!(super::pending_warm_preview(&rt.state).is_some());
        rt.frame(1.0 / 60.0);
        assert!(rt.find("history-loading-skeleton").is_none());
        assert_eq!(
            rt.scroll_at_bottom("history"),
            Some(false),
            "choose_child_ticket must restore warm mid-history bookmark on Frame 0"
        );

        rt.update(|s, tx| super::choose_mission_conversation(s, "ses-warm".into(), None, None, tx));
        assert!(super::pending_warm_preview(&rt.state).is_some());
        rt.frame(1.0 / 60.0);
        assert!(rt.find("history-loading-skeleton").is_none());
        assert_eq!(
            rt.scroll_at_bottom("history"),
            Some(false),
            "choose_mission_conversation must restore warm mid-history bookmark on Frame 0"
        );
    });
}

#[test]
fn choose_after_opens_a_late_result_only_when_nothing_navigated_since() {
    crate::platform::block_on(async {
        let gates = Gates::default();
        let (backend, _server, _frames) = ux_fixture(gates.clone()).await;
        backend.attest_server().await.unwrap();
        let (mut state, initial) = ux_state(&backend);
        crate::git::connected_placed(&mut state, &initial, "root");
        crate::transport::start_bound_at(&mut state, initial, None, false, None, None);
        let mut rt = Runtime::new(state, crate::view, (1400.0, 900.0), Env::new(false, 1.0));
        let start = Instant::now();
        let pump = |rt: &mut Runtime<State>| {
            rt.update_if(|s, tx| crate::poll(s, start.elapsed().as_secs_f64(), tx));
            rt.frame(1.0 / 60.0);
        };
        let settle = |rt: &mut Runtime<State>, id: &str| {
            crate::workspace::active_session(&rt.state) == Some(id)
                && rt
                    .state
                    .reader
                    .as_ref()
                    .is_some_and(|reader| !reader.provisional() && reader.has_visible_window())
        };
        rt.update(|s, tx| super::choose(s, "ses-a".into(), tx));
        let deadline = Instant::now() + Duration::from_secs(20);
        while !settle(&mut rt, "ses-a") {
            pump(&mut rt);
            assert!(Instant::now() < deadline, "could not settle ses-a");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        // A navigation since the ticket was read wins: nothing is selected.
        let stale = rt.state.notifications.navigation_ticket();
        rt.update(|s, _| {
            s.notifications.supersede_navigation();
        });
        rt.update(|s, tx| super::choose_after(s, "ses-warm".into(), stale, tx));
        assert!(!rt.state.screen.launcher().unwrap().has_pending_selection());

        // A selection already under way also wins.
        let (release_placement, placement_gate) = bounded(1);
        *gates.placement.lock().unwrap() = Some(placement_gate);
        rt.update(|s, tx| super::choose(s, "ses-warm".into(), tx));
        let ticket = rt.state.notifications.navigation_ticket();
        rt.update(|s, tx| super::choose_after(s, "ses-other".into(), ticket, tx));
        assert_eq!(
            super::pending_selection(&rt.state).map(|(id, _)| id),
            Some("ses-warm")
        );
        drop(release_placement);
        let deadline = Instant::now() + Duration::from_secs(20);
        while !settle(&mut rt, "ses-warm") {
            pump(&mut rt);
            assert!(Instant::now() < deadline, "could not settle ses-warm");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        // Otherwise the result opens, holding the ticket it was dispatched with.
        let ticket = rt.state.notifications.navigation_ticket();
        rt.update(|s, tx| super::choose_after(s, "ses-a".into(), ticket, tx));
        let deadline = Instant::now() + Duration::from_secs(20);
        while !settle(&mut rt, "ses-a") {
            pump(&mut rt);
            assert!(Instant::now() < deadline, "the late result did not open");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(rt.state.notifications.navigation_ticket(), ticket);
    });
}

#[test]
fn warm_preview_frame_zero_blocks_passive_observers_local_images_and_departing_permissions() {
    crate::platform::block_on(async {
        let gates = Gates::default();
        let (backend, _server, _frames) = ux_fixture(gates.clone()).await;
        backend.attest_server().await.unwrap();
        let (mut state, initial) = ux_state(&backend);
        crate::settings::fixture_transcript(
            &mut state,
            json!({"toolGroupVisibility": "collapsed"}),
        );
        crate::git::connected_placed(&mut state, &initial, "root");
        crate::transport::start_bound_at(&mut state, initial, None, false, None, None);
        let mut rt = Runtime::new(state, crate::view, (1400.0, 900.0), Env::new(false, 1.0));
        let start = Instant::now();
        let pump = |rt: &mut Runtime<State>| {
            rt.update_if(|s, tx| crate::poll(s, start.elapsed().as_secs_f64(), tx));
            rt.frame(1.0 / 60.0);
        };

        // Warm ses-obs-b (task card, image attachment, read group, local-image prose),
        // then settle on departing ses-obs-a (tool output carrying shot.png).
        for id in ["ses-obs-b", "ses-obs-a"] {
            rt.update(|s, tx| super::choose(s, id.into(), tx));
            let deadline = Instant::now() + Duration::from_secs(20);
            while crate::workspace::active_session(&rt.state) != Some(id)
                || rt
                    .state
                    .reader
                    .as_ref()
                    .is_none_or(|reader| reader.provisional() || !reader.has_visible_window())
                || rt.find("history").is_none()
            {
                pump(&mut rt);
                assert!(Instant::now() < deadline, "could not settle {id}");
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            rt.frame(1.0 / 60.0);
        }

        // Re-apply collapsed tool group visibility and inject a departing pending permission
        // on ses-obs-a that collides with ses-obs-b's (ob-01, r1) tool call.
        crate::settings::fixture_transcript(
            &mut rt.state,
            json!({"toolGroupVisibility": "collapsed"}),
        );
        rt.state.transcript_display.clear_passive_observers();
        let departing_agent = rt.state.agent.as_mut().expect("departing agent live");
        departing_agent.permissions = crate::agent_api::permissions(
            &json!({"data": [{
                "id": "perm-depart",
                "sessionID": "ses-obs-a",
                "action": "read",
                "resources": [],
                "source": { "type": "tool", "id": "r1", "messageID": "ob-01" }
            }]}),
            "ses-obs-a",
        )
        .unwrap();

        let (children_before, pictures_before, clock_visible_before, clock_shown_before) =
            rt.state.transcript_display.passive_observer_counts();
        let before_switch = Instant::now();

        // Gate placement and switch to warm ses-obs-b; render and poll Frame 0.
        let (_release_placement, placement_gate) = bounded(1);
        *gates.placement.lock().unwrap() = Some(placement_gate);
        rt.update(|s, tx| super::choose(s, "ses-obs-b".into(), tx));
        assert!(super::pending_warm_preview(&rt.state).is_some());
        rt.frame(1.0 / 60.0);
        pump(&mut rt);
        tokio::time::sleep(Duration::from_millis(20)).await;
        pump(&mut rt);

        // 1. Frame-0 passive observers must not mutate departing Children, Pictures, or tool_clock,
        //    nor issue departing-backend child fetches.
        let (children_after, pictures_after, clock_visible_after, clock_shown_after) =
            rt.state.transcript_display.passive_observer_counts();
        assert_eq!(
            children_after, children_before,
            "Frame-0 warm preview task card must not mutate departing Children"
        );
        assert_eq!(
            gates.count_after("child-read", before_switch),
            0,
            "Frame-0 warm preview task card must not fetch child sessions on departing backend"
        );
        assert_eq!(
            pictures_after, pictures_before,
            "Frame-0 warm preview media/local-images must not mutate departing Pictures"
        );
        assert_eq!(
            clock_visible_after, clock_visible_before,
            "Frame-0 warm preview running tool must not register in departing tool_clock.visible"
        );
        assert_eq!(
            clock_shown_after, clock_shown_before,
            "Frame-0 warm preview running tool must not write to departing tool_clock.shown"
        );

        // 2. local_images::prepare must not resolve shot.png from departing ses-obs-a's messages,
        //    and Groups::project_preview must ignore departing ses-obs-a's pending permission so
        //    r0 + r1 stay collapsed as one group.
        let elements = rt.elements();
        let keys: Vec<Option<&str>> = elements.iter().map(|el| el.key.as_deref()).collect();
        assert!(
            !keys
                .iter()
                .any(|k| k.is_some_and(|k| k.contains("-local-image-"))),
            "Frame-0 warm preview must not lift local images from departing s.messages; keys={keys:?}"
        );
        assert!(
            keys.iter()
                .any(|k| k.is_some_and(|k| k.starts_with("group-") && k.contains("r0"))),
            "Frame-0 warm preview must keep r0+r1 grouped and ignore departing session permissions; keys={keys:?}"
        );
    });
}

#[test]
fn cold_hot_streaming_session_keeps_fast_tail_preview_and_settles_without_livelock() {
    crate::platform::block_on(async {
        let gates = Gates::default();
        let (backend, _server, frames) = ux_fixture(gates.clone()).await;
        backend.attest_server().await.unwrap();
        let (mut state, initial) = ux_state(&backend);
        crate::git::connected_placed(&mut state, &initial, "root");
        crate::transport::start_bound_at(&mut state, initial, None, false, None, None);
        let mut rt = Runtime::new(state, crate::view, (1400.0, 900.0), Env::new(false, 1.0));
        let start = Instant::now();
        let pump = |rt: &mut Runtime<State>| {
            rt.update_if(|s, tx| crate::poll(s, start.elapsed().as_secs_f64(), tx));
            rt.frame(1.0 / 60.0);
        };

        // Settle ses-a first so the shared SSE hub is open and observing live events.
        rt.update(|s, tx| super::choose(s, "ses-a".into(), tx));
        let deadline = Instant::now() + Duration::from_secs(20);
        while crate::workspace::active_session(&rt.state) != Some("ses-a")
            || rt
                .state
                .reader
                .as_ref()
                .is_none_or(|reader| reader.provisional() || !reader.has_visible_window())
        {
            pump(&mut rt);
            assert!(Instant::now() < deadline, "could not settle ses-a");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        // Gate placement and /session-history/window while ses-cold actively streams SSE deltas.
        let (release_placement, placement_gate) = bounded(1);
        let (release_window, window_gate) = bounded(1);
        *gates.placement.lock().unwrap() = Some(placement_gate);
        *gates.window.lock().unwrap() = Some(window_gate);

        rt.update(|s, tx| super::choose(s, "ses-cold".into(), tx));

        // Emit live streaming deltas on ses-cold while Stage-1 fast_tail is still in flight.
        for delta in ["live ", "streaming ", "tokens "] {
            let _ = frames
                .send(json!({
                    "type": "instance.event",
                    "instanceId": "owned",
                    "event": {
                        "type": "session.text.delta",
                        "data": {
                            "sessionID": "ses-cold",
                            "messageID": "cold-35",
                            "delta": delta
                        }
                    }
                }))
                .await;
        }
        pump(&mut rt);

        // Release placement: Stage-1 fast_tail must still land despite the live SSE deltas.
        drop(release_placement);
        let deadline = Instant::now() + Duration::from_secs(20);
        while crate::workspace::active_session(&rt.state) != Some("ses-cold")
            || rt.state.messages.len() != codenomad_client::backend::FAST_TAIL_LIMIT
        {
            pump(&mut rt);
            assert!(
                Instant::now() < deadline,
                "Stage-1 fast_tail must survive live streaming deltas while /session-history/window is gated"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        // More live deltas while Stage-1 fast_tail is on screen must not expire it back to blank.
        for i in 0..4 {
            let _ = frames
                .send(json!({
                    "type": "instance.event",
                    "instanceId": "owned",
                    "event": {
                        "type": "session.text.delta",
                        "data": {
                            "sessionID": "ses-cold",
                            "messageID": "cold-35",
                            "delta": format!("chunk-{i} ")
                        }
                    }
                }))
                .await;
            tokio::time::sleep(Duration::from_millis(15)).await;
            pump(&mut rt);
            assert_eq!(
                rt.state.messages.len(),
                codenomad_client::backend::FAST_TAIL_LIMIT,
                "Stage-1 fast_tail must remain visible across live streaming deltas"
            );
        }

        // Release Stage-2 window while continuing to stream: the full 36-row authoritative
        // window must install without livelocking on in-flight deltas.
        drop(release_window);
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut tick = 0usize;
        while rt.state.messages.len() != 36
            || rt
                .state
                .reader
                .as_ref()
                .is_none_or(|reader| reader.provisional() || !reader.has_visible_window())
        {
            if tick % 3 == 0 {
                let _ = frames
                    .send(json!({
                        "type": "instance.event",
                        "instanceId": "owned",
                        "event": {
                            "type": "session.text.delta",
                            "data": {
                                "sessionID": "ses-cold",
                                "messageID": "cold-35",
                                "delta": "."
                            }
                        }
                    }))
                    .await;
            }
            tick += 1;
            pump(&mut rt);
            assert!(
                Instant::now() < deadline,
                "Stage-2 authoritative window must install on an actively streaming hot session"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    });
}

#[test]
fn unhydrated_disk_preview_upgrades_via_fast_tail_and_survives_live_sse_without_blank_flash() {
    crate::platform::block_on(async {
        let gates = Gates::default();
        let (backend, _server, frames) = ux_fixture(gates.clone()).await;
        backend.attest_server().await.unwrap();
        let (mut state, initial) = ux_state(&backend);
        crate::git::connected_placed(&mut state, &initial, "root");
        crate::transport::start_bound_at(&mut state, initial, None, false, None, None);
        let mut rt = Runtime::new(state, crate::view, (1400.0, 900.0), Env::new(false, 1.0));
        let start = Instant::now();
        let pump = |rt: &mut Runtime<State>| {
            rt.update_if(|s, tx| crate::poll(s, start.elapsed().as_secs_f64(), tx));
            rt.frame(1.0 / 60.0);
        };

        // Visit ses-warm (24 rows) then ses-a so ses-warm has both warm and disk snapshots.
        for id in ["ses-warm", "ses-a"] {
            rt.update(|s, tx| super::choose(s, id.into(), tx));
            let deadline = Instant::now() + Duration::from_secs(20);
            while crate::workspace::active_session(&rt.state) != Some(id)
                || rt
                    .state
                    .reader
                    .as_ref()
                    .is_none_or(|reader| reader.provisional() || !reader.has_visible_window())
            {
                pump(&mut rt);
                assert!(Instant::now() < deadline, "could not settle {id}");
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }

        // Evict warm snapshots under memory pressure, leaving only the unhydrated disk stub
        // (`parts: Vec::new()`, `hydrated: false`) for ses-warm.
        let freed = rt
            .state
            .session_snapshots
            .evict_warm_under_pressure(usize::MAX);
        assert!(
            freed > 0,
            "expected warm snapshot eviction to leave disk stub"
        );

        // Gate /session-history/window while switching back to ses-warm.
        let (release_window, window_gate) = bounded(1);
        *gates.window.lock().unwrap() = Some(window_gate);
        rt.update(|s, tx| super::choose(s, "ses-warm".into(), tx));

        // Stage-1 fast_tail must upgrade the unhydrated disk stub to rich rows (with parts!)
        // even while /session-history/window is gated.
        let deadline = Instant::now() + Duration::from_secs(20);
        while crate::workspace::active_session(&rt.state) != Some("ses-warm")
            || !rt
                .state
                .messages
                .iter()
                .any(|row| row.role == "assistant" && !row.parts.is_empty())
        {
            pump(&mut rt);
            assert!(
                Instant::now() < deadline,
                "fast_tail must upgrade unhydrated disk stub with hydrated assistant parts"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(
            !rt.state.reader.as_ref().unwrap().has_unhydrated_preview(),
            "fast_tail upgrade must clear unhydrated_preview"
        );

        // Emit live SSE deltas and release /session-history/window: messages must never drop to 0
        // (black flash) and must settle with all 24 full rows.
        drop(release_window);
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut tick = 0usize;
        while rt.state.messages.len() != 24
            || rt
                .state
                .reader
                .as_ref()
                .is_none_or(|reader| reader.provisional() || !reader.has_visible_window())
        {
            if tick < 4 {
                let _ = frames
                    .send(json!({
                        "type": "instance.event",
                        "instanceId": "owned",
                        "event": {
                            "type": "session.text.delta",
                            "data": {
                                "sessionID": "ses-warm",
                                "messageID": "warm-23",
                                "delta": "."
                            }
                        }
                    }))
                    .await;
            }
            tick += 1;
            pump(&mut rt);
            assert!(
                !rt.state.messages.is_empty(),
                "live SSE deltas during prefetch/reconciliation must never wipe transcript to empty"
            );
            assert!(
                Instant::now() < deadline,
                "ses-warm must settle with full 24-row authoritative window"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(rt.state.messages.first().unwrap().id, "warm-00");
        assert_eq!(rt.state.messages.last().unwrap().id, "warm-23");
    });
}
