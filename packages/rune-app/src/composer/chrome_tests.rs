use super::draft::Attachment;
use crate::{Message, Phase, State, strings::t, transport::Command};
use rune::{Env, Key, KeyEvent, Mods, Runtime, edit::TextEdit};
use rune_theme_codenomad::catalogue;
use serde_json::{Value, json};
use std::sync::Arc;

fn node<'a>(tree: &'a Value, key: &str) -> Option<&'a Value> {
    if tree["key"] == key {
        return Some(tree);
    }
    tree["children"]
        .as_array()?
        .iter()
        .find_map(|child| node(child, key))
}

fn rect(rt: &Runtime<State>, key: &str) -> [f32; 4] {
    rt.elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("missing element {key}"))
        .rect
}

fn help(rt: &Runtime<State>, key: &str) -> Option<String> {
    rt.elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some(key))
        .and_then(|el| el.help)
}

fn click(rt: &mut Runtime<State>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    rt.frame(0.02);
}

fn press_key(rt: &mut Runtime<State>, key: Key) {
    let event = KeyEvent {
        key,
        mods: Mods::default(),
    };
    rt.key(event.clone());
    rt.key_up(event);
    rt.frame(0.02);
}

fn holding_backend() -> crate::backend::Backend {
    static LISTENER: std::sync::OnceLock<std::net::TcpListener> = std::sync::OnceLock::new();
    let listener = LISTENER.get_or_init(|| std::net::TcpListener::bind("127.0.0.1:0").unwrap());
    let addr = listener.local_addr().unwrap();
    crate::backend::Backend::unauthenticated(&format!("http://{addr}/")).unwrap()
}

