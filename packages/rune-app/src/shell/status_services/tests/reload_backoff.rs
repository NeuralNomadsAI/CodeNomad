use super::*;
use crate::files::test_http::Http;
use codenomad_client::plugins::{Scope, ScopeRuleState};

#[test]
fn patch_reload_pending_waits_with_backoff_keeps_lock_and_reconciles_on_sse() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.session_directory = Some("/repo".into());

        let mut s = init_folded();
        s.status_services.bind(&backend);
        s.status_services.online(true);
        s.status_services.show(true);
        s.status_services.plugins.expanded = true;
        s.status_services.plugins.invalidate(None);
        assert!(poll_at(&mut s, 1.0));
        http.accept()
            .await
            .reply(
                200,
                sample_controls_snapshot("/repo", false, false, Some(REV_A)),
            )
            .await;
        poll_until(&mut s, 1.0, |s| {
            s.status_services.plugins.snapshot.is_some()
        });

        // 1. Toggle Project ON -> PATCH returns reloadPending=true with expectedRevision=None.
        //    write_unconfirmed stays true so concurrent mutations stay locked until reload confirms.
        s.status_services.plugins.toggle_activation(
            "acme-plugin".into(),
            Scope::Project,
            true,
            false,
            &s.wake,
        );
        let req = http.accept().await;
        assert!(
            req.header
                .starts_with("PATCH /api/workspaces/owned/plugin-controls")
        );
        req.reply(
            200,
            json!({
                "snapshot": sample_controls_snapshot("/repo", true, false, None),
                "changed": true,
                "reloadPending": true
            }),
        )
        .await;
        poll_until(&mut s, 1.0, |s| {
            !s.status_services.plugins.write_active && s.status_services.plugins.reading()
        });
        assert!(s.status_services.plugins.write_unconfirmed);
        assert!(s.status_services.plugins.mutations_locked());

        // 2. Immediate passive GET arrives before OpenCode reloads -> returns 200 with pre-reload
        //    state and expectedRevision=None. Must NOT show Refresh failed, must keep post-PATCH
        //    overlay, and must keep mutations locked.
        http.accept()
            .await
            .reply(200, sample_controls_snapshot("/repo", false, false, None))
            .await;
        poll_until(&mut s, 1.0, |s| !s.status_services.plugins.reading());
        assert!(
            !s.status_services.plugins.failed,
            "pre-reload 200 GET without expectedRevision must not show Refresh failed"
        );
        assert!(
            s.status_services.plugins.write_unconfirmed
                && s.status_services.plugins.mutations_locked(),
            "mutations must stay locked while post-PATCH reload is unconfirmed"
        );
        assert_eq!(
            s.status_services
                .plugins
                .snapshot
                .as_ref()
                .unwrap()
                .controls[0]
                .project,
            ScopeRuleState::Enabled,
            "pre-reload GET must not revert toggle to pre-PATCH state"
        );

        // 3. A second mutation on the other scope and submit_add are both refused while pending,
        //    and submit_add cannot clear the backoff retry timer or strand unconfirmed_revision_scope.
        s.status_services.plugins.toggle_activation(
            "acme-plugin".into(),
            Scope::Global,
            false,
            false,
            &s.wake,
        );
        s.status_services.plugins.add_open = true;
        s.status_services.plugins.add_spec = rune::TextEdit::new("@acme/blocked@1.0.0");
        s.status_services.plugins.submit_add(&s.wake);
        http.quiet().await;

        // 4. Backoff retries run across ~10s without setting failed while retries remain,
        //    never reverting the switch; once the final retry still lacks expectedRevision,
        //    failed becomes true ("Refresh failed" cue) while write_unconfirmed stays locked.
        let delays = [0.5, 1.0, 1.5, 2.0, 2.5, 2.5];
        let mut clock = 1.0;
        for (idx, delay) in delays.into_iter().enumerate() {
            clock += delay + 0.05;
            assert!(poll_at(&mut s, clock));
            assert!(
                s.status_services.plugins.reading(),
                "backoff retry must fire at t={clock}"
            );
            http.accept()
                .await
                .reply(200, sample_controls_snapshot("/repo", false, false, None))
                .await;
            poll_until(&mut s, clock, |s| !s.status_services.plugins.reading());
            let exhausted = idx + 1 == delays.len();
            assert_eq!(
                s.status_services.plugins.failed, exhausted,
                "failed stays false while retries remain and turns true on exhaustion (idx={idx})"
            );
            assert!(s.status_services.plugins.write_unconfirmed);
            assert_eq!(
                s.status_services
                    .plugins
                    .snapshot
                    .as_ref()
                    .unwrap()
                    .controls[0]
                    .project,
                ScopeRuleState::Enabled,
                "pre-reload GET must never be applied as confirmed"
            );
        }
        // Further ticks do not loop; Refresh remains available (!reading && !write_active).
        let _ = poll_at(&mut s, clock + 5.0);
        assert!(!s.status_services.plugins.reading());
        assert!(!s.status_services.plugins.write_active);
        assert!(s.status_services.plugins.write_unconfirmed);
        assert!(s.status_services.plugins.failed);
        http.quiet().await;

        // 5a. Manual Refresh after exhaustion clears failed/unconfirmed_revision_scope and unlocks.
        s.status_services.plugins.request_refresh();
        assert!(poll_at(&mut s, clock + 5.1));
        assert!(s.status_services.plugins.reading());
        http.accept()
            .await
            .reply(200, sample_controls_snapshot("/repo", true, false, None))
            .await;
        poll_until(&mut s, clock + 5.1, |s| {
            !s.status_services.plugins.reading()
        });
        assert!(!s.status_services.plugins.failed);
        assert!(!s.status_services.plugins.write_unconfirmed);
        assert!(!s.status_services.plugins.mutations_locked());
        http.quiet().await;

        // 5b. SSE invalidate after exhaustion reconciles once OpenCode supplies expectedRevision.
        s.status_services.plugins.toggle_activation(
            "acme-plugin".into(),
            Scope::Project,
            false,
            false,
            &s.wake,
        );
        http.accept()
            .await
            .reply(
                200,
                json!({
                    "snapshot": sample_controls_snapshot("/repo", false, false, None),
                    "changed": true,
                    "reloadPending": true
                }),
            )
            .await;
        poll_until(&mut s, 18.0, |s| {
            !s.status_services.plugins.write_active && s.status_services.plugins.reading()
        });
        http.accept()
            .await
            .reply(200, sample_controls_snapshot("/repo", true, false, None))
            .await;
        poll_until(&mut s, 18.0, |s| !s.status_services.plugins.reading());
        let mut clock_b = 18.0;
        for delay in delays {
            clock_b += delay + 0.05;
            assert!(poll_at(&mut s, clock_b));
            http.accept()
                .await
                .reply(200, sample_controls_snapshot("/repo", true, false, None))
                .await;
            poll_until(&mut s, clock_b, |s| !s.status_services.plugins.reading());
        }
        assert!(s.status_services.plugins.failed);
        assert!(s.status_services.plugins.write_unconfirmed);
        s.status_services.plugins.invalidate(Some("/repo"));
        assert!(poll_at(&mut s, clock_b + 0.1));
        assert!(s.status_services.plugins.reading());
        http.accept()
            .await
            .reply(
                200,
                sample_controls_snapshot("/repo", false, false, Some(REV_B)),
            )
            .await;
        poll_until(&mut s, clock_b + 0.1, |s| {
            !s.status_services.plugins.reading()
        });
        assert!(!s.status_services.plugins.failed);
        assert!(!s.status_services.plugins.write_unconfirmed);
        assert!(!s.status_services.plugins.mutations_locked());
        assert_eq!(
            s.status_services.plugins.snapshot.as_ref().unwrap().targets[1]
                .expected_revision
                .as_deref(),
            Some(REV_B)
        );
        http.quiet().await;

        // 6. SSE invalidate mid-backoff wait immediately triggers GET without waiting for the timer.
        s.status_services.plugins.toggle_activation(
            "acme-plugin".into(),
            Scope::Project,
            true,
            false,
            &s.wake,
        );
        http.accept()
            .await
            .reply(
                200,
                json!({
                    "snapshot": sample_controls_snapshot("/repo", true, false, None),
                    "changed": true,
                    "reloadPending": true
                }),
            )
            .await;
        poll_until(&mut s, 40.0, |s| {
            !s.status_services.plugins.write_active && s.status_services.plugins.reading()
        });
        http.accept()
            .await
            .reply(200, sample_controls_snapshot("/repo", false, false, None))
            .await;
        poll_until(&mut s, 40.0, |s| !s.status_services.plugins.reading());
        // Still waiting on 0.5s timer (t=40.1 < 40.5); SSE invalidate reconciles immediately.
        s.status_services.plugins.invalidate(Some("/repo"));
        assert!(poll_at(&mut s, 40.1));
        assert!(s.status_services.plugins.reading());
        http.accept()
            .await
            .reply(
                200,
                sample_controls_snapshot("/repo", true, false, Some(REV_A)),
            )
            .await;
        poll_until(&mut s, 40.1, |s| !s.status_services.plugins.reading());
        assert!(!s.status_services.plugins.write_unconfirmed);
        assert!(!s.status_services.plugins.failed);

        // 7a. Disconnect (online(false)) alone clears unconfirmed_revision_scope so reconnect reconciles cleanly.
        s.status_services.plugins.toggle_activation(
            "acme-plugin".into(),
            Scope::Project,
            false,
            false,
            &s.wake,
        );
        http.accept()
            .await
            .reply(
                200,
                json!({
                    "snapshot": sample_controls_snapshot("/repo", false, false, None),
                    "changed": true,
                    "reloadPending": true
                }),
            )
            .await;
        poll_until(&mut s, 41.0, |s| {
            !s.status_services.plugins.write_active && s.status_services.plugins.reading()
        });
        http.accept()
            .await
            .reply(200, sample_controls_snapshot("/repo", true, false, None))
            .await;
        poll_until(&mut s, 41.0, |s| !s.status_services.plugins.reading());
        s.status_services.plugins.online(false);
        s.status_services.plugins.online(true);
        assert!(poll_at(&mut s, 41.1));
        let mut saw_plugins = false;
        while !saw_plugins {
            let req = http.accept().await;
            if req
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session")
            {
                req.reply(
                    200,
                    json!({ "data": { "id": "session", "location": { "directory": "/repo" } } }),
                )
                .await;
            } else if req
                .header
                .starts_with("GET /api/workspaces/owned/plugin-controls")
            {
                saw_plugins = true;
                req.reply(200, sample_controls_snapshot("/repo", false, false, None))
                    .await;
            } else {
                panic!("unexpected request on reconnect: {}", req.header);
            }
        }
        poll_until(&mut s, 41.1, |s| !s.status_services.plugins.reading());
        assert!(!s.status_services.plugins.failed);
        assert!(!s.status_services.plugins.write_unconfirmed);

        // 7b. require_revalidation() alone clears unconfirmed_revision_scope so reload reconciles cleanly.
        s.status_services.plugins.toggle_activation(
            "acme-plugin".into(),
            Scope::Project,
            true,
            false,
            &s.wake,
        );
        http.accept()
            .await
            .reply(
                200,
                json!({
                    "snapshot": sample_controls_snapshot("/repo", true, false, None),
                    "changed": true,
                    "reloadPending": true
                }),
            )
            .await;
        poll_until(&mut s, 42.0, |s| {
            !s.status_services.plugins.write_active && s.status_services.plugins.reading()
        });
        http.accept()
            .await
            .reply(200, sample_controls_snapshot("/repo", false, false, None))
            .await;
        poll_until(&mut s, 42.0, |s| !s.status_services.plugins.reading());
        s.status_services.plugins.require_revalidation();
        assert!(poll_at(&mut s, 42.1));
        let mut saw_plugins = false;
        while !saw_plugins {
            let req = http.accept().await;
            if req
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session")
            {
                req.reply(
                    200,
                    json!({ "data": { "id": "session", "location": { "directory": "/repo" } } }),
                )
                .await;
            } else if req
                .header
                .starts_with("GET /api/workspaces/owned/plugin-controls")
            {
                saw_plugins = true;
                req.reply(200, sample_controls_snapshot("/repo", true, false, None))
                    .await;
            } else {
                panic!("unexpected request on revalidation: {}", req.header);
            }
        }
        poll_until(&mut s, 42.1, |s| !s.status_services.plugins.reading());
        assert!(!s.status_services.plugins.failed);
        assert!(!s.status_services.plugins.write_unconfirmed);

        // 8. Hidden (show(false)) and collapsed (toggle_section) pause backoff retries;
        //    re-opening resumes reconciliation.
        s.status_services.plugins.toggle_activation(
            "acme-plugin".into(),
            Scope::Project,
            false,
            false,
            &s.wake,
        );
        http.accept()
            .await
            .reply(
                200,
                json!({
                    "snapshot": sample_controls_snapshot("/repo", false, false, None),
                    "changed": true,
                    "reloadPending": true
                }),
            )
            .await;
        poll_until(&mut s, 45.0, |s| {
            !s.status_services.plugins.write_active && s.status_services.plugins.reading()
        });
        http.accept()
            .await
            .reply(200, sample_controls_snapshot("/repo", true, false, None))
            .await;
        poll_until(&mut s, 45.0, |s| !s.status_services.plugins.reading());

        s.status_services.plugins.show(false);
        let _ = poll_at(&mut s, 46.0);
        assert!(!s.status_services.plugins.reading());
        http.quiet().await;
        s.status_services.plugins.show(true);
        assert!(poll_at(&mut s, 46.1));
        assert!(s.status_services.plugins.reading());
        http.accept()
            .await
            .reply(200, sample_controls_snapshot("/repo", true, false, None))
            .await;
        poll_until(&mut s, 46.1, |s| !s.status_services.plugins.reading());

        // Collapse section: timer paused past next 1.0s due.
        s.status_services.plugins.toggle_section();
        assert!(!s.status_services.plugins.expanded);
        let _ = poll_at(&mut s, 48.0);
        assert!(!s.status_services.plugins.reading());
        http.quiet().await;
        s.status_services.plugins.toggle_section();
        assert!(s.status_services.plugins.expanded);
        assert!(poll_at(&mut s, 48.1));
        assert!(s.status_services.plugins.reading());
        http.accept()
            .await
            .reply(
                200,
                sample_controls_snapshot("/repo", false, false, Some(REV_A)),
            )
            .await;
        poll_until(&mut s, 48.1, |s| !s.status_services.plugins.reading());
        assert!(!s.status_services.plugins.failed);
        assert!(!s.status_services.plugins.write_unconfirmed);

        // 9. Missions activation with reloadPending and no Global expectedRevision enters the
        //    backoff wait without immediate Refresh failed, and confirms on retry.
        let mut missions_snap = s.status_services.plugins.snapshot.clone().unwrap();
        missions_snap.targets[0].expected_revision = None;
        s.status_services.plugins.apply_missions_activation(
            &backend,
            true,
            Ok(codenomad_client::plugins::ActivationResult {
                snapshot: missions_snap,
                reload_pending: true,
            }),
        );
        assert!(s.status_services.plugins.write_unconfirmed);
        assert!(!s.status_services.plugins.failed);
        assert!(poll_at(&mut s, 50.0));
        assert!(s.status_services.plugins.reading());
        // Pre-reload GET with Global expectedRevision: null arms backoff without setting failed.
        let mut pre_missions = sample_controls_snapshot("/repo", false, false, Some(REV_A));
        pre_missions["targets"][0]["expectedRevision"] = json!(null);
        http.accept().await.reply(200, pre_missions).await;
        poll_until(&mut s, 50.0, |s| !s.status_services.plugins.reading());
        assert!(!s.status_services.plugins.failed);
        assert!(s.status_services.plugins.write_unconfirmed);
        // Backoff retry at +0.55s confirms once Global expectedRevision appears.
        assert!(poll_at(&mut s, 50.55));
        assert!(s.status_services.plugins.reading());
        http.accept()
            .await
            .reply(
                200,
                sample_controls_snapshot("/repo", false, false, Some(REV_A)),
            )
            .await;
        poll_until(&mut s, 50.55, |s| !s.status_services.plugins.reading());
        assert!(!s.status_services.plugins.failed);
        assert!(!s.status_services.plugins.write_unconfirmed);

        // 10. Workspace/worktree switch cancels pending retries and releases the lock on the new scope.
        s.status_services.plugins.toggle_activation(
            "acme-plugin".into(),
            Scope::Project,
            true,
            false,
            &s.wake,
        );
        http.accept()
            .await
            .reply(
                200,
                json!({
                    "snapshot": sample_controls_snapshot("/repo", true, false, None),
                    "changed": true,
                    "reloadPending": true
                }),
            )
            .await;
        poll_until(&mut s, 55.0, |s| {
            !s.status_services.plugins.write_active && s.status_services.plugins.reading()
        });
        http.accept()
            .await
            .reply(200, sample_controls_snapshot("/repo", false, false, None))
            .await;
        poll_until(&mut s, 55.0, |s| !s.status_services.plugins.reading());
        assert!(s.status_services.plugins.write_unconfirmed);

        let mut other_backend = http.backend.clone();
        other_backend.session_directory = Some("/repo-other".into());
        s.status_services.bind(&other_backend);
        s.status_services.online(true);
        s.status_services.show(true);
        assert!(poll_at(&mut s, 55.1));
        assert!(s.status_services.plugins.reading());
        http.accept()
            .await
            .reply(
                200,
                sample_controls_snapshot("/repo-other", false, false, None),
            )
            .await;
        poll_until(&mut s, 55.1, |s| !s.status_services.plugins.reading());
        assert!(!s.status_services.plugins.failed);
        assert!(!s.status_services.plugins.write_unconfirmed);
        assert!(!s.status_services.plugins.mutations_locked());
        assert_eq!(
            s.status_services
                .plugins
                .snapshot
                .as_ref()
                .unwrap()
                .directory,
            "/repo-other"
        );
        http.quiet().await;
    });
}
