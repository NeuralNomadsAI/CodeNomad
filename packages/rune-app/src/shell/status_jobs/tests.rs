use super::{
    model::{
        JOBS_PAGE_SIZE, ProgressView, collapsed_summary, format_eta, page_slice, real_progress,
        sort_jobs, total_pages,
    },
    poll,
    state::{EVENT_COALESCE_SECS, JobsErrorKind},
    view,
};
use crate::{
    State,
    backend::Backend,
    files::test_http::{Http, wait},
    platform,
    shell::right_panel_customize,
};
use codenomad_client::{
    session_jobs::{SessionJob, SessionJobKind, SessionJobProgress, SessionJobStatus},
    transport::WorkspaceEvent,
};
use rune::{Env, Key, KeyEvent, Mods, Runtime, Tx, col, rune_json::Value};
use rune_theme_codenomad::{
    layout::{self, Layout},
    status_panel,
};
use serde_json::json;

fn sample_job(
    id: &str,
    session_id: &str,
    kind: SessionJobKind,
    status: SessionJobStatus,
    started_ms: u64,
    title: Option<&str>,
    progress: Option<SessionJobProgress>,
) -> SessionJob {
    SessionJob {
        id: id.into(),
        session_id: session_id.into(),
        kind,
        status,
        title: title.map(str::to_owned),
        started_ms,
        completed_ms: (status != SessionJobStatus::Running).then_some(started_ms + 500),
        progress,
    }
}

fn find_key<'a>(node: &'a Value, key: &str) -> Option<&'a Value> {
    if node.get("key").and_then(Value::as_str) == Some(key) {
        return Some(node);
    }
    node.get("children")
        .and_then(Value::as_array)?
        .iter()
        .find_map(|child| find_key(child, key))
}

fn collect_roles<'a>(node: &'a Value, role: &str, out: &mut Vec<&'a Value>) {
    if node.get("role").and_then(Value::as_str) == Some(role) {
        out.push(node);
    }
    for child in node
        .get("children")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        collect_roles(child, role, out);
    }
}

fn send_key(rt: &mut Runtime<State>, key: Key) {
    let ev = KeyEvent {
        key,
        mods: Mods::default(),
    };
    rt.key(ev.clone());
    rt.key_up(ev);
    rt.frame(1.0 / 60.0);
}

