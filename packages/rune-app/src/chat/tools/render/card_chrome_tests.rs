use crate::{Phase, chat::actions::Display, init, strings::with_locale};
use rune::{Env, Runtime};
use serde_json::json;

#[test]
fn running_shell_group_keeps_background_action_visible_at_rest() {
    for (width, height, touch) in [(960.0, 720.0, false), (390.0, 844.0, true)] {
        let mut s = init();
        s.phase = Phase::Ready;
        crate::settings::fixture_transcript(&mut s, json!({"toolGroupVisibility": "collapsed"}));
        let row = crate::history::decode_message(&json!({
            "id":"step","type":"assistant","content":[
                {"type":"tool","id":"c1","name":"bash","state":{"status":"running","input":{"command":"job 1"}}},
                {"type":"tool","id":"c2","name":"bash","state":{"status":"running","input":{"command":"job 2"}}}
            ]
        }))
        .unwrap();
        s.messages.push(row.into());
        let mut rt = Runtime::new(
            s,
            |s, cx| with_locale("en", || crate::view(s, cx)),
            (width, height),
            Env::new(false, 1.0),
        );
        rt.set_touch_controls(touch);
        rt.poll = Some(crate::poll);
        for _ in 0..12 {
            rt.frame(0.02);
        }
        assert!(
            rt.elements().iter().any(|el| el.key.as_deref()
                == Some("background-group-tool-step:2:c1")
                && el.visible[2] > 0.0),
            "running shell group must keep background button visible at rest ({width}x{height})"
        );
        assert!(
            rt.find("part-actions-group-tool-step:2:c1:trigger")
                .is_none(),
            "running shell group background button must not be buried in overflow menu ({width}x{height})"
        );
    }
}

#[test]
fn running_tool_keeps_background_action_pinned_until_completion() {
    let row = |status: &str| {
        crate::history::decode_message(&json!({
            "id":"step","type":"assistant","content":[{
                "type":"tool","id":"cmd","name":"bash","state":{
                    "status":status,"input":{"command":"job"}
                }
            }]
        }))
        .unwrap()
    };
    for (width, height, touch) in [(960.0, 720.0, false), (390.0, 844.0, true)] {
        let mut s = init();
        s.phase = Phase::Ready;
        s.messages.push(row("running").into());
        Display::set_expanded(&mut s, "tool-step:3:cmd", false);
        let mut rt = Runtime::new(
            s,
            |s, cx| with_locale("en", || crate::view(s, cx)),
            (width, height),
            Env::new(false, 1.0),
        );
        rt.set_touch_controls(touch);
        rt.poll = Some(crate::poll);
        for _ in 0..12 {
            rt.frame(0.02);
        }
        assert!(
            rt.elements()
                .iter()
                .any(|el| el.key.as_deref() == Some("background-tool-step:3:cmd")
                    && el.visible[2] > 0.0),
            "background button must stay visible at rest while running ({width}x{height})"
        );
        rt.update(|s, _| s.messages[0] = row("completed").into());
        for _ in 0..12 {
            rt.frame(0.02);
        }
        assert!(
            rt.find("background-tool-step:3:cmd").is_none(),
            "background button must disappear once completed ({width}x{height})"
        );
    }
}