fn chat_runtime(size: (f32, f32)) -> (Runtime<State>, codenomad_client::Receiver<Command>) {
    let (sender, receiver) = codenomad_client::bounded(8);
    let mut s = crate::init();
    s.phase = Phase::Ready;
    s.commands = Some(sender);
    s.composer.picker.set_attachments_supported(true);
    let mut rt = Runtime::new(s, crate::view, size, Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    rt.frame(0.0);
    (rt, receiver)
}

#[test]
fn attachment_bar_sits_above_editor_with_compact_icon_remove_and_visible_details() {
    let (mut rt, _rx) = chat_runtime((960.0, 640.0));
    rt.update(|s, _| {
        s.draft = TextEdit::new("@src/main.rs @planner ");
        assert!(s.composer.draft.attach(Attachment::Project {
            name: "main.rs".into(),
            path: "src/main.rs".into(),
            uri: "file:///repo/src/main.rs".into(),
            directory: false,
        }));
        assert!(s.composer.draft.attach(Attachment::Device {
            name: "preview.png".into(),
            mime: "image/png".into(),
            bytes: Arc::from([1_u8, 2, 3, 4]),
            token: None,
        }));
        assert!(s.composer.draft.attach(Attachment::Skill {
            id: "review".into(),
            name: "Review".into(),
        }));
        assert!(s.composer.draft.attach(Attachment::Agent("planner".into())));
    });
    rt.frame(0.0);

    let bar = rect(&rt, "composer-attachments");
    let field = rect(&rt, "composer");
    assert!(
        bar[1] + bar[3] <= field[1] + 0.5,
        "attachments bar must sit above the composer field: bar={bar:?}, field={field:?}"
    );

    let remove = rect(&rt, "remove-0");
    assert!(
        remove[2] <= 36.0 && remove[3] <= 36.0,
        "chip remove control must be a compact icon button, got {remove:?}"
    );
    let remove_label = t("sessionView.attachments.removeAriaLabel");
    assert_eq!(help(&rt, "remove-0").as_deref(), Some(remove_label));
    let tree = rt.accessibility_json();
    let remove_node = node(&tree, "remove-0").expect("remove-0 node");
    assert_eq!(remove_node["role"], "button");
    assert_eq!(remove_node["name"], remove_label);

    let locale = crate::strings::locale();
    let expected_project_detail = catalogue::format(
        locale,
        "promptInput.attachFiles.projectDetail",
        &[("path", "src/main.rs")],
    );
    let project_chip = node(&tree, "attachment-0").expect("project chip node");
    assert!(
        project_chip["children"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|child| child["name"] == expected_project_detail),
        "project chip must render shrinkable localized detail: {project_chip}"
    );
    let expected_device_detail = catalogue::format(
        locale,
        "promptInput.attachFiles.deviceDetail",
        &[("name", "preview.png"), ("bytes", "4")],
    );
    let device_chip = node(&tree, "attachment-1").expect("device chip node");
    assert!(
        device_chip["children"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|child| child["name"] == expected_device_detail),
        "device chip must render shrinkable localized detail: {device_chip}"
    );
    let skill_node = node(&tree, "attachment-2").expect("skill attachment node");
    assert_eq!(skill_node["description"], t("promptInput.skills.title"));

    // Keyboard Enter on the compact close control removes the attachment and returns focus to composer.
    rt.update(|_, tx| tx.focus("remove-0", true));
    rt.frame(0.0);
    press_key(&mut rt, Key::Enter);
    assert_eq!(rt.state.composer.draft.attachments.len(), 3);
    assert!(
        rt.elements()
            .iter()
            .any(|el| el.focused && el.path.contains("/composer/"))
    );
}

#[test]
fn footer_exposes_accessible_names_and_tooltips_for_navigation_stop_and_send() {
    let (mut rt, rx) = chat_runtime((960.0, 640.0));
    rt.update(|s, _| {
        s.phase = Phase::Streaming;
        let backend = holding_backend();
        let mut agent = crate::agent::Ui::new(crate::agent::start(backend, Arc::new(|| {})));
        agent.known = true;
        agent.online = true;
        agent.running = true;
        s.agent = Some(agent);
        s.messages = vec![
            Message {
                usage: None,
                completed: true,
                id: "m1".into(),
                role: "user".into(),
                body: "hello".into(),
                parts: vec![],
            }
            .into(),
        ];
        s.can_older = true;
        s.history_detached = true;
        s.draft = TextEdit::new("follow-up");
    });
    rt.frame(0.0);

    let tree = rt.accessibility_json();
    let oldest_node = node(&tree, "oldest").expect("oldest node");
    assert_eq!(
        oldest_node["name"],
        t("messageSection.scroll.toFirstAriaLabel")
    );
    let latest_node = node(&tree, "latest").expect("latest node");
    assert_eq!(latest_node["name"], t("rune.latest"));
    let stop_node = node(&tree, "composer-stop").expect("stop node");
    assert_eq!(stop_node["name"], t("rune.stop"));
    assert_eq!(
        stop_node["description"],
        t("promptInput.stopSession.ariaLabel")
    );
    assert_eq!(
        help(&rt, "composer-stop").as_deref(),
        Some(t("promptInput.stopSession.title"))
    );
    let send_node = node(&tree, "send").expect("send node");
    assert_eq!(send_node["name"], t("promptInput.overlay.send"));
    assert_eq!(send_node["description"], t("promptInput.send.ariaLabel"));
    assert!(
        help(&rt, "send")
            .as_deref()
            .is_some_and(|h| h.starts_with(t("promptInput.send.ariaLabel")))
    );

    // Queue follow-up preference keeps the visible Label in Name ("Send") and updates description/tooltip.
    rt.update(|s, _| {
        crate::settings::fixture_settings(s, json!({ "followUpBehavior": "queue" }));
    });
    rt.frame(0.0);
    let queued_tree = rt.accessibility_json();
    let queued_send = node(&queued_tree, "send").expect("send node");
    assert_eq!(queued_send["name"], t("promptInput.overlay.send"));
    assert_eq!(
        queued_send["description"],
        t("promptInput.send.queueAriaLabel")
    );
    assert!(
        help(&rt, "send")
            .as_deref()
            .is_some_and(|h| h.starts_with(t("promptInput.send.queueAriaLabel")))
    );

    // Re-attach history so Send is enabled, then keyboard Enter on Send submits the prompt.
    rt.update(|s, _| {
        s.history_detached = false;
    });
    rt.frame(0.0);
    rt.update(|_, tx| tx.focus("send", true));
    rt.frame(0.0);
    press_key(&mut rt, Key::Enter);
    let Command::Prompt(prompt) = rx.try_recv().expect("submitted prompt") else {
        panic!("expected prompt command");
    };
    assert_eq!(prompt.text, "follow-up");
    assert!(
        rx.try_recv().is_err(),
        "Enter on Send must activate exactly once"
    );
}

#[test]
fn footer_shows_reading_status_badge_and_keeps_narrow_mobile_layout_unclipped() {
    let (mut rt, _rx) = chat_runtime((320.0, 568.0));
    rt.update(|s, _| {
        s.messages = vec![
            Message {
                usage: None,
                completed: true,
                id: "m1".into(),
                role: "assistant".into(),
                body: "ready".into(),
                parts: vec![],
            }
            .into(),
        ];
        s.can_older = true;
        s.history_detached = true;
        assert!(s.composer.draft.attach(Attachment::Project {
            name: "view.rs".into(),
            path: "packages/rune-app/src/composer/very/deep/nested/path/view.rs".into(),
            uri: "file:///repo/packages/rune-app/src/composer/very/deep/nested/path/view.rs".into(),
            directory: false,
        }));
        s.composer.device.choosing = true;
    });
    rt.frame(0.0);

    let tree = rt.accessibility_json();
    let reading = node(&tree, "composer-reading-files").expect("reading files badge");
    assert_eq!(reading["role"], "status");
    assert!(
        reading["children"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|child| child["name"] == t("promptInput.attachFiles.reading"))
            || reading["name"] == t("promptInput.attachFiles.reading")
    );

    // Every footer control and long-path attachment remove button stays within the 320px viewport.
    for key in [
        "attachment-0",
        "remove-0",
        "oldest",
        "latest",
        "composer-more:trigger",
        "send",
    ] {
        let r = rect(&rt, key);
        assert!(
            r[0] >= -0.5 && r[0] + r[2] <= 320.5,
            "{key} clipped outside 320px viewport: {r:?}"
        );
    }
}

#[test]
fn composer_menu_exposes_icons_and_localized_attach_help() {
    let (mut rt, _rx) = chat_runtime((960.0, 640.0));
    click(&mut rt, "composer-more:trigger");
    let tree = rt.accessibility_json();
    let attach = node(&tree, "composer-more:item:attach").expect("attach menu item");
    assert_eq!(attach["description"], t("promptInput.attachFiles.help"));
    for item_key in [
        "composer-more:item:queue",
        "composer-more:item:attach",
        "composer-more:item:clear",
    ] {
        assert!(
            rt.find(item_key).is_some(),
            "expected menu row {item_key} to be mounted"
        );
    }
    press_key(&mut rt, Key::Escape);

    rt.update(|s, _| s.composer.picker.set_attachments_supported(false));
    rt.frame(0.0);
    click(&mut rt, "composer-more:trigger");
    let unsupported_tree = rt.accessibility_json();
    let unsupported_attach =
        node(&unsupported_tree, "composer-more:item:attach").expect("attach menu item");
    assert_eq!(
        unsupported_attach["description"],
        t("rune.attachments_unavailable")
    );
}

#[test]
fn composer_alerts_render_as_structured_field_errors() {
    let (mut rt, _rx) = chat_runtime((960.0, 640.0));
    rt.update(|s, _| {
        s.composer.send_error = true;
        s.composer.device.notice = Some("report.bin: exceeds 5 MiB per file.".into());
    });
    rt.frame(0.0);

    let tree = rt.accessibility_json();
    let send_err = node(&tree, "composer-send-error").expect("send error alert");
    assert_eq!(send_err["role"], "alert");
    assert_eq!(send_err["name"], t("promptInput.send.errorTitle"));

    let device_err = node(&tree, "composer-device-notice").expect("device notice alert");
    assert_eq!(device_err["role"], "alert");
    assert_eq!(device_err["name"], "report.bin: exceeds 5 MiB per file.");
}

#[test]
fn hebrew_rtl_attachment_details_render_localized_and_before_close() {
    fn hebrew(s: &State, cx: &mut rune::Cx<State>) -> rune::El {
        crate::strings::with_locale("he", || crate::view(s, cx))
    }

    let mut s = crate::init();
    s.phase = Phase::Ready;
    s.composer.picker.set_attachments_supported(true);
    s.composer.draft.attachments.push(Attachment::Project {
        name: "main.rs".into(),
        path: "src/main.rs".into(),
        uri: "file:///repo/src/main.rs".into(),
        directory: false,
    });
    s.composer.draft.attachments.push(Attachment::Device {
        name: "preview.png".into(),
        mime: "image/png".into(),
        bytes: Arc::from([1u8, 2, 3, 4]),
        token: None,
    });
    let mut rt = Runtime::new(s, hebrew, (960.0, 640.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    rt.frame(0.0);

    let tree = rt.accessibility_json();
    let expected_project = catalogue::format(
        "he",
        "promptInput.attachFiles.projectDetail",
        &[("path", "src/main.rs")],
    );
    let expected_device = catalogue::format(
        "he",
        "promptInput.attachFiles.deviceDetail",
        &[("name", "preview.png"), ("bytes", "4")],
    );
    let project_chip = node(&tree, "attachment-0").expect("hebrew project chip");
    assert!(
        project_chip["children"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|child| child["name"] == expected_project),
        "hebrew project chip must render localized detail: {project_chip}"
    );
    let device_chip = node(&tree, "attachment-1").expect("hebrew device chip");
    assert!(
        device_chip["children"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|child| child["name"] == expected_device),
        "hebrew device chip must render localized detail: {device_chip}"
    );

    // In RTL, the trailing close button sits on the left edge of each chip.
    for (chip_key, remove_key) in [("attachment-0", "remove-0"), ("attachment-1", "remove-1")] {
        let chip_rect = rect(&rt, chip_key);
        let remove_rect = rect(&rt, remove_key);
        assert!(
            remove_rect[0] >= chip_rect[0] - 0.5
                && remove_rect[0] + remove_rect[2] < chip_rect[0] + chip_rect[2] * 0.5,
            "RTL close button {remove_key} must trail on the left side of {chip_key}: chip={chip_rect:?}, remove={remove_rect:?}"
        );
    }
}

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
fn co3_co4_four_selectors_agent_recents_shortcuts_and_no_stray_older_button() {
    use codenomad_client::prompt_catalogue::Named;

    fn has_state(node: &Value, expected: &str) -> bool {
        node["states"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|state| state == expected)
    }

    let make_agent = || {
        let backend = holding_backend();
        let mut agent = crate::agent::Ui::new(crate::agent::start(backend, Arc::new(|| {})));
        agent.known = true;
        agent.online = true;
        agent.fixture_ready();
        agent.models = vec![
            crate::agent_api::Model {
                reference: json!({"id": "fable-5.2", "providerID": "anthropic"}),
                label: "anthropic · Fable 5.2".into(),
                included: false,
                limit: None,
            },
            crate::agent_api::Model {
                reference: json!({"id": "fable-5.2", "providerID": "anthropic", "variant": "high"}),
                label: "anthropic · Fable 5.2 · high".into(),
                included: false,
                limit: None,
            },
            crate::agent_api::Model {
                reference: json!({"id": "sonnet-4", "providerID": "anthropic"}),
                label: "anthropic · Sonnet 4".into(),
                included: false,
                limit: None,
            },
        ];
        agent.current =
            Some(json!({"id": "fable-5.2", "providerID": "anthropic", "variant": "high"}));
        agent.current_agent = Some("build".into());
        agent.agents = vec![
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
                description: "Planning mode without file writes".into(),
                primary: true,
                model: None,
            },
            Named {
                id: "explore".into(),
                name: "Explore".into(),
                description: "Subagent only".into(),
                primary: false,
                model: None,
            },
        ];
        agent.record_recent_model(
            &json!({"id": "fable-5.2", "providerID": "anthropic", "variant": "high"}),
        );
        agent.record_recent_model(&json!({"id": "sonnet-4", "providerID": "anthropic"}));
        agent
    };

    let (mut rt, _rx) = chat_runtime((1280.0, 800.0));
    rt.update(|s, _| {
        s.can_older = true;
        s.agent = Some(make_agent());
    });
    rt.frame(0.0);
    rt.frame(0.02);

    // CO3: no stray ↑ ("older") button when there is no history error.
    assert!(
        rt.find("older").is_none(),
        "stray older button must not appear in composer footer during normal paging"
    );

    // CO3 + CO4: Agent, Model, Thinking exist in Solid order with balanced widths and shortcut tooltips.
    let agent_rect = rect(&rt, "composer-agent-selector");
    let model_rect = rect(&rt, "composer-model-selector");
    let thinking_rect = rect(&rt, "composer-thinking-selector");
    let footer_rect = rect(&rt, "composer-footer");
    assert!(agent_rect[0] < model_rect[0] && model_rect[0] < thinking_rect[0]);
    assert!(agent_rect[2] > 120.0 && model_rect[2] > 160.0 && thinking_rect[2] > 140.0);
    assert!(thinking_rect[0] + thinking_rect[2] < footer_rect[0] + footer_rect[2]);

    let agent_help = help(&rt, "composer-agent-selector").expect("agent tooltip");
    let model_help = help(&rt, "composer-model-selector").expect("model tooltip");
    let thinking_help = help(&rt, "composer-thinking-selector").expect("thinking tooltip");
    assert!(agent_help.contains("Build"), "agent tooltip: {agent_help}");
    assert!(
        agent_help.contains("Shift+A") || agent_help.contains("⇧⌘A") || agent_help.contains("⇧A"),
        "agent shortcut tooltip: {agent_help}"
    );
    assert!(
        model_help.contains("Shift+M") || model_help.contains("⇧⌘M") || model_help.contains("⇧M"),
        "model shortcut tooltip: {model_help}"
    );
    assert!(
        thinking_help.contains("Shift+T")
            || thinking_help.contains("⇧⌘T")
            || thinking_help.contains("⇧T"),
        "thinking shortcut tooltip: {thinking_help}"
    );

    // Clicking Agent opens its menu with only primary agents (not subagent "Explore").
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
    click(&mut rt, "composer-agent-selector");
    let open_tree = rt.accessibility_json();
    assert!(has_state(
        node(&open_tree, "composer-agent-selector").expect("agent expanded"),
        "expanded"
    ));
    let mut agent_options = Vec::new();
    collect_option_names(&open_tree, &mut agent_options);
    assert_eq!(
        agent_options,
        vec!["Build".to_owned(), "Plan".to_owned()],
        "agent menu must list primary agents and exclude subagent Explore"
    );

    // Outside click on Model dismisses the Agent PopupList; clicking Model again opens it with Recents.
    click(&mut rt, "composer-model-selector");
    assert!(!has_state(
        node(&rt.accessibility_json(), "composer-agent-selector").expect("agent dismissed"),
        "expanded"
    ));
    click(&mut rt, "composer-model-selector");
    let model_tree = rt.accessibility_json();
    assert!(has_state(
        node(&model_tree, "composer-model-selector").expect("model expanded"),
        "expanded"
    ));
    assert!(
        rt.find("model-recents-heading").is_none(),
        "BA21: model picker must not render a History/Recents section"
    );
    assert!(
        rt.find("model-group-0").is_some(),
        "BA21: model picker must group models under provider headings"
    );
    // Outside click on Agent dismisses the floating Model popover; clicking Agent again opens it.
    rt.update(|s, _| {
        if let Some(agent) = s.agent.as_mut() {
            agent.fixture_ready();
        }
    });
    rt.frame(0.0);
    click(&mut rt, "composer-agent-selector");
    assert!(!has_state(
        node(&rt.accessibility_json(), "composer-model-selector")
            .expect("model dismissed by outside click"),
        "expanded"
    ));
    click(&mut rt, "composer-agent-selector");
    let switched_back = rt.accessibility_json();
    assert!(!has_state(
        node(&switched_back, "composer-model-selector").expect("model closed by agent"),
        "expanded"
    ));
    assert!(has_state(
        node(&switched_back, "composer-agent-selector").expect("agent reopened"),
        "expanded"
    ));

    // Narrow / mobile viewport (411x914): footer fits cleanly without overflow.
    let (mut mobile_rt, _mrx) = chat_runtime((411.0, 914.0));
    mobile_rt.update(|s, _| {
        s.agent = Some(make_agent());
    });
    mobile_rt.frame(0.02);
    mobile_rt.frame(0.02);
    let send_rect = rect(&mobile_rt, "send");
    assert!(
        send_rect[0] + send_rect[2] <= 411.5,
        "mobile footer must fit inside 411px: send={send_rect:?}"
    );
}

#[test]
fn co5_resize_handle_drag_and_keyboard_adjust_composer_height() {
    let (mut rt, _rx) = chat_runtime((960.0, 720.0));
    rt.frame(0.02);
    let container_rect = rect(&rt, "session-composer");
    let slot_rect = rect(&rt, "composer-editor-slot");
    let handle_rect = rect(&rt, "composer-resize-handle");
    let bar = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("composer-resize-bar"))
        .expect("composer-resize-bar");
    let before = rect(&rt, "composer");
    assert!(
        ((slot_rect[1] - container_rect[1]) - 1.0).abs() <= 0.5,
        "BA90: resize handle must take zero flow height so only the 1px top hairline separates container and editor: container={container_rect:?}, slot={slot_rect:?}"
    );
    assert!(
        (handle_rect[1] - (container_rect[1] - 4.0)).abs() <= 0.5
            && (handle_rect[3] - 9.0).abs() <= 0.5,
        "BA90: resize handle must overlay top edge (-4px, height 9px): handle={handle_rect:?}, container={container_rect:?}"
    );
    assert!(
        bar.opacity <= 0.01,
        "BA91: resize bar must stay hidden at rest: opacity={}",
        bar.opacity
    );
    assert!(
        (bar.rect[2] - handle_rect[2]).abs() <= 0.5 && (bar.rect[3] - 4.0).abs() <= 0.5,
        "BA91: resize bar must be full-width 4px (no centered pill): bar={:?}, handle={handle_rect:?}",
        bar.rect
    );
    assert_eq!(
        bar.fill,
        rune_theme_codenomad::kit(false).c.bg_accent,
        "BA91: resize bar must use accent-primary"
    );
    let handle_children = rt
        .elements()
        .into_iter()
        .filter(|el| {
            el.path.contains("/composer-resize-handle/")
                && el.key.as_deref() != Some("composer-resize-bar")
        })
        .count();
    assert_eq!(
        handle_children, 0,
        "BA91: legacy centered grip/rule children must be removed from resize handle"
    );
    assert_eq!(
        help(&rt, "composer-resize-handle").as_deref(),
        Some(t("promptInput.resizeHandle.title"))
    );

    // Drag upward by 90px grows the composer height and reveals the full-width 4px bar.
    let cx = handle_rect[0] + handle_rect[2] * 0.5;
    let cy = handle_rect[1] + handle_rect[3] * 0.5;
    rt.pointer_down(cx, cy);
    rt.frame(0.02);
    let active_bar = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("composer-resize-bar"))
        .expect("active composer-resize-bar");
    assert!(
        active_bar.opacity > 0.95,
        "BA91: full-width 4px bar must be visible while resizing: opacity={}",
        active_bar.opacity
    );
    rt.pointer_move(cx, cy - 90.0);
    rt.frame(0.02);
    rt.pointer_up(cx, cy - 90.0);
    rt.frame(0.02);
    rt.frame(0.02);
    let after = rect(&rt, "composer");
    assert!(
        after[3] > before[3] + 40.0,
        "dragging resize handle up must grow composer height: before={before:?}, after={after:?}"
    );

    // Home resets custom height ratio back to default.
    rt.update(|_, tx| tx.focus("composer-resize-handle", true));
    rt.frame(0.02);
    press_key(&mut rt, Key::Home);
    rt.frame(0.02);
    assert!(rt.state.composer.height_ratio.is_none());
}

