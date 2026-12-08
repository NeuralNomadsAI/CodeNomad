use super::{integration_layers, plugins::ADD_TRIGGER, view};
use crate::{State, files::test_http::Http, strings::t};
use codenomad_client::transport::WorkspaceEvent;
use rune::{Cx, El, Env, Key, KeyEvent, Mods, Runtime, Tx, col};
use rune_theme_codenomad::{
    layout::{self, Layout},
    status_panel,
};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

const LOCAL_TRIGGER: &str = "plugin-actions-ctrl:gpt6-long-context";
const LOCAL_MENU: &str = "plugin-menu-ctrl:gpt6-long-context-menu";
const HOST_TRIGGER: &str = "plugin-actions-ctrl:blender-plugin";
const HOST_MENU: &str = "plugin-menu-ctrl:blender-plugin-menu";
const HOST_ACTION: &str = "plugin-host-ctrl:blender-plugin";
const CATALOG: &str = "integration-catalog-dialog";
const CONFIRM: &str = "integration-install-dialog";
const ACCEPT: &str = "integration-confirm-install";

fn render(s: &State, cx: &mut Cx<State>) -> El {
    layout::render(cx, |_| {
        let (content, mut overlays) = status_panel::collect_overlays(&Default::default(), || {
            col()
                .full_width()
                .full_height()
                .role("region")
                .scroll(rune::ScrollSpec {
                    stick_bottom: false,
                })
                .key("status-scroll")
                .children(view(s))
        });
        integration_layers(s, &mut overlays);
        layout::with_overlays(content, overlays)
    })
}

fn poll(rt: &mut Runtime<State>, now: f64) {
    rt.update(|s, tx| {
        s.status_services.plugins.poll(now, &s.reads, &s.wake, tx);
    });
    rt.frame(now);
}

