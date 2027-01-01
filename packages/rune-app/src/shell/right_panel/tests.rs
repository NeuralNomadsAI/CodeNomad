use super::super::right_panel_customize::{
    SECTION_AUTOMATIONS, SECTION_BACKGROUND_PROCESSES, SECTION_GOAL, SECTION_JOBS, SECTION_MCP,
    SECTION_PERMISSIONS, SECTION_PLUGINS, SECTION_PROVIDER_USAGE, SECTION_TOKENS,
};
use super::*;
use crate::content::Usage;
use crate::files::test_http::Http;
use crate::platform;
use codenomad_client::{
    agent_api::Model,
    automations::{AutomationAction, AutomationStatus, AutomationTrigger, SessionAutomation},
};
use rune::{Env, Runtime};
use rune_theme_codenomad::layout;
use serde_json::json;

#[test]
fn status_tab_renders_background_shells_and_collapses_tokens_with_summary() {
    right_panel_customize::reset();
    platform::block_on(async {
        let http = Http::new().await;
        let mut s = crate::init();
        s.show_chat();
        s.status_services.bind(&http.backend);
        s.status_usage.bind(&http.backend);
        s.agent = Some(crate::agent::Ui::new(crate::agent::start(
            http.backend.clone(),
            s.wake.clone(),
        )));
        s.status_services.background_shells.items =
            vec![codenomad_client::background_shells::ShellInfo {
                id: "sh_demo".into(),
                command: "npm run dev -- --port 3000".into(),
                cwd: "/repo".into(),
                shell: "/bin/bash".into(),
                file: "/tmp/sh_demo.log".into(),
                status: "running".into(),
                pid: Some(42),
                exit_code: None,
                signal: None,
                metadata: Default::default(),
                started_at: Some(1_700_000_000_000),
                completed_at: None,
            }];

        let render = |s: &State, cx: &mut rune::Cx<State>| {
            layout::render(cx, |_| {
                crate::strings::with_locale("en", || view(s, 360.0, false, false))
            })
        };
        let mut rt = Runtime::new(s, render, (360.0, 640.0), Env::new(true, 1.0));
        rt.frame(0.0);

        let elements = rt.elements();
        assert!(
            elements
                .iter()
                .any(|el| el.key.as_deref() == Some("status-tokens"))
        );
        // ST11: expanded Tokens puts all 4 session chips (Input, Output, Reasoning, Cost)
        // directly on the header title row, and omits the thread total row for a standalone session.
        assert!(
            elements
                .iter()
                .any(|el| el.key.as_deref() == Some("status-session-usage-chip-3")),
            "ST11: expanded Tokens header must render 4 inline session chips (including Reasoning)"
        );
        assert!(
            elements
                .iter()
                .all(|el| el.key.as_deref() != Some("status-thread-usage")),
            "ST11: standalone session without child sessions must not render thread totals row"
        );
        assert!(
            elements
                .iter()
                .any(|el| el.key.as_deref() == Some("right-panel-customize-toggle")),
            "ST6: customize button must render in right-panel header"
        );
        assert!(
            elements
                .iter()
                .any(|el| el.key.as_deref() == Some("status-background-processes")),
            "ST2: Status tab must render Background Shells section when supported"
        );
        assert!(
            elements
                .iter()
                .any(|el| el.key.as_deref() == Some("background-shell-row-sh_demo")),
            "ST2: Background Shells section must render active shell rows"
        );
        assert!(
            elements
                .iter()
                .all(|el| el.key.as_deref() != Some("background-shells-refresh")),
            "ST18: Background Shells list must follow title directly without a standalone refresh toolbar row"
        );

        rt.update(|s, tx| {
            s.status_services.tokens_expanded = false;
            tx.instant();
        });
        rt.frame(1.0);
        let folded_elements = rt.elements();
        assert!(
            folded_elements
                .iter()
                .any(|el| el.key.as_deref() == Some("status-session-usage-strip")),
            "ST11: collapsed Tokens header must render single-line chip strip"
        );
        assert!(
            folded_elements
                .iter()
                .all(|el| el.key.as_deref() != Some("status-session-usage-chip-3")),
            "ST11: collapsed Tokens header hides Reasoning chip (only Input, Output, Cost)"
        );
        let folded_a11y = rt.accessibility_json().to_string();
        assert!(
            folded_a11y.contains("Tokens · "),
            "collapsed Tokens header should expose inline summary in accessible label: {folded_a11y}"
        );
    });
}