#[test]
fn co6_co7_tapping_composer_focuses_editor_and_accepts_non_ascii_guillemets() {
    let (mut rt, _rx) = chat_runtime((960.0, 640.0));
    // Focus another control first to verify tapping "composer" steals focus cleanly.
    rt.update(|_, tx| tx.focus("composer-more:trigger", true));
    rt.frame(0.02);
    assert!(!rt.state.draft.focused);

    click(&mut rt, "composer");
    assert!(
        rt.state.draft.focused,
        "tapping composer must focus the composer editor"
    );
    let sample = "Essai banc réel Rune — réponds seulement « ok ».";
    for ch in sample.chars() {
        press_key(&mut rt, Key::Text(ch.to_string()));
    }
    assert_eq!(
        rt.state.draft.text, sample,
        "non-ASCII characters including guillemets « » must be preserved verbatim"
    );
}

#[test]
fn co8_co9_four_selectors_uniform_active_style_and_no_up_arrow_in_footer() {
    use codenomad_client::prompt_catalogue::Named;
    use rune_theme_codenomad::kit;

    fn has_state(node: &Value, expected: &str) -> bool {
        node["states"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|state| state == expected)
    }

    for dark in [false, true] {
        for phase in [Phase::Ready, Phase::Streaming] {
            let mut s = crate::init();
            crate::gallery::shell::fixture(&mut s);
            let project = s.screen.launcher().unwrap().project.clone().unwrap();
            let mut backend = holding_backend();
            backend.workspace = project.id.clone();
            backend.session = "ses-1".into();
            if let Some(l) = s.screen.launcher_mut() {
                l.connection = Some(backend.clone());
            }
            let mut ui = crate::workspace::Ui::new();
            ui.mark_ready();
            s.workspace = Some(ui);
            s.phase = phase;
            crate::workspace::opened(&mut s, &project);
            let _ = crate::workspace::bound(&mut s, &backend);
            crate::git::connected(&mut s, &backend);
            crate::git::fixture_worktrees(&mut s);

            let mut agent = crate::agent::Ui::new(crate::agent::start(backend, Arc::new(|| {})));
            agent.known = true;
            agent.online = true;
            agent.running = phase == Phase::Streaming;
            agent.fixture_ready();
            agent.models = vec![
                crate::agent_api::Model {
                    reference: json!({"id": "fable-5.2", "providerID": "anthropic"}),
                    label: "anthropic · Fable 5.2".into(),
                    included: false,
                    limit: None,
                },
                crate::agent_api::Model {
                    reference: json!({"id": "fable-5.2", "providerID": "anthropic", "variant": "high"}),
                    label: "anthropic · Fable 5.2 · high".into(),
                    included: false,
                    limit: None,
                },
            ];
            agent.current =
                Some(json!({"id": "fable-5.2", "providerID": "anthropic", "variant": "high"}));
            agent.current_agent = Some("build".into());
            agent.agents = vec![Named {
                id: "build".into(),
                name: "Build".into(),
                description: "Default coding agent".into(),
                primary: true,
                model: None,
            }];
            s.agent = Some(agent);
            s.can_older = true;
            crate::settings::fixture_transcript(
                &mut s,
                json!({ "showMessageTimeline": true, "scrollControlsInTimelineCorner": true }),
            );

            let mut rt = Runtime::new(
                s,
                |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
                (1600.0, 900.0),
                Env::new(dark, 1.0),
            );
            rt.frame(0.0);
            rt.frame(0.02);
            rt.update(|s, tx| {
                crate::timeline::poll(s, tx);
            });
            rt.frame(0.02);

            let phase_name = if phase == Phase::Streaming {
                "Streaming"
            } else {
                "Ready"
            };
            let expected_muted = kit(dark).c.text_faint;
            let expected_primary = kit(dark).c.text_base;
            let tree = rt.accessibility_json();
            let elements = rt.elements();

            for key in [
                "session-worktree-trigger",
                "composer-agent-selector",
                "composer-model-selector",
                "composer-thinking-selector",
            ] {
                let a11y = node(&tree, key).unwrap_or_else(|| panic!("missing a11y node {key}"));
                assert!(
                    !has_state(a11y, "disabled"),
                    "CO8 {key} must be active (not disabled) in {phase_name} dark={dark}: {a11y}"
                );
                let prefix_key = format!("{key}:prefix");
                let value_key = format!("{key}:value");
                let prefix_el = elements
                    .iter()
                    .find(|el| el.key.as_deref() == Some(prefix_key.as_str()))
                    .unwrap_or_else(|| panic!("missing {prefix_key}"));
                let value_el = elements
                    .iter()
                    .find(|el| el.key.as_deref() == Some(value_key.as_str()))
                    .unwrap_or_else(|| panic!("missing {value_key}"));
                assert_eq!(
                    prefix_el.text_color,
                    Some(expected_muted),
                    "CO8 {key} prefix must use text-muted in {phase_name} dark={dark}"
                );
                assert_eq!(
                    value_el.text_color,
                    Some(expected_primary),
                    "CO8 {key} value must use text-primary in {phase_name} dark={dark}"
                );
            }

            // CO9 + SH20: clean footer order with no stray ↑ / older button and no idle mic button
            // inside composer-footer; trailing order is …, Stop, Send, scroll-corner (⤒ / ⤓).
            let footer_r = rect(&rt, "composer-footer");
            let wt_r = rect(&rt, "session-worktree-trigger");
            let ag_r = rect(&rt, "composer-agent-selector");
            let md_r = rect(&rt, "composer-model-selector");
            let th_r = rect(&rt, "composer-thinking-selector");
            let more_r = rect(&rt, "composer-more:trigger");
            let stop_r = rect(&rt, "composer-stop");
            let send_r = rect(&rt, "send");
            let scroll_first_r = rect(&rt, "composer-scroll-first");
            let scroll_latest_r = rect(&rt, "composer-scroll-latest");
            assert!(
                rt.find("composer-voice").is_none(),
                "SH20 idle dictation mic button must not clutter composer-footer when dictation is inactive"
            );
            assert!(
                wt_r[0] < ag_r[0]
                    && ag_r[0] < md_r[0]
                    && md_r[0] < th_r[0]
                    && th_r[0] < more_r[0]
                    && more_r[0] < stop_r[0]
                    && stop_r[0] < send_r[0]
                    && send_r[0] < scroll_first_r[0]
                    && scroll_first_r[0] < scroll_latest_r[0],
                "CO9/SH20 footer control order violated: wt={wt_r:?} ag={ag_r:?} md={md_r:?} th={th_r:?} more={more_r:?} stop={stop_r:?} send={send_r:?} first={scroll_first_r:?} latest={scroll_latest_r:?}"
            );
            assert!(
                rt.find("older").is_none(),
                "CO9 stray up-arrow older button must not render during normal operation"
            );

            // Even when history_error occurs, the retry action must NEVER inject an ↑ arrow into composer-footer.
            rt.update(|s, _| s.history_error = true);
            rt.frame(0.02);
            if let Some(retry_el) = rt
                .elements()
                .into_iter()
                .find(|el| el.key.as_deref() == Some("older"))
            {
                assert!(
                    retry_el.rect[1] >= footer_r[1] + footer_r[3] - 1.0,
                    "CO9 history retry must sit outside composer-footer, not inside it: retry={:?} footer={footer_r:?}",
                    retry_el.rect
                );
            }

            if phase == Phase::Streaming {
                click(&mut rt, "session-worktree-trigger");
                let tree = rt.accessibility_json();
                let other = node(&tree, "session-worktree-option-review").expect("worktree menu");
                assert!(has_state(other, "disabled"));
                click(&mut rt, "session-worktree-option-review");
                assert!(rt.find("session-worktree-option-review").is_some());
                press_key(&mut rt, Key::Escape);
            }

            // Truly disabled selectors (in-flight agent.busy) adopt muted disabled styling.
            rt.update(|s, _| {
                if let Some(a) = s.agent.as_mut() {
                    a.busy = true;
                }
            });
            rt.frame(0.02);
            let busy_tree = rt.accessibility_json();
            let busy_els = rt.elements();
            for key in [
                "composer-agent-selector",
                "composer-model-selector",
                "composer-thinking-selector",
            ] {
                assert!(has_state(node(&busy_tree, key).unwrap(), "disabled"));
                let value_key = format!("{key}:value");
                let value_el = busy_els
                    .iter()
                    .find(|el| el.key.as_deref() == Some(value_key.as_str()))
                    .unwrap();
                assert_eq!(value_el.text_color, Some(expected_muted));
            }
        }
    }
}

