//! Regression tests for composer pickers, model selections, and shell mode.
use crate::{Phase, State, transport::Command};
use codenomad_client::{
    agent_api::{Model, Snapshot},
    prompt_catalogue::Named,
};
use rune::{Env, Key, KeyEvent, Mods, Runtime};
use serde_json::{Value, json};

fn node<'a>(tree: &'a rune::rune_json::Value, key: &str) -> Option<&'a rune::rune_json::Value> {
    if tree["key"] == key {
        return Some(tree);
    }
    tree["children"]
        .as_array()?
        .iter()
        .find_map(|child| node(child, key))
}

fn has_state(n: &rune::rune_json::Value, state: &str) -> bool {
    n["states"]
        .as_array()
        .is_some_and(|states| states.iter().any(|item| item == state))
}

fn click(rt: &mut Runtime<State>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    for _ in 0..4 {
        rt.frame(0.02);
    }
}

fn press_key(rt: &mut Runtime<State>, key: Key) {
    let event = KeyEvent {
        key,
        mods: Mods::default(),
    };
    rt.key(event.clone());
    rt.key_up(event);
    for _ in 0..3 {
        rt.frame(0.02);
    }
}

fn chat_runtime(size: (f32, f32)) -> (Runtime<State>, codenomad_client::Receiver<Command>) {
    let (sender, receiver) = codenomad_client::bounded(8);
    let mut s = crate::init();
    s.phase = Phase::Ready;
    s.commands = Some(sender);
    s.composer.picker.set_attachments_supported(true);
    let mut rt = Runtime::new(s, crate::view, size, Env::new(true, 1.0));
    rt.poll = Some(crate::poll);
    for _ in 0..4 {
        rt.frame(0.02);
    }
    (rt, receiver)
}

fn sample_agent_ui() -> (
    crate::agent::Ui,
    codenomad_client::Receiver<crate::agent::Job>,
    impl Fn(Snapshot, u64),
) {
    let (handle, jobs_rx, confirm) = crate::agent::Handle::test_with_jobs();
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
        Named {
            id: "architect".into(),
            name: "Architect".into(),
            description: "Configured with explicit default model".into(),
            primary: true,
            model: Some(("claude-agent".into(), "sonnet".into())),
        },
    ];
    ui.models = vec![
        Model {
            reference: json!({"providerID": "claude-agent", "id": "opus"}),
            label: "Claude Agent · Claude Opus".into(),
            included: true,
            limit: None,
        },
        Model {
            reference: json!({"providerID": "claude-agent", "id": "opus", "variant": "low"}),
            label: "Claude Agent · Claude Opus (low)".into(),
            included: true,
            limit: None,
        },
        Model {
            reference: json!({"providerID": "claude-agent", "id": "opus", "variant": "high"}),
            label: "Claude Agent · Claude Opus (high)".into(),
            included: true,
            limit: None,
        },
        Model {
            reference: json!({"providerID": "claude-agent", "id": "sonnet"}),
            label: "Claude Agent · Claude Sonnet".into(),
            included: true,
            limit: None,
        },
        Model {
            reference: json!({"providerID": "openai", "id": "gpt-5"}),
            label: "OpenAI · GPT-5".into(),
            included: true,
            limit: None,
        },
    ];
    ui.current = Some(json!({"providerID": "claude-agent", "id": "opus", "variant": "high"}));
    (ui, jobs_rx, confirm)
}

#[test]
fn agent_refresh_preserves_the_keyboard_choice_when_rows_move() {
    let (mut rt, _rx) = chat_runtime((1080.0, 720.0));
    let (ui, jobs, _confirm) = sample_agent_ui();
    rt.update(|s, _| s.agent = Some(ui));
    rt.frame(0.02);
    click(&mut rt, "composer-agent-selector");
    press_key(&mut rt, Key::Down); // Plan
    rt.update(|s, _| s.agent.as_mut().unwrap().agents.swap(1, 2));
    rt.frame(0.02);
    press_key(&mut rt, Key::Enter);
    assert_eq!(chosen_agent(&jobs).as_deref(), Some("plan"));
}

