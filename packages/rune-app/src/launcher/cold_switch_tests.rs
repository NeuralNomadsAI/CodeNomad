use super::{Backend, Project, Session, bounded};
use crate::{Phase, State, files::test_http::Http};
use rune::{Env, Runtime};
use serde_json::json;
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[derive(Clone, Default)]
struct Traces(
    Arc<Mutex<Vec<(&'static str, Instant)>>>,
    Arc<Mutex<Option<codenomad_client::Receiver<()>>>>,
    Arc<std::sync::atomic::AtomicU8>,
);

impl Traces {
    fn record(&self, stage: &'static str) {
        self.0.lock().unwrap().push((stage, Instant::now()));
    }

    fn time(&self, stage: &str) -> Option<Instant> {
        self.0
            .lock()
            .unwrap()
            .iter()
            .find(|(tag, _)| *tag == stage)
            .map(|(_, at)| *at)
    }

    fn count_after(&self, stage: &str, at: Instant) -> usize {
        self.0
            .lock()
            .unwrap()
            .iter()
            .filter(|(tag, time)| *tag == stage && *time >= at)
            .count()
    }
}

fn session(id: &str) -> serde_json::Value {
    json!({"id":id,"projectID":"prj-fixture","location":{"directory":"/private"},
        "title":id,"model":{"providerID":"fixture","id":"fixture"},"time":{"created":1}})
}

async fn fixture(
    trace: Traces,
    sse_gate: Option<codenomad_client::Receiver<()>>,
) -> (
    Backend,
    codenomad_client::Receiver<()>,
    codenomad_client::Sender<serde_json::Value>,
) {
    let http = Http::new().await;
    let backend = http.backend.clone();
    let (hold, live) = bounded(1);
    let (events, incoming) = bounded::<serde_json::Value>(8);
    crate::platform::spawn(async move {
        while let Some(mut request) =
            codenomad_client::runtime::until_closed(&hold, http.accept()).await
        {
            let hold = hold.clone();
            let trace = trace.clone();
            let incoming = incoming.clone();
            let sse_gate = sse_gate.clone();
            crate::platform::spawn(async move {
                let line = request.header.lines().next().unwrap();
                let path = line
                    .split_whitespace()
                    .nth(1)
                    .unwrap()
                    .split('?')
                    .next()
                    .unwrap();
                let header = request.header.to_ascii_lowercase();
                trace.record("http");
                if path.contains("/git/")
                    || path.ends_with("/git-status")
                    || path.contains("/files")
                    || path.contains("/missions")
                    || path.ends_with("/mcp")
                    || path == "/api/panel-scripts"
                    || path.ends_with("/plugin-controls")
                    || path.ends_with("/permission-mode")
                    || path.ends_with("/automations")
                    || path.ends_with("/background-shells")
                    || path.ends_with("/integrations")
                    || path.contains("/api/usage/")
                {
                    trace.record("panel-read");
                    if path.ends_with("/permission-mode") {
                        trace.record("permission-mode");
                        if path.ends_with("/sessions/ses-b/permission-mode") {
                            trace.record("destination-permission-mode");
                        }
                    }
                }
                if path == "/api/events" {
                    if let Some(gate) = sse_gate {
                        if codenomad_client::runtime::until_closed(&hold, gate.recv())
                            .await
                            .is_none()
                        {
                            return;
                        }
                    } else {
                        tokio::time::sleep(Duration::from_millis(250)).await;
                    }
                    trace.record("sse-open");
                    request.send_open("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n",
                        b"data: {\"type\":\"instance.eventStatus\",\"instanceId\":\"owned\",\"status\":\"connected\"}\n\n").await;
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
                    if (id == "ses-slow" && !outline) || (id == "ses-next" && outline) {
                        trace.record(if outline {
                            "slow-outline"
                        } else {
                            "slow-window"
                        });
                        request.disconnected().await;
                        trace.record(if outline {
                            "cancelled-outline"
                        } else {
                            "cancelled-window"
                        });
                        return;
                    }
                    let prefetched = header.contains("x-codenomad-history-placement: 1");
                    let stage = if outline { "outline" } else { "window" };
                    trace.record(stage);
                    if outline && id == "ses-b" {
                        trace.record("destination-outline");
                    }
                    let gate = trace.1.lock().unwrap().clone();
                    if !outline
                        && matches!(id, "ses-b" | "ses-rich")
                        && let Some(gate) = gate
                    {
                        let _ = gate.recv().await;
                    }
                    tokio::time::sleep(Duration::from_millis(if outline { 95 } else { 70 })).await;
                    let value = if outline {
                        if id == "ses-empty" {
                            json!({"status":"outline","entries":[],"cursor":null,"total":0,"checkpoints":[]})
                        } else {
                            json!({"status":"outline","entries":[{"id":"cold-row","type":"user","seq":1,
                                "tools":0,"reasoning":0}],"cursor":null,"total":1,"checkpoints":[
                                {"after":-1,"through":1,"digest":"a".repeat(64),"changed":true}
                            ]})
                        }
                    } else if id == "ses-empty" {
                        let mode = trace.2.load(std::sync::atomic::Ordering::SeqCst);
                        if mode == 2 {
                            let _ = request.try_reply(500, json!({"error":"boom"})).await;
                            return;
                        }
                        if mode == 3 {
                            json!({"status":"blocked","reason":"unavailable"})
                        } else if mode == 1 {
                            json!({"status":"window","messages":[{"id":"live-after-empty","type":"user","text":"Live arrived after empty preview"}],"older":null,"newer":null,"latest":true})
                        } else {
                            json!({"status":"window","messages":[],"older":null,"newer":null,"latest":true})
                        }
                    } else if id == "ses-rich" {
                        json!({"status":"window","messages":[
                            {"id":"rich-user","type":"user","text":"Inspect repo"},
                            {"id":"rich-asst","type":"assistant","time":{"completed":1},"content":[
                                {"type":"reasoning","text":"Checking workspace files"},
                                {"type":"text","text":"Rich hydrated reply"}
                            ]}
                        ],"older":null,"newer":null,"latest":true})
                    } else {
                        json!({"status":"window","messages":[{"id":"cold-row","type":"user",
                            "text": match id {
                                "ses-b" => "First cold transcript",
                                "ses-live" => "Streaming transcript prefix",
                                _ => "Other transcript",
                            }}],
                            "older":null,"newer":null,"latest":true})
                    };
                    let row = session(id);
                    let scope = json!([
                        row["id"],
                        row["projectID"],
                        row["location"]["directory"],
                        row["revert"]
                    ]);
                    let stamp = if prefetched {
                        let digest = codenomad_client::speech::sha256_bytes_hex(
                            scope.to_string().as_bytes(),
                        );
                        format!("X-CodeNomad-History-Placement: {digest}\r\n")
                    } else {
                        String::new()
                    };
                    let response = value.to_string();
                    let response_headers = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
                        {stamp}Content-Length: {}\r\nConnection: close\r\n\r\n",
                        response.len()
                    );
                    if id == "ses-b" && !outline {
                        trace.record("window-response");
                    }
                    request.send(&response_headers, response.as_bytes()).await;
                    return;
                }
                let value = if path == "/api/meta" {
                    json!({"apiContract":1,"serverId":"cold-switch-fixture","capabilities":["history-prefetch","conversation-permissions","missions"]})
                } else if path == "/api/panel-scripts" {
                    trace.record("panel-scripts");
                    json!([])
                } else if path.ends_with("/instance/api/session") {
                    let rows = [
                        "ses-a",
                        "ses-b",
                        "ses-empty",
                        "ses-rich",
                        "ses-slow",
                        "ses-next",
                        "ses-live",
                    ]
                    .map(session);
                    json!({"data":rows,"cursor":{}})
                } else if path.ends_with("/api/mcp") {
                    json!({"location":{"directory":"/private"},"data":(0..48)
                        .map(|index| (format!("local-service-{index}"), json!({"status":"connected"})))
                        .collect::<serde_json::Map<_,_>>()})
                } else if let Some(id) = path.rsplit_once("/api/session/").map(|(_, id)| id)
                    && !id.contains('/')
                    && id.starts_with("ses-")
                {
                    if header.contains("x-codenomad-session-placement: 1") {
                        if id == "ses-next" {
                            trace.record("next-placement");
                            tokio::time::sleep(Duration::from_millis(300)).await;
                            trace.record("next-placement-done");
                        } else if id == "ses-live" {
                            tokio::time::sleep(Duration::from_millis(300)).await;
                            trace.record("live-placement-done");
                        } else {
                            trace.record("placement");
                            tokio::time::sleep(Duration::from_millis(35)).await;
                            trace.record("placement-done");
                        }
                    }
                    json!({"data": session(id)})
                } else if path.ends_with("/api/model") {
                    trace.record("model");
                    tokio::time::sleep(Duration::from_millis(25)).await;
                    json!({"data":[]})
                } else if path.ends_with("/api/agent")
                    || path.ends_with("/api/provider")
                    || path.ends_with("/api/command")
                {
                    trace.record("catalogue");
                    json!({"location":{"directory":"/private"},"data":[]})
                } else if path.ends_with("/worktrees") {
                    json!({"worktrees":[{"directory":"/private","slug":"root"}]})
                } else if request.header.starts_with("POST ")
                    && ["/revert/stage", "/interrupt", "/background"]
                        .iter()
                        .any(|suffix| path.ends_with(suffix))
                {
                    trace.record("mutation");
                    json!({})
                } else {
                    json!({"data":[]})
                };
                let _ = request.try_reply(200, value).await;
            });
        }
    });
    (backend, live, events)
}