#[test]
fn thinking_inherits_only_down_the_current_session_branch() {
    let mut s = crate::init();
    let mut backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.workspace = "project-a".into();
    s.composer.picker.bind(backend.clone());
    s.workspace = Some(crate::workspace::Ui::new());
    for (child, parent) in [("child", "root"), ("nested", "child"), ("sibling", "root")] {
        crate::workspace::fixture_session_marker(
            &mut s,
            child,
            Some(parent),
            crate::workspace::SessionRowStatus::Working,
        );
    }
    let select = |s: &mut State, id: &str| {
        s.agent = Some(crate::agent::Ui::new(
            crate::agent::Handle::test_for_session(id),
        ));
        crate::settings::model_thinking_selection(s, "provider", "model")
    };
    assert_eq!(select(&mut s, "root"), None);
    crate::settings::set_model_thinking_selection(&mut s, "provider", "model", Some("high"));
    assert_eq!(select(&mut s, "other"), None);
    assert_eq!(select(&mut s, "child").as_deref(), Some("high"));
    crate::settings::set_model_thinking_selection(&mut s, "provider", "model", Some("low"));
    assert_eq!(select(&mut s, "nested").as_deref(), Some("low"));
    assert_eq!(select(&mut s, "sibling").as_deref(), Some("high"));
    crate::settings::set_model_thinking_selection(&mut s, "provider", "model", None);
    assert_eq!(select(&mut s, "sibling").as_deref(), Some(""));
    assert_eq!(select(&mut s, "root").as_deref(), Some("high"));
    s.workspace = None;
    backend.client.record_session_children(
        "project-a",
        [codenomad_client::http::ChildSession {
            id: "direct-child".into(),
            parent_id: "root".into(),
            title: "Child".into(),
            updated: 1,
        }],
    );
    assert_eq!(select(&mut s, "direct-child").as_deref(), Some("high"));
    backend.workspace = "another-worktree".into();
    s.composer.picker.bind(backend);
    assert_eq!(select(&mut s, "root").as_deref(), Some("high"));
    s.composer
        .picker
        .bind(crate::backend::Backend::unauthenticated("http://127.0.0.1:10/").unwrap());
    assert_eq!(select(&mut s, "root"), None);
}

