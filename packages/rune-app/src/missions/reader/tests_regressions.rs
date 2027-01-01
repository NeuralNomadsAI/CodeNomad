mod interrupted_reads;
mod lookups;

use super::{
    tests::{header_with, header_with_reports, query_params, task_and_report, text_reply},
    *,
};
use crate::{
    backend::Backend,
    files::test_http::{Http, wait},
    missions::directory::Panel,
    platform::reads::Reads,
};
use codenomad_client::{
    Receiver, bounded,
    missions::{ContentSelector, Status, Summary},
};
use rune::{Env, Runtime};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::JoinHandle,
};

struct MockHttp {
    backend: Backend,
    server: JoinHandle<()>,
}

impl Drop for MockHttp {
    fn drop(&mut self) {
        self.server.abort();
    }
}

impl MockHttp {
    async fn spawn(
        handler: impl Fn(String, Value) -> (u16, Value) + Send + Sync + 'static,
    ) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut backend =
            Backend::connect(&format!("http://{}", listener.local_addr().unwrap()), "")
                .await
                .unwrap();
        backend.workspace = "project".into();
        backend.session = "session".into();
        let handler = Arc::new(handler);
        let server = tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let handler = handler.clone();
                tokio::spawn(async move {
                    serve_connection(socket, handler).await;
                });
            }
        });
        Self { backend, server }
    }

    async fn spawn_query(
        handler: impl Fn(HashMap<String, String>) -> (u16, Value) + Send + Sync + 'static,
    ) -> Self {
        Self::spawn(move |header, _| handler(query_params(&header))).await
    }
}

async fn serve_connection(
    mut socket: TcpStream,
    handler: Arc<dyn Fn(String, Value) -> (u16, Value) + Send + Sync>,
) {
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    let header_end = loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
        if buf.len() >= 32_768 {
            return;
        }
        match socket.read(&mut chunk).await {
            Ok(0) | Err(_) => return,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
        }
    };
    let Ok(header) = String::from_utf8(buf[..header_end].to_vec()) else {
        return;
    };
    let content_length = header
        .lines()
        .find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().ok())
                .flatten()
        })
        .unwrap_or(0);
    if content_length > 65_536 {
        return;
    }
    let mut body_bytes = buf.split_off(header_end);
    if body_bytes.len() < content_length {
        let missing = content_length - body_bytes.len();
        let mut tail = vec![0u8; missing];
        if socket.read_exact(&mut tail).await.is_err() {
            return;
        }
        body_bytes.extend_from_slice(&tail);
    }
    let body_slice = &body_bytes[..content_length];
    let body = if body_slice.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(body_slice).unwrap_or(Value::Null)
    };
    let (status, reply) = handler(header, body);
    let payload = if status == 204 {
        Vec::new()
    } else {
        serde_json::to_vec(&reply).unwrap()
    };
    let response_header = format!(
        "HTTP/1.1 {status} Fixture\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        payload.len()
    );
    let _ = socket.write_all(response_header.as_bytes()).await;
    let _ = socket.write_all(&payload).await;
}

async fn wait_until<T>(wake_rx: &Receiver<()>, mut step: impl FnMut() -> Option<T>) -> T {
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            if let Some(done) = step() {
                return done;
            }
            wake_rx.recv().await.expect("wake channel closed");
            while wake_rx.try_recv().is_ok() {}
        }
    })
    .await
    .expect("mission reader regression deadline")
}

fn noop_wake() -> Wake {
    Arc::new(|| {})
}

fn summary_row(id: &str, title: &str) -> Summary {
    Summary {
        id: id.into(),
        parent_id: None,
        title: Some(title.into()),
        objective: "Fixture".into(),
        status: Status::Active,
        run_state: None,
        coordinator_session_id: "ses_fixture".into(),
        updated_at: 0.0,
        revision: 1,
        finish_sequence: None,
        task_count: None,
        waiting_input: false,
    }
}

