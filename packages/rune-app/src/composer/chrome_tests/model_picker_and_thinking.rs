use super::{chat_runtime, click, node, press_key, rect};
use crate::Phase;
use rune::Key;
use serde_json::json;

#[test]
fn model_picker_keeps_the_native_session_level_despite_a_global_preference() {
    use crate::agent_api::Model;
    use codenomad_client::prompt_catalogue::Named;
    use serde_json::json;

    let (handle, jobs_rx, _results_tx) = crate::agent::Handle::test_with_jobs();
    let mut ui = crate::agent::Ui::new(handle);
    ui.fixture_ready();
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
            description: "Planning mode".into(),
            primary: true,
            model: None,
        },
        Named {
            id: "explore".into(),
            name: "Explore".into(),
            description: "Subagent".into(),
            primary: false,
            model: None,
        },
    ];
    // BA24: fresh session has current_agent == None.
    ui.current_agent = None;
    ui.models = vec![
        Model {
            reference: json!({"id": "claude-opus", "providerID": "anthropic"}),
            label: "Anthropic · Claude Opus".into(),
            included: false,
            limit: None,
        },
        Model {
            reference: json!({"id": "claude-opus", "providerID": "anthropic", "variant": "low"}),
            label: "Anthropic · Claude Opus · low".into(),
            included: false,
            limit: None,
        },
        Model {
            reference: json!({"id": "claude-opus", "providerID": "anthropic", "variant": "high"}),
            label: "Anthropic · Claude Opus · high".into(),
            included: false,
            limit: None,
        },
        Model {
            reference: json!({"id": "gpt-5", "providerID": "openai"}),
            label: "OpenAI · GPT-5".into(),
            included: false,
            limit: None,
        },
        Model {
            reference: json!({"id": "gpt-5", "providerID": "openai", "variant": "high"}),
            label: "OpenAI · GPT-5 · high".into(),
            included: false,
            limit: None,
        },
    ];
    // BA29: session's last message used "low", while Owner::State remembers "high" for Claude Opus.
    ui.current = Some(json!({"id": "claude-opus", "providerID": "anthropic", "variant": "low"}));

    let (mut rt, _cmd_rx) = chat_runtime((1280.0, 800.0));
    rt.on_key =
        Some(|s, event, tx| crate::strings::with_locale("en", || crate::shell::keys(s, event, tx)));
    rt.update(|s, _| {
        s.agent = Some(ui);
        crate::settings::fixture_state(
            s,
            json!({
                "models": {
                    "thinkingSelections": {
                        "anthropic/claude-opus": "high"
                    }
                }
            }),
        );
    });
    rt.frame(0.0);

    // BA24: default primary agent ("Build") is displayed instead of "None".
    let tree = rt.accessibility_json();
    let agent_trigger = node(&tree, "composer-agent-selector").expect("agent trigger");
    assert!(
        agent_trigger["name"]
            .as_str()
            .is_some_and(|name| name.contains("Build")),
        "BA24 fresh session must display default primary agent Build: {agent_trigger}"
    );

    let trigger = node(&tree, "composer-thinking-selector").unwrap();
    assert!(
        trigger["name"]
            .as_str()
            .is_some_and(|name| name.contains("low"))
    );
    while let Ok(job) = jobs_rx.try_recv() {
        assert!(!matches!(
            job,
            crate::agent::Job::Act(crate::agent_api::Action::Model(_), _)
        ));
    }
    rt.update(|s, _| {
        if let Some(agent) = s.agent.as_mut() {
            agent.busy = false;
            agent.fixture_ready();
            agent.current =
                Some(json!({"id": "claude-opus", "providerID": "anthropic", "variant": "high"}));
        }
    });
    rt.frame(0.0);

    // BA21: open model picker -> mounts floating anchored popover (NOT agent-panel),
    // bounded width <= 400px, deduplicated base models (no flat variant rows), and does not
    // reflow or jump the composer or its model trigger anchor.
    let composer_before = rect(&rt, "composer");
    let trigger_before = rect(&rt, "composer-model-selector");
    click(&mut rt, "composer-model-selector");
    assert_eq!(
        rect(&rt, "composer"),
        composer_before,
        "BA21 opening floating model picker must not reflow or shrink composer"
    );
    assert_eq!(
        rect(&rt, "composer-model-selector"),
        trigger_before,
        "BA21 opening floating model picker must keep trigger anchor stationary"
    );
    assert!(
        rt.find("composer-model-menu").is_some(),
        "BA21 model picker must mount as floating composer-model-menu"
    );
    assert!(
        rt.find("agent-panel").is_none(),
        "BA21 model picker must not mount inline inside agent-panel"
    );
    let menu_rect = rect(&rt, "composer-model-menu");
    assert!(
        menu_rect[2] >= 260.0 && menu_rect[2] <= 400.5,
        "BA21 model picker width must stay bounded: {menu_rect:?}"
    );
    assert!(
        rt.find(r#"model-{"id":"claude-opus","providerID":"anthropic"}"#)
            .is_some(),
        "BA21 base Claude Opus row must appear"
    );
    assert!(
        rt.find(r#"model-{"id":"claude-opus","providerID":"anthropic","variant":"high"}"#)
            .is_none(),
        "BA21 thinking variants must not pollute the model list as flat rows"
    );

    // BA21: Escape closes model picker and returns focus to trigger.
    press_key(&mut rt, Key::Escape);
    assert!(
        rt.find("composer-model-menu").is_none(),
        "BA21 Escape must close composer-model-menu"
    );

    // BA21: Outside click closes model picker.
    click(&mut rt, "composer-model-selector");
    assert!(rt.find("composer-model-menu").is_some());
    rt.pointer_down(100.0, 100.0);
    rt.pointer_up(100.0, 100.0);
    rt.frame(0.0);
    assert!(
        rt.find("composer-model-menu").is_none(),
        "BA21 outside click must close composer-model-menu"
    );

    // BA21: Sending a message closes an open model picker.
    click(&mut rt, "composer-model-selector");
    assert!(rt.find("composer-model-menu").is_some());
    rt.update(|s, tx| {
        s.draft = rune::edit::TextEdit::new("hello");
        super::super::send(s, tx, false);
    });
    rt.frame(0.0);
    assert!(
        rt.find("composer-model-menu").is_none(),
        "BA21 sending a message must close composer-model-menu"
    );

    // BA21 + BA29: Choosing GPT-5 closes picker and selects GPT-5 cleanly.
    rt.update(|s, _| {
        s.phase = Phase::Ready;
    });
    rt.frame(0.0);
    click(&mut rt, "composer-model-selector");
    rt.update(|s, _| {
        if let Some(agent) = s.agent.as_mut() {
            agent.busy = false;
            agent.fixture_ready();
        }
    });
    rt.frame(0.0);
    click(&mut rt, r#"model-{"id":"gpt-5","providerID":"openai"}"#);
    assert!(
        rt.find("composer-model-menu").is_none(),
        "BA21 choosing a model must close composer-model-menu"
    );
    let mut chosen_ref = None;
    while let Ok(job) = jobs_rx.try_recv() {
        if let crate::agent::Job::PickModel(reference, _, _) = job {
            chosen_ref = Some(reference);
        }
    }
    assert_eq!(
        chosen_ref,
        Some(json!({"id": "gpt-5", "providerID": "openai"})),
        "choosing GPT-5 must dispatch Action::Model"
    );

    // The explicit choice goes only to the session worker.
    rt.update(|s, _| {
        if let Some(agent) = s.agent.as_mut() {
            agent.busy = false;
            agent.fixture_ready();
            agent.current =
                Some(json!({"id": "claude-opus", "providerID": "anthropic", "variant": "high"}));
        }
    });
    rt.frame(0.0);
    click(&mut rt, "composer-thinking-selector");
    // Variants order: 0 = Default, 1 = low, 2 = high (active). Move Up to "low" and commit.
    press_key(&mut rt, Key::Up);
    press_key(&mut rt, Key::Enter);
    assert!(std::iter::from_fn(|| jobs_rx.try_recv().ok()).any(|job|
        matches!(job, crate::agent::Job::Act(crate::agent_api::Action::Model(reference), _) if reference["variant"] == "low")
    ));
}

#[test]
fn model_picker_catalog_cache_and_large_pasted_shell_can_send() {
    use crate::agent_api::Model;

    let (handle, _jobs, _results) = crate::agent::Handle::test_with_jobs();
    let mut ui = crate::agent::Ui::new(handle);
    ui.fixture_ready();
    let mut models = Vec::with_capacity(1500);
    for p in 0..20 {
        let provider_id = format!("provider-{p:02}");
        ui.provider_names
            .insert(provider_id.clone(), format!("Provider {p:02}"));
        for m in 0..25 {
            let model_id = format!("model-{m:02}-preview");
            let label_base = format!("Provider {p:02} · Model {m:02} Preview");
            for variant in [None, Some("low"), Some("high")] {
                let reference = match variant {
                    None => json!({"providerID": provider_id, "id": model_id}),
                    Some(v) => json!({"providerID": provider_id, "id": model_id, "variant": v}),
                };
                let label = match variant {
                    None => label_base.clone(),
                    Some(v) => format!("{label_base} · {v}"),
                };
                models.push(Model {
                    reference,
                    label,
                    included: false,
                    limit: None,
                });
            }
        }
    }
    ui.models = models;
    ui.current = Some(json!({"providerID": "provider-00", "id": "model-00-preview"}));
    ui.picker = true;
    ui.search = Box::new(rune::edit::TextEdit::new("model-1"));

    let (mut rt, _rx) = chat_runtime((1280.0, 800.0));
    rt.update(|s, _| {
        s.agent = Some(ui);
        crate::settings::fixture_state(
            s,
            json!({
                "models": {
                    "favorites": [
                        {"providerId": "provider-00", "modelId": "model-10-preview"},
                        {"providerId": "provider-05", "modelId": "model-12-preview"}
                    ]
                }
            }),
        );
    });
    // Populate and hit the model-picker catalog cache across frames.
    let mut layer = Vec::new();
    super::super::model_picker::overlay(&rt.state, &mut layer);
    layer.clear();
    super::super::model_picker::overlay(&rt.state, &mut layer);

    // Large pasted shell draft with no held/saved commands evaluates can_send without blocking.
    rt.update(|s, _| {
        s.composer.shell_mode = true;
        s.draft = rune::edit::TextEdit::new("echo [pasted #1]");
        s.composer
            .draft
            .attach(super::super::draft::Attachment::Pasted {
                id: 1,
                text: std::sync::Arc::from("x".repeat(64 * 1024)),
            });
    });
    assert!(super::super::can_send(&rt.state));

    // Verify catalog cache invalidates when models or unavailable current change.
    rt.update(|s, _| {
        s.composer.shell_mode = false;
        let agent = s.agent.as_mut().unwrap();
        agent.search = Box::new(rune::edit::TextEdit::new("fresh-added"));
        agent.models.push(Model {
            reference: json!({"providerID": "provider-99", "id": "fresh-added"}),
            label: "Provider 99 · Fresh Added".into(),
            included: false,
            limit: None,
        });
    });
    rt.frame(0.0);
    let fresh_key = format!(
        "model-{}",
        json!({"providerID": "provider-99", "id": "fresh-added"})
    );
    assert!(
        rt.find(&fresh_key).is_some(),
        "catalog cache must invalidate when agent.models changes"
    );

    rt.update(|s, _| {
        let agent = s.agent.as_mut().unwrap();
        agent.search = Box::new(rune::edit::TextEdit::new("missing-model"));
        agent.current = Some(json!({"providerID": "provider-99", "id": "missing-model"}));
    });
    rt.frame(0.0);
    let missing_key = format!(
        "model-{}",
        json!({"providerID": "provider-99", "id": "missing-model"})
    );
    assert!(
        rt.find(&missing_key).is_some(),
        "catalog cache must invalidate when an unavailable current model changes"
    );
}

#[test]
fn native_thinking_survives_preferences_refresh() {
    use crate::agent_api::Model;

    let (handle, jobs_rx, _results_tx) = crate::agent::Handle::test_with_jobs();
    let mut ui = crate::agent::Ui::new(handle);
    ui.fixture_ready();
    ui.models = vec![
        Model {
            reference: json!({"id": "claude-opus", "providerID": "anthropic"}),
            label: "Anthropic · Claude Opus".into(),
            included: false,
            limit: None,
        },
        Model {
            reference: json!({"id": "claude-opus", "providerID": "anthropic", "variant": "low"}),
            label: "Anthropic · Claude Opus · low".into(),
            included: false,
            limit: None,
        },
        Model {
            reference: json!({"id": "claude-opus", "providerID": "anthropic", "variant": "high"}),
            label: "Anthropic · Claude Opus · high".into(),
            included: false,
            limit: None,
        },
    ];
    ui.current = Some(json!({"id": "claude-opus", "providerID": "anthropic", "variant": "high"}));

    let (mut rt, _cmd_rx) = chat_runtime((1280.0, 800.0));
    rt.update(|s, _| {
        s.agent = Some(ui);
        crate::settings::fixture_state(s, json!({ "models": { "thinkingSelections": {} } }));
    });
    rt.frame(0.0);

    // Without a saved per-model override, the trigger shows the session's active variant
    let tree = rt.accessibility_json();
    let trigger = node(&tree, "composer-thinking-selector").expect("thinking trigger");
    assert!(
        trigger["name"]
            .as_str()
            .is_some_and(|name| name.contains("high")),
        "thinking trigger must keep session variant 'high' when no preference is saved: {trigger}"
    );
    while let Ok(job) = jobs_rx.try_recv() {
        assert!(
            !matches!(
                job,
                crate::agent::Job::Act(crate::agent_api::Action::Model(_), _)
            ),
            "must not dispatch Action::Model when no preference is saved"
        );
    }

    // A stale/unknown saved variant must also fall back to the session's active variant
    // instead of resetting the session to default.
    rt.update(|s, _| {
        crate::settings::fixture_state(
            s,
            json!({
                "models": {
                    "thinkingSelections": {
                        "anthropic/claude-opus": "retired"
                    }
                }
            }),
        );
    });
    rt.frame(0.0);
    let tree = rt.accessibility_json();
    let trigger = node(&tree, "composer-thinking-selector").expect("thinking trigger");
    assert!(
        trigger["name"]
            .as_str()
            .is_some_and(|name| name.contains("high")),
        "thinking trigger must fall back to session variant 'high' for stale saved variant: {trigger}"
    );
    while let Ok(job) = jobs_rx.try_recv() {
        assert!(
            !matches!(
                job,
                crate::agent::Job::Act(crate::agent_api::Action::Model(_), _)
            ),
            "must not dispatch Action::Model for stale saved variant"
        );
    }
}

fn has_state(n: &rune::rune_json::Value, state: &str) -> bool {
    n["states"]
        .as_array()
        .is_some_and(|states| states.iter().any(|item| item == state))
}

fn chosen_model(jobs: &codenomad_client::Receiver<crate::agent::Job>) -> Option<serde_json::Value> {
    std::iter::from_fn(|| jobs.try_recv().ok()).find_map(|job| match job {
        crate::agent::Job::PickModel(model, _, _) => Some(model),
        _ => None,
    })
}

fn recents_agent_ui() -> (
    crate::agent::Ui,
    codenomad_client::Receiver<crate::agent::Job>,
) {
    use crate::agent_api::Model;

    let (handle, jobs_rx, _confirm) = crate::agent::Handle::test_with_jobs();
    let mut ui = crate::agent::Ui::new(handle);
    ui.fixture_ready();
    ui.provider_names
        .insert("anthropic".into(), "Anthropic".into());
    ui.provider_names.insert("google".into(), "Google".into());
    ui.provider_names.insert("openai".into(), "OpenAI".into());
    ui.models = vec![
        Model {
            reference: json!({"providerID": "anthropic", "id": "claude-opus"}),
            label: "Anthropic · Claude Opus".into(),
            included: true,
            limit: None,
        },
        Model {
            reference: json!({"providerID": "anthropic", "id": "claude-sonnet"}),
            label: "Anthropic · Claude Sonnet".into(),
            included: true,
            limit: None,
        },
        Model {
            reference: json!({"providerID": "google", "id": "gemini-hidden"}),
            label: "Google · Gemini Hidden".into(),
            included: true,
            limit: None,
        },
        Model {
            reference: json!({"providerID": "google", "id": "gemini-pro"}),
            label: "Google · Gemini Pro".into(),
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
    ui.current = Some(json!({"providerID": "anthropic", "id": "claude-opus"}));
    (ui, jobs_rx)
}

fn open_ready_model_picker(rt: &mut rune::Runtime<crate::State>) {
    rt.update(|s, _| {
        if let Some(a) = s.agent.as_mut() {
            a.busy = false;
            a.fixture_ready();
        }
    });
    rt.frame(0.02);
    click(rt, "composer-model-selector");
    rt.update(|s, _| {
        if let Some(a) = s.agent.as_mut() {
            a.fixture_ready();
        }
    });
    rt.frame(0.02);
}

#[test]
fn model_picker_groups_favorites_then_recents_then_providers_without_duplicates() {
    let (mut rt, _rx) = chat_runtime((1080.0, 720.0));
    let (ui, jobs) = recents_agent_ui();
    rt.update(|s, _| {
        s.agent = Some(ui);
        crate::settings::fixture_config_doc(
            s,
            json!({
                "settings": {
                    "modelVisibility": {
                        "google": { "hiddenModelIds": ["gemini-hidden"] }
                    }
                }
            }),
        );
        crate::settings::fixture_state(
            s,
            json!({
                "models": {
                    "favorites": [
                        {"providerId": "openai", "modelId": "gpt-5"},
                        {"providerId": "google", "modelId": "gemini-hidden"},
                        {"providerId": "removed", "modelId": "ghost-fav"}
                    ],
                    "recents": [
                        {"providerId": "openai", "modelId": "gpt-5"},
                        {"providerId": "google", "modelId": "gemini-pro"},
                        {"providerId": "anthropic", "modelId": "claude-sonnet"},
                        {"providerId": "google", "modelId": "gemini-hidden"},
                        {"providerId": "removed", "modelId": "ghost-recent"},
                        {"providerId": "google", "modelId": "gemini-pro"}
                    ]
                }
            }),
        );
    });

    open_ready_model_picker(&mut rt);

    let elements = rt.elements();
    for excluded in [
        json!({"providerID": "google", "id": "gemini-hidden"}),
        json!({"providerID": "removed", "id": "ghost-fav"}),
        json!({"providerID": "removed", "id": "ghost-recent"}),
    ] {
        let key = format!("model-{excluded}");
        assert!(
            rt.find(&key).is_none(),
            "hidden or absent model must never be resurrected: {key}"
        );
    }

    for reference in [
        json!({"providerID": "openai", "id": "gpt-5"}),
        json!({"providerID": "google", "id": "gemini-pro"}),
        json!({"providerID": "anthropic", "id": "claude-sonnet"}),
        json!({"providerID": "anthropic", "id": "claude-opus"}),
    ] {
        let key = format!("model-{reference}");
        assert_eq!(
            elements
                .iter()
                .filter(|el| el.key.as_deref() == Some(key.as_str()))
                .count(),
            1,
            "each visible provider/model pair must appear once: {key}"
        );
    }

    let fav_heading = crate::strings::t("modelSelector.section.favorites");
    let recent_heading = crate::strings::t("modelSelector.section.recent");
    assert!(
        elements
            .iter()
            .any(|el| el.text.as_deref() == Some(fav_heading))
    );
    assert!(
        elements
            .iter()
            .any(|el| el.text.as_deref() == Some(recent_heading))
    );
    assert!(
        elements
            .iter()
            .any(|el| el.text.as_deref() == Some("Anthropic · anthropic"))
    );
    assert!(
        !elements
            .iter()
            .any(|el| el.text.as_deref() == Some("OpenAI · openai"))
    );
    assert!(
        !elements
            .iter()
            .any(|el| el.text.as_deref() == Some("Google · google"))
    );

    // Keyboard order matches displayed sections: Favorites -> Recents (newest first) -> Providers.
    // Active default is claude-opus (index 3), so Down wraps to 0 (gpt-5).
    press_key(&mut rt, Key::Down);
    press_key(&mut rt, Key::Enter);
    assert_eq!(
        chosen_model(&jobs),
        Some(json!({"providerID": "openai", "id": "gpt-5"}))
    );

    open_ready_model_picker(&mut rt);
    press_key(&mut rt, Key::Down);
    press_key(&mut rt, Key::Down);
    press_key(&mut rt, Key::Enter);
    assert_eq!(
        chosen_model(&jobs),
        Some(json!({"providerID": "google", "id": "gemini-pro"}))
    );

    open_ready_model_picker(&mut rt);
    press_key(&mut rt, Key::Down);
    press_key(&mut rt, Key::Down);
    press_key(&mut rt, Key::Down);
    press_key(&mut rt, Key::Enter);
    assert_eq!(
        chosen_model(&jobs),
        Some(json!({"providerID": "anthropic", "id": "claude-sonnet"}))
    );

    open_ready_model_picker(&mut rt);
    press_key(&mut rt, Key::Enter);
    assert_eq!(
        chosen_model(&jobs),
        Some(json!({"providerID": "anthropic", "id": "claude-opus"}))
    );

    // No empty Favorites or Recent sections when only hidden or absent entries exist.
    rt.update(|s, _| {
        crate::settings::fixture_state(
            s,
            json!({
                "models": {
                    "favorites": [{"providerId": "google", "modelId": "gemini-hidden"}],
                    "recents": [{"providerId": "removed", "modelId": "ghost-recent"}]
                }
            }),
        );
    });
    open_ready_model_picker(&mut rt);
    let elements = rt.elements();
    assert!(
        !elements
            .iter()
            .any(|el| el.text.as_deref() == Some(fav_heading)),
        "ineligible favorites must not render an empty Favorites section"
    );
    assert!(
        !elements
            .iter()
            .any(|el| el.text.as_deref() == Some(recent_heading)),
        "ineligible recents must not render an empty Recent section"
    );
}

#[test]
fn model_picker_preserves_keyboard_identity_across_star_toggle_and_filters() {
    let (mut rt, _rx) = chat_runtime((1080.0, 720.0));
    let (ui, jobs) = recents_agent_ui();
    rt.update(|s, _| {
        s.agent = Some(ui);
        crate::settings::fixture_state(
            s,
            json!({
                "models": {
                    "favorites": [],
                    "recents": [
                        {"providerId": "openai", "modelId": "gpt-5"},
                        {"providerId": "anthropic", "modelId": "claude-sonnet"}
                    ]
                }
            }),
        );
    });

    // Order: Recents [gpt-5 (0), claude-sonnet (1)], Anthropic [claude-opus (2)], Google [...].
    open_ready_model_picker(&mut rt);
    press_key(&mut rt, Key::Up);
    click(&mut rt, "model-fav-anthropic/claude-opus");
    rt.update(|_, tx| tx.focus("model-search", true));
    rt.frame(0.02);
    press_key(&mut rt, Key::Enter);
    assert_eq!(
        chosen_model(&jobs),
        Some(json!({"providerID": "anthropic", "id": "claude-sonnet"})),
        "starring another model must keep the highlighted model identity intact"
    );

    // Order: Favorites [claude-opus (0)], Recents [gpt-5 (1), claude-sonnet (2)], Google [...].
    open_ready_model_picker(&mut rt);
    press_key(&mut rt, Key::Down);
    press_key(&mut rt, Key::Down);
    click(&mut rt, "model-fav-anthropic/claude-sonnet");
    rt.update(|_, tx| tx.focus("model-search", true));
    rt.frame(0.02);
    press_key(&mut rt, Key::Enter);
    assert_eq!(
        chosen_model(&jobs),
        Some(json!({"providerID": "anthropic", "id": "claude-sonnet"})),
        "starring the highlighted model itself must preserve its identity on activation"
    );

    // Favorites-only mode keeps provider grouping, excludes non-favorite recents, and keeps current.
    let fav_heading = crate::strings::t("modelSelector.section.favorites");
    let recent_heading = crate::strings::t("modelSelector.section.recent");
    rt.update(|s, _| {
        if let Some(a) = s.agent.as_mut() {
            a.current = Some(json!({"providerID": "google", "id": "gemini-pro"}));
        }
        crate::settings::set_model_favorites_only(s, true);
    });
    open_ready_model_picker(&mut rt);
    let elements = rt.elements();
    assert!(
        !elements
            .iter()
            .any(|el| el.text.as_deref() == Some(fav_heading))
    );
    assert!(
        !elements
            .iter()
            .any(|el| el.text.as_deref() == Some(recent_heading))
    );
    assert!(
        rt.find(&format!(
            "model-{}",
            json!({"providerID": "openai", "id": "gpt-5"})
        ))
        .is_none(),
        "favorites-only mode must exclude non-favorite recents"
    );
    assert!(
        rt.find(&format!(
            "model-{}",
            json!({"providerID": "anthropic", "id": "claude-opus"})
        ))
        .is_some()
    );
    assert!(
        rt.find(&format!(
            "model-{}",
            json!({"providerID": "google", "id": "gemini-pro"})
        ))
        .is_some(),
        "favorites-only mode must preserve the current-model exception"
    );

    // Search in full list uses provider grouping without Favorites or Recent sections.
    rt.update(|s, _| {
        crate::settings::set_model_favorites_only(s, false);
        if let Some(a) = s.agent.as_mut() {
            a.search.replace_text("gpt-5");
        }
    });
    rt.frame(0.02);
    let elements = rt.elements();
    assert!(
        !elements
            .iter()
            .any(|el| el.text.as_deref() == Some(fav_heading))
    );
    assert!(
        !elements
            .iter()
            .any(|el| el.text.as_deref() == Some(recent_heading))
    );
    assert!(
        rt.find(&format!(
            "model-{}",
            json!({"providerID": "openai", "id": "gpt-5"})
        ))
        .is_some()
    );
}

#[test]
fn model_picker_keeps_unavailable_current_on_disabled_provider_row() {
    let (mut rt, _rx) = chat_runtime((1080.0, 720.0));
    let (mut ui, jobs) = recents_agent_ui();
    ui.current = Some(json!({"providerID": "openai", "id": "retired-1"}));
    rt.update(|s, _| {
        s.agent = Some(ui);
        crate::settings::fixture_state(
            s,
            json!({
                "models": {
                    "favorites": [{"providerId": "openai", "modelId": "retired-1"}],
                    "recents": [{"providerId": "openai", "modelId": "retired-1"}]
                }
            }),
        );
    });

    open_ready_model_picker(&mut rt);

    let fav_heading = crate::strings::t("modelSelector.section.favorites");
    let recent_heading = crate::strings::t("modelSelector.section.recent");
    let elements = rt.elements();
    assert!(
        !elements
            .iter()
            .any(|el| el.text.as_deref() == Some(fav_heading))
    );
    assert!(
        !elements
            .iter()
            .any(|el| el.text.as_deref() == Some(recent_heading))
    );

    let retired_key = format!(
        "model-{}",
        json!({"providerID": "openai", "id": "retired-1"})
    );
    assert!(rt.find(&retired_key).is_some());
    assert!(rt.find("model-fav-openai/retired-1").is_none());
    let tree = rt.accessibility_json();
    let retired = node(&tree, &retired_key).expect("unavailable current row");
    assert!(
        has_state(retired, "disabled"),
        "unavailable current model must remain non-activatable"
    );

    press_key(&mut rt, Key::Enter);
    assert_eq!(
        chosen_model(&jobs),
        Some(json!({"providerID": "anthropic", "id": "claude-opus"})),
        "Enter must skip the unavailable current row and choose the first available model"
    );
}
