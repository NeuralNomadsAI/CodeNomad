use super::*;
use crate::{files::test_http::Http, strings::t};
use codenomad_client::plugins::{Scope, ScopeRuleState, mcp::McpState};
use rune::{Cx, El, Env, Runtime, Tx, col};
use rune_theme_codenomad::{
    layout::{self, Layout},
    status_panel,
};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

const REV_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const REV_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn render(s: &State, cx: &mut Cx<State>) -> El {
    layout::render(cx, |_| {
        let (content, overlays) = status_panel::collect_overlays(&Default::default(), || {
            col().full_width().full_height().children(view(s))
        });
        layout::with_overlays(content, overlays)
    })
}

fn init_folded() -> State {
    let mut s = crate::init();
    s.status_services.mcp.expanded = false;
    s.status_services.plugins.expanded = false;
    s
}

fn poll_at(s: &mut State, now: f64) -> bool {
    let mut tx = Tx::default();
    let mcp = s.status_services.mcp.poll(now, &s.reads, &s.wake, &mut tx);
    let plugins = s
        .status_services
        .plugins
        .poll(now, &s.reads, &s.wake, &mut tx);
    mcp || plugins
}

fn poll_until(s: &mut State, now: f64, cond: impl Fn(&State) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let _ = poll_at(s, now);
        if cond(s) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for status_services state"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn sample_controls_snapshot(
    dir: &str,
    project_enabled: bool,
    outdated: bool,
    rev: Option<&str>,
) -> Value {
    let runtime_entry = json!({
        "key": "acme-plugin",
        "id": "acme-plugin",
        "source": {
            "type": "package",
            "target": "@acme/plugin",
            "version": "1.0.0",
            "outdated": outdated
        },
        "features": { "server": true },
        "state": { "status": "active" }
    });
    let target = |scope: &str, path: String| {
        let mut obj = json!({ "scope": scope, "path": path, "exists": true });
        if let Some(r) = rev {
            obj["expectedRevision"] = json!(r);
        }
        obj
    };
    let mut src = json!({
        "scope": "global",
        "path": "/home/u/.config/opencode/opencode.json",
        "target": "@acme/plugin",
        "entryIndex": 0,
        "hasOptions": false,
        "pluginId": "acme-plugin"
    });
    if let Some(r) = rev {
        src["expectedRevision"] = json!(r);
    }
    json!({
        "location": { "directory": dir },
        "targets": [
            target("global", "/home/u/.config/opencode/opencode.json".into()),
            target("project", format!("{dir}/opencode.json"))
        ],
        "runtime": [runtime_entry],
        "configured": { "rules": [], "sources": [src] },
        "controls": [
            {
                "id": "acme-plugin",
                "builtin": false,
                "orphan": false,
                "effective": "enabled",
                "global": "enabled",
                "project": if project_enabled { "enabled" } else { "default" },
                "runtime": runtime_entry
            }
        ]
    })
}

fn node<'a>(tree: &'a Value, key: &str) -> Option<&'a Value> {
    if tree["key"] == key {
        return Some(tree);
    }
    tree["children"]
        .as_array()?
        .iter()
        .find_map(|child| node(child, key))
}

