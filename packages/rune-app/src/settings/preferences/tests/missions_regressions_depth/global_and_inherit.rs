use super::super::{
    missions::{click, click_option, next_request, settle_meta, tick},
    *,
};
use crate::settings::{providers::Target, view};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::Arc,
};

fn focus_within(rt: &mut rune::Runtime<view::Window>, key: &str) -> bool {
    let mut within = false;
    rt.update(|_, tx| within = tx.focus_within(key));
    within
}

fn click_visible(rt: &mut rune::Runtime<view::Window>, key: &str) {
    let (_, y) = rt.find(key).unwrap_or_else(|| panic!("missing key {key}"));
    if !(40.0..2100.0).contains(&y) {
        rt.update(|_, tx| tx.scroll_into_view(key));
        rt.frame(0.02);
    }
    click(rt, key);
}

async fn open_with_catalog(
    initial_defaults: Value,
) -> (
    TcpListener,
    Rc<RefCell<Preferences>>,
    rune::Runtime<view::Window>,
) {
    let (listener, mut prefs) = fixture().await;
    prefs.config.snapshot = Some(json!({
        "settings": {
            "locale": "en",
            "missionProfileDefaults": initial_defaults
        }
    }));
    let backend = prefs.backend.as_mut().unwrap();
    backend.workspace = "captured".into();
    backend.session = "session".into();
    let root = crate::init();
    let shared = root.settings.shared.clone();
    prefs.window_wake = Some(Arc::new(|| {}));
    *shared.borrow_mut() = prefs;
    let target = Target::capture(&root).unwrap();
    shared.borrow_mut().provider_target = Some(target);
    let window = view::Window::new(shared.clone(), Rc::new(Cell::new(false)));
    let mut rt = rune::Runtime::new(
        window,
        view::view,
        (1100.0, 2200.0),
        rune::Env::new(false, 1.0),
    );
    rt.frame(0.0);
    settle_meta(&listener, &mut rt).await;
    click_visible(&mut rt, "settings-missions");
    tick(&mut rt);

    let mut got_depth = false;
    let mut got_catalog = 0usize;
    while !(got_depth && got_catalog == 3) {
        let req = request(&listener).await;
        let url = req.first.split_whitespace().nth(1).unwrap_or("");
        if url == "/workspaces/captured/instance/api/session/session" {
            req.reply(
                200,
                json!({"data":{"id":"session","location":{"directory":"/repo"}}}),
            )
            .await;
            wait_until(|| {
                tick(&mut rt);
                shared.borrow().missions.pinned_directory().is_some()
            })
            .await;
        } else if url.starts_with("/api/workspaces/captured/subagent-depth") {
            got_depth = true;
            req.reply(404, json!({"error":"not found"})).await;
        } else if url.starts_with("/workspaces/captured/instance/api/agent") {
            got_catalog += 1;
            req.reply(
                200,
                json!({
                    "location": { "directory": "/repo" },
                    "data": [
                        { "id": "build", "name": "Build", "description": "Primary builder", "mode": "primary", "hidden": false },
                        { "id": "plan", "name": "Plan", "description": "Planner agent", "mode": "primary", "hidden": false },
                        { "id": "general", "name": "General", "description": "Task worker", "mode": "subagent", "hidden": false }
                    ]
                }),
            )
            .await;
        } else if url.starts_with("/workspaces/captured/instance/api/provider") {
            got_catalog += 1;
            req.reply(
                200,
                json!({
                    "location": { "directory": "/repo" },
                    "data": [{ "id": "p", "name": "Acme" }]
                }),
            )
            .await;
        } else if url.starts_with("/workspaces/captured/instance/api/model") {
            got_catalog += 1;
            req.reply(
                200,
                json!({
                    "location": { "directory": "/repo" },
                    "data": [
                        { "providerID": "p", "id": "sonnet", "name": "Sonnet", "enabled": true, "status": "active", "capabilities": { "tools": true }, "variants": [{ "id": "low" }, { "id": "medium" }, { "id": "high" }] },
                        { "providerID": "p", "id": "gemini", "name": "Gemini", "enabled": true, "status": "active", "capabilities": { "tools": true }, "variants": [{ "id": "low" }, { "id": "xhigh" }] }
                    ]
                }),
            )
            .await;
        } else {
            panic!("unexpected request {url}");
        }
    }
    wait_until(|| {
        tick(&mut rt);
        rt.state.missions_catalog_loaded()
    })
    .await;
    (listener, shared, rt)
}