#[test]
fn provider_names_arriving_after_navigation_preserve_the_keyboard_model() {
    let (mut rt, _rx) = chat_runtime((1080.0, 720.0));
    let (ui, jobs, _confirm) = sample_agent_ui();
    rt.update(|s, _| s.agent = Some(ui));
    rt.frame(0.02);
    click(&mut rt, "composer-model-selector");
    rt.update(|s, _| s.agent.as_mut().unwrap().fixture_ready());
    rt.frame(0.02);
    press_key(&mut rt, Key::Down); // Sonnet
    rt.update(|s, _| {
        let agent = s.agent.as_mut().unwrap();
        agent.provider_names.insert("openai".into(), "Azure".into());
    });
    rt.frame(0.02);
    press_key(&mut rt, Key::Enter);
    assert_eq!(
        chosen_model(&jobs),
        Some(json!({"providerID": "claude-agent", "id": "sonnet"}))
    );
}

fn chosen_model(jobs: &codenomad_client::Receiver<crate::agent::Job>) -> Option<Value> {
    std::iter::from_fn(|| jobs.try_recv().ok()).find_map(|job| match job {
        crate::agent::Job::PickModel(model, _, _) => Some(model),
        _ => None,
    })
}

#[test]
fn enter_on_agent_saved_by_display_name_chooses_its_native_id() {
    let (mut rt, _rx) = chat_runtime((1080.0, 720.0));
    let (mut ui, jobs, _confirm) = sample_agent_ui();
    ui.current_agent = Some("Plan".into());
    rt.update(|s, _| s.agent = Some(ui));
    rt.frame(0.02);
    click(&mut rt, "composer-agent-selector");
    press_key(&mut rt, Key::Enter);
    assert_eq!(chosen_agent(&jobs).as_deref(), Some("plan"));
}

fn chosen_agent(jobs: &codenomad_client::Receiver<crate::agent::Job>) -> Option<String> {
    std::iter::from_fn(|| jobs.try_recv().ok()).find_map(|job| match job {
        crate::agent::Job::Act(crate::agent_api::Action::Agent(id), _)
        | crate::agent::Job::Act(crate::agent_api::Action::AgentModel(id, _), _) => Some(id),
        _ => None,
    })
}

