use super::*;
use crate::{files::test_http::Http, strings::t};
use codenomad_client::plugins::{Scope, ScopeRuleState};
use rune::{Env, Runtime};

#[test]
fn reconnect_re_resolves_conversation_location_and_mcp_failed_reconcile_offers_refresh() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.session_directory = Some("/repo/old-wt".into());

        let mut s = init_folded();
        s.status_services.bind(&backend);
        s.status_services.online(true);
        s.status_services.show(true);
        s.status_services.mcp.expanded = true;
        s.status_services.plugins.expanded = true;
        assert!(poll_at(&mut s, 1.0));

        // Initial reads use the initial bound directory.
        for _ in 0..2 {
            let req = http.accept().await;
            if req
                .header
                .starts_with("GET /workspaces/owned/instance/api/mcp")
            {
                req.reply(
                    200,
                    json!({
                        "location": { "directory": "/repo/old-wt" },
                        "data": [{ "name": "docs", "status": { "status": "connected" } }]
                    }),
                )
                .await;
            } else {
                req.reply(
                    200,
                    sample_controls_snapshot("/repo/old-wt", false, false, Some(REV_A)),
                )
                .await;
            }
        }
        poll_until(&mut s, 1.0, |s| {
            s.status_services.mcp.snapshot.is_some() && s.status_services.plugins.snapshot.is_some()
        });

        // SSE disconnect invalidates Location even if session moved during outage.
        s.status_services.online(false);
        // Reconnect: must resolve via prompt_directory before reading /api/mcp and /plugin-controls.
        s.status_services.online(true);
        assert!(poll_at(&mut s, 2.0));

        let mut saw_new_mcp = false;
        let mut saw_new_plugins = false;
        while !(saw_new_mcp && saw_new_plugins) {
            let req = http.accept().await;
            if req
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session")
            {
                req.reply(
                    200,
                    json!({ "data": { "id": "session", "location": { "directory": "/repo/new-wt" } } }),
                )
                .await;
            } else if req.header.starts_with(
                "GET /workspaces/owned/instance/api/mcp?location%5Bdirectory%5D=%2Frepo%2Fnew-wt",
            ) {
                saw_new_mcp = true;
                // Simulate failed reconciliation GET while old snapshot is still displayed.
                req.reply(503, json!({ "error": "unavailable" })).await;
            } else if req
                .header
                .starts_with("GET /api/workspaces/owned/plugin-controls?directory=%2Frepo%2Fnew-wt")
            {
                saw_new_plugins = true;
                req.reply(
                    200,
                    sample_controls_snapshot("/repo/new-wt", false, false, Some(REV_B)),
                )
                .await;
            } else {
                panic!("unexpected request using stale worktree: {}", req.header);
            }
        }
        poll_until(&mut s, 2.0, |s| {
            s.status_services.mcp.failed
                && s.status_services
                    .plugins
                    .snapshot
                    .as_ref()
                    .is_some_and(|snap| snap.directory == "/repo/new-wt")
        });

        // Even with a prior MCP snapshot visible, failed reconciliation exposes mcp-refresh.
        layout::with_source_palette(|| {
            let mut rt = Runtime::new(s, render, (340.0, 500.0), Env::new(false, 1.0));
            rt.frame(0.0);
            let tree = rt.accessibility_json();
            assert!(node(&tree, "mcp-refresh").is_some(), "{tree}");
            assert!(node(&tree, "mcp-switch-docs").is_some(), "{tree}");
        });
    });
}

#[test]
fn late_patch_after_reconnect_cannot_publish_stale_worktree_or_unlock_writes() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.session = "ses-1".into();
        backend.session_directory = Some("/repo/old-wt".into());

        let mut s = init_folded();
        s.status_services.bind(&backend);
        s.status_services.online(true);
        s.status_services.show(true);
        s.status_services.plugins.expanded = true;
        assert!(poll_at(&mut s, 1.0));
        http.accept()
            .await
            .reply(
                200,
                sample_controls_snapshot("/repo/old-wt", false, false, Some(REV_A)),
            )
            .await;
        poll_until(&mut s, 1.0, |s| {
            s.status_services.plugins.snapshot.is_some()
        });

        // Launch PATCH in old worktree, then disconnect and reconnect before it replies.
        s.status_services.plugins.toggle_activation(
            "acme-plugin".into(),
            Scope::Project,
            true,
            false,
            &s.wake,
        );
        let patch_req = http.accept().await;
        assert!(
            patch_req
                .header
                .starts_with("PATCH /api/workspaces/owned/plugin-controls")
        );

        s.status_services.online(false);
        s.status_services.online(true);
        assert!(s.status_services.plugins.mutations_locked());

        // Late PATCH reply from old worktree MUST NOT publish or unlock mutations.
        patch_req
            .reply(
                200,
                json!({
                    "snapshot": sample_controls_snapshot("/repo/old-wt", true, false, Some(REV_A)),
                    "changed": true,
                    "reloadPending": false
                }),
            )
            .await;
        poll_until(&mut s, 2.0, |s| {
            !s.status_services.plugins.write_active && s.status_services.plugins.reading()
        });
        assert!(s.status_services.plugins.mutations_locked());
        assert_eq!(
            s.status_services
                .plugins
                .snapshot
                .as_ref()
                .unwrap()
                .controls[0]
                .project,
            ScopeRuleState::Default
        );

        // Second click before reconciliation completes is refused.
        s.status_services.plugins.toggle_activation(
            "acme-plugin".into(),
            Scope::Project,
            true,
            false,
            &s.wake,
        );

        // Fresh reconciliation GET resolves session Location to new worktree before unlocking.
        let dir_req = http.accept().await;
        assert!(
            dir_req
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/ses-1 "),
            "{}",
            dir_req.header
        );
        dir_req
            .reply(
                200,
                json!({ "data": { "id": "ses-1", "location": { "directory": "/repo/new-wt" } } }),
            )
            .await;
        let snap_req = http.accept().await;
        assert!(
            snap_req.header.contains("directory=%2Frepo%2Fnew-wt"),
            "{}",
            snap_req.header
        );
        snap_req
            .reply(
                200,
                sample_controls_snapshot("/repo/new-wt", false, false, Some(REV_B)),
            )
            .await;
        poll_until(&mut s, 2.0, |s| {
            !s.status_services.plugins.reading() && !s.status_services.plugins.mutations_locked()
        });
        assert_eq!(
            s.status_services
                .plugins
                .snapshot
                .as_ref()
                .unwrap()
                .directory,
            "/repo/new-wt"
        );
        http.quiet().await;
    });
}