#[test]
fn ba21_ba24_ba29_floating_model_picker_default_agent_and_remembered_thinking() {
    use crate::agent_api::Model;
    use codenomad_client::prompt_catalogue::Named;
    use serde_json::json;

    let (handle, jobs_rx, _results_tx) = crate::agent::Handle::test_with_jobs_for("ses_one");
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
    // The session has low while an obsolete model-wide entry says high.
    ui.current = Some(json!({"id": "claude-opus", "providerID": "anthropic", "variant": "low"}));

    let (mut rt, _cmd_rx) = chat_runtime((1280.0, 800.0));
    rt.state
        .composer
        .picker
        .bind(crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap());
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

    // A global preference must never change this session's native model.
    let thinking_trigger = node(&tree, "composer-thinking-selector").expect("thinking trigger");
    assert!(
        thinking_trigger["name"]
            .as_str()
            .is_some_and(|name| name.contains("low")),
        "Expected the session's own level: {thinking_trigger}"
    );
    let mut synced_ref = None;
    while let Ok(job) = jobs_rx.try_recv() {
        if let crate::agent::Job::Act(crate::agent_api::Action::Model(reference), _) = job {
            synced_ref = Some(reference);
        }
    }
    assert_eq!(
        synced_ref, None,
        "A model-wide preference must not trigger a session write"
    );
    assert!(
        !super::view::sync_remembered_thinking(&mut rt.state),
        "BA29 must not re-dispatch duplicate Action::Model while already synced"
    );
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
        super::send(s, tx, false);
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

    // Choosing a thinking variant updates the current session.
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
    assert_eq!(
        crate::settings::model_thinking_selection(&rt.state, "anthropic", "claude-opus").as_deref(),
        Some("low"),
        "Expected the current session's choice"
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
fn ba33_composer_field_is_compact_bordered_and_blue_on_focus() {
    use rune_theme_codenomad::kit;

    let (mut rt, _rx) = chat_runtime((960.0, 640.0));
    rt.update(|s, _| {
        s.draft.focused = false;
    });
    rt.frame(0.02);

    let slot_r = rect(&rt, "composer-editor-slot");
    let field_r = rect(&rt, "composer");
    let input_r = rect(&rt, "input");
    assert!(
        slot_r[3] <= 108.0,
        "BA33 composer editor slot must stay compact (~104px, no vertical bloat): slot={slot_r:?}"
    );
    assert!(
        (slot_r[3] - field_r[3]).abs() <= 2.0,
        "BA33 composer editor slot must wrap the editor cleanly without dead padding: slot={slot_r:?} field={field_r:?}"
    );
    assert!(
        input_r[1] - slot_r[1] <= 12.0,
        "BA33 prompt placeholder/input must sit near the top of the editor slot: input={input_r:?} slot={slot_r:?}"
    );

    let k = kit(false);
    let rest_slot = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("composer-editor-slot"))
        .expect("composer-editor-slot");
    assert_eq!(
        rest_slot.border_color,
        Some(k.c.border_base),
        "BA33 unfocused composer slot must have 1px border-base border"
    );

    click(&mut rt, "composer");
    assert!(rt.state.draft.focused);
    let focused_slot = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("composer-editor-slot"))
        .expect("focused composer-editor-slot");
    let focused_border = focused_slot
        .border_color
        .expect("BA33 focused composer slot must carry a border");
    assert_ne!(
        focused_border, k.c.border_base,
        "BA33 focused border must differ from resting border"
    );
    assert!(
        focused_border.b > focused_border.r && focused_border.b > focused_border.g,
        "BA33 focused composer slot must display blue accent-primary border: {focused_border:?}"
    );

    // Shell mode switches the composer border to the green status-success-ring accent.
    rt.update(|s, _| {
        s.composer.shell_mode = true;
    });
    rt.frame(0.02);
    let shell_slot = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("composer-editor-slot"))
        .expect("shell-mode composer-editor-slot");
    let shell_border = shell_slot
        .border_color
        .expect("BA33 shell-mode composer slot must carry a border");
    assert_ne!(
        shell_border, focused_border,
        "BA33 shell-mode border must differ from normal focus border"
    );
    assert!(
        shell_border.g > shell_border.r && shell_border.g > shell_border.b,
        "BA33 shell-mode composer slot must display green status-success-ring border: {shell_border:?}"
    );
}

