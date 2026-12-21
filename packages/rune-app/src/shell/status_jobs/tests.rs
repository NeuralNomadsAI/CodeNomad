use super::{
    model::{
        MAX_VISIBLE_JOBS, ProgressView, collapsed_summary, format_eta, real_progress, sort_jobs,
        visible_slice,
    },
    state::{EVENT_COALESCE_SECS, JobsErrorKind, JobsPanel},
    view,
};
use crate::{
    State,
    files::test_http::{Http, wait},
    platform,
};
use codenomad_client::{
    session_jobs::{SessionJob, SessionJobKind, SessionJobProgress, SessionJobStatus},
    transport::WorkspaceEvent,
};
use rune::{Env, Runtime, Tx, col, rune_json::Value};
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

async fn settle_panel(
    panel: &mut JobsPanel,
    now: f64,
    reads: &platform::reads::Reads,
    wake: &rune::Waker,
    tx: &mut Tx,
) {
    wait(async {
        while panel.reading() {
            panel.poll(now, false, reads, wake, tx);
            tokio::task::yield_now().await;
        }
    })
    .await;
}

#[test]
fn real_progress_never_assumes_zero_and_formats_determinate_ratios_and_eta() {
    assert_eq!(real_progress(None), ProgressView::default());
    assert_eq!(
        real_progress(Some(&SessionJobProgress {
            progress: None,
            total: Some(10.0),
            phase: Some("queued".into()),
            message: None,
            eta_seconds: None,
        })),
        ProgressView::default()
    );
    assert_eq!(
        real_progress(Some(&SessionJobProgress {
            progress: Some(-1.0),
            total: Some(10.0),
            phase: None,
            message: None,
            eta_seconds: None,
        })),
        ProgressView::default()
    );
    assert_eq!(
        real_progress(Some(&SessionJobProgress {
            progress: Some(2.0),
            total: Some(0.0),
            phase: None,
            message: None,
            eta_seconds: None,
        })),
        ProgressView::default()
    );
    assert_eq!(
        real_progress(Some(&SessionJobProgress {
            progress: Some(4.0),
            total: None,
            phase: None,
            message: None,
            eta_seconds: None,
        })),
        ProgressView::default()
    );
    assert_eq!(
        real_progress(Some(&SessionJobProgress {
            progress: Some(0.25),
            total: None,
            phase: None,
            message: None,
            eta_seconds: None,
        })),
        ProgressView {
            ratio: Some(0.25),
            text: Some("25%".into()),
        }
    );
    assert_eq!(
        real_progress(Some(&SessionJobProgress {
            progress: Some(3.0),
            total: Some(10.0),
            phase: None,
            message: None,
            eta_seconds: None,
        })),
        ProgressView {
            ratio: Some(0.3),
            text: Some("3/10 · 30%".into()),
        }
    );

    assert_eq!(
        format_eta(
            SessionJobStatus::Running,
            Some(&SessionJobProgress {
                progress: None,
                total: None,
                phase: None,
                message: None,
                eta_seconds: Some(0.4),
            }),
            "en",
        )
        .as_deref(),
        Some("<1s left")
    );
    assert_eq!(
        format_eta(
            SessionJobStatus::Running,
            Some(&SessionJobProgress {
                progress: None,
                total: None,
                phase: None,
                message: None,
                eta_seconds: Some(4.5),
            }),
            "en",
        )
        .as_deref(),
        Some("~5s left")
    );
    assert_eq!(
        format_eta(
            SessionJobStatus::Running,
            Some(&SessionJobProgress {
                progress: None,
                total: None,
                phase: None,
                message: None,
                eta_seconds: Some(125.0),
            }),
            "en",
        )
        .as_deref(),
        Some("~2m 5s left")
    );
    assert_eq!(
        format_eta(
            SessionJobStatus::Completed,
            Some(&SessionJobProgress {
                progress: None,
                total: None,
                phase: None,
                message: None,
                eta_seconds: Some(12.0),
            }),
            "en",
        ),
        None
    );
}