fn click_key(rt: &mut Runtime<State>, key: &str) {
    let (x, y) = rt
        .find(key)
        .unwrap_or_else(|| panic!("expected element `{key}`"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
}

fn click_jobs_trigger(rt: &mut Runtime<State>) {
    let trigger = rt
        .elements()
        .into_iter()
        .find(|el| {
            el.key.as_deref() == Some("trigger") && el.path.contains("status-section-header-jobs")
        })
        .expect("stable Background Jobs disclosure trigger inside status-section-header-jobs");
    let [x, y, w, h] = trigger.target;
    rt.pointer_down(x + w * 0.5, y + h * 0.5);
    rt.pointer_up(x + w * 0.5, y + h * 0.5);
    rt.frame(1.0 / 60.0);
}

fn chat_state_with_session(backend: &Backend) -> State {
    let mut s = crate::init();
    let project = crate::catalog::Project {
        id: backend.workspace.clone(),
        path: backend
            .session_directory
            .clone()
            .unwrap_or_else(|| "/repo".into()),
        temporary: false,
    };
    let mut launcher = crate::launcher::Launcher::fixture();
    launcher.connection = Some(backend.clone());
    launcher.projects = vec![project.clone()];
    launcher.project = Some(project);
    s.screen = crate::Screen::Chat {
        launcher: Some(Box::new(launcher)),
    };
    s.transcript_display.messages.seed_backend(backend.clone());
    s.status_services.bind(backend);
    s.status_services.online(true);
    s
}

fn single_job_json(id: &str, session_id: &str, kind: &str, status: &str) -> serde_json::Value {
    json!({
        "jobs": [{
            "id": id,
            "sessionId": session_id,
            "kind": kind,
            "status": status,
            "startedMs": 1_700_000_000_000u64
        }]
    })
}

fn render_en(s: &State, cx: &mut rune::Cx<State>) -> rune::El {
    layout::render(cx, |_| {
        crate::strings::with_locale("en", || col().full_width().children(view(s)))
    })
}

fn emit_jobs_changed(s: &mut State, workspace_id: &str, session_id: &str) {
    s.status_services
        .event(&WorkspaceEvent::SessionJobsChanged {
            workspace_id: workspace_id.into(),
            session_id: session_id.into(),
        });
}

fn poll_visible(s: &mut State, now: f64, status_visible: bool, tx: &mut Tx) -> bool {
    s.status_services.show(status_visible);
    poll(s, now, tx)
}

async fn settle_jobs(s: &mut State, now: f64, tx: &mut Tx) {
    wait(async {
        while s.status_services.jobs.loading() {
            poll_visible(s, now, true, tx);
            tokio::task::yield_now().await;
        }
    })
    .await;
}

async fn settle_jobs_rt(rt: &mut Runtime<State>, now: f64) {
    wait(async {
        while rt.state.status_services.jobs.loading() {
            rt.update(|s, tx| {
                let _ = poll_visible(s, now, true, tx);
            });
            tokio::task::yield_now().await;
        }
    })
    .await;
    rt.frame(now);
}

fn prog(progress: Option<f64>, total: Option<f64>, eta_seconds: Option<f64>) -> SessionJobProgress {
    SessionJobProgress {
        progress,
        total,
        phase: None,
        message: None,
        eta_seconds,
    }
}

#[test]
fn real_progress_never_assumes_zero_and_formats_determinate_ratios_and_eta() {
    assert_eq!(real_progress(None), ProgressView::default());
    let mut queued = prog(None, Some(10.0), None);
    queued.phase = Some("queued".into());
    assert_eq!(real_progress(Some(&queued)), ProgressView::default());
    assert_eq!(
        real_progress(Some(&prog(Some(-1.0), Some(10.0), None))),
        ProgressView::default()
    );
    assert_eq!(
        real_progress(Some(&prog(Some(2.0), Some(0.0), None))),
        ProgressView::default()
    );
    assert_eq!(
        real_progress(Some(&prog(Some(4.0), None, None))),
        ProgressView::default()
    );
    assert_eq!(
        real_progress(Some(&prog(Some(0.25), None, None))),
        ProgressView {
            ratio: Some(0.25),
            text: Some("25%".into()),
        }
    );
    assert_eq!(
        real_progress(Some(&prog(Some(3.0), Some(10.0), None))),
        ProgressView {
            ratio: Some(0.3),
            text: Some("3/10 · 30%".into()),
        }
    );

    assert_eq!(
        format_eta(
            SessionJobStatus::Running,
            Some(&prog(None, None, Some(0.4))),
            "en"
        )
        .as_deref(),
        Some("<1s left")
    );
    assert_eq!(
        format_eta(
            SessionJobStatus::Running,
            Some(&prog(None, None, Some(4.5))),
            "en"
        )
        .as_deref(),
        Some("~5s left")
    );
    assert_eq!(
        format_eta(
            SessionJobStatus::Running,
            Some(&prog(None, None, Some(125.0))),
            "en"
        )
        .as_deref(),
        Some("~2m 5s left")
    );
    assert_eq!(
        format_eta(
            SessionJobStatus::Completed,
            Some(&prog(None, None, Some(12.0))),
            "en"
        ),
        None
    );
}

#[test]
fn sorting_pagination_and_collapsed_summary_keep_all_256_jobs_reachable() {
    let mut jobs = Vec::with_capacity(256);
    for i in 0..256 {
        let status = match i {
            1 => SessionJobStatus::Running,
            2 => SessionJobStatus::Error,
            3 => SessionJobStatus::Running,
            _ => SessionJobStatus::Completed,
        };
        jobs.push(sample_job(
            &format!("job_{i:03}"),
            "ses_1",
            SessionJobKind::Subagent,
            status,
            1_000 + i as u64,
            Some("Task"),
            None,
        ));
    }
    sort_jobs(&mut jobs);
    assert_eq!(jobs[0].id, "job_003");
    assert_eq!(jobs[1].id, "job_001");
    assert_eq!(jobs[2].id, "job_002");

    assert_eq!(total_pages(jobs.len()), 256 / JOBS_PAGE_SIZE);
    let (first_page, p0, pages) = page_slice(&jobs, 0);
    assert_eq!((p0, pages, first_page.len()), (0, 8, JOBS_PAGE_SIZE));
    let (last_page, p_last, _) = page_slice(&jobs, 99);
    assert_eq!((p_last, last_page.len()), (7, JOBS_PAGE_SIZE));
    assert_eq!(
        last_page.last().map(|j| j.id.as_str()),
        jobs.last().map(|j| j.id.as_str())
    );

    assert_eq!(
        collapsed_summary(&jobs[..2], "en").as_deref(),
        Some("2 running")
    );
    assert_eq!(
        collapsed_summary(&jobs[..3], "en").as_deref(),
        Some("2/3 running")
    );
}

#[test]
fn folded_by_default_zero_get_before_expand_empty_state_and_reopen_after_empty() {
    right_panel_customize::reset();
    platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.session = "ses_1".into();
        backend.session_directory = Some("/repo".into());

        let s = chat_state_with_session(&backend);
        assert!(
            !s.status_services.jobs.expanded,
            "Background Jobs section must start collapsed"
        );

        let render = |s: &State, cx: &mut rune::Cx<State>| {
            layout::render(cx, |_| {
                crate::strings::with_locale("en", || {
                    let (content, overlays) =
                        status_panel::collect_overlays(&Default::default(), || {
                            col().full_width().children(view(s))
                        });
                    layout::with_overlays(content, overlays)
                })
            })
        };
        let mut rt = Runtime::new(s, render, (360.0, 640.0), Env::new(true, 1.0));
        rt.frame(0.0);

        // Stable disclosure trigger stays accessible even before any read or when empty.
        assert!(rt.find("status-jobs").is_some());
        assert!(rt.find("status-section-header-jobs").is_some());
        assert!(rt.find("status-jobs-list").is_none());

        // Polling while folded (even after SessionJobsChanged) sends zero HTTP requests.
        rt.update(|s, tx| {
            let _ = poll_visible(s, 0.1, true, tx);
            emit_jobs_changed(s, "owned", "ses_1");
            let _ = poll_visible(s, 0.5, true, tx);
        });
        assert!(!rt.state.status_services.jobs.loading());
        http.quiet().await;

        // Explicit expansion via the stable header trigger dispatches strictly GET (never POST).
        click_jobs_trigger(&mut rt);
        assert!(rt.state.status_services.jobs.expanded);
        rt.update(|s, tx| {
            let _ = poll_visible(s, 1.0, true, tx);
        });
        assert!(rt.state.status_services.jobs.loading());
        let req = http.accept().await;
        assert!(
            req.header
                .starts_with("GET /api/workspaces/owned/sessions/ses_1/jobs HTTP/"),
            "expected read-only GET without query params, got: {}",
            req.header
        );
        req.reply(200, json!({ "jobs": [] })).await;

        settle_jobs_rt(&mut rt, 1.0).await;
        assert!(
            rt.find("status-jobs-empty").is_some(),
            "successful empty response must render the empty state"
        );

        // Collapse after empty: trigger remains reachable, zero GETs.
        click_jobs_trigger(&mut rt);
        assert!(!rt.state.status_services.jobs.expanded);
        assert!(rt.find("status-section-header-jobs").is_some());
        assert!(rt.find("status-jobs-empty").is_none());
        http.quiet().await;

        // Reopening after empty dispatches a fresh GET and renders newly returned jobs.
        click_jobs_trigger(&mut rt);
        assert!(rt.state.status_services.jobs.expanded);
        rt.update(|s, tx| {
            let _ = poll_visible(s, 2.0, true, tx);
        });
        let req2 = http.accept().await;
        assert!(
            req2.header
                .starts_with("GET /api/workspaces/owned/sessions/ses_1/jobs HTTP/")
        );
        req2.reply(
            200,
            json!({
                "jobs": [{
                    "id": "job_reopen",
                    "sessionId": "ses_1",
                    "kind": "image",
                    "status": "running",
                    "title": "Render banner",
                    "startedMs": 1_700_000_000_000u64,
                    "progress": { "progress": 0.5, "etaSeconds": 8.0 }
                }]
            }),
        )
        .await;
        settle_jobs_rt(&mut rt, 2.0).await;
        assert!(rt.find("status-job-row-job_reopen").is_some());

        // Collapse after populated: SessionJobsChanged while folded invalidates the cached
        // snapshot (no stale collapsed summary) and sends zero GETs until explicit reopen.
        click_jobs_trigger(&mut rt);
        assert!(!rt.state.status_services.jobs.expanded);
        assert!(rt.find("status-section-summary-jobs").is_some());
        rt.update(|s, tx| {
            emit_jobs_changed(s, "owned", "ses_1");
            let _ = poll_visible(s, 3.0, true, tx);
        });
        rt.frame(3.0);
        assert!(rt.state.status_services.jobs.snapshot.is_none());
        assert!(rt.find("status-section-summary-jobs").is_none());
        assert!(!rt.state.status_services.jobs.loading());
        http.quiet().await;

        click_jobs_trigger(&mut rt);
        assert!(rt.state.status_services.jobs.expanded);
        rt.update(|s, tx| {
            let _ = poll_visible(s, 4.0, true, tx);
        });
        let req3 = http.accept().await;
        assert!(
            req3.header
                .starts_with("GET /api/workspaces/owned/sessions/ses_1/jobs HTTP/")
        );
        req3.reply(
            200,
            single_job_json("job_after_fold_change", "ses_1", "codemode", "completed"),
        )
        .await;
        settle_jobs_rt(&mut rt, 4.0).await;
        assert!(rt.find("status-job-row-job_after_fold_change").is_some());

        // Reconnect while folded via online(false) -> synchronized() (and NativeStreamStatus)
        // purges stale summary and clears 501 Unavailable with zero GETs before reopening.
        click_jobs_trigger(&mut rt);
        assert!(rt.find("status-section-summary-jobs").is_some());
        rt.update(|s, tx| {
            s.status_services.jobs.error = Some(JobsErrorKind::Unavailable);
            s.status_services.online(false);
            s.status_services.synchronized();
            let _ = poll_visible(s, 5.0, true, tx);
        });
        rt.frame(5.0);
        assert!(rt.state.status_services.jobs.snapshot.is_none());
        assert!(!rt.state.status_services.jobs.is_unsupported());
        assert!(rt.find("status-section-summary-jobs").is_none());
        assert!(!rt.state.status_services.jobs.loading());
        http.quiet().await;

        rt.update(|s, tx| {
            s.status_services.jobs.snapshot = Some(vec![sample_job(
                "job_stale_sse",
                "ses_1",
                SessionJobKind::Subagent,
                SessionJobStatus::Running,
                1_700_000_000_000,
                None,
                None,
            )]);
            s.status_services
                .event(&WorkspaceEvent::NativeStreamStatus {
                    workspace_id: "owned".into(),
                    connected: true,
                });
            let _ = poll_visible(s, 6.0, true, tx);
        });
        rt.frame(6.0);
        assert!(rt.state.status_services.jobs.snapshot.is_none());
        assert!(rt.find("status-section-summary-jobs").is_none());
        assert!(!rt.state.status_services.jobs.loading());
        http.quiet().await;

        // No permanent polling even while expanded.
        for later in [8.0, 20.0, 120.0] {
            rt.update(|s, tx| {
                let _ = poll_visible(s, later, true, tx);
            });
            assert!(!rt.state.status_services.jobs.loading());
        }
        http.quiet().await;
    });
}