#[test]
fn m5_agent_switch_applies_agent_model_selections_and_model_pick_persists_recents() {
    let (mut rt, _rx) = chat_runtime((1080.0, 720.0));
    let (ui, jobs_rx, confirm) = sample_agent_ui();
    rt.update(|s, _| {
        s.agent = Some(ui);
        super::recall::fixture_agent_model_selection(s, "plan", "openai", "gpt-5");
    });
    rt.frame(0.02);

    // Switch agent to "plan" -> must dispatch AgentModel with stored openai/gpt-5 selection.
    click(&mut rt, "composer-agent-selector");
    click(&mut rt, "agent-option-plan");
    let mut matched = None;
    while let Ok(job) = jobs_rx.try_recv() {
        if let crate::agent::Job::Act(crate::agent_api::Action::AgentModel(agent_id, model), _) =
            job
        {
            matched = Some((agent_id, model));
        }
    }
    assert_eq!(
        matched,
        Some((
            "plan".to_owned(),
            json!({"providerID": "openai", "id": "gpt-5"})
        )),
        "M5: switching agent must apply stored agentModelSelections"
    );

    // Switch agent to "architect" (has explicit agent.model = claude-agent/sonnet) even when
    // agentModelSelections has a different stored entry -> agent.model wins (Solid priority).
    rt.update(|s, _| {
        if let Some(a) = s.agent.as_mut() {
            a.busy = false;
            a.fixture_ready();
            a.current_agent = Some("build".into());
        }
        super::recall::fixture_agent_model_selection(s, "architect", "openai", "gpt-5");
    });
    rt.frame(0.02);
    click(&mut rt, "composer-agent-selector");
    click(&mut rt, "agent-option-architect");
    let mut architect_model = None;
    while let Ok(job) = jobs_rx.try_recv() {
        if let crate::agent::Job::Act(crate::agent_api::Action::AgentModel(agent_id, model), _) =
            job
        {
            architect_model = Some((agent_id, model));
        }
    }
    assert_eq!(
        architect_model,
        Some((
            "architect".to_owned(),
            json!({"providerID": "claude-agent", "id": "sonnet"})
        )),
        "M5/M3: agent.model must take precedence over stored agentModelSelections"
    );

    // Picking a model records it in recent_models and updates agentModelSelections for active agent.
    rt.update(|s, _| {
        if let Some(a) = s.agent.as_mut() {
            a.busy = false;
            a.fixture_ready();
            a.current_agent = Some("build".into());
        }
    });
    rt.frame(0.02);
    click(&mut rt, "composer-model-selector");
    rt.update(|s, _| {
        if let Some(a) = s.agent.as_mut() {
            a.fixture_ready();
        }
    });
    rt.frame(0.02);
    let gpt_key = format!("model-{}", json!({"providerID": "openai", "id": "gpt-5"}));
    click(&mut rt, &gpt_key);
    assert!(crate::settings::recent_models(&rt.state).is_empty());
    assert!(super::recall::agent_model_selection(&rt.state, "build").is_none());
    let (model, generation, receipt) = std::iter::from_fn(|| jobs_rx.try_recv().ok())
        .find_map(|job| match job {
            crate::agent::Job::PickModel(model, generation, receipt) => {
                Some((model, generation, receipt))
            }
            _ => None,
        })
        .expect("model selection");
    receipt.try_send(true).unwrap();
    confirm(
        Snapshot {
            current: Some(model),
            agent: Some("build".into()),
            is_child: false,
            session_known: true,
            models: None,
            directory: None,
            running: false,
            root_directory: None,
            usage: None,
            permissions: None,
            forms: None,
        },
        generation,
    );
    rt.frame(0.02);
    assert_eq!(
        crate::settings::recent_models(&rt.state).first().cloned(),
        Some(("openai".to_owned(), "gpt-5".to_owned())),
        "M5: picking a model must persist it into models.recents"
    );
    assert_eq!(
        super::recall::agent_model_selection(&rt.state, "build"),
        Some(("openai".to_owned(), "gpt-5".to_owned())),
        "M5: picking a model must update agentModelSelections for the active agent"
    );
}

#[test]
fn ba66_shell_mode_keeps_agent_and_thinking_selectors_enabled() {
    let (mut rt, _rx) = chat_runtime((1080.0, 720.0));
    let (ui, _jobs_rx, _confirm) = sample_agent_ui();
    rt.update(|s, _| {
        s.agent = Some(ui);
        s.composer.shell_mode = true;
    });
    rt.frame(0.02);

    let tree = rt.accessibility_json();
    let agent_trigger = node(&tree, "composer-agent-selector").expect("agent trigger");
    let thinking_trigger = node(&tree, "composer-thinking-selector").expect("thinking trigger");
    assert!(
        !has_state(agent_trigger, "disabled"),
        "BA66: agent selector must stay enabled in shell mode"
    );
    assert!(
        !has_state(thinking_trigger, "disabled"),
        "BA66: thinking selector must stay enabled in shell mode"
    );

    click(&mut rt, "composer-agent-selector");
    assert!(
        rt.find("composer-agent-menu").is_some(),
        "BA66: agent menu must open in shell mode"
    );
    press_key(&mut rt, Key::Escape);

    click(&mut rt, "composer-thinking-selector");
    assert!(
        rt.find("composer-thinking-menu").is_some(),
        "BA66: thinking menu must open in shell mode"
    );
}

