use super::*;
use crate::platform;
use serde_json::json;

#[test]
fn lazy_disclosures_preserve_window_fold_state_and_do_not_fetch_while_folded() {
    platform::block_on(async {
        let server = MockServer::start(move |method, path, _| match (method, path) {
            ("GET", "/workspaces/ws1/instance/api/provider") => (
                200,
                "application/json",
                json!({"location": {"directory": "/repo"}, "data": [{"id": "openai", "name": "OpenAI"}]}).to_string(),
            ),
            ("GET", "/workspaces/ws1/instance/api/model") => (
                200,
                "application/json",
                json!({"location": {"directory": "/repo"}, "data": [{"id": "gpt-5", "providerID": "openai"}]}).to_string(),
            ),
            ("GET", "/workspaces/ws1/instance/api/integration") => (
                200,
                "application/json",
                json!({"location": {"directory": "/repo"}, "data": [
                    {"id": "openai", "name": "OpenAI", "connections": [{"type": "env", "name": "OPENAI_API_KEY"}]},
                    {"id": "exa", "name": "Exa", "methods": [{"type": "key"}], "connections": []}
                ]}).to_string(),
            ),
            ("GET", "/workspaces/ws1/instance/api/websearch/provider") => (
                200,
                "application/json",
                json!({"location": {"directory": "/repo"}, "data": [{"id": "exa", "name": "Exa"}]}).to_string(),
            ),
            ("GET", p) if p.starts_with("/api/workspaces/ws1/websearch-settings") => (
                200,
                "application/json",
                json!({
                    "location": {"directory": "/repo"},
                    "effective": null,
                    "scopes": [{"scope": "global", "path": "/g", "selection": null}]
                })
                .to_string(),
            ),
            ("GET", p) if p.starts_with("/api/workspaces/ws1/image-settings") => (
                200,
                "application/json",
                json!({
                    "location": {"directory": "/repo"},
                    "generation": {"global": true, "effective": true, "models": []},
                    "mediaStorage": {"global": false, "effective": false}
                })
                .to_string(),
            ),
            _ => (404, "application/json", json!({"error": "not found"}).to_string()),
        })
        .await;

        let mut rt = new_runtime(&server.base);
        pump(&mut rt, "models-initial-load", |h| {
            h.catalog.models_settled()
        })
        .await;

        assert!(rt.state.catalog.models_expanded());
        assert!(!rt.state.catalog.websearch.borrow().is_expanded());
        assert!(!rt.state.catalog.images.borrow().is_expanded());
        {
            let requests = server.log.lock().unwrap();
            assert!(
                !requests
                    .iter()
                    .any(|(_, p, _)| p.contains("websearch-settings"))
            );
            assert!(
                !requests
                    .iter()
                    .any(|(_, p, _)| p.contains("image-settings"))
            );
        }

        // Open Web Search and Images lazily.
        click_disclosure(&mut rt, 1);
        pump(&mut rt, "websearch-lazy-load", |h| {
            let ws = h.catalog.websearch.borrow();
            ws.is_expanded() && ws.has_snapshot() && ws.is_idle()
        })
        .await;
        click_disclosure(&mut rt, 2);
        pump(&mut rt, "images-lazy-load", |h| {
            let img = h.catalog.images.borrow();
            img.is_expanded() && img.has_snapshot() && img.is_idle()
        })
        .await;

        // Suspending (leaving Preferences / switching section) preserves fold state while clearing data.
        rt.update(|s, _| s.catalog.suspend());
        rt.frame(0.02);
        assert!(rt.state.catalog.models_expanded());
        assert!(rt.state.catalog.websearch.borrow().is_expanded());
        assert!(rt.state.catalog.images.borrow().is_expanded());
        assert!(!rt.state.catalog.websearch.borrow().has_snapshot());
        assert!(!rt.state.catalog.images.borrow().has_snapshot());

        // Unavailable / no workspace shows the empty-instance notice in all open groups without HTTP calls.
        let count_before = server.log.lock().unwrap().len();
        rt.update(|s, _| s.available = false);
        rt.frame(0.02);
        pump(&mut rt, "unavailable-settle", |_| true).await;
        assert_eq!(server.log.lock().unwrap().len(), count_before);
        assert!(find_text(
            &rt.accessibility_json(),
            "Start a workspace to manage provider connections."
        ));
    });
}

#[test]
fn unsupported_404_501_endpoints_degrade_cleanly() {
    platform::block_on(async {
        let server = MockServer::start(move |method, path, _| match (method, path) {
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
            ("GET", "/workspaces/ws1/instance/api/integration") => (
                200,
                "application/json",
                json!({"location": {"directory": "/repo"}, "data": [
                    {"id": "exa", "name": "Exa", "methods": [{"type": "key"}], "connections": [{"type": "env", "name": "EXA_API_KEY"}]}
                ]}).to_string(),
            ),
            ("GET", "/workspaces/ws1/instance/api/websearch/provider") => (
                200,
                "application/json",
                json!({"location": {"directory": "/repo"}, "data": [{"id": "exa", "name": "Exa"}]}).to_string(),
            ),
            ("GET", p) if p.starts_with("/api/workspaces/ws1/websearch-settings") => (
                404,
                "application/json",
                json!({"message": "Not Found"}).to_string(),
            ),
            ("GET", p) if p.starts_with("/api/workspaces/ws1/image-settings") => (
                501,
                "application/json",
                json!({"error": "Not implemented"}).to_string(),
            ),
            _ => (404, "application/json", json!({"error": "not found"}).to_string()),
        })
        .await;

        let mut rt = new_runtime(&server.base);
        pump(&mut rt, "models-load", |h| h.catalog.models_settled()).await;

        click_disclosure(&mut rt, 1);
        pump(&mut rt, "websearch-404", |h| {
            let ws = h.catalog.websearch.borrow();
            ws.has_snapshot() && ws.is_idle()
        })
        .await;
        click_disclosure(&mut rt, 2);
        pump(&mut rt, "images-501", |h| {
            let img = h.catalog.images.borrow();
            img.is_unsupported() && img.is_idle()
        })
        .await;

        let tree = rt.accessibility_json();
        assert!(find_text(&tree, "Exa"));
        assert!(!find_text(
            &tree,
            "Unable to update or read web search settings. Refresh to retry."
        ));
        // When websearch-settings is unavailable (404/501), Connect stays disabled.
        click(&mut rt, "websearch-connect-open");
        rt.frame(0.02);
        assert!(rt.find("websearch-api-key").is_none());
        assert!(find_text(
            &tree,
            "The connected OpenCode version has no image settings."
        ));
        assert!(!find_text(
            &tree,
            "Unable to read or update image settings."
        ));
    });
}
