use super::*;
use crate::platform;
use serde_json::json;

#[test]
fn images_models_storage_overrides_blocked_and_error_flow() {
    platform::block_on(async {
        // (generation, media_storage, blocked, fail_next_put)
        let state = Arc::new(Mutex::new((Value::Bool(true), false, false, false)));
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
                ("GET", "/workspaces/ws1/instance/api/integration") => (
                    200,
                    "application/json",
                    json!({"location": {"directory": "/repo"}, "data": []}).to_string(),
                ),
                ("GET", "/workspaces/ws1/instance/api/websearch/provider") => (
                    200,
                    "application/json",
                    json!({"location": {"directory": "/repo"}, "data": []}).to_string(),
                ),
                ("GET", p) if p.starts_with("/api/workspaces/ws1/image-settings") => {
                    let mut doc = json!({
                        "location": {"directory": "/repo"},
                        "generation": {
                            "global": s.0,
                            "effective": "openai/gpt-image-2",
                            "override": {"path": "/repo/opencode.jsonc"},
                            "models": [{"ref": "openai/gpt-image-2", "name": "GPT Image 2"}]
                        },
                        "mediaStorage": {
                            "global": s.1,
                            "effective": s.1
                        }
                    });
                    if s.2 {
                        doc["blockedBy"] = json!({"path": "/global/opencode.json"});
                    }
                    (200, "application/json", doc.to_string())
                }
                ("PUT", "/api/workspaces/ws1/image-settings") => {
                    if s.3 {
                        s.3 = false;
                        return (
                            503,
                            "application/json",
                            json!({"error": "Image settings are unavailable"}).to_string(),
                        );
                    }
                    let v: Value = serde_json::from_str(body).unwrap();
                    if let Some(generation) = v.get("generation") {
                        s.0 = generation.clone();
                    }
                    if let Some(storage) = v.get("mediaStorage").and_then(Value::as_bool) {
                        s.1 = storage;
                    }
                    (204, "application/json", String::new())
                }
                _ => (
                    404,
                    "application/json",
                    json!({"error": "not found"}).to_string(),
                ),
            }
        })
        .await;

        let mut rt = new_runtime(&server.base);
        pump(&mut rt, "models-load", |h| h.catalog.models_settled()).await;

        click_disclosure(&mut rt, 2);
        pump(&mut rt, "images-load", |h| {
            let img = h.catalog.images.borrow();
            img.has_snapshot() && img.is_idle()
        })
        .await;

        let tree = rt.accessibility_json();
        assert!(find_text(&tree, "On, automatic model"));
        assert!(find_text(
            &tree,
            "Another OpenCode configuration takes precedence here: GPT Image 2."
        ));

        // Re-selecting the already-selected Images generation option (Auto) sends no PUT.
        click(&mut rt, "images-generation-picker");
        click(&mut rt, "images-generation-auto");
        rt.frame(0.02);
        assert_eq!(
            server
                .log
                .lock()
                .unwrap()
                .iter()
                .filter(|(m, p, _)| m == "PUT" && p == "/api/workspaces/ws1/image-settings")
                .count(),
            0
        );

        // Select a specific image model and enable Store images once.
        click(&mut rt, "images-generation-picker");
        click(&mut rt, "images-generation-model-openai/gpt-image-2");
        pump(&mut rt, "images-model-saved", |h| {
            h.catalog.images.borrow().is_idle()
        })
        .await;
        click(&mut rt, "images-storage-switch");
        pump(&mut rt, "images-storage-saved", |h| {
            h.catalog.images.borrow().is_idle()
        })
        .await;

        // Failed PUT keeps error alert visible after follow-up reload.
        state.lock().unwrap().3 = true;
        click(&mut rt, "images-storage-switch");
        pump(&mut rt, "images-put-error", |h| {
            h.catalog.images.borrow().is_idle()
        })
        .await;
        assert!(find_text(
            &rt.accessibility_json(),
            "Unable to read or update image settings."
        ));

        // Blocked document shows blocked notice and disables controls.
        state.lock().unwrap().2 = true;
        rt.update(|s, _| {
            if let Some(target) = &mut s.target {
                target.invalidate();
            }
        });
        pump(&mut rt, "images-blocked-reload", |h| {
            let img = h.catalog.images.borrow();
            img.is_idle() && img.is_blocked()
        })
        .await;
        assert!(find_text(
            &rt.accessibility_json(),
            "Saving here would hide other OpenCode settings."
        ));

        let requests = server.log.lock().unwrap();
        assert!(requests.iter().any(|(m, p, b)| m == "PUT"
            && p == "/api/workspaces/ws1/image-settings"
            && b.contains("openai/gpt-image-2")));
        assert!(requests.iter().any(|(m, p, b)| m == "PUT"
            && p == "/api/workspaces/ws1/image-settings"
            && b.contains("\"mediaStorage\":true")));
    });
}

