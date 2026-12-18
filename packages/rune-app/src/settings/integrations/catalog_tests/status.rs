use super::{Http, find_by_key, find_by_name, sample_catalog, tree_contains};
use crate::{State, files::test_http::Request, shell::right_panel_customize as panels};
use rune::{Env, Key, KeyEvent, Mods, Runtime};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

const ROW: &str = "plugin-row-neuralnomads.blender";

fn activate(rt: &mut Runtime<State>, row: &rune::rune_json::Value, label: &str) {
    let node = find_by_name(row, label).unwrap_or_else(|| panic!("Missing action {label}: {row}"));
    let key = node["key"].as_str().expect("focusable action");
    rt.update(|_, tx| tx.focus(key.to_owned(), true));
    rt.frame(1.0 / 60.0);
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    rt.frame(1.0 / 60.0);
    rt.frame(1.0 / 60.0);
}

async fn next_request(http: &Http, rt: &mut Runtime<State>) -> Request {
    tokio::time::timeout(Duration::from_secs(3), async {
        let mut accept = std::pin::pin!(http.accept());
        loop {
            rt.frame(1.0 / 60.0);
            if let Ok(req) = tokio::time::timeout(Duration::from_millis(5), &mut accept).await {
                return req;
            }
        }
    })
    .await
    .expect("Status did not send the expected integration request")
}

async fn wait_for_row(rt: &mut Runtime<State>, label: &str) -> rune::rune_json::Value {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        rt.frame(1.0 / 60.0);
        let tree = rt.accessibility_json();
        if let Some(row) = find_by_key(&tree, ROW)
            && tree_contains(row, "name", label)
            && !find_by_name(row, label).is_some_and(|node| {
                node["states"]
                    .as_array()
                    .is_some_and(|states| states.iter().any(|s| s == "disabled"))
            })
        {
            return row.clone();
        }
        assert!(
            Instant::now() < deadline,
            "Missing plugin row text: {label}"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

// Hold recognition until the mounted Status panel has rendered its plugin controls.
async fn status_before_catalog(http: &Http) -> (Runtime<State>, Request) {
    let mut backend = http.backend.clone();
    backend.session = "ses_1".into();
    backend.session_directory = Some("/repo".into());
    let probe = tokio::spawn({
        let backend = backend.clone();
        async move { backend.attest_server().await }
    });
    http.accept()
        .await
        .reply(
            200,
            json!({"serverId":"ba110","apiContract":1,"capabilities":["integrations","plugin-controls"]}),
        )
        .await;
    probe.await.unwrap().unwrap();
    panels::set_for_test(panels::RightPanelCustomization {
        hidden_status_section_ids: panels::CORE_STATUS_SECTION_IDS
            .into_iter()
            .filter(|id| *id != panels::SECTION_PLUGINS)
            .map(str::to_owned)
            .collect(),
        ..Default::default()
    });
    let mut state = crate::init();
    crate::gallery::shell::fixture(&mut state);
    let launcher = state.screen.launcher_mut().unwrap();
    launcher.project.as_mut().unwrap().id = backend.workspace.clone();
    launcher.sessions[0].id = backend.session.clone();
    state.status_services.bind(&backend);
    state.status_services.online(true);
    let mut rt = Runtime::new(state, crate::view, (1400.0, 880.0), Env::new(false, 1.0));
    rt.poll = Some(crate::shell::status_services::poll);
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    let request = http.accept().await;
    assert!(
        request.header.contains("/plugin-controls?"),
        "{}",
        request.header
    );
    let plugin = json!({"id":"neuralnomads.blender","state":{"status":"active"},
        "source":{"type":"package","target":"@neuralnomads/opencode-blender"}});
    let ordinary = json!({"id":"acme-plugin","state":{"status":"active"},
        "source":{"type":"package","target":"@acme/plugin"}});
    request
        .reply(
            200,
            json!({
                "location":{"directory":"/repo"},
                "targets":[{"scope":"global","path":"/home/opencode.json"},
                           {"scope":"project","path":"/repo/opencode.json"}],
                "runtime":[plugin,ordinary], "configured":{"rules":[],"sources":[]},
                "controls":[{"id":"neuralnomads.blender","runtime":plugin,
                    "effective":"enabled","global":"enabled","project":"default"},
                    {"id":"acme-plugin","runtime":ordinary,
                    "effective":"enabled","global":"enabled","project":"default"}]
            }),
        )
        .await;
    wait_for_row(&mut rt, "neuralnomads.blender").await;
    let catalog = http.accept().await;
    assert!(
        catalog.header.contains("/integrations?"),
        "{}",
        catalog.header
    );
    (rt, catalog)
}

#[test]
fn audit_prefs_native_project_switch_waits_for_recognition() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let (mut rt, catalog) = status_before_catalog(&http).await;
        let before = rt.accessibility_json();
        let ordinary = find_by_key(&before, "plugin-switch-acme-plugin-project").unwrap();
        assert!(
            ordinary["states"]
                .as_array()
                .is_some_and(|states| states.iter().any(|s| s == "disabled")),
            "{ordinary}"
        );
        catalog.reply(200, sample_catalog("/repo", "ok", 0)).await;
        let after = wait_for_row(&mut rt, "OpenCode for Blender").await;
        for tree in [&before, &after] {
            let switch = find_by_key(tree, "plugin-switch-neuralnomads.blender-project").unwrap();
            assert!(
                switch["states"]
                    .as_array()
                    .is_some_and(|s| s.iter().any(|v| v == "disabled")),
                "{switch}"
            );
        }
    });
}