#[test]
fn sorting_bounds_and_collapsed_summary_prioritize_running_jobs() {
    let mut jobs = Vec::new();
    for i in 0..(MAX_VISIBLE_JOBS + 5) {
        let status = match i {
            0 => SessionJobStatus::Completed,
            1 => SessionJobStatus::Running,
            2 => SessionJobStatus::Error,
            3 => SessionJobStatus::Running,
            _ => SessionJobStatus::Completed,
        };
        jobs.push(sample_job(
            &format!("job_{i:02}"),
            "ses_1",
            SessionJobKind::Subagent,
            status,
            1_000 + i as u64,
            Some("Task"),
            None,
        ));
    }
    sort_jobs(&mut jobs);
    assert_eq!(jobs[0].id, "job_03");
    assert_eq!(jobs[1].id, "job_01");
    assert_eq!(jobs[2].id, "job_02");
    let (shown, overflow) = visible_slice(&jobs);
    assert_eq!(shown.len(), MAX_VISIBLE_JOBS);
    assert_eq!(overflow, 5);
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
fn visible_expanded_demand_only_cancels_on_collapse_or_hide_and_has_no_permanent_polling() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.session = "ses_1".into();
        backend.session_directory = Some("/repo".into());

        let s = crate::init();
        let mut tx = Tx::default();
        let mut panel = JobsPanel::default();
        panel.bind(&backend);
        panel.online(true);

        // Hidden panel must not start any read.
        panel.poll(0.0, false, &s.reads, &s.wake, &mut tx);
        assert!(!panel.reading(), "hidden jobs panel must not fetch");

        // Collapsed panel must not start any read even when visible.
        panel.show(true);
        panel.expanded = false;
        panel.poll(0.1, false, &s.reads, &s.wake, &mut tx);
        assert!(!panel.reading(), "collapsed jobs section must not fetch");

        // Expanding starts one visible cancellable GET without query parameters.
        panel.toggle_section();
        assert!(panel.expanded);
        panel.poll(0.2, false, &s.reads, &s.wake, &mut tx);
        assert!(panel.reading());
        let req = http.accept().await;
        assert!(
            req.header
                .starts_with("GET /api/workspaces/owned/sessions/ses_1/jobs "),
            "unexpected jobs request header: {}",
            req.header
        );

        // Collapsing while in flight cancels the active read and preserves dirty for next expand.
        panel.toggle_section();
        assert!(!panel.reading());
        drop(req);

        // Re-expanding dispatches a fresh read and populates the running job.
        panel.toggle_section();
        panel.poll(0.5, false, &s.reads, &s.wake, &mut tx);
        assert!(panel.reading());
        let req2 = http.accept().await;
        req2.reply(
            200,
            json!({
                "jobs": [{
                    "id": "job_1",
                    "sessionId": "ses_1",
                    "kind": "image",
                    "status": "running",
                    "title": "Render poster",
                    "startedMs": 1_700_000_000_000u64,
                    "progress": { "progress": 0.5, "etaSeconds": 8.0 }
                }]
            }),
        )
        .await;
        settle_panel(&mut panel, 1.0, &s.reads, &s.wake, &mut tx).await;
        assert_eq!(panel.items.len(), 1);
        assert!(!panel.reading());

        // No permanent polling even while a job is running.
        for later in [5.0, 20.0, 120.0] {
            panel.poll(later, false, &s.reads, &s.wake, &mut tx);
            assert!(
                !panel.reading(),
                "jobs panel must never poll permanently at t={later}"
            );
        }

        // Hiding cancels an in-flight refresh cleanly.
        panel.note_changed("owned", "ses_1");
        panel.poll(130.0, false, &s.reads, &s.wake, &mut tx);
        assert!(panel.reading());
        panel.show(false);
        assert!(!panel.reading());
    });
}

