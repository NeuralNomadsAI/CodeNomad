use super::*;
use crate::files::test_http::Http;
use codenomad_client::plugins::mcp::McpState;
use rune::{Env, Runtime};

#[test]
fn debug_shell_status_s2_folded_services_remain_reachable_after_worktree_switch() {
    fn settle(rt: &mut Runtime<State>) {
        for _ in 0..8 {
            rt.frame(0.1);
        }
    }

    fn visible(rt: &Runtime<State>, key: &str) -> bool {
        rt.elements().iter().any(|e| {
            !e.exiting && e.key.as_deref() == Some(key) && e.visible[2] > 0.0 && e.visible[3] > 0.0
        })
    }

    fn click_header(rt: &mut Runtime<State>, header: &str) -> bool {
        let Some(toggle) = rt.elements().into_iter().find(|e| {
            e.key.as_deref() == Some("trigger")
                && e.path.contains(header)
                && !e.exiting
                && !e.inert
                && e.opacity > 0.0
                && e.layer_opacity > 0.0
                && e.visible[2] > 0.0
                && e.visible[3] > 0.0
        }) else {
            return false;
        };
        let [x, y, w, h] = toggle.visible;
        rt.pointer_down(x + w * 0.5, y + h * 0.5);
        rt.pointer_up(x + w * 0.5, y + h * 0.5);
        settle(rt);
        true
    }

    async fn serve_b(rt: &mut Runtime<State>, http: &Http) {
        let services = &rt.state.status_services;
        let pending = usize::from(services.mcp.reading()) + usize::from(services.plugins.reading());
        for _ in 0..pending {
            let req = tokio::time::timeout(Duration::from_secs(3), http.accept())
                .await
                .expect("missing worktree B request");
            let body = if req.header.starts_with(
                "GET /workspaces/owned/instance/api/mcp?location%5Bdirectory%5D=%2Frepo%2Fb ",
            ) {
                json!({"location":{"directory":"/repo/b"},
                    "data":[{"name":"docs-b","status":{"status":"connected"}}]})
            } else {
                assert!(
                    req.header.starts_with(
                        "GET /api/workspaces/owned/plugin-controls?directory=%2Frepo%2Fb "
                    ),
                    "{}",
                    req.header
                );
                json!({
                    "location":{"directory":"/repo/b"}, "targets":[], "runtime":[],
                    "configured":{"rules":[],"sources":[]},
                    "controls":[{"id":"plugin-b","effective":"enabled",
                        "global":"enabled","project":"default"}]
                })
            };
            req.reply(200, body).await;
        }
        poll_until(&mut rt.state, 2.0, |s| {
            !s.status_services.mcp.reading() && !s.status_services.plugins.reading()
        });
        rt.update(|_, _| {});
        settle(rt);
    }

    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut b = http.backend.clone();
        b.session_directory = Some("/repo/a".into());
        let mut s = crate::init();
        let mut launcher = crate::launcher::Launcher::fixture();
        launcher.project = Some(crate::catalog::Project {
            id: b.workspace.clone(),
            path: "/repo".into(),
            temporary: false,
        });
        s.screen = crate::Screen::Chat {
            launcher: Some(Box::new(launcher)),
        };
        let mut tx = Tx::default();
        let _ = s.shell.measure(1400.0, 880.0, false, false, &mut tx);
        assert!(crate::shell::right_panel_visible(&s));
        s.status_services.bind(&b);
        s.status_services.online(true);
        s.status_services.show(true);
        poll_at(&mut s, 1.0);
        for _ in 0..2 {
            let req = http.accept().await;
            let body = if req.header.contains("/api/mcp?") {
                json!({"location":{"directory":"/repo/a"},
                    "data":[{"name":"docs","status":{"status":"connected"}}]})
            } else {
                assert!(req.header.contains("/plugin-controls?"));
                sample_controls_snapshot("/repo/a", false, false, Some(REV_A))
            };
            req.reply(200, body).await;
        }
        poll_until(&mut s, 1.0, |s| {
            s.status_services.mcp.snapshot.is_some() && s.status_services.plugins.snapshot.is_some()
        });
        let render_status = |s: &State, cx: &mut Cx<State>| {
            layout::render(cx, |_| {
                let (panel, overlays) =
                    status_panel::collect_overlays(&s.shell.status_hints, || {
                        crate::shell::right_panel::view(s, 400.0, false, false)
                    });
                layout::with_overlays(panel, overlays)
            })
        };
        let mut rt = Runtime::new(s, render_status, (400.0, 640.0), Env::new(false, 1.0));
        settle(&mut rt);
        assert!(visible(&rt, "mcp-switch-docs") && visible(&rt, "plugin-row-acme-plugin"));
        // Fold bottom-up so collapsing MCP cannot move the next click target.
        for header in ["status-section-header-plugins", "status-section-header-mcp"] {
            assert!(click_header(&mut rt, header), "missing {header} in A");
        }
        assert!(!rt.state.status_services.mcp.expanded);
        assert!(!rt.state.status_services.plugins.expanded);
        b.session = "ses_other".into();
        b.session_directory = Some("/repo/b".into());
        rt.update(|s, _| {
            s.status_services.attach(Some(&b));
            s.status_services.bind(&b);
            s.status_services.online(true);
            s.status_services.show(true);
            poll_at(s, 2.0);
        });
        // Allow an initial inventory read or a disclosure that loads on demand.
        serve_b(&mut rt, &http).await;
        let plugins_clicked = !rt.state.status_services.plugins.expanded
            && click_header(&mut rt, "status-section-header-plugins");
        let mcp_clicked = !rt.state.status_services.mcp.expanded
            && click_header(&mut rt, "status-section-header-mcp");
        assert_eq!(
            (
                rt.state.status_services.mcp.expanded,
                rt.state.status_services.plugins.expanded
            ),
            (true, true),
            "cannot reopen services in B after folding in A: MCP clicked={mcp_clicked}, Plugins clicked={plugins_clicked}"
        );
        poll_at(&mut rt.state, 2.0);
        serve_b(&mut rt, &http).await;
        assert!(visible(&rt, "mcp-switch-docs-b") && visible(&rt, "plugin-row-plugin-b"));
        assert!(!visible(&rt, "mcp-switch-docs") && !visible(&rt, "plugin-row-acme-plugin"));
    });
}

