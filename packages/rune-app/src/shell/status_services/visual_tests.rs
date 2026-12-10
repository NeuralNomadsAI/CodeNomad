use super::*;
use crate::{files::test_http::Http, strings::t};
use codenomad_client::plugins::mcp::{McpServer, McpSnapshot, McpState};
use rune::{Env, Runtime, Tx, col};
use rune_theme_codenomad::{
    git_panel,
    layout::{self, Layout},
    shell,
};
use serde_json::json;
use std::time::{Duration, Instant};

fn render_with_refs(s: &State, cx: &mut rune::Cx<State>) -> El {
    layout::render(cx, |_| {
        col()
            .full_width()
            .full_height()
            .children(view(s))
            .child(col().inset_surface().key("ref-inset"))
            .child(col().secondary_surface().key("ref-secondary"))
            .child(col().field_surface().key("ref-field"))
            .child(git_panel::note("ref-muted", "status").key("ref-muted"))
            .child(rune_theme_codenomad::feedback::inline_error("ref-error").key("ref-error"))
            .child(shell::panel_title("ref-title").key("ref-title"))
            .child(rune_theme_codenomad::chip::status_badge("ref-badge").key("ref-badge"))
    })
}

#[test]
fn status_services_cards_surfaces_geometry_errors_and_tooltips_in_both_themes() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.session_directory = Some("/repo/app".into());

        // Fetch one real Plugins snapshot via HTTP fixture covering control, failed runtime,
        // pending source, and managed system-attention entry.
        let mut loader = crate::init();
        loader.status_services.bind(&backend);
        loader.status_services.online(true);
        loader.status_services.show(true);
        loader.status_services.plugins.expanded = true;
        let mut tx = Tx::default();
        let _ = loader
            .status_services
            .plugins
            .poll(10.0, &loader.reads, &loader.wake, &mut tx);
        let rev = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        http.accept()
            .await
            .reply(
                200,
                json!({
                    "location": { "directory": "/repo/app" },
                    "targets": [
                        { "scope": "global", "path": "/home/u/.config/opencode/opencode.json", "exists": true, "expectedRevision": rev },
                        { "scope": "project", "path": "/repo/app/opencode.json", "exists": true, "expectedRevision": rev }
                    ],
                    "runtime": [
                        {
                            "key": "acme-plugin",
                            "id": "acme-plugin",
                            "source": { "type": "package", "target": "@acme/plugin", "version": "1.2.3", "outdated": false },
                            "features": { "server": true },
                            "state": { "status": "active" }
                        },
                        {
                            "key": "broken-runtime",
                            "id": "broken-runtime",
                            "source": { "type": "local", "path": "/repo/app/plugins/broken.js" },
                            "features": { "server": true },
                            "state": { "status": "failed", "error": "SyntaxError: unexpected token" }
                        }
                    ],
                    "configured": {
                        "rules": [],
                        "sources": [
                            {
                                "scope": "global",
                                "path": "/home/u/.config/opencode/opencode.json",
                                "target": "@acme/plugin",
                                "entryIndex": 0,
                                "hasOptions": false,
                                "pluginId": "acme-plugin",
                                "expectedRevision": rev
                            },
                            {
                                "scope": "global",
                                "path": "/home/u/.config/opencode/opencode.json",
                                "target": "@acme/pending@2.0.0",
                                "entryIndex": 1,
                                "hasOptions": false,
                                "expectedRevision": rev
                            }
                        ]
                    },
                    "controls": [
                        {
                            "id": "acme-plugin",
                            "builtin": false,
                            "orphan": false,
                            "effective": "enabled",
                            "global": "enabled",
                            "project": "default",
                            "runtime": {
                                "key": "acme-plugin",
                                "id": "acme-plugin",
                                "source": { "type": "package", "target": "@acme/plugin", "version": "1.2.3", "outdated": false },
                                "features": { "server": true },
                                "state": { "status": "active" }
                            }
                        },
                        {
                            "id": "codenomad.memory",
                            "managedBy": "codenomad",
                            "builtin": false,
                            "effective": "disabled",
                            "global": "default",
                            "project": "disabled",
                            "controllingRule": {
                                "selector": "codenomad.memory",
                                "enabled": false,
                                "scope": "project",
                                "path": "/repo/app/opencode.json"
                            }
                        }
                    ]
                }),
            )
            .await;
        let deadline = Instant::now() + Duration::from_secs(3);
        while loader.status_services.plugins.snapshot.is_none() {
            assert!(
                Instant::now() < deadline,
                "timed out loading plugin fixture"
            );
            let _ = loader
                .status_services
                .plugins
                .poll(10.0, &loader.reads, &loader.wake, &mut tx);
            std::thread::sleep(Duration::from_millis(5));
        }
        let plugin_snap = loader.status_services.plugins.snapshot.clone().unwrap();

        let mcp_snap = McpSnapshot {
            directory: "/repo/app".into(),
            servers: vec![
                McpServer {
                    name: "docs-server".into(),
                    title: None,
                    integration_id: None,
                    status: McpState::Running,
                },
                McpServer {
                    name: "failing-mcp-with-very-long-identifier".into(),
                    title: None,
                    integration_id: None,
                    status: McpState::Error(Some("connection refused".into())),
                },
                McpServer {
                    name: "org/linear".into(),
                    title: Some("Linear".into()),
                    integration_id: Some("mcp_deadbeef12345678".into()),
                    status: McpState::NeedsAuth(Some("OAuth token expired".into())),
                },
                McpServer {
                    name: "org/github".into(),
                    title: None,
                    integration_id: None,
                    status: McpState::Pending,
                },
            ],
        };

        for dark in [false, true] {
            crate::strings::with_locale("en", || {
                // 1) Empty MCP & unsupported Plugins states stay hidden in Status.
                let mut empty_state = crate::init();
                empty_state.status_services.bind(&backend);
                empty_state.status_services.online(true);
                empty_state.status_services.mcp.expanded = true;
                empty_state.status_services.mcp.snapshot = Some(McpSnapshot {
                    directory: "/repo/app".into(),
                    servers: Vec::new(),
                });
                empty_state.status_services.plugins.expanded = true;
                empty_state.status_services.plugins.unsupported = true;

                let mut rt = Runtime::new(
                    empty_state,
                    render_with_refs,
                    (340.0, 600.0),
                    Env::new(dark, 1.0),
                );
                rt.frame(0.0);
                let nodes = rt.elements();
                assert!(
                    nodes
                        .iter()
                        .all(|node| node.key.as_deref() != Some("status-mcp")),
                    "empty MCP section must stay hidden in dark={dark}"
                );
                assert!(
                    nodes
                        .iter()
                        .all(|node| node.key.as_deref() != Some("status-plugins")),
                    "unsupported Plugins section must stay hidden in dark={dark}"
                );

                // 2) Populated MCP + Plugins cards, errors, badges, switches, and Add form.
                let mut state = crate::init();
                state.status_services.bind(&backend);
                state.status_services.online(true);
                state.status_services.mcp.expanded = true;
                state.status_services.mcp.failed = true;
                state.status_services.mcp.snapshot = Some(mcp_snap.clone());
                state.status_services.plugins.expanded = true;
                state.status_services.plugins.snapshot = Some(plugin_snap.clone());
                state.status_services.plugins.add_open = true;
                state.status_services.plugins.add_error =
                    Some(t("instanceServiceStatus.plugins.sources.errors.invalidSpec").to_owned());

                let mut rt =
                    Runtime::new(state, render_with_refs, (340.0, 960.0), Env::new(dark, 1.0));
                rt.frame(0.0);
                let nodes = rt.elements();
                let find = |key: &str| {
                    nodes
                        .iter()
                        .find(|node| node.key.as_deref() == Some(key))
                        .unwrap_or_else(|| panic!("missing `{key}` in dark={dark}"))
                };
                let ref_inset = find("ref-inset");
                let ref_secondary = find("ref-secondary");
                let ref_field = find("ref-field");
                let ref_error = find("ref-error");
                let ref_title = find("ref-title");
                let ref_badge = find("ref-badge");

                // MCP cards use square secondary surface, tooltips, switches, and error tones.
                for key in [
                    "mcp-row-docs-server",
                    "mcp-row-failing-mcp-with-very-long-identifier",
                ] {
                    let card = find(key);
                    assert_eq!(
                        card.fill, ref_secondary.fill,
                        "{key} must use secondary surface"
                    );
                    assert_eq!(card.radius, 0.0, "{key} must keep square corners");
                }
                let failing_row = find("mcp-row-failing-mcp-with-very-long-identifier");
                assert!(
                    failing_row.help.as_deref().is_some_and(|help| {
                        help.contains("failing-mcp-with-very-long-identifier")
                            && help.contains("connection refused")
                    }),
                    "MCP error row tooltip must keep full name and error: {:?}",
                    failing_row.help
                );
                let mcp_err = find("mcp-error-failing-mcp-with-very-long-identifier");
                assert_eq!(mcp_err.role, "alert");
                assert_eq!(mcp_err.text_color, ref_error.text_color);
                assert_eq!(find("mcp-load-error").role, "alert");
                assert_eq!(find("mcp-load-error").text_color, ref_error.text_color);
                assert_eq!(find("mcp-switch-docs-server").role, "switch");
                let linear_row = find("mcp-row-org/linear");
                assert!(
                    linear_row.help.as_deref().is_some_and(|help| {
                        help.contains("Linear")
                            && help.contains("org/linear")
                            && help.contains("OAuth token expired")
                    }),
                    "MCP needs_auth row tooltip must keep title, name, and error: {:?}",
                    linear_row.help
                );
                assert_eq!(find("mcp-signin-org/linear").role, "button");
                assert!(find("mcp-status-org/linear").text_color.is_some());
                assert!(find("mcp-status-org/github").text_color.is_some());

                // Plugins scope labels use muted ink and remain visible beside the refresh action.
                let refresh = find("plugins-refresh");
                let scope_global = find("plugins-scope-global");
                let scope_project = find("plugins-scope-project");
                assert_eq!(scope_global.text_color, ref_title.text_color);
                assert_eq!(scope_project.text_color, ref_title.text_color);
                assert!(
                    scope_global.target[2] > 0.0 && scope_project.target[2] > 0.0,
                    "scope labels must not collapse to zero width: global={:?} project={:?}",
                    scope_global.target,
                    scope_project.target
                );
                assert!(
                    scope_global.target[0] >= refresh.target[0] + refresh.target[2]
                        && scope_project.target[0]
                            >= scope_global.target[0] + scope_global.target[2],
                    "scope labels must sit to the right of plugins-refresh without overlap"
                );

                // Plugins rows share square surface-secondary matching Solid plugin-controls.css (BA26).
                for key in [
                    "plugin-row-acme-plugin",
                    "plugin-rt-broken-runtime",
                    "plugin-src-@acme/pending@2.0.0",
                ] {
                    let card = find(key);
                    assert_eq!(
                        card.fill, ref_secondary.fill,
                        "{key} must use secondary surface"
                    );
                    assert_eq!(card.radius, 0.0, "{key} must keep square corners");
                }
                // System attention and add form cards keep square inset surface.
                for key in ["plugins-system-attention", "plugins-add-card"] {
                    let card = find(key);
                    assert_eq!(card.fill, ref_inset.fill, "{key} must use inset surface");
                    assert_eq!(card.radius, 0.0, "{key} must keep square corners");
                }

                // Add form input uses field surface distinct from inset card, and error uses alert ink.
                let spec_input = find("plugins-add-spec");
                assert_eq!(spec_input.fill, ref_field.fill);
                assert_ne!(spec_input.fill, ref_inset.fill);
                assert_eq!(find("plugins-add-error").role, "alert");
                assert_eq!(find("plugins-add-error").text_color, ref_error.text_color);

                // System attention row carries tooltip details.
                let sys_row = find("plugin-sys-id:codenomad.memory");
                assert!(
                    sys_row
                        .help
                        .as_deref()
                        .is_some_and(|help| help.contains("/repo/app/opencode.json")),
                    "system attention row must expose config path tooltip: {:?}",
                    sys_row.help
                );

                // ST19: Plugin switches use compact 32×20 geometry with circular thumb and green
                // active fill for plain plugins (without dark thumb border).
                let plugin_sw = find("plugin-switch-acme-plugin-global");
                assert_eq!(plugin_sw.role, "switch");
                assert!(
                    (plugin_sw.rect[2] - 32.0).abs() <= 0.5
                        && (plugin_sw.rect[3] - 20.0).abs() <= 0.5,
                    "ST19: compact plugin switch must be 32×20, got {:?}",
                    plugin_sw.rect
                );
                let sw_prefix = format!("{}/", plugin_sw.path);
                let sw_parts: Vec<_> = nodes
                    .iter()
                    .filter(|n| n.path.starts_with(&sw_prefix))
                    .collect();
                assert!(
                    sw_parts.iter().any(|n| n.key.as_deref() == Some("control")
                        && (n.rect[2] - 32.0).abs() <= 0.5
                        && (n.rect[3] - 20.0).abs() <= 0.5
                        && (n.radius - 10.0).abs() <= 0.5
                        && n.fill.g > n.fill.r
                        && n.fill.g > n.fill.b),
                    "ST19: active plain-plugin switch must render green 32×20 capsule track: {:?}",
                    sw_parts
                        .iter()
                        .map(|n| (n.key.as_deref(), n.rect, n.radius, n.fill))
                        .collect::<Vec<_>>()
                );
                assert!(
                    sw_parts.iter().any(|n| n.key.as_deref() == Some("thumb")
                        && (n.rect[2] - 16.0).abs() <= 0.5
                        && (n.rect[3] - 16.0).abs() <= 0.5
                        && (n.radius - 8.0).abs() <= 0.5),
                    "ST19: active plain-plugin switch must render 16px circular thumb: {:?}",
                    sw_parts
                        .iter()
                        .map(|n| (n.key.as_deref(), n.rect, n.radius, n.fill))
                        .collect::<Vec<_>>()
                );

                // Pending source renders chip-radius status badge.
                let pending_card = find("plugin-src-@acme/pending@2.0.0");
                assert!(
                    nodes.iter().any(|n| {
                        n.path.starts_with(&pending_card.path)
                            && n.role == "status"
                            && n.radius == ref_badge.radius
                            && n.radius > 0.0
                    }),
                    "pending source must render a chip-radius status badge"
                );

                // Failed runtime renders semantic error alert inside its row card.
                let broken_card = find("plugin-rt-broken-runtime");
                assert!(
                    nodes.iter().any(|n| {
                        n.path.starts_with(&broken_card.path)
                            && n.role == "alert"
                            && n.text_color == ref_error.text_color
                    }),
                    "failed runtime row must render error status in semantic error ink"
                );

                // Plugin scope switches expose switch role.
                assert_eq!(find("plugin-switch-acme-plugin-global").role, "switch");
                assert_eq!(find("plugin-switch-acme-plugin-project").role, "switch");
                // ST4: compact overflow trigger (`…`) replaces sprawling inline package/remove buttons.
                assert_eq!(find("plugin-actions-ctrl:acme-plugin").role, "button");
                assert!(
                    nodes
                        .iter()
                        .all(|n| n.key.as_deref() != Some("plugin-pkg-@acme/plugin")),
                    "package action must stay inside overflow menu when closed"
                );
            });
        }
    });
}

