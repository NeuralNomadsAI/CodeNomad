use super::*;
use crate::platform;
use serde_json::json;

#[test]
fn websearch_connections_key_connect_disconnect_and_defaults_flow() {
    platform::block_on(async {
        // (tavily_connected, exa_cred_present, global_sel, project_sel, fail_next_put)
        let state = Arc::new(Mutex::new((
            false,
            true,
            Value::String("exa".into()),
            Value::Null,
            false,
        )));
        let srv = state.clone();
        let server = MockServer::start(move |method, path, body| {
            let mut s = srv.lock().unwrap();
            match (method, path) {
                ("GET", "/workspaces/ws1/instance/api/provider") => (
                    200,
                    "application/json",
                    json!({"location": {"directory": "/repo"}, "data": []}).to_string(),
                ),
                ("GET", "/workspaces/ws1/instance/api/model") => (
                    200,
                    "application/json",
                    json!({"location": {"directory": "/repo"}, "data": []}).to_string(),
                ),
                ("GET", "/workspaces/ws1/instance/api/websearch/provider") => (
                    200,
                    "application/json",
                    json!({"location": {"directory": "/repo"}, "data": [
                        {"id": "exa", "name": "Exa"},
                        {"id": "tavily", "name": "Tavily"}
                    ]})
                    .to_string(),
                ),
                ("GET", "/workspaces/ws1/instance/api/integration") => {
                    let mut exa_conns = vec![json!({"type": "env", "name": "EXA_API_KEY"})];
                    if s.1 {
                        exa_conns.push(json!({"type": "credential", "id": "key-id", "label": "Saved key"}));
                    }
                    let tavily_conns = if s.0 {
                        vec![json!({"type": "credential", "id": "tav-1", "label": "Tavily key"})]
                    } else {
                        vec![]
                    };
                    (
                        200,
                        "application/json",
                        json!({"location": {"directory": "/repo"}, "data": [
                            {"id": "exa", "name": "Exa", "methods": [{"type": "key"}], "connections": exa_conns},
                            {"id": "tavily", "name": "Tavily", "methods": [{"type": "key"}], "connections": tavily_conns},
                            {"id": "openai", "name": "OpenAI", "methods": [{"type": "key"}], "connections": [{"type": "env", "name": "OPENAI_API_KEY"}]}
                        ]})
                        .to_string(),
                    )
                }
                ("POST", p) if p.starts_with("/workspaces/ws1/instance/api/integration/tavily/connect/key") => {
                    let v: Value = serde_json::from_str(body).unwrap();
                    assert_eq!(v["key"], "tvly-secret-123");
                    s.0 = true;
                    (204, "application/json", String::new())
                }
                ("DELETE", "/workspaces/ws1/instance/api/credential/key-id") => {
                    s.1 = false;
                    (204, "application/json", String::new())
                }
                ("GET", p) if p.starts_with("/api/workspaces/ws1/websearch-settings") => {
                    let effective = if s.3.is_null() { s.2.clone() } else { s.3.clone() };
                    (
                        200,
                        "application/json",
                        json!({
                            "location": {"directory": "/repo"},
                            "effective": effective,
                            "scopes": [
                                {"scope": "global", "path": "/home/opencode.jsonc", "selection": s.2},
                                {"scope": "project", "path": "/repo/opencode.jsonc", "selection": s.3}
                            ]
                        })
                        .to_string(),
                    )
                }
                ("PUT", "/api/workspaces/ws1/websearch-settings") => {
                    if s.4 {
                        s.4 = false;
                        return (
                            503,
                            "application/json",
                            json!({"error": "Web search settings unavailable"}).to_string(),
                        );
                    }
                    let v: Value = serde_json::from_str(body).unwrap();
                    if v["scope"] == "global" {
                        s.2 = v["provider"].clone();
                    } else {
                        s.3 = v["provider"].clone();
                    }
                    (204, "application/json", String::new())
                }
                _ => (404, "application/json", json!({"error": "not found"}).to_string()),
            }
        })
        .await;

        let mut rt = new_runtime(&server.base);
        pump(&mut rt, "models-load", |h| h.catalog.models_settled()).await;

        // Open Web Search disclosure.
        click_disclosure(&mut rt, 1);
        pump(&mut rt, "websearch-load", |h| {
            let ws = h.catalog.websearch.borrow();
            ws.has_snapshot() && ws.is_idle()
        })
        .await;

        let tree = rt.accessibility_json();
        assert!(find_text(&tree, "Exa"));
        assert!(find_text(
            &tree,
            "From environment: EXA_API_KEY (read-only)"
        ));
        assert!(!find_text(&tree, "websearch-configured-openai"));

        // Pointer-opened Select reveals focus_highlight on first ArrowDown, then advances on second.
        open_and_step_down(
            &mut rt,
            "websearch-provider-picker",
            "websearch-provider-opt-exa",
            "websearch-provider-opt-tavily",
        );
        rt.key(rune::Key::Escape.into());
        rt.frame(0.02);
        rt.update(|_, tx| assert_eq!(tx.focused(), Some("websearch-provider-picker")));
        assert!(rt.find("websearch-provider-opt-tavily").is_none());

        click(&mut rt, "websearch-provider-picker");
        click(&mut rt, "websearch-provider-opt-tavily");
        click(&mut rt, "websearch-connect-open");
        click(&mut rt, "websearch-api-key");
        rt.paste("discarded-key");
        rt.frame(0.02);
        rt.paste(&"x".repeat(65_536));
        rt.frame(0.02);
        assert_eq!(rt.state.catalog.websearch_key.text, "discarded-key");
        click(&mut rt, "websearch-connect-close");
        assert!(rt.state.catalog.websearch_key.text.is_empty());
        click(&mut rt, "websearch-connect-open");
        click(&mut rt, "websearch-api-key");
        rt.paste("tvly-secret-123");
        rt.frame(0.02);
        click(&mut rt, "websearch-connect-submit");
        assert!(rt.state.catalog.websearch_key.text.is_empty());
        pump(&mut rt, "websearch-connect-done", |h| {
            let ws = h.catalog.websearch.borrow();
            ws.is_idle() && h.catalog.websearch_key.text.is_empty()
        })
        .await;
        assert!(rt.find("websearch-api-key").is_none());
        assert!(find_text(&rt.accessibility_json(), "Tavily key"));

        // Disconnect Exa saved credential and verify x-codenomad-location header ownership context.
        click(&mut rt, "websearch-disconnect-key-id");
        wait_websearch_idle(&mut rt, "websearch-disconnect-done").await;
        assert!(rt.find("websearch-disconnect-key-id").is_none());
        assert!(
            server
                .location_headers
                .lock()
                .unwrap()
                .iter()
                .any(|(m, p, h)| {
                    m == "DELETE"
                        && p == "/workspaces/ws1/instance/api/credential/key-id"
                        && h.as_deref() == Some("%7B%22directory%22%3A%22%2Frepo%22%7D")
                })
        );

        // Change global default to Disabled and project override to Tavily.
        click(&mut rt, "websearch-scope-global");
        click(&mut rt, "websearch-scope-global-off");
        wait_websearch_idle(&mut rt, "websearch-global-off").await;
        click(&mut rt, "websearch-scope-project");
        click(&mut rt, "websearch-scope-project-provider-tavily");
        wait_websearch_idle(&mut rt, "websearch-project-tavily").await;
        assert!(find_text(&rt.accessibility_json(), "Disabled"));
        assert!(find_text(&rt.accessibility_json(), "Tavily"));

        // Re-selecting already-selected Global value (Disabled) sends no PUT.
        let count_puts = || {
            server
                .log
                .lock()
                .unwrap()
                .iter()
                .filter(|(m, p, _)| m == "PUT" && p == "/api/workspaces/ws1/websearch-settings")
                .count()
        };
        let puts_before_noop = count_puts();
        click(&mut rt, "websearch-scope-global");
        click(&mut rt, "websearch-scope-global-off");
        rt.frame(0.02);
        assert_eq!(puts_before_noop, count_puts());

        // Failed PUT keeps error alert visible after follow-up reload.
        state.lock().unwrap().4 = true;
        click(&mut rt, "websearch-scope-global");
        click(&mut rt, "websearch-scope-global-random");
        wait_websearch_idle(&mut rt, "websearch-put-error").await;
        assert!(find_text(
            &rt.accessibility_json(),
            "Unable to update or read web search settings. Refresh to retry."
        ));
    });
}