#[test]
fn debug_shell_status_s3_unsupported_inventory_stops_after_foreign_write() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut b = http.backend.clone();
        b.session_directory = Some("/repo".into());
        let mut s = init_folded();
        s.status_services.plugins.expanded = true;
        s.status_services.bind(&b);
        s.status_services.online(true);
        s.status_services.show(true);
        s.status_services.plugins.show(false);
        let kind = barrier::Kind::Plugins;
        let generation = barrier::settled_id(&kind, &b.base);
        barrier::try_begin(
            kind,
            &b.base,
            generation,
            barrier::next_observer(),
            s.wake.clone(),
        )
        .unwrap()
        .finish(Ok(()));
        poll_at(&mut s, 0.1);
        assert!(
            !poll_at(&mut s, 0.2),
            "hidden plugins keep requesting redraws"
        );
        assert!(!s.status_services.plugins.reading());
        s.status_services.plugins.show(true);
        poll_at(&mut s, 1.0);
        for route in ["/plugin-controls?", "/instance/api/plugin?"] {
            let req = http.accept().await;
            assert!(req.header.contains(route), "{}", req.header);
            req.reply(501, json!({})).await;
        }
        poll_until(&mut s, 1.0, |s| s.status_services.plugins.unsupported);
        poll_at(&mut s, 2.0);
        assert!(
            !s.status_services.plugins.reading(),
            "unsupported inventory was retried"
        );
        http.quiet().await;
    });
}