#[test]
fn defers_and_cancels_reads_during_placement_pending() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.session = "ses_place".into();

        let s = crate::init();
        let mut tx = Tx::default();
        let mut panel = JobsPanel::default();
        panel.bind(&backend);
        panel.online(true);
        panel.show(true);

        // Placement pending suppresses initial dispatch.
        panel.poll(1.0, true, &s.reads, &s.wake, &mut tx);
        assert!(!panel.reading(), "placement_pending must defer jobs reads");

        // Once settled, read starts.
        panel.poll(1.1, false, &s.reads, &s.wake, &mut tx);
        assert!(panel.reading());

        // Entering placement_pending cancels the in-flight read and keeps dirty.
        panel.poll(1.2, true, &s.reads, &s.wake, &mut tx);
        assert!(
            !panel.reading(),
            "placement_pending must cancel in-flight jobs reads"
        );

        // Settling again dispatches the deferred read.
        panel.poll(1.3, false, &s.reads, &s.wake, &mut tx);
        assert!(panel.reading());
    });
}

#[test]
fn coalesces_event_bursts_and_ignores_unrelated_sessions() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.session = "ses_1".into();

        let mut s = crate::init();
        s.status_services.bind(&backend);
        s.status_services.online(true);
        s.status_services.show(true);
        let mut tx = Tx::default();

        // Initial load at t=1.0.
        s.status_services
            .jobs
            .poll(1.0, false, &s.reads, &s.wake, &mut tx);
        http.accept().await.reply(200, json!({ "jobs": [] })).await;
        settle_panel(&mut s.status_services.jobs, 1.0, &s.reads, &s.wake, &mut tx).await;

        // Unrelated workspace or session events are ignored.
        s.status_services
            .event(&WorkspaceEvent::SessionJobsChanged {
                workspace_id: "owned".into(),
                session_id: "ses_other".into(),
            });
        s.status_services
            .event(&WorkspaceEvent::SessionJobsChanged {
                workspace_id: "other_ws".into(),
                session_id: "ses_1".into(),
            });
        s.status_services
            .jobs
            .poll(2.0, false, &s.reads, &s.wake, &mut tx);
        assert!(
            !s.status_services.jobs.reading(),
            "events for other sessions or workspaces must not trigger reads"
        );

        // Rapid burst within coalesce window schedules one follow-up instead of immediate spam.
        for _ in 0..5 {
            s.status_services
                .event(&WorkspaceEvent::SessionJobsChanged {
                    workspace_id: "owned".into(),
                    session_id: "ses_1".into(),
                });
        }
        s.status_services
            .jobs
            .poll(1.05, false, &s.reads, &s.wake, &mut tx);
        assert!(
            !s.status_services.jobs.reading(),
            "burst inside coalesce window must wait until deadline"
        );

        // Once the coalesce window elapses, exactly one read starts.
        let after_window = 1.0 + EVENT_COALESCE_SECS + 0.01;
        s.status_services
            .jobs
            .poll(after_window, false, &s.reads, &s.wake, &mut tx);
        assert!(s.status_services.jobs.reading());
        let req = http.accept().await;

        // Another burst during the active flight coalesces into one trailing follow-up.
        for _ in 0..4 {
            s.status_services
                .event(&WorkspaceEvent::SessionJobsChanged {
                    workspace_id: "owned".into(),
                    session_id: "ses_1".into(),
                });
        }
        req.reply(
            200,
            json!({
                "jobs": [{
                    "id": "job_a",
                    "sessionId": "ses_1",
                    "kind": "video",
                    "status": "running",
                    "startedMs": 1_700_000_000_000u64
                }]
            }),
        )
        .await;
        settle_panel(
            &mut s.status_services.jobs,
            after_window,
            &s.reads,
            &s.wake,
            &mut tx,
        )
        .await;
        assert_eq!(s.status_services.jobs.items.len(), 1);
        assert!(
            !s.status_services.jobs.reading(),
            "trailing follow-up waits for coalesce window"
        );

        let second_window = after_window + EVENT_COALESCE_SECS + 0.01;
        s.status_services
            .jobs
            .poll(second_window, false, &s.reads, &s.wake, &mut tx);
        assert!(
            s.status_services.jobs.reading(),
            "coalesced burst during flight must run one trailing read"
        );
        http.accept()
            .await
            .reply(
                200,
                json!({
                    "jobs": [{
                        "id": "job_a",
                        "sessionId": "ses_1",
                        "kind": "video",
                        "status": "completed",
                        "startedMs": 1_700_000_000_000u64,
                        "completedMs": 1_700_000_002_000u64
                    }]
                }),
            )
            .await;
        settle_panel(
            &mut s.status_services.jobs,
            second_window,
            &s.reads,
            &s.wake,
            &mut tx,
        )
        .await;
        assert_eq!(
            s.status_services.jobs.items[0].status,
            SessionJobStatus::Completed
        );
    });
}