#[test]
fn status_tab_renders_automations_included_cost_and_respects_custom_order_and_hidden_mcp() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut s = crate::init();
        s.show_chat();
        s.status_services.bind(&http.backend);
        s.status_usage.bind(&http.backend);
        let mut agent =
            crate::agent::Ui::new(crate::agent::start(http.backend.clone(), s.wake.clone()));
        agent.models = vec![Model {
            reference: json!({"id": "gemini-4-neon", "providerID": "agy-agent"}),
            label: "agy-agent · Gemini 4 Neon".into(),
            included: true,
            limit: None,
        }];
        agent.current = Some(json!({"id": "gemini-4-neon", "providerID": "agy-agent"}));
        agent.usage = Some(Usage {
            input: 669_000,
            output: 31_000,
            reasoning: 32_000,
            cache_read: 0,
            cache_write: 0,
            cost: 0.0,
        });
        s.agent = Some(agent);

        // ST1: live + done automations
        s.status_services.automations.items = vec![
            SessionAutomation {
                id: "aut_live_1".into(),
                name: "Veille Rune Android".into(),
                status: AutomationStatus::Active,
                trigger: AutomationTrigger::Every {
                    every: "15 minutes".into(),
                    tz: None,
                },
                tz: "Europe/Paris".into(),
                action: AutomationAction::Prompt {
                    prompt: "Check".into(),
                    target_session: None,
                    target_subagent: None,
                    target_model: None,
                },
                run_count: 36,
                next_due_at: None,
                last_run_at: None,
                last_outcome: None,
                last_output: None,
                expires: None,
                timeout: None,
                state_json: None,
                running: false,
                revision: None,
                expires_local: None,
                created_at: 1000.0,
                updated_at: 2000.0,
            },
            SessionAutomation {
                id: "aut_done_1".into(),
                name: "Ancienne veille".into(),
                status: AutomationStatus::Done,
                trigger: AutomationTrigger::At {
                    at: "in 5 minutes".into(),
                    tz: None,
                },
                tz: "Europe/Paris".into(),
                action: AutomationAction::Prompt {
                    prompt: "Done".into(),
                    target_session: None,
                    target_subagent: None,
                    target_model: None,
                },
                run_count: 1,
                next_due_at: None,
                last_run_at: Some(1500.0),
                last_outcome: None,
                last_output: None,
                expires: None,
                timeout: None,
                state_json: None,
                running: false,
                revision: None,
                expires_local: None,
                created_at: 1000.0,
                updated_at: 1500.0,
            },
        ];

        // Populate one active plugin so the non-empty Plugins section renders for order verification.
        s.status_services.set_test_plugins(
            true,
            false,
            Some(codenomad_client::plugins::Snapshot {
                directory: "/repo".into(),
                controls_available: true,
                targets: Vec::new(),
                configured_sources: Vec::new(),
                configured_rules: Vec::new(),
                controls: Vec::new(),
                runtime: vec![codenomad_client::plugins::RuntimeEntry {
                    key: "p1".into(),
                    id: Some("p1".into()),
                    source: codenomad_client::plugins::RuntimeSource::Builtin,
                    gui_feature: false,
                    state: codenomad_client::plugins::RuntimeState::Active,
                }],
            }),
        );

        // ST5: custom section order (plugins before tokens) and MCP hidden
        right_panel_customize::set_for_test(right_panel_customize::RightPanelCustomization::parse(
            r#"{"statusSectionOrder":["plugins","tokens"],"hiddenStatusSectionIds":["mcp"]}"#,
        ));

        let render = |s: &State, cx: &mut rune::Cx<State>| {
            layout::render(cx, |_| {
                crate::strings::with_locale("fr", || view(s, 360.0, false, false))
            })
        };
        let mut rt = Runtime::new(s, render, (360.0, 760.0), Env::new(true, 1.0));
        rt.frame(0.0);

        let a11y = rt.accessibility_json().to_string();
        assert!(
            a11y.contains("Veille Rune Android"),
            "ST1: active automation must render: {a11y}"
        );
        assert!(
            a11y.contains("Terminées (1)"),
            "ST1: collapsible done toggle must render: {a11y}"
        );
        assert!(
            a11y.contains("Inclus"),
            "ST3: subscription model cost must render Inclus: {a11y}"
        );

        let elements = rt.elements();
        assert!(
            !elements
                .iter()
                .any(|el| el.key.as_deref() == Some("status-mcp")),
            "ST5: hidden MCP section must not render"
        );
        let plugins_idx = elements
            .iter()
            .position(|el| el.key.as_deref() == Some("status-plugins"))
            .expect("plugins section");
        let tokens_idx = elements
            .iter()
            .position(|el| el.key.as_deref() == Some("status-tokens"))
            .expect("tokens section");
        assert!(
            plugins_idx < tokens_idx,
            "ST5: customized order must place plugins before tokens in tree order: {plugins_idx} vs {tokens_idx}"
        );
        assert!(
            elements
                .iter()
                .any(|el| el.key.as_deref() == Some("status-grip-plugins")),
            "ST5: section header must expose drag/reorder grip handle"
        );
        right_panel_customize::reset();
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn status_tab_hides_empty_sections_keeps_all_customizable_and_shows_collapsed_summaries() {
    use codenomad_client::{
        automations::{AutomationAction, AutomationStatus, AutomationTrigger, SessionAutomation},
        background_shells::ShellInfo,
        plugins::{
            RuntimeEntry, RuntimeSource, RuntimeState, Snapshot as PluginSnapshot,
            mcp::{McpServer, McpSnapshot, McpState},
        },
        provider_usage::Usage,
        session_goal::{Goal, GoalStatus},
        session_jobs::{SessionJob, SessionJobKind, SessionJobStatus},
    };
    use rune::{Env, Runtime};
    use rune_theme_codenomad::layout;
    use serde_json::json;

    crate::platform::block_on(async {
        right_panel_customize::reset();
        let http = Http::new().await;
        let mut b = http.backend.clone();
        b.session = "ses_clean".into();
        b.session_directory = Some("/repo".into());
        let attest = {
            let backend = b.clone();
            tokio::spawn(async move { backend.attest_server().await })
        };
        http.accept()
            .await
            .reply(
                200,
                json!({
                    "serverId": "fixture",
                    "apiContract": 1,
                    "capabilities": [
                        codenomad_client::session_goal::CAPABILITY,
                        "conversation-permissions",
                        "provider-usage",
                        "background-shells"
                    ]
                }),
            )
            .await;
        attest.await.unwrap().unwrap();

        let mut empty = crate::init();
        empty.show_chat();
        empty.transcript_display.messages.seed_backend(b.clone());
        empty.status_services.customize.popover_open = true;
        empty.status_services.bind(&b);
        empty.status_services.online(true);
        empty.status_usage.set_test_state(
            b.clone(),
            true,
            Some(
                serde_json::from_value(json!({
                    "requestedProviderId": "acme",
                    "providerName": "Acme",
                    "supported": false,
                    "configured": true,
                    "ok": true,
                    "windows": {}
                }))
                .unwrap(),
            ),
        );
        empty.status_services.set_test_mcp(
            true,
            Some(McpSnapshot {
                directory: "/repo".into(),
                servers: Vec::new(),
            }),
        );
        empty.status_services.set_test_plugins(true, true, None);

        let render = |s: &State, cx: &mut rune::Cx<State>| {
            layout::render(cx, |_| {
                crate::strings::with_locale("en", || view(s, 360.0, false, false))
            })
        };
        let mut rt = Runtime::new(empty, render, (360.0, 900.0), Env::new(true, 1.0));
        rt.frame(0.0);
        let els = rt.elements();
        for hidden_key in [
            "status-goal",
            "status-automations",
            "status-tokens",
            "status-provider-usage",
            "status-background-processes",
            "status-mcp",
            "status-plugins",
        ] {
            assert!(
                els.iter().all(|el| el.key.as_deref() != Some(hidden_key)),
                "empty section `{hidden_key}` must stay hidden in Status tab"
            );
        }
        // Background Jobs keeps its folded disclosure trigger reachable while empty.
        assert!(
            els.iter()
                .any(|el| el.key.as_deref() == Some("status-section-header-jobs")),
            "empty Background Jobs section must keep its folded trigger reachable"
        );
        assert!(
            els.iter()
                .all(|el| el.key.as_deref() != Some("status-jobs-list")),
            "folded Background Jobs section must not mount its list"
        );
        // Customize popover still exposes Goal, Automations, and all other customizable sections.
        for section_id in [
            SECTION_GOAL,
            SECTION_AUTOMATIONS,
            SECTION_TOKENS,
            SECTION_PERMISSIONS,
            SECTION_PROVIDER_USAGE,
            SECTION_BACKGROUND_PROCESSES,
            SECTION_JOBS,
            SECTION_MCP,
            SECTION_PLUGINS,
        ] {
            let row_key = format!("customize-section-{section_id}");
            assert!(
                els.iter()
                    .any(|el| el.key.as_deref() == Some(row_key.as_str())),
                "customize popover must keep section `{section_id}` configurable even when empty"
            );
        }

        // Now populate every section and collapse them all: verify each collapsed header shows
        // its summary.
        let mut pop = crate::init();
        pop.show_chat();
        pop.transcript_display.messages.seed_backend(b.clone());
        let (mut reader, _lane) = crate::chat::reader::Reader::open();
        reader.install(false);
        pop.reader = Some(reader);
        pop.status_services.bind(&b);
        pop.status_services.online(true);
        pop.status_usage.set_test_state(
            b.clone(),
            false,
            Some(
                serde_json::from_value::<Usage>(json!({
                    "requestedProviderId": "opencode-console",
                    "providerName": "OpenCode Console",
                    "supported": true,
                    "configured": true,
                    "ok": true,
                    "windows": {
                        "5h": { "usedPercent": 42.0, "resetAt": 1800000000000.0 }
                    }
                }))
                .unwrap(),
            ),
        );
        pop.status_services.goal.expanded = false;
        pop.status_services.goal.goal = Some(Goal {
            id: "goal_1".into(),
            objective: "Ship Status cleanup".into(),
            status: GoalStatus::Active,
            rounds: 2.0,
            max_rounds: 8.0,
            reason: None,
            updated_at: 1.0,
        });
        pop.status_services.automations.expanded = false;
        pop.status_services.automations.items = vec![
            SessionAutomation {
                id: "aut_a".into(),
                name: "Watcher".into(),
                status: AutomationStatus::Active,
                trigger: AutomationTrigger::Every {
                    every: "5m".into(),
                    tz: None,
                },
                tz: "UTC".into(),
                action: AutomationAction::Prompt {
                    prompt: "Check".into(),
                    target_session: None,
                    target_subagent: None,
                    target_model: None,
                },
                run_count: 1,
                next_due_at: None,
                last_run_at: None,
                last_outcome: None,
                last_output: None,
                expires: None,
                timeout: None,
                state_json: None,
                running: false,
                revision: None,
                expires_local: None,
                created_at: 1.0,
                updated_at: 1.0,
            },
            SessionAutomation {
                id: "aut_d".into(),
                name: "Finished".into(),
                status: AutomationStatus::Done,
                trigger: AutomationTrigger::At {
                    at: "2026-12-01T00:00:00Z".into(),
                    tz: None,
                },
                tz: "UTC".into(),
                action: AutomationAction::Shell {
                    command: "echo done".into(),
                },
                run_count: 1,
                next_due_at: None,
                last_run_at: None,
                last_outcome: None,
                last_output: None,
                expires: None,
                timeout: None,
                state_json: None,
                running: false,
                revision: None,
                expires_local: None,
                created_at: 1.0,
                updated_at: 1.0,
            },
        ];
        pop.status_services.background_shells.expanded = false;
        pop.status_services.background_shells.items = vec![ShellInfo {
            id: "sh_1".into(),
            command: "npm run dev".into(),
            cwd: "/repo".into(),
            shell: "/bin/bash".into(),
            file: "/tmp/sh_1.log".into(),
            status: "running".into(),
            pid: Some(11),
            exit_code: None,
            signal: None,
            metadata: serde_json::Map::from_iter([("sessionID".into(), json!("ses_clean"))]),
            started_at: Some(1_700_000_000_000),
            completed_at: None,
        }];
        pop.status_services.jobs.expanded = false;
        pop.status_services.jobs.snapshot = Some(vec![SessionJob {
            id: "job_1".into(),
            session_id: "ses_clean".into(),
            kind: SessionJobKind::Subagent,
            status: SessionJobStatus::Running,
            title: Some("Audit".into()),
            started_ms: 1_700_000_000_000,
            completed_ms: None,
            progress: None,
        }]);
        pop.status_services.set_test_mcp(
            false,
            Some(McpSnapshot {
                directory: "/repo".into(),
                servers: vec![
                    McpServer {
                        name: "docs".into(),
                        title: None,
                        integration_id: None,
                        status: McpState::Running,
                    },
                    McpServer {
                        name: "db".into(),
                        title: None,
                        integration_id: None,
                        status: McpState::Stopped,
                    },
                ],
            }),
        );
        pop.status_services.set_test_plugins(
            false,
            false,
            Some(PluginSnapshot {
                directory: "/repo".into(),
                controls_available: true,
                targets: Vec::new(),
                configured_sources: Vec::new(),
                configured_rules: Vec::new(),
                controls: Vec::new(),
                runtime: vec![RuntimeEntry {
                    key: "p1".into(),
                    id: Some("p1".into()),
                    source: RuntimeSource::Package {
                        target: "@acme/alpha".into(),
                        version: Some("1.0.0".into()),
                        revision: None,
                        outdated: false,
                        updating: false,
                    },
                    gui_feature: false,
                    state: RuntimeState::Active,
                }],
            }),
        );
        pop.status_permissions.set_test_expanded(false);

        let mut rt2 = Runtime::new(pop, render, (360.0, 900.0), Env::new(true, 1.0));
        rt2.frame(0.0);
        let els2 = rt2.elements();

        // Collapsed Usage shows its compact first quota bar in the header.
        assert!(
            els2.iter()
                .any(|el| el.key.as_deref() == Some("status-usage-header-quota-bar")),
            "collapsed Usage header must display the compact quota bar"
        );

        // Collapsed Goal shows its pill + rounds summary.
        assert!(
            els2.iter()
                .any(|el| el.key.as_deref() == Some("status-goal-collapsed-summary")),
            "collapsed Goal header must display status pill + rounds"
        );

        // Verify every collapsed header exposes its summary.
        for (section_key, section_id, expected_summary) in [
            ("status-automations", SECTION_AUTOMATIONS, "1"),
            (
                "status-background-processes",
                SECTION_BACKGROUND_PROCESSES,
                "1 Running",
            ),
            ("status-jobs", SECTION_JOBS, "1 running"),
            ("status-mcp", SECTION_MCP, "1/2"),
            ("status-plugins", SECTION_PLUGINS, "1"),
        ] {
            assert!(
                els2.iter().any(|el| el.key.as_deref() == Some(section_key)),
                "missing section `{section_key}`"
            );
            let summary_row_key = format!("status-section-summary-{section_id}");
            let summary_row = els2
                .iter()
                .find(|el| el.key.as_deref() == Some(summary_row_key.as_str()))
                .unwrap_or_else(|| panic!("missing summary row `{summary_row_key}`"));
            let summary_prefix = format!("{}/", summary_row.path);
            let summary = els2
                .iter()
                .find(|el| el.path.starts_with(&summary_prefix) && el.text.is_some())
                .unwrap_or_else(|| panic!("missing collapsed summary text in `{section_key}`"));
            assert!(
                summary
                    .text
                    .as_deref()
                    .is_some_and(|text| text.contains(expected_summary)),
                "`{section_key}` summary {:?} must contain `{expected_summary}`",
                summary.text
            );
        }
        right_panel_customize::reset();
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn selecting_script_tab_closes_customization_popover() {
    let mut s = crate::init();
    let mut backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9898/").unwrap();
    backend.workspace = "ws-1".into();
    backend.session = "ses-1".into();
    s.panel_scripts.attach(Some(&backend));
    let pkg = codenomad_client::panel_scripts::Package {
        id: "neuralnomads.audit".into(),
        name: "Audit Panel".into(),
        version: "0.1.0".into(),
        api_version: 1,
        digest: "d1".into(),
        author: "NeuralNomadsAI".into(),
        license: "MIT".into(),
        repository: "https://github.com/NeuralNomadsAI/CodeNomad-Panels".into(),
        description: String::new(),
        permissions: vec!["session.context".into()],
        enabled: true,
        integration_id: None,
        plugin_id: None,
    };
    let modules = vec![(
        "init.js".to_owned(),
        "const ui = require('@rune/ui'); module.exports = { render() { return ui.text('Audit'); } };"
            .to_owned(),
    )];
    s.panel_scripts.start_for_test(&pkg, modules, &s.wake);

    let mut tx = Tx::default();
    s.status_services.customize.popover_open = true;
    select_tab(&mut s, &TabEntry::Script(pkg.id.clone()), &mut tx);
    assert_eq!(
        s.panel_scripts.active.as_deref(),
        Some("neuralnomads.audit")
    );
    assert!(!s.status_services.customize.popover_open);

    // Selecting a detached script tab also closes customization without stealing right-panel focus.
    crate::panel_scripts::detach_active(&mut s, &mut tx);
    assert_eq!(s.panel_scripts.active, None);
    s.status_services.customize.popover_open = true;
    select_tab(&mut s, &TabEntry::Script(pkg.id), &mut tx);
    assert_eq!(s.panel_scripts.active, None);
    assert!(!s.status_services.customize.popover_open);
}

#[test]
fn new_workspace_tab_opens_first_visible_core_tab_and_keeps_explicit_choice() {
    right_panel_customize::reset();
    let mut s = crate::init();
    crate::gallery::shell::fixture(&mut s);
    let project = s.screen.launcher().unwrap().project.clone().unwrap();
    s.workspace = Some(workspace::Ui::new());
    workspace::opened(&mut s, &project);
    assert_eq!(effective_active_tab(&s), RightPanelTab::Status);

    right_panel_customize::set_for_test(right_panel_customize::RightPanelCustomization::parse(
        r#"{"tabOrder":["files","status"]}"#,
    ));
    assert_eq!(effective_active_tab(&s), RightPanelTab::Files);

    workspace::set_right_panel_tab(&mut s, RightPanelTab::Status);
    assert_eq!(effective_active_tab(&s), RightPanelTab::Status);
    right_panel_customize::reset();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn first_enabled_running_script_activates_until_core_tab_is_selected_or_detached() {
    right_panel_customize::reset();
    right_panel_customize::set_for_test(right_panel_customize::RightPanelCustomization::parse(
        r#"{"tabOrder":["neuralnomads.audit","status","files"]}"#,
    ));
    let mut s = crate::init();
    crate::gallery::shell::fixture(&mut s);
    let project = s.screen.launcher().unwrap().project.clone().unwrap();
    s.workspace = Some(workspace::Ui::new());
    workspace::opened(&mut s, &project);
    let mut backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9899/").unwrap();
    backend.workspace = "ws-1".into();
    backend.session = "ses-1".into();
    s.panel_scripts.attach(Some(&backend));
    let pkg = codenomad_client::panel_scripts::Package {
        id: "neuralnomads.audit".into(),
        name: "Audit Panel".into(),
        version: "0.1.0".into(),
        api_version: 1,
        digest: "d1".into(),
        author: "NeuralNomadsAI".into(),
        license: "MIT".into(),
        repository: "https://github.com/NeuralNomadsAI/CodeNomad-Panels".into(),
        description: String::new(),
        permissions: vec!["session.context".into()],
        enabled: true,
        integration_id: None,
        plugin_id: None,
    };
    let modules = vec![(
        "init.js".to_owned(),
        "const ui = require('@rune/ui'); module.exports = { render() { return ui.text('Audit'); } };"
            .to_owned(),
    )];
    s.panel_scripts.start_for_test(&pkg, modules, &s.wake);

    sync_default_script(&mut s);
    assert_eq!(
        s.panel_scripts.active.as_deref(),
        Some("neuralnomads.audit")
    );

    let mut tx = Tx::default();
    crate::panel_scripts::detach_active(&mut s, &mut tx);
    sync_default_script(&mut s);
    assert_eq!(s.panel_scripts.active, None);

    s.panel_scripts.close_detached();
    select_tab(&mut s, &TabEntry::Core(RightPanelTab::Status), &mut tx);
    sync_default_script(&mut s);
    assert_eq!(s.panel_scripts.active, None);
    assert_eq!(
        workspace::saved_right_panel_tab(&s),
        Some(RightPanelTab::Status)
    );
    right_panel_customize::reset();
}