#[test]
fn domain_404_and_failed_post_write_readback_surface_error_and_lock_stale_controls() {
    platform::block_on(async {
        // (fail_next_get, media_storage, domain_404_images)
        let state = Arc::new(Mutex::new((false, false, false)));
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
                ("GET", "/workspaces/ws1/instance/api/integration") => (
                    200,
                    "application/json",
                    json!({"location": {"directory": "/repo"}, "data": []}).to_string(),
                ),
                ("GET", "/workspaces/ws1/instance/api/websearch/provider") => (
                    200,
                    "application/json",
                    json!({"location": {"directory": "/repo"}, "data": []}).to_string(),
                ),
                ("GET", p) if p.starts_with("/api/workspaces/ws1/image-settings") => {
                    if s.2 {
                        return (
                            404,
                            "application/json",
                            json!({"error": "Workspace not found"}).to_string(),
                        );
                    }
                    if s.0 {
                        s.0 = false;
                        return (
                            503,
                            "application/json",
                            json!({"error": "Image settings are unavailable"}).to_string(),
                        );
                    }
                    (
                        200,
                        "application/json",
                        json!({
                            "location": {"directory": "/repo"},
                            "generation": {"global": true, "effective": true, "models": []},
                            "mediaStorage": {"global": s.1, "effective": s.1}
                        })
                        .to_string(),
                    )
                }
                ("PUT", "/api/workspaces/ws1/image-settings") => {
                    let v: Value = serde_json::from_str(body).unwrap();
                    if let Some(enabled) = v["mediaStorage"].as_bool() {
                        s.1 = enabled;
                    }
                    s.0 = true;
                    (204, "application/json", String::new())
                }
                _ => (
                    404,
                    "application/json",
                    json!({"error": "Not Found"}).to_string(),
                ),
            }
        })
        .await;

        let mut rt = new_runtime(&server.base);
        pump(&mut rt, "models-load", |h| h.catalog.models_settled()).await;

        click_disclosure(&mut rt, 2);
        pump(&mut rt, "images-load", |h| {
            let img = h.catalog.images.borrow();
            img.has_snapshot() && img.is_idle()
        })
        .await;

        // Toggle mediaStorage -> PUT succeeds, post-write GET fails -> switch stays disabled until Refresh.
        click(&mut rt, "images-storage-switch");
        pump(&mut rt, "images-readback-failed", |h| {
            h.catalog.images.borrow().is_idle()
        })
        .await;
        let puts_after_first = server
            .log
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, p, _)| m == "PUT" && p == "/api/workspaces/ws1/image-settings")
            .count();
        assert_eq!(puts_after_first, 1);
        click(&mut rt, "images-storage-switch");
        rt.frame(0.02);
        let puts_while_stale = server
            .log
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, p, _)| m == "PUT" && p == "/api/workspaces/ws1/image-settings")
            .count();
        assert_eq!(puts_while_stale, 1);

        // Refresh recovers confirmed state, then domain 404 surfaces error (not unsupported).
        click(&mut rt, "images-refresh");
        pump(&mut rt, "images-refresh-ok", |h| {
            h.catalog.images.borrow().is_idle()
        })
        .await;
        state.lock().unwrap().2 = true;
        rt.update(|s, _| {
            if let Some(target) = &mut s.target {
                target.invalidate();
            }
        });
        pump(&mut rt, "images-domain-404", |h| {
            h.catalog.images.borrow().is_idle()
        })
        .await;
        assert!(!rt.state.catalog.images.borrow().is_unsupported());
        assert!(find_text(
            &rt.accessibility_json(),
            "Unable to read or update image settings."
        ));
    });
}