#[test]
fn passive_refresh_preserves_open_picker_focus_and_scope_paths() {
    platform::block_on(async {
        let server = MockServer::start(move |method, path, _| match (method, path) {
            ("GET", "/workspaces/ws1/instance/api/provider")
            | ("GET", "/workspaces/ws1/instance/api/model") => (
                200,
                "application/json",
                json!({"location": {"directory": "/repo"}, "data": []}).to_string(),
            ),
            ("GET", "/workspaces/ws1/instance/api/integration") => (
                200,
                "application/json",
                json!({"location": {"directory": "/repo"}, "data": [
                    {"id": "exa", "name": "Exa", "methods": [{"type": "key"}], "connections": []}
                ]})
                .to_string(),
            ),
            ("GET", "/workspaces/ws1/instance/api/websearch/provider") => (
                200,
                "application/json",
                json!({"location": {"directory": "/repo"}, "data": [{"id": "exa", "name": "Exa"}]})
                    .to_string(),
            ),
            ("GET", p) if p.starts_with("/api/workspaces/ws1/websearch-settings") => (
                200,
                "application/json",
                json!({
                    "location": {"directory": "/repo"},
                    "effective": "exa",
                    "scopes": [
                        {"scope": "global", "path": "/home/opencode.jsonc", "selection": null},
                        {"scope": "project", "path": "/repo/opencode.jsonc", "selection": "exa"}
                    ]
                })
                .to_string(),
            ),
            _ => (
                404,
                "application/json",
                json!({"message": "Not Found"}).to_string(),
            ),
        })
        .await;

        let mut rt = new_runtime(&server.base);
        pump(&mut rt, "models-load", |h| h.catalog.models_settled()).await;
        click_disclosure(&mut rt, 1);
        pump(&mut rt, "websearch-load", |h| {
            let ws = h.catalog.websearch.borrow();
            ws.has_snapshot() && ws.is_idle()
        })
        .await;

        let tree = rt.accessibility_json();
        assert!(find_text(&tree, "/home/opencode.jsonc"));
        assert!(find_text(&tree, "/repo/opencode.jsonc"));

        // Open the Global scope picker and advance keyboard focus to Off.
        open_and_step_down(
            &mut rt,
            "websearch-scope-global",
            "websearch-scope-global-default",
            "websearch-scope-global-off",
        );

        let settings_reads = || {
            server
                .log
                .lock()
                .unwrap()
                .iter()
                .filter(|(m, p, _)| {
                    m == "GET" && p.starts_with("/api/workspaces/ws1/websearch-settings")
                })
                .count()
        };
        let reads_before = settings_reads();

        // Trigger a passive invalidation while the picker is open.
        rt.update(|s, _| {
            if let Some(target) = &mut s.target {
                target.invalidate();
            }
        });
        pump(&mut rt, "passive-refresh-settled", |h| {
            settings_reads() > reads_before && h.catalog.websearch.borrow().is_idle()
        })
        .await;

        // The open picker and its keyboard focus remain intact across the passive refresh.
        assert!(rt.find("websearch-scope-global-off").is_some());
        rt.update(|_, tx| assert_eq!(tx.focused(), Some("websearch-scope-global-off")));
    });
}