async fn reply_patch_and_get(
    listener: &TcpListener,
    shared: &Rc<RefCell<Preferences>>,
    rt: &mut rune::Runtime<view::Window>,
) -> Value {
    let patch = next_request(listener, rt).await;
    assert_eq!(
        patch.first,
        "PATCH /api/storage/config/ui?conditional=missions-v1 HTTP/1.1"
    );
    let saved = patch.body["patch"]["settings"]["missionProfileDefaults"].clone();
    patch
        .reply(
            200,
            json!({ "settings": { "locale": "en", "missionProfileDefaults": saved } }),
        )
        .await;
    let get = next_request(listener, rt).await;
    assert_eq!(
        get.first,
        "GET /api/storage/config/ui?authoritative=1 HTTP/1.1"
    );
    get.reply(
        200,
        json!({ "settings": { "locale": "en", "missionProfileDefaults": saved } }),
    )
    .await;
    wait_until(|| {
        tick(rt);
        !shared.borrow().missions.has_unconfirmed()
    })
    .await;
    saved
}

#[test]
fn global_uses_prompt_selectors_without_native_default_and_model_default_row() {
    platform::block_on(async {
        let (listener, shared, mut rt) = open_with_catalog(json!([])).await;
        let tree = rt.accessibility_json().to_string();
        assert!(tree.contains("Global"));
        assert!(tree.contains("Playbook"));
        assert!(!tree.contains("Native default"));
        assert!(!tree.contains("All missions"));
        assert!(!tree.contains("Apply to"));

        click_visible(&mut rt, "trigger");
        tick(&mut rt);
        let opened = rt.accessibility_json().to_string();
        assert!(opened.contains("None"));
        assert!(opened.contains("Default"));
        assert!(!opened.contains("Native default"));

        // Global model picker has no `model-default` row.
        click_visible(&mut rt, "mission-model-coordinator-trigger");
        tick(&mut rt);
        assert!(rt.find("model-default").is_none());
        click_visible(&mut rt, r#"model-{"id":"sonnet","providerID":"p"}"#);
        let saved = reply_patch_and_get(&listener, &shared, &mut rt).await;
        assert_eq!(
            saved[0]["profiles"]["coordinator"]["model"],
            json!({ "providerID": "p", "id": "sonnet" })
        );

        // Prompt agent popover searches and picks an agent without clearing the model.
        click_visible(&mut rt, "mission-agent-coordinator-trigger");
        tick(&mut rt);
        assert!(
            focus_within(&mut rt, "mission-default-agent-search")
                && !focus_within(&mut rt, "mission-default-agent-search-clear")
        );
        rt.key(rune::Key::Text("pla".into()).into());
        rt.frame(0.02);
        assert!(rt.find("agent-option-plan").is_some());
        assert!(rt.find("agent-option-build").is_none());
        // Enter on the clear button must clear the search rather than commit an agent.
        rt.update(|_, tx| tx.focus("mission-default-agent-search-clear", true));
        rt.frame(0.02);
        rt.key(rune::Key::Enter.into());
        tick(&mut rt);
        assert!(
            focus_within(&mut rt, "mission-default-agent-search")
                && !focus_within(&mut rt, "mission-default-agent-search-clear")
        );
        assert!(rt.find("agent-option-build").is_some());
        assert!(
            timeout(Duration::from_millis(120), listener.accept())
                .await
                .is_err(),
            "Enter on the clear button must not commit an agent"
        );
        rt.key(rune::Key::Text("pla".into()).into());
        rt.frame(0.02);
        assert!(rt.find("agent-option-plan").is_some());
        assert!(rt.find("agent-option-build").is_none());
        click_visible(&mut rt, "agent-option-plan");
        let saved = reply_patch_and_get(&listener, &shared, &mut rt).await;
        assert_eq!(
            saved[0]["profiles"]["coordinator"],
            json!({
                "agent": "plan",
                "model": { "providerID": "p", "id": "sonnet" }
            })
        );
        assert!(shared.borrow().saved(Owner::Config).is_some());
    });
}

#[test]
fn scenario_fields_inherit_independently_and_keep_pinned_model_distinct() {
    platform::block_on(async {
        let initial = json!([{
            "template": "all",
            "profiles": {
                "coordinator": { "agent": "build", "model": { "providerID": "p", "id": "sonnet" }, "variant": "medium" },
                "roles": {
                    "specialist": { "agent": "general", "model": { "providerID": "p", "id": "sonnet" }, "variant": "medium" }
                }
            }
        }]);
        let (listener, shared, mut rt) = open_with_catalog(initial).await;
        click_visible(&mut rt, "trigger");
        tick(&mut rt);
        click_visible(&mut rt, "mission-scope-trigger");
        click_option(&mut rt, "mission-scope", "Debugging");
        tick(&mut rt);

        // Changing only the coordinator agent leaves model and variant inheriting from Global.
        click_visible(&mut rt, "mission-agent-coordinator-trigger");
        tick(&mut rt);
        assert!(rt.find("agent-inherit").is_some());
        click_visible(&mut rt, "agent-option-plan");
        let saved = reply_patch_and_get(&listener, &shared, &mut rt).await;
        let debug_entry = saved
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["template"] == "debug")
            .unwrap();
        assert_eq!(
            debug_entry["profiles"]["coordinator"],
            json!({ "agent": "plan" })
        );

        // Opening Thinking on an inheriting role shows Inherit, Default, and raw variants of Global's model.
        click_visible(&mut rt, "mission-variant-implementer-trigger");
        tick(&mut rt);
        assert!(rt.find("thinking-option-inherit").is_some());
        assert!(rt.find("thinking-option-default").is_some());
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.text.as_deref() == Some("medium"))
        );
        click_visible(&mut rt, "thinking-option-default");
        let saved = reply_patch_and_get(&listener, &shared, &mut rt).await;
        let debug_entry = saved
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["template"] == "debug")
            .unwrap();
        assert_eq!(
            debug_entry["profiles"]["roles"]["implementer"],
            json!({ "variant": null })
        );

        // Pinning validator's model to Sonnet keeps it distinct from inheriting implementer when Global changes.
        click_visible(&mut rt, "mission-model-validator-trigger");
        tick(&mut rt);
        assert!(rt.find("model-default").is_some());
        click_visible(&mut rt, r#"model-{"id":"sonnet","providerID":"p"}"#);
        let saved = reply_patch_and_get(&listener, &shared, &mut rt).await;
        let debug_entry = saved
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["template"] == "debug")
            .unwrap();
        assert_eq!(
            debug_entry["profiles"]["roles"]["validator"],
            json!({ "model": { "providerID": "p", "id": "sonnet" } })
        );

        // Switch Global tasks model to Gemini: validator stays on Sonnet while implementer follows Gemini.
        click_visible(&mut rt, "mission-scope-trigger");
        click_option(&mut rt, "mission-scope", "Global");
        tick(&mut rt);
        click_visible(&mut rt, "mission-model-specialist-trigger");
        tick(&mut rt);
        click_visible(&mut rt, r#"model-{"id":"gemini","providerID":"p"}"#);
        let _ = reply_patch_and_get(&listener, &shared, &mut rt).await;

        let defaults = codenomad_client::settings::missions::normalize_mission_defaults(
            shared
                .borrow()
                .saved(Owner::Config)
                .and_then(|d| d["settings"].get("missionProfileDefaults")),
        );
        let resolved = codenomad_client::settings::missions::mission_defaults_for(
            &defaults,
            codenomad_client::settings::missions::MissionTemplate::Debug,
            true,
        )
        .unwrap();
        assert_eq!(
            resolved.roles["validator"].model.as_ref().unwrap().id,
            "sonnet"
        );
        assert_eq!(
            resolved.roles["implementer"].model.as_ref().unwrap().id,
            "gemini"
        );

        // Reverting implementer's variant back to Inherit clears the override.
        click_visible(&mut rt, "mission-scope-trigger");
        click_option(&mut rt, "mission-scope", "Debugging");
        tick(&mut rt);
        click_visible(&mut rt, "mission-variant-implementer-trigger");
        tick(&mut rt);
        click_visible(&mut rt, "thinking-option-inherit");
        let saved = reply_patch_and_get(&listener, &shared, &mut rt).await;
        let debug_entry = saved
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["template"] == "debug")
            .unwrap();
        assert!(
            debug_entry["profiles"]["roles"]
                .get("implementer")
                .is_none()
        );
    });
}

