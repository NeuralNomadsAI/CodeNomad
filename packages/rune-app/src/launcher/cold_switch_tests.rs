mod cold_open;
mod prefetch_fences;
mod warm_restore;

use super::{Backend, Project, Session, bounded};
use crate::{Phase, State, files::test_http::Http};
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
        while let Some(socket) =
            codenomad_client::runtime::until_closed(&hold, http.accept_socket()).await
        {
            let hold = hold.clone();
            let trace = trace.clone();
            let incoming = incoming.clone();
            let sse_gate = sse_gate.clone();
            crate::platform::spawn(async move {
                let Some(mut request) = Http::read_until_closed(socket, &hold).await else {
                    return;
                };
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
                    request
                        .send_cancellable(&response_headers, response.as_bytes())
                        .await;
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