#[test]
fn folded_write_failure_surfaces_error_upon_reopen() {
    platform::block_on(async {
        let server = MockServer::start(move |method, path, _| match (method, path) {
            ("GET", "/workspaces/ws1/instance/api/provider")
            | ("GET", "/workspaces/ws1/instance/api/model")
            | ("GET", "/workspaces/ws1/instance/api/integration")
            | ("GET", "/workspaces/ws1/instance/api/websearch/provider") => (
                200,
                "application/json",
                json!({"location": {"directory": "/repo"}, "data": []}).to_string(),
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
            ("PUT", "/api/workspaces/ws1/image-settings") => (
                503,
                "application/json",
                json!({"error": "Image settings are unavailable"}).to_string(),
            ),
            _ => (
                404,
                "application/json",
                json!({"error": "Not Found"}).to_string(),
            ),
        })
        .await;

        let mut rt = new_runtime(&server.base);
        pump(&mut rt, "models-load", |h| h.catalog.models_settled()).await;
        click_disclosure(&mut rt, 2);
        pump(&mut rt, "images-load", |h| {
            let img = h.catalog.images.borrow();
            img.has_snapshot() && img.is_idle()
        })
        .await;

        // Start a failing PUT, immediately fold Images, wait for write to settle, then reopen.
        click(&mut rt, "images-storage-switch");
        click_disclosure(&mut rt, 2);
        pump(&mut rt, "folded-write-settled", |h| {
            let img = h.catalog.images.borrow();
            !img.is_expanded() && img.is_idle()
        })
        .await;
        click_disclosure(&mut rt, 2);
        pump(&mut rt, "reopened-after-failure", |h| {
            let img = h.catalog.images.borrow();
            img.has_snapshot() && img.is_idle()
        })
        .await;
        assert!(find_text(
            &rt.accessibility_json(),
            "Unable to read or update image settings."
        ));
    });
}

#[test]
fn audit_prefs_image_picker_distinguishes_same_named_models() {
    use codenomad_client::settings::images::{
        GenerationSelection, GenerationSettings, ModelOption, Snapshot,
    };

    fn name<'a>(tree: &'a rune::rune_json::Value, key: &str) -> Option<&'a str> {
        if tree["key"] == key {
            return tree["name"].as_str();
        }
        tree["children"]
            .as_array()?
            .iter()
            .find_map(|child| name(child, key))
    }

    let mut rt = new_runtime("http://127.0.0.1:9/");
    let models = ["one/image", "two/image"].map(|model_ref| ModelOption {
        model_ref: model_ref.into(),
        name: "Image".into(),
    });
    rt.update(|s, _| {
        let snapshot = Snapshot {
            directory: "/repo".into(),
            generation: Some(GenerationSettings {
                global: GenerationSelection::Auto,
                effective: GenerationSelection::Auto,
                overridden: None,
                models: Some(models.to_vec()),
            }),
            media_storage: None,
            blocked_by: None,
        };
        s.catalog
            .images
            .borrow_mut()
            .seed_for_view_test(true, Some(snapshot), false);
    });
    rt.frame(0.02);
    click(&mut rt, "images-generation-picker");
    let tree = rt.accessibility_json();
    assert_ne!(
        name(&tree, "images-generation-model-one/image").unwrap(),
        name(&tree, "images-generation-model-two/image").unwrap()
    );
}