#[test]
fn ba46_agent_menu_has_search_input_and_two_line_rows() {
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
    assert!(
        rt.find("composer-agent-menu").is_some(),
        "BA46 agent menu popover must open"
    );
    assert!(
        rt.find("agent-search").is_some(),
        "BA46 agent menu must render a search input at the top"
    );
    let search_r = rect(&rt, "agent-search");
    let build_r = rect(&rt, "agent-option-build");
    let plan_r = rect(&rt, "agent-option-plan");
    assert!(
        search_r[1] + search_r[3] <= build_r[1] + 2.0,
        "BA46 search input must sit above agent rows: search={search_r:?} build={build_r:?}"
    );
    assert!(
        build_r[3] >= 30.0 && plan_r[3] >= 30.0,
        "BA46 agent rows with descriptions must render on two lines: build={build_r:?} plan={plan_r:?}"
    );
    assert!(
        rt.elements()
            .iter()
            .any(|el| el.text.as_deref() == Some("Read-only planning mode")),
        "BA46 second line must render the agent description"
    );

    // Typing filters the list by description or name; Enter commits the matching agent.
    for ch in "planning".chars() {
        press_key(&mut rt, Key::Text(ch.to_string()));
    }
    assert!(
        rt.find("agent-option-build").is_none(),
        "BA46 search query 'planning' must filter out Build"
    );
    assert!(
        rt.find("agent-option-plan").is_some(),
        "BA46 search query 'planning' must keep Plan"
    );
    press_key(&mut rt, Key::Enter);
    assert!(
        rt.find("composer-agent-menu").is_none(),
        "BA46 Enter must commit choice and close agent menu"
    );
    let mut chosen = None;
    while let Ok(job) = jobs_rx.try_recv() {
        if let crate::agent::Job::Act(crate::agent_api::Action::Agent(id), _) = job {
            chosen = Some(id);
        }
    }
    assert_eq!(chosen.as_deref(), Some("plan"));
}