#[test]
fn pagination_reaches_last_job_256_with_bounded_render_keyboard_touch_and_rtl() {
    right_panel_customize::reset();
    platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.session = "ses_256".into();
        backend.session_directory = Some("/repo".into());

        let long_title = format!("{} tail-marker", "Audit background pipeline ".repeat(6));
        let long_message = format!("{} end-detail", "scanning files ".repeat(14));
        let mut s = chat_state_with_session(&backend);
        let jobs: Vec<SessionJob> = (0..256)
            .map(|i| {
                let title = if i == 0 {
                    long_title.clone()
                } else {
                    format!("Task {i:03}")
                };
                sample_job(
                    &format!("job_{i:03}"),
                    "ses_256",
                    match i % 4 {
                        0 => SessionJobKind::Subagent,
                        1 => SessionJobKind::Image,
                        2 => SessionJobKind::Video,
                        _ => SessionJobKind::CodeMode,
                    },
                    if i == 0 {
                        SessionJobStatus::Running
                    } else {
                        SessionJobStatus::Completed
                    },
                    2_000_000 - i as u64,
                    Some(&title),
                    (i == 0).then(|| SessionJobProgress {
                        progress: Some(0.25),
                        total: None,
                        phase: Some("scanning".into()),
                        message: Some(long_message.clone()),
                        eta_seconds: Some(4.5),
                    }),
                )
            })
            .collect();
        s.status_services.jobs.expanded = true;
        s.status_services.jobs.snapshot = Some(jobs);

        let render = |s: &State, cx: &mut rune::Cx<State>| {
            layout::render(cx, |_| {
                crate::strings::with_locale("he", || {
                    let (content, overlays) =
                        status_panel::collect_overlays(&s.shell.status_hints, || {
                            col().full_width().children(view(s)).locale_direction("he")
                        });
                    layout::with_overlays(content, overlays)
                })
            })
        };
        let mut rt = Runtime::new(s, render, (360.0, 2600.0), Env::new(true, 1.0));
        rt.set_touch_controls(true);
        rt.frame(0.0);

        // Page 1 renders strictly 32 rows (bounded), never all 256 at once, and zero stop buttons.
        let tree = rt.accessibility_json();
        let list_node = find_key(&tree, "status-jobs-list").expect("jobs list node");
        let mut items = Vec::new();
        collect_roles(list_node, "list-item", &mut items);
        assert_eq!(items.len(), JOBS_PAGE_SIZE);
        let mut buttons = Vec::new();
        collect_roles(list_node, "button", &mut buttons);
        assert!(buttons.is_empty(), "jobs list must stay read-only");
        assert!(rt.find("status-job-row-job_000").is_some());
        assert!(rt.find("status-job-row-job_255").is_none());
        assert!(rt.find("status-job-progress-job_000").is_some());
        assert!(rt.find("status-job-progress-job_001").is_none());

        // Touch tap on truncated row reveals bounded details overlay without any extra fetch.
        let row0 = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("status-job-row-job_000"))
            .expect("first job row");
        let [rx, ry, rw, rh] = row0.target;
        let (tap_x, tap_y) = (rx + rw * 0.5, ry + rh * 0.5);
        rt.touch(1, rune::TouchPhase::Started, tap_x, tap_y, 0.05);
        rt.touch(1, rune::TouchPhase::Ended, tap_x, tap_y, 0.08);
        rt.frame(0.10);
        assert!(
            rt.elements().iter().any(
                |el| !el.exiting && el.key.as_deref() == Some("status-job-row-job_000-content")
            ),
            "touch tap must reveal truncated bounded job details"
        );
        rt.touch(2, rune::TouchPhase::Started, tap_x, tap_y, 0.14);
        rt.touch(2, rune::TouchPhase::Ended, tap_x, tap_y, 0.17);
        rt.frame(0.20);
        assert!(
            rt.elements()
                .iter()
                .all(|el| el.exiting || el.key.as_deref() != Some("status-job-row-job_000-content")),
            "second touch tap must dismiss the job details overlay"
        );

        // Navigate across all 8 pages (pointer + keyboard Enter) to reach the 256th job.
        for _ in 0..6 {
            click_key(&mut rt, "status-jobs-page-next");
        }
        rt.update(|_, tx| tx.focus("status-jobs-page-next", true));
        rt.frame(0.30);
        send_key(&mut rt, Key::Enter);
        assert_eq!(rt.state.status_services.jobs.page, 7);
        assert!(
            rt.find("status-job-row-job_255").is_some(),
            "last job #256 must be reachable via pagination"
        );
        assert!(rt.find("status-job-row-job_000").is_none());
    });
}

