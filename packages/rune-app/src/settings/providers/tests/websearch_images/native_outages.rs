use super::*;
use crate::platform;
use serde_json::json;

#[test]
fn native_stream_drop_and_reconnect_revoke_write_authority_until_fresh_location_read() {
    platform::block_on(async {
        let state = Arc::new(Mutex::new(("/repo/a".to_owned(), false)));
        let srv = state.clone();
        let server = MockServer::start(move |method, path, _| {
            let (current_dir, fail_reads) = srv.lock().unwrap().clone();
            match (method, path) {
                ("GET", "/workspaces/ws1/instance/api/provider")
                | ("GET", "/workspaces/ws1/instance/api/model") => (
                    200,
                    "application/json",
                    json!({"location": {"directory": current_dir}, "data": []}).to_string(),
                ),
                ("GET", "/workspaces/ws1/instance/api/integration") => (
                    200,
                    "application/json",
                    json!({
                        "location": {"directory": current_dir},
                        "data": [{
                            "id": "tavily",
                            "name": "Tavily",
                            "methods": [{"type": "key", "label": "API key"}],
                            "connections": []
                        }]
                    })
                    .to_string(),
                ),
                ("GET", "/workspaces/ws1/instance/api/websearch/provider") => (
                    200,
                    "application/json",
                    json!({
                        "location": {"directory": current_dir},
                        "data": [{"id": "tavily", "name": "Tavily"}]
                    })
                    .to_string(),
                ),
                ("GET", p) if p.starts_with("/api/workspaces/ws1/websearch-settings") => {
                    if fail_reads {
                        return (
                            503,
                            "application/json",
                            json!({"error": "Unavailable"}).to_string(),
                        );
                    }
                    (
                        200,
                        "application/json",
                        json!({
                            "location": {"directory": current_dir},
                            "effective": null,
                            "scopes": [
                                {"scope": "global", "path": "/home/opencode.jsonc", "selection": null},
                                {"scope": "project", "path": format!("{current_dir}/opencode.jsonc"), "selection": null}
                            ]
                        })
                        .to_string(),
                    )
                }
                ("PUT", "/api/workspaces/ws1/websearch-settings") => {
                    (204, "application/json", String::new())
                }
                _ => (
                    404,
                    "application/json",
                    json!({"message": "Not Found"}).to_string(),
                ),
            }
        })
        .await;

        let mut rt = new_runtime(&server.base);
        pump(&mut rt, "models-load", |h| h.catalog.models_settled()).await;
        click_disclosure(&mut rt, 1);
        pump(&mut rt, "websearch-load-a", |h| {
            let ws = h.catalog.websearch.borrow();
            ws.has_snapshot() && ws.is_idle()
        })
        .await;

        // 1. Native OpenCode stream drops while /api/events remains open: snapshot clears and
        //    writes stay unavailable even if the session moves from /repo/a to /repo/b.
        *state.lock().unwrap() = ("/repo/b".into(), true);
        rt.update(|s, _| {
            let target = s.target.as_mut().unwrap();
            assert!(target.observe_native_status(Some((false, Some(1)))));
            assert!(!target.online());
        });
        pump(&mut rt, "native-disconnected", |h| {
            let ws = h.catalog.websearch.borrow();
            !ws.has_snapshot() && ws.is_idle()
        })
        .await;
        assert!(rt.find("websearch-scope-project").is_none());

        // 2. Native stream reconnects while the fresh location read fails: no write with /repo/a.
        rt.update(|s, _| {
            let target = s.target.as_mut().unwrap();
            assert!(target.observe_native_status(Some((true, Some(2)))));
            target.invalidate_location();
            assert!(target.online());
        });
        pump(&mut rt, "reconnect-read-failed", |h| {
            let ws = h.catalog.websearch.borrow();
            !ws.has_snapshot() && ws.is_idle()
        })
        .await;
        assert_eq!(
            server
                .log
                .lock()
                .unwrap()
                .iter()
                .filter(|(m, p, _)| m == "PUT" && p == "/api/workspaces/ws1/websearch-settings")
                .count(),
            0
        );

        // 3. Once the fresh read confirms /repo/b, saving the project default targets /repo/b.
        state.lock().unwrap().1 = false;
        click(&mut rt, "websearch-refresh");
        pump(&mut rt, "reconnect-read-confirmed-b", |h| {
            let ws = h.catalog.websearch.borrow();
            ws.has_snapshot() && ws.is_idle()
        })
        .await;
        click(&mut rt, "websearch-scope-project");
        click(&mut rt, "websearch-scope-project-off");
        pump(&mut rt, "write-on-b", |h| {
            server
                .log
                .lock()
                .unwrap()
                .iter()
                .any(|(m, p, _)| m == "PUT" && p == "/api/workspaces/ws1/websearch-settings")
                && h.catalog.websearch.borrow().is_idle()
        })
        .await;
        let first_put = server
            .log
            .lock()
            .unwrap()
            .iter()
            .find(|(m, p, _)| m == "PUT" && p == "/api/workspaces/ws1/websearch-settings")
            .unwrap()
            .2
            .clone();
        assert!(
            first_put.contains("/repo/b"),
            "unexpected body: {first_put}"
        );
        assert!(!first_put.contains("/repo/a"));

        // 4. Coalesced disconnect+reconnect between polls (location_epoch invalidated without
        //    observing native_online == false): open connect form & typed key are wiped and
        //    writes stay locked until fresh read confirms /repo/c.
        click(&mut rt, "websearch-connect-open");
        click(&mut rt, "websearch-api-key");
        rt.paste("stale-secret-key");
        rt.frame(0.02);
        assert_eq!(rt.state.catalog.websearch_key.text, "stale-secret-key");
        *state.lock().unwrap() = ("/repo/c".into(), true);
        rt.update(|s, _| {
            s.target.as_mut().unwrap().invalidate_location();
        });
        wait_websearch_idle(&mut rt, "coalesced-reconnect-failed").await;
        assert!(rt.find("websearch-api-key").is_none());
        assert!(rt.state.catalog.websearch_key.text.is_empty());
        click(&mut rt, "websearch-scope-project");
        rt.frame(0.02);
        assert!(rt.find("websearch-scope-project-default").is_none());
        assert_eq!(
            server
                .log
                .lock()
                .unwrap()
                .iter()
                .filter(|(m, p, _)| m == "PUT" && p == "/api/workspaces/ws1/websearch-settings")
                .count(),
            1
        );

        state.lock().unwrap().1 = false;
        click(&mut rt, "websearch-refresh");
        wait_websearch_idle(&mut rt, "coalesced-reconnect-confirmed-c").await;
        click(&mut rt, "websearch-scope-project");
        click(&mut rt, "websearch-scope-project-off");
        pump(&mut rt, "write-on-c", |h| {
            server
                .log
                .lock()
                .unwrap()
                .iter()
                .filter(|(m, p, _)| m == "PUT" && p == "/api/workspaces/ws1/websearch-settings")
                .count()
                == 2
                && h.catalog.websearch.borrow().is_idle()
        })
        .await;
        let second_put = server
            .log
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, p, _)| m == "PUT" && p == "/api/workspaces/ws1/websearch-settings")
            .nth(1)
            .unwrap()
            .2
            .clone();
        assert!(
            second_put.contains("/repo/c"),
            "unexpected body: {second_put}"
        );
    });
}

