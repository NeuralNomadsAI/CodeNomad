use super::*;
use crate::{files::test_http::Http, strings::t};
use codenomad_client::plugins::mcp::McpState;
use rune::{Cx, El, Env, Runtime, Tx, col};
use rune_theme_codenomad::{
    layout::{self, Layout},
    status_panel,
};
use serde_json::json;
use std::time::{Duration, Instant};

fn render(s: &State, cx: &mut Cx<State>) -> El {
    layout::render(cx, |_| {
        let (content, overlays) = status_panel::collect_overlays(&Default::default(), || {
            col().full_width().full_height().children(view(s))
        });
        layout::with_overlays(content, overlays)
    })
}

fn node<'a>(tree: &'a rune::rune_json::Value, key: &str) -> Option<&'a rune::rune_json::Value> {
    if tree["key"].as_str() == Some(key) {
        return Some(tree);
    }
    tree["children"]
        .as_array()?
        .iter()
        .find_map(|child| node(child, key))
}

fn poll_mcp_until(s: &mut State, now: f64, tx: &mut Tx, cond: impl Fn(&State) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let _ = s.status_services.mcp.poll(now, &s.reads, &s.wake, tx);
        if cond(s) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for MCP state transition"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn mcp_oauth_sign_in_opens_url_polls_completion_and_cancels_cleanly() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.session_directory = Some("/repo/work".into());

        let mut s = crate::init();
        s.status_services.plugins.expanded = false;
        s.status_services.bind(&backend);
        s.status_services.online(true);
        s.status_services.show(true);
        s.status_services.mcp.expanded = true;
        s.status_services.mcp.invalidate();

        let mut tx = Tx::default();
        assert!(s.status_services.mcp.poll(1.0, &s.reads, &s.wake, &mut tx));
        let req = http.accept().await;
        req.reply(
            200,
            json!({
                "location": { "directory": "/repo/work" },
                "data": [
                    {
                        "name": "org/linear",
                        "title": "Linear",
                        "integrationID": "mcp_deadbeef12345678",
                        "status": { "status": "needs_auth", "error": "OAuth token expired" }
                    },
                    {
                        "name": "org/notion",
                        "status": { "status": "needs_client_registration", "error": "DCR disabled" }
                    },
                    {
                        "name": "org/github",
                        "status": { "status": "pending" }
                    }
                ]
            }),
        )
        .await;
        poll_mcp_until(&mut s, 1.0, &mut tx, |s| {
            s.status_services.mcp.snapshot.is_some()
        });
        let snap = s.status_services.mcp.snapshot.as_ref().unwrap();
        assert_eq!(
            snap.servers[0].status,
            McpState::NeedsAuth(Some("OAuth token expired".into()))
        );
        assert_eq!(snap.servers[0].display_name(), "Linear");
        assert_eq!(
            snap.servers[1].status,
            McpState::NeedsClientRegistration(Some("DCR disabled".into()))
        );
        assert_eq!(snap.servers[2].status, McpState::Pending);

        // Render and verify distinct UI states: Sign in button, registration note, disabled pending switch.
        crate::strings::with_locale("en", || {
            let mut render_state = crate::init();
            render_state.status_services.bind(&backend);
            render_state.status_services.online(true);
            render_state.status_services.mcp.expanded = true;
            render_state.status_services.mcp.snapshot = s.status_services.mcp.snapshot.clone();
            let mut rt = Runtime::new(render_state, render, (340.0, 500.0), Env::new(false, 1.0));
            rt.frame(0.0);
            let tree = rt.accessibility_json();
            assert!(node(&tree, "mcp-signin-org/linear").is_some(), "{tree}");
            assert!(
                node(&tree, "mcp-switch-org/github")
                    .and_then(|n| n["states"].as_array())
                    .is_some_and(|states| states.iter().any(|s| s.as_str() == Some("disabled"))),
                "pending MCP server switch must be disabled: {tree}"
            );
            assert!(node(&tree, "mcp-error-org/notion").is_some(), "{tree}");
            assert_eq!(
                node(&tree, "mcp-switch-org/linear").and_then(|n| n["name"].as_str()),
                Some(
                    t("instanceServiceStatus.mcp.toggleAriaLabel")
                        .replace("{name}", "Linear")
                        .as_str()
                )
            );
        });

        // Start OAuth sign-in flow: fetches integration methods, starts OAuth attempt, polls to Complete, refreshes MCP list.
        let wake = s.wake.clone();
        s.status_services.mcp.start_oauth(
            "org/linear".into(),
            "mcp_deadbeef12345678".into(),
            &wake,
        );
        let get_int = http.accept().await;
        assert!(
            get_int.header.starts_with(
                "GET /workspaces/owned/instance/api/integration/mcp_deadbeef12345678?location%5Bdirectory%5D=%2Frepo%2Fwork "
            ),
            "{}",
            get_int.header
        );
        get_int
            .reply(
                200,
                json!({
                    "location": { "directory": "/repo/work" },
                    "data": {
                        "id": "mcp_deadbeef12345678",
                        "name": "org/linear",
                        "methods": [{ "id": "mcp_deadbeef12345678", "type": "oauth", "label": "org/linear" }],
                        "connections": []
                    }
                }),
            )
            .await;

        let post_oauth = http.accept().await;
        assert!(
            post_oauth.header.starts_with(
                "POST /workspaces/owned/instance/api/integration/mcp_deadbeef12345678/connect/oauth?location%5Bdirectory%5D=%2Frepo%2Fwork "
            ),
            "{}",
            post_oauth.header
        );
        post_oauth
            .reply(
                200,
                json!({
                    "location": { "directory": "/repo/work" },
                    "data": {
                        "attemptID": "att_linear_1",
                        "url": "https://linear.example/oauth/start",
                        "instructions": "Authorize Linear",
                        "mode": "auto"
                    }
                }),
            )
            .await;

        // First poll picks up OAuthStarted and dispatches status poll immediately at t=1.0.
        poll_mcp_until(&mut s, 1.0, &mut tx, |s| {
            s.status_services.mcp.oauth.has_attempt("org/linear")
        });
        let status_1 = http.accept().await;
        assert!(
            status_1.header.starts_with(
                "GET /workspaces/owned/instance/api/integration/mcp_deadbeef12345678/connect/oauth/att_linear_1?location%5Bdirectory%5D=%2Frepo%2Fwork "
            ),
            "{}",
            status_1.header
        );
        // Reply Pending first and verify the next poll waits until now + 1.0 (t=2.0).
        status_1
            .reply(
                200,
                json!({
                    "location": { "directory": "/repo/work" },
                    "data": { "status": "pending" }
                }),
            )
            .await;
        poll_mcp_until(&mut s, 1.0, &mut tx, |s| {
            !s.status_services.mcp.oauth.poll_in_flight()
        });
        // Before t=2.0, no second status poll fires.
        let _ = s.status_services.mcp.poll(1.5, &s.reads, &s.wake, &mut tx);
        http.quiet().await;

        // Advancing clock to t=2.0 dispatches the second status poll, which settles Complete.
        assert!(s.status_services.mcp.poll(2.0, &s.reads, &s.wake, &mut tx));
        let status_2 = http.accept().await;
        assert!(
            status_2.header.starts_with(
                "GET /workspaces/owned/instance/api/integration/mcp_deadbeef12345678/connect/oauth/att_linear_1?location%5Bdirectory%5D=%2Frepo%2Fwork "
            ),
            "{}",
            status_2.header
        );
        status_2
            .reply(
                200,
                json!({
                    "location": { "directory": "/repo/work" },
                    "data": { "status": "complete" }
                }),
            )
            .await;

        // Completion clears active OAuth and triggers an immediate MCP snapshot refresh.
        poll_mcp_until(&mut s, 2.0, &mut tx, |s| {
            !s.status_services.mcp.oauth.is_active_for("org/linear")
                && s.status_services.mcp.reading()
        });
        let refresh_req = http.accept().await;
        assert!(
            refresh_req.header.starts_with(
                "GET /workspaces/owned/instance/api/mcp?location%5Bdirectory%5D=%2Frepo%2Fwork "
            ),
            "{}",
            refresh_req.header
        );
        refresh_req
            .reply(
                200,
                json!({
                    "location": { "directory": "/repo/work" },
                    "data": [{
                        "name": "org/linear",
                        "title": "Linear",
                        "integrationID": "mcp_deadbeef12345678",
                        "status": { "status": "connected" }
                    }]
                }),
            )
            .await;
        poll_mcp_until(&mut s, 1.0, &mut tx, |s| {
            s.status_services
                .mcp
                .snapshot
                .as_ref()
                .is_some_and(|snap| snap.servers[0].status == McpState::Running)
        });

        // Verify cancelling an active OAuth attempt sends DELETE cleanup to OpenCode.
        s.status_services.mcp.start_oauth(
            "org/linear".into(),
            "mcp_deadbeef12345678".into(),
            &wake,
        );
        http.accept()
            .await
            .reply(
                200,
                json!({
                    "location": { "directory": "/repo/work" },
                    "data": {
                        "id": "mcp_deadbeef12345678",
                        "name": "org/linear",
                        "methods": [{ "id": "mcp_deadbeef12345678", "type": "oauth", "label": "org/linear" }],
                        "connections": []
                    }
                }),
            )
            .await;
        http.accept()
            .await
            .reply(
                200,
                json!({
                    "location": { "directory": "/repo/work" },
                    "data": {
                        "attemptID": "att_linear_cancel",
                        "url": "https://linear.example/oauth/start",
                        "instructions": "Authorize Linear",
                        "mode": "auto"
                    }
                }),
            )
            .await;
        // Wait until OAuthStarted is absorbed and status poll is dispatched, reply pending, then cancel.
        poll_mcp_until(&mut s, 1.0, &mut tx, |s| {
            s.status_services.mcp.oauth.is_active_for("org/linear")
                && s.status_services.mcp.oauth.has_attempt("org/linear")
        });
        let status_pending = http.accept().await;
        status_pending
            .reply(
                200,
                json!({
                    "location": { "directory": "/repo/work" },
                    "data": { "status": "pending" }
                }),
            )
            .await;
        s.status_services.mcp.cancel_oauth();
        let cancel_req = http.accept().await;
        assert!(
            cancel_req.header.starts_with(
                "DELETE /workspaces/owned/instance/api/integration/mcp_deadbeef12345678/connect/oauth/att_linear_cancel?location%5Bdirectory%5D=%2Frepo%2Fwork "
            ),
            "{}",
            cancel_req.header
        );
        cancel_req.reply(204, json!(null)).await;
    });
}