#[test]
fn switching_sessions_and_location_moves_drop_in_flight_replies_and_verify_identity() {
    right_panel_customize::reset();
    platform::block_on(async {
        let http = Http::new().await;
        let mut b1 = http.backend.clone();
        b1.session = "ses_1".into();
        b1.session_directory = Some("/repo".into());
        let mut b2 = b1.clone();
        b2.session = "ses_2".into();

        let mut s = chat_state_with_session(&b1);
        s.status_services.jobs.toggle_section();
        let mut tx = Tx::default();
        poll_visible(&mut s, 1.0, true, &mut tx);
        http.accept()
            .await
            .reply(
                200,
                json!({
                    "jobs": [{
                        "id": "job_s1",
                        "sessionId": "ses_1",
                        "kind": "subagent",
                        "status": "running",
                        "title": "Session one job",
                        "startedMs": 1_700_000_000_000u64
                    }]
                }),
            )
            .await;
        settle_jobs(&mut s, 1.0, &mut tx).await;
        assert!(s.status_services.jobs.expanded);
        assert_eq!(s.status_services.jobs.items().len(), 1);

        // Strict checkout fingerprint on the same session: changing session_directory
        // (including Some -> None or Some("/repo") -> Some("/repo-other")) must never reuse rows.
        let mut b1_moved = b1.clone();
        b1_moved.session_directory = Some("/repo-other".into());
        s.transcript_display.messages.seed_backend(b1_moved.clone());
        let mut rt = Runtime::new(s, render_en, (360.0, 480.0), Env::new(true, 1.0));
        rt.frame(1.05);
        assert!(
            rt.find("status-job-row-job_s1").is_none(),
            "directory change on the same session must hide previous checkout rows"
        );
        let mut b1_none_dir = b1.clone();
        b1_none_dir.session_directory = None;
        rt.update(|s, _| s.transcript_display.messages.seed_backend(b1_none_dir));
        rt.frame(1.08);
        assert!(
            rt.find("status-job-row-job_s1").is_none(),
            "None session_directory must never act as a wildcard for a bound checkout"
        );

        // Before poll runs, changing active session_target to ses_2 also blocks ses_1 rows.
        rt.update(|s, _| s.transcript_display.messages.seed_backend(b2.clone()));
        rt.frame(1.1);
        assert!(
            rt.find("status-job-row-job_s1").is_none(),
            "stale ses_1 job must never render when active session is ses_2"
        );

        // Switching/binding to ses_2 clears rows, resets expansion to false, and sends zero GETs.
        rt.update(|s, tx| {
            s.status_services.switch_session(&b2);
            let _ = poll_visible(s, 1.2, true, tx);
        });
        assert!(!rt.state.status_services.jobs.expanded);
        assert!(rt.state.status_services.jobs.snapshot.is_none());
        assert!(!rt.state.status_services.jobs.loading());
        http.quiet().await;

        // In-flight response from an old session is dropped after switching sessions.
        let mut b3 = b1.clone();
        b3.session = "ses_3".into();
        rt.state.status_services.jobs.toggle_section();
        rt.update(|s, tx| {
            let _ = poll_visible(s, 2.0, true, tx);
        });
        let inflight_old_session = http.accept().await;
        rt.state
            .transcript_display
            .messages
            .seed_backend(b3.clone());
        rt.state.status_services.switch_session(&b3);
        let _ = inflight_old_session
            .try_reply(
                200,
                single_job_json("job_stale_session", "ses_2", "image", "running"),
            )
            .await;
        tokio::task::yield_now().await;
        rt.update(|s, tx| {
            let _ = poll_visible(s, 2.1, true, tx);
        });
        assert!(!rt.state.status_services.jobs.expanded);
        assert!(rt.state.status_services.jobs.snapshot.is_none());

        // In-flight response from an old location is dropped after location_moved.
        rt.state.status_services.jobs.toggle_section();
        rt.update(|s, tx| {
            let _ = poll_visible(s, 3.0, true, tx);
        });
        let inflight_old_location = http.accept().await;
        rt.state.status_services.location_moved();
        let _ = inflight_old_location
            .try_reply(
                200,
                single_job_json("job_stale_location", "ses_3", "video", "running"),
            )
            .await;
        tokio::task::yield_now().await;
        rt.update(|s, tx| {
            let _ = poll_visible(s, 3.1, true, tx);
        });
        assert!(!rt.state.status_services.jobs.expanded);
        assert!(rt.state.status_services.jobs.snapshot.is_none());
        http.quiet().await;
    });
}