#[test]
fn integrations_keep_the_display_across_reentry_and_reconcile_once() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.session_directory = Some("/repo".into());
        let attestation = {
            let backend = backend.clone();
            tokio::spawn(async move { backend.attest_server().await })
        };
        let meta = http.accept().await;
        assert!(meta.header.starts_with("GET /api/meta "));
        meta.reply(
            200,
            json!({"serverId":"fixture","apiContract":1,"capabilities":["integrations"]}),
        )
        .await;
        attestation.await.unwrap().unwrap();

        let mut s = init_folded();
        s.status_services.plugins.expanded = true;
        s.status_services.bind(&backend);
        s.status_services.online(true);
        s.status_services.show(true);
        poll_at(&mut s, 1.0);
        let controls = || sample_controls_snapshot("/repo", true, false, Some(REV_A));
        let catalog = || {
            json!({
                "location":{"directory":"/repo"}, "catalog":{"state":"fresh","fetchedAt":"2026-11-30T12:00:00Z"},
                "ambiguousSources":[],
                "integrations":[{
                    "id":"acme", "displayName":"Acme", "family":"api", "app":{"name":"Acme"},
                    "catalogStatus":"stable", "configured":true, "plugin":{"declared":true,"runtime":"loaded","runtimeId":"acme-plugin"},
                    "state":"ok", "status":{"version":"1.0.0"}
                }]
            })
        };
        let request = http.accept().await;
        assert!(request.header.contains("/plugin-controls?"));
        request.reply(200, controls()).await;
        poll_until(&mut s, 1.0, |s| {
            s.status_services.plugins.snapshot.is_some()
        });
        let request = http.accept().await;
        assert!(request.header.contains("/integrations?"));
        assert!(
            request
                .header
                .to_ascii_lowercase()
                .contains("prefer: codenomad-cached-catalog")
        );
        request.reply(200, catalog()).await;
        poll_until(&mut s, 1.0, |s| {
            s.status_services.plugins.integrations.is_some()
                && s.status_services.plugins.snapshot.is_some()
        });
        http.quiet().await;
        let changed_at = "2026-11-30T12:01:00Z";
        s.status_services
            .event(&WorkspaceEvent::IntegrationCatalogChanged {
                fetched_at: changed_at.into(),
            });
        poll_at(&mut s, 1.0);
        let request = http.accept().await;
        assert!(request.header.contains("/integrations?"));
        assert_eq!(
            s.status_services
                .plugins
                .integrations
                .as_ref()
                .unwrap()
                .integrations[0]
                .display_name,
            "Acme"
        );
        let mut refreshed = catalog();
        refreshed["catalog"]["fetchedAt"] = json!(changed_at);
        refreshed["integrations"][0]["displayName"] = json!("Acme from refreshed catalogue");
        request.reply(200, refreshed).await;
        poll_until(&mut s, 1.0, |s| {
            s.status_services
                .plugins
                .integrations
                .as_ref()
                .unwrap()
                .integrations[0]
                .display_name
                == "Acme from refreshed catalogue"
        });

        s.status_services.show(false);
        backend.session = "ses_other".into();
        s.status_services.switch_session(&backend);
        s.status_services
            .event(&WorkspaceEvent::IntegrationsChanged {
                workspace_id: "owned".into(),
                session_id: Some(backend.session.clone()),
                directory: Some("/repo".into()),
            });
        s.status_services
            .event(&WorkspaceEvent::IntegrationsChanged {
                workspace_id: "owned".into(),
                session_id: None,
                directory: Some("/repo/other-checkout".into()),
            });
        s.status_services.show(true);
        poll_at(&mut s, 2.0);
        let request = http.accept().await;
        assert!(request.header.contains("/plugin-controls?"));
        request.reply(200, controls()).await;
        poll_until(&mut s, 2.0, |s| !s.status_services.plugins.reading());
        http.quiet().await;
        s.status_services.online(true);
        poll_at(&mut s, 2.0);
        let request = http.accept().await;
        assert!(request.header.contains("/integrations?"));
        let mut reattached = catalog();
        reattached["integrations"][0]["displayName"] = json!("Acme after handoff");
        reattached["catalog"]["fetchedAt"] = json!(changed_at);
        request.reply(200, reattached).await;
        poll_until(&mut s, 2.0, |s| {
            s.status_services
                .plugins
                .integrations
                .as_ref()
                .unwrap()
                .integrations[0]
                .display_name
                == "Acme after handoff"
        });

        // A hidden integration event marks the display stale without starting a request.
        s.status_services.show(false);
        s.status_services
            .event(&WorkspaceEvent::IntegrationsChanged {
                workspace_id: "owned".into(),
                session_id: None,
                directory: Some("/repo".into()),
            });
        poll_at(&mut s, 2.5);
        http.quiet().await;
        s.status_services.show(true);
        poll_at(&mut s, 3.0);
        let request = http.accept().await;
        assert!(request.header.contains("/plugin-controls?"));
        request.reply(200, controls()).await;
        poll_until(&mut s, 3.0, |s| !s.status_services.plugins.reading());
        let request = http.accept().await;
        assert!(request.header.contains("/integrations?"));
        assert_eq!(
            s.status_services
                .plugins
                .integrations
                .as_ref()
                .unwrap()
                .integrations[0]
                .display_name,
            "Acme after handoff"
        );
        request.reply(500, json!({})).await;

        // A completed, revisioned activation ACK also refreshes integrations without SSE.
        s.status_services.plugins.toggle_activation(
            "acme-plugin".into(),
            Scope::Project,
            false,
            false,
            &s.wake,
        );
        let patch = http.accept().await;
        assert!(
            patch
                .header
                .starts_with("PATCH /api/workspaces/owned/plugin-controls")
        );
        patch
            .reply(
                200,
                json!({
                    "snapshot":sample_controls_snapshot("/repo", false, false, Some(REV_B)),
                    "changed":true,
                    "reloadPending":false
                }),
            )
            .await;
        poll_until(&mut s, 4.0, |s| !s.status_services.plugins.write_active);
        let request = http.accept().await;
        assert!(request.header.contains("/integrations?"));
        let mut after_patch = catalog();
        after_patch["integrations"][0]["displayName"] = json!("Acme after PATCH");
        request.reply(200, after_patch).await;
        poll_until(&mut s, 4.0, |s| {
            s.status_services
                .plugins
                .integrations
                .as_ref()
                .unwrap()
                .integrations[0]
                .display_name
                == "Acme after PATCH"
        });
        let settled = super::barrier::settled_id(&super::barrier::Kind::Plugins, &backend.base);
        let source_write = super::barrier::try_begin(
            super::barrier::Kind::Plugins,
            &backend.base,
            settled,
            super::barrier::next_observer(),
            s.wake.clone(),
        )
        .unwrap();
        source_write.finish(Ok(()));
        poll_at(&mut s, 4.5);
        let request = http.accept().await;
        assert!(request.header.contains("/plugin-controls?"));
        request
            .reply(
                200,
                sample_controls_snapshot("/repo", false, false, Some(REV_A)),
            )
            .await;
        poll_until(&mut s, 4.5, |s| !s.status_services.plugins.reading());
        let request = http.accept().await;
        assert!(request.header.contains("/integrations?"));
        let mut catalog_new = catalog();
        catalog_new["integrations"][0]["displayName"] = json!("Acme updated");
        request.reply(200, catalog_new).await;
        poll_until(&mut s, 4.5, |s| {
            s.status_services
                .plugins
                .integrations
                .as_ref()
                .unwrap()
                .integrations[0]
                .display_name
                == "Acme updated"
        });
        http.quiet().await;

        // A deferred read must never occupy a shared slot after closing the panel.
        s.reads = crate::platform::reads::Reads::with_shared_limit(1);
        let (_cancel, alive) = codenomad_client::bounded(1);
        let permit = s.reads.background(&alive).await.unwrap();
        s.status_services
            .event(&WorkspaceEvent::IntegrationsChanged {
                workspace_id: "owned".into(),
                session_id: None,
                directory: Some("/repo".into()),
            });
        poll_at(&mut s, 5.0);
        s.status_services.show(false);
        drop(permit);
        http.quiet().await;

        let settled = super::barrier::settled_id(&super::barrier::Kind::Plugins, &backend.base);
        super::barrier::try_begin(
            super::barrier::Kind::Plugins,
            &backend.base,
            settled,
            super::barrier::next_observer(),
            s.wake.clone(),
        )
        .unwrap()
        .finish(Ok(()));
        s.status_services.show(true);
        poll_at(&mut s, 5.5);
        let request = http.accept().await;
        assert!(request.header.contains("/plugin-controls?"));
        request.reply(503, json!({})).await;
        poll_until(&mut s, 5.5, |s| {
            !s.status_services.plugins.reading() && s.status_services.plugins.write_unconfirmed
        });
        http.quiet().await;
        assert_eq!(
            s.status_services
                .plugins
                .integrations
                .as_ref()
                .unwrap()
                .integrations[0]
                .display_name,
            "Acme updated"
        );
    });
}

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