#[test]
fn compare_arms_have_no_inherit_model_row_while_judge_inherits_coordinator() {
    platform::block_on(async {
        let initial = json!([{
            "template": "all",
            "profiles": {
                "coordinator": { "agent": "build", "model": { "providerID": "p", "id": "sonnet" }, "variant": "high" },
                "roles": {
                    "specialist": { "agent": "general", "model": { "providerID": "p", "id": "gemini" }, "variant": "low" }
                }
            }
        }]);
        let (_listener, _shared, mut rt) = open_with_catalog(initial).await;
        click_visible(&mut rt, "trigger");
        tick(&mut rt);
        click_visible(&mut rt, "mission-scope-trigger");
        click_option(&mut rt, "mission-scope", "Compare two models");
        tick(&mut rt);
        let tree = rt.accessibility_json().to_string();
        assert!(tree.contains("Blind judge: general / Sonnet / high"));

        // Model A arm has no Inherit (`model-default`) row and displays None.
        let elements = rt.elements();
        let arm_a = elements
            .iter()
            .find(|e| e.key.as_deref() == Some("mission-model-model-a-trigger"))
            .unwrap();
        assert!(
            elements
                .iter()
                .any(|e| e.path.starts_with(&arm_a.path) && e.text.as_deref() == Some("None"))
        );
        click_visible(&mut rt, "mission-model-model-a-trigger");
        tick(&mut rt);
        assert!(rt.find("model-default").is_none());
        click_visible(&mut rt, "mission-model-model-a-trigger");
        tick(&mut rt);

        // Blind judge (`comparator`) offers Inherit (`model-default`).
        click_visible(&mut rt, "mission-model-comparator-trigger");
        tick(&mut rt);
        assert!(rt.find("model-default").is_some());
    });
}