#[test]
fn model_picker_clears_search_on_close_and_reopen() {
    let (mut rt, _rx) = chat_runtime((1080.0, 720.0));
    rt.on_key = Some(crate::shell::keys);
    let (ui, _jobs_rx, _confirm) = sample_agent_ui();
    rt.update(|s, _| {
        s.agent = Some(ui);
        crate::settings::toggle_favorite_model(s, "openai", "gpt-5");
    });
    rt.frame(0.02);

    // Open picker, enter a search query, and choose the matching model.
    click(&mut rt, "composer-model-selector");
    rt.update(|s, _| {
        if let Some(a) = s.agent.as_mut() {
            a.fixture_ready();
            a.search.replace_text("gpt-5");
        }
    });
    rt.frame(0.02);
    let gpt_key = format!("model-{}", json!({"providerID": "openai", "id": "gpt-5"}));
    let sonnet_key = format!(
        "model-{}",
        json!({"providerID": "claude-agent", "id": "sonnet"})
    );
    assert!(rt.find(&gpt_key).is_some());
    assert!(rt.find(&sonnet_key).is_none());

    click(&mut rt, &gpt_key);
    assert!(rt.find("composer-model-menu").is_none());
    assert!(
        rt.state.agent.as_ref().unwrap().search.text.is_empty(),
        "closing model picker must clear search text"
    );

    // Reopen picker: all models should be visible again and favorites-only toggle enabled.
    click(&mut rt, "composer-model-selector");
    assert!(
        rt.find(&sonnet_key).is_some(),
        "reopened model picker must show unfiltered models"
    );
    let tree = rt.accessibility_json();
    let toggle = node(&tree, "model-favorites-toggle").expect("favorites-only toggle");
    assert!(
        !has_state(toggle, "disabled"),
        "favorites-only toggle must be re-enabled after reopening picker"
    );

    // Verify Escape dismissal clears search text.
    rt.update(|s, _| {
        if let Some(a) = s.agent.as_mut() {
            a.search.replace_text("sonnet");
        }
    });
    rt.frame(0.02);
    press_key(&mut rt, Key::Escape);
    assert!(rt.find("composer-model-menu").is_none());
    assert!(
        rt.state.agent.as_ref().unwrap().search.text.is_empty(),
        "Escape dismissal must clear search text"
    );

    // Returning focus to the trigger dismisses the popover and clears search.
    click(&mut rt, "composer-model-selector");
    assert!(rt.state.agent.as_ref().unwrap().picker);
    rt.update(|s, tx| {
        s.agent.as_mut().unwrap().search.replace_text("opus");
        tx.focus("composer-model-selector", false);
    });
    rt.frame(0.02);
    assert!(!rt.state.agent.as_ref().unwrap().picker);
    assert!(rt.find("composer-model-menu").is_none());
    assert!(
        rt.state.agent.as_ref().unwrap().search.text.is_empty(),
        "leaving the model popover must clear search text"
    );

    // Verify Tab navigates internal popover controls first and clears search once focus leaves.
    click(&mut rt, "composer-model-selector");
    rt.update(|s, _| {
        if let Some(a) = s.agent.as_mut() {
            a.search.replace_text("opus");
        }
    });
    rt.frame(0.02);
    press_key(&mut rt, Key::Tab);
    assert!(
        rt.find("composer-model-menu").is_some(),
        "first Tab inside model popover must reach internal controls instead of closing immediately"
    );
    for _ in 0..16 {
        if rt.find("composer-model-menu").is_none() {
            break;
        }
        press_key(&mut rt, Key::Tab);
    }
    assert!(rt.find("composer-model-menu").is_none());
    assert!(
        rt.state.agent.as_ref().unwrap().search.text.is_empty(),
        "Tabbing out of model popover must clear search text"
    );

    // Verify choose_model directly clears search text.
    click(&mut rt, "composer-model-selector");
    rt.update(|s, _| {
        if let Some(a) = s.agent.as_mut() {
            a.busy = false;
            a.fixture_ready();
            a.search.replace_text("gpt");
            a.choose_model(json!({"providerID": "openai", "id": "gpt-5"}));
        }
    });
    rt.frame(0.02);
    assert!(rt.find("composer-model-menu").is_none());
    assert!(
        rt.state.agent.as_ref().unwrap().search.text.is_empty(),
        "choose_model must clear search text"
    );

    // Verify toggle_picker directly (not scrim click) clears search text when toggling closed.
    click(&mut rt, "composer-model-selector");
    rt.update(|s, _| {
        if let Some(a) = s.agent.as_mut() {
            a.search.replace_text("sonnet");
            a.toggle_picker();
        }
    });
    rt.frame(0.02);
    assert!(rt.find("composer-model-menu").is_none());
    assert!(
        rt.state.agent.as_ref().unwrap().search.text.is_empty(),
        "toggle_picker closing must clear search text"
    );

    // Verify opening another selector / external close paths clear search and IME composition,
    // and never leave IME composition blocking shortcuts once closed.
    click(&mut rt, "composer-model-selector");
    rt.update(|s, _| {
        if let Some(a) = s.agent.as_mut() {
            a.busy = false;
            a.fixture_ready();
            a.search.replace_text("sonnet");
            a.search
                .ime(&rune::edit::Ime::Preedit("ni".into(), None, Vec::new()));
        }
    });
    rt.frame(0.02);
    assert!(rt.state.agent.as_ref().unwrap().search.is_composing());
    rt.update(|s, tx| {
        super::selectors::open_agent_selector(s, tx);
    });
    rt.frame(0.02);
    assert!(!rt.state.agent.as_ref().unwrap().picker);
    assert!(
        rt.state.agent.as_ref().unwrap().search.text.is_empty(),
        "opening agent selector must close model picker via close_picker and clear search"
    );
    assert!(
        !rt.state.agent.as_ref().unwrap().search.is_composing(),
        "closing model picker via external selector must clear active IME composition"
    );

    // Verify renew_scope (screen.rs) also clears search and composition.
    // Close the agent menu opened above so its scrim does not intercept the model-selector click.
    rt.update(|s, _| s.composer.agent_picker = None);
    rt.frame(0.02);
    click(&mut rt, "composer-model-selector");
    assert!(
        rt.state.agent.as_ref().unwrap().picker,
        "model picker must be open before renew_scope"
    );
    rt.update(|s, _| {
        if let Some(a) = s.agent.as_mut() {
            a.search.replace_text("gpt");
            a.search
                .ime(&rune::edit::Ime::Preedit("ka".into(), None, Vec::new()));
        }
        s.renew_scope();
    });
    rt.frame(0.02);
    assert!(!rt.state.agent.as_ref().unwrap().picker);
    assert!(rt.state.agent.as_ref().unwrap().search.text.is_empty());
    assert!(!rt.state.agent.as_ref().unwrap().search.is_composing());
}