#[test]
fn failed_reconciliation_does_not_auto_retry_until_refresh_and_mcp_uses_neutral_error() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.session_directory = Some("/repo/a".into());

        let mut s = init_folded();
        s.status_services.bind(&backend);
        s.status_services.online(true);
        s.status_services.show(true);
        s.status_services.mcp.expanded = true;
        s.status_services.plugins.expanded = true;
        assert!(poll_at(&mut s, 1.0));
        let mcp_ok = json!({
            "location": { "directory": "/repo/a" },
            "data": [{ "name": "docs", "status": { "status": "connected" } }]
        });
        for _ in 0..2 {
            let req = http.accept().await;
            if req.header.contains("/instance/api/mcp") {
                req.reply(200, mcp_ok.clone()).await;
            } else {
                req.reply(
                    200,
                    sample_controls_snapshot("/repo/a", false, false, Some(REV_A)),
                )
                .await;
            }
        }
        poll_until(&mut s, 1.0, |s| {
            !s.status_services.mcp.reading() && !s.status_services.plugins.reading()
        });

        // Trigger MCP write failure -> reconciliation GET fails -> must NOT auto-retry in poll loop.
        s.status_services
            .mcp
            .toggle_server("docs".into(), false, &s.wake);
        http.accept()
            .await
            .reply(500, json!({ "error": "boom" }))
            .await;
        poll_until(&mut s, 1.0, |s| s.status_services.mcp.reading());
        http.accept()
            .await
            .reply(500, json!({ "error": "down" }))
            .await;
        poll_until(&mut s, 1.0, |s| {
            !s.status_services.mcp.reading() && s.status_services.mcp.failed
        });
        for step in 0..5 {
            let _ = poll_at(&mut s, 2.0 + step as f64);
        }
        http.quiet().await;

        // MCP error alert uses neutral copy (integrations.line.failed), not plugin copy.
        let mcp_snap = s.status_services.mcp.snapshot.clone();
        layout::with_source_palette(|| {
            let mut rt = Runtime::new(init_folded(), render, (340.0, 500.0), Env::new(false, 1.0));
            rt.state.status_services.bind(&backend);
            rt.state.status_services.online(true);
            rt.state.status_services.show(true);
            rt.state.status_services.mcp.expanded = true;
            rt.state.status_services.mcp.failed = true;
            rt.state.status_services.mcp.snapshot = mcp_snap;
            rt.frame(0.0);
            let tree = rt.accessibility_json().to_string();
            assert!(tree.contains(t("integrations.line.failed")), "{tree}");
            assert!(
                !tree.contains(t("instanceServiceStatus.plugins.errors.refresh")),
                "{tree}"
            );
        });

        // Explicit Refresh recovers MCP reconciliation.
        s.status_services.mcp.request_refresh();
        assert!(poll_at(&mut s, 8.0));
        http.accept().await.reply(200, mcp_ok).await;
        poll_until(&mut s, 8.0, |s| {
            !s.status_services.mcp.reading() && !s.status_services.mcp.failed
        });

        // Same no-auto-retry check for Plugins reconciliation GET after a failed write.
        s.status_services.plugins.toggle_activation(
            "acme-plugin".into(),
            Scope::Project,
            true,
            false,
            &s.wake,
        );
        http.accept()
            .await
            .reply(500, json!({ "error": "boom" }))
            .await;
        poll_until(&mut s, 9.0, |s| s.status_services.plugins.reading());
        http.accept()
            .await
            .reply(500, json!({ "error": "down" }))
            .await;
        poll_until(&mut s, 9.0, |s| {
            !s.status_services.plugins.reading() && s.status_services.plugins.failed
        });
        assert!(s.status_services.plugins.mutations_locked());
        for step in 0..5 {
            let _ = poll_at(&mut s, 10.0 + step as f64);
        }
        http.quiet().await;

        // Explicit Refresh reconciles Plugins and unlocks mutations.
        s.status_services.plugins.request_refresh();
        assert!(poll_at(&mut s, 16.0));
        http.accept()
            .await
            .reply(
                200,
                sample_controls_snapshot("/repo/a", false, false, Some(REV_A)),
            )
            .await;
        poll_until(&mut s, 16.0, |s| {
            !s.status_services.plugins.reading() && !s.status_services.plugins.mutations_locked()
        });
    });
}