#[test]
fn plugins_consent_guard_install_cycle_uncertain_add_and_patch_revision_refresh() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.session_directory = Some("/repo/a".into());

        let mut s = init_folded();
        s.status_services.bind(&backend);
        s.status_services.online(true);
        s.status_services.show(true);
        s.status_services.plugins.expanded = true;
        s.status_services.plugins.invalidate(None);
        assert!(poll_at(&mut s, 10.0));
        http.accept()
            .await
            .reply(
                200,
                sample_controls_snapshot("/repo/a", false, false, Some(REV_A)),
            )
            .await;
        poll_until(&mut s, 10.0, |s| {
            s.status_services.plugins.snapshot.is_some()
        });

        // PATCH returns snapshot without expectedRevision on existing target -> schedules passive GET.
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
        assert!(req.body.get("expectedRevision").is_none());
        req.reply(
            200,
            json!({
                "snapshot": sample_controls_snapshot("/repo/a", true, false, None),
                "changed": true,
                "reloadPending": true
            }),
        )
        .await;
        poll_until(&mut s, 10.0, |s| {
            !s.status_services.plugins.write_active
                && s.status_services.plugins.reading()
                && s.status_services
                    .plugins
                    .snapshot
                    .as_ref()
                    .is_some_and(|snap| snap.controls[0].project == ScopeRuleState::Enabled)
        });
        http.accept()
            .await
            .reply(
                200,
                sample_controls_snapshot("/repo/a", true, false, Some(REV_A)),
            )
            .await;
        poll_until(&mut s, 10.0, |s| !s.status_services.plugins.reading());

        // Uncertain add failure (503) locks writes until reconciliation GET completes.
        s.status_services.plugins.open_add();
        s.status_services.plugins.add_spec = rune::TextEdit::new("@acme/new@1.0.0");
        s.status_services.plugins.submit_add(&s.wake);
        http.accept()
            .await
            .reply(503, json!({ "error": "upstream timeout" }))
            .await;
        poll_until(&mut s, 10.0, |s| {
            !s.status_services.plugins.write_active
                && s.status_services.plugins.write_unconfirmed
                && s.status_services.plugins.reading()
        });
        http.accept()
            .await
            .reply(
                200,
                sample_controls_snapshot("/repo/a", true, false, Some(REV_A)),
            )
            .await;
        poll_until(&mut s, 10.0, |s| {
            !s.status_services.plugins.write_unconfirmed && !s.status_services.plugins.reading()
        });

        // Add succeeds -> enters 120s Installing pending cycle, then Not confirmed after 120s.
        s.status_services.plugins.submit_add(&s.wake);
        http.accept()
            .await
            .reply(
                200,
                json!({ "scope": "global", "spec": "@acme/new@1.0.0", "reloadPending": true }),
            )
            .await;
        poll_until(&mut s, 10.0, |s| {
            !s.status_services.plugins.add_open && s.status_services.plugins.reading()
        });
        http.accept()
            .await
            .reply(
                200,
                sample_controls_snapshot("/repo/a", true, false, Some(REV_B)),
            )
            .await;
        poll_until(&mut s, 10.0, |s| {
            !s.status_services.plugins.reading() && !s.status_services.plugins.write_unconfirmed
        });
        assert!(
            s.status_services
                .plugins
                .is_install_pending("/repo/a", "@acme/new@1.0.0")
        );
        // Timer crossing 120s MUST signal changed=true at rest and update the rendered a11y label.
        assert!(poll_at(&mut s, 131.0));
        assert!(
            !s.status_services
                .plugins
                .is_install_pending("/repo/a", "@acme/new@1.0.0")
        );

        // Remove consent guard: blocked before 0.6s, signals changed=true at +0.6s, revoked by show(false).
        let removal = s
            .status_services
            .plugins
            .snapshot
            .as_ref()
            .unwrap()
            .removable_for_target("@acme/plugin")[0]
            .clone();
        let mut tx = Tx::default();
        s.status_services.plugins.request_remove_confirm(
            removal.clone(),
            "plugin-remove-global-@acme/plugin".into(),
            &mut tx,
        );
        assert!(s.status_services.plugins.confirm_remove.is_some());
        assert!(!s.status_services.plugins.remove_ready());
        s.status_services.plugins.confirm_and_remove(&s.wake);
        http.quiet().await;

        // Revoked on tab hide / show(false).
        s.status_services.show(false);
        assert!(s.status_services.plugins.confirm_remove.is_none());
        s.status_services.show(true);
        let _ = poll_at(&mut s, 132.0);
        http.accept()
            .await
            .reply(
                200,
                sample_controls_snapshot("/repo/a", true, false, Some(REV_B)),
            )
            .await;
        poll_until(&mut s, 132.0, |s| !s.status_services.plugins.reading());

        // Re-open, wait 0.7s -> poll returns changed=true and DELETE proceeds with expectedRevision.
        s.status_services.plugins.request_remove_confirm(
            removal,
            "plugin-remove-global-@acme/plugin".into(),
            &mut tx,
        );
        assert!(poll_at(&mut s, 132.7));
        assert!(s.status_services.plugins.remove_ready());
        s.status_services.plugins.confirm_and_remove(&s.wake);
        let req = http.accept().await;
        assert!(
            req.header
                .starts_with("DELETE /api/workspaces/owned/plugin-sources")
        );
        assert_eq!(req.body["expectedRevision"], REV_B);
        assert_eq!(req.body["target"], "@acme/plugin");
        assert_eq!(req.body["entryIndex"], 0);
        req.reply(409, json!({ "code": "stale", "error": "changed" }))
            .await;
        poll_until(&mut s, 132.7, |s| {
            !s.status_services.plugins.write_active
                && s.status_services.plugins.feedback_error.is_some()
                && s.status_services.plugins.reading()
        });
        http.accept()
            .await
            .reply(
                200,
                sample_controls_snapshot("/repo/a", true, false, Some(REV_B)),
            )
            .await;
        poll_until(&mut s, 132.7, |s| !s.status_services.plugins.reading());

        // SessionMoved revokes write authority and clears add draft + confirm_remove.
        s.status_services.plugins.open_add();
        s.status_services.plugins.add_spec = rune::TextEdit::new("@acme/draft");
        s.status_services.location_moved();
        assert!(s.status_services.plugins.write_unconfirmed);
        assert!(!s.status_services.plugins.add_open);
        assert!(s.status_services.plugins.add_spec.text.is_empty());
        let _ = poll_at(&mut s, 133.0);
        http.quiet().await;
    });
}