#[test]
fn direct_native_outage_persists_before_capture_and_keeps_integrations_authority_isolated() {
    use codenomad_client::transport::{Event, WorkspaceEvent};

    let root = crate::init();
    assert!(root.screen.launcher().is_none());
    let mut backend = Backend::unauthenticated("http://127.0.0.1:1/").unwrap();
    backend.workspace = "ws-direct".into();
    backend.session = "ses-direct".into();
    root.settings.shared.borrow_mut().backend = Some(backend);

    // Native drop arrives while Preferences is closed (no Target yet) with the exact
    // transport.rs sequence: NativeStreamStatus(false) followed by ConnectionLost.
    crate::settings::connection_event(
        &root,
        &Event::Workspace(WorkspaceEvent::NativeStreamStatus {
            workspace_id: "ws-direct".into(),
            connected: false,
        }),
        true,
    );
    crate::settings::connection_event(&root, &Event::ConnectionLost, true);

    // Capturing Target during the outage must start offline so writes cannot proceed.
    let target = Target::capture(&root).unwrap();
    assert!(!target.online());
    let initial_integrations_auth = target.integrations_source().3;
    let initial_provider_auth = target.provider_authority();
    root.settings.shared.borrow_mut().provider_target = Some(target);

    // Native reconnect without ReadingLane (emits NativeStreamStatus(true), no AgentHint(true))
    // must restore Providers online without bumping Integrations' authority.
    crate::settings::connection_event(
        &root,
        &Event::Workspace(WorkspaceEvent::NativeStreamStatus {
            workspace_id: "ws-direct".into(),
            connected: true,
        }),
        true,
    );

    {
        let shared = root.settings.shared.borrow();
        let target = shared.provider_target.as_ref().unwrap();
        assert!(target.online());
        assert_eq!(target.integrations_source().3, initial_integrations_auth);
        assert_ne!(target.provider_authority(), initial_provider_auth);
    }

    // Native drop while Target is already open (NativeStreamStatus(false) + ConnectionLost)
    // must also recover online on NativeStreamStatus(true) without AgentHint(true).
    let auth_before_open_outage = root
        .settings
        .shared
        .borrow()
        .provider_target
        .as_ref()
        .unwrap()
        .provider_authority();
    crate::settings::connection_event(
        &root,
        &Event::Workspace(WorkspaceEvent::NativeStreamStatus {
            workspace_id: "ws-direct".into(),
            connected: false,
        }),
        true,
    );
    crate::settings::connection_event(&root, &Event::ConnectionLost, true);
    assert!(
        !root
            .settings
            .shared
            .borrow()
            .provider_target
            .as_ref()
            .unwrap()
            .online()
    );

    crate::settings::connection_event(
        &root,
        &Event::Workspace(WorkspaceEvent::NativeStreamStatus {
            workspace_id: "ws-direct".into(),
            connected: true,
        }),
        true,
    );
    {
        let shared = root.settings.shared.borrow();
        let target = shared.provider_target.as_ref().unwrap();
        assert!(target.online());
        assert_eq!(target.integrations_source().3, initial_integrations_auth);
        assert_ne!(target.provider_authority(), auth_before_open_outage);
    }

    // Real host SSE ConnectionLost (without a paired NativeStreamStatus(false)) while
    // Preferences is closed must make a newly captured Target start offline until AgentHint(true).
    root.settings.shared.borrow_mut().provider_target = None;
    crate::settings::connection_event(&root, &Event::ConnectionLost, true);
    let host_offline = Target::capture(&root).unwrap();
    assert!(!host_offline.online());
    root.settings.shared.borrow_mut().provider_target = Some(host_offline);
    crate::settings::connection_event(&root, &Event::AgentHint(true), true);
    assert!(
        root.settings
            .shared
            .borrow()
            .provider_target
            .as_ref()
            .unwrap()
            .online()
    );
}