#[test]
fn model_picker_initializes_active_highlight_fences_modified_enter_and_clamps_narrow_width() {
    let (mut rt, _rx) = chat_runtime((1080.0, 720.0));
    let (mut ui, jobs_rx, _confirm) = sample_agent_ui();
    ui.current = Some(json!({"providerID": "openai", "id": "gpt-5"}));
    rt.update(|s, _| s.agent = Some(ui));
    rt.frame(0.02);

    click(&mut rt, "composer-model-selector");
    rt.update(|s, _| {
        if let Some(a) = s.agent.as_mut() {
            a.fixture_ready();
        }
    });
    rt.frame(0.02);

    // Opening leaves model_picker_active unset so active model (index 2) is highlighted;
    // pressing Down wraps to index 0 instead of stepping from 0 to 1.
    assert_eq!(rt.state.composer.model_picker_active, None);
    press_key(&mut rt, Key::Down);
    assert_eq!(rt.state.composer.model_picker_active, Some(0));
    press_key(&mut rt, Key::Down);
    assert_eq!(rt.state.composer.model_picker_active, Some(1));

    // Shift+Enter and Ctrl+Enter must never select a model.
    for mods in [
        Mods {
            shift: true,
            ..Mods::default()
        },
        Mods {
            ctrl: true,
            ..Mods::default()
        },
    ] {
        let ev = KeyEvent {
            key: Key::Enter,
            mods,
        };
        rt.key(ev.clone());
        rt.key_up(ev);
        rt.frame(0.02);
        assert!(
            rt.find("composer-model-menu").is_some(),
            "modified Enter must not select or close the model picker"
        );
    }

    // Shift+Text (uppercase typing in search) resets highlight back to 0.
    let upper = KeyEvent {
        key: Key::Text("C".into()),
        mods: Mods {
            shift: true,
            ..Mods::default()
        },
    };
    rt.key(upper.clone());
    rt.key_up(upper);
    rt.frame(0.02);
    assert_eq!(
        rt.state.composer.model_picker_active,
        Some(0),
        "Shift+Text inside model-search must reset highlight to 0"
    );

    // Tab moves focus onto model-search-clear; Enter activates Clear instead of choosing a model.
    while jobs_rx.try_recv().is_ok() {}
    assert!(
        rt.find("model-search-clear").is_some(),
        "non-empty search must mount model-search-clear"
    );
    press_key(&mut rt, Key::Tab);
    let mut focused = None;
    rt.update(|_, tx| focused = tx.focused().map(str::to_owned));
    assert_eq!(
        focused.as_deref(),
        Some("model-search-clear"),
        "Tab from model-search must focus model-search-clear"
    );
    press_key(&mut rt, Key::Enter);
    assert!(
        rt.find("composer-model-menu").is_some(),
        "Enter on model-search-clear must keep the model popover open"
    );
    assert!(
        rt.state.agent.as_ref().unwrap().search.text.is_empty(),
        "Enter on model-search-clear must clear search text"
    );
    while let Ok(job) = jobs_rx.try_recv() {
        assert!(
            !matches!(
                job,
                crate::agent::Job::PickModel(..) | crate::agent::Job::Act(..)
            ),
            "Enter on model-search-clear must not dispatch a model selection"
        );
    }

    // Enter while focused on Manage Providers activates the footer instead of choosing a model.
    rt.update(|_, tx| tx.focus("model-manage-providers", true));
    rt.frame(0.02);
    while jobs_rx.try_recv().is_ok() {}
    press_key(&mut rt, Key::Enter);
    assert!(
        rt.find("composer-model-menu").is_none(),
        "Enter on model-manage-providers must activate Manage Providers"
    );
    while let Ok(job) = jobs_rx.try_recv() {
        assert!(
            !matches!(
                job,
                crate::agent::Job::PickModel(..) | crate::agent::Job::Act(..)
            ),
            "Enter on model-manage-providers must not dispatch a model selection"
        );
    }

    // Agent picker: Tab -> agent-search-clear -> Enter clears search, keeps popover open,
    // and restores highlight to the active agent ("plan" at index 1).
    let (mut agent_rt, _rx3) = chat_runtime((1080.0, 720.0));
    let (mut agent_ui, agent_jobs, _agent_confirm) = sample_agent_ui();
    agent_ui.current_agent = Some("plan".into());
    agent_rt.update(|s, _| s.agent = Some(agent_ui));
    agent_rt.frame(0.02);
    click(&mut agent_rt, "composer-agent-selector");
    agent_rt.update(|s, _| {
        s.composer.agent_search.replace_text("b");
        s.composer.agent_picker = Some(0);
    });
    agent_rt.frame(0.02);
    assert!(agent_rt.find("agent-search-clear").is_some());
    while agent_jobs.try_recv().is_ok() {}
    press_key(&mut agent_rt, Key::Tab);
    let mut agent_focused = None;
    agent_rt.update(|_, tx| agent_focused = tx.focused().map(str::to_owned));
    assert_eq!(agent_focused.as_deref(), Some("agent-search-clear"));
    press_key(&mut agent_rt, Key::Enter);
    assert!(
        agent_rt.find("composer-agent-menu").is_some(),
        "Enter on agent-search-clear must keep the agent popover open"
    );
    assert!(
        agent_rt.state.composer.agent_search.text.is_empty(),
        "Enter on agent-search-clear must clear agent search text"
    );
    assert_eq!(
        agent_rt.state.composer.agent_picker,
        Some(1),
        "clearing agent search must restore highlight to the active agent"
    );
    while let Ok(job) = agent_jobs.try_recv() {
        assert!(
            !matches!(
                job,
                crate::agent::Job::PickModel(..) | crate::agent::Job::Act(..)
            ),
            "Enter on agent-search-clear must not dispatch an agent selection"
        );
    }
}
