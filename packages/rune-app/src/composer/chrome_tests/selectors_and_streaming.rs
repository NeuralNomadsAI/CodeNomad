use super::{chat_runtime, click, holding_backend, node, press_key};
use crate::{Phase, State, strings::t};
use rune::{Key, KeyEvent, Mods, Runtime, rune_json::Value};
use serde_json::json;
use std::sync::Arc;

#[test]
fn idle_stop_is_disabled_and_footer_selectors_drive_model_and_thinking_variant() {
    use crate::agent_api::Model;

    fn has_state(node: &Value, expected: &str) -> bool {
        node["states"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|st| st == expected)
    }

    fn collect_option_names(tree: &Value, out: &mut Vec<String>) {
        if tree["role"] == "list-box-option"
            && let Some(name) = tree["name"].as_str()
        {
            out.push(name.to_owned());
        }
        if let Some(children) = tree["children"].as_array() {
            for child in children {
                collect_option_names(child, out);
            }
        }
    }

    fn focused_key(rt: &Runtime<State>) -> Option<String> {
        rt.elements()
            .into_iter()
            .find(|el| el.focused)
            .and_then(|el| el.key)
    }

    fn make_agent() -> crate::agent::Ui {
        let backend = holding_backend();
        let mut ui = crate::agent::Ui::new(crate::agent::start(backend, Arc::new(|| {})));
        ui.known = true;
        ui.online = true;
        ui.fixture_ready();
        ui.models = vec![
            Model {
                reference: json!({"id": "claude-opus", "providerID": "anthropic"}),
                label: "anthropic · Claude Opus".into(),
                included: false,
                limit: None,
            },
            Model {
                reference: json!({"id": "claude-opus", "providerID": "anthropic", "variant": "high"}),
                label: "anthropic · Claude Opus · high".into(),
                included: false,
                limit: None,
            },
            Model {
                reference: json!({"id": "claude-opus", "providerID": "anthropic", "variant": "low"}),
                label: "anthropic · Claude Opus · low".into(),
                included: false,
                limit: None,
            },
        ];
        ui.current = Some(json!({"id": "claude-opus", "providerID": "anthropic"}));
        ui
    }

    let (mut rt, _rx) = chat_runtime((1280.0, 800.0));
    rt.update(|s, _| {
        s.agent = Some(make_agent());
    });
    rt.frame(0.0);

    // Stop button stays present in the footer and is disabled while idle.
    let tree = rt.accessibility_json();
    let stop_node = node(&tree, "composer-stop").expect("idle stop button");
    assert!(
        has_state(stop_node, "disabled"),
        "stop button must be disabled while idle: {stop_node}"
    );
    let model_node = node(&tree, "composer-model-selector").expect("model selector");
    assert_eq!(model_node["role"], "button");
    let thinking_node = node(&tree, "composer-thinking-selector").expect("thinking selector");
    assert_eq!(thinking_node["role"], "combo-box");
    assert!(!has_state(thinking_node, "expanded"));

    // Keyboard Down on Thinking combobox opens the menu with ordered variant options,
    // and Escape closes it while keeping focus on the trigger.
    rt.update(|_, tx| tx.focus("composer-thinking-selector", true));
    rt.frame(0.0);
    press_key(&mut rt, Key::Down);
    let open_tree = rt.accessibility_json();
    let expanded_thinking = node(&open_tree, "composer-thinking-selector").expect("thinking open");
    assert!(has_state(expanded_thinking, "expanded"));
    let mut options = Vec::new();
    collect_option_names(&open_tree, &mut options);
    assert_eq!(
        options,
        vec![
            t("thinkingSelector.variant.default").to_owned(),
            "high".to_owned(),
            "low".to_owned()
        ]
    );

    press_key(&mut rt, Key::Escape);
    let closed_tree = rt.accessibility_json();
    assert!(!has_state(
        node(&closed_tree, "composer-thinking-selector").expect("thinking closed"),
        "expanded"
    ));
    assert_eq!(
        focused_key(&rt).as_deref(),
        Some("composer-thinking-selector")
    );

    // Tab dismisses an open Thinking menu instead of leaving the popup dangling when focus leaves.
    press_key(&mut rt, Key::Down);
    assert!(has_state(
        node(&rt.accessibility_json(), "composer-thinking-selector").expect("thinking reopened"),
        "expanded"
    ));
    press_key(&mut rt, Key::Tab);
    assert!(!has_state(
        node(&rt.accessibility_json(), "composer-thinking-selector")
            .expect("thinking closed on tab"),
        "expanded"
    ));

    // Keyboard Enter opens, Down moves to "high", Enter commits the variant and disables selectors while in flight.
    rt.update(|_, tx| tx.focus("composer-thinking-selector", true));
    rt.frame(0.0);
    press_key(&mut rt, Key::Enter);
    press_key(&mut rt, Key::Down);
    press_key(&mut rt, Key::Enter);
    let committed_tree = rt.accessibility_json();
    let committed_thinking =
        node(&committed_tree, "composer-thinking-selector").expect("thinking committed");
    assert!(!has_state(committed_thinking, "expanded"));
    assert!(has_state(committed_thinking, "disabled"));
    assert!(has_state(
        node(&committed_tree, "composer-model-selector").expect("model disabled while busy"),
        "disabled"
    ));

    // Model selector toggles the real model picker once idle again and exposes expanded state.
    rt.update(|s, _| {
        if let Some(agent) = s.agent.as_mut() {
            agent.busy = false;
            agent.fixture_ready();
        }
    });
    rt.frame(0.0);
    click(&mut rt, "composer-model-selector");
    let picker_tree = rt.accessibility_json();
    assert!(has_state(
        node(&picker_tree, "composer-model-selector").expect("model expanded"),
        "expanded"
    ));

    // Outside click on Thinking dismisses the floating Model popover; clicking Thinking again opens it.
    rt.update(|s, _| {
        if let Some(agent) = s.agent.as_mut() {
            agent.fixture_ready();
        }
    });
    rt.frame(0.0);
    click(&mut rt, "composer-thinking-selector");
    assert!(!has_state(
        node(&rt.accessibility_json(), "composer-model-selector")
            .expect("model closed by outside click"),
        "expanded"
    ));
    click(&mut rt, "composer-thinking-selector");
    let switched_tree = rt.accessibility_json();
    assert!(!has_state(
        node(&switched_tree, "composer-model-selector").expect("model closed by thinking"),
        "expanded"
    ));
    assert!(has_state(
        node(&switched_tree, "composer-thinking-selector").expect("thinking reopened"),
        "expanded"
    ));
    click(&mut rt, "composer-more:trigger");
    assert!(!has_state(
        node(&rt.accessibility_json(), "composer-thinking-selector").expect("thinking dismissed"),
        "expanded"
    ));
    click(&mut rt, "composer-more:trigger");
    let more_tree = rt.accessibility_json();
    assert!(
        node(&more_tree, "composer-more:item:shell").is_none(),
        "More menu must match Solid and not invent a shell-mode item"
    );

    // Dismiss More menu and enter shell mode via `!` in an empty composer: disables thinking selector.
    press_key(&mut rt, Key::Escape);
    rt.update(|_, tx| tx.focus("input", true));
    rt.frame(0.0);
    press_key(&mut rt, Key::Text("!".into()));
    let shell_tree = rt.accessibility_json();
    assert_eq!(
        node(&shell_tree, "input").expect("composer input")["description"],
        t("promptInput.overlay.shellModeActive")
    );
    let shell_thinking =
        node(&shell_tree, "composer-thinking-selector").expect("thinking in shell mode");
    assert!(!has_state(shell_thinking, "expanded"));
    assert!(!has_state(shell_thinking, "disabled"));

    // Outside shell mode, Thinking stays enabled with its Default option even when no extra variants exist.
    rt.update(|s, _| {
        s.composer.exit_shell_mode();
        if let Some(agent) = s.agent.as_mut() {
            agent.models.drain(1..);
        }
    });
    rt.frame(0.0);
    let single_tree = rt.accessibility_json();
    let single_thinking =
        node(&single_tree, "composer-thinking-selector").expect("thinking with default only");
    assert!(!has_state(single_thinking, "disabled"));
    click(&mut rt, "composer-thinking-selector");
    let single_open = rt.accessibility_json();
    let mut single_options = Vec::new();
    collect_option_names(&single_open, &mut single_options);
    assert_eq!(
        single_options,
        vec![t("thinkingSelector.variant.default").to_owned()]
    );
}