#[test]
fn touch_menu_keeps_tool_status_and_time_visible_until_arguments_are_requested() {
    use rune::TouchPhase;

    for width in [390.0, 1024.0] {
        let mut s = init();
        s.phase = Phase::Ready;
        let row = crate::history::decode_message(&json!({
            "id":"step","type":"assistant","time":{"completed":13000},"content":[{
                "type":"tool","id":"call","name":"read","time":{"ran":1000,"completed":13000},
                "state":{"status":"completed","input":{"filePath":"src/demo.rs"},
                    "content":[{"type":"text","text":"Output body"}]}
            }]
        }))
        .unwrap();
        s.messages.push(row.into());
        Display::set_expanded(&mut s, "tool-step:4:call", false);
        let mut rt = Runtime::new(
            s,
            |s, cx| with_locale("en", || crate::view(s, cx)),
            (width, 844.0),
            Env::new(false, 1.0),
        );
        rt.set_touch_controls(true);
        rt.poll = Some(crate::poll);
        let settle = |rt: &mut Runtime<crate::State>| {
            for _ in 0..12 {
                rt.frame(0.02);
            }
        };
        let tap = |rt: &mut Runtime<crate::State>, key: &str, time| {
            let (x, y) = rt
                .find(key)
                .unwrap_or_else(|| panic!("missing {key} at {width}"));
            rt.touch(1, TouchPhase::Started, x, y, time);
            rt.touch(1, TouchPhase::Ended, x, y, time + 0.02);
            settle(rt);
        };
        settle(&mut rt);
        assert!(rt.accessibility_json().to_string().contains("Completed"));
        let trigger = "part-actions-tool-step:4:call:trigger";
        let arguments = "part-actions-tool-step:4:call:item:arguments";
        assert!(rt.find("header-input-tool-step:4:call").is_none());
        assert!(rt.find(arguments).is_none());
        let before = rt.find(trigger).unwrap();
        tap(&mut rt, trigger, 0.3);
        assert_eq!(rt.find(trigger), Some(before));
        assert!(rt.find("part-actions-tool-step:4:call:item:copy").is_some());
        for text in ["Completed", "12s"] {
            let visible_text = rt.elements().iter().any(|el| {
                el.text.as_deref() == Some(text)
                    && el.visible[2] > 0.0
                    && el.rect[0] + el.rect[2] <= before.0
            });
            if width < crate::breakpoints::COMPACT_TOOL_STATUS_WIDTH && text == "Completed" {
                assert!(
                    !visible_text,
                    "Completed label should be hidden at compact width {width}"
                );
            } else {
                assert!(
                    visible_text,
                    "{text} should be visible before trigger at width {width}"
                );
            }
        }
        assert!(!rt.accessibility_json().to_string().contains("Output body"));
        tap(&mut rt, arguments, 0.6);
        assert!(rt.find(arguments).is_none());
        assert!(rt.accessibility_json().to_string().contains("filePath"));
    }
}

#[test]
fn compact_width_hides_running_label_until_widened_and_keeps_error_label() {
    let mut s = init();
    s.phase = Phase::Ready;
    let row = crate::history::decode_message(&json!({
        "id":"step","type":"assistant","time":{},"content":[
            {
                "type":"tool","id":"run","name":"bash","time":{"ran":1000},
                "state":{"status":"running","input":{"command":"echo hi"}}
            },
            {
                "type":"tool","id":"err","name":"read","time":{"ran":1000,"completed":3000},
                "state":{"status":"error","input":{"filePath":"missing.rs"},
                    "error":{"message":"not found"}}
            }
        ]
    }))
    .unwrap();
    s.messages.push(row.into());
    s.messages.push(
        crate::history::decode_message(&json!({
            "id": "shell-done",
            "type": "shell",
            "command": "echo ok",
            "status": "exited",
            "exit": 0,
            "output": "ok"
        }))
        .unwrap()
        .into(),
    );
    let mut rt = Runtime::new(
        s,
        |s, cx| with_locale("en", || crate::view(s, cx)),
        (390.0, 844.0),
        Env::new(false, 1.0),
    );
    rt.set_touch_controls(true);
    rt.poll = Some(crate::poll);
    for _ in 0..12 {
        rt.frame(0.02);
    }
    let has_visible_text = |rt: &Runtime<crate::State>, target: &str| {
        rt.elements()
            .iter()
            .any(|el| el.text.as_deref() == Some(target) && el.visible[2] > 0.0)
    };
    assert!(!has_visible_text(&rt, "Running"));
    assert!(!has_visible_text(&rt, "Completed"));
    assert!(has_visible_text(&rt, "Error"));
    assert!(rt.accessibility_json().to_string().contains("Running"));

    rt.set_viewport((600.0, 844.0), 1.0);
    for _ in 0..12 {
        rt.frame(0.02);
    }
    assert!(has_visible_text(&rt, "Running"));
    assert!(has_visible_text(&rt, "Completed"));
    assert!(has_visible_text(&rt, "Error"));
}

#[test]
fn audit_chat_show_arguments_on_collapsed_plan_reveals_input() {
    let mut s = init();
    s.phase = Phase::Ready;
    let row = crate::history::decode_message(&json!({
        "id":"step","type":"assistant","time":{"completed":1},"content":[{
            "type":"tool","id":"plan","name":"todowrite","state":{"status":"completed",
            "input":{"todos":[{"content":"Read","status":"pending","priority":"high"}]},
            "metadata":{"todos":[{"content":"Read","status":"pending"}]}}
        }]
    }))
    .unwrap();
    s.messages.push(row.into());
    Display::set_expanded(&mut s, "tool-step:4:plan", false);
    let mut rt = Runtime::new(s, crate::view, (960.0, 720.0), Env::new(false, 1.0));
    rt.frame(0.0);
    let (x, y) = rt.find("header-input-tool-step:4:plan").unwrap();
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("Read"));
    assert!(tree.contains("priority"), "missing raw plan arguments");
}