#[test]
fn switching_overview_to_another_mission_keeps_reader_open_and_toggles_on_second_click() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.workspace = "project".into();
        let mut panel = Panel::new(
            backend,
            Some("project".into()),
            Reads::default(),
            noop_wake(),
        );
        panel.summaries = vec![summary_row("msn_a", "Alpha"), summary_row("msn_b", "Beta")];

        assert!(panel.toggle_overview("msn_a"));
        assert!(panel.reader.is_overview_open("msn_a"));
        assert_eq!(panel.selected.as_deref(), Some("msn_a"));

        // Clicking Mission B's eye while Mission A's overview is open must switch to B, not close.
        assert!(panel.toggle_overview("msn_b"));
        assert!(panel.reader.is_overview_open("msn_b"));
        assert_eq!(panel.selected.as_deref(), Some("msn_b"));

        // Clicking Mission B's eye again toggles the reader closed.
        assert!(!panel.toggle_overview("msn_b"));
        assert!(!panel.has_reader());
    });
}

#[test]
fn running_task_keeps_progress_as_current_without_counting_a_completion() {
    let (task, report) = task_and_report(
        "tsk_live",
        "live",
        "Live",
        "dispatching",
        "progress",
        &[],
        0,
    );
    let snap = header_with_reports("msn_1", 2, json!({}), vec![task], vec![report]);
    let task = snap.tasks.find_by_key("live").unwrap();
    assert!(current_task_report(task).is_some());
    let (completed, blockers) = super::reports::overview_progress(&snap);
    assert!(completed.is_empty() && blockers.is_empty());
}

#[test]
fn withdrawn_and_mismatched_task_reports_render_only_as_history_disclosures() {
    crate::platform::block_on(async {
        let report_requests = Arc::new(AtomicUsize::new(0));
        let req_c = report_requests.clone();
        let mock = MockHttp::spawn_query(move |params| {
            let field = params.get("field").map(String::as_str).unwrap_or_default();
            if params.contains_key("result") && field == "summary" {
                req_c.fetch_add(1, Ordering::SeqCst);
                text_reply(2, "Old attempt body")
            } else {
                (404, json!({}))
            }
        })
        .await;
        let backend = mock.backend.clone();

        let (wake_tx, wake_rx) = bounded(32);
        let wake: Wake = Arc::new(move || {
            let _ = wake_tx.try_send(());
        });
        let mut panel = Panel::new(backend, Some("project".into()), Reads::default(), wake);
        panel.detail.observe("msn_1", 2);
        // Task is withdrawn while its nested report was completed: not a current report.
        let (task, rep) = task_and_report(
            "tsk_old",
            "task-old",
            "Retried Task",
            "withdrawn",
            "completed",
            &[],
            0,
        );
        let snap = header_with_reports("msn_1", 2, json!({}), vec![task], vec![rep]);
        assert!(current_task_report(snap.tasks.find_by_key("task-old").unwrap()).is_none());
        assert_eq!(
            task_history_reports(&snap, snap.tasks.find_by_key("task-old").unwrap()).len(),
            1
        );

        panel.detail.snapshot = Some(snap);
        panel.selected = Some("msn_1".into());
        panel
            .reader
            .open_task("msn_1".into(), "tsk_old".into(), "task-old".into());

        let mut rt = Runtime::new(
            super::tests::TestState::new(panel),
            |p, _| {
                crate::strings::with_locale("en", || {
                    super::view::view(
                        p,
                        super::tests::TestState::owner,
                        |p: &mut super::tests::TestState, _| {
                            let _ = p.close_reader();
                        },
                    )
                })
            },
            (960.0, 720.0),
            Env::new(false, 1.0),
        );

        rt.update(|p, _| {
            p.poll();
        });
        for _ in 0..4 {
            rt.frame(1.0 / 60.0);
        }
        assert_eq!(
            report_requests.load(Ordering::SeqCst),
            0,
            "history report must not fetch while disclosure is closed"
        );
        let (x, y) = rt
            .find("mission-reader-toggle-history-report-rep_tsk_old")
            .expect("history disclosure button");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        for _ in 0..4 {
            rt.frame(1.0 / 60.0);
        }

        wait_until(&wake_rx, || {
            rt.update(|p, _| {
                p.poll();
            });
            for _ in 0..4 {
                rt.frame(1.0 / 60.0);
            }
            rt.accessibility_json()
                .to_string()
                .contains("Old attempt body")
                .then_some(())
        })
        .await;
        assert_eq!(report_requests.load(Ordering::SeqCst), 1);
    });
}