#[test]
fn invalidates_on_session_switch_refusals_and_recovers_on_retry() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut b1 = http.backend.clone();
        b1.session = "ses_1".into();
        let mut b2 = http.backend.clone();
        b2.session = "ses_2".into();

        let s = crate::init();
        let mut tx = Tx::default();
        let mut panel = JobsPanel::default();
        panel.bind(&b1);
        panel.online(true);
        panel.show(true);

        // Load a job for ses_1.
        panel.poll(1.0, false, &s.reads, &s.wake, &mut tx);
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
                        "startedMs": 1_700_000_000_000u64
                    }]
                }),
            )
            .await;
        settle_panel(&mut panel, 1.0, &s.reads, &s.wake, &mut tx).await;
        assert_eq!(panel.items.len(), 1);

        // Switching to ses_2 immediately clears ses_1 rows.
        panel.switch_session(&b2);
        assert!(
            panel.items.is_empty(),
            "session switch must invalidate previous session jobs"
        );

        // 403 Forbidden clears rows and records refusal.
        panel.poll(2.0, false, &s.reads, &s.wake, &mut tx);
        http.accept()
            .await
            .reply(
                403,
                json!({ "error": "Session does not belong to workspace" }),
            )
            .await;
        settle_panel(&mut panel, 2.0, &s.reads, &s.wake, &mut tx).await;
        assert!(panel.items.is_empty());
        assert_eq!(panel.error, Some(JobsErrorKind::Forbidden));

        // Reconnect / fresh load succeeds, then 503 preserves last good snapshot and retry recovers.
        panel.invalidate_on_reconnect();
        panel.poll(3.0, false, &s.reads, &s.wake, &mut tx);
        http.accept()
            .await
            .reply(
                200,
                json!({
                    "jobs": [{
                        "id": "job_s2",
                        "sessionId": "ses_2",
                        "kind": "codemode",
                        "status": "running",
                        "startedMs": 1_700_000_000_000u64
                    }]
                }),
            )
            .await;
        settle_panel(&mut panel, 3.0, &s.reads, &s.wake, &mut tx).await;
        assert_eq!(panel.items.len(), 1);

        panel.note_changed("owned", "ses_2");
        panel.poll(4.0, false, &s.reads, &s.wake, &mut tx);
        http.accept()
            .await
            .reply(503, json!({ "error": "upstream unavailable" }))
            .await;
        settle_panel(&mut panel, 4.0, &s.reads, &s.wake, &mut tx).await;
        assert_eq!(panel.error, Some(JobsErrorKind::Failed));
        assert_eq!(
            panel.items.len(),
            1,
            "transient read failure keeps last valid snapshot"
        );

        // Explicit retry clears error and loads fresh data.
        panel.retry();
        panel.poll(4.1, false, &s.reads, &s.wake, &mut tx);
        http.accept().await.reply(200, json!({ "jobs": [] })).await;
        settle_panel(&mut panel, 4.1, &s.reads, &s.wake, &mut tx).await;
        assert!(panel.error.is_none());
        assert!(panel.items.is_empty());

        // 401 Unauthorized clears data and exposes pending unauthorized backend.
        panel.note_changed("owned", "ses_2");
        panel.poll(5.0, false, &s.reads, &s.wake, &mut tx);
        http.accept()
            .await
            .reply(401, json!({ "error": "unauthorized" }))
            .await;
        settle_panel(&mut panel, 5.0, &s.reads, &s.wake, &mut tx).await;
        assert!(panel.items.is_empty());
        assert_eq!(panel.error, Some(JobsErrorKind::Unauthorized));
        assert!(panel.take_unauthorized().is_some());

        // 501 Not Implemented marks unsupported and hides from customization.
        panel.invalidate_on_reconnect();
        panel.poll(6.0, false, &s.reads, &s.wake, &mut tx);
        http.accept()
            .await
            .reply(501, json!({ "error": "unsupported" }))
            .await;
        settle_panel(&mut panel, 6.0, &s.reads, &s.wake, &mut tx).await;
        assert!(panel.is_unsupported());
        assert!(!panel.customizable());
    });
}