#[test]
fn audit_chat_reveal_long_diagnostic_updates_the_tool_card() {
    let mut s = init();
    crate::settings::fixture_transcript(&mut s, json!({"diagnosticsExpansion":"expanded"}));
    let row = crate::history::decode_message(&json!({
        "id":"step","type":"assistant","time":{"completed":1},"content":[{
            "type":"tool","id":"edit","name":"edit","state":{"status":"completed",
            "input":{"filePath":"f.rs"},"metadata":{"diagnostics":{"f.rs":[
                {"message":format!("{}DIAG_TAIL", "x".repeat(10_001))}
            ]}}}
        }]
    }))
    .unwrap();
    s.messages.push(row.into());
    let mut rt = Runtime::new(
        s,
        |s, cx| {
            cx.web_focus();
            let crate::content::Part::Tool(tool) = &s.messages[0].parts[0] else {
                panic!("missing edit")
            };
            super::view(s, "step", tool, false)
        },
        (960.0, 720.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.0);
    assert!(!rt.accessibility_json().to_string().contains("DIAG_TAIL"));
    rt.update(|_, tx| tx.focus("reveal-tool-step:4:edit-diagnostics-0", true));
    rt.frame(0.02);
    rt.key(rune::KeyEvent {
        key: rune::Key::Enter,
        mods: Default::default(),
    });
    rt.frame(0.02);
    assert!(
        rt.state
            .transcript_display
            .steps("tool-step:4:edit-diagnostics-0")
            > 0
    );
    assert!(rt.accessibility_json().to_string().contains("DIAG_TAIL"));
}

#[test]
fn audit_chat_shell_progress_stays_overwritten_on_completion_and_copies_raw() {
    let raw = "10%\r50%\rdone";
    let row = |status: &str| {
        crate::history::decode_message(&json!({
            "id":"step","type":"assistant","content":[{
                "type":"tool","id":"cmd","name":"bash","state":{
                    "status":status,"input":{"command":"job"},
                    "metadata":{"output":raw},"content":[{"type":"text","text":raw}]
                }
            }]
        }))
        .unwrap()
    };
    let mut s = init();
    s.messages.push(row("running").into());
    Display::set_expanded(&mut s, "tool-step:3:cmd", true);
    let mut rt = Runtime::new(
        s,
        |s, _| {
            let crate::content::Part::Tool(tool) = &s.messages[0].parts[0] else {
                panic!("missing shell")
            };
            super::view(s, "step", tool, false)
        },
        (960.0, 720.0),
        Env::new(false, 1.0),
    );
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    let rendered = |rt: &Runtime<crate::State>| {
        rt.elements()
            .into_iter()
            .filter(|el| !el.exiting)
            .filter_map(|el| el.text)
            .find(|text| text.starts_with("$ job"))
            .unwrap()
    };
    rt.frame(0.0);
    assert_eq!(rendered(&rt), "$ job\ndone");
    rt.update(|s, _| s.messages[0] = row("completed").into());
    rt.frame(0.02);
    let (x, y) = rt.find("copy-tool-step:3:cmd-output").unwrap();
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    assert_eq!(clipboard.text().unwrap().as_str(), format!("$ job\n{raw}"));
    assert_eq!(rendered(&rt), "$ job\ndone");
}

const PNG_SAMPLE: &str = "iVBORw0KGgoAAAANSUhEUgAAAAgAAAAECAYAAACzzX7wAAAACXBIWXMAAAPoAAAD6AG1e1JrAAAAEklEQVQImWNQSFjwHx9moL0CAFNzQ+EMxFw9AAAAAElFTkSuQmCC";

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn tool_result_images_render_for_screenshot_and_read_png() {
    let row = crate::history::decode_message(&json!({
        "type": "assistant",
        "id": "m_img",
        "time": {"completed": 10},
        "content": [
            {
                "type": "tool",
                "id": "shot",
                "name": "codenomad_screenshot",
                "state": {
                    "status": "completed",
                    "input": {},
                    "content": [
                        {"type": "text", "text": "Captured the connected CodeNomad build."},
                        {
                            "type": "file",
                            "name": "C:\\tmp\\codenomad-screenshot-1.png",
                            "mime": "image/png",
                            "uri": format!("data:image/png;base64,{PNG_SAMPLE}")
                        }
                    ]
                }
            },
            {
                "type": "tool",
                "id": "read_png",
                "name": "read",
                "state": {
                    "status": "completed",
                    "input": {"filePath": "assets/logo.png"},
                    "attachments": [
                        {
                            "filename": "assets/logo.png",
                            "mime": "image/png",
                            "url": format!("data:image/png;base64,{PNG_SAMPLE}")
                        }
                    ]
                }
            }
        ]
    }))
    .unwrap();
    let mut state = init();
    state.phase = Phase::Ready;
    let shot_key = super::tool_key("m_img", "shot");
    let read_key = super::tool_key("m_img", "read_png");
    Display::set_expanded(&mut state, &shot_key, true);
    Display::set_expanded(&mut state, &read_key, true);
    state.messages = vec![row.into()];

    let mut rt = Runtime::new(
        state,
        |s, cx| with_locale("en", || crate::view(s, cx)),
        (1040.0, 960.0),
        Env::new(true, 1.0),
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    loop {
        rt.update(|s, tx| {
            if crate::chat::events::poll_chat(s, 4) {
                tx.instant();
            }
        });
        rt.frame(1.0 / 60.0);
        let tree = rt.accessibility_json().to_string();
        if tree.matches("\"role\":\"image\"").count() >= 2 {
            assert!(
                tree.contains("Captured the connected CodeNomad build."),
                "{tree}"
            );
            assert!(tree.contains("codenomad-screenshot-1.png"), "{tree}");
            assert!(tree.contains("assets/logo.png"), "{tree}");
            assert!(tree.contains("image/png"), "{tree}");
            assert!(!tree.contains("Unable to display this image."), "{tree}");
            break;
        }
        assert!(std::time::Instant::now() < deadline, "{tree}");
        std::thread::yield_now();
    }
}

#[test]
fn technical_tool_names_render_verbatim_without_capitalization() {
    let row = crate::history::decode_message(&json!({
        "type": "assistant",
        "id": "m_names",
        "time": {"completed": 10},
        "content": [
            {"type": "tool", "id": "t1", "name": "codenomad_inspect", "state": {"status": "completed", "input": {"query": "tabs"}}},
            {"type": "tool", "id": "t2", "name": "codenomad_screenshot", "state": {"status": "completed", "input": {}}},
            {"type": "tool", "id": "t3", "name": "codenomad_act", "state": {"status": "completed", "input": {"action": "click"}}}
        ]
    }))
    .unwrap();
    let mut state = init();
    state.phase = Phase::Ready;
    state.messages = vec![row.into()];
    let mut rt = Runtime::new(
        state,
        |s, _| {
            with_locale("fr", || {
                rune::col().children(s.messages[0].parts.iter().filter_map(|part| {
                    let crate::content::Part::Tool(tool) = part else {
                        return None;
                    };
                    Some(super::view(s, "m_names", tool, false))
                }))
            })
        },
        (960.0, 600.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("codenomad_inspect"), "{tree}");
    assert!(tree.contains("codenomad_screenshot"), "{tree}");
    assert!(tree.contains("codenomad_act"), "{tree}");
    assert!(!tree.contains("Codenomad_inspect"), "{tree}");
    assert!(!tree.contains("Codenomad_screenshot"), "{tree}");
    assert!(!tree.contains("Codenomad_act"), "{tree}");
}

#[test]
fn input_json_header_toggles_and_copies_with_wrap_control() {
    let row = crate::history::decode_message(&json!({
        "type": "assistant",
        "id": "m_io",
        "time": {"completed": 10},
        "content": [
            {
                "type": "tool",
                "id": "inspect",
                "name": "codenomad_inspect",
                "state": {
                    "status": "completed",
                    "input": {"query": "sidebar", "limit": 5},
                    "content": [{"type": "text", "text": "line 1\nline 2\nline 3\nline 4"}]
                }
            }
        ]
    }))
    .unwrap();
    let mut state = init();
    state.phase = Phase::Ready;
    let key = super::tool_key("m_io", "inspect");
    Display::set_expanded(&mut state, &key, true);
    state.messages = vec![row.into()];

    let mut rt = Runtime::new(
        state,
        |s, _| {
            with_locale("fr", || {
                let crate::content::Part::Tool(tool) = &s.messages[0].parts[0] else {
                    panic!("expected tool");
                };
                super::view(s, "m_io", tool, false)
            })
        },
        (960.0, 720.0),
        Env::new(true, 1.0),
    );
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    rt.frame(0.0);
    let tree = rt.accessibility_json().to_string();
    // Collapsible "Entrée de l'outil" header with uppercase JSON label, body collapsed by default.
    assert!(tree.contains("Entrée de l'outil"), "{tree}");
    assert!(tree.contains("\"JSON\""), "{tree}");
    assert!(
        rt.find(&format!("toggle-{key}-tool_input_section"))
            .is_some(),
        "missing collapsible input section chevron"
    );
    assert!(
        rt.find(&format!("{key}-tool_input")).is_none(),
        "default collapsed mode hides JSON body until toggled"
    );
    // No "Sortie de l'outil" collapsible header on shared-wrap tools; wrap toggle and output mount.
    assert!(!tree.contains("Sortie de l'outil"), "{tree}");
    assert!(rt.find(&format!("toggle-{key}-tool_output")).is_none());
    assert!(rt.find(&format!("{key}-wrap")).is_some());
    let output_key = format!("{key}-tool_output");
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.key.as_deref() == Some(output_key.as_str()))
    );

    // Clicking the input copy button copies the JSON payload without expanding the section.
    let (cx, cy) = rt
        .find(&format!("copy-{key}-input"))
        .expect("input copy button");
    rt.pointer_move(cx, cy);
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    rt.frame(0.01);
    let copied = clipboard.text().expect("copied input JSON");
    assert!(copied.contains("\"query\": \"sidebar\""), "{copied:?}");
    assert!(
        rt.find(&format!("{key}-tool_input")).is_none(),
        "copying collapsed input must not expand it"
    );

    // Clicking the collapsible input chevron expands the JSON body while keeping the header.
    let (ix, iy) = rt
        .find(&format!("toggle-{key}-tool_input_section"))
        .unwrap();
    rt.pointer_move(ix, iy);
    rt.pointer_down(ix, iy);
    rt.pointer_up(ix, iy);
    rt.frame(0.01);
    let expanded_tree = rt.accessibility_json().to_string();
    assert!(expanded_tree.contains("\\\"query\\\""), "{expanded_tree}");
    assert!(expanded_tree.contains("\\\"sidebar\\\""), "{expanded_tree}");
    assert!(rt.find(&format!("{key}-tool_input")).is_some());

    // Clicking copy while expanded keeps the JSON body open.
    let (cx, cy) = rt
        .find(&format!("copy-{key}-input"))
        .expect("input copy button while expanded");
    rt.pointer_move(cx, cy);
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    rt.frame(0.01);
    assert!(
        rt.find(&format!("{key}-tool_input")).is_some(),
        "copying expanded input must not collapse it"
    );

    // Clicking it again collapses the JSON body while keeping "Entrée de l'outil" + "JSON" visible.
    let (ix, iy) = rt
        .find(&format!("toggle-{key}-tool_input_section"))
        .unwrap();
    rt.pointer_down(ix, iy);
    rt.pointer_up(ix, iy);
    rt.frame(0.01);
    assert!(rt.find(&format!("{key}-tool_input")).is_none());
    assert!(
        rt.find(&format!("toggle-{key}-tool_input_section"))
            .is_some()
    );
}

#[test]
fn message_actions_follow_touch_controls_on_the_first_frame() {
    let mut s = init();
    s.phase = Phase::Ready;
    s.messages.push(
        crate::Message {
            usage: None,
            id: "m1".into(),
            role: "assistant".into(),
            completed: true,
            body: "Hello".into(),
            parts: vec![],
        }
        .into(),
    );
    let mut rt = Runtime::new(
        s,
        |s, cx| with_locale("en", || crate::view(s, cx)),
        (960.0, 720.0),
        Env::new(false, 1.0),
    );
    rt.poll = Some(crate::poll);
    for _ in 0..4 {
        rt.frame(0.02);
    }
    assert!(rt.find("copy-message-m1").is_some());
    assert!(rt.find("message-actions-m1:trigger").is_none());

    rt.set_touch_controls(true);
    rt.frame(0.02);
    assert!(
        rt.find("message-actions-m1:trigger").is_some(),
        "touch overflow trigger must appear on the first frame after switching to touch"
    );
    assert!(rt.find("copy-message-m1").is_none());

    rt.set_touch_controls(false);
    rt.frame(0.02);
    assert!(
        rt.find("copy-message-m1").is_some(),
        "inline copy action must return on the first frame after switching to pointer"
    );
    assert!(rt.find("message-actions-m1:trigger").is_none());
}