#[test]
fn unavailable_rows_are_skipped_by_keyboard_and_global_null_variant_selects_default() {
    platform::block_on(async {
        let initial = json!([{
            "template": "all",
            "profiles": {
                "coordinator": { "agent": "ghost", "model": { "providerID": "p", "id": "sonnet" }, "variant": null },
                "roles": {
                    "specialist": { "agent": "general", "model": { "providerID": "p", "id": "sonnet" }, "variant": "legacy" }
                }
            }
        }]);
        let (listener, shared, mut rt) = open_with_catalog(initial).await;
        click_visible(&mut rt, "trigger");
        tick(&mut rt);

        // Unavailable saved agent is skipped so Enter commits the first selectable agent.
        click_visible(&mut rt, "mission-agent-coordinator-trigger");
        tick(&mut rt);
        assert!(rt.find("agent-unavailable-ghost").is_some());
        assert!(
            focus_within(&mut rt, "mission-default-agent-search")
                && !focus_within(&mut rt, "mission-default-agent-search-clear")
        );
        rt.key(rune::Key::Enter.into());
        let saved = reply_patch_and_get(&listener, &shared, &mut rt).await;
        assert_eq!(saved[0]["profiles"]["coordinator"]["agent"], json!("build"));

        // Hand-edited `"variant": null` in Global matches the Default row (no PATCH sent).
        click_visible(&mut rt, "mission-variant-coordinator-trigger");
        tick(&mut rt);
        click_visible(&mut rt, "thinking-option-default");
        tick(&mut rt);
        assert!(
            timeout(Duration::from_millis(120), listener.accept())
                .await
                .is_err(),
            "selecting Default when Global already has variant: null must not send a PATCH"
        );

        // Unavailable saved variant is skipped by Down + Enter.
        click_visible(&mut rt, "mission-variant-specialist-trigger");
        tick(&mut rt);
        assert!(rt.find("thinking-option-unavailable-legacy").is_some());
        assert_eq!(
            rt.presented_focus_key(),
            Some("mission-default-thinking-menu")
        );
        rt.key(rune::Key::Down.into());
        rt.frame(0.02);
        rt.key(rune::Key::Enter.into());
        let saved = reply_patch_and_get(&listener, &shared, &mut rt).await;
        assert_eq!(
            saved[0]["profiles"]["roles"]["specialist"]["variant"],
            json!("low")
        );
    });
}