#[test]
fn hidden_panel_preserves_refresh_and_suspend_revalidates_on_return() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.workspace = "project".into();
        let reads = Reads::default();
        let (wake_tx, _wake_rx) = bounded(16);
        let wake: Wake = Arc::new(move || {
            let _ = wake_tx.try_send(());
        });
        let mut panel = Panel::new(backend, Some("project".into()), reads, wake);
        panel.detail.observe("msn_1", 2);
        panel.detail.snapshot = Some(header_with("msn_1", 2, json!({}), vec![]));
        panel.selected = Some("msn_1".into());
        panel.reader.open_overview("msn_1".into());
        // Schedule a refresh while visible (draining both initial Summaries/Calendars
        // requests so no cancelled client socket sits in the mock TcpListener backlog), then hide
        // the right panel while the reader stays open.
        panel.show(true);
        for _ in 0..2 {
            let req = wait(http.accept()).await;
            let _ = req.try_reply(503, json!({})).await;
        }
        panel.invalidate(Some(("msn_1", 3)), 10.0);
        panel.show(false);
        assert!(panel.has_reader());
        assert!(panel.detail.snapshot.is_some());

        // Suspending an inactive tab cancels flights and triggers detail revalidation on next poll.
        panel.suspend();
        assert!(panel.has_reader());
        http.quiet().await;
        panel.poll();
        let req = wait(http.accept()).await;
        assert!(
            req.header
                .starts_with("GET /api/workspaces/project/missions/v3/msn_1/map "),
            "returning from suspended tab must revalidate the open Mission, got: {}",
            req.header
        );
        let _ = req.try_reply(503, json!({})).await;
    });
}

#[test]
fn overview_falls_back_to_recorded_results_and_disables_links_to_absent_steps() {
    let backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    let mut panel = Panel::new(
        backend,
        Some("project".into()),
        Reads::default(),
        noop_wake(),
    );
    let (done_task, done_rep) = task_and_report(
        "tsk_done",
        "task-done",
        "Completed Work",
        "completed",
        "completed",
        &["task-gone"],
        0,
    );
    let (blocked_task, blocked_rep) = task_and_report(
        "tsk_blk",
        "task-blk",
        "Blocked Work",
        "needs-input",
        "blocked",
        &[],
        1,
    );
    // No summary and no briefing -> Overview falls back to recorded results & obstacles.
    panel.detail.observe("msn_1", 5);
    panel.detail.snapshot = Some(header_with_reports(
        "msn_1",
        5,
        json!({}),
        vec![done_task, blocked_task],
        vec![done_rep, blocked_rep],
    ));
    panel.selected = Some("msn_1".into());
    panel.reader.open_overview("msn_1".into());

    let mut rt = Runtime::new(
        super::tests::TestState::new(panel),
        |p, _| {
            crate::strings::with_locale("en", || {
                super::view::view(
                    p,
                    super::tests::TestState::owner,
                    |p: &mut super::tests::TestState, _| {
                        let _ = p.close_reader();
                    },
                )
            })
        },
        (960.0, 720.0),
        Env::new(false, 1.0),
    );

    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    let overview_tree = rt.accessibility_json().to_string();
    assert!(overview_tree.contains("Completed Work"));
    assert!(overview_tree.contains("Blocked Work"));

    for key in [
        "mission-reader-progress-recorded-task-done",
        "mission-reader-dep-task-gone",
    ] {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} is not shown"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        for _ in 0..4 {
            rt.frame(1.0 / 60.0);
        }
        assert!(rt.state.reader.is_task_open("msn_1", "tsk_done"));
    }
}

#[test]
fn return_focus_tracks_first_trigger_and_restores_on_close() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.workspace = "project".into();
        let mut panel = Panel::new(
            backend,
            Some("project".into()),
            Reads::default(),
            noop_wake(),
        );

        assert!(panel.toggle_overview("msn_1"));
        panel
            .reader
            .set_return_focus("mission-toolbar-overview".into());
        // Navigating inside the reader must not overwrite the opening trigger.
        panel
            .reader
            .open_task("msn_1".into(), "tsk_a".into(), "task-a".into());
        assert_eq!(
            panel.close_reader().as_deref(),
            Some("mission-toolbar-overview")
        );
        assert!(panel.close_reader().is_none());
    });
}