#[test]
fn plugins_package_actions_and_fallback_vs_domain_404() {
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
                sample_controls_snapshot("/repo", false, true, Some(REV_A)),
            )
            .await;
        poll_until(&mut s, 1.0, |s| {
            s.status_services.plugins.snapshot.is_some()
        });

        s.status_services
            .plugins
            .run_package("@acme/plugin".into(), false, &s.wake);
        let req = http.accept().await;
        assert!(
            req.header.starts_with(
                "POST /workspaces/owned/instance/api/plugin/check?location%5Bdirectory%5D=%2Frepo"
            ),
            "{}",
            req.header
        );
        assert_eq!(req.body["target"], "@acme/plugin");
        req.reply(200, json!({ "outdated": true })).await;
        poll_until(&mut s, 1.0, |s| {
            !s.status_services.plugins.package_busy("@acme/plugin")
                && s.status_services.plugins.reading()
        });
        http.accept()
            .await
            .reply(
                200,
                sample_controls_snapshot("/repo", false, true, Some(REV_A)),
            )
            .await;
        poll_until(&mut s, 1.0, |s| !s.status_services.plugins.reading());

        s.status_services
            .plugins
            .run_package("@acme/plugin".into(), true, &s.wake);
        let req = http.accept().await;
        assert!(
            req.header.starts_with(
                "POST /workspaces/owned/instance/api/plugin/update?location%5Bdirectory%5D=%2Frepo"
            ),
            "{}",
            req.header
        );
        assert_eq!(req.body["targets"], json!(["@acme/plugin"]));
        req.reply(204, json!(null)).await;
        poll_until(&mut s, 1.0, |s| {
            !s.status_services.plugins.package_busy("@acme/plugin")
                && s.status_services.plugins.reading()
        });
        http.accept()
            .await
            .reply(
                200,
                sample_controls_snapshot("/repo", false, false, Some(REV_A)),
            )
            .await;
        poll_until(&mut s, 1.0, |s| !s.status_services.plugins.reading());

        // Remote policy 404 {"error":"Not found"} falls back to read-only inventory.
        s.status_services.plugins.invalidate(None);
        assert!(poll_at(&mut s, 1.0));
        http.accept()
            .await
            .reply(404, json!({ "error": "Not found" }))
            .await;
        let fallback = http.accept().await;
        assert!(
            fallback.header.starts_with(
                "GET /workspaces/owned/instance/api/plugin?location%5Bdirectory%5D=%2Frepo"
            ),
            "{}",
            fallback.header
        );
        fallback
            .reply(
                200,
                json!({
                    "location": { "directory": "/repo" },
                    "data": [{
                        "key": "ro-plug",
                        "id": "ro-plug",
                        "source": { "type": "builtin", "target": "ro-plug" },
                        "features": { "server": true },
                        "state": { "status": "active" }
                    }]
                }),
            )
            .await;
        poll_until(&mut s, 1.0, |s| {
            s.status_services
                .plugins
                .snapshot
                .as_ref()
                .is_some_and(|snap| {
                    !snap.controls_available && snap.runtime[0].id.as_deref() == Some("ro-plug")
                })
        });

        // Domain 404 fails instead of falling back.
        s.status_services.plugins.invalidate(None);
        assert!(poll_at(&mut s, 1.0));
        http.accept()
            .await
            .reply(404, json!({ "error": "Workspace not found" }))
            .await;
        poll_until(&mut s, 1.0, |s| s.status_services.plugins.failed);
        http.quiet().await;
    });
}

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
fn timer_transitions_update_a11y_at_rest_and_escape_restores_focus() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.session_directory = Some("/repo/a".into());

        let mut s = init_folded();
        s.status_services.bind(&backend);
        s.status_services.online(true);
        s.status_services.show(true);
        s.status_services.plugins.expanded = true;
        assert!(poll_at(&mut s, 10.0));
        http.accept()
            .await
            .reply(
                200,
                sample_controls_snapshot("/repo/a", false, false, Some(REV_A)),
            )
            .await;
        poll_until(&mut s, 10.0, |s| {
            s.status_services.plugins.snapshot.is_some()
        });

        // Add source -> enters 120s Installing state.
        s.status_services.plugins.open_add();
        s.status_services.plugins.add_spec = rune::TextEdit::new("@acme/pending@1.0.0");
        s.status_services.plugins.submit_add(&s.wake);
        http.accept()
            .await
            .reply(
                200,
                json!({ "scope": "global", "spec": "@acme/pending@1.0.0", "reloadPending": true }),
            )
            .await;
        poll_until(&mut s, 10.0, |s| s.status_services.plugins.reading());
        let mut with_pending = sample_controls_snapshot("/repo/a", false, false, Some(REV_A));
        with_pending["configured"]["sources"]
            .as_array_mut()
            .unwrap()
            .push(json!({
                "target": "@acme/pending@1.0.0",
                "scope": "global",
                "path": "/home/opencode.jsonc",
                "entryIndex": 1,
                "expectedRevision": REV_A
            }));
        http.accept().await.reply(200, with_pending).await;
        poll_until(&mut s, 10.0, |s| {
            !s.status_services.plugins.reading() && !s.status_services.plugins.write_unconfirmed
        });

        layout::with_source_palette(|| {
            let mut rt = Runtime::new(
                s,
                |s, cx| {
                    layout::render(cx, |_| {
                        let (content, overlays) =
                            status_panel::collect_overlays(&Default::default(), || {
                                col()
                                    .full_width()
                                    .full_height()
                                    .scroll(rune::ScrollSpec {
                                        stick_bottom: false,
                                    })
                                    .children(view(s))
                                    .child(rune::el().full_height())
                            });
                        layout::with_overlays(content, overlays)
                    })
                },
                (360.0, 620.0),
                Env::new(false, 1.0),
            );
            rt.frame(10.0);
            let is_focused = |rt: &Runtime<State>, key: &str| {
                rt.elements()
                    .iter()
                    .any(|e| e.focused && e.key.as_deref() == Some(key))
            };
            let before_modal = rt.accessibility_json();
            let installing = t("instanceServiceStatus.plugins.sources.pendingLabel");
            assert!(
                before_modal.to_string().contains(installing),
                "{before_modal}"
            );

            // A plugin menu is separately announced, closes on Escape, and returns focus.
            let trigger = "plugin-actions-ctrl:acme-plugin";
            let menu = "plugin-menu-ctrl:acme-plugin-menu";
            let key = |key| rune::KeyEvent {
                key,
                mods: rune::Mods::default(),
            };
            rt.update(|_, tx| tx.focus(trigger, true));
            rt.frame(10.0);
            rt.key(key(rune::Key::Down));
            rt.frame(10.0);
            let tree = rt.accessibility_json();
            let popup = node(&tree, menu).expect("open plugin actions");
            assert_eq!(
                popup["name"],
                t("instanceServiceStatus.plugins.sources.actions").replace("{name}", "acme-plugin")
            );
            assert_eq!(popup["role"], "menu");
            assert!(is_focused(&rt, "plugin-pkg-@acme/plugin"));
            rt.key(key(rune::Key::Escape));
            rt.frame(10.0);
            assert!(node(&rt.accessibility_json(), menu).is_none());
            assert!(is_focused(&rt, trigger));

            rt.key(key(rune::Key::Up));
            rt.frame(10.0);
            assert!(is_focused(&rt, "plugin-src-refresh-ctrl:acme-plugin"));
            rt.pointer_down(2.0, 2.0);
            rt.pointer_up(2.0, 2.0);
            rt.frame(10.0);
            assert!(node(&rt.accessibility_json(), menu).is_none());

            // Open row overflow menu, then open confirmation from the Remove item via keyboard Enter.
            rt.update(|_, tx| tx.focus("plugin-actions-ctrl:acme-plugin", true));
            rt.frame(10.0);
            rt.key(rune::KeyEvent {
                key: rune::Key::Enter,
                mods: rune::Mods::default(),
            });
            rt.frame(10.0);
            rt.key(key(rune::Key::Down));
            rt.frame(10.0);
            assert!(is_focused(&rt, "plugin-remove-global-@acme/plugin"));
            rt.key(rune::KeyEvent {
                key: rune::Key::Enter,
                mods: rune::Mods::default(),
            });
            rt.frame(10.0);
            rt.frame(10.0);
            assert!(is_focused(&rt, "plugins-remove-cancel"));
            let is_disabled = |el: &Value| {
                el["states"]
                    .as_array()
                    .is_some_and(|states| states.iter().any(|s| s == "disabled"))
            };
            let before = rt.accessibility_json();
            let confirm_before = node(&before, "plugins-remove-confirm").expect("confirm button");
            assert!(is_disabled(confirm_before), "{before}");

            // Before 0.6s: poll returns false (no unnecessary redraw) and schedules wakeup.
            assert!(!poll_at(&mut rt.state, 10.3));
            // At +0.6s with NO user input: poll reports changed=true and confirm button enables in a11y.
            assert!(poll_at(&mut rt.state, 10.65));
            rt.update(|_, _| {});
            rt.frame(10.65);
            let ready = rt.accessibility_json();
            let confirm_ready = node(&ready, "plugins-remove-confirm").expect("confirm button");
            assert!(!is_disabled(confirm_ready), "{ready}");
            // Subsequent idle poll before expiry does not spin.
            assert!(!poll_at(&mut rt.state, 10.7));

            // Real Escape key closes confirmation and restores keyboard focus to the overflow trigger.
            rt.key(rune::KeyEvent {
                key: rune::Key::Escape,
                mods: rune::Mods::default(),
            });
            rt.frame(10.7);
            rt.frame(10.7);
            assert!(node(&rt.accessibility_json(), "plugins-remove-dialog").is_none());
            assert!(is_focused(&rt, "plugin-actions-ctrl:acme-plugin"));

            // At +121s with NO user input: poll reports changed=true and Installing becomes Not confirmed.
            assert!(poll_at(&mut rt.state, 131.0));
            rt.update(|_, _| {});
            rt.frame(131.0);
            let expired = rt.accessibility_json();
            let unconfirmed = t("instanceServiceStatus.plugins.sources.unconfirmedLabel");
            assert!(expired.to_string().contains(unconfirmed), "{expired}");
            let source = "src:@acme/pending@1.0.0";
            let source_trigger = format!("plugin-actions-{source}");
            rt.update(|_, tx| tx.focus(&source_trigger, true));
            rt.frame(131.0);
            rt.key(key(rune::Key::Enter));
            rt.frame(131.0);
            let expired_menu = rt.accessibility_json();
            assert!(
                node(&expired_menu, "plugin-src-refresh-src:@acme/pending@1.0.0").is_some(),
                "{expired_menu}"
            );
            let row = |rt: &Runtime<State>| rt.presented("plugin-row-acme-plugin").unwrap().0[1];
            let before = row(&rt);
            rt.wheel(2.0, 80.0, -45.0);
            rt.frame(131.25);
            rt.frame(131.4);
            assert!(
                node(
                    &rt.accessibility_json(),
                    &format!("plugin-menu-{source}-menu")
                )
                .is_none()
            );
            assert!(row(&rt) < before, "the first wheel moves the Status list");
            assert!(!poll_at(&mut rt.state, 131.5));
        });
    });
}