fn has_listbox_active_descendant(node: &rune::rune_json::Value, expected: &str) -> bool {
    if node["role"] == "list-box" && node["activeDescendant"] == expected {
        return true;
    }
    node["children"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|child| has_listbox_active_descendant(child, expected))
}

#[test]
fn thinking_focuses_listbox_with_active_descendant_and_null_model_reverts_to_inherit() {
    platform::block_on(async {
        let initial = json!([
            {
                "template": "all",
                "profiles": {
                    "coordinator": { "model": { "providerID": "p", "id": "sonnet" }, "variant": "high" }
                }
            },
            {
                "template": "debug",
                "profiles": {
                    "roles": { "validator": { "model": null } }
                }
            }
        ]);
        let (listener, shared, mut rt) = open_with_catalog(initial).await;
        click_visible(&mut rt, "trigger");
        tick(&mut rt);

        // Opening Thinking focuses the listbox itself and exposes the selected row as activeDescendant.
        click_visible(&mut rt, "mission-variant-coordinator-trigger");
        tick(&mut rt);
        assert_eq!(
            rt.presented_focus_key(),
            Some("mission-default-thinking-menu")
        );
        assert!(has_listbox_active_descendant(
            &rt.accessibility_json(),
            "thinking-option-2"
        ));
        rt.key(rune::Key::Up.into());
        rt.frame(0.02);
        rt.key(rune::Key::Enter.into());
        let saved = reply_patch_and_get(&listener, &shared, &mut rt).await;
        let all_entry = saved
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["template"] == "all")
            .unwrap();
        assert_eq!(
            all_entry["profiles"]["coordinator"]["variant"],
            json!("medium")
        );

        // Scenario `"model": null` shows None instead of Inherit and clicking Inherit clears it.
        click_visible(&mut rt, "mission-scope-trigger");
        click_option(&mut rt, "mission-scope", "Debugging");
        tick(&mut rt);
        let elements = rt.elements();
        let trigger = elements
            .iter()
            .find(|e| e.key.as_deref() == Some("mission-model-validator-trigger"))
            .unwrap();
        assert!(
            elements
                .iter()
                .any(|e| e.path.starts_with(&trigger.path) && e.text.as_deref() == Some("None"))
        );
        assert!(
            !elements
                .iter()
                .any(|e| e.path.starts_with(&trigger.path) && e.text.as_deref() == Some("Inherit"))
        );
        click_visible(&mut rt, "mission-model-validator-trigger");
        tick(&mut rt);
        click_visible(&mut rt, "model-default");
        let saved = reply_patch_and_get(&listener, &shared, &mut rt).await;
        let debug_validator = saved
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["template"] == "debug")
            .and_then(|row| row["profiles"]["roles"].get("validator"));
        assert!(debug_validator.is_none());
    });
}