fn until(rt: &mut Runtime<State>, now: f64, ready: impl Fn(&State) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while !ready(&rt.state) {
        assert!(Instant::now() < deadline, "Status Plugins did not settle");
        poll(rt, now);
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn controls() -> Value {
    let revision = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    let local = json!({
        "key":"local", "id":"gpt6-long-context",
        "source":{"type":"local","path":"/repo/gpt6.js"},
        "state":{"status":"active"}
    });
    let package = json!({
        "key":"blender", "id":"blender-plugin",
        "source":{"type":"package","target":"@example/blender","version":"1.0.0"},
        "state":{"status":"active"}
    });
    json!({
        "location":{"directory":"/repo"},
        "targets":[{"scope":"global","path":"/home/opencode.json","exists":true,"expectedRevision":revision},
                   {"scope":"project","path":"/repo/opencode.json","exists":true,"expectedRevision":revision}],
        "runtime":[local, package],
        "configured":{"rules":[],"sources":[
            {"scope":"global","path":"/home/opencode.json","target":"file:///repo/gpt6.js","entryIndex":0,"pluginId":"gpt6-long-context","expectedRevision":revision},
            {"scope":"global","path":"/home/opencode.json","target":"@example/blender","entryIndex":1,"pluginId":"blender-plugin","expectedRevision":revision}
        ]},
        "controls":[
            {"id":"gpt6-long-context","effective":"enabled","global":"enabled","project":"default","runtime":local},
            {"id":"blender-plugin","effective":"enabled","global":"enabled","project":"default","runtime":package}
        ]
    })
}

fn catalog() -> Value {
    json!({
        "location":{"directory":"/repo"},"catalog":{"state":"fresh"},
        "integrations":[
            {"id":"blender","displayName":"Blender integration","family":"native","app":{"name":"Blender"},
                "docs":"https://github.com/NeuralNomadsAI/opencode-integrations/tree/main/integrations/blender",
                "catalogStatus":"stable","configured":true,"plugin":{"declared":true,"runtime":"loaded","runtimeId":"blender-plugin"},
                "state":"ok","status":{"version":"1.0.0","host":{"state":"absent","action":"install"},"connection":{"offers":0}}},
            {"id":"godot","displayName":"Godot integration","family":"native","app":{"name":"Godot"},
                "catalogStatus":"stable","configured":false,"plugin":{"declared":false},"state":"absent"},
            {"id":"figma","displayName":"Figma integration","family":"api","app":{"name":"Figma"},
                "catalogStatus":"stable","configured":false,"plugin":{"declared":false},"state":"absent"}
        ]
    })
}

async fn setup(http: &Http) -> Runtime<State> {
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
            json!({
                "serverId":"ba110","apiContract":1,"capabilities":["integrations"]
            }),
        )
        .await;
    attestation.await.unwrap().unwrap();

    let mut state = crate::init();
    state.status_services.bind(&backend);
    state.status_services.online(true);
    state.status_services.show(true);
    let mut rt = Runtime::new(state, render, (800.0, 620.0), Env::new(true, 1.0));
    poll(&mut rt, 1.0);
    reconcile(http, &mut rt, 1.0).await;
    rt
}

async fn reconcile(http: &Http, rt: &mut Runtime<State>, now: f64) {
    let controls_read = http.accept().await;
    assert!(
        controls_read.header.contains("/plugin-controls?"),
        "{}",
        controls_read.header
    );
    controls_read.reply(200, controls()).await;
    until(rt, now, |s| s.status_services.plugins.catalog_reading());
    let integration_read = http.accept().await;
    assert!(
        integration_read.header.contains("/integrations?"),
        "{}",
        integration_read.header
    );
    integration_read.reply(200, catalog()).await;
    until(rt, now, |s| {
        s.status_services.plugins.integrations_writable()
    });
}

async fn reply_session_location(http: &Http) {
    reply_session_location_at(http, "/repo").await;
}

async fn reply_session_location_at(http: &Http, directory: &str) {
    let session = http.accept().await;
    assert!(
        session.header.contains("/instance/api/session/session "),
        "{}",
        session.header
    );
    session
        .reply(
            200,
            json!({"data":{"id":"session","location":{"directory":directory}}}),
        )
        .await;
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

fn press(rt: &mut Runtime<State>, key: Key, now: f64) {
    rt.key(KeyEvent {
        key,
        mods: Mods::default(),
    });
    rt.frame(now);
    rt.frame(now);
}

fn click(rt: &mut Runtime<State>, key: &str, now: f64) {
    let (x, y) = rt
        .find(key)
        .unwrap_or_else(|| panic!("{key}: {}", rt.accessibility_json()));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(now);
    rt.frame(now);
}

fn focused(rt: &Runtime<State>, key: &str) -> bool {
    rt.elements()
        .iter()
        .any(|e| e.focused && e.key.as_deref() == Some(key))
}

fn plugins_heading_focused(rt: &Runtime<State>) -> bool {
    rt.elements().iter().any(|e| {
        e.focused
            && e.key.as_deref() == Some("trigger")
            && e.path.contains("status-section-header-plugins")
    })
}

fn open_menu(rt: &mut Runtime<State>, trigger: &str, now: f64) {
    rt.update(|_, tx: &mut Tx| tx.focus(trigger, true));
    rt.frame(now);
    press(rt, Key::Enter, now);
}

#[test]
fn plus_opens_floating_choices_and_catalog_installs_by_id() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut rt = setup(&http).await;
        open_menu(&mut rt, ADD_TRIGGER, 1.0);
        let tree = rt.accessibility_json();
        let menu = node(&tree, "plugin-menu-add-menu").unwrap();
        assert_eq!(menu["role"], "menu");
        assert_eq!(
            node(menu, "plugins-add-integration").unwrap()["name"],
            t("integrations.add")
        );
        assert_eq!(
            node(menu, "plugins-add-plugin").unwrap()["name"],
            t("instanceServiceStatus.plugins.sources.addPlugin")
        );
        assert!(
            node(
                node(&tree, "status-scroll").unwrap(),
                "plugin-menu-add-menu"
            )
            .is_none()
        );
        click(&mut rt, "plugins-add-plugin", 1.0);
        assert!(node(&rt.accessibility_json(), "plugins-add-spec").is_some());

        for dismiss in ["escape", "outside", "button"] {
            open_menu(&mut rt, ADD_TRIGGER, 1.0);
            click(&mut rt, "plugins-add-integration", 1.0);
            let tree = rt.accessibility_json();
            let dialog = node(&tree, CATALOG).unwrap();
            assert_eq!(dialog["name"], t("integrations.catalog.title"));
            assert!(node(dialog, "integration-catalog-blender").is_none());
            assert!(node(dialog, "integration-catalog-godot").is_some());
            assert!(node(dialog, "integration-catalog-figma").is_some());
            match dismiss {
                "escape" => press(&mut rt, Key::Escape, 1.0),
                "outside" => {
                    rt.pointer_down(3.0, 3.0);
                    rt.pointer_up(3.0, 3.0);
                    rt.frame(1.0);
                }
                _ => click(&mut rt, "integration-catalog-close", 1.0),
            }
            assert!(
                node(&rt.accessibility_json(), CATALOG).is_none(),
                "{dismiss}"
            );
            assert!(focused(&rt, ADD_TRIGGER), "{dismiss}");
        }

        open_menu(&mut rt, ADD_TRIGGER, 1.0);
        click(&mut rt, "plugins-add-integration", 1.0);
        click(&mut rt, "integration-install-godot", 1.0);
        assert!(focused(&rt, "integration-confirm-cancel"));
        click(&mut rt, ACCEPT, 1.0);
        http.quiet().await;
        poll(&mut rt, 1.7);
        click(&mut rt, ACCEPT, 1.7);
        let request = http.accept().await;
        assert!(request.header.starts_with(
            "POST /api/workspaces/owned/integrations/godot/install?directory=%2Frepo "
        ));
        assert_eq!(request.body, json!({"scope":"global"}));
        assert!(node(&rt.accessibility_json(), CATALOG).is_none());
        assert!(focused(&rt, ADD_TRIGGER));
        request
            .reply(
                200,
                json!({"scope":"global","spec":"@example/godot","reloadPending":true}),
            )
            .await;
        until(&mut rt, 1.8, |s| s.status_services.plugins.reading());
        let pending_key = "plugin-src-@example/godot";
        assert!(
            node(&rt.accessibility_json(), pending_key)
                .unwrap()
                .to_string()
                .contains(t("instanceServiceStatus.plugins.sources.pendingLabel"))
        );
        let mut controls = controls();
        let revision = controls["targets"][0]["expectedRevision"].clone();
        controls["configured"]["sources"].as_array_mut().unwrap().push(json!({
            "scope":"global","path":"/home/opencode.json","target":"@example/godot","entryIndex":2,"expectedRevision":revision
        }));
        controls["configured"]["sources"].as_array_mut().unwrap().push(json!({
            "scope":"global","path":"/home/opencode.json","target":"@example/unrelated","entryIndex":3,"expectedRevision":revision
        }));
        let mut catalog = catalog();
        catalog["integrations"][1]["configured"] = json!(true);
        catalog["integrations"][1]["plugin"]["declared"] = json!(true);
        catalog["integrations"][1]["plugin"]["runtime"] = json!("loaded");
        catalog["integrations"][1]["state"] = json!("ok");
        catalog["integrations"][1]["configuredSources"] = json!([{
            "scope":"global","entryIndex":2,"expectedRevision":revision
        }]);
        http.accept().await.reply(200, controls).await;
        until(&mut rt, 1.8, |s| {
            s.status_services.plugins.catalog_reading()
        });
        let integration_read = http.accept().await;
        let tree = rt.accessibility_json();
        assert!(
            node(&tree, pending_key)
                .unwrap()
                .to_string()
                .contains(t("instanceServiceStatus.plugins.sources.pendingLabel"))
        );
        assert!(node(&tree, "plugin-src-@example/unrelated").is_some());
        integration_read.reply(200, catalog).await;
        until(&mut rt, 1.8, |s| {
            s.status_services.plugins.integrations_writable()
        });
        let tree = rt.accessibility_json();
        assert!(
            node(&tree, pending_key)
                .unwrap()
                .to_string()
                .contains(t("instanceServiceStatus.plugins.sources.pendingLabel"))
        );
        http.quiet().await;
    });
}

