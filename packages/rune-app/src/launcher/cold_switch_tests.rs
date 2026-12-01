use super::{Backend, Project, Session, bounded};
use crate::{Phase, State, files::test_http::Http, transport::Event};
use rune::{Env, Runtime};
use serde_json::json;
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[derive(Clone, Default)]
struct Traces(Arc<Mutex<Vec<(&'static str, Instant)>>>);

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

async fn fixture(trace: Traces) -> (Backend, codenomad_client::Receiver<()>) {
    let http = Http::new().await;
    let backend = http.backend.clone();
    let (hold, live) = bounded(1);
    crate::platform::spawn(async move {
        while let Some(mut request) =
            codenomad_client::runtime::until_closed(&hold, http.accept()).await
        {
            let hold = hold.clone();
            let trace = trace.clone();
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
                if path == "/api/events" {
                    tokio::time::sleep(Duration::from_millis(250)).await;
                    trace.record("sse-open");
                    request.send_open("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n",
                        b"data: {\"type\":\"instance.eventStatus\",\"instanceId\":\"owned\",\"status\":\"connected\"}\n\n").await;
                    hold.closed().await;
                    return;
                }
                if path.ends_with("/session-history/window")
                    || path.ends_with("/session-history/outline")
                {
                    let outline = path.ends_with("/outline");
                    let prefetched = header.contains("x-codenomad-history-placement: 1");
                    let stage = if outline { "outline" } else { "window" };
                    trace.record(stage);
                    tokio::time::sleep(Duration::from_millis(if outline { 95 } else { 70 })).await;
                    let id = request.body["sessionID"].as_str().unwrap();
                    let value = if outline {
                        json!({"status":"outline","entries":[{"id":"cold-row","type":"user","seq":1,
                            "tools":0,"reasoning":0}],"cursor":null,"total":1,"checkpoints":[
                            {"after":-1,"through":1,"digest":"a".repeat(64),"changed":true}
                        ]})
                    } else {
                        json!({"status":"window","messages":[{"id":"cold-row","type":"user",
                            "text": if id == "ses-b" { "First cold transcript" } else { "Other transcript" }}],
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
                    request.send(&response_headers, response.as_bytes()).await;
                    return;
                }
                let value = if path == "/api/meta" {
                    json!({"apiContract":1,"serverId":"cold-switch-fixture","capabilities":["history-prefetch"]})
                } else if let Some(id) = path.rsplit_once("/api/session/").map(|(_, id)| id)
                    && !id.contains('/')
                    && id.starts_with("ses-")
                {
                    if header.contains("x-codenomad-session-placement: 1") {
                        trace.record("placement");
                        tokio::time::sleep(Duration::from_millis(if id == "ses-slow" {
                            300
                        } else {
                            35
                        }))
                        .await;
                        trace.record("placement-done");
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
    (backend, live)
}

#[test]
fn cold_switch_paints_before_sse_and_keeps_the_checkout_catalogue() {
    crate::platform::block_on(async {
        let trace = Traces::default();
        let (backend, _server) = fixture(trace.clone()).await;
        backend.attest_server().await.unwrap();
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
        launcher.sessions = ["ses-a", "ses-b", "ses-slow"]
            .into_iter()
            .map(|id| Session {
                id: id.into(),
                title: id.into(),
            })
            .collect();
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
        let (out, rx) = bounded(8);
        state.incoming = Some(rx);
        out.try_send(Event::Connected(initial)).unwrap();
        out.try_send(Event::AgentHint(true)).unwrap();

        let view = |s: &State, cx: &mut rune::Cx<State>| crate::view(s, cx);
        let mut rt = Runtime::new(state, view, (1400.0, 900.0), Env::new(false, 1.0));
        for _ in 0..4 {
            rt.frame(1.0 / 60.0);
        }
        let settle = Instant::now() + Duration::from_secs(3);
        while rt.state.agent.as_ref().is_none_or(|a| !a.idle())
            || trace.time("model").is_none()
            || !rt.state.composer.picker.commands_settled()
        {
            assert!(
                Instant::now() < settle,
                "initial workspace catalogue did not settle"
            );
            crate::chat::events::poll_chat(&mut rt.state, 64);
            rt.state
                .composer
                .picker
                .poll(&rt.state.reads, &rt.state.wake);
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
                start.elapsed() < Duration::from_secs(5),
                "first transcript never arrived; trace={:?}",
                trace.0.lock().unwrap()
            );
            tokio::time::sleep(Duration::from_millis(2)).await;
        };
        assert_eq!(crate::workspace::active_session(&rt.state), Some("ses-b"));
        if !baseline {
            assert!(trace.time("window").unwrap() < trace.time("placement-done").unwrap());
            assert!(trace.time("sse-open").is_none_or(|opened| first < opened));
            assert!(first - start < Duration::from_millis(200));
            rt.update(crate::shell::command_palette::run_undo);
        }
        let until = Instant::now() + Duration::from_millis(450);
        while Instant::now() < until {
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
            assert!(rt.state.transcript_display.timeline.has_outline());
            assert!(trace.time("outline").unwrap() >= trace.time("placement-done").unwrap());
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
            rt.update(|s, tx| {
                assert_eq!(
                    super::pending_selection(s).map(|(id, _)| id),
                    Some("ses-slow")
                );
                super::choose(s, "ses-a".into(), tx);
            });
            // Returning to A may use its warm cache, but must supersede the slow cold selection.
            assert_ne!(
                super::pending_selection(&rt.state).map(|(id, _)| id),
                Some("ses-slow")
            );
            let deadline = Instant::now() + Duration::from_secs(2);
            while crate::workspace::active_session(&rt.state) != Some("ses-a") {
                rt.update(|s, tx| {
                    super::poll(s, tx);
                });
                assert!(Instant::now() < deadline, "newer switch was not admitted");
                tokio::time::sleep(Duration::from_millis(4)).await;
            }
            assert!(
                rt.state
                    .messages
                    .iter()
                    .all(|row| !row.body.contains("First cold transcript"))
            );
        }
    });
}