#[test]
fn audit_prefs_websearch_keeps_default_choices_without_connection_catalog() {
    platform::block_on(async {
        let server = MockServer::start(|_, path, _| {
            let reply = match path {
                "/workspaces/ws1/instance/api/session/ses1" => {
                    json!({"data":{"id":"ses1","location":{"directory":"/other"}}})
                }
                p if p.starts_with("/workspaces/ws1/instance/api/websearch/provider") => {
                    json!({"location":{"directory":"/repo"},"data":[{"id":"exa","name":"Exa"}]})
                }
                "/workspaces/ws1/instance/api/provider" => {
                    json!({"location":{"directory":"/repo"},"data":[]})
                }
                p if p.starts_with("/api/workspaces/ws1/websearch-settings?") => {
                    json!({"location":{"directory":"/repo"},"effective":null,
                           "scopes":[{"scope":"global","path":"/g","selection":null}]})
                }
                _ => return (501, "application/json", "{}".into()),
            };
            (200, "application/json", reply.to_string())
        })
        .await;
        let backend = Backend::unauthenticated(&server.base).unwrap();
        let snapshot = codenomad_client::settings::websearch::load(&backend, "ws1", None)
            .await
            .unwrap();
        assert!(snapshot.defaults.is_some());
        assert!(!snapshot.catalog_available);
        assert!(snapshot.integrations.is_empty());
        assert!(
            snapshot
                .providers
                .iter()
                .any(|provider| provider.id == "exa")
        );
        let moved =
            codenomad_client::settings::websearch::load(&backend, "ws1", Some("ses1")).await;
        assert!(moved.is_err());
        assert_eq!(
            server
                .log
                .lock()
                .unwrap()
                .iter()
                .filter(|(_, path, _)| path.contains("/websearch-settings?"))
                .count(),
            1
        );
    });
}