#[test]
fn touch_composer_enlarges_footer_and_attachment_remove_targets_with_bottom_clearance() {
    let (mut rt, _rx) = chat_runtime((400.0, 800.0));
    rt.set_touch_controls(true);
    rt.update(|s, _| {
        s.composer.picker.set_attachments_supported(true);
        assert!(s.composer.draft.attach(Attachment::Device {
            name: "photo.png".into(),
            mime: "image/png".into(),
            bytes: Arc::from([1u8, 2, 3]),
            token: None,
        }));
    });
    rt.frame(0.0);
    rt.frame(0.02);

    let footer_section = rect(&rt, "composer-footer-section");
    let footer = rect(&rt, "composer-footer");
    let more = rect(&rt, "composer-more:trigger");
    let stop = rect(&rt, "composer-stop");
    let send = rect(&rt, "send");
    let remove = rect(&rt, "remove-0");

    assert!(
        footer[3] >= 40.0 - 0.5
            && more[3] >= 40.0 - 0.5
            && stop[3] >= 40.0 - 0.5
            && send[3] >= 40.0 - 0.5,
        "touch composer footer controls must meet touch target height: footer={footer:?} more={more:?} stop={stop:?} send={send:?}"
    );
    assert!(
        remove[2] >= 40.0 - 0.5 && remove[3] >= 40.0 - 0.5,
        "touch attachment remove button must meet touch target size: remove={remove:?}"
    );
    assert!(
        (footer_section[1] + footer_section[3]) - (footer[1] + footer[3]) >= 7.5,
        "touch composer footer must keep bottom breathing room above the gesture edge: section={footer_section:?} footer={footer:?}"
    );
}