#[test]
fn disabled_integration_joins_only_its_verified_package_declaration() {
    use codenomad_client::{
        plugins::{ConfigScope, ConfiguredRule, ScopeRuleState},
        settings::integrations::{ConfiguredSourceRef, IntegrationScope, RuntimeState},
    };
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut rt = setup(&http).await;
        rt.update(|s, _| {
            let panel = &mut s.status_services.plugins;
            let snap = panel.snapshot.as_mut().unwrap();
            snap.runtime
                .retain(|r| r.id.as_deref() != Some("blender-plugin"));
            let control = snap
                .controls
                .iter_mut()
                .find(|c| c.id == "blender-plugin")
                .unwrap();
            control.runtime = None;
            control.global = ScopeRuleState::Disabled;
            control.effective = ScopeRuleState::Disabled;
            let source = &mut snap.configured_sources[1];
            source.plugin_id = None;
            snap.configured_rules.push(ConfiguredRule {
                selector: control.id.clone(),
                enabled: false,
                scope: source.scope,
                path: source.path.clone(),
                entry_index: 2,
            });
            let association = ConfiguredSourceRef {
                scope: IntegrationScope::Global,
                entry_index: 1,
                expected_revision: source.expected_revision.clone(),
            };
            let entry = &mut panel.integrations.as_mut().unwrap().integrations[0];
            entry.plugin.runtime = None;
            entry.plugin.runtime_id = None;
            entry.state = RuntimeState::Inactive;
            entry.version = None;
            entry.status = None;
            entry.configured_sources = vec![association.clone()];
            entry.configured_rules = vec![ConfiguredSourceRef {
                entry_index: 2,
                ..association
            }];
        });
        rt.frame(1.0);
        let tree = rt.accessibility_json();
        assert_eq!(
            node(&tree, "plugin-row-blender-plugin").unwrap()["name"],
            "Blender integration"
        );
        assert!(node(&tree, "plugin-switch-blender-plugin-global").is_some());
        assert!(node(&tree, "plugin-src-@example/blender").is_none());
        rt.update(|s, _| {
            let snap = s.status_services.plugins.snapshot.as_mut().unwrap();
            let mut inherited = snap.configured_sources[1].clone();
            inherited.scope = ConfigScope::Other;
            inherited.path = Some("/ancestor/opencode.json".into());
            snap.configured_sources.push(inherited);
        });
        rt.frame(1.0);
        assert_eq!(
            node(&rt.accessibility_json(), "plugin-src-@example/blender").unwrap()["name"],
            "@example/blender"
        );
        open_menu(&mut rt, "plugin-actions-src:@example/blender", 1.0);
        assert!(
            node(
                &rt.accessibility_json(),
                "plugin-remove-global-@example/blender"
            )
            .is_none()
        );
        press(&mut rt, Key::Escape, 1.0);
        open_menu(&mut rt, HOST_TRIGGER, 1.0);
        click(&mut rt, "plugin-remove-global-@example/blender", 1.0);
        let removal = &rt
            .state
            .status_services
            .plugins
            .confirm_remove
            .as_ref()
            .unwrap()
            .removal;
        assert_eq!(removal.entry_index, Some(1));
        assert_eq!(removal.path.as_deref(), Some("/home/opencode.json"));
        assert_eq!(removal.expected_revision, "a".repeat(64));
    });
}