#[test]
fn plugins_view_displays_integration_name_state_line_and_green_switches() {
    crate::platform::block_on(async {
        use codenomad_client::settings::integrations::{
            CatalogState, CatalogStatus, HostState, HostStatus, IntegrationApp, IntegrationFamily,
            IntegrationPlugin, IntegrationScope, IntegrationStatus, IntegrationView,
            IntegrationsSnapshot, PluginRuntime, RuntimeState as IntState,
        };
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.session_directory = Some("/repo/app".into());

        let mut s = crate::init();
        s.status_services.bind(&backend);
        s.status_services.online(true);
        s.status_services.plugins.expanded = true;
        s.status_services.plugins.snapshot = Some(codenomad_client::plugins::Snapshot {
            directory: "/repo/app".into(),
            controls_available: true,
            targets: vec![
                codenomad_client::plugins::ControlTarget {
                    scope: codenomad_client::plugins::Scope::Global,
                    path: "/home/u/.config/opencode/opencode.json".into(),
                    exists: true,
                    expected_revision: Some("rev-1".into()),
                },
                codenomad_client::plugins::ControlTarget {
                    scope: codenomad_client::plugins::Scope::Project,
                    path: "/repo/app/opencode.json".into(),
                    exists: true,
                    expected_revision: None,
                },
            ],
            runtime: vec![codenomad_client::plugins::RuntimeEntry {
                key: "neuralnomads.blender".into(),
                managed_by_codenomad: false,
                id: Some("neuralnomads.blender".into()),
                source: codenomad_client::plugins::RuntimeSource::Package {
                    target: "git+https://github.com/NeuralNomadsAI/opencode-integrations#blender"
                        .into(),
                    version: Some("0.5.0".into()),
                    revision: None,
                    outdated: false,
                    updating: false,
                },
                gui_feature: false,
                state: codenomad_client::plugins::RuntimeState::Active,
            }],
            configured_rules: Vec::new(),
            configured_sources: vec![codenomad_client::plugins::ConfiguredSource {
                target: "git+https://github.com/NeuralNomadsAI/opencode-integrations#affinity"
                    .into(),
                scope: codenomad_client::plugins::ConfigScope::Global,
                path: Some("/home/u/.config/opencode/opencode.json".into()),
                entry_index: 0,
                plugin_id: Some("neuralnomads.affinity".into()),
                managed_by_codenomad: false,
                expected_revision: Some("rev-1".into()),
            }],
            controls: vec![
                codenomad_client::plugins::ActivationControl {
                    id: "neuralnomads.affinity".into(),
                    managed_by_codenomad: false,
                    builtin: false,
                    orphan: false,
                    effective: codenomad_client::plugins::ScopeRuleState::Enabled,
                    global: codenomad_client::plugins::ScopeRuleState::Enabled,
                    project: codenomad_client::plugins::ScopeRuleState::Default,
                    controlling_rule: None,
                    runtime: None,
                },
                codenomad_client::plugins::ActivationControl {
                    id: "neuralnomads.godot".into(),
                    managed_by_codenomad: false,
                    builtin: false,
                    orphan: false,
                    effective: codenomad_client::plugins::ScopeRuleState::Enabled,
                    global: codenomad_client::plugins::ScopeRuleState::Enabled,
                    project: codenomad_client::plugins::ScopeRuleState::Default,
                    controlling_rule: None,
                    runtime: None,
                },
                codenomad_client::plugins::ActivationControl {
                    id: "neuralnomads.blender".into(),
                    managed_by_codenomad: false,
                    builtin: false,
                    orphan: false,
                    effective: codenomad_client::plugins::ScopeRuleState::Enabled,
                    global: codenomad_client::plugins::ScopeRuleState::Enabled,
                    project: codenomad_client::plugins::ScopeRuleState::Default,
                    controlling_rule: None,
                    runtime: Some(codenomad_client::plugins::RuntimeEntry {
                        key: "neuralnomads.blender".into(),
                        managed_by_codenomad: false,
                        id: Some("neuralnomads.blender".into()),
                        source: codenomad_client::plugins::RuntimeSource::Package {
                            target:
                                "git+https://github.com/NeuralNomadsAI/opencode-integrations#blender"
                                    .into(),
                            version: Some("0.5.0".into()),
                            revision: None,
                            outdated: false,
                            updating: false,
                        },
                        gui_feature: false,
                        state: codenomad_client::plugins::RuntimeState::Active,
                    }),
                },
            ],
        });
        s.status_services.plugins.integrations = Some(IntegrationsSnapshot {
            directory: "/repo/app".into(),
            catalog_state: CatalogState::Fresh,
            fetched_at: None,
            ambiguous_sources: Vec::new(),
            integrations: vec![
                IntegrationView {
                    id: "blender".into(),
                    display_name: "OpenCode for Blender".into(),
                    family: IntegrationFamily::Native,
                    summary: Default::default(),
                    app: IntegrationApp {
                        name: "Blender".into(),
                        versions: None,
                    },
                    docs: Some("https://github.com/NeuralNomadsAI/opencode-integrations/tree/main/integrations/blender".into()),
                    catalog_status: CatalogStatus::Stable,
                    configured: true,
                    plugin: IntegrationPlugin {
                        declared: true,
                        runtime: Some(PluginRuntime::Loaded),
                        runtime_id: Some("neuralnomads.blender".into()),
                    },
                    ambiguous: false,
                    scopes: vec![IntegrationScope::Global],
                    configured_sources: Vec::new(),
                    configured_rules: Vec::new(),
                    version: Some("0.5.0".into()),
                    outdated: false,
                    state: IntState::Ok,
                    status: Some(IntegrationStatus {
                        version: "0.5.0".into(),
                        host: Some(HostStatus {
                            state: HostState::Unknown,
                            part_version: None,
                            expected_range: None,
                            app_version: None,
                            action: None,
                        }),
                        connection: None,
                        notices: Vec::new(),
                    }),
                },
                IntegrationView {
                    id: "affinity".into(),
                    display_name: "OpenCode for Affinity".into(),
                    family: IntegrationFamily::Native,
                    summary: Default::default(),
                    app: IntegrationApp {
                        name: "Affinity".into(),
                        versions: None,
                    },
                    docs: None,
                    catalog_status: CatalogStatus::Preview,
                    configured: true,
                    plugin: IntegrationPlugin {
                        declared: true,
                        runtime: None,
                        runtime_id: Some("neuralnomads.affinity".into()),
                    },
                    ambiguous: false,
                    scopes: vec![IntegrationScope::Global],
                    configured_sources: vec![
                        codenomad_client::settings::integrations::ConfiguredSourceRef {
                            scope: IntegrationScope::Global,
                            entry_index: 0,
                            expected_revision: Some("rev-1".into()),
                        },
                    ],
                    configured_rules: Vec::new(),
                    version: None,
                    outdated: false,
                    state: IntState::Inactive,
                    status: None,
                },
                IntegrationView {
                    id: "godot".into(),
                    display_name: "OpenCode for Godot".into(),
                    family: IntegrationFamily::Native,
                    summary: Default::default(),
                    app: IntegrationApp {
                        name: "Godot".into(),
                        versions: None,
                    },
                    docs: None,
                    catalog_status: CatalogStatus::Preview,
                    configured: true,
                    plugin: IntegrationPlugin {
                        declared: true,
                        runtime: None,
                        runtime_id: Some("neuralnomads.godot".into()),
                    },
                    ambiguous: false,
                    scopes: vec![IntegrationScope::Global],
                    configured_sources: Vec::new(),
                    configured_rules: Vec::new(),
                    version: None,
                    outdated: false,
                    state: IntState::Inactive,
                    status: None,
                },
            ],
        });

        let mut rt = Runtime::new(
            s,
            |s, cx| {
                layout::render(cx, |_| {
                    crate::strings::with_locale("fr", || col().full_width().children(view(s)))
                })
            },
            (360.0, 640.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let a11y = rt.accessibility_json().to_string();
        assert!(a11y.contains("OpenCode for Blender"), "{a11y}");
        assert!(a11y.contains("Blender fermé"), "{a11y}");
        assert!(a11y.contains("OpenCode for Affinity"), "{a11y}");
        assert!(a11y.contains("Non chargée"), "{a11y}");
        assert!(
            !a11y.contains("OpenCode for Godot"),
            "uncorrelated integration must not be guessed by name: {a11y}"
        );
        assert!(a11y.contains("neuralnomads.godot"), "{a11y}");
        assert!(a11y.contains("GLOBAL"), "{a11y}");
        assert!(a11y.contains("PROJET"), "{a11y}");
    });
}