#[test]
fn managed_reload_pending_detached_native_status_and_multitab_package_fence() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.session_directory = Some("/repo/m".into());

        let managed_snap = |disabled: bool, active: bool| {
            json!({
                "location": { "directory": "/repo/m" },
                "runtime": [{
                    "key": "acme-plugin",
                    "id": "acme-plugin",
                    "source": { "type": "package", "target": "@acme/plugin", "version": "1.0.0", "outdated": true },
                    "features": { "server": true },
                    "state": { "status": "active" }
                }],
                "configured": { "rules": [], "sources": [] },
                "controls": [
                    {
                        "id": "codenomad.memory",
                        "managedBy": "codenomad",
                        "builtin": false,
                        "effective": if disabled { "disabled" } else { "enabled" },
                        "global": "default",
                        "project": if disabled { "disabled" } else { "enabled" },
                        "controllingRule": { "selector": "codenomad.memory", "enabled": !disabled, "scope": "project", "path": "/repo/m/opencode.jsonc" },
                        "runtime": if active {
                            json!({
                                "key": "mem",
                                "id": "codenomad.memory",
                                "managedBy": "codenomad",
                                "source": { "type": "local", "path": "/opt/mem.js" },
                                "features": { "server": true },
                                "state": { "status": "active" }
                            })
                        } else {
                            json!(null)
                        }
                    },
                    {
                        "id": "acme-plugin",
                        "builtin": false,
                        "effective": "enabled",
                        "global": "default",
                        "project": "default",
                        "runtime": {
                            "key": "acme-plugin",
                            "id": "acme-plugin",
                            "source": { "type": "package", "target": "@acme/plugin", "version": "1.0.0", "outdated": true },
                            "features": { "server": true },
                            "state": { "status": "active" }
                        }
                    }
                ],
                "targets": [
                    { "scope": "global", "path": "/home/opencode.jsonc", "exists": true, "expectedRevision": REV_A },
                    { "scope": "project", "path": "/repo/m/opencode.jsonc", "exists": true, "expectedRevision": REV_A }
                ]
            })
        };

        let mut tab_a = init_folded();
        let mut tab_b = init_folded();
        for tab in [&mut tab_a, &mut tab_b] {
            tab.status_services.bind(&backend);
            tab.status_services.online(true);
            tab.status_services.show(true);
            tab.status_services.plugins.expanded = true;
            assert!(poll_at(tab, 1.0));
            http.accept()
                .await
                .reply(200, managed_snap(true, true))
                .await;
            poll_until(tab, 1.0, |s| s.status_services.plugins.snapshot.is_some());
        }

        // Re-enable managed plugin: PATCH returns reloadPending=true with stale active runtime -> stays in attention!
        tab_a.status_services.plugins.toggle_activation(
            "codenomad.memory".into(),
            Scope::Project,
            true,
            true,
            &tab_a.wake,
        );
        let req = http.accept().await;
        assert_eq!(req.body["managedBy"], "codenomad");
        req.reply(
            200,
            json!({
                "snapshot": managed_snap(false, true),
                "changed": true,
                "reloadPending": true
            }),
        )
        .await;
        poll_until(&mut tab_a, 1.0, |s| !s.status_services.plugins.write_active);
        assert!(
            tab_a
                .status_services
                .plugins
                .runtime_unconfirmed
                .contains("codenomad.memory")
        );
        assert_eq!(
            tab_a
                .status_services
                .plugins
                .snapshot
                .as_ref()
                .unwrap()
                .system_attention_entries(&tab_a.status_services.plugins.runtime_unconfirmed)
                .len(),
            1
        );

        // Subsequent fresh GET confirms runtime -> clears runtime_unconfirmed.
        tab_a.status_services.plugins.invalidate(None);
        assert!(poll_at(&mut tab_a, 2.0));
        http.accept()
            .await
            .reply(200, managed_snap(false, true))
            .await;
        poll_until(&mut tab_a, 2.0, |s| !s.status_services.plugins.reading());
        assert!(tab_a.status_services.plugins.runtime_unconfirmed.is_empty());

        // Tab A updates @acme/plugin -> Tab B's stale snapshot CANNOT fire Update before reconciling!
        tab_a
            .status_services
            .plugins
            .run_package("@acme/plugin".into(), true, &tab_a.wake);
        http.accept().await.reply(204, json!(null)).await;
        poll_until(&mut tab_a, 2.0, |s| {
            !s.status_services.plugins.package_busy("@acme/plugin")
                && s.status_services.plugins.reading()
        });
        http.accept()
            .await
            .reply(200, managed_snap(false, true))
            .await;
        poll_until(&mut tab_a, 2.0, |s| !s.status_services.plugins.reading());

        tab_b
            .status_services
            .plugins
            .run_package("@acme/plugin".into(), true, &tab_b.wake);
        http.quiet().await;

        // Detached NativeStreamStatus disconnect revokes consent and locks writes; reconnect requires GET.
        let mut tx = Tx::default();
        tab_a.status_services.plugins.request_remove_confirm(
            codenomad_client::plugins::RemovalTarget {
                scope: Scope::Global,
                target: "@acme/plugin".into(),
                path: None,
                entry_index: Some(0),
                expected_revision: REV_A.into(),
            },
            "plugin-remove-global-@acme/plugin".into(),
            &mut tx,
        );
        assert!(tab_a.status_services.plugins.confirm_remove.is_some());
        tab_a
            .status_services
            .event(&WorkspaceEvent::NativeStreamStatus {
                workspace_id: "owned".into(),
                connected: false,
            });
        assert!(tab_a.status_services.plugins.confirm_remove.is_none());
        assert!(tab_a.status_services.plugins.write_unconfirmed);
        tab_a
            .status_services
            .event(&WorkspaceEvent::NativeStreamStatus {
                workspace_id: "owned".into(),
                connected: true,
            });
        assert!(tab_a.status_services.plugins.write_unconfirmed);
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