#[test]
fn row_menus_keep_local_actions_and_guard_host_install_across_reconnect() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut rt = setup(&http).await;
        open_menu(&mut rt, LOCAL_TRIGGER, 1.0);
        let tree = rt.accessibility_json();
        let menu = node(&tree, LOCAL_MENU).unwrap();
        assert!(node(node(&tree, "status-scroll").unwrap(), LOCAL_MENU).is_none());
        assert!(node(menu, "plugin-remove-global-file:///repo/gpt6.js").is_some());
        assert!(node(menu, "plugin-src-refresh-ctrl:gpt6-long-context").is_some());
        press(&mut rt, Key::Escape, 1.0);
        assert!(focused(&rt, LOCAL_TRIGGER));

        rt.update(|s, _| {
            s.status_services
                .plugins
                .snapshot
                .as_mut()
                .unwrap()
                .configured_sources
                .retain(|source| source.plugin_id.as_deref() != Some("gpt6-long-context"));
        });
        rt.frame(1.0);
        open_menu(&mut rt, LOCAL_TRIGGER, 1.0);
        let tree = rt.accessibility_json();
        let menu = node(&tree, LOCAL_MENU).unwrap();
        assert!(node(menu, "plugin-remove-global-file:///repo/gpt6.js").is_none());
        assert!(node(menu, "plugin-src-refresh-ctrl:gpt6-long-context").is_some());
        press(&mut rt, Key::Escape, 1.0);

        open_menu(&mut rt, HOST_TRIGGER, 1.0);
        let tree = rt.accessibility_json();
        let menu = node(&tree, HOST_MENU).unwrap();
        let menu_text = menu.to_string();
        let docs = menu_text.find("plugin-docs-ctrl:blender-plugin").unwrap();
        let host = menu_text.find(HOST_ACTION).unwrap();
        let package = menu_text.find("plugin-pkg-@example/blender").unwrap();
        assert!(docs < host && host < package, "{menu_text}");
        assert!(
            menu_text.contains(&t("integrations.connection.noOffer").replace("{app}", "Blender"))
        );
        assert_eq!(
            node(menu, HOST_ACTION).unwrap()["name"],
            t("integrations.installHost.install")
        );
        click(&mut rt, HOST_ACTION, 1.0);
        let dialog_tree = rt.accessibility_json();
        let description = node(&dialog_tree, CONFIRM).unwrap()["description"]
            .as_str()
            .unwrap();
        assert!(description.contains("Blender integration") && description.contains("1.0.0"));

        for id in ["ses_other", "session"] {
            rt.update(|s, _| {
                s.status_services
                    .event(&WorkspaceEvent::IntegrationsChanged {
                        workspace_id: "owned".into(),
                        session_id: Some(id.into()),
                        directory: Some("/repo".into()),
                    })
            });
            rt.frame(1.0);
            assert_eq!(
                node(&rt.accessibility_json(), CONFIRM).is_some(),
                id == "ses_other"
            );
        }
        open_menu(&mut rt, HOST_TRIGGER, 1.0);
        click(&mut rt, HOST_ACTION, 1.0);

        rt.update(|s, _| s.status_services.online(false));
        rt.frame(1.1);
        assert!(node(&rt.accessibility_json(), CONFIRM).is_none());
        http.quiet().await;
        rt.update(|s, _| {
            s.status_services
                .event(&WorkspaceEvent::NativeStreamStatus {
                    workspace_id: "owned".into(),
                    connected: true,
                })
        });
        // The native stream rebind verifies the current conversation before its Location.
        poll(&mut rt, 2.0);
        reply_session_location(&http).await;
        reconcile(&http, &mut rt, 2.0).await;
        open_menu(&mut rt, HOST_TRIGGER, 2.0);
        click(&mut rt, HOST_ACTION, 2.0);
        poll(&mut rt, 2.7);
        click(&mut rt, ACCEPT, 2.7);
        let request = http.accept().await;
        assert!(request.header.starts_with(
            "POST /api/workspaces/owned/integrations/blender/install-host?directory=%2Frepo "
        ));
        assert_eq!(request.body, json!({}));
        request.reply(200, json!({"outcome":"refused"})).await;
        until(&mut rt, 2.8, |s| {
            s.status_services.plugins.catalog_reading()
        });
        let reading = http.accept().await;
        assert!(
            reading
                .header
                .starts_with("GET /api/workspaces/owned/integrations?")
        );
        let mut updated = catalog();
        updated["integrations"][0]["status"]["host"] =
            json!({"state":"outdated","action":"update"});
        reading.reply(200, updated).await;
        until(&mut rt, 2.8, |s| {
            s.status_services.plugins.integrations_writable()
        });
        assert_eq!(
            rt.state
                .status_services
                .plugins
                .integration_actions
                .take_feedback(),
            Some(("integrations.installHost.refused", true))
        );
        open_menu(&mut rt, HOST_TRIGGER, 2.8);
        assert_eq!(
            node(&rt.accessibility_json(), HOST_ACTION).unwrap()["name"],
            t("integrations.installHost.update")
        );
        press(&mut rt, Key::Escape, 2.8);
        http.quiet().await;
    });
}