#[test]
fn audit_prefs_websearch_late_connect_keeps_new_server_draft() {
    // The first server's late answer, success or failure.
    for status in [204, 503] {
        late_connect_keeps_new_server_draft(status);
    }
}

fn late_connect_keeps_new_server_draft(status: u16) {
    platform::block_on(async {
        let release = Arc::new(tokio::sync::Notify::new());
        let respond = |_: &str, path: &str, _: &str| {
            let data = match path {
                "/workspaces/ws1/instance/api/websearch/provider" => json!([{"id":"exa"}]),
                "/workspaces/ws1/instance/api/integration" => {
                    json!([{"id":"exa","methods":[{"type":"key"}],"connections":[]}])
                }
                _ => json!([]),
            };
            let body =
                json!({"location":{"directory":"/repo"},"data":data,"effective":null,"scopes":[]});
            (200, "application/json", body.to_string())
        };
        let gate = release.clone();
        let first = MockServer::start_async(move |method, path, body| {
            let gate = gate.clone();
            async move {
                if method == "POST" {
                    gate.notified().await;
                    return (status, "application/json", String::new());
                }
                respond(&method, &path, &body)
            }
        })
        .await;
        let second = MockServer::start(respond).await;
        let mut rt = new_runtime(&first.base);
        let ready = |h: &Harness| h.catalog.websearch.borrow().has_snapshot();
        pump(&mut rt, "models", |h| h.catalog.models_settled()).await;
        click_disclosure(&mut rt, 1);
        pump(&mut rt, "first server", ready).await;
        click(&mut rt, "websearch-connect-open");
        click(&mut rt, "websearch-api-key");
        rt.paste("first-draft");
        rt.frame(0.02);
        click(&mut rt, "websearch-connect-submit");
        pump(&mut rt, "connect started", |_| {
            first
                .log
                .lock()
                .unwrap()
                .iter()
                .any(|(m, _, _)| m == "POST")
        })
        .await;
        rt.update(|s, _| {
            s.catalog.suspend();
            s.target.as_mut().unwrap().backend = Backend::unauthenticated(&second.base).unwrap();
        });
        pump(&mut rt, "second server", ready).await;
        click(&mut rt, "websearch-connect-open");
        click(&mut rt, "websearch-api-key");
        rt.paste("second-draft");
        rt.frame(0.02);
        assert_eq!(rt.state.catalog.websearch_key.text, "second-draft");
        release.notify_one();
        let observer = write_barrier::next_observer();
        pump(&mut rt, "first connection settled", |h| {
            !write_barrier::observe(
                write_barrier::Domain::WebSearch,
                &first.base,
                "ws1",
                observer,
                false,
                &h.wake,
            )
            .active
        })
        .await;
        pump(&mut rt, "process completion", |_| true).await;
        assert!(rt.find("websearch-api-key").is_some());
        assert_eq!(rt.state.catalog.websearch_key.text, "second-draft");
        assert!(!find_text(
            &rt.accessibility_json(),
            "Unable to update or read web search settings"
        ));
    });
}