#[test]
fn renders_read_only_jobs_distinct_from_background_shells_in_en_and_he_rtl() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.session = "ses_1".into();
        backend.session_directory = Some("/repo".into());

        for locale in ["en", "he"] {
            let mut s = crate::init();
            s.show_chat();
            s.status_services.bind(&backend);
            s.status_services.online(true);
            s.status_services.jobs.items = vec![
                sample_job(
                    "job_prog",
                    "ses_1",
                    SessionJobKind::Subagent,
                    SessionJobStatus::Running,
                    1_700_000_002_000,
                    Some("Audit module"),
                    Some(SessionJobProgress {
                        progress: Some(0.25),
                        total: None,
                        phase: Some("scanning".into()),
                        message: Some("3 files".into()),
                        eta_seconds: Some(4.5),
                    }),
                ),
                sample_job(
                    "job_noprogress",
                    "ses_1",
                    SessionJobKind::CodeMode,
                    SessionJobStatus::Running,
                    1_700_000_001_000,
                    None,
                    None,
                ),
            ];
            s.status_services.background_shells.items =
                vec![codenomad_client::background_shells::ShellInfo {
                    id: "sh_1".into(),
                    command: "npm run dev".into(),
                    cwd: "/repo".into(),
                    shell: "/bin/bash".into(),
                    file: "/tmp/sh_1.log".into(),
                    status: "running".into(),
                    pid: Some(42),
                    exit_code: None,
                    signal: None,
                    metadata: Default::default(),
                    started_at: Some(1_700_000_000_000),
                    completed_at: None,
                }];

            let render = move |s: &State, cx: &mut rune::Cx<State>| {
                layout::render(cx, |_| {
                    crate::strings::with_locale(locale, || {
                        let (content, overlays) =
                            status_panel::collect_overlays(&Default::default(), || {
                                col()
                                    .full_width()
                                    .children(super::super::status_background_shells::view(s))
                                    .children(view(s))
                                    .locale_direction(locale)
                            });
                        layout::with_overlays(content, overlays)
                    })
                })
            };
            let mut rt = Runtime::new(s, render, (360.0, 640.0), Env::new(true, 1.0));
            rt.frame(0.0);

            let elements = rt.elements();
            assert!(
                elements
                    .iter()
                    .any(|el| el.key.as_deref() == Some("status-jobs")),
                "{locale}: status-jobs section must render"
            );
            assert!(
                elements
                    .iter()
                    .any(|el| el.key.as_deref() == Some("status-background-processes")),
                "{locale}: background shells section must remain distinct"
            );
            assert!(
                elements
                    .iter()
                    .any(|el| el.key.as_deref() == Some("status-job-progress-job_prog")),
                "{locale}: determinate job must render progress bar"
            );
            assert!(
                elements
                    .iter()
                    .all(|el| el.key.as_deref() != Some("status-job-progress-job_noprogress")),
                "{locale}: job without progress must not render a 0% bar"
            );

            let tree = rt.accessibility_json();
            let list_node = find_key(&tree, "status-jobs-list").expect("jobs list a11y node");
            let mut buttons = Vec::new();
            collect_roles(list_node, "button", &mut buttons);
            assert!(
                buttons.is_empty(),
                "{locale}: jobs list must stay strictly read-only with zero buttons"
            );
        }
    });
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