#[test]
fn open_catalog_recovers_controls_and_returns_focus_across_worktree_changes() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut rt = setup(&http).await;
        open_menu(&mut rt, ADD_TRIGGER, 1.0);
        click(&mut rt, "plugins-add-integration", 1.0);
        rt.update(|s, _| s.status_services.online(false));
        rt.frame(1.1);
        press(&mut rt, Key::Escape, 1.1);
        assert!(node(&rt.accessibility_json(), CATALOG).is_none());
        assert!(plugins_heading_focused(&rt));

        rt.update(|s, _| s.status_services.online(true));
        poll(&mut rt, 2.0);
        reply_session_location(&http).await;
        reconcile(&http, &mut rt, 2.0).await;
        open_menu(&mut rt, ADD_TRIGGER, 2.0);
        click(&mut rt, "plugins-add-integration", 2.0);
        rt.update(|s, _| {
            s.status_services.online(false);
            s.status_services.online(true);
        });
        poll(&mut rt, 3.0);
        reply_session_location(&http).await;
        let controls = http.accept().await;
        assert!(controls.header.contains("/plugin-controls?"));
        controls.reply(500, json!({})).await;
        until(&mut rt, 3.0, |s| s.status_services.plugins.failed);
        let tree = rt.accessibility_json();
        let dialog = node(&tree, CATALOG).unwrap();
        assert!(node(dialog, "integrations-refresh").is_some());
        click(&mut rt, "integrations-refresh", 3.0);
        poll(&mut rt, 3.1);
        reply_session_location(&http).await;
        reconcile(&http, &mut rt, 3.1).await;
        assert!(node(&rt.accessibility_json(), "integration-install-godot").is_some());

        rt.update(|s, _| {
            s.status_services.online(false);
            s.status_services.online(true);
        });
        poll(&mut rt, 4.0);
        reply_session_location(&http).await;
        let controls = http.accept().await;
        assert!(controls.header.contains("/plugin-controls?"));
        controls.reply(501, json!({})).await;
        let native = http.accept().await;
        assert!(native.header.contains("/instance/api/plugin"));
        native.reply(501, json!({})).await;
        until(&mut rt, 4.0, |s| s.status_services.plugins.unsupported);
        assert!(node(&rt.accessibility_json(), CATALOG).is_none());
        assert!(node(&rt.accessibility_json(), "status-plugins").is_none());

        rt.update(|s, _| {
            s.status_services.online(false);
            s.status_services.online(true);
        });
        poll(&mut rt, 5.0);
        reply_session_location(&http).await;
        reconcile(&http, &mut rt, 5.0).await;
        open_menu(&mut rt, ADD_TRIGGER, 5.0);
        click(&mut rt, "plugins-add-integration", 5.0);
        rt.update(|s, _| {
            s.status_services.online(false);
            s.status_services.online(true);
        });
        poll(&mut rt, 6.0);
        reply_session_location_at(&http, "/repo/new-wt").await;
        let controls = http.accept().await;
        assert!(controls.header.contains("/plugin-controls?"));
        controls.reply(501, json!({})).await;
        let native = http.accept().await;
        assert!(native.header.contains("/instance/api/plugin"));
        native
            .reply(
                200,
                json!({"location":{"directory":"/repo/new-wt"},"data":[]}),
            )
            .await;
        until(&mut rt, 6.0, |s| {
            s.status_services
                .plugins
                .snapshot
                .as_ref()
                .is_some_and(|snapshot| snapshot.directory == "/repo/new-wt")
        });
        assert!(node(&rt.accessibility_json(), CATALOG).is_none());
        assert!(node(&rt.accessibility_json(), "status-plugins").is_none());
    });
}