#[test]
fn unseen_acknowledged_install_stays_visible_past_120s_until_loaded_or_removed() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.session_directory = Some("/repo/a".into());

        let mut s = init_folded();
        s.status_services.bind(&backend);
        s.status_services.online(true);
        s.status_services.show(true);
        s.status_services.plugins.expanded = true;
        assert!(poll_at(&mut s, 10.0));
        http.accept()
            .await
            .reply(
                200,
                sample_controls_snapshot("/repo/a", false, false, Some(REV_A)),
            )
            .await;
        poll_until(&mut s, 10.0, |s| {
            s.status_services.plugins.snapshot.is_some()
        });

        // POST /plugin-sources succeeds, then reconciliation GET fails (never saw configured_sources).
        s.status_services.plugins.open_add();
        s.status_services.plugins.add_spec = rune::TextEdit::new("@acme/slow@1.0.0");
        s.status_services.plugins.submit_add(&s.wake);
        http.accept()
            .await
            .reply(
                200,
                json!({ "scope": "global", "spec": "@acme/slow@1.0.0", "reloadPending": true }),
            )
            .await;
        poll_until(&mut s, 10.0, |s| s.status_services.plugins.reading());
        http.accept()
            .await
            .reply(500, json!({ "error": "temporary" }))
            .await;
        poll_until(&mut s, 10.0, |s| {
            !s.status_services.plugins.reading() && s.status_services.plugins.failed
        });

        // Crossing 120s MUST keep the unseen install visible as Not confirmed + Refresh.
        assert!(poll_at(&mut s, 131.0));
        let snap = s.status_services.plugins.snapshot.as_ref().unwrap();
        assert_eq!(
            s.status_services.plugins.pending_specs_for(snap),
            vec!["@acme/slow@1.0.0"]
        );
        assert!(
            !s.status_services
                .plugins
                .is_install_pending("/repo/a", "@acme/slow@1.0.0")
        );

        // Once seen in configured_sources, a subsequent GET omitting it prunes it.
        s.status_services.plugins.request_refresh();
        assert!(poll_at(&mut s, 132.0));
        let mut with_slow = sample_controls_snapshot("/repo/a", false, false, Some(REV_A));
        with_slow["configured"]["sources"]
            .as_array_mut()
            .unwrap()
            .push(json!({
                "target": "@acme/slow@1.0.0",
                "scope": "global",
                "path": "/home/opencode.jsonc",
                "entryIndex": 1,
                "expectedRevision": REV_A
            }));
        http.accept().await.reply(200, with_slow).await;
        poll_until(&mut s, 132.0, |s| !s.status_services.plugins.reading());
        let snap = s.status_services.plugins.snapshot.as_ref().unwrap();
        assert_eq!(
            s.status_services.plugins.pending_specs_for(snap),
            vec!["@acme/slow@1.0.0"]
        );

        s.status_services.plugins.request_refresh();
        assert!(poll_at(&mut s, 133.0));
        http.accept()
            .await
            .reply(
                200,
                sample_controls_snapshot("/repo/a", false, false, Some(REV_B)),
            )
            .await;
        poll_until(&mut s, 133.0, |s| !s.status_services.plugins.reading());
        let snap = s.status_services.plugins.snapshot.as_ref().unwrap();
        assert!(s.status_services.plugins.pending_specs_for(snap).is_empty());
    });
}

#[test]
fn remove_confirm_modal_traps_focus_has_description_and_restores_focus_on_expiry() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.session_directory = Some("/repo/a".into());

        let mut s = init_folded();
        s.status_services.bind(&backend);
        s.status_services.online(true);
        s.status_services.show(true);
        s.status_services.plugins.expanded = true;
        assert!(poll_at(&mut s, 10.0));
        http.accept()
            .await
            .reply(
                200,
                sample_controls_snapshot("/repo/a", false, false, Some(REV_A)),
            )
            .await;
        poll_until(&mut s, 10.0, |s| {
            s.status_services.plugins.snapshot.is_some()
        });

        layout::with_source_palette(|| {
            let mut rt = Runtime::new(s, render, (360.0, 620.0), Env::new(false, 1.0));
            rt.frame(10.0);
            let is_focused = |rt: &Runtime<State>, key: &str| {
                rt.elements()
                    .iter()
                    .any(|e| e.focused && e.key.as_deref() == Some(key))
            };
            assert!(!super::super::shortcuts::modal_open(&rt.state));

            rt.update(|_, tx| tx.focus("plugin-actions-ctrl:acme-plugin", true));
            rt.frame(10.0);
            rt.key(rune::KeyEvent {
                key: rune::Key::Enter,
                mods: rune::Mods::default(),
            });
            rt.frame(10.0);
            rt.update(|_, tx| tx.focus("plugin-remove-global-@acme/plugin", true));
            rt.frame(10.0);
            rt.key(rune::KeyEvent {
                key: rune::Key::Enter,
                mods: rune::Mods::default(),
            });
            rt.frame(10.0);
            rt.frame(10.0);
            assert!(super::super::shortcuts::modal_open(&rt.state));
            assert!(is_focused(&rt, "plugins-remove-cancel"));

            // Accessible alertdialog carries the remove warning in its description.
            let tree = rt.accessibility_json();
            let dialog = node(&tree, "plugins-remove-dialog").expect("alertdialog");
            assert_eq!(dialog["role"], "alert-dialog");
            assert!(
                dialog["description"].as_str().is_some_and(
                    |d| d.contains(t("instanceServiceStatus.plugins.sources.removeWarning"))
                ),
                "{dialog}"
            );

            // Enable confirm button at +0.65s, then verify Tab and Shift+Tab trap focus inside the modal.
            assert!(poll_at(&mut rt.state, 10.65));
            rt.update(|_, _| {});
            rt.frame(10.65);

            rt.key(rune::KeyEvent {
                key: rune::Key::Tab,
                mods: rune::Mods::default(),
            });
            rt.frame(10.65);
            assert!(is_focused(&rt, "plugins-remove-confirm"));

            rt.key(rune::KeyEvent {
                key: rune::Key::Tab,
                mods: rune::Mods::default(),
            });
            rt.frame(10.65);
            assert!(is_focused(&rt, "plugins-remove-cancel"));

            rt.key(rune::KeyEvent {
                key: rune::Key::Tab,
                mods: rune::Mods {
                    shift: true,
                    ..rune::Mods::default()
                },
            });
            rt.frame(10.65);
            assert!(is_focused(&rt, "plugins-remove-confirm"));

            // Natural 120s expiry dismisses the dialog and restores focus to the overflow trigger.
            rt.update(|st, tx| {
                assert!(
                    st.status_services
                        .plugins
                        .poll(131.0, &st.reads, &st.wake, tx)
                );
            });
            rt.frame(131.0);
            rt.frame(131.0);
            assert!(!super::super::shortcuts::modal_open(&rt.state));
            assert!(node(&rt.accessibility_json(), "plugins-remove-dialog").is_none());
            assert!(is_focused(&rt, "plugin-actions-ctrl:acme-plugin"));
        });
    });
}