#[test]
fn audit_prefs_status_offers_inline_host_install() {
    crate::platform::block_on(async {
        for (host, action, key) in [
            ("absent", "install", "integrations.line.install"),
            ("outdated", "update", "integrations.line.update"),
        ] {
            let http = Http::new().await;
            let (mut rt, catalog) = status_before_catalog(&http).await;
            let mut snapshot = sample_catalog("/repo", host, 0);
            snapshot["integrations"][0]["status"]["host"]["action"] = json!(action);
            catalog.reply(200, snapshot).await;
            let row = wait_for_row(&mut rt, "OpenCode for Blender").await;
            activate(
                &mut rt,
                &row,
                &crate::strings::t(key).replace("{app}", "Blender"),
            );
            let tree = rt.accessibility_json();
            assert!(
                find_by_key(&tree, "integration-install-dialog").is_some(),
                "{tree}"
            );
            http.quiet().await;
        }
    });
}

#[test]
fn audit_prefs_status_shows_current_conversation_binding() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let (mut rt, catalog) = status_before_catalog(&http).await;
        catalog.reply(200, sample_catalog("/repo", "ok", 0)).await;
        wait_for_row(&mut rt, "OpenCode for Blender").await;
        let binding = next_request(&http, &mut rt).await;
        assert!(
            binding.header.contains("/blender/binding?")
                && binding.header.contains("sessionID=ses_1")
        );
        binding
            .reply(200, json!({"state":"attached","label":"scene.blend"}))
            .await;
        let row = wait_for_row(&mut rt, "scene.blend").await;
        activate(&mut rt, &row, "scene.blend");
        let detach = next_request(&http, &mut rt).await;
        assert!(detach.header.starts_with(
            "POST /api/workspaces/owned/integrations/blender/detach?directory=%2Frepo "
        ));
        assert_eq!(detach.body, json!({"sessionID":"ses_1"}));
        detach.reply(200, json!({"outcome":"detached"})).await;

        let refresh = next_request(&http, &mut rt).await;
        assert!(refresh.header.contains("/integrations?"));
        refresh.reply(200, sample_catalog("/repo", "ok", 1)).await;
        let offer = json!({"offerID":"offer_1111","label":"first.blend","protocol":"ok"});
        for _ in 0..2 {
            let request = next_request(&http, &mut rt).await;
            if request.header.contains("/binding?") {
                request.reply(200, json!({"state":"none"})).await;
            } else {
                assert!(request.header.contains("/hosts?"));
                request.reply(200, json!({"offers":[offer]})).await;
            }
        }
        let label =
            crate::strings::t("integrations.line.attachOne").replace("{document}", "first.blend");
        let row = wait_for_row(&mut rt, &label).await;
        activate(&mut rt, &row, &label);
        let probe = next_request(&http, &mut rt).await;
        assert!(probe.header.contains("/hosts?"));
        // A newly opened document must not silently replace the one the user selected.
        probe
            .reply(
                200,
                json!({"offers":[
                    {"offerID":"offer_2222","label":"second.blend","protocol":"ok"}
                ]}),
            )
            .await;
        let row = wait_for_row(&mut rt, "second.blend").await;
        activate(&mut rt, &row, "second.blend");
        let attach = next_request(&http, &mut rt).await;
        assert!(attach.header.starts_with(
            "POST /api/workspaces/owned/integrations/blender/attach?directory=%2Frepo "
        ));
        assert_eq!(
            attach.body,
            json!({"sessionID":"ses_1","offerID":"offer_2222"})
        );
        attach.reply(200, json!({"outcome":"attached"})).await;
    });
}