#[test]
fn disabled_integration_correlates_across_windows_path_casing_and_separators() {
    use codenomad_client::{
        plugins::{ConfigScope, ConfiguredRule, ScopeRuleState},
        settings::integrations::{ConfiguredSourceRef, IntegrationScope, RuntimeState},
    };
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut rt = setup(&http).await;
        rt.update(|s, _| {
            let panel = &mut s.status_services.plugins;
            let snap = panel.snapshot.as_mut().unwrap();
            snap.targets[0].path = r"C:\Users\Admin\.config\opencode\opencode.jsonc".into();
            snap.runtime
                .retain(|r| r.id.as_deref() != Some("blender-plugin"));
            let control = snap
                .controls
                .iter_mut()
                .find(|c| c.id == "blender-plugin")
                .unwrap();
            control.runtime = None;
            control.global = ScopeRuleState::Disabled;
            control.effective = ScopeRuleState::Disabled;
            let source = &mut snap.configured_sources[1];
            source.plugin_id = None;
            source.path = Some("c:/users/admin/.config/opencode/opencode.jsonc".into());
            snap.configured_rules.push(ConfiguredRule {
                selector: control.id.clone(),
                enabled: false,
                scope: ConfigScope::Global,
                path: Some("c:/Users/ADMIN/.config/opencode/opencode.jsonc".into()),
                entry_index: 2,
            });
            let association = ConfiguredSourceRef {
                scope: IntegrationScope::Global,
                entry_index: 1,
                expected_revision: source.expected_revision.clone(),
            };
            let entry = &mut panel.integrations.as_mut().unwrap().integrations[0];
            entry.plugin.runtime = None;
            entry.plugin.runtime_id = None;
            entry.state = RuntimeState::Inactive;
            entry.version = None;
            entry.status = None;
            entry.configured_sources = vec![association.clone()];
            entry.configured_rules = vec![ConfiguredSourceRef {
                entry_index: 2,
                ..association
            }];
        });
        rt.frame(1.0);
        let tree = rt.accessibility_json();
        assert_eq!(
            node(&tree, "plugin-row-blender-plugin").unwrap()["name"],
            "Blender integration"
        );
        assert!(
            node(&tree, "plugin-src-@example/blender").is_none(),
            "Windows path casing/separator differences must not split a disabled integration into a duplicate Not confirmed row"
        );

        // POSIX paths remain case-sensitive.
        rt.update(|s, _| {
            let snap = s.status_services.plugins.snapshot.as_mut().unwrap();
            snap.targets[0].path = "/Home/admin/opencode.jsonc".into();
            snap.configured_sources[1].path = Some("/home/admin/opencode.jsonc".into());
            snap.configured_rules[0].path = Some("/home/admin/opencode.jsonc".into());
        });
        rt.frame(1.0);
        assert!(node(&rt.accessibility_json(), "plugin-src-@example/blender").is_some());
    });
}

