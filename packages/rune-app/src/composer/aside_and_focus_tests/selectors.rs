use super::*;
use crate::strings::t;
use codenomad_client::prompt_catalogue::Named;
use rune_theme_codenomad::catalogue;
use serde_json::json;

#[test]
fn agent_selector_shows_subagent_badge_and_allows_selection_on_child_session() {
    let (mut rt, _rx) = chat_runtime_with_backend("http://127.0.0.1:9/", (1280.0, 800.0));
    let (mut agent, jobs_rx, confirm) = test_agent_ui();
    agent.agents = vec![
        Named {
            id: "build".into(),
            name: "Build".into(),
            description: "Default builder".into(),
            primary: true,
            model: None,
        },
        Named {
            id: "explore".into(),
            name: "Explore".into(),
            description: "Fast explorer".into(),
            primary: false,
            model: None,
        },
    ];
    agent.current_agent = Some("build".into());
    agent.directory = Some("/repo".into());

    // Root session hides subagent "Explore".
    rt.update(|s, _| s.agent = Some(agent));
    rt.frame(0.02);
    click(&mut rt, "composer-agent-selector");
    assert!(rt.find("agent-option-build").is_some());
    assert!(rt.find("agent-option-explore").is_none());
    press_key(&mut rt, Key::Escape, Mods::default());

    // Child session snapshot marks is_child, exposes subagent with badge, and commits selection.
    confirm(
        agent_api::Snapshot {
            models: None,
            current: None,
            agent: Some("build".into()),
            is_child: true,
            directory: Some("/repo".into()),
            session_known: true,
            usage: None,
            running: false,
            root_directory: None,
            permissions: None,
            forms: None,
        },
        0,
    );
    rt.frame(0.02);
    assert!(
        rt.state.agent.as_ref().is_some_and(|a| a.is_child),
        "child session snapshot must set agent.is_child"
    );

    click(&mut rt, "composer-agent-selector");
    assert!(rt.find("agent-option-explore").is_some());
    assert!(
        rt.elements()
            .iter()
            .any(|el| el.text.as_deref() == Some(t("agentSelector.badge.subagent"))),
        "subagent row must display localized subagent badge"
    );
    let tree = rt.accessibility_json();
    let explore_node = node(&tree, "agent-option-explore").expect("subagent a11y option node");
    assert!(
        explore_node["name"]
            .as_str()
            .is_some_and(|name| name.contains(t("agentSelector.badge.subagent"))),
        "subagent option accessible name must include badge, got {:?}",
        explore_node["name"]
    );

    click(&mut rt, "agent-option-explore");
    let mut chosen = None;
    while let Ok(job) = jobs_rx.try_recv() {
        match job {
            crate::agent::Job::Act(agent_api::Action::Agent(id), _)
            | crate::agent::Job::Act(agent_api::Action::AgentModel(id, _), _) => {
                chosen = Some(id);
            }
            _ => {}
        }
    }
    assert_eq!(
        chosen.as_deref(),
        Some("explore"),
        "child session must dispatch the selected subagent action"
    );
}

#[test]
fn agent_selector_recovers_sessions_stuck_with_display_name() {
    let (mut rt, _rx) = chat_runtime_with_backend("http://127.0.0.1:9/", (1280.0, 800.0));
    let (mut agent, jobs_rx, _confirm) = test_agent_ui();
    agent.agents = vec![
        Named {
            id: "build".into(),
            name: "Build".into(),
            description: "Default builder".into(),
            primary: true,
            model: None,
        },
        Named {
            id: "explore".into(),
            name: "Explore".into(),
            description: "Fast explorer".into(),
            primary: false,
            model: None,
        },
    ];
    // Session previously saved with display name "Build" must still dispatch "build" when chosen.
    agent.current_agent = Some("Build".into());
    agent.directory = Some("/repo".into());
    rt.update(|s, _| s.agent = Some(agent));
    rt.frame(0.02);

    click(&mut rt, "composer-agent-selector");
    click(&mut rt, "agent-option-build");
    let mut chosen = None;
    while let Ok(job) = jobs_rx.try_recv() {
        if let crate::agent::Job::Act(agent_api::Action::Agent(id), _)
        | crate::agent::Job::Act(agent_api::Action::AgentModel(id, _), _) = job
        {
            chosen = Some(id);
        }
    }
    assert_eq!(
        chosen.as_deref(),
        Some("build"),
        "re-selecting Build on a session saved as 'Build' must post the native 'build' id"
    );

    // Non-child session stuck with a subagent display name "Explore" keeps it selectable and repairable.
    let (mut explore_agent, explore_jobs_rx, _explore_confirm) = test_agent_ui();
    explore_agent.agents = vec![
        Named {
            id: "build".into(),
            name: "Build".into(),
            description: "Default builder".into(),
            primary: true,
            model: None,
        },
        Named {
            id: "explore".into(),
            name: "Explore".into(),
            description: "Fast explorer".into(),
            primary: false,
            model: None,
        },
    ];
    explore_agent.current_agent = Some("Explore".into());
    explore_agent.directory = Some("/repo".into());
    rt.update(|s, _| s.agent = Some(explore_agent));
    rt.frame(0.02);
    click(&mut rt, "composer-agent-selector");
    assert!(rt.find("agent-option-explore").is_some());
    click(&mut rt, "agent-option-explore");
    let mut recovered = None;
    while let Ok(job) = explore_jobs_rx.try_recv() {
        if let crate::agent::Job::Act(agent_api::Action::Agent(id), _)
        | crate::agent::Job::Act(agent_api::Action::AgentModel(id, _), _) = job
        {
            recovered = Some(id);
        }
    }
    assert_eq!(recovered.as_deref(), Some("explore"));
}

