//! The Stop action of a running job.

use super::*;

#[test]
fn stops_a_running_job_and_shows_only_the_state_read_back() {
    right_panel_customize::reset();
    platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.session = "ses_1".into();
        backend.session_directory = Some("/repo".into());
        let listed = |status: &str| {
            let mut body = single_job_json("job_a", "ses_1", "subagent", status);
            body["canCancel"] = json!(true);
            body
        };

        let mut s = chat_state_with_session(&backend);
        s.status_services.jobs.toggle_section();
        let mut tx = Tx::default();
        poll_visible(&mut s, 1.0, true, &mut tx);
        http.accept().await.reply(200, listed("running")).await;
        settle_jobs(&mut s, 1.0, &mut tx).await;

        let mut rt = Runtime::new(s, render_en, (360.0, 480.0), Env::new(true, 1.0));
        rt.frame(1.0);
        click_key(&mut rt, "status-job-stop-job_a");
        let stop = http.accept().await;
        assert!(
            stop.header
                .starts_with("POST /api/workspaces/owned/sessions/ses_1/jobs/cancel HTTP/"),
            "{}",
            stop.header
        );
        assert_eq!(stop.body, json!({ "id": "job_a" }));
        stop.reply(200, json!({})).await;

        wait(async {
            while !rt.state.status_services.jobs.loading() {
                rt.update(|s, tx| {
                    let _ = poll_visible(s, 2.0, true, tx);
                });
                tokio::task::yield_now().await;
            }
        })
        .await;
        // Never assumed: the row keeps its state until the server reports another.
        assert_eq!(
            rt.state.status_services.jobs.items()[0].status,
            SessionJobStatus::Running
        );
        http.accept().await.reply(200, listed("cancelled")).await;
        settle_jobs_rt(&mut rt, 2.0).await;
        assert_eq!(
            rt.state.status_services.jobs.items()[0].status,
            SessionJobStatus::Cancelled
        );
        assert!(rt.find("status-job-stop-job_a").is_none());
    });
}

#[test]
fn a_failed_stop_is_forgotten_with_its_job_and_refused_credentials_read_nothing() {
    right_panel_customize::reset();
    platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.session = "ses_1".into();
        backend.session_directory = Some("/repo".into());
        let listed = |status: &str| {
            let mut body = single_job_json("job_a", "ses_1", "subagent", status);
            body["canCancel"] = json!(true);
            body
        };

        let mut s = chat_state_with_session(&backend);
        s.status_services.jobs.toggle_section();
        let mut tx = Tx::default();
        poll_visible(&mut s, 1.0, true, &mut tx);
        http.accept().await.reply(200, listed("running")).await;
        settle_jobs(&mut s, 1.0, &mut tx).await;

        let wake = s.wake.clone();
        s.status_services.jobs.stop("job_a", &wake);
        let stop = http.accept().await;
        stop.reply(500, json!({ "error": "no" })).await;
        wait(async {
            while !s.status_services.jobs.loading() {
                poll_visible(&mut s, 2.0, true, &mut tx);
                tokio::task::yield_now().await;
            }
        })
        .await;
        http.accept().await.reply(200, listed("running")).await;
        settle_jobs(&mut s, 2.0, &mut tx).await;
        assert_eq!(s.status_services.jobs.stop_failed, ["job_a"]);

        emit_jobs_changed(&mut s, "owned", "ses_1");
        poll_visible(&mut s, 3.0, true, &mut tx);
        http.accept().await.reply(200, listed("cancelled")).await;
        settle_jobs(&mut s, 3.0, &mut tx).await;
        assert!(s.status_services.jobs.stop_failed.is_empty());

        emit_jobs_changed(&mut s, "owned", "ses_1");
        poll_visible(&mut s, 4.0, true, &mut tx);
        http.accept().await.reply(200, listed("running")).await;
        settle_jobs(&mut s, 4.0, &mut tx).await;
        let wake = s.wake.clone();
        s.status_services.jobs.stop("job_a", &wake);
        http.accept()
            .await
            .reply(401, json!({ "error": "unauthorized" }))
            .await;
        wait(async {
            while s.status_services.jobs.is_stopping("job_a") {
                poll_visible(&mut s, 5.0, true, &mut tx);
                tokio::task::yield_now().await;
            }
        })
        .await;
        assert!(!s.status_services.jobs.loading());
        assert_eq!(
            s.status_services.jobs.error,
            Some(JobsErrorKind::Unauthorized)
        );
    });
}