#[test]
fn toggle_activation_refreshes_integrations_without_flicker_and_recovers_after_refresh_failure() {
    let rev_a = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    let rev_b = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut rt = setup(&http).await;

        // Start a stale integrations refresh before toggling so we also verify toggle cancels it.
        rt.update(|s, _| {
            s.status_services
                .event(&WorkspaceEvent::IntegrationsChanged {
                    workspace_id: "owned".into(),
                    session_id: None,
                    directory: Some("/repo".into()),
                });
        });
        poll(&mut rt, 1.5);
        let stale_read = http.accept().await;
        assert!(stale_read.header.contains("/integrations?"));

        // Disable Blender via toggle_activation: PATCH returns REV_B with disabled control and unlinked source.
        rt.update(|s, _| {
            s.status_services.plugins.toggle_activation(
                "blender-plugin".into(),
                codenomad_client::plugins::Scope::Global,
                false,
                false,
                &s.wake,
            );
        });
        stale_read.disconnected().await;
        let patch = http.accept().await;
        assert!(
            patch
                .header
                .starts_with("PATCH /api/workspaces/owned/plugin-controls")
        );
        let mut disabled_controls = controls();
        disabled_controls["targets"][0]["expectedRevision"] = json!(rev_b);
        disabled_controls["runtime"]
            .as_array_mut()
            .unwrap()
            .retain(|r| r["id"] != "blender-plugin");
        disabled_controls["configured"]["sources"][1]["pluginId"] = Value::Null;
        disabled_controls["configured"]["sources"][1]["expectedRevision"] = json!(rev_b);
        disabled_controls["configured"]["rules"] = json!([{
            "selector": "blender-plugin",
            "enabled": false,
            "scope": "global",
            "path": "/home/opencode.json",
            "entryIndex": 2
        }]);
        disabled_controls["controls"][1]["global"] = json!("disabled");
        disabled_controls["controls"][1]["effective"] = json!("disabled");
        disabled_controls["controls"][1]["runtime"] = Value::Null;
        patch
            .reply(
                200,
                json!({
                    "snapshot": disabled_controls,
                    "changed": true,
                    "reloadPending": false
                }),
            )
            .await;
        until(&mut rt, 2.0, |s| {
            !s.status_services.plugins.write_active && s.status_services.plugins.catalog_reading()
        });
        // Existing display snapshot is preserved while the fresh integrations read is in flight.
        assert!(rt.state.status_services.plugins.integrations.is_some());

        // First post-toggle integrations read fails (500): display snapshot is still preserved and failure is recorded.
        let failed_read = http.accept().await;
        assert!(failed_read.header.contains("/integrations?"));
        failed_read.reply(500, json!({})).await;
        until(&mut rt, 2.0, |s| {
            !s.status_services.plugins.catalog_reading()
                && s.status_services.plugins.integrations_failed
        });
        assert!(rt.state.status_services.plugins.integrations.is_some());

        // A subsequent plugin-controls reconciliation (even with identical snapshot) re-arms integrations refresh.
        rt.update(|s, _| {
            s.status_services.show(false);
            s.status_services.show(true);
        });
        poll(&mut rt, 2.5);
        let reread_controls = http.accept().await;
        assert!(reread_controls.header.contains("/plugin-controls?"));
        reread_controls.reply(200, disabled_controls).await;
        until(&mut rt, 2.5, |s| {
            !s.status_services.plugins.reading() && s.status_services.plugins.catalog_reading()
        });
        let fresh_read = http.accept().await;
        assert!(fresh_read.header.contains("/integrations?"));
        let mut disabled_catalog = catalog();
        disabled_catalog["integrations"][0]["plugin"] = json!({"declared": true});
        disabled_catalog["integrations"][0]["state"] = json!("inactive");
        disabled_catalog["integrations"][0]["status"] = Value::Null;
        disabled_catalog["integrations"][0]["configuredSources"] = json!([{
            "scope": "global", "entryIndex": 1, "expectedRevision": rev_b
        }]);
        disabled_catalog["integrations"][0]["configuredRules"] = json!([{
            "scope": "global", "entryIndex": 2, "expectedRevision": rev_b
        }]);
        fresh_read.reply(200, disabled_catalog).await;
        until(&mut rt, 2.5, |s| {
            s.status_services.plugins.integrations_writable()
        });
        let tree = rt.accessibility_json();
        assert_eq!(
            node(&tree, "plugin-row-blender-plugin").unwrap()["name"],
            "Blender integration"
        );
        assert!(
            node(&tree, "plugin-src-@example/blender").is_none(),
            "post-toggle integrations refresh must correlate REV_B and eliminate duplicate Not confirmed row"
        );
        assert_ne!(rev_a, rev_b);
        http.quiet().await;
    });
}