#[test]
fn visited_session_paints_provisional_rows_before_status_reads_and_reconciles() {
    crate::platform::block_on(async {
        let trace = Traces::default();
        let (backend, _server, _frames) = fixture(trace.clone(), None).await;
        backend.attest_server().await.unwrap();
        let (mut state, initial) = fixture_state(&backend, true);
        crate::workspace::set_right_panel_tab(&mut state, crate::workspace::RightPanelTab::Status);
        crate::git::connected_placed(&mut state, &initial, "root");
        crate::transport::start_bound_at(&mut state, initial, None, false, None, None);
        let mut rt = Runtime::new(state, crate::view, (1600.0, 900.0), Env::new(false, 1.0));
        let start = Instant::now();
        let pump = |rt: &mut Runtime<State>| {
            rt.update_if(|s, tx| crate::poll(s, start.elapsed().as_secs_f64(), tx));
            rt.frame(1.0 / 60.0);
        };
        for id in ["ses-b", "ses-a"] {
            rt.update(|s, tx| super::choose(s, id.into(), tx));
            let deadline = Instant::now() + Duration::from_secs(20);
            while crate::workspace::active_session(&rt.state) != Some(id)
                || rt
                    .state
                    .reader
                    .as_ref()
                    .is_none_or(|reader| !reader.has_visible_window())
            {
                pump(&mut rt);
                assert!(Instant::now() < deadline, "could not settle {id}");
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        }
        assert!(rt.state.shell.visible(1));
        assert_eq!(
            crate::workspace::right_panel_tab(&rt.state),
            crate::workspace::RightPanelTab::Status
        );
        let (release, window_gate) = bounded(1);
        *trace.1.lock().unwrap() = Some(window_gate);
        let switched = Instant::now();
        rt.update(|s, tx| super::choose(s, "ses-b".into(), tx));
        let deadline = switched + Duration::from_secs(20);
        // Poll without drawing to distinguish data installation from the first drawn frame.
        while !rt
            .state
            .messages
            .iter()
            .any(|row| row.body == "First cold transcript")
        {
            rt.update_if(|s, tx| crate::poll(s, start.elapsed().as_secs_f64(), tx));
            assert!(
                Instant::now() < deadline,
                "could not restore the visited session"
            );
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        assert_eq!(crate::workspace::active_session(&rt.state), Some("ses-b"));
        let reader = rt.state.reader.as_ref().unwrap();
        assert!(reader.provisional());
        assert!(reader.blocks_send());
        assert!(crate::composer::confirmed_rows(Some(reader), &rt.state.messages).is_empty());
        assert!(crate::shell::panel_reads_deferred(&rt.state));
        assert_eq!(
            trace.count_after("destination-permission-mode", switched),
            0
        );
        assert_eq!(trace.count_after("destination-outline", switched), 0);
        assert_eq!(trace.count_after("panel-scripts", start), 1);
        rt.frame(1.0 / 60.0);
        assert!(
            rt.accessibility_json()
                .to_string()
                .contains("First cold transcript")
        );
        assert!(!crate::shell::panel_reads_deferred(&rt.state));
        assert_eq!(trace.count_after("window-response", switched), 0);
        eprintln!(
            "visited session provisional transcript: {:.2} ms",
            switched.elapsed().as_secs_f64() * 1000.0
        );
        release.close();
        while rt
            .state
            .reader
            .as_ref()
            .is_none_or(|reader| !reader.has_visible_window())
        {
            pump(&mut rt);
            assert!(
                Instant::now() < deadline,
                "could not reconcile the visited session"
            );
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        assert!(
            !crate::composer::confirmed_rows(rt.state.reader.as_ref(), &rt.state.messages)
                .is_empty()
        );
        assert_eq!(trace.count_after("window", switched), 1);
        while trace.count_after("permission-mode", switched) == 0
            || trace.count_after("destination-outline", switched) == 0
        {
            pump(&mut rt);
            assert!(
                Instant::now() < deadline,
                "panel and outline demand did not resume after drawing"
            );
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    });
}

#[test]
#[ignore = "headless native timing probe; use --ignored --nocapture"]
fn session_switch_frame_cost() {
    crate::platform::block_on(async {
        use crate::{git::Mode, workspace::RightPanelTab};
        for (name, panel, mode) in [
            ("closed", None, Mode::Workspace),
            ("status", Some(RightPanelTab::Status), Mode::Workspace),
            ("files", Some(RightPanelTab::Files), Mode::Workspace),
            ("git", Some(RightPanelTab::Files), Mode::Changes),
            ("commits", Some(RightPanelTab::Files), Mode::History),
            ("missions", Some(RightPanelTab::Missions), Mode::Workspace),
        ] {
            let trace = Traces::default();
            let (backend, _server, _frames) = fixture(trace.clone(), None).await;
            backend.attest_server().await.unwrap();
            let (mut state, initial) = fixture_state(&backend, true);
            crate::git::connected_placed(&mut state, &initial, "root");
            crate::transport::start_bound_at(&mut state, initial, None, false, None, None);
            let mut rt = Runtime::new(state, crate::view, (1600.0, 900.0), Env::new(false, 1.0));
            let clock = Instant::now();
            for _ in 0..4 {
                rt.frame(1.0 / 60.0);
            }
            rt.update(|s, _| {
                if let Some(panel) = panel {
                    crate::workspace::set_right_panel_tab(s, panel);
                }
                crate::git::set_mode(s, mode);
            });
            let tick = |rt: &mut Runtime<State>| {
                let before = Instant::now();
                rt.update_if(|s, tx| crate::poll(s, clock.elapsed().as_secs_f64(), tx));
                rt.frame(1.0 / 60.0);
                before.elapsed()
            };
            tick(&mut rt);
            rt.update(|s, tx| {
                for (index, show) in [(0, true), (1, panel.is_some())] {
                    if s.shell.visible(index) != show {
                        crate::shell::toggle_panel(s, index, tx);
                    }
                }
            });
            let settle = Instant::now() + Duration::from_millis(650);
            while Instant::now() < settle {
                tick(&mut rt);
                tokio::time::sleep(Duration::from_millis(4)).await;
            }
            assert_eq!(
                crate::workspace::right_panel_tab(&rt.state),
                panel.unwrap_or_default()
            );
            assert_eq!(rt.state.shell.visible(1), panel.is_some());
            let (x, y) = rt.find("session-ses-b").expect("destination sidebar row");
            let start = Instant::now();
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            let click_frame = tick(&mut rt);
            let mut worst = click_frame;
            let mut cpu = click_frame;
            let mut first_loading = None;
            let first = loop {
                let now = Instant::now();
                let tree = rt.accessibility_json().to_string();
                if tree.contains("First cold transcript") {
                    break now;
                }
                if tree.contains(crate::strings::t("history.navigation.loading")) {
                    first_loading.get_or_insert(now);
                }
                assert!(
                    start.elapsed() < Duration::from_secs(3),
                    "{name}: missing transcript"
                );
                tokio::time::sleep(Duration::from_millis(3)).await;
                let cost = tick(&mut rt);
                worst = worst.max(cost);
                cpu += cost;
            };
            let reads = trace.0.lock().unwrap();
            let dispatched = reads
                .iter()
                .filter(|(stage, at)| *stage == "panel-read" && *at >= start && *at < first)
                .count();
            let total = reads
                .iter()
                .filter(|(stage, at)| *stage == "http" && *at >= start && *at < first)
                .count();
            eprintln!(
                "{name}: click_frame={:.2}ms max_frame={:.2}ms main_total={:.2}ms transcript={:.2}ms loading={:.2}ms http={total} panel_http={dispatched}",
                click_frame.as_secs_f64() * 1000.0,
                worst.as_secs_f64() * 1000.0,
                cpu.as_secs_f64() * 1000.0,
                (first - start).as_secs_f64() * 1000.0,
                first_loading.map_or(f64::NAN, |at| (at - start).as_secs_f64() * 1000.0)
            );
        }
    });
}

fn fixture_state(backend: &Backend, observe: bool) -> (State, Backend) {
    let project = Project {
        id: "owned".into(),
        path: "/private".into(),
        temporary: false,
    };
    let mut state = crate::init();
    crate::gallery::shell::fixture(&mut state);
    let mut ui = crate::workspace::Ui::new();
    ui.fixture_ready();
    state.workspace = Some(ui);
    crate::workspace::opened(&mut state, &project);
    let launcher = state.screen.launcher_mut().unwrap();
    launcher.connection = Some(backend.clone());
    launcher.project = Some(project.clone());
    launcher.sessions = [
        "ses-a",
        "ses-b",
        "ses-empty",
        "ses-rich",
        "ses-slow",
        "ses-next",
        "ses-live",
    ]
    .into_iter()
    .map(|id| Session {
        id: id.into(),
        title: id.into(),
    })
    .collect();
    if observe {
        super::connection::watch_catalogue(launcher);
    }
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
fn cold_switch_can_paint_while_the_stream_is_still_opening() {
    crate::platform::block_on(async {
        let trace = Traces::default();
        let (_hold, gate) = bounded(1);
        let (backend, _server, _frames) = fixture(trace.clone(), Some(gate)).await;
        backend.attest_server().await.unwrap();
        let (state, _) = fixture_state(&backend, false);
        let mut rt = Runtime::new(state, crate::view, (1400.0, 900.0), Env::new(false, 1.0));
        for _ in 0..4 {
            rt.frame(1.0 / 60.0);
        }
        let start = Instant::now();
        rt.update(|s, tx| super::choose(s, "ses-b".into(), tx));
        while !rt
            .state
            .messages
            .iter()
            .any(|row| row.body.contains("First cold transcript"))
        {
            rt.update(|s, tx| {
                super::poll(s, tx);
                crate::chat::events::poll_chat(s, 64);
            });
            assert!(
                start.elapsed() < Duration::from_secs(3),
                "placement-checked HTTP window never painted"
            );
            tokio::time::sleep(Duration::from_millis(4)).await;
        }
        assert!(trace.time("sse-open").is_none());
        assert_eq!(trace.count_after("window", start), 1);
        assert!(rt.state.reader.as_ref().unwrap().provisional());
    });
}

#[test]
fn cold_switch_shares_one_window_and_keeps_the_checkout_catalogue() {
    crate::platform::block_on(async {
        let trace = Traces::default();
        let (backend, _server, frames) = fixture(trace.clone(), None).await;
        backend.attest_server().await.unwrap();
        let (mut state, initial) = fixture_state(&backend, true);
        crate::transport::start_bound_at(&mut state, initial, None, false, None, None);

        let view = |s: &State, cx: &mut rune::Cx<State>| crate::view(s, cx);
        let mut rt = Runtime::new(state, view, (1400.0, 900.0), Env::new(false, 1.0));
        for _ in 0..4 {
            rt.frame(1.0 / 60.0);
        }
        let settle = Instant::now() + Duration::from_secs(3);
        while rt.state.agent.as_ref().is_none_or(|a| !a.idle())
            || rt.state.phase != Phase::Ready
            || trace.time("model").is_none()
            || !rt.state.composer.picker.commands_settled()
        {
            assert!(
                Instant::now() < settle,
                "initial workspace catalogue did not settle"
            );
            crate::chat::events::poll_chat(&mut rt.state, 64);
            rt.update_if(|s, tx| s.composer.picker.poll(&s.reads, &s.wake, tx));
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        let start = Instant::now();
        let baseline = std::env::var_os("RUNE_BENCH_BASELINE").is_some();
        rt.update(|s, tx| super::choose(s, "ses-b".into(), tx));
        if !baseline {
            rt.update(|s, tx| {
                // A still owns committed user history while B is in the loading state.
                s.messages.push(
                    crate::history::decode_message(&json!({
                        "id":"old-row", "type":"user", "text":"Previous conversation"
                    }))
                    .unwrap()
                    .into(),
                );
                crate::shell::command_palette::run_undo(s, tx);
                crate::shell::shortcuts::confirm_escape_abort(s, tx);
                crate::shell::shortcuts::confirm_escape_abort(s, tx);
                crate::chat::background_session(s);
            });
        }
        let first = loop {
            rt.update(|s, tx| {
                super::poll(s, tx);
                crate::chat::events::poll_chat(s, 64);
                crate::timeline::poll(s, tx);
            });
            if rt.state.messages.iter().any(|row| row.id == "cold-row") {
                rt.frame(1.0 / 60.0);
                if rt
                    .accessibility_json()
                    .to_string()
                    .contains("First cold transcript")
                {
                    break Instant::now();
                }
            }
            assert!(
                start.elapsed() < Duration::from_secs(20),
                "first transcript never arrived; trace={:?}",
                trace.0.lock().unwrap()
            );
            tokio::time::sleep(Duration::from_millis(2)).await;
        };
        assert_eq!(crate::workspace::active_session(&rt.state), Some("ses-b"));
        if !baseline {
            assert!(trace.time("window").unwrap() < trace.time("placement-done").unwrap());
            let elapsed = first - start;
            assert!(
                elapsed < Duration::from_millis(400),
                "cold switch first transcript took {} ms",
                elapsed.as_millis()
            );
            rt.update(crate::shell::command_palette::run_undo);
        }
        let min_until = Instant::now() + Duration::from_millis(450);
        let outline_deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < min_until
            || (!baseline
                && !rt.state.transcript_display.timeline.has_outline()
                && Instant::now() < outline_deadline)
        {
            rt.update(|s, tx| {
                crate::chat::events::poll_chat(s, 64);
                crate::timeline::poll(s, tx);
            });
            tokio::time::sleep(Duration::from_millis(4)).await;
        }
        let models = trace.count_after("model", start);
        let other = trace.count_after("catalogue", start);
        eprintln!(
            "cold switch first transcript={} ms; workspace catalogue GETs={}",
            (first - start).as_millis(),
            models + other
        );
        if !baseline {
            assert_eq!(
                models + other,
                0,
                "switch repeated workspace catalogue reads"
            );
            assert_eq!(trace.count_after("mutation", start), 0);
            assert_eq!(
                trace.count_after("window", start),
                1,
                "cold prefetch and active reader must share the same latest page"
            );
            assert!(
                !rt.state.reader.as_ref().unwrap().provisional(),
                "the shared read must become the authoritative reader page"
            );
            assert!(rt.state.transcript_display.timeline.has_outline());
            assert!(trace.time("outline").unwrap() >= trace.time("window-response").unwrap());
            let deadline = Instant::now() + Duration::from_secs(2);
            while rt
                .state
                .reader
                .as_ref()
                .is_none_or(|reader| !reader.has_visible_window())
            {
                assert!(
                    Instant::now() < deadline,
                    "authoritative transcript did not settle"
                );
                rt.update(|s, _| {
                    crate::chat::events::poll_chat(s, 64);
                });
                tokio::time::sleep(Duration::from_millis(4)).await;
            }
            rt.update(crate::shell::command_palette::run_undo);
            while trace.count_after("mutation", start) == 0 {
                assert!(
                    Instant::now() < deadline,
                    "authoritative Undo did not dispatch"
                );
                tokio::time::sleep(Duration::from_millis(4)).await;
            }
            rt.update(|s, tx| super::choose(s, "ses-slow".into(), tx));
            let deadline = Instant::now() + Duration::from_secs(2);
            while crate::workspace::active_session(&rt.state) != Some("ses-slow")
                || !rt.state.conversation_stream_connected
                || trace.time("slow-window").is_none()
            {
                rt.update(|s, tx| {
                    super::poll(s, tx);
                    crate::chat::events::poll_chat(s, 64);
                    crate::timeline::poll(s, tx);
                });
                assert!(
                    Instant::now() < deadline,
                    "slow session reads never started"
                );
                tokio::time::sleep(Duration::from_millis(4)).await;
            }
            assert_eq!(trace.count_after("slow-window", start), 1);
            rt.update(|s, tx| {
                super::choose(s, "ses-next".into(), tx);
            });
            let deadline = Instant::now() + Duration::from_secs(2);
            while crate::workspace::active_session(&rt.state) != Some("ses-next")
                || trace.time("cancelled-window").is_none()
                || trace.time("slow-outline").is_none()
            {
                rt.update(|s, tx| {
                    super::poll(s, tx);
                    crate::chat::events::poll_chat(s, 64);
                    crate::timeline::poll(s, tx);
                });
                rt.frame(1.0 / 60.0);
                assert!(
                    Instant::now() < deadline,
                    "newer switch did not cancel the old window and start the new outline"
                );
                tokio::time::sleep(Duration::from_millis(4)).await;
            }
            let placement = trace.time("next-placement-done").unwrap();
            assert!(trace.time("cancelled-window").unwrap() < placement);
            assert!(
                rt.state
                    .messages
                    .iter()
                    .all(|row| !row.body.contains("First cold transcript"))
            );

            let streaming = tokio::spawn(async move {
                for n in 0..200 {
                    if frames.send(json!({"type":"instance.event","instanceId":"owned","event":{
                        "type":"session.text.delta","data":{"sessionID":"ses-live",
                        "assistantMessageID":"assistant-live","ordinal":0,"delta":format!("{n}")}
                    }})).await.is_err() {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(12)).await;
                }
            });
            rt.update(|s, tx| super::choose(s, "ses-live".into(), tx));
            let deadline = Instant::now() + Duration::from_secs(2);
            while !rt
                .state
                .messages
                .iter()
                .any(|row| row.body.contains("Streaming transcript prefix"))
            {
                rt.update(|s, tx| {
                    super::poll(s, tx);
                    crate::chat::events::poll_chat(s, 64);
                    crate::timeline::poll(s, tx);
                });
                assert!(
                    Instant::now() < deadline,
                    "continuous streaming starved the first usable history prefix"
                );
                tokio::time::sleep(Duration::from_millis(4)).await;
            }
            assert!(
                !streaming.is_finished(),
                "the prefix must paint before streaming stops"
            );
            assert!(
                trace.time("cancelled-outline").unwrap()
                    < trace.time("live-placement-done").unwrap()
            );
            streaming.abort();
        }
    });
}

#[test]
fn cold_empty_session_paints_empty_state_while_stream_is_still_opening() {
    crate::platform::block_on(async {
        let trace = Traces::default();
        let (open_sse, gate) = bounded(1);
        let (backend, _server, frames) = fixture(trace.clone(), Some(gate)).await;
        backend.attest_server().await.unwrap();
        let (state, _) = fixture_state(&backend, false);
        let mut rt = Runtime::new(state, crate::view, (1400.0, 900.0), Env::new(false, 1.0));
        for _ in 0..4 {
            rt.frame(1.0 / 60.0);
        }
        let start = Instant::now();
        rt.update(|s, tx| super::choose(s, "ses-empty".into(), tx));
        while !rt
            .state
            .reader
            .as_ref()
            .is_some_and(crate::chat::reader::Reader::has_empty_preview)
        {
            rt.update(|s, tx| {
                super::poll(s, tx);
                crate::chat::events::poll_chat(s, 64);
            });
            assert!(
                start.elapsed() < Duration::from_secs(3),
                "placement-checked empty HTTP window never settled"
            );
            tokio::time::sleep(Duration::from_millis(4)).await;
        }
        assert!(trace.time("sse-open").is_none());
        assert_eq!(trace.count_after("window", start), 1);
        assert!(rt.state.reader.as_ref().unwrap().provisional());
        // Empty preview unlocks first paint/panel reads, but keeps mutation placement gate closed.
        assert!(crate::chat::reader::placement_pending(&rt.state));
        rt.frame(1.0 / 60.0);
        assert!(!crate::shell::panel_reads_deferred(&rt.state));
        assert!(
            rt.accessibility_json()
                .to_string()
                .contains(crate::strings::t("messageSection.empty.title"))
        );

        // Once the stream opens with an invalidating event before the prefetched empty window
        // settles, the live nonempty response replaces the empty preview and clears the mutation gate.
        trace.2.store(1, std::sync::atomic::Ordering::SeqCst);
        let _ = frames
            .send(json!({
                "type": "instance.event",
                "instanceId": "owned",
                "event": {
                    "type": "session.revert.cleared",
                    "data": { "sessionID": "ses-empty" }
                }
            }))
            .await;
        let _ = open_sse.try_send(());
        let deadline = Instant::now() + Duration::from_secs(3);
        while rt.state.messages.is_empty() || crate::chat::reader::placement_pending(&rt.state) {
            rt.update_if(|s, tx| crate::poll(s, start.elapsed().as_secs_f64(), tx));
            assert!(
                Instant::now() < deadline,
                "live nonempty window never replaced empty preview"
            );
            tokio::time::sleep(Duration::from_millis(4)).await;
        }
        assert_eq!(rt.state.messages[0].id, "live-after-empty");
        assert!(!rt.state.reader.as_ref().unwrap().has_empty_preview());
        assert!(!crate::chat::reader::placement_pending(&rt.state));
    });
}

#[test]
fn cached_empty_preview_clears_and_surfaces_error_when_live_read_fails() {
    crate::platform::block_on(async {
        let trace = Traces::default();
        let (backend, _server, _frames) = fixture(trace.clone(), None).await;
        backend.attest_server().await.unwrap();
        let (mut state, initial) = fixture_state(&backend, true);
        crate::git::connected_placed(&mut state, &initial, "root");
        crate::transport::start_bound_at(&mut state, initial, None, false, None, None);
        let mut rt = Runtime::new(state, crate::view, (1400.0, 900.0), Env::new(false, 1.0));
        let start = Instant::now();
        let pump = |rt: &mut Runtime<State>| {
            rt.update_if(|s, tx| crate::poll(s, start.elapsed().as_secs_f64(), tx));
            rt.frame(1.0 / 60.0);
        };
        for id in ["ses-empty", "ses-a"] {
            rt.update(|s, tx| super::choose(s, id.into(), tx));
            let deadline = Instant::now() + Duration::from_secs(20);
            while crate::workspace::active_session(&rt.state) != Some(id)
                || rt
                    .state
                    .reader
                    .as_ref()
                    .is_none_or(|reader| !reader.has_visible_window())
            {
                pump(&mut rt);
                assert!(Instant::now() < deadline, "could not settle {id}");
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        }
        // Returning to ses-empty with a failing live read must keep sends blocked during the
        // provisional cached empty preview, then clear the preview and surface the read error.
        trace.2.store(2, std::sync::atomic::Ordering::SeqCst);
        rt.update(|s, tx| super::choose(s, "ses-empty".into(), tx));
        let mut saw_cached_empty = false;
        let deadline = Instant::now() + Duration::from_secs(20);
        while !rt.state.history_error {
            pump(&mut rt);
            if let Some(reader) = rt.state.reader.as_ref()
                && reader.has_empty_preview()
            {
                saw_cached_empty = true;
                assert!(reader.provisional());
                assert!(reader.blocks_send());
            }
            assert!(
                Instant::now() < deadline,
                "ses-empty failed read never surfaced"
            );
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        assert!(
            saw_cached_empty,
            "cached empty preview should paint before live read fails"
        );
        assert!(
            !rt.state
                .reader
                .as_ref()
                .is_some_and(crate::chat::reader::Reader::has_empty_preview)
        );
        assert!(
            rt.state
                .reader
                .as_ref()
                .is_some_and(crate::chat::reader::Reader::can_retry)
        );
    });
}

#[test]
fn warm_rich_session_restores_hydrated_parts_before_window_response() {
    crate::platform::block_on(async {
        let trace = Traces::default();
        let (backend, _server, _frames) = fixture(trace.clone(), None).await;
        backend.attest_server().await.unwrap();
        let (mut state, initial) = fixture_state(&backend, true);
        crate::git::connected_placed(&mut state, &initial, "root");
        crate::transport::start_bound_at(&mut state, initial, None, false, None, None);
        let mut rt = Runtime::new(state, crate::view, (1400.0, 900.0), Env::new(false, 1.0));
        let start = Instant::now();
        let pump = |rt: &mut Runtime<State>| {
            rt.update_if(|s, tx| crate::poll(s, start.elapsed().as_secs_f64(), tx));
            rt.frame(1.0 / 60.0);
        };
        for id in ["ses-rich", "ses-a"] {
            rt.update(|s, tx| super::choose(s, id.into(), tx));
            let deadline = Instant::now() + Duration::from_secs(20);
            while crate::workspace::active_session(&rt.state) != Some(id)
                || rt
                    .state
                    .reader
                    .as_ref()
                    .is_none_or(|reader| !reader.has_visible_window())
            {
                pump(&mut rt);
                assert!(Instant::now() < deadline, "could not settle {id}");
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        }
        let (release, window_gate) = bounded(1);
        *trace.1.lock().unwrap() = Some(window_gate);
        let switched = Instant::now();
        rt.update(|s, tx| super::choose(s, "ses-rich".into(), tx));
        let deadline = switched + Duration::from_secs(20);
        while crate::workspace::active_session(&rt.state) != Some("ses-rich")
            || rt.state.messages.len() < 2
        {
            rt.update_if(|s, tx| crate::poll(s, start.elapsed().as_secs_f64(), tx));
            assert!(Instant::now() < deadline, "could not restore ses-rich");
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        assert!(rt.state.reader.as_ref().unwrap().provisional());
        let assistant = rt
            .state
            .messages
            .iter()
            .find(|row| row.id == "rich-asst")
            .expect("restored assistant row");
        assert!(
            !assistant.parts.is_empty(),
            "hydrated warm restore must preserve message parts before the window response arrives"
        );
        release.close();
    });
}

#[test]
fn warm_restore_rejects_stale_entry_after_background_prune() {
    crate::platform::block_on(async {
        let trace = Traces::default();
        let (backend, _server, frames) = fixture(trace.clone(), None).await;
        backend.attest_server().await.unwrap();
        let (mut state, initial) = fixture_state(&backend, true);
        crate::git::connected_placed(&mut state, &initial, "root");
        crate::transport::start_bound_at(&mut state, initial, None, false, None, None);
        let mut rt = Runtime::new(state, crate::view, (1400.0, 900.0), Env::new(false, 1.0));
        let start = Instant::now();
        let pump = |rt: &mut Runtime<State>| {
            rt.update_if(|s, tx| crate::poll(s, start.elapsed().as_secs_f64(), tx));
            rt.frame(1.0 / 60.0);
        };
        for id in ["ses-rich", "ses-a"] {
            rt.update(|s, tx| super::choose(s, id.into(), tx));
            let deadline = Instant::now() + Duration::from_secs(20);
            while crate::workspace::active_session(&rt.state) != Some(id)
                || rt
                    .state
                    .reader
                    .as_ref()
                    .is_none_or(|reader| !reader.has_visible_window())
            {
                pump(&mut rt);
                assert!(Instant::now() < deadline, "could not settle {id}");
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        }
        // Another client prunes ses-rich while ses-a is open; placement stamp stays unchanged,
        // but SSE hub advances ses-rich's history revision.
        let rich_fence = Backend {
            workspace: "owned".into(),
            session: "ses-rich".into(),
            ..backend.clone()
        }
        .history_fence();
        assert!(rich_fence.is_current());
        let _ = frames
            .send(json!({
                "type": "instance.event",
                "instanceId": "owned",
                "event": {
                    "type": "rpc.codenomad.session-pruning.pruned",
                    "data": { "sessionID": "ses-rich" }
                }
            }))
            .await;
        let deadline = Instant::now() + Duration::from_secs(3);
        while rich_fence.is_current() {
            pump(&mut rt);
            assert!(Instant::now() < deadline, "SSE hub never observed prune");
            tokio::time::sleep(Duration::from_millis(2)).await;
        }

        // Hold ses-rich's window response and return to ses-rich: warm cache must NOT paint stale parts.
        let (release, window_gate) = bounded(1);
        *trace.1.lock().unwrap() = Some(window_gate);
        rt.update(|s, tx| super::choose(s, "ses-rich".into(), tx));
        let deadline = Instant::now() + Duration::from_secs(20);
        while crate::workspace::active_session(&rt.state) != Some("ses-rich") {
            pump(&mut rt);
            assert!(Instant::now() < deadline, "never bound back to ses-rich");
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        for _ in 0..8 {
            pump(&mut rt);
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(
            rt.state.messages.is_empty(),
            "pruned warm entry must be rejected instead of painting stale technical parts"
        );
        release.close();
    });
}

#[test]
fn revoked_window_watch_from_step_started_rejects_stale_empty_prefetch() {
    crate::platform::block_on(async {
        let trace = Traces::default();
        let (backend, _server, frames) = fixture(trace.clone(), None).await;
        backend.attest_server().await.unwrap();
        let (mut state, initial) = fixture_state(&backend, true);
        crate::git::connected_placed(&mut state, &initial, "root");
        crate::transport::start_bound_at(&mut state, initial, None, false, None, None);
        let mut rt = Runtime::new(state, crate::view, (1400.0, 900.0), Env::new(false, 1.0));
        let start = Instant::now();
        let pump = |rt: &mut Runtime<State>| {
            rt.update_if(|s, tx| crate::poll(s, start.elapsed().as_secs_f64(), tx));
            rt.frame(1.0 / 60.0);
        };
        // Settle ses-a so the shared SSE hub is open and observing live events.
        rt.update(|s, tx| super::choose(s, "ses-a".into(), tx));
        let deadline = Instant::now() + Duration::from_secs(20);
        while crate::workspace::active_session(&rt.state) != Some("ses-a")
            || rt
                .state
                .reader
                .as_ref()
                .is_none_or(|reader| !reader.has_visible_window())
        {
            pump(&mut rt);
            assert!(Instant::now() < deadline, "could not settle ses-a");
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        let target = Backend {
            workspace: "owned".into(),
            session: "ses-empty".into(),
            ..backend.clone()
        };
        let window_fence = target.history_fence().prefetched_window_fence();
        assert!(window_fence.preview_current());
        let _ = frames
            .send(json!({
                "type": "instance.event",
                "instanceId": "owned",
                "event": {
                    "type": "session.step.started",
                    "data": { "sessionID": "ses-empty" }
                }
            }))
            .await;
        let deadline = Instant::now() + Duration::from_secs(3);
        while window_fence.preview_current() {
            pump(&mut rt);
            assert!(
                Instant::now() < deadline,
                "session.step.started must revoke WindowFence::preview_current"
            );
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        // History revision itself stayed unchanged, proving preview_current catches live-watch revocations.
        assert!(window_fence.boundary().is_current());

        // Selecting the session afterwards settles on an authoritative window, not the revoked preview.
        rt.update(|s, tx| super::choose(s, "ses-empty".into(), tx));
        let deadline = Instant::now() + Duration::from_secs(20);
        while crate::workspace::active_session(&rt.state) != Some("ses-empty")
            || rt
                .state
                .reader
                .as_ref()
                .is_none_or(|reader| reader.provisional() || !reader.has_visible_window())
        {
            pump(&mut rt);
            assert!(
                Instant::now() < deadline,
                "ses-empty must settle on its authoritative window after the revoked prefetch"
            );
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    });
}

#[test]
fn blocked_unavailable_prefetch_does_not_repeat_cold_latest_window() {
    crate::platform::block_on(async {
        let trace = Traces::default();
        let (backend, _server, _frames) = fixture(trace.clone(), None).await;
        backend.attest_server().await.unwrap();
        let (mut state, initial) = fixture_state(&backend, true);
        crate::git::connected_placed(&mut state, &initial, "root");
        crate::transport::start_bound_at(&mut state, initial, None, false, None, None);
        let mut rt = Runtime::new(state, crate::view, (1400.0, 900.0), Env::new(false, 1.0));
        let start = Instant::now();
        let pump = |rt: &mut Runtime<State>| {
            rt.update_if(|s, tx| crate::poll(s, start.elapsed().as_secs_f64(), tx));
            rt.frame(1.0 / 60.0);
        };
        // Settle ses-a first so the shared SSE hub is open and prefetch uses an observed fence.
        rt.update(|s, tx| super::choose(s, "ses-a".into(), tx));
        let deadline = Instant::now() + Duration::from_secs(20);
        while crate::workspace::active_session(&rt.state) != Some("ses-a")
            || rt
                .state
                .reader
                .as_ref()
                .is_none_or(|reader| !reader.has_visible_window())
        {
            pump(&mut rt);
            assert!(Instant::now() < deadline, "could not settle ses-a");
            tokio::time::sleep(Duration::from_millis(2)).await;
        }

        trace.2.store(3, std::sync::atomic::Ordering::SeqCst);
        let switched = Instant::now();
        rt.update(|s, tx| super::choose(s, "ses-empty".into(), tx));
        let deadline = Instant::now() + Duration::from_secs(20);
        while !rt.state.history_error {
            pump(&mut rt);
            assert!(
                Instant::now() < deadline,
                "blocked/unavailable prefetch never surfaced history_error"
            );
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        assert_eq!(
            trace.count_after("window", switched),
            4,
            "blocked/unavailable prefetch must count as the initial attempt (1 + 3 retries = 4), not fire an extra immediate cold_latest window request (5)"
        );
        assert!(
            rt.state
                .reader
                .as_ref()
                .is_some_and(crate::chat::reader::Reader::can_retry)
        );
    });
}
