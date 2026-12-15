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
fn co5_resize_handle_drag_and_keyboard_adjust_composer_height() {
    let (mut rt, _rx) = chat_runtime((960.0, 720.0));
    rt.frame(0.02);
    let handle_rect = rect(&rt, "composer-resize-handle");
    let before = rect(&rt, "composer");
    assert_eq!(
        help(&rt, "composer-resize-handle").as_deref(),
        Some(t("promptInput.resizeHandle.title"))
    );

    // Drag upward by 90px grows the composer height.
    let cx = handle_rect[0] + handle_rect[2] * 0.5;
    let cy = handle_rect[1] + handle_rect[3] * 0.5;
    rt.pointer_down(cx, cy);
    rt.frame(0.02);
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
fn composer_resize_handle_exposes_separator_aria_keyboard_bounds_and_escape_cancel() {
    let (mut rt, _rx) = chat_runtime((960.0, 720.0));
    rt.frame(0.02);
    let tree = rt.accessibility_json();
    let handle = node(&tree, "composer-resize-handle").expect("composer resize handle a11y");
    assert_eq!(handle["role"], "splitter");
    assert_eq!(handle["orientation"], "horizontal");
    let range = handle["range"].as_array().expect("composer splitter range");
    assert_eq!(range.len(), 4);
    assert_eq!(range[3], json!(24.0));
    assert!(range[1].as_f64().unwrap() < range[2].as_f64().unwrap());

    // Keyboard Up / Shift+Up / End / Home step and reset composer height ratio.
    rt.update(|_, tx| tx.focus("composer-resize-handle", true));
    rt.frame(0.02);
    press_key(&mut rt, Key::Up);
    let after_fine = rt
        .state
        .composer
        .height_ratio
        .expect("fine step sets ratio");

    let shift_up = KeyEvent {
        key: Key::Up,
        mods: Mods {
            shift: true,
            ..Mods::default()
        },
    };
    rt.key(shift_up.clone());
    rt.key_up(shift_up);
    rt.frame(0.02);
    let after_coarse = rt
        .state
        .composer
        .height_ratio
        .expect("coarse step sets ratio");
    assert!(after_coarse > after_fine);

    press_key(&mut rt, Key::End);
    let at_max = rt.state.composer.height_ratio.expect("End jumps to max");
    assert!(at_max >= after_coarse);

    press_key(&mut rt, Key::Home);
    assert!(rt.state.composer.height_ratio.is_none());

    // Pointer drag cancelled with Escape restores the pre-drag ratio (None).
    let handle_rect = rect(&rt, "composer-resize-handle");
    let cx = handle_rect[0] + handle_rect[2] * 0.5;
    let cy = handle_rect[1] + handle_rect[3] * 0.5;
    rt.pointer_down(cx, cy);
    rt.frame(0.02);
    rt.pointer_move(cx, cy - 80.0);
    rt.frame(0.02);
    assert!(rt.state.composer.height_ratio.is_some());
    press_key(&mut rt, Key::Escape);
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