#[test]
fn audit_prefs_status_discards_late_binding_after_session_switch() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let (mut rt, catalog) = status_before_catalog(&http).await;
        catalog.reply(200, sample_catalog("/repo", "ok", 0)).await;
        let old = next_request(&http, &mut rt).await;
        assert!(old.header.contains("sessionID=ses_1"));
        let mut next = http.backend.clone();
        next.session = "ses_2".into();
        next.session_directory = Some("/repo".into());
        rt.update(|s, _| {
            s.screen.launcher_mut().unwrap().sessions[0].id = next.session.clone();
            s.status_services.switch_session(&next);
            s.status_services.online(true);
        });
        let _ = old
            .try_reply(200, json!({"state":"attached","label":"old.blend"}))
            .await;
        let catalog = next_request(&http, &mut rt).await;
        assert!(catalog.header.contains("/integrations?"));
        catalog.reply(200, sample_catalog("/repo", "ok", 0)).await;
        let current = next_request(&http, &mut rt).await;
        assert!(current.header.contains("sessionID=ses_2"));
        assert!(!tree_contains(
            &rt.accessibility_json(),
            "name",
            "old.blend"
        ));
        current
            .reply(200, json!({"state":"attached","label":"current.blend"}))
            .await;
        wait_for_row(&mut rt, "current.blend").await;
    });
}