#[test]
fn ba108_streaming_can_change_agent_thinking_and_available_models() {
    use crate::{agent::Job, agent_api::Action};
    use codenomad_client::prompt_catalogue::Named;

    let active = json!({"id": "legacy", "providerID": "a"});
    let available = json!({"id": "active", "providerID": "b"});
    let (handle, jobs, _results) = crate::agent::Handle::test_with_jobs();
    let mut agent = crate::agent::Ui::new(handle);
    agent.fixture_ready();
    agent.running = true;
    agent.current = Some(active.clone());
    agent.current_agent = Some("build".into());
    agent.agents = ["build", "plan"]
        .into_iter()
        .map(|id| Named {
            id: id.into(),
            name: id.into(),
            description: String::new(),
            primary: true,
            model: None,
        })
        .collect();
    let high = json!({"id": "active", "providerID": "b", "variant": "high"});
    let hidden = json!({"id": "hidden", "providerID": "b"});
    agent.models = [available.clone(), high.clone(), hidden.clone()]
        .into_iter()
        .map(|reference| crate::agent_api::Model {
            reference,
            label: "Available".into(),
            included: false,
            limit: None,
        })
        .collect();
    let (mut rt, _) = chat_runtime((1280.0, 800.0));
    rt.update(|s, _| {
        s.agent = Some(agent);
        s.phase = Phase::Streaming;
        crate::settings::fixture_config_doc(
            s,
            json!({"settings": {"modelVisibility": {"b": {"hiddenModelIds": ["hidden"]}}}}),
        );
    });
    rt.frame(0.0);
    assert!(matches!(jobs.try_recv(), Ok(Job::Read(..))));

    click(&mut rt, "composer-agent-selector");
    click(&mut rt, "agent-option-plan");
    assert!(matches!(jobs.try_recv(), Ok(Job::Act(Action::Agent(id), _)) if id == "plan"));

    let open = |rt: &mut Runtime<State>| {
        rt.update(|s, _| s.agent.as_mut().unwrap().busy = false);
        rt.frame(0.0);
        click(rt, "composer-model-selector");
        assert!(matches!(jobs.try_recv(), Ok(Job::Read(..))));
        rt.update(|s, _| s.agent.as_mut().unwrap().fixture_ready());
        rt.frame(0.0);
    };
    open(&mut rt);
    let unavailable_key = format!("model-{active}");
    let available_key = format!("model-{available}");
    let tree = rt.accessibility_json();
    assert!(
        node(&tree, &unavailable_key).unwrap()["states"]
            .as_array()
            .unwrap()
            .iter()
            .any(|state| state == "disabled")
    );
    click(&mut rt, &unavailable_key);
    assert!(jobs.try_recv().is_err());
    assert!(rt.find("composer-model-menu").is_some());
    assert!(rt.find(&format!("model-{hidden}")).is_none());
    let modified_enter = KeyEvent {
        key: Key::Enter,
        mods: Mods {
            shift: true,
            ..Mods::default()
        },
    };
    rt.key(modified_enter.clone());
    rt.key_up(modified_enter);
    rt.frame(0.02);
    assert!(jobs.try_recv().is_err());
    assert!(rt.find("composer-model-menu").is_some());
    let plain_enter = KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    };
    rt.key(plain_enter.clone());
    rt.key_up(plain_enter);
    rt.frame(0.02);
    assert!(matches!(jobs.try_recv(), Ok(Job::PickModel(model, _, _)) if model == available));
    assert!(rt.find("composer-model-menu").is_none());
    assert!(
        rt.elements()
            .iter()
            .any(|el| { el.focused && el.key.as_deref() == Some("composer-model-selector") })
    );

    open(&mut rt);
    click(&mut rt, &available_key);
    assert!(matches!(jobs.try_recv(), Ok(Job::PickModel(model, _, _)) if model == available));
    assert!(rt.find("composer-model-menu").is_none());
    rt.update(|s, _| {
        let agent = s.agent.as_mut().unwrap();
        agent.busy = false;
        agent.current = Some(available.clone());
    });
    rt.frame(0.0);
    click(&mut rt, "composer-thinking-selector");
    click(&mut rt, "thinking-option-1");
    assert!(matches!(jobs.try_recv(), Ok(Job::Act(Action::Model(model), _)) if model == high));
    assert!(rt.state.phase == Phase::Streaming);
}