#[test]
fn mcp_oauth_cancels_on_tab_cache_take_and_isolates_late_url_callback_across_tabs() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.session_directory = Some("/repo/work".into());

        let mut s = crate::init();
        s.status_services.plugins.expanded = false;
        s.status_services.bind(&backend);
        s.status_services.online(true);
        s.status_services.show(true);
        s.status_services.mcp.expanded = true;
        s.status_services.mcp.invalidate();

        let mut tx = Tx::default();
        assert!(s.status_services.mcp.poll(1.0, &s.reads, &s.wake, &mut tx));
        http.accept()
            .await
            .reply(
                200,
                json!({
                    "location": { "directory": "/repo/work" },
                    "data": [{
                        "name": "org/linear",
                        "title": "Linear",
                        "integrationID": "mcp_deadbeef12345678",
                        "status": { "status": "needs_auth", "error": "OAuth token expired" }
                    }]
                }),
            )
            .await;
        poll_mcp_until(&mut s, 1.0, &mut tx, |s| {
            s.status_services.mcp.snapshot.is_some()
        });

        let wake = s.wake.clone();
        s.status_services.mcp.start_oauth(
            "org/linear".into(),
            "mcp_deadbeef12345678".into(),
            &wake,
        );
        // Double-click guard: starting a second OAuth while one is active is ignored.
        s.status_services
            .mcp
            .start_oauth("org/other".into(), "mcp_0000000000000000".into(), &wake);

        http.accept()
            .await
            .reply(
                200,
                json!({
                    "location": { "directory": "/repo/work" },
                    "data": {
                        "id": "mcp_deadbeef12345678",
                        "name": "org/linear",
                        "methods": [{ "id": "mcp_deadbeef12345678", "type": "oauth", "label": "org/linear" }],
                        "connections": []
                    }
                }),
            )
            .await;
        http.accept()
            .await
            .reply(
                200,
                json!({
                    "location": { "directory": "/repo/work" },
                    "data": {
                        "attemptID": "att_tab_stash",
                        "url": "https://linear.example/oauth/tab-a",
                        "instructions": "Authorize Linear",
                        "mode": "auto"
                    }
                }),
            )
            .await;

        let mut rt = Runtime::new(s, render, (340.0, 500.0), Env::new(false, 1.0));
        rt.frame(0.0);
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            rt.update(|state, tx| {
                let _ = state
                    .status_services
                    .mcp
                    .poll(1.0, &state.reads, &state.wake, tx);
            });
            if rt.state.status_services.mcp.oauth.has_attempt("org/linear") {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for tab A OAuth attempt"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        // Tab A queued an external URL open whose callback fires on the next frame.
        assert_eq!(
            rt.take_url_requests(),
            ["https://linear.example/oauth/tab-a"]
        );
        let status_req = http.accept().await;
        status_req
            .reply(
                200,
                json!({
                    "location": { "directory": "/repo/work" },
                    "data": { "status": "pending" }
                }),
            )
            .await;

        // Switching tabs via Cache::take cancels Tab A's OAuth attempt with DELETE and installs fresh Tab B state.
        let _stashed_tab_a = crate::workspace::Cache::take(&mut rt.state);
        assert!(
            !rt.state.status_services.mcp.oauth.is_any_active(),
            "Tab B starts with no active OAuth"
        );
        let cancel_req = http.accept().await;
        assert!(
            cancel_req.header.starts_with(
                "DELETE /workspaces/owned/instance/api/integration/mcp_deadbeef12345678/connect/oauth/att_tab_stash?location%5Bdirectory%5D=%2Frepo%2Fwork "
            ),
            "{}",
            cancel_req.header
        );
        cancel_req.reply(204, json!(null)).await;

        // Tab B records a synchronous launch failure (seq=1) BEFORE Tab A's late Ok(()) callback runs.
        rt.update(|state, tx| {
            state.status_services.mcp.oauth.link.open(
                "javascript:alert(1)",
                tx,
                |s: &mut State| Some(&mut s.status_services.mcp.oauth.link),
            );
        });
        assert!(rt.state.status_services.mcp.oauth.link.failed());

        // Deliver Tab A's late open_url_then callback; owner_id must prevent it from clearing Tab B's link.failed.
        rt.frame(0.02);
        assert!(
            rt.state.status_services.mcp.oauth.link.failed(),
            "late open_url_then callback from stashed Tab A must not mutate Tab B's ExternalLink"
        );
    });
}