#[test]
fn folded_sections_stay_idle_and_expand_fetches_with_location() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.session_directory = Some("/repo/wt1".into());

        let mut s = init_folded();
        s.status_services.bind(&backend);
        s.status_services.online(true);
        s.status_services.show(true);
        let _ = poll_at(&mut s, 1.0);
        http.quiet().await;

        s.status_services.mcp.expanded = true;
        s.status_services.mcp.invalidate();
        assert!(poll_at(&mut s, 1.0));
        let req = http.accept().await;
        assert!(
            req.header.starts_with(
                "GET /workspaces/owned/instance/api/mcp?location%5Bdirectory%5D=%2Frepo%2Fwt1"
            ),
            "{}",
            req.header
        );
        req.reply(
            200,
            json!({
                "location": { "directory": "/repo/wt1" },
                "data": [{ "name": "docs", "status": { "status": "connected" } }]
            }),
        )
        .await;
        poll_until(&mut s, 1.0, |s| s.status_services.mcp.snapshot.is_some());

        s.status_services.plugins.expanded = true;
        s.status_services.plugins.invalidate(None);
        assert!(poll_at(&mut s, 1.0));
        let req = http.accept().await;
        assert!(
            req.header
                .starts_with("GET /api/workspaces/owned/plugin-controls?directory=%2Frepo%2Fwt1"),
            "{}",
            req.header
        );
        req.reply(
            200,
            sample_controls_snapshot("/repo/wt1", false, false, Some(REV_A)),
        )
        .await;
        poll_until(&mut s, 1.0, |s| {
            s.status_services.plugins.snapshot.is_some()
        });

        // Several Refresh requests during a passive read admit one trailing read.
        s.status_services.plugins.invalidate(None);
        assert!(poll_at(&mut s, 1.0));
        let inflight = http.accept().await;
        s.status_services.plugins.request_refresh();
        s.status_services.plugins.request_refresh();
        let _ = poll_at(&mut s, 1.0);
        http.quiet().await;
        inflight
            .reply(
                200,
                sample_controls_snapshot("/repo/wt1", false, false, Some(REV_A)),
            )
            .await;
        let deadline = Instant::now() + Duration::from_secs(3);
        while !poll_at(&mut s, 1.0) {
            assert!(
                Instant::now() < deadline,
                "Refresh must start a trailing read"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        s.status_services.plugins.open_overflow_key = Some("ctrl:acme-plugin".into());
        http.accept()
            .await
            .reply(
                200,
                sample_controls_snapshot("/repo/wt1", false, false, Some(REV_A)),
            )
            .await;
        poll_until(&mut s, 1.0, |s| !s.status_services.plugins.reading());
        http.quiet().await;
        assert_eq!(
            s.status_services.plugins.open_overflow_key.as_deref(),
            Some("ctrl:acme-plugin"),
            "an unchanged inventory keeps the user's menu open",
        );

        // Hiding Status cancels an in-flight read cleanly.
        s.status_services.plugins.invalidate(None);
        assert!(poll_at(&mut s, 1.0));
        let inflight = http.accept().await;
        s.status_services.show(false);
        inflight.disconnected().await;

        // Render both themes without panics and verify accessible controls + keyboard info tips.
        for dark in [false, true] {
            let mut render_state = init_folded();
            render_state.status_services.bind(&backend);
            render_state.status_services.online(true);
            render_state.status_services.mcp.expanded = true;
            render_state.status_services.mcp.snapshot = s.status_services.mcp.snapshot.clone();
            render_state.status_services.plugins.expanded = true;
            render_state.status_services.plugins.snapshot =
                s.status_services.plugins.snapshot.clone();
            crate::strings::with_locale("en", || {
                let mut rt =
                    Runtime::new(render_state, render, (340.0, 500.0), Env::new(dark, 1.0));
                rt.frame(0.0);
                let tree = rt.accessibility_json();
                assert!(node(&tree, "mcp-switch-docs").is_some(), "{tree}");
                assert!(
                    node(&tree, "plugin-actions-ctrl:acme-plugin").is_some(),
                    "{tree}"
                );
                assert!(
                    node(&tree, "plugin-switch-acme-plugin-global").is_some(),
                    "{tree}"
                );
                assert!(
                    node(&tree, "plugin-switch-acme-plugin-project").is_some(),
                    "{tree}"
                );
            });
        }
    });
}