#[test]
fn attachment_error_banner_can_be_dismissed_by_button_and_clears_on_edit() {
    let (mut rt, _rx) = chat_runtime((400.0, 800.0));
    rt.update(|s, _| {
        s.composer.device.notice = Some("clip.mp4: exceeds 5 MiB per file.".into());
    });
    rt.frame(0.0);

    let tree = rt.accessibility_json();
    let alert = node(&tree, "composer-device-notice").expect("device notice alert");
    assert_eq!(alert["role"], "alert");
    let dismiss = node(&tree, "composer-device-notice-dismiss").expect("dismiss button");
    assert_eq!(dismiss["role"], "button");
    assert_eq!(dismiss["name"], t("toolCall.question.actions.dismiss"));

    click(&mut rt, "composer-device-notice-dismiss");
    assert!(rt.state.composer.device.notice.is_none());
    assert!(rt.find("composer-device-notice").is_none());

    // Re-trigger notice and verify the next composer edit also clears it.
    rt.update(|s, _| {
        s.composer.device.notice = Some("clip.mp4: exceeds 5 MiB per file.".into());
    });
    rt.frame(0.0);
    assert!(rt.find("composer-device-notice").is_some());

    rt.update(|s, tx| {
        s.draft = rune::edit::TextEdit::new("next message");
        super::view::changed(s, tx);
    });
    rt.frame(0.0);
    assert!(rt.state.composer.device.notice.is_none());
    assert!(rt.find("composer-device-notice").is_none());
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
    super::model_picker::overlay(&rt.state, &mut layer);
    layer.clear();
    super::model_picker::overlay(&rt.state, &mut layer);

    // Large pasted shell draft with no held/saved commands evaluates can_send without blocking.
    rt.update(|s, _| {
        s.composer.shell_mode = true;
        s.draft = rune::edit::TextEdit::new("echo [pasted #1]");
        s.composer.draft.attach(super::draft::Attachment::Pasted {
            id: 1,
            text: std::sync::Arc::from("x".repeat(64 * 1024)),
        });
    });
    assert!(super::can_send(&rt.state));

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
fn sync_remembered_thinking_preserves_session_variant_without_valid_saved_override() {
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
    // and sync_remembered_thinking does not reset the session to the default variant.
    let tree = rt.accessibility_json();
    let trigger = node(&tree, "composer-thinking-selector").expect("thinking trigger");
    assert!(
        trigger["name"]
            .as_str()
            .is_some_and(|name| name.contains("high")),
        "thinking trigger must keep session variant 'high' when no preference is saved: {trigger}"
    );
    assert!(
        !super::view::sync_remembered_thinking(&mut rt.state),
        "sync_remembered_thinking must not reset session variant when no preference is saved"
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
    assert!(
        !super::view::sync_remembered_thinking(&mut rt.state),
        "sync_remembered_thinking must not reset session variant for stale saved variant"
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