#[test]
fn model_selector_shows_friendly_names_filters_provider_slash_id_and_disables_favorites_while_searching()
 {
    crate::strings::with_locale("en", || {
        let (mut rt, _rx) = chat_runtime_with_backend("http://127.0.0.1:9/", (1280.0, 800.0));
        let (mut agent, _jobs_rx, _confirm) = test_agent_ui();
        agent
            .provider_names
            .insert("anthropic".into(), "Anthropic".into());
        agent
            .provider_names
            .insert("openai".into(), "OpenAI".into());
        agent.models = vec![
            agent_api::Model {
                reference: json!({ "providerID": "anthropic", "id": "claude-sonnet" }),
                label: "Anthropic · Claude Sonnet".into(),
                included: false,
                limit: None,
            },
            agent_api::Model {
                reference: json!({ "providerID": "openai", "id": "gpt-5" }),
                label: "OpenAI · GPT-5".into(),
                included: false,
                limit: None,
            },
        ];
        agent.current = Some(json!({ "providerID": "anthropic", "id": "claude-sonnet" }));

        rt.update(|s, _| {
            s.agent = Some(agent);
            crate::settings::toggle_favorite_model(s, "anthropic", "claude-sonnet");
        });
        rt.frame(0.02);

        // Friendly provider name and provider/id in aria-label and tooltip.
        let expected_aria = catalogue::format(
            "en",
            "modelSelector.trigger.ariaLabel",
            &[
                ("model", "Claude Sonnet"),
                ("provider", "Anthropic"),
                ("id", "anthropic/claude-sonnet"),
            ],
        );
        let tree = rt.accessibility_json();
        let trigger = node(&tree, "composer-model-selector").expect("model trigger");
        assert_eq!(trigger["name"], expected_aria);
        let tip = help(&rt, "composer-model-selector").expect("model tooltip");
        assert!(
            tip.contains("Anthropic") && tip.contains("anthropic/claude-sonnet"),
            "tooltip should include friendly provider name and full id: {tip}"
        );

        // Open picker, confirm provider_id/model_id search matches, and favorites toggle is disabled during search.
        click(&mut rt, "composer-model-selector");
        let before_search = rt.accessibility_json();
        let fav_before = node(&before_search, "model-favorites-toggle").expect("favorites toggle");
        assert!(
            !has_state(fav_before, "disabled"),
            "favorites toggle should be enabled when search is empty"
        );

        rt.update(|s, _| {
            if let Some(a) = s.agent.as_mut() {
                a.search.replace_text("openai/gpt-5");
            }
        });
        rt.frame(0.02);

        let during_search = rt.accessibility_json();
        let fav_during = node(&during_search, "model-favorites-toggle").expect("favorites toggle");
        assert!(
            has_state(fav_during, "disabled"),
            "favorites toggle must be disabled while searching"
        );
        assert!(
            rt.find(&format!(
                "model-{}",
                json!({ "providerID": "openai", "id": "gpt-5" })
            ))
            .is_some(),
            "searching by provider_id/model_id must match the model"
        );
        assert!(
            rt.find(&format!(
                "model-{}",
                json!({ "providerID": "anthropic", "id": "claude-sonnet" })
            ))
            .is_none(),
            "non-matching model should be filtered out"
        );

        // Unavailable current model shows modelSelector.unavailableModel and friendly provider name.
        rt.update(|s, _| {
            if let Some(a) = s.agent.as_mut() {
                a.picker = false;
                a.current = Some(json!({ "providerID": "openai", "id": "retired-1" }));
            }
        });
        rt.frame(0.02);
        let unavailable_name = catalogue::format(
            "en",
            "modelSelector.unavailableModel",
            &[("model", "retired-1")],
        );
        let unavailable_aria = catalogue::format(
            "en",
            "modelSelector.trigger.ariaLabel",
            &[
                ("model", unavailable_name.as_str()),
                ("provider", "OpenAI"),
                ("id", "openai/retired-1"),
            ],
        );
        assert_eq!(
            node(&rt.accessibility_json(), "composer-model-selector").unwrap()["name"],
            unavailable_aria
        );
    });
}