#[test]
fn expired_reconciled_pending_install_not_in_configured_sources_stops_rendering() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.session_directory = Some("/repo/a".into());

        let mut s = init_folded();
        s.status_services.bind(&backend);
        s.status_services.online(true);
        s.status_services.show(true);
        s.status_services.plugins.expanded = true;
        assert!(poll_at(&mut s, 10.0));
        http.accept()
            .await
            .reply(
                200,
                sample_controls_snapshot("/repo/a", false, false, Some(REV_A)),
            )
            .await;
        poll_until(&mut s, 10.0, |s| {
            s.status_services.plugins.snapshot.is_some()
        });

        // Add succeeds, then reconciliation GET succeeds WITHOUT the spec (e.g. removed elsewhere).
        s.status_services.plugins.open_add();
        s.status_services.plugins.add_spec = rune::TextEdit::new("@acme/removed-elsewhere@1.0.0");
        s.status_services.plugins.submit_add(&s.wake);
        http.accept()
            .await
            .reply(
                200,
                json!({ "scope": "global", "spec": "@acme/removed-elsewhere@1.0.0", "reloadPending": true }),
            )
            .await;
        poll_until(&mut s, 10.0, |s| s.status_services.plugins.reading());
        http.accept()
            .await
            .reply(
                200,
                sample_controls_snapshot("/repo/a", false, false, Some(REV_B)),
            )
            .await;
        poll_until(&mut s, 10.0, |s| {
            !s.status_services.plugins.reading() && !s.status_services.plugins.write_unconfirmed
        });

        // Inside the 120s pending window, the spec renders as Installing.
        let snap = s.status_services.plugins.snapshot.as_ref().unwrap();
        assert_eq!(
            s.status_services.plugins.pending_specs_for(snap),
            vec!["@acme/removed-elsewhere@1.0.0"]
        );
        assert!(
            s.status_services
                .plugins
                .is_install_pending("/repo/a", "@acme/removed-elsewhere@1.0.0")
        );

        // Once the 120s window closes, the unconfigured spec is pruned instead of lingering as Not confirmed.
        assert!(poll_at(&mut s, 131.0));
        let snap = s.status_services.plugins.snapshot.as_ref().unwrap();
        assert!(
            s.status_services.plugins.pending_specs_for(snap).is_empty(),
            "expired reconciled spec absent from configured_sources must stop rendering"
        );
        assert!(s.status_services.plugins.pending_installs.is_empty());
    });
}

#[test]
fn same_checkout_session_switch_skips_redundant_integrations_read_when_none_configured() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.session_directory = Some("/repo".into());
        let attestation = {
            let backend = backend.clone();
            tokio::spawn(async move { backend.attest_server().await })
        };
        http.accept()
            .await
            .reply(
                200,
                json!({"serverId":"fixture","apiContract":1,"capabilities":["integrations"]}),
            )
            .await;
        attestation.await.unwrap().unwrap();

        let mut s = init_folded();
        s.status_services.plugins.expanded = true;
        s.status_services.bind(&backend);
        s.status_services.online(true);
        s.status_services.show(true);
        poll_at(&mut s, 1.0);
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
        let req = http.accept().await;
        assert!(req.header.contains("/integrations?"));
        req.reply(
            200,
            json!({
                "location":{"directory":"/repo"},
                "catalog":{"state":"fresh","fetchedAt":"2026-11-30T12:00:00Z"},
                "ambiguousSources":[],
                "integrations":[{
                    "id":"acme", "displayName":"Acme", "family":"api", "app":{"name":"Acme"},
                    "catalogStatus":"stable", "configured":false, "plugin":{"declared":false},
                    "state":"absent"
                }]
            }),
        )
        .await;
        poll_until(&mut s, 1.0, |s| {
            s.status_services.plugins.integrations.is_some()
        });
        http.quiet().await;

        // Switching sessions in the same checkout with zero configured integrations must not re-read /integrations.
        backend.session = "ses_two".into();
        s.status_services.switch_session(&backend);
        s.status_services.online(true);
        poll_at(&mut s, 2.0);
        http.quiet().await;
    });
}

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