#[test]
fn blocks_reads_outside_confirmed_panel_placement_and_auth() {
    right_panel_customize::reset();
    platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.session = "ses_gate".into();
        backend.session_directory = Some("/repo".into());

        let mut s = chat_state_with_session(&backend);
        s.status_services.jobs.toggle_section();
        let mut tx = Tx::default();

        // Hidden panel suppresses reads.
        poll_visible(&mut s, 0.1, false, &mut tx);
        assert!(!s.status_services.jobs.loading());

        // Hidden via customization suppresses reads.
        right_panel_customize::set_for_test(right_panel_customize::RightPanelCustomization::parse(
            r#"{"hiddenStatusSectionIds":["jobs"]}"#,
        ));
        poll_visible(&mut s, 0.2, true, &mut tx);
        assert!(!s.status_services.jobs.loading());
        right_panel_customize::reset();

        // Pending launcher switch suppresses reads.
        s.screen.launcher_mut().unwrap().pending = true;
        poll_visible(&mut s, 0.3, true, &mut tx);
        assert!(!s.status_services.jobs.loading());
        s.screen.launcher_mut().unwrap().pending = false;

        // Authentication required suppresses reads, clears cached rows, and offers no Retry.
        s.status_services.jobs.snapshot = Some(vec![sample_job(
            "job_old",
            "ses_gate",
            SessionJobKind::CodeMode,
            SessionJobStatus::Running,
            1_000,
            None,
            None,
        )]);
        s.screen.launcher_mut().unwrap().authentication_required = true;
        poll_visible(&mut s, 0.4, true, &mut tx);
        assert!(!s.status_services.jobs.loading());
        assert!(s.status_services.jobs.snapshot.is_none());
        assert_eq!(
            s.status_services.jobs.error,
            Some(JobsErrorKind::Unauthorized)
        );
        let mut rt = Runtime::new(s, render_en, (360.0, 480.0), Env::new(true, 1.0));
        rt.frame(0.4);
        assert!(
            rt.find("status-jobs-retry").is_none(),
            "Retry must not render while authentication is required"
        );
        http.quiet().await;

        // Returning to Ready on the same connection without SSE exposes accessible Retry;
        // activating it via keyboard dispatches one GET, and hiding cancels it mid-flight.
        rt.update(|s, _| {
            s.screen.launcher_mut().unwrap().authentication_required = false;
        });
        rt.frame(0.45);
        assert!(
            rt.find("status-jobs-retry").is_some(),
            "accessible Retry must appear after returning to Ready"
        );
        rt.update(|_, tx| tx.focus("status-jobs-retry", true));
        rt.frame(0.46);
        send_key(&mut rt, Key::Enter);
        rt.update(|s, tx| {
            let _ = poll_visible(s, 0.5, true, tx);
        });
        assert!(rt.state.status_services.jobs.loading());
        let _inflight = http.accept().await;
        rt.update(|s, tx| {
            let _ = poll_visible(s, 0.6, false, tx);
        });
        assert!(
            !rt.state.status_services.jobs.loading(),
            "hiding panel must cancel in-flight visible read"
        );
        let s = &mut rt.state;

        // No owner / no active session target must never improvise a target from a cached binding.
        let mut orphan = crate::init();
        orphan.show_chat();
        orphan.status_services.bind(&backend);
        orphan.status_services.online(true);
        orphan.status_services.jobs.toggle_section();
        assert!(
            crate::strings::with_locale("en", || view(&orphan)).is_none(),
            "orphan state without an active session owner must not render Background Jobs"
        );
        poll_visible(&mut orphan, 0.7, true, &mut tx);
        assert!(!orphan.status_services.jobs.expanded);
        assert!(!orphan.status_services.jobs.loading());
        assert!(orphan.status_services.jobs.snapshot.is_none());

        // Revoked server attestation is never treated as active and clears cached state.
        s.status_services.jobs.snapshot = Some(vec![sample_job(
            "job_before_revoke",
            "ses_gate",
            SessionJobKind::Subagent,
            SessionJobStatus::Running,
            1_000,
            None,
            None,
        )]);
        backend.client.require_attestation();
        let attest_a = {
            let b = backend.clone();
            tokio::spawn(async move { b.attest_server().await })
        };
        http.accept()
            .await
            .reply(200, json!({"serverId": "srv-a", "apiContract": 1}))
            .await;
        attest_a.await.unwrap().unwrap();
        let attest_b = {
            let b = backend.clone();
            tokio::spawn(async move { b.attest_server().await })
        };
        http.accept()
            .await
            .reply(200, json!({"serverId": "srv-b", "apiContract": 1}))
            .await;
        assert!(attest_b.await.unwrap().is_err());
        assert!(backend.client.attestation_revoked());
        assert!(
            crate::strings::with_locale("en", || view(s)).is_none(),
            "revoked attestation must never render Background Jobs"
        );
        assert!(!s.status_services.jobs.customizable());
        poll_visible(s, 0.8, true, &mut tx);
        assert!(!s.status_services.jobs.expanded);
        assert!(!s.status_services.jobs.loading());
        assert!(s.status_services.jobs.snapshot.is_none());
        http.quiet().await;
    });
}