#[test]
fn audit_prefs_status_catalog_failure_preserves_ordinary_project_activation_only() {
    crate::platform::block_on(async {
        for status in [200, 503] {
            let http = Http::new().await;
            let (mut rt, catalog) = status_before_catalog(&http).await;
            let unavailable = json!({
                "location":{"directory":"/repo"}, "catalog":{"state":"unavailable"},
                "integrations":[], "ambiguousSources":[]
            });
            catalog
                .reply(
                    status,
                    if status == 200 {
                        unavailable
                    } else {
                        json!({})
                    },
                )
                .await;
            let deadline = Instant::now() + Duration::from_secs(3);
            loop {
                rt.frame(1.0 / 60.0);
                let tree = rt.accessibility_json();
                let disabled = |node: &rune::rune_json::Value| {
                    node["states"]
                        .as_array()
                        .is_some_and(|states| states.iter().any(|state| state == "disabled"))
                };
                let native =
                    find_by_key(&tree, "plugin-switch-neuralnomads.blender-project").unwrap();
                assert!(disabled(native), "Unidentified native candidate: {native}");
                let ordinary = find_by_key(&tree, "plugin-switch-acme-plugin-project").unwrap();
                if !disabled(ordinary) {
                    activate(&mut rt, ordinary, ordinary["name"].as_str().unwrap());
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "Ordinary plugin blocked after {status}"
                );
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            let patch = next_request(&http, &mut rt).await;
            assert!(
                patch
                    .header
                    .starts_with("PATCH /api/workspaces/owned/plugin-controls ")
            );
            assert_eq!(patch.body["pluginId"], "acme-plugin");
            assert_eq!(patch.body["scope"], "project");
            assert_eq!(patch.body["location"]["directory"], "/repo");
            patch.reply(503, json!({})).await;
        }
    });
}

#[test]
fn audit_prefs_status_existing_document_can_detach_without_compatible_host() {
    crate::platform::block_on(async {
        for state in ["incompatible", "unsupported"] {
            let http = Http::new().await;
            let (mut rt, catalog) = status_before_catalog(&http).await;
            catalog.reply(200, sample_catalog("/repo", state, 0)).await;
            let binding = next_request(&http, &mut rt).await;
            assert!(
                binding
                    .header
                    .contains("/blender/binding?directory=%2Frepo&sessionID=ses_1 ")
            );
            binding
                .reply(200, json!({"state":"attached","label":"saved.blend"}))
                .await;
            let row = wait_for_row(&mut rt, "saved.blend").await;
            activate(&mut rt, &row, "saved.blend");
            let detach = next_request(&http, &mut rt).await;
            assert!(detach.header.starts_with(
                "POST /api/workspaces/owned/integrations/blender/detach?directory=%2Frepo "
            ));
            assert_eq!(detach.body, json!({"sessionID":"ses_1"}));
            detach.reply(200, json!({"outcome":"detached"})).await;
        }
    });
}

async fn assert_binding_unavailable(http: &Http, rt: &mut Runtime<State>) {
    let label = crate::strings::with_locale(crate::settings::app_locale(&rt.state), || {
        crate::strings::t("integrations.line.unsupported")
    });
    wait_for_row(rt, label).await;
    for _ in 0..3 {
        rt.frame(1.0 / 60.0);
        let tree = rt.accessibility_json();
        let row = find_by_key(&tree, ROW).unwrap();
        assert!(tree_contains(row, "name", label), "{row}");
        assert!(
            find_by_key(row, "integration-line-action-blender").is_none(),
            "{row}"
        );
    }
    http.quiet().await;
}

#[test]
fn audit_prefs_status_missing_host_probe_explains_unavailable_attachment() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let (mut rt, catalog) = status_before_catalog(&http).await;
        catalog.reply(200, sample_catalog("/repo", "ok", 1)).await;
        for _ in 0..2 {
            let req = next_request(&http, &mut rt).await;
            if req.header.contains("/binding?") {
                req.reply(200, json!({"state":"none"})).await;
            } else {
                assert!(req.header.contains("/hosts?"));
                req.reply(
                    200,
                    json!({"offers":[
                        {"offerID":"offer_1111","label":"first.blend","protocol":"ok"}
                    ]}),
                )
                .await;
            }
        }
        let label =
            crate::strings::t("integrations.line.attachOne").replace("{document}", "first.blend");
        let row = wait_for_row(&mut rt, &label).await;
        activate(&mut rt, &row, &label);
        let probe = next_request(&http, &mut rt).await;
        assert!(probe.header.contains("/blender/hosts?"));
        probe.reply(404, json!({"message":"Not Found"})).await;
        assert_binding_unavailable(&http, &mut rt).await;
    });
}

#[test]
fn audit_prefs_status_unsupported_detach_does_not_restore_action_on_next_frame() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let (mut rt, catalog) = status_before_catalog(&http).await;
        catalog.reply(200, sample_catalog("/repo", "ok", 0)).await;
        let binding = next_request(&http, &mut rt).await;
        assert!(binding.header.contains("/blender/binding?"));
        binding
            .reply(200, json!({"state":"attached","label":"scene.blend"}))
            .await;
        let row = wait_for_row(&mut rt, "scene.blend").await;
        activate(&mut rt, &row, "scene.blend");
        let detach = next_request(&http, &mut rt).await;
        assert!(detach.header.contains("/blender/detach?"));
        detach.reply(501, Value::Null).await;
        assert_binding_unavailable(&http, &mut rt).await;
    });
}