#[test]
fn agent_menu_filters_by_description_and_commits_on_enter() {
    use codenomad_client::prompt_catalogue::Named;

    let (mut rt, _rx) = chat_runtime((960.0, 640.0));
    let (handle, jobs_rx, _results_tx) = crate::agent::Handle::test_with_jobs();
    let mut ui = crate::agent::Ui::new(handle);
    ui.fixture_ready();
    ui.current_agent = Some("build".into());
    ui.agents = vec![
        Named {
            id: "build".into(),
            name: "Build".into(),
            description: "Default coding agent".into(),
            primary: true,
            model: None,
        },
        Named {
            id: "plan".into(),
            name: "Plan".into(),
            description: "Read-only planning mode".into(),
            primary: true,
            model: None,
        },
    ];
    rt.update(|s, _| s.agent = Some(ui));
    rt.frame(0.02);

    click(&mut rt, "composer-agent-selector");
    assert!(rt.find("composer-agent-menu").is_some());
    assert!(rt.find("agent-search").is_some());
    assert!(
        rt.elements()
            .iter()
            .any(|el| el.text.as_deref() == Some("Read-only planning mode"))
    );

    for ch in "planning".chars() {
        press_key(&mut rt, Key::Text(ch.to_string()));
    }
    assert!(rt.find("agent-option-build").is_none());
    assert!(rt.find("agent-option-plan").is_some());
    press_key(&mut rt, Key::Enter);
    assert!(rt.find("composer-agent-menu").is_none());
    let mut chosen = None;
    while let Ok(job) = jobs_rx.try_recv() {
        if let crate::agent::Job::Act(crate::agent_api::Action::Agent(id), _) = job {
            chosen = Some(id);
        }
    }
    assert_eq!(chosen.as_deref(), Some("plan"));
}