#[test]
fn coalesces_event_bursts_for_expanded_session_and_handles_refusals_and_retry() {
    right_panel_customize::reset();
    platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.session = "ses_1".into();
        backend.session_directory = Some("/repo".into());

        let mut s = chat_state_with_session(&backend);
        s.status_services.jobs.toggle_section();
        let mut tx = Tx::default();

        // Initial load at t=1.0.
        poll_visible(&mut s, 1.0, true, &mut tx);
        http.accept().await.reply(200, json!({ "jobs": [] })).await;
        settle_jobs(&mut s, 1.0, &mut tx).await;

        // Unrelated session/workspace events are ignored.
        emit_jobs_changed(&mut s, "owned", "ses_other");
        emit_jobs_changed(&mut s, "other_ws", "ses_1");
        poll_visible(&mut s, 2.0, true, &mut tx);
        assert!(!s.status_services.jobs.loading());

        // Burst within coalesce window waits until deadline then issues one GET.
        for _ in 0..5 {
            emit_jobs_changed(&mut s, "owned", "ses_1");
        }
        poll_visible(&mut s, 1.05, true, &mut tx);
        assert!(!s.status_services.jobs.loading());

        let after_window = 1.0 + EVENT_COALESCE_SECS + 0.01;
        poll_visible(&mut s, after_window, true, &mut tx);
        assert!(s.status_services.jobs.loading());
        let req = http.accept().await;
        // Burst during flight coalesces into one trailing refresh.
        for _ in 0..4 {
            emit_jobs_changed(&mut s, "owned", "ses_1");
        }
        req.reply(200, single_job_json("job_a", "ses_1", "video", "running"))
            .await;
        settle_jobs(&mut s, after_window, &mut tx).await;
        assert_eq!(s.status_services.jobs.items().len(), 1);

        let second_window = after_window + EVENT_COALESCE_SECS + 0.01;
        poll_visible(&mut s, second_window, true, &mut tx);
        assert!(s.status_services.jobs.loading());
        // 503 preserves previous snapshot and enables Retry.
        http.accept()
            .await
            .reply(503, json!({ "error": "upstream unavailable" }))
            .await;
        settle_jobs(&mut s, second_window, &mut tx).await;
        assert_eq!(s.status_services.jobs.error, Some(JobsErrorKind::Failed));
        assert_eq!(s.status_services.jobs.items().len(), 1);

        // Retry recovers cleanly.
        s.status_services.jobs.retry();
        poll_visible(&mut s, 3.0, true, &mut tx);
        http.accept()
            .await
            .reply(200, single_job_json("job_a", "ses_1", "video", "completed"))
            .await;
        settle_jobs(&mut s, 3.0, &mut tx).await;
        assert!(s.status_services.jobs.error.is_none());
        assert_eq!(
            s.status_services.jobs.items()[0].status,
            SessionJobStatus::Completed
        );

        // 403 Forbidden clears cached rows immediately.
        s.status_services.jobs.retry();
        poll_visible(&mut s, 4.0, true, &mut tx);
        http.accept()
            .await
            .reply(
                403,
                json!({ "error": "Session does not belong to workspace" }),
            )
            .await;
        settle_jobs(&mut s, 4.0, &mut tx).await;
        assert!(s.status_services.jobs.snapshot.is_none());
        assert_eq!(s.status_services.jobs.error, Some(JobsErrorKind::Forbidden));

        // 401 Unauthorized clears cached rows and triggers authentication recovery.
        s.status_services.jobs.retry();
        poll_visible(&mut s, 5.0, true, &mut tx);
        http.accept()
            .await
            .reply(401, json!({ "error": "unauthorized" }))
            .await;
        settle_jobs(&mut s, 5.0, &mut tx).await;
        assert!(s.status_services.jobs.snapshot.is_none());
        assert_eq!(
            s.status_services.jobs.error,
            Some(JobsErrorKind::Unauthorized)
        );
        assert!(
            s.screen
                .launcher()
                .is_some_and(|launcher| launcher.authentication_required),
            "401 must trigger shell::handle_unauthorized"
        );
        s.screen.launcher_mut().unwrap().authentication_required = false;
        s.show_chat();

        // 501 Not Implemented marks unsupported and removes from customization.
        s.status_services.jobs.retry();
        poll_visible(&mut s, 6.0, true, &mut tx);
        http.accept()
            .await
            .reply(501, json!({ "error": "unsupported" }))
            .await;
        settle_jobs(&mut s, 6.0, &mut tx).await;
        assert!(s.status_services.jobs.is_unsupported());
        assert!(!s.status_services.jobs.customizable());
    });
}