#[test]
fn failed_remove_preserves_pending_install_fences_move_and_ui_guards_stay_valid() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.session_directory = Some("/repo".into());

        let mut s = init_folded();
        s.status_services.plugins.expanded = true;
        s.status_services.bind(&backend);
        s.status_services.online(true);
        s.status_services.show(true);
        assert!(poll_at(&mut s, 1.0));

        // Initial snapshot with:
        // - two duplicate global declarations of "@acme/dup" (entryIndex 0 & 1)
        // - an unmatched local-path source "/tmp/local-plugin.ts"
        // - the default runtime package "@acme/plugin"
        let snap_body = || {
            let mut snap = sample_controls_snapshot("/repo", false, false, Some(REV_A));
            snap["configured"]["sources"] = json!([
                { "scope": "global", "target": "@acme/dup", "entryIndex": 0, "path": "/home/u/.config/opencode/opencode.json", "expectedRevision": REV_A },
                { "scope": "global", "target": "@acme/dup", "entryIndex": 1, "path": "/home/u/.config/opencode/opencode.json", "expectedRevision": REV_A },
                { "scope": "project", "target": "/tmp/local-plugin.ts", "entryIndex": 0, "path": "/repo/opencode.json", "expectedRevision": REV_A }
            ]);
            snap
        };
        http.accept().await.reply(200, snap_body()).await;
        poll_until(&mut s, 1.0, |s| {
            s.status_services.plugins.snapshot.is_some()
        });

        // 1. Add "@acme/dup" to pending_installs, then attempt removal that fails with 422 dependent-rule.
        //    pending_installs must be preserved on failed DELETE and feedback_error must surface dependentRule.
        s.status_services
            .plugins
            .pending_installs
            .push(super::plugins::PendingInstall {
                directory: "/repo".into(),
                scope: Scope::Global,
                spec: "@acme/dup".into(),
                started_at: 1.0,
                expired_notified: false,
                seen_in_snapshot: true,
                reconciled: true,
            });
        let removal = codenomad_client::plugins::RemovalTarget {
            scope: Scope::Global,
            target: "@acme/dup".into(),
            entry_index: Some(0),
            path: Some("/home/u/.config/opencode/opencode.json".into()),
            expected_revision: REV_A.into(),
        };
        let mut tx = Tx::default();
        s.status_services.plugins.request_remove_confirm(
            removal.clone(),
            "plugin-remove-global-@acme/dup".into(),
            &mut tx,
        );
        assert!(poll_at(&mut s, 1.7));
        let wake = s.wake.clone();
        s.status_services.plugins.confirm_and_remove(&wake);
        let req = http.accept().await;
        assert!(
            req.header
                .starts_with("DELETE /api/workspaces/owned/plugin-sources")
        );
        req.reply(
            422,
            json!({ "error": "Plugin source update refused", "code": "dependent-rule" }),
        )
        .await;
        poll_until(&mut s, 1.8, |s| {
            !s.status_services.plugins.write_active && s.status_services.plugins.reading()
        });
        assert!(
            s.status_services
                .plugins
                .pending_installs
                .iter()
                .any(|item| item.spec == "@acme/dup"),
            "failed DELETE must preserve pending_installs entry"
        );
        let expected_err = t("instanceServiceStatus.plugins.sources.errors.dependentRule")
            .replace("{name}", "@acme/dup")
            .replace("{scope}", t(Scope::Global.i18n_key()));
        assert_eq!(
            s.status_services.plugins.feedback_error.as_deref(),
            Some(expected_err.as_str()),
            "dependent-rule must surface localized dependentRule error"
        );
        // Complete post-error reconcile GET.
        http.accept().await.reply(200, snap_body()).await;
        poll_until(&mut s, 1.8, |s| {
            !s.status_services.plugins.reading() && !s.status_services.plugins.write_unconfirmed
        });

        // 2. Late failed DELETE and package action after location_moved() must not leak feedback_error.
        s.status_services.plugins.request_remove_confirm(
            removal.clone(),
            "plugin-remove-global-@acme/dup".into(),
            &mut tx,
        );
        assert!(poll_at(&mut s, 2.5));
        let wake = s.wake.clone();
        s.status_services.plugins.confirm_and_remove(&wake);
        let del_req = http.accept().await;
        assert!(
            del_req
                .header
                .starts_with("DELETE /api/workspaces/owned/plugin-sources")
        );

        s.status_services.plugins.location_moved();
        s.status_services.plugins.feedback_error = None;
        del_req.reply(503, json!({ "error": "unavailable" })).await;
        poll_until(&mut s, 2.6, |s| !s.status_services.plugins.write_active);
        assert!(
            s.status_services.plugins.feedback_error.is_none(),
            "stale failed DELETE after location move must not overwrite feedback_error"
        );

        // Reconnect and confirm snapshot so we can test package action move fence too.
        s.status_services.plugins.online(true);
        assert!(poll_at(&mut s, 3.0));
        let mut saw_snap = false;
        while !saw_snap {
            let req = http.accept().await;
            if req.header.contains("/api/session/") {
                req.reply(
                    200,
                    json!({ "data": { "id": "session", "location": { "directory": "/repo" } } }),
                )
                .await;
            } else {
                saw_snap = true;
                req.reply(200, snap_body()).await;
            }
        }
        poll_until(&mut s, 3.0, |s| {
            !s.status_services.plugins.reading() && !s.status_services.plugins.mutations_locked()
        });

        let wake = s.wake.clone();
        s.status_services
            .plugins
            .run_package("@acme/plugin".into(), false, &wake);
        let pkg_req = http.accept().await;
        assert!(pkg_req.header.contains("/api/plugin/check"));
        s.status_services.plugins.location_moved();
        s.status_services.plugins.feedback_error = None;
        pkg_req.reply(503, json!({ "error": "down" })).await;
        poll_until(&mut s, 3.1, |s| {
            !s.status_services.plugins.package_busy("@acme/plugin")
        });
        assert!(
            s.status_services.plugins.feedback_error.is_none(),
            "stale failed package action after location move must not overwrite feedback_error"
        );

        // 3. UI checks:
        //    - Add Plugin Close button stays enabled when mutations are locked (write_unconfirmed) and !write_active.
        //    - Unmatched LocalPath source uses source.local + sources.unconfirmed details.
        //    - Duplicate (scope, target) removals get distinct menu keys.
        s.status_services.plugins.online(true);
        s.status_services.plugins.open_add();
        layout::with_source_palette(|| {
            let is_disabled = |el: &Value| {
                el["states"]
                    .as_array()
                    .is_some_and(|states| states.iter().any(|s| s == "disabled"))
            };
            let mut rt = Runtime::new(s, render, (360.0, 720.0), Env::new(false, 1.0));
            rt.frame(4.0);
            let tree = rt.accessibility_json();
            let close = node(&tree, "plugins-add-close").expect("add close button");
            assert!(
                !is_disabled(close),
                "Add Plugin Close button must stay enabled while write_unconfirmed/locked: {close}"
            );

            let local_row = node(&tree, "plugin-src-/tmp/local-plugin.ts").expect("local row");
            let expected_local = t("instanceServiceStatus.plugins.source.local")
                .replace("{source}", "/tmp/local-plugin.ts");
            let desc = local_row["description"].as_str().unwrap_or_default();
            assert!(
                desc.contains(&expected_local),
                "local unmatched source must use source.local copy: {desc}"
            );
            assert!(
                desc.contains(t("instanceServiceStatus.plugins.sources.unconfirmed")),
                "unconfirmed unmatched source must include sources.unconfirmed detail: {desc}"
            );

            // Opening the overflow menu for "@acme/dup" renders a modal menu; verify distinct keys.
            rt.update(|s, _| {
                s.status_services.plugins.open_overflow_key = Some("src:@acme/dup".into());
            });
            rt.frame(4.1);
            let menu_tree = rt.accessibility_json();
            assert!(
                node(&menu_tree, "plugin-remove-global-@acme/dup").is_some(),
                "first duplicate removal keeps base key: {menu_tree}"
            );
            assert!(
                node(&menu_tree, "plugin-remove-global-@acme/dup#1").is_some(),
                "second duplicate removal must get disambiguated #entry_index key: {menu_tree}"
            );
        });
    });
}