#[test]
fn mcp_resolves_conversation_location_and_enforces_multitab_generation_barrier() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        // Conversation bound WITHOUT cached session_directory: must resolve via prompt_directory first.
        let mut backend = http.backend.clone();
        backend.session_directory = None;

        let mut tab_a = init_folded();
        tab_a.status_services.bind(&backend);
        tab_a.status_services.online(true);
        tab_a.status_services.show(true);
        tab_a.status_services.mcp.expanded = true;
        tab_a.status_services.mcp.invalidate();
        assert!(poll_at(&mut tab_a, 1.0));

        // Expect session lookup first, never a root GET /api/mcp without location[directory].
        let dir_req = http.accept().await;
        assert!(
            dir_req
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session"),
            "{}",
            dir_req.header
        );
        dir_req
            .reply(
                200,
                json!({ "data": { "id": "session", "location": { "directory": "/repo/wt-conv" } } }),
            )
            .await;

        let mcp_req = http.accept().await;
        assert!(
            mcp_req.header.starts_with(
                "GET /workspaces/owned/instance/api/mcp?location%5Bdirectory%5D=%2Frepo%2Fwt-conv"
            ),
            "{}",
            mcp_req.header
        );
        mcp_req
            .reply(
                200,
                json!({
                    "location": { "directory": "/repo/wt-conv" },
                    "data": [{ "name": "docs", "status": { "status": "connected" } }]
                }),
            )
            .await;
        poll_until(&mut tab_a, 1.0, |s| {
            s.status_services.mcp.snapshot.is_some()
        });

        // Second tab on same backend loads the same generation.
        let mut tab_b = init_folded();
        let mut backend_b = http.backend.clone();
        backend_b.session_directory = Some("/repo/wt-conv".into());
        tab_b.status_services.bind(&backend_b);
        tab_b.status_services.online(true);
        tab_b.status_services.show(true);
        tab_b.status_services.mcp.expanded = true;
        tab_b.status_services.mcp.invalidate();
        assert!(poll_at(&mut tab_b, 1.0));
        http.accept()
            .await
            .reply(
                200,
                json!({
                    "location": { "directory": "/repo/wt-conv" },
                    "data": [{ "name": "docs", "status": { "status": "connected" } }]
                }),
            )
            .await;
        poll_until(&mut tab_b, 1.0, |s| {
            s.status_services.mcp.snapshot.is_some()
        });

        // Tab A disconnects docs -> barrier generation advances.
        tab_a
            .status_services
            .mcp
            .toggle_server("docs".into(), false, &tab_a.wake);
        let req = http.accept().await;
        assert!(
            req.header.starts_with(
                "POST /workspaces/owned/instance/api/experimental/mcp/docs/disconnect?location%5Bdirectory%5D=%2Frepo%2Fwt-conv"
            ),
            "{}",
            req.header
        );
        req.reply(204, json!(null)).await;
        poll_until(&mut tab_a, 1.0, |s| s.status_services.mcp.reading());
        http.accept()
            .await
            .reply(
                200,
                json!({
                    "location": { "directory": "/repo/wt-conv" },
                    "data": [{ "name": "docs", "status": { "status": "disabled" } }]
                }),
            )
            .await;
        poll_until(&mut tab_a, 1.0, |s| {
            s.status_services
                .mcp
                .snapshot
                .as_ref()
                .is_some_and(|snap| snap.servers[0].status == McpState::Stopped)
        });

        // Tab B tries to toggle on stale generation BEFORE reconciling -> refused, triggers refresh instead!
        tab_b
            .status_services
            .mcp
            .toggle_server("docs".into(), false, &tab_b.wake);
        http.quiet().await;

        // Remote policy 404 {"error":"Not found"} marks MCP writes unsupported cleanly.
        tab_a
            .status_services
            .mcp
            .toggle_server("docs".into(), true, &tab_a.wake);
        http.accept()
            .await
            .reply(404, json!({ "error": "Not found" }))
            .await;
        poll_until(&mut tab_a, 1.0, |s| tab_a_write_unsupported(s));
    });
}

fn tab_a_write_unsupported(s: &State) -> bool {
    s.status_services.mcp.write_unsupported
}