#[test]
fn host_install_holds_back_sse_integration_refresh_until_settled() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut rt = setup(&http).await;

        open_menu(&mut rt, HOST_TRIGGER, 1.0);
        click(&mut rt, HOST_ACTION, 1.0);
        poll(&mut rt, 1.7);
        click(&mut rt, ACCEPT, 1.7);

        let install_req = http.accept().await;
        assert!(install_req.header.starts_with(
            "POST /api/workspaces/owned/integrations/blender/install-host?directory=%2Frepo "
        ));

        // An SSE status/hosts change while install-host is unresolved must NOT trigger a premature GET /integrations.
        rt.update(|s, _| {
            s.status_services
                .event(&WorkspaceEvent::IntegrationsChanged {
                    workspace_id: "owned".into(),
                    session_id: None,
                    directory: Some("/repo".into()),
                });
        });
        poll(&mut rt, 1.8);
        assert!(
            !rt.state.status_services.plugins.catalog_reading(),
            "must hold back integrations refresh while host install is in flight"
        );
        http.quiet().await;

        install_req
            .reply(200, json!({"outcome": "installed"}))
            .await;
        until(&mut rt, 1.9, |s| {
            s.status_services.plugins.catalog_reading()
        });
        let reading = http.accept().await;
        assert!(
            reading
                .header
                .starts_with("GET /api/workspaces/owned/integrations?")
        );
        let mut updated = catalog();
        updated["integrations"][0]["status"]["host"] = json!({"state": "ok"});
        reading.reply(200, updated).await;
        until(&mut rt, 1.9, |s| {
            s.status_services.plugins.integrations_writable()
        });
        http.quiet().await;
    });
}

#[test]
fn open_catalog_recovers_unavailable_catalog_and_refresh_clears_unconfirmed_state() {
    use codenomad_client::settings::integrations::CatalogState;

    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut rt = setup(&http).await;

        // Part A: opening the catalog when the last snapshot had CatalogState::Unavailable
        // triggers a demand-driven refresh without requiring a manual Refresh click.
        rt.update(|s, _| {
            let panel = &mut s.status_services.plugins;
            panel.integrations.as_mut().unwrap().catalog_state = CatalogState::Unavailable;
        });
        open_menu(&mut rt, ADD_TRIGGER, 1.0);
        click(&mut rt, "plugins-add-integration", 1.0);
        poll(&mut rt, 1.1);
        assert!(
            rt.state.status_services.plugins.catalog_reading(),
            "opening catalog in Unavailable state must trigger a refresh"
        );
        let reading = http.accept().await;
        assert!(
            reading
                .header
                .starts_with("GET /api/workspaces/owned/integrations?")
        );
        reading.reply(200, catalog()).await;
        until(&mut rt, 1.2, |s| {
            s.status_services.plugins.catalog_writable()
        });

        // Part B: when write_unconfirmed is set (with failed == false), refresh_catalog must
        // re-read plugin-controls first rather than leaving /integrations blocked.
        rt.update(|s, _| {
            let panel = &mut s.status_services.plugins;
            panel.write_unconfirmed = true;
            panel.failed = false;
            panel.refresh_catalog();
        });
        poll(&mut rt, 2.0);
        let ctrl = http.accept().await;
        assert!(
            ctrl.header.contains("/plugin-controls?"),
            "refresh_catalog must re-read plugin-controls when write_unconfirmed is set"
        );
        ctrl.reply(200, controls()).await;
        until(&mut rt, 2.1, |s| {
            s.status_services.plugins.catalog_reading()
        });
        let ints = http.accept().await;
        assert!(ints.header.contains("/integrations?"));
        ints.reply(200, catalog()).await;
        until(&mut rt, 2.1, |s| {
            s.status_services.plugins.catalog_writable()
        });
        http.quiet().await;
    });
}
